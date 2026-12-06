//! Running the plugins the user turned on.
//!
//! Two halves, with a queue between them:
//!
//! - [`Running`] is what the window knows: which plugins it asked to be loaded
//!   and with what they may do, how each is going ([`Status`]), the text of
//!   their panels, and which messages were already handed over. It decides
//!   nothing about *whether* a plugin runs: the window gives it the plugins that
//!   are on, with the permissions the user allowed, and it only works out what
//!   to load and unload to match.
//! - [`start`] runs a [`Worker`] on a thread of its own, which owns the loaded
//!   [`Plugin`]s and does every call into them, so that nothing a plugin does
//!   can make the window wait. It reports back as a stream of [`Report`].
//!
//! What a plugin can do is [`PluginServices`], which this build offers in part:
//! a line in the log, a private storage folder (bounded, with keys that never
//! become paths), the text of its panel, the accent colour (which the window
//! uses only if it stays readable on the theme) and the text of the messages on
//! screen if it was allowed to read them. It does **not** offer sending
//! messages, notifications or the network: those answer "not available"
//! (`-3`). Only the user writes, in the window (ADR 0003), never a plugin, and a
//! plugin never reaches a credential, because there is no function for one.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs, io,
    io::Read as _,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    thread,
    time::Instant,
};

use iced::futures::{Stream, StreamExt as _, channel::mpsc, stream};
use lumina_core::ExtensionId;
use lumina_discord::Snowflake;
use lumina_plugin::{Permission, PluginManifest};
use lumina_plugin_host::{Granted, Limits, LogLevel, Plugin, ServiceError, Services};

/// How many commands wait for the worker. A plugin that cannot keep up with the
/// messages misses the ones that do not fit, rather than holding memory.
const QUEUE: usize = 1024;

/// The most message ids remembered as handed over before the list starts again.
const MAX_SEEN: usize = 10_000;

/// The most text of a message that is handed to the worker.
const MAX_MESSAGE_BYTES: usize = 16 * 1024;

/// The longest reason a report carries, in characters.
const MAX_WORDS: usize = 240;

/// The most keys one plugin may keep in its storage.
const MAX_KEYS: usize = 128;

/// The most bytes one plugin may keep in its storage, all values together.
const MAX_STORED_BYTES: u64 = 1024 * 1024;

/// A plugin the window wants loaded, and what it may do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Want {
    /// The folder it is in.
    pub(crate) folder: PathBuf,
    /// Its manifest.
    pub(crate) manifest: PluginManifest,
    /// What the user allowed it. The host never grants more than the manifest
    /// asked for.
    pub(crate) allowed: BTreeSet<Permission>,
}

impl Want {
    /// The plugin's id.
    pub(crate) const fn id(&self) -> &ExtensionId {
        &self.manifest.meta.id
    }
}

/// What the window asks of the worker.
#[derive(Clone, Debug)]
pub(crate) enum Command {
    /// Load a plugin, replacing the one with its id.
    Load(Box<Want>),
    /// Stop and forget a plugin.
    Unload(ExtensionId),
    /// A message is on screen: hand its text to the plugins allowed to read it.
    Message(String),
}

/// What the worker tells the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Report {
    /// The plugin loaded and its `init` ran.
    Running(ExtensionId),
    /// The plugin could not be loaded, or failed and was stopped for good. The
    /// words say why, on one line.
    Stopped(ExtensionId, String),
    /// The plugin set the text of its panel.
    Panel(ExtensionId, String),
    /// The plugin asked for this accent colour, as `0xRRGGBB`.
    Accent(ExtensionId, u32),
}

/// How one plugin is going.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// Asked to load; no answer yet.
    Starting,
    /// Loaded and working.
    Running,
    /// Not working, for this reason. It stays so until the user turns it off and
    /// on again.
    Stopped(String),
}

/// Whether this build does what a plugin allowed `permission` asks for. The
/// others answer "not available" to the plugin that calls them.
pub(crate) const fn is_offered(permission: Permission) -> bool {
    matches!(
        permission,
        Permission::MessagesRead | Permission::UiPanels | Permission::UiStyle | Permission::Storage
    )
}

/// What the window knows of the plugins that run.
#[derive(Debug, Default)]
pub(crate) struct Running {
    commands: Option<SyncSender<Command>>,
    loaded: BTreeMap<ExtensionId, Want>,
    status: BTreeMap<ExtensionId, Status>,
    panels: BTreeMap<ExtensionId, String>,
    /// The accent colour the plugin that asked last wants, and who that is.
    accent: Option<(ExtensionId, u32)>,
    seen: HashSet<Snowflake>,
}

impl Running {
    /// Whether the worker was started.
    pub(crate) const fn is_started(&self) -> bool {
        self.commands.is_some()
    }

    /// Connects the window to its worker.
    pub(crate) fn attach(&mut self, commands: SyncSender<Command>) {
        self.commands = Some(commands);
    }

    /// How a plugin is going, if it was asked to load.
    pub(crate) fn status(&self, id: &ExtensionId) -> Option<&Status> {
        self.status.get(id)
    }

    /// The text of the panels, by plugin.
    pub(crate) fn panels(&self) -> impl Iterator<Item = (&ExtensionId, &str)> {
        self.panels
            .iter()
            .filter(|(_, text)| !text.is_empty())
            .map(|(id, text)| (id, text.as_str()))
    }

    /// The accent colour a plugin that runs asked for, as `0xRRGGBB`: the one
    /// that asked last. It is gone with the plugin: when it is turned off, is
    /// stopped or is loaded afresh. Whether the window uses it is for the window
    /// to say, by how readable it is.
    pub(crate) fn accent(&self) -> Option<u32> {
        let (id, rgb) = self.accent.as_ref()?;
        matches!(
            self.status.get(id),
            Some(Status::Starting | Status::Running)
        )
        .then_some(*rgb)
    }

    /// Which plugin asked for the accent in use, if any.
    pub(crate) fn accent_from(&self) -> Option<&ExtensionId> {
        self.accent.as_ref().map(|(id, _)| id).filter(|id| {
            matches!(
                self.status.get(*id),
                Some(Status::Starting | Status::Running)
            )
        })
    }

    /// Makes the loaded plugins `wanted`: loads the new and the changed ones
    /// (a plugin that is allowed something else is loaded afresh, so that what
    /// it was allowed is what it gets) and unloads the ones that are no longer
    /// wanted.
    pub(crate) fn sync(&mut self, wanted: Vec<Want>) {
        let gone: Vec<ExtensionId> = self
            .loaded
            .keys()
            .filter(|id| !wanted.iter().any(|want| want.id() == *id))
            .cloned()
            .collect();
        for id in gone {
            self.loaded.remove(&id);
            self.status.remove(&id);
            self.panels.remove(&id);
            self.forget_accent(&id);
            self.send(Command::Unload(id));
        }
        for want in wanted {
            let id = want.id().clone();
            if self.loaded.get(&id) == Some(&want) {
                continue;
            }
            self.panels.remove(&id);
            self.forget_accent(&id);
            self.loaded.insert(id.clone(), want.clone());
            let status = if self.send(Command::Load(Box::new(want))) {
                Status::Starting
            } else {
                Status::Stopped("Lumina could not hand it to the plugin runner.".to_owned())
            };
            self.status.insert(id, status);
        }
    }

    /// Takes in what the worker reported. A report about a plugin that is no
    /// longer loaded is dropped.
    pub(crate) fn report(&mut self, report: Report) {
        match report {
            Report::Running(id) => {
                if self.loaded.contains_key(&id)
                    && matches!(self.status.get(&id), Some(Status::Starting))
                {
                    self.status.insert(id, Status::Running);
                }
            }
            Report::Stopped(id, why) => {
                if self.loaded.contains_key(&id) {
                    self.status.insert(id, Status::Stopped(why));
                }
            }
            Report::Panel(id, text) => {
                if self.loaded.contains_key(&id) {
                    self.panels.insert(id, text);
                }
            }
            Report::Accent(id, rgb) => {
                // Only from a plugin that is loaded and was allowed to style.
                let allowed = self
                    .loaded
                    .get(&id)
                    .is_some_and(|want| want.allowed.contains(&Permission::UiStyle));
                if allowed && rgb <= 0x00FF_FFFF {
                    self.accent = Some((id, rgb));
                }
            }
        }
    }

    /// Drops the accent `id` asked for, if it is the one in use.
    fn forget_accent(&mut self, id: &ExtensionId) {
        if self.accent.as_ref().is_some_and(|(who, _)| who == id) {
            self.accent = None;
        }
    }

    /// Whether any plugin that is not stopped was allowed to read messages.
    pub(crate) fn reads_messages(&self) -> bool {
        self.loaded.iter().any(|(id, want)| {
            want.allowed.contains(&Permission::MessagesRead)
                && !matches!(self.status.get(id), Some(Status::Stopped(_)))
        })
    }

    /// A message is on screen. Its text goes to the plugins allowed to read it,
    /// once, however often this is called for it. Without such a plugin nothing
    /// is kept or sent.
    pub(crate) fn feed(&mut self, message: Snowflake, content: &str) {
        if content.is_empty() || !self.reads_messages() || self.commands.is_none() {
            return;
        }
        if !self.seen.insert(message) {
            return;
        }
        if self.seen.len() > MAX_SEEN {
            self.seen.clear();
            self.seen.insert(message);
        }
        // A plugin that cannot keep up misses messages: that is no reason to
        // wait or to grow.
        let _ = self.send(Command::Message(cut(content, MAX_MESSAGE_BYTES).to_owned()));
    }

    /// Whether the command was queued.
    fn send(&self, command: Command) -> bool {
        let Some(commands) = &self.commands else {
            return false;
        };
        match commands.try_send(command) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                tracing::debug!("the plugin runner has too much to do");
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                tracing::warn!("the plugin runner is gone");
                false
            }
        }
    }
}

/// `text` cut to at most `max` bytes, at a character boundary.
fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `words` as one line of bounded length, for a report.
fn one_line(words: &str) -> String {
    words
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(MAX_WORDS)
        .collect()
}

/// Starts the worker's thread when the stream is first read, and reports what
/// the plugins do. The commands that are sent before then wait in the queue.
///
/// The thread ends when the sender is dropped, or when nobody reads the reports
/// any more.
pub(crate) fn start(
    data: Option<PathBuf>,
) -> (SyncSender<Command>, impl Stream<Item = Report> + Send) {
    let (commands, inbox) = sync_channel(QUEUE);
    let reports = stream::once(async move { run_in_thread(inbox, data) }).flatten();
    (commands, reports)
}

fn run_in_thread(
    inbox: Receiver<Command>,
    data: Option<PathBuf>,
) -> mpsc::UnboundedReceiver<Report> {
    let (sender, receiver) = mpsc::unbounded();
    let spawned = thread::Builder::new()
        .name("lumina-plugins".to_owned())
        .spawn(move || {
            let mut worker = Worker::new(sender, data);
            while let Ok(command) = inbox.recv() {
                worker.handle(command);
                if worker.reports.is_closed() {
                    break;
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "cannot start the plugin thread");
    }
    receiver
}

/// What the thread of the plugins owns.
struct Worker {
    plugins: BTreeMap<ExtensionId, Plugin>,
    reports: mpsc::UnboundedSender<Report>,
    /// The folder with one folder of storage per plugin, if there is one.
    data: Option<PathBuf>,
    started: Instant,
}

impl Worker {
    fn new(reports: mpsc::UnboundedSender<Report>, data: Option<PathBuf>) -> Self {
        Self {
            plugins: BTreeMap::new(),
            reports,
            data,
            started: Instant::now(),
        }
    }

    /// A clock that does not go backwards, in milliseconds.
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn report(&self, report: Report) {
        // Nobody listening means the window is gone.
        let _ = self.reports.unbounded_send(report);
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Load(want) => self.load(&want),
            Command::Unload(id) => {
                self.plugins.remove(&id);
            }
            Command::Message(text) => self.message(&text),
        }
    }

    fn load(&mut self, want: &Want) {
        let id = want.id().clone();
        self.plugins.remove(&id);
        let granted = Granted::new(&want.manifest, want.allowed.iter().copied());
        let services = PluginServices {
            id: id.clone(),
            reports: self.reports.clone(),
            storage: self
                .data
                .as_ref()
                .map(|data| Storage::new(data.join(id.as_str()))),
            accent: None,
        };
        let loaded = Plugin::load_from_folder(
            &want.folder,
            &want.manifest,
            granted,
            Box::new(services),
            Limits::default(),
            self.now_ms(),
        );
        match loaded {
            Ok(plugin) => {
                tracing::info!(plugin = %id, "plugin started");
                self.plugins.insert(id.clone(), plugin);
                self.report(Report::Running(id));
            }
            Err(error) => {
                tracing::warn!(plugin = %id, %error, "plugin could not be started");
                self.report(Report::Stopped(id, one_line(&error.to_string())));
            }
        }
    }

    fn message(&mut self, text: &str) {
        let now = self.now_ms();
        let mut failed = Vec::new();
        for (id, plugin) in &mut self.plugins {
            if plugin.stopped().is_some() {
                continue;
            }
            if let Err(error) = plugin.message(text, now) {
                tracing::warn!(plugin = %id, %error, "plugin stopped");
                failed.push((id.clone(), one_line(&error.to_string())));
            }
        }
        for (id, why) in failed {
            self.report(Report::Stopped(id, why));
        }
    }
}

/// What one plugin may ask of the application, in this build.
struct PluginServices {
    id: ExtensionId,
    reports: mpsc::UnboundedSender<Report>,
    storage: Option<Storage>,
    /// The accent last asked for, so that asking again for the same colour (a
    /// plugin may, every time a message arrives) is not a report each time.
    accent: Option<u32>,
}

impl PluginServices {
    fn storage(&self) -> Result<&Storage, ServiceError> {
        self.storage
            .as_ref()
            .ok_or_else(|| ServiceError::unsupported("storage"))
    }
}

impl Services for PluginServices {
    fn log(&mut self, level: LogLevel, text: &str) {
        // The text is the plugin's own: it is a value, never a format string.
        match level {
            LogLevel::Error => tracing::error!(plugin = %self.id, line = ?text, "plugin log"),
            LogLevel::Warn => tracing::warn!(plugin = %self.id, line = ?text, "plugin log"),
            LogLevel::Info => tracing::info!(plugin = %self.id, line = ?text, "plugin log"),
            LogLevel::Debug => tracing::debug!(plugin = %self.id, line = ?text, "plugin log"),
        }
    }

    fn storage_get(&mut self, key: &str) -> Result<Option<Vec<u8>>, ServiceError> {
        self.storage()?.get(key)
    }

    fn storage_set(&mut self, key: &str, value: &[u8]) -> Result<(), ServiceError> {
        self.storage()?.set(key, value)
    }

    fn set_panel(&mut self, text: &str) -> Result<(), ServiceError> {
        self.reports
            .unbounded_send(Report::Panel(self.id.clone(), text.to_owned()))
            .map_err(|_| ServiceError("the window is gone".to_owned()))
    }

    fn set_accent(&mut self, rgb: u32) -> Result<(), ServiceError> {
        if self.accent == Some(rgb) {
            return Ok(());
        }
        self.reports
            .unbounded_send(Report::Accent(self.id.clone(), rgb))
            .map_err(|_| ServiceError("the window is gone".to_owned()))?;
        self.accent = Some(rgb);
        Ok(())
    }
}

/// One plugin's private folder of values.
///
/// A key is the plugin's own text, so it is never a file name: the file is named
/// by the hexadecimal of the key's bytes, which holds no separator, no dot and
/// no drive. The folder is created on the first value kept, and what it holds
/// is bounded ([`MAX_KEYS`], [`MAX_STORED_BYTES`]).
struct Storage {
    folder: PathBuf,
}

impl Storage {
    const fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// A key must name something: an empty one would be the folder itself.
    fn check(key: &str) -> Result<(), ServiceError> {
        if key.is_empty() {
            Err(ServiceError("a key cannot be empty".to_owned()))
        } else {
            Ok(())
        }
    }

    fn file(&self, key: &str) -> PathBuf {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let name: String = key
            .bytes()
            .flat_map(|byte| {
                [
                    char::from(DIGITS[usize::from(byte >> 4)]),
                    char::from(DIGITS[usize::from(byte & 0x0f)]),
                ]
            })
            .collect();
        self.folder.join(name)
    }

    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ServiceError> {
        Self::check(key)?;
        let file = match fs::File::open(self.file(key)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed(&error)),
        };
        let mut value = Vec::new();
        file.take(MAX_STORED_BYTES)
            .read_to_end(&mut value)
            .map_err(|error| failed(&error))?;
        Ok(Some(value))
    }

    fn set(&self, key: &str, value: &[u8]) -> Result<(), ServiceError> {
        Self::check(key)?;
        fs::create_dir_all(&self.folder).map_err(|error| failed(&error))?;
        let target = self.file(key);
        let (keys, bytes) = self.usage(&target)?;
        if keys >= MAX_KEYS && !target.exists() {
            return Err(ServiceError(format!(
                "the storage holds {MAX_KEYS} keys already"
            )));
        }
        if bytes + value.len() as u64 > MAX_STORED_BYTES {
            return Err(ServiceError(format!(
                "the storage would hold more than {MAX_STORED_BYTES} bytes"
            )));
        }
        // Written next to its place and then moved there, so that a crash does
        // not leave half a value. A dot cannot be in a name made of hexadecimal.
        let mut temporary = target.clone().into_os_string();
        temporary.push(".tmp");
        let temporary = PathBuf::from(temporary);
        fs::write(&temporary, value).map_err(|error| failed(&error))?;
        fs::rename(&temporary, &target).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            failed(&error)
        })
    }

    /// How many keys and bytes the storage holds, not counting `except`, the
    /// one about to be replaced.
    fn usage(&self, except: &Path) -> Result<(usize, u64), ServiceError> {
        let mut keys = 0;
        let mut bytes = 0;
        for entry in fs::read_dir(&self.folder).map_err(|error| failed(&error))? {
            let entry = entry.map_err(|error| failed(&error))?;
            keys += 1;
            if entry.path() != except {
                bytes += entry.metadata().map_or(0, |meta| meta.len());
            }
        }
        Ok((keys, bytes))
    }
}

fn failed(error: &io::Error) -> ServiceError {
    ServiceError(format!("the storage failed: {}", error.kind()))
}

#[cfg(test)]
mod tests {
    use iced::futures::executor::block_on;

    use super::*;
    use crate::test_util::TempDir;

    fn id(text: &str) -> ExtensionId {
        ExtensionId::new(text).unwrap()
    }

    fn manifest(name: &str, permissions: &str) -> PluginManifest {
        PluginManifest::from_toml(&format!(
            "[plugin]\nschema = 1\nid = \"{name}\"\nname = \"{name}\"\nversion = \"0.1.0\"\n\
             entry = \"main.wasm\"\n[permissions]\nrequested = [{permissions}]\n"
        ))
        .unwrap()
    }

    /// A plugin folder with this module in it.
    fn folder(tmp: &TempDir, name: &str, wat: &str) -> PathBuf {
        let wasm = wat::parse_str(wat).unwrap();
        tmp.write(&format!("{name}/main.wasm"), wasm);
        tmp.path().join(name)
    }

    fn want(
        tmp: &TempDir,
        name: &str,
        permissions: &str,
        allowed: &[Permission],
        wat: &str,
    ) -> Want {
        Want {
            folder: folder(tmp, name, wat),
            manifest: manifest(name, permissions),
            allowed: allowed.iter().copied().collect(),
        }
    }

    /// Shows each message it is given in its panel.
    const SHOW: &str = r#"(module
        (import "lumina" "panel_set" (func $panel_set (param i32 i32) (result i32)))
        (memory (export "memory") 1)
        (func (export "alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "on_message") (param $ptr i32) (param $len i32)
            (drop (call $panel_set (local.get $ptr) (local.get $len)))))"#;

    /// Traps on the first message.
    const TRAP: &str = r#"(module
        (memory (export "memory") 1)
        (func (export "alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "on_message") (param i32 i32) unreachable))"#;

    /// Does nothing.
    const IDLE: &str = r#"(module (memory (export "memory") 1))"#;

    fn worker(data: Option<PathBuf>) -> (Worker, mpsc::UnboundedReceiver<Report>) {
        let (sender, receiver) = mpsc::unbounded();
        (Worker::new(sender, data), receiver)
    }

    fn reports(receiver: &mut mpsc::UnboundedReceiver<Report>) -> Vec<Report> {
        let mut all = Vec::new();
        while let Ok(report) = receiver.try_recv() {
            all.push(report);
        }
        all
    }

    #[test]
    fn a_plugin_allowed_to_read_gets_the_text_and_shows_it_in_its_panel() {
        let tmp = TempDir::new();
        let (mut worker, mut inbox) = worker(None);
        let both = [Permission::MessagesRead, Permission::UiPanels];
        worker.handle(Command::Load(Box::new(want(
            &tmp,
            "reader",
            "\"messages.read\", \"ui.panels\"",
            &both,
            SHOW,
        ))));
        assert_eq!(reports(&mut inbox), [Report::Running(id("reader"))]);
        worker.handle(Command::Message("hello there".to_owned()));
        assert_eq!(
            reports(&mut inbox),
            [Report::Panel(id("reader"), "hello there".to_owned())]
        );
    }

    /// Asks for the same accent colour on every message, and for another one
    /// when the message is the single letter `b`.
    const PAINT: &str = r#"(module
        (import "lumina" "style_accent" (func $accent (param i32) (result i32)))
        (memory (export "memory") 1)
        (func (export "alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "init") (drop (call $accent (i32.const 0x336699))))
        (func (export "on_message") (param $ptr i32) (param $len i32)
            (if (i32.eq (i32.load8_u (local.get $ptr)) (i32.const 98))
                (then (drop (call $accent (i32.const 0xcc3300))))
                (else (drop (call $accent (i32.const 0x336699)))))))"#;

    #[test]
    fn a_plugin_allowed_to_style_reports_its_accent_once_per_colour() {
        let tmp = TempDir::new();
        let (mut worker, mut inbox) = worker(None);
        let allowed = [Permission::UiStyle, Permission::MessagesRead];
        worker.handle(Command::Load(Box::new(want(
            &tmp,
            "painter",
            "\"ui.style\", \"messages.read\"",
            &allowed,
            PAINT,
        ))));
        assert_eq!(
            reports(&mut inbox),
            [
                Report::Accent(id("painter"), 0x33_66_99),
                Report::Running(id("painter"))
            ]
        );
        // The same colour again is not news; another one is.
        worker.handle(Command::Message("a".to_owned()));
        worker.handle(Command::Message("a".to_owned()));
        assert_eq!(reports(&mut inbox), []);
        worker.handle(Command::Message("b".to_owned()));
        worker.handle(Command::Message("b".to_owned()));
        assert_eq!(
            reports(&mut inbox),
            [Report::Accent(id("painter"), 0xcc_33_00)]
        );
    }

    #[test]
    fn a_plugin_not_allowed_to_style_does_not_load() {
        let tmp = TempDir::new();
        let (mut worker, mut inbox) = worker(None);
        worker.handle(Command::Load(Box::new(want(
            &tmp,
            "painter",
            "\"ui.style\", \"messages.read\"",
            &[Permission::MessagesRead],
            PAINT,
        ))));
        let [Report::Stopped(who, why)] = &reports(&mut inbox)[..] else {
            panic!("it should not have loaded");
        };
        assert_eq!(who, &id("painter"));
        assert!(why.contains("ui.style"), "{why}");
    }

    #[test]
    fn the_accent_belongs_to_the_plugin_that_asked_for_it_while_it_runs() {
        let (mut running, _queue) = running();
        let style = [Permission::UiStyle];
        running.sync(vec![plain("one", &style), plain("two", &style)]);
        assert_eq!(running.accent(), None);
        running.report(Report::Accent(id("one"), 0x11_22_33));
        assert_eq!(running.accent(), Some(0x11_22_33));
        assert_eq!(running.accent_from(), Some(&id("one")));
        // The one that asked last has it.
        running.report(Report::Accent(id("two"), 0x44_55_66));
        assert_eq!(running.accent(), Some(0x44_55_66));
        assert_eq!(running.accent_from(), Some(&id("two")));
        // It is gone when that plugin stops, even before it is unloaded.
        running.report(Report::Stopped(id("two"), "it trapped".to_owned()));
        assert_eq!(running.accent(), None);
        // Or is turned off, or is loaded afresh with something else allowed.
        running.report(Report::Accent(id("one"), 0x11_22_33));
        running.sync(vec![plain("two", &style)]);
        assert_eq!(running.accent(), None);
        running.report(Report::Accent(id("two"), 0x44_55_66));
        running.sync(vec![plain(
            "two",
            &[Permission::UiStyle, Permission::UiPanels],
        )]);
        assert_eq!(running.accent(), None);
    }

    #[test]
    fn an_accent_nobody_may_ask_for_is_not_kept() {
        let (mut running, _queue) = running();
        running.sync(vec![plain("quiet", &[Permission::UiPanels])]);
        // Not allowed to style, not loaded at all, or out of range.
        running.report(Report::Accent(id("quiet"), 0x11_22_33));
        running.report(Report::Accent(id("ghost"), 0x11_22_33));
        assert_eq!(running.accent(), None);
        running.sync(vec![plain("quiet", &[Permission::UiStyle])]);
        running.report(Report::Accent(id("quiet"), 0x01_00_00_00));
        assert_eq!(running.accent(), None);
    }

    #[test]
    fn a_plugin_not_allowed_to_read_never_sees_a_message() {
        let tmp = TempDir::new();
        let (mut worker, mut inbox) = worker(None);
        // It asked for both, but only the panel was allowed: the import of the
        // panel is fine and `on_message` is never called.
        worker.handle(Command::Load(Box::new(want(
            &tmp,
            "reader",
            "\"messages.read\", \"ui.panels\"",
            &[Permission::UiPanels],
            SHOW,
        ))));
        worker.handle(Command::Message("secret".to_owned()));
        assert_eq!(reports(&mut inbox), [Report::Running(id("reader"))]);
    }

    #[test]
    fn a_plugin_that_uses_what_it_was_not_allowed_does_not_load() {
        let tmp = TempDir::new();
        let (mut worker, mut inbox) = worker(None);
        worker.handle(Command::Load(Box::new(want(
            &tmp,
            "reader",
            "\"messages.read\", \"ui.panels\"",
            &[Permission::MessagesRead],
            SHOW,
        ))));
        let [Report::Stopped(who, why)] = &reports(&mut inbox)[..] else {
            panic!("not stopped");
        };
        assert_eq!(who, &id("reader"));
        assert!(why.contains("ui.panels") && !why.contains('\n'), "{why}");
        // Nothing is loaded, so a message reaches nobody.
        worker.handle(Command::Message("hi".to_owned()));
        assert_eq!(reports(&mut inbox), []);
    }

    #[test]
    fn a_plugin_that_fails_is_stopped_and_the_others_carry_on() {
        let tmp = TempDir::new();
        let (mut worker, mut inbox) = worker(None);
        let reading = [Permission::MessagesRead, Permission::UiPanels];
        worker.handle(Command::Load(Box::new(want(
            &tmp,
            "bad",
            "\"messages.read\"",
            &[Permission::MessagesRead],
            TRAP,
        ))));
        worker.handle(Command::Load(Box::new(want(
            &tmp,
            "good",
            "\"messages.read\", \"ui.panels\"",
            &reading,
            SHOW,
        ))));
        reports(&mut inbox);
        worker.handle(Command::Message("one".to_owned()));
        let got = reports(&mut inbox);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.contains(&Report::Panel(id("good"), "one".to_owned())));
        assert!(
            got.iter()
                .any(|r| matches!(r, Report::Stopped(who, _) if who == &id("bad")))
        );
        // The failed one is not asked again, nor reported again.
        worker.handle(Command::Message("two".to_owned()));
        assert_eq!(
            reports(&mut inbox),
            [Report::Panel(id("good"), "two".to_owned())]
        );
    }

    #[test]
    fn a_module_that_is_not_there_or_not_a_module_is_stopped_with_words() {
        let tmp = TempDir::new();
        let (mut worker, mut inbox) = worker(None);
        let missing = Want {
            folder: tmp.path().join("nowhere"),
            manifest: manifest("missing", ""),
            allowed: BTreeSet::new(),
        };
        tmp.write("junk/main.wasm", "not a module");
        let junk = Want {
            folder: tmp.path().join("junk"),
            manifest: manifest("junk", ""),
            allowed: BTreeSet::new(),
        };
        worker.handle(Command::Load(Box::new(missing)));
        worker.handle(Command::Load(Box::new(junk)));
        let got = reports(&mut inbox);
        assert_eq!(got.len(), 2);
        for report in got {
            let Report::Stopped(_, why) = report else {
                panic!("not stopped");
            };
            assert!(!why.is_empty() && !why.contains('\n'), "{why}");
        }
    }

    #[test]
    fn unloading_and_loading_again_starts_afresh() {
        let tmp = TempDir::new();
        let (mut worker, mut inbox) = worker(None);
        let load = |w: &mut Worker, wat: &str| {
            w.handle(Command::Load(Box::new(want(
                &tmp,
                "again",
                "\"messages.read\"",
                &[Permission::MessagesRead],
                wat,
            ))));
        };
        load(&mut worker, TRAP);
        worker.handle(Command::Message("x".to_owned()));
        assert_eq!(reports(&mut inbox).len(), 2, "running, then stopped");
        worker.handle(Command::Unload(id("again")));
        load(&mut worker, IDLE);
        assert_eq!(reports(&mut inbox), [Report::Running(id("again"))]);
        worker.handle(Command::Message("y".to_owned()));
        assert_eq!(reports(&mut inbox), []);
    }

    // The window's side.

    fn running() -> (Running, std::sync::mpsc::Receiver<Command>) {
        let (commands, queue) = sync_channel(QUEUE);
        let mut running = Running::default();
        running.attach(commands);
        (running, queue)
    }

    fn drain(queue: &std::sync::mpsc::Receiver<Command>) -> Vec<String> {
        queue
            .try_iter()
            .map(|command| match command {
                Command::Load(want) => format!("load {}", want.id()),
                Command::Unload(id) => format!("unload {id}"),
                Command::Message(text) => format!("message {text}"),
            })
            .collect()
    }

    fn plain(name: &str, allowed: &[Permission]) -> Want {
        Want {
            folder: PathBuf::from("/plugins").join(name),
            manifest: manifest(name, "\"messages.read\", \"ui.panels\", \"storage\""),
            allowed: allowed.iter().copied().collect(),
        }
    }

    #[test]
    fn the_loaded_plugins_follow_the_ones_wanted() {
        let (mut running, queue) = running();
        assert!(running.is_started());
        running.sync(vec![plain("alpha", &[]), plain("beta", &[])]);
        assert_eq!(drain(&queue), ["load alpha", "load beta"]);
        assert_eq!(running.status(&id("alpha")), Some(&Status::Starting));
        // The same again changes nothing.
        running.sync(vec![plain("alpha", &[]), plain("beta", &[])]);
        assert_eq!(drain(&queue), Vec::<String>::new());
        // One goes, one is allowed something else and so is loaded afresh.
        running.sync(vec![plain("alpha", &[Permission::Storage])]);
        assert_eq!(drain(&queue), ["unload beta", "load alpha"]);
        assert_eq!(running.status(&id("beta")), None);
        running.sync(Vec::new());
        assert_eq!(drain(&queue), ["unload alpha"]);
    }

    #[test]
    fn reports_move_a_plugin_along_and_late_ones_are_dropped() {
        let (mut running, _queue) = running();
        running.sync(vec![plain("alpha", &[Permission::UiPanels])]);
        running.report(Report::Running(id("alpha")));
        assert_eq!(running.status(&id("alpha")), Some(&Status::Running));
        running.report(Report::Panel(id("alpha"), "3 words".to_owned()));
        assert_eq!(
            running.panels().collect::<Vec<_>>(),
            [(&id("alpha"), "3 words")]
        );
        running.report(Report::Stopped(id("alpha"), "it trapped".to_owned()));
        assert_eq!(
            running.status(&id("alpha")),
            Some(&Status::Stopped("it trapped".to_owned()))
        );
        // After it is unloaded, what it said is not shown nor kept.
        running.sync(Vec::new());
        running.report(Report::Panel(id("alpha"), "ghost".to_owned()));
        running.report(Report::Running(id("alpha")));
        assert_eq!(running.panels().count(), 0);
        assert_eq!(running.status(&id("alpha")), None);
        // An empty panel is no panel.
        running.sync(vec![plain("alpha", &[Permission::UiPanels])]);
        running.report(Report::Panel(id("alpha"), String::new()));
        assert_eq!(running.panels().count(), 0);
    }

    #[test]
    fn messages_go_only_to_a_reader_and_once() {
        let (mut running, queue) = running();
        let message = |n: u64| Snowflake::new(n).unwrap();
        // Nobody reads: nothing is sent, nothing is remembered.
        running.sync(vec![plain("quiet", &[Permission::UiPanels])]);
        drain(&queue);
        running.feed(message(1), "hello");
        assert!(!running.reads_messages());
        assert_eq!(drain(&queue), Vec::<String>::new());
        assert!(running.seen.is_empty());

        running.sync(vec![plain("reader", &[Permission::MessagesRead])]);
        drain(&queue);
        assert!(running.reads_messages());
        running.feed(message(1), "hello");
        running.feed(message(1), "hello");
        running.feed(message(2), "");
        running.feed(message(3), "again");
        assert_eq!(drain(&queue), ["message hello", "message again"]);

        // A reader that stopped is not fed.
        running.report(Report::Stopped(id("reader"), "failed".to_owned()));
        assert!(!running.reads_messages());
        running.feed(message(4), "late");
        assert_eq!(drain(&queue), Vec::<String>::new());
    }

    #[test]
    fn what_is_handed_over_is_bounded() {
        let (mut running, queue) = running();
        running.sync(vec![plain("reader", &[Permission::MessagesRead])]);
        drain(&queue);
        running.feed(Snowflake::new(1).unwrap(), &"é".repeat(MAX_MESSAGE_BYTES));
        let Command::Message(text) = queue.try_recv().unwrap() else {
            panic!("not a message");
        };
        assert!(text.len() <= MAX_MESSAGE_BYTES);
        assert!(text.chars().all(|c| c == 'é'), "cut at a character");
        // The list of what was handed over starts again instead of growing.
        for n in 2..=u64::try_from(MAX_SEEN).unwrap() + 5 {
            running.feed(Snowflake::new(n).unwrap(), "x");
            drain(&queue);
        }
        assert!(running.seen.len() <= MAX_SEEN);
    }

    #[test]
    fn a_runner_that_is_gone_or_full_is_said_not_ignored() {
        let (mut running, queue) = running();
        drop(queue);
        running.sync(vec![plain("alpha", &[])]);
        assert!(matches!(
            running.status(&id("alpha")),
            Some(Status::Stopped(_))
        ));
        // Without a worker at all nothing is loaded either.
        let mut none = Running::default();
        assert!(!none.is_started());
        none.sync(vec![plain("alpha", &[])]);
        assert!(matches!(
            none.status(&id("alpha")),
            Some(Status::Stopped(_))
        ));
    }

    #[test]
    fn the_thread_runs_what_it_is_given_and_reports_it() {
        let tmp = TempDir::new();
        let (commands, reports) = start(None);
        let mut reports = Box::pin(reports);
        let reading = [Permission::MessagesRead, Permission::UiPanels];
        commands
            .send(Command::Load(Box::new(want(
                &tmp,
                "threaded",
                "\"messages.read\", \"ui.panels\"",
                &reading,
                SHOW,
            ))))
            .unwrap();
        commands
            .send(Command::Message("on a thread".to_owned()))
            .unwrap();
        assert_eq!(
            block_on(reports.next()),
            Some(Report::Running(id("threaded")))
        );
        assert_eq!(
            block_on(reports.next()),
            Some(Report::Panel(id("threaded"), "on a thread".to_owned()))
        );
        // Dropping the sender ends the thread, and so the stream.
        drop(commands);
        assert_eq!(block_on(reports.next()), None);
    }

    // Storage.

    fn kept_services(tmp: &TempDir) -> (PluginServices, mpsc::UnboundedReceiver<Report>) {
        let (sender, receiver) = mpsc::unbounded();
        (
            PluginServices {
                id: id("kept"),
                reports: sender,
                storage: Some(Storage::new(tmp.path().join("data").join("kept"))),
                accent: None,
            },
            receiver,
        )
    }

    #[test]
    fn a_plugin_keeps_and_reads_its_own_values() {
        let tmp = TempDir::new();
        let (mut services, _) = kept_services(&tmp);
        assert_eq!(services.storage_get("count"), Ok(None));
        services.storage_set("count", b"3").unwrap();
        assert_eq!(services.storage_get("count"), Ok(Some(b"3".to_vec())));
        services.storage_set("count", b"4").unwrap();
        assert_eq!(services.storage_get("count"), Ok(Some(b"4".to_vec())));
        services.storage_set("empty", b"").unwrap();
        assert_eq!(services.storage_get("empty"), Ok(Some(Vec::new())));
    }

    #[test]
    fn a_key_never_becomes_a_path() {
        let tmp = TempDir::new();
        let (mut services, _) = kept_services(&tmp);
        for key in [
            "../escape",
            "..\\escape",
            "/etc/passwd",
            "C:\\x",
            "a/b",
            ".",
            "..",
            "é",
        ] {
            services.storage_set(key, b"v").unwrap();
            assert_eq!(
                services.storage_get(key),
                Ok(Some(b"v".to_vec())),
                "{key:?}"
            );
        }
        assert!(services.storage_set("", b"v").is_err());
        assert!(services.storage_get("").is_err());
        // Everything is inside the plugin's own folder, and nothing outside it.
        let inside: Vec<_> = fs::read_dir(tmp.path().join("data").join("kept"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(inside.len(), 8);
        assert!(
            inside
                .iter()
                .all(|name| name.chars().all(|c| c.is_ascii_hexdigit()))
        );
        let outside: Vec<_> = fs::read_dir(tmp.path().join("data")).unwrap().collect();
        assert_eq!(outside.len(), 1);
        assert!(!tmp.path().join("escape").exists());
    }

    #[test]
    fn two_plugins_do_not_see_each_others_values() {
        let tmp = TempDir::new();
        let (mut one, _) = kept_services(&tmp);
        let (sender, _keep) = mpsc::unbounded();
        let mut two = PluginServices {
            id: id("other"),
            reports: sender,
            storage: Some(Storage::new(tmp.path().join("data").join("other"))),
            accent: None,
        };
        one.storage_set("k", b"mine").unwrap();
        assert_eq!(two.storage_get("k"), Ok(None));
    }

    #[test]
    fn storage_is_bounded_in_keys_and_in_bytes() {
        let tmp = TempDir::new();
        let (mut services, _) = kept_services(&tmp);
        for n in 0..MAX_KEYS {
            services.storage_set(&format!("k{n}"), b"v").unwrap();
        }
        assert!(services.storage_set("one too many", b"v").is_err());
        // A key already there can still be replaced.
        services.storage_set("k0", b"new").unwrap();

        let other = TempDir::new();
        let (mut services, _) = kept_services(&other);
        let chunk = vec![0_u8; 64 * 1024];
        let fits = usize::try_from(MAX_STORED_BYTES).unwrap() / chunk.len();
        for n in 0..fits {
            services.storage_set(&format!("c{n}"), &chunk).unwrap();
        }
        assert!(
            services.storage_set("more", &chunk).is_err(),
            "over the total"
        );
        // Replacing a value does not count it twice.
        services.storage_set("c0", &chunk).unwrap();
    }

    #[test]
    fn without_a_folder_there_is_no_storage_and_the_rest_is_not_offered() {
        let (sender, _keep) = mpsc::unbounded();
        let mut services = PluginServices {
            id: id("bare"),
            reports: sender,
            storage: None,
            accent: None,
        };
        assert!(services.storage_get("k").is_err());
        assert!(services.storage_set("k", b"v").is_err());
        // Sending, notifying and the network are not offered; the accent colour
        // needs no folder.
        assert!(services.send_message("hi").is_err());
        assert!(services.notify("hi").is_err());
        assert!(services.http_get("https://example.com").is_err());
        assert!(services.set_accent(0x00ff_0000).is_ok());
    }

    #[test]
    fn a_closed_window_makes_the_panel_fail_not_panic() {
        let (sender, receiver) = mpsc::unbounded();
        drop(receiver);
        let mut services = PluginServices {
            id: id("orphan"),
            reports: sender,
            storage: None,
            accent: None,
        };
        assert!(services.set_panel("hello").is_err());
    }

    #[test]
    fn what_is_offered_matches_what_the_services_do() {
        let (sender, _keep) = mpsc::unbounded();
        let mut services = PluginServices {
            id: id("probe"),
            reports: sender,
            storage: Some(Storage::new(PathBuf::from("/nonexistent/probe"))),
            accent: None,
        };
        // Not offered: the service refuses.
        assert!(!is_offered(Permission::MessagesSend) && services.send_message("x").is_err());
        assert!(!is_offered(Permission::Notifications) && services.notify("x").is_err());
        assert!(!is_offered(Permission::Network) && services.http_get("https://x").is_err());
        // Offered: the panel and the accent work, and messages are the worker's.
        assert!(is_offered(Permission::UiPanels) && services.set_panel("x").is_ok());
        assert!(is_offered(Permission::UiStyle) && services.set_accent(0).is_ok());
        assert!(is_offered(Permission::Storage));
        assert!(is_offered(Permission::MessagesRead));
    }

    #[test]
    fn reasons_are_one_bounded_line() {
        assert_eq!(one_line("first\nsecond"), "first");
        assert_eq!(one_line(""), "");
        assert_eq!(one_line(&"x".repeat(1000)).chars().count(), MAX_WORDS);
        assert_eq!(cut("héllo", 2), "h");
        assert_eq!(cut("héllo", 3), "hé");
        assert_eq!(cut("ab", 5), "ab");
    }
}
