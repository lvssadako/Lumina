//! The application's state, the messages that change it, and how it changes.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use iced::{
    Event, Subscription, Task, clipboard, event,
    futures::{StreamExt as _, stream},
    keyboard,
    widget::image,
    window,
};
use lumina_core::ExtensionId;
use lumina_discord::{
    Access, Attachment, Change, Message as Chat, ReactionEmoji, Snowflake, State, Timestamp, Token,
    User,
    cdn::{self, ImageUrl},
    gateway::{Event as GatewayEvent, MessageEdit},
    login::Method,
    oauth,
    rest::HISTORY_LIMIT,
};
use lumina_plugin::Permission;
use lumina_theme::{
    Backdrop, Color, Effects, InstalledTheme, Palette, Reload, Scheme, ThemeCatalog, ThemeReloader,
};

use crate::{
    account::{self, Account, How, Next, Progress, SignIn},
    blocking,
    compose::{self, Act, Composer, Go},
    import::{ImportForm, Request},
    keep::{self, Keeper, Opened, Vault},
    keys::{self, Shortcut, Step},
    live::{self, Live},
    look::Look,
    markdown,
    own_account::{self, Field, OwnAccount, Typed},
    paths,
    pictures::{self, Pictures},
    plugin_run, plugins, preview,
    session::{self, Session},
    settings::{PluginChoice, Settings},
    shell::{ChannelId, Page, ServerId, Shell},
    themes, watch,
};

/// Environment variable that picks the theme to start with, by id. Handy for
/// trying a theme and for taking screenshots.
pub(crate) const THEME_VAR: &str = "LUMINA_THEME";

/// The theme used when nothing else is asked for.
const DEFAULT_THEME: &str = "nocturne";

/// The name of the settings file inside the configuration folder.
const SETTINGS_FILE: &str = "settings.toml";

/// The wallpaper is prepared at most this many pixels on its longer side. A
/// little above a 1080p window; the renderer scales it to the window.
pub(crate) const BACKDROP_MAX_DIMENSION: u32 = 1920;

/// The time now, to the second, in UTC.
pub(crate) fn now() -> Timestamp {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        });
    Timestamp::from_unix_seconds(seconds)
}

/// Everything the window needs to switch to a theme.
#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub id: ExtensionId,
    pub palette: Palette,
    pub effects: Effects,
    pub backdrop: Option<Backdrop>,
    /// Why the theme is not exactly as its author made it, if it is not.
    pub problem: Option<String>,
}

/// Works out the palette and the wallpaper of a theme.
///
/// This reads and processes the wallpaper, so it runs off the interface thread.
/// It never fails: a wallpaper that cannot be used is reported in `problem`, and
/// the theme is shown with the palette from its manifest and no wallpaper, so a
/// broken theme does not leave the user without an interface.
pub(crate) fn prepare(installed: &InstalledTheme) -> Prepared {
    let theme = installed.theme();
    let mut problems = Vec::new();

    let palette = installed.effective_palette().unwrap_or_else(|error| {
        problems.push(error.to_string());
        theme.palette.clone()
    });
    let backdrop = installed
        .backdrop(BACKDROP_MAX_DIMENSION)
        .unwrap_or_else(|error| {
            // The same file usually fails both ways; say it once.
            let message = error.to_string();
            if !problems.contains(&message) {
                problems.push(message);
            }
            None
        });

    Prepared {
        id: theme.meta.id.clone(),
        palette,
        effects: theme.effects,
        backdrop,
        problem: (!problems.is_empty()).then(|| problems.join("; ")),
    }
}

/// Which theme to start with: the first of the one asked for (`LUMINA_THEME`),
/// the one the user chose last time and the default that exists, else the first
/// theme there is. An id that is malformed or no longer installed is skipped,
/// not trusted.
fn initial_theme(
    catalog: &ThemeCatalog,
    asked: Option<&str>,
    saved: Option<&str>,
) -> Option<ExtensionId> {
    [asked, saved, Some(DEFAULT_THEME)]
        .into_iter()
        .flatten()
        .filter_map(|text| ExtensionId::new(text).ok())
        .find(|id| catalog.get(id).is_some())
        .or_else(|| catalog.themes().first().map(|t| t.theme().meta.id.clone()))
}

/// Used only if there is not a single theme, which would be a bug: the
/// built-in ones are checked by the tests.
fn fallback_palette() -> Palette {
    Palette {
        background: Color::rgb(0x12, 0x12, 0x18),
        surface: Color::rgb(0x1a, 0x1a, 0x24),
        surface_raised: Color::rgb(0x24, 0x24, 0x30),
        text: Color::rgb(0xee, 0xee, 0xf4),
        text_muted: Color::rgb(0xa8, 0xa8, 0xbc),
        accent: Color::rgb(0x8b, 0x9b, 0xff),
        accent_text: Color::rgb(0x12, 0x12, 0x18),
        success: Color::rgb(0x5e, 0xe0, 0xa0),
        warning: Color::rgb(0xff, 0xcf, 0x5c),
        danger: Color::rgb(0xff, 0x6b, 0x81),
    }
}

/// How many messages with shown spoilers are remembered.
const MAX_REVEALED: usize = 1000;

/// The whole application.
#[derive(Debug)]
pub(crate) struct App {
    catalog: ThemeCatalog,
    user_dir: Option<PathBuf>,
    /// The avatars and server icons that came, and what is on its way.
    pictures: Pictures,
    /// Fetches and decodes one picture, on the thread it is called on.
    get_picture: fn(&ImageUrl) -> Result<pictures::Decoded, String>,
    /// A web address from a message that the user clicked and is being asked
    /// about: it is opened only if they say yes.
    link_asked: Option<String>,
    /// The messages whose spoilers the user showed. Bounded, and gone when the
    /// window closes.
    revealed: BTreeSet<Snowflake>,
    /// Opens a web address in the user's browser.
    open_link: fn(&str),
    /// The folder the user's plugins are looked for in.
    plugins_dir: Option<PathBuf>,
    /// The plugins found there at the last look.
    plugins: plugins::Scan,
    /// The plugins that run, and how they are going.
    running: plugin_run::Running,
    /// Where each plugin keeps its private values.
    plugin_data_dir: Option<PathBuf>,
    /// Whether what runs may not match what the user chose any more.
    plugins_changed: bool,
    /// What the user chose in earlier runs, and where it is kept (`None` when
    /// the system gives no place for it).
    settings: Settings,
    settings_file: Option<PathBuf>,
    /// Servers, channels and messages: what the connection told us. The preview
    /// feeds it with made-up events, a real connection will feed it with real
    /// ones, through the same [`Message::Gateway`].
    data: State,
    /// Where the user is and what they have not read.
    shell: Shell,
    /// Whether the user is signed in to Discord, and the sign-in under way.
    sign_in: SignIn,
    /// The operating system's credential store, once opened: `None` while it
    /// is being opened, `Err` with words if the system has none.
    vault: Option<Opened>,
    /// The token that ends the grant, kept in memory until the user signs out.
    grant: Option<Token>,
    /// Why the sign-in could not be kept for next time, or why a kept one could
    /// not be removed.
    keep_problem: Option<String>,
    /// The notice of the session tier and the consent to it.
    session: Session,
    /// Why what the session tier kept could not be removed, or kept.
    session_problem: Option<String>,
    /// The sign-in with the account's own credentials (the session tier).
    own: OwnAccount,
    /// The connection to Discord's chat that goes with that sign-in.
    live: Live,
    /// The channels whose history was asked for since the connection began, so
    /// that each is asked for once.
    asked: HashSet<ChannelId>,
    /// Why the history of a channel could not be read, to tell the user while
    /// they look at that channel.
    history_problem: Option<(ChannelId, String)>,
    /// The channels whose beginning was read: there is nothing older to ask for.
    start_reached: HashSet<ChannelId>,
    /// The channels whose older messages are being asked for right now.
    earlier_loading: HashSet<ChannelId>,
    /// Why older messages of a channel could not be read.
    earlier_problem: Option<(ChannelId, String)>,
    /// The message box of the session tier, with the request under way.
    composer: Composer,
    /// The theme the user chose, which may still be being prepared.
    active: Option<ExtensionId>,
    /// The theme being prepared in the background, if any.
    switching: Option<ExtensionId>,
    /// What the window is drawn with: the theme's own look, with the accent
    /// colour a plugin asked for if that reads on the theme.
    look: Look,
    /// The theme's own look.
    theme_look: Look,
    /// The accent colour `look` was made with, so that a change is noticed.
    styled_with: Option<u32>,
    backdrop: Option<image::Handle>,
    /// Why the active theme is not exactly as made, to show in Settings.
    problem: Option<String>,
    /// The "import a wallpaper" form in Settings.
    import: ImportForm,
    /// Watches the folder of the active theme, if it is one of the user's, so
    /// that edits show up without restarting.
    reloader: Option<ThemeReloader>,
    /// Why the last edit of the active theme could not be applied.
    reload_error: Option<String>,
    /// What the themes folder looked like at the last scan.
    folder_state: themes::FolderState,
}

/// How a channel stands for reading further back, drawn above its messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Earlier<'a> {
    /// Nothing to say: no messages yet, not the account of the session tier, or
    /// the connection is down.
    Nothing,
    /// Older messages can be asked for.
    Offer,
    /// They are being asked for.
    Loading,
    /// They could not be read, for this reason.
    Failed(&'a str),
    /// The beginning of the channel is on screen.
    Start,
    /// The channel holds as many messages as Lumina ever keeps of one.
    Full,
}

/// What became of the accent colour a plugin asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PluginAccent {
    /// The window is drawn with it.
    Used,
    /// It is too close to the theme's background and panels to be read, so the
    /// theme's own accent stays.
    TooFaint,
}

/// Something that happened.
#[derive(Debug, Clone)]
pub(crate) enum Message {
    Back,
    Forward,
    Open(Page),
    /// A channel was chosen in the sidebar.
    OpenChannel(ServerId, ChannelId),
    CyclePresence,
    /// Something happened on the connection (or in the made-up preview that
    /// stands in for it).
    Gateway(GatewayEvent),
    SelectTheme(ExtensionId),
    /// A theme finished preparing.
    ThemeReady(Box<Prepared>),
    /// The path field of the import form changed.
    ImportPathEdited(String),
    /// The name field of the import form changed.
    ImportNameEdited(String),
    /// A colour scheme was chosen in the import form.
    ImportSchemeChosen(Scheme),
    /// The import form was submitted.
    ImportSubmitted,
    /// An import ended: the id of the new theme, or why it failed.
    Imported(Result<ExtensionId, String>),
    /// A file was dropped on the window.
    FileDropped(PathBuf),
    /// Time to look at the theme in use and at the themes folder for changes.
    CheckFiles,
    /// The user asked to sign in with Discord.
    SignInPressed,
    /// The user asked to stop the sign-in that waits for the browser.
    SignInCancelled,
    /// The sign-in under way reported something.
    SignInProgress(Progress),
    /// The user asked to copy the address of Discord's sign-in page.
    CopyAddress,
    /// The user asked to sign out.
    SignOutPressed,
    /// Discord was asked to end the grant of a sign-in and the kept token was
    /// removed: `Err` has the words to tell the user.
    Revoked(Result<(), String>),
    /// The credential store of the system was opened, or could not be.
    VaultOpened(Opened),
    /// The user chose whether to stay signed in on this computer.
    KeepToggled(bool),
    /// The kept sign-in was removed because the user chose not to keep it:
    /// `Err` has the words to tell the user.
    Forgotten(Result<(), String>),
    /// The user asked to read the notice of the session tier.
    SessionNoticeRequested,
    /// The user pressed the button that accepts the notice.
    SessionAccepted,
    /// The user pressed Cancel on the notice.
    SessionDeclined,
    /// The user turned the session tier off.
    SessionTurnedOff,
    /// What the session tier kept was removed: `Err` has the words to tell the
    /// user.
    SessionForgotten(Result<(), String>),
    /// The user asked to sign in with their own account.
    OwnStarted,
    /// The user typed in a field of that sign-in's form.
    OwnEdited(Field, Typed),
    /// The user pressed the button of the step of that sign-in.
    OwnSubmitted,
    /// The user chose how to give the second-factor code.
    OwnMethodChosen(Method),
    /// The user asked for the code to be sent by text message.
    OwnTextRequested,
    /// The user closed the form.
    OwnCancelled,
    /// A request of that sign-in came back.
    OwnUpdate(own_account::Update),
    /// The user asked to sign out of their own account.
    OwnSignedOut,
    /// Something happened on the connection to Discord's chat, which the run
    /// of that number started.
    Live(u64, live::Report),
    /// The newest messages of a channel arrived, or why they could not.
    History(u64, ChannelId, Result<Vec<Chat>, String>),
    /// The user asked to try again to read the messages of the channel open.
    HistoryRetry,
    /// The user asked for older messages of the channel open.
    LoadEarlier,
    /// Older messages of a channel arrived, or why they could not.
    EarlierHistory(u64, ChannelId, Result<Vec<Chat>, String>),
    /// A direct conversation was chosen in the sidebar of Home.
    OpenDirect(ChannelId),
    /// A picture that was asked for came, or why it did not.
    PictureArrived(ImageUrl, Result<pictures::Decoded, String>),
    /// The user turned showing pictures from Discord on or off.
    PicturesToggled(bool),
    /// The user clicked a web address in a message.
    LinkClicked(String),
    /// The user said to open the address they were asked about.
    LinkOpen,
    /// The user said not to open it.
    LinkDismissed,
    /// The user clicked a spoiler: the spoilers of that message are shown.
    Reveal(Snowflake),
    /// The user turned a plugin on or off.
    PluginEnabled(ExtensionId, bool),
    /// The user granted a plugin a permission, or took it back.
    PluginPermission(ExtensionId, Permission, bool),
    /// The user asked to look at the plugins folder again.
    PluginsRescan,
    /// A plugin that runs reported something.
    PluginReport(plugin_run::Report),
    /// The user typed in the message box. What they typed prints as nothing.
    ComposerEdited(Typed),
    /// The user pressed to send what is in the message box (or to save an edit).
    ComposerSubmitted,
    /// The user gave up on the reply or the edit.
    ComposerCancelled,
    /// The user pressed on a message to see what can be done with it.
    Picked(Snowflake),
    /// The user chose to answer a message.
    ReplyChosen(Snowflake),
    /// The user chose to edit one of their own messages.
    EditChosen(Snowflake),
    /// The user chose to delete one of their own messages, and is asked.
    DeleteAsked(Snowflake),
    /// The user said yes to deleting it.
    DeleteConfirmed,
    /// The user said no.
    DeleteDeclined,
    /// The user pressed an emoji, under a message or among the quick ones.
    ReactionPressed(Snowflake, ReactionEmoji),
    /// A request that writes came back: it worked (with the message, for a
    /// message that was sent or edited) or why it did not.
    Written(Act, Box<Result<Option<Chat>, compose::Failure>>),
    /// A key was pressed that means something.
    Shortcut(Shortcut),
}

impl App {
    /// Loads the themes and builds the first state. Returns the work to do next:
    /// preparing the wallpaper of the starting theme.
    pub(crate) fn boot() -> (Self, Task<Message>) {
        let user_dir = paths::user_themes_dir();
        let catalog = themes::load_catalog(user_dir.as_deref());
        themes::log_catalog(&catalog, user_dir.as_deref());

        let settings_file = paths::user_config_dir().map(|dir| dir.join(SETTINGS_FILE));
        let settings = settings_file
            .as_deref()
            .map_or_default(Settings::load_or_default);

        let asked = std::env::var(THEME_VAR).ok();
        let active = initial_theme(
            &catalog,
            asked.as_deref(),
            settings.theme().map(ExtensionId::as_str),
        );
        tracing::info!(
            theme = active.as_ref().map_or("none", ExtensionId::as_str),
            saved = settings.theme().map_or("none", ExtensionId::as_str),
            "starting theme"
        );
        let (mut app, task) = Self::with(catalog, active);
        app.start_preview(now());
        app.folder_state = themes::folder_state(user_dir.as_deref());
        app.user_dir = user_dir;
        app.plugins_dir = paths::user_plugins_dir();
        app.plugin_data_dir = paths::user_config_dir().map(|dir| dir.join("plugin-data"));
        app.look_for_plugins();
        app.session = Session::new(settings.session_consent());
        app.settings = settings;
        app.settings_file = settings_file;
        app.watch_active();
        // Opening the store can take a while; a kept sign-in is restored when
        // it is open.
        let opening = Task::future(async { Message::VaultOpened(keep::open().await) });
        (app, Task::batch([task, opening]))
    }

    /// The state for `catalog`, starting on `active`, with no servers yet.
    fn with(catalog: ThemeCatalog, active: Option<ExtensionId>) -> (Self, Task<Message>) {
        // Show the manifest palette straight away; the extracted one and the
        // wallpaper follow when they are ready.
        let first = active.as_ref().and_then(|id| catalog.get(id));
        let look = first.map_or_else(
            || Look::new(&fallback_palette(), Effects::default(), false),
            |t| Look::new(&t.theme().palette, t.theme().effects, false),
        );
        let task = first.map(prepare_in_background);
        let app = Self {
            catalog,
            user_dir: None,
            pictures: Pictures::default(),
            get_picture: pictures::fetch_from_discord,
            link_asked: None,
            revealed: BTreeSet::new(),
            open_link: account::open_in_browser,
            plugins_dir: None,
            plugins: plugins::Scan::default(),
            running: plugin_run::Running::default(),
            plugin_data_dir: None,
            plugins_changed: true,
            settings: Settings::default(),
            settings_file: None,
            data: State::default(),
            shell: Shell::new(),
            sign_in: SignIn::default(),
            vault: None,
            grant: None,
            keep_problem: None,
            session: Session::default(),
            session_problem: None,
            own: OwnAccount::default(),
            live: Live::default(),
            asked: HashSet::new(),
            history_problem: None,
            start_reached: HashSet::new(),
            earlier_loading: HashSet::new(),
            earlier_problem: None,
            composer: Composer::default(),
            switching: active.clone(),
            active,
            theme_look: look.clone(),
            look,
            styled_with: None,
            backdrop: None,
            problem: None,
            import: ImportForm::default(),
            reloader: None,
            reload_error: None,
            folder_state: Vec::new(),
        };
        (app, task.unwrap_or_else(Task::none))
    }

    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.dispatch(message);
        // Whatever just happened may have changed the channel the message box is
        // for.
        let open = self
            .open_channel_now()
            .and_then(|open| Snowflake::new(open.0));
        self.composer.watch(open);
        // Or put a channel on screen whose
        // messages were never asked for.
        let history = self.history_wanted();
        // Or changed which plugins are to run, or what is on screen for them.
        let plugins = self.plugins_wanted();
        self.feed_plugins();
        // Or put avatars and icons on screen that were never asked for.
        let pictures = self.pictures_wanted();
        // Or a plugin asked for another accent colour, or lost the one it had.
        if self.running.accent() != self.styled_with {
            self.restyle();
        }
        Task::batch(
            [task]
                .into_iter()
                .chain(history)
                .chain(plugins)
                .chain([pictures]),
        )
    }

    fn dispatch(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Back => self.step_through(Shell::back),
            Message::Forward => self.step_through(Shell::forward),
            Message::CyclePresence => self.shell.cycle_presence(),
            Message::Gateway(event) => self.gateway_event(&event),
            Message::Open(page) => {
                self.link_asked = None;
                if let Err(error) = self.shell.open(page) {
                    tracing::warn!(%error, "ignoring a request to open a page");
                }
            }
            Message::OpenChannel(server, channel) => self.open_channel(server, channel),
            Message::SelectTheme(id) => return self.select_theme(&id),
            Message::ThemeReady(prepared) => self.apply(*prepared),
            Message::ImportPathEdited(path) => self.import.set_path(path),
            Message::ImportNameEdited(name) => self.import.set_name(name),
            Message::ImportSchemeChosen(scheme) => self.import.set_scheme(scheme),
            Message::ImportSubmitted => return self.start_import(),
            Message::Imported(result) => return self.finish_import(result),
            Message::CheckFiles => return self.check_files(),
            Message::SignInPressed => return self.sign_in_pressed(oauth::client_id()),
            Message::SignInCancelled => self.sign_in.cancel(),
            Message::SignInProgress(progress) => return self.sign_in_progress(progress),
            Message::CopyAddress => {
                if let Some(address) = self.sign_in.address() {
                    return clipboard::write(address.to_owned());
                }
            }
            Message::SignOutPressed => return self.sign_out(),
            Message::Revoked(result) => self.revoked(result),
            Message::VaultOpened(opened) => return self.vault_opened(opened, oauth::client_id()),
            Message::KeepToggled(keep) => return self.keep_toggled(keep),
            Message::Forgotten(result) => self.forgotten(result),
            Message::SessionNoticeRequested => {
                self.session.read_notice();
            }
            Message::SessionAccepted => self.session_accepted(),
            Message::SessionDeclined => self.session.decline(),
            Message::SessionTurnedOff => return self.session_turned_off(),
            Message::SessionForgotten(result) => self.session_problem = result.err(),
            Message::OwnStarted => self.own_started(),
            Message::OwnEdited(field, text) => self.own.edit(field, text),
            Message::OwnSubmitted => {
                let job = self.own.submit();
                return Self::own_job(job);
            }
            Message::OwnMethodChosen(method) => self.own.choose(method),
            Message::OwnTextRequested => {
                let job = self.own.request_text();
                return Self::own_job(job);
            }
            Message::OwnCancelled => self.own.cancel(),
            Message::OwnUpdate(update) => return self.own_update(update),
            Message::OwnSignedOut => return self.own_signed_out(),
            Message::Live(run, report) => self.live_report(run, report),
            Message::History(run, channel, result) => self.history_arrived(run, channel, result),
            Message::HistoryRetry => self.history_retry(),
            Message::LoadEarlier => return self.load_earlier(),
            Message::EarlierHistory(run, channel, result) => {
                self.earlier_arrived(run, channel, result);
            }
            Message::OpenDirect(channel) => self.open_direct(channel),
            Message::ComposerEdited(text) => self.composer.typed(text.as_str().to_owned()),
            Message::ComposerSubmitted => return self.compose_submitted(),
            Message::ComposerCancelled => self.composer.cancel(),
            Message::Picked(message) => self.message_picked(message),
            Message::ReplyChosen(message) => return self.reply_chosen(message),
            Message::EditChosen(message) => return self.edit_chosen(message),
            Message::DeleteAsked(message) => self.delete_asked(message),
            Message::DeleteConfirmed => return self.delete_confirmed(),
            Message::DeleteDeclined => self.composer.decline_delete(),
            Message::ReactionPressed(message, emoji) => {
                return self.reaction_pressed(message, &emoji);
            }
            Message::Written(act, result) => self.written(act, *result),
            Message::PictureArrived(url, result) => self.pictures.arrived(&url, result),
            Message::PicturesToggled(on) => self.pictures_toggled(on),
            Message::LinkClicked(address) => self.link_clicked(address),
            Message::LinkOpen => self.link_open(),
            Message::LinkDismissed => self.link_asked = None,
            Message::Reveal(message) => self.reveal(message),
            Message::PluginEnabled(id, on) => self.plugin_enabled(&id, on),
            Message::PluginPermission(id, permission, on) => {
                self.plugin_permission(&id, permission, on);
            }
            Message::PluginsRescan => self.look_for_plugins(),
            Message::PluginReport(report) => self.running.report(report),
            Message::Shortcut(shortcut) => return self.run_shortcut(shortcut),
            Message::FileDropped(file) => {
                let _ = self.shell.open(Page::Settings);
                self.import.drop_file(&file);
            }
        }
        // The notice is only ever answered where it is shown: leaving Settings
        // is the same as Cancel.
        if self.session.is_reading() && self.shell.page() != Page::Settings {
            self.session.decline();
        }
        Task::none()
    }

    /// The user pressed the button that accepts the notice. It counts only if
    /// the notice is on screen, and it is remembered for the next run.
    fn session_accepted(&mut self) {
        let Some(consent) = self.session.accept(session::unix_now()) else {
            return;
        };
        self.session_problem = None;
        if self.settings.set_session_consent(Some(&consent)) {
            self.save_settings("that the notice was accepted");
        }
    }

    /// The user turned the session tier off: the consent goes, so does the
    /// sign-in with it (the session ends at Discord) and whatever the tier kept.
    fn session_turned_off(&mut self) -> Task<Message> {
        self.session.revoke();
        if self.settings.set_session_consent(None) {
            self.save_settings("that the notice was not accepted");
        }
        let was_signed_in = self.own.is_signed_in();
        let token = self.own.reset();
        if was_signed_in {
            self.back_to_preview();
        }
        self.leave_own_account(token)
    }

    /// What the session tier keeps: its token goes to the credential store only
    /// if the user wants to stay signed in.
    fn own_keeper(&self) -> Keeper {
        Keeper::session(self.keeper_vault(), self.settings.keep_signed_in())
    }

    /// Opens the form of the sign-in with the account's own credentials. Only
    /// with the consent on record, and only if nothing else is signed in.
    fn own_started(&mut self) {
        if self.session.consent().is_none() || !self.sign_in.can_start() {
            return;
        }
        let _ = self.own.begin();
    }

    /// Sends the request of a step, if there is one.
    fn own_job(job: Option<own_account::Job>) -> Task<Message> {
        job.map_or_else(Task::none, |job| {
            Task::future(own_account::run(job)).map(Message::OwnUpdate)
        })
    }

    /// Takes in what a request of the session tier's sign-in came to.
    fn own_update(&mut self, update: own_account::Update) -> Task<Message> {
        match self.own.update(update) {
            own_account::Next::Nothing => Task::none(),
            own_account::Next::Finish(token) => {
                let keeper = self.own_keeper();
                Task::future(own_account::finish(token, keeper)).map(Message::OwnUpdate)
            }
            own_account::Next::Signed(account) => {
                self.own_signed_in(*account);
                self.start_live()
            }
        }
    }

    /// Replaces the made-up preview with the account that signed in with its own
    /// credentials.
    fn own_signed_in(&mut self, account: own_account::Loaded) {
        let own_account::Loaded {
            user,
            guilds,
            not_kept,
            token: _,
        } = account;
        tracing::info!(
            servers = guilds.len(),
            "signed in with the account's own credentials (session tier)"
        );
        let kept = self.own_keeper().keeps() && not_kept.is_none();
        self.session_problem = not_kept;
        if self.settings.set_saved_session(kept) {
            self.save_settings("whether the session tier's sign-in is kept");
        }
        self.shell = Shell::new();
        self.pictures.clear();
        let _ = self.data.sign_in(user, guilds);
        self.shell.sync(&self.data);
        let _ = self.shell.open(Page::Settings);
    }

    /// The user signed out of their own account.
    fn own_signed_out(&mut self) -> Task<Message> {
        let Some(token) = self.own.sign_out() else {
            return Task::none();
        };
        self.back_to_preview();
        self.leave_own_account(Some(token))
    }

    /// Forgets what the session tier kept and ends its session at Discord,
    /// without blocking the interface.
    fn leave_own_account(&mut self, token: Option<Token>) -> Task<Message> {
        if self.settings.set_saved_session(false) {
            self.save_settings("that no session sign-in is kept");
        }
        // Forgetting does not depend on the wish to stay signed in.
        let keeper = Keeper::session(self.keeper_vault(), false);
        Task::future(own_account::leave(token, keeper)).map(Message::SessionForgotten)
    }

    /// Brings the made-up preview back in place of an account.
    fn back_to_preview(&mut self) {
        // Ends the connection first: what it still reports is then ignored.
        self.live.stop();
        self.forget_history();
        self.composer.reset();
        self.pictures.clear();
        let _ = self.data.sign_out();
        self.shell = Shell::new();
        self.start_preview(now());
        let _ = self.shell.open(Page::Settings);
    }

    /// What the window listens to besides its own widgets: files dropped on it,
    /// shortcut keys and a clock, which runs while the theme in use is one of the
    /// user's (to notice edits) or Settings is open (to notice new themes).
    pub(crate) fn subscription(&self) -> Subscription<Message> {
        let input = event::listen_with(|event, status, _window| input_event(event, status));
        if self.is_watching() || self.shell.page() == Page::Settings {
            let clock = Subscription::run(watch::theme_ticks).map(|()| Message::CheckFiles);
            Subscription::batch([input, clock])
        } else {
            input
        }
    }

    /// Fills the window with the made-up session of [`preview`], as `now`: every
    /// event goes through [`Message::Gateway`] like a real one would. This is
    /// not [`update`](Self::update), which would mark pictures as asked for and
    /// hand back the tasks that ask: here there is nobody to run them.
    fn start_preview(&mut self, now: Timestamp) {
        for event in preview::events(now) {
            let _ = self.dispatch(Message::Gateway(event));
        }
        preview::mark_unread(&mut self.shell);
    }

    /// What to do with the tokens a sign-in grants.
    fn keeper(&self) -> Keeper {
        Keeper::new(self.keeper_vault(), self.settings.keep_signed_in())
    }

    /// The user pressed "Sign in": with the kept sign-in if there is one, else
    /// in the browser.
    fn sign_in_pressed(&mut self, client: Option<Snowflake>) -> Task<Message> {
        if self.own.is_active() {
            self.sign_in.fail(
                "You are using your own account. Sign out of it before signing in with \
                 Discord's official page.",
            );
            return Task::none();
        }
        let how = if self.settings.keep_signed_in() && self.settings.has_saved_sign_in() {
            How::FromSaved
        } else {
            How::InBrowser
        };
        self.start_sign_in(client, how)
    }

    /// Starts signing in as the application `client` registered with Discord,
    /// if there is one.
    fn start_sign_in(&mut self, client: Option<Snowflake>, how: How) -> Task<Message> {
        let Some(client) = client else {
            self.sign_in.fail(
                "Signing in is not available yet: the application that Discord needs for it \
                 has not been registered.",
            );
            return Task::none();
        };
        let cancel = match how {
            How::InBrowser => self.sign_in.begin(),
            How::FromSaved => self
                .sign_in
                .begin_restore()
                .then(lumina_discord::connection::Cancel::new),
        };
        let Some(cancel) = cancel else {
            return Task::none();
        };
        self.keep_problem = None;
        let keeper = self.keeper();
        // The thread starts when the stream is first read, which is when the
        // window runs this task.
        Task::run(
            stream::once(async move { account::start(client, cancel, how, keeper) }).flatten(),
            Message::SignInProgress,
        )
    }

    /// The credential store is open (or there is none): if the last run kept a
    /// sign-in, signs in with it.
    fn vault_opened(&mut self, opened: Opened, client: Option<Snowflake>) -> Task<Message> {
        let usable = opened.0.is_ok();
        self.vault = Some(opened);
        // The session tier's kept sign-in comes back only if the notice was
        // accepted, and the same choice to stay signed in applies.
        if usable
            && self.settings.keep_signed_in()
            && self.settings.has_saved_session()
            && self.session.consent().is_some()
            && self.own.restoring()
        {
            let keeper = self.own_keeper();
            return Task::future(own_account::restore(keeper)).map(Message::OwnUpdate);
        }
        let restorable =
            self.settings.keep_signed_in() && self.settings.has_saved_sign_in() && usable;
        if restorable && client.is_some() {
            self.start_sign_in(client, How::FromSaved)
        } else {
            Task::none()
        }
    }

    /// The user chose whether to stay signed in. Choosing not to removes what
    /// was kept at once; choosing to stay takes effect at the next sign-in.
    fn keep_toggled(&mut self, keep: bool) -> Task<Message> {
        if self.settings.set_keep_signed_in(keep) {
            self.save_settings("the choice to stay signed in");
        }
        if keep {
            return Task::none();
        }
        if self.settings.set_saved_sign_in(false) {
            self.save_settings("that no sign-in is kept");
        }
        let keeper = self.keeper();
        Task::future(async move { Message::Forgotten(account::forget_saved(keeper).await) })
    }

    /// Takes in how removing the kept sign-in went.
    fn forgotten(&mut self, result: Result<(), String>) {
        self.keep_problem = result.err();
    }

    /// Takes in what the sign-in under way reported.
    fn sign_in_progress(&mut self, progress: Progress) -> Task<Message> {
        match &progress {
            Progress::NotKept(words) => self.keep_problem = Some(words.clone()),
            // A kept sign-in that is gone or no longer good is not kept.
            Progress::Finished(Err(account::Stop::Expired | account::Stop::NothingSaved))
                if self.settings.set_saved_sign_in(false) =>
            {
                self.save_settings("that no sign-in is kept");
            }
            _ => {}
        }
        match self.sign_in.progress(progress) {
            Next::Nothing => Task::none(),
            Next::SignIn(account) => {
                self.signed_in(*account);
                Task::none()
            }
            Next::Revoke(token) => self.end_grant(token),
        }
    }

    /// Replaces the made-up preview with the account that signed in.
    fn signed_in(&mut self, account: Account) {
        let Account {
            user,
            guilds,
            revocable,
        } = account;
        tracing::info!(
            servers = guilds.len(),
            "signed in with Discord's official APIs"
        );
        self.grant = Some(revocable);
        let kept = self.keeper().keeps() && self.keep_problem.is_none();
        if self.settings.set_saved_sign_in(kept) {
            self.save_settings("whether a sign-in is kept");
        }
        // Nothing of the preview may stay: the places it had do not exist.
        self.shell = Shell::new();
        self.pictures.clear();
        let _ = self.data.sign_in(user, guilds);
        self.shell.sync(&self.data);
        let _ = self.shell.open(Page::Settings);
    }

    /// Signs out: forgets the account, goes back to the preview, and asks
    /// Discord to end the grant.
    fn sign_out(&mut self) -> Task<Message> {
        let Some(token) = self.forget_account() else {
            return Task::none();
        };
        self.end_grant(token)
    }

    /// Removes the kept sign-in and asks Discord to end the grant behind
    /// `token`, without blocking the interface.
    fn end_grant(&mut self, token: Token) -> Task<Message> {
        if self.settings.set_saved_sign_in(false) {
            self.save_settings("that no sign-in is kept");
        }
        let Some(client) = oauth::client_id() else {
            return Task::none();
        };
        // Forgetting does not depend on the wish to stay signed in: nothing
        // may stay behind after signing out.
        let keeper = self.keeper();
        Task::future(
            async move { Message::Revoked(account::sign_out(client, token, keeper).await) },
        )
    }

    fn keeper_vault(&self) -> Option<Vault> {
        self.vault
            .as_ref()
            .and_then(|opened| opened.0.as_ref().ok())
            .cloned()
    }

    /// Forgets the account and brings the preview back. Gives the token that
    /// ends the grant; `None` if the user was not signed in.
    fn forget_account(&mut self) -> Option<Token> {
        if !self.sign_in.sign_out() {
            return None;
        }
        self.keep_problem = None;
        self.pictures.clear();
        let _ = self.data.sign_out();
        self.shell = Shell::new();
        self.start_preview(now());
        let _ = self.shell.open(Page::Settings);
        self.grant.take()
    }

    /// Takes in how asking Discord to end a grant went.
    fn revoked(&mut self, result: Result<(), String>) {
        if let Err(words) = result {
            // Only if nothing else is going on: a new sign-in is more important.
            self.sign_in.fail(words);
        }
    }

    /// Opens the connection to Discord's chat for the account that just signed
    /// in with its own credentials. The window keeps showing the servers that
    /// the sign-in listed until the connection says more.
    fn start_live(&mut self) -> Task<Message> {
        let Some(token) = self.own.token().cloned() else {
            return Task::none();
        };
        self.forget_history();
        let (run, cancel) = self.live.begin();
        // The thread starts when the stream is first read, which is when the
        // window runs this task.
        Task::run(live::start(token, cancel), move |report| {
            Message::Live(run, report)
        })
    }

    /// Takes in what the connection to Discord's chat reported.
    fn live_report(&mut self, run: u64, report: live::Report) {
        let Some(event) = self.live.accept(run, report) else {
            return;
        };
        if matches!(event, GatewayEvent::Ready(_)) {
            // A new session: what was asked of the old one is gone with it.
            self.forget_history();
        }
        self.gateway_event(&event);
    }

    /// Looks at the plugins folder again.
    fn look_for_plugins(&mut self) {
        self.plugins = plugins::scan(self.plugins_dir.as_deref(), &plugins::current_version());
        self.plugins_changed = true;
        tracing::info!(
            found = self.plugins.installed.len(),
            skipped = self.plugins.skipped.len(),
            folder = self
                .plugins_dir
                .as_deref()
                .map_or_else(|| "none".to_owned(), paths::display),
            "looked for plugins"
        );
    }

    /// The user turned a plugin on or off. One that is not there, or cannot be
    /// turned on, is left as it is.
    fn plugin_enabled(&mut self, id: &ExtensionId, on: bool) {
        let Some(found) = self.plugins.get(id) else {
            return;
        };
        if on && found.problem.is_some() {
            return;
        }
        if self.settings.set_plugin_enabled(id, on) {
            self.plugins_changed = true;
            self.save_settings("which plugins are on");
        }
    }

    /// The user granted a plugin a permission, or took it back. Only what its
    /// manifest asks for can be granted.
    fn plugin_permission(&mut self, id: &ExtensionId, permission: Permission, on: bool) {
        let Some(found) = self.plugins.get(id) else {
            return;
        };
        if on && !found.manifest.permissions.requested.contains(&permission) {
            return;
        }
        if self.settings.set_plugin_permission(id, permission, on) {
            self.plugins_changed = true;
            self.save_settings("what plugins may do");
        }
    }

    /// The plugins that are to run: the ones turned on that can be, each with
    /// what the user allowed it and nothing more.
    fn wanted_plugins(&self) -> Vec<plugin_run::Want> {
        self.plugins
            .installed
            .iter()
            .filter(|found| found.problem.is_none())
            .filter_map(|found| {
                let choice = self.settings.plugin(found.id());
                choice.enabled.then(|| plugin_run::Want {
                    folder: found.folder.clone(),
                    manifest: found.manifest.clone(),
                    allowed: choice
                        .granted
                        .intersection(&found.manifest.permissions.requested)
                        .copied()
                        .collect(),
                })
            })
            .collect()
    }

    /// Makes what runs match what the user chose, if that may have changed.
    /// Starts the thread of the plugins when the first one is to run.
    fn plugins_wanted(&mut self) -> Option<Task<Message>> {
        if !std::mem::take(&mut self.plugins_changed) {
            return None;
        }
        let wanted = self.wanted_plugins();
        let mut start = None;
        if !self.running.is_started() && !wanted.is_empty() {
            let (commands, reports) = plugin_run::start(self.plugin_data_dir.clone());
            self.running.attach(commands);
            start = Some(Task::run(reports, Message::PluginReport));
        }
        self.running.sync(wanted);
        start
    }

    /// Hands the text of the messages on screen to the plugins allowed to read
    /// it. Only the channel that is open counts as on screen.
    fn feed_plugins(&mut self) {
        if !self.running.reads_messages() {
            return;
        }
        let Some(channel) = self
            .open_channel_now()
            .and_then(|open| Snowflake::new(open.0))
        else {
            return;
        };
        for message in self.data.messages(channel).filter(|m| !m.is_system()) {
            self.running.feed(message.id, &message.content);
        }
    }

    /// The history of the channel on screen, if it has not been asked for yet:
    /// only for the account of the session tier, and only once the connection
    /// has told which channels there are.
    fn history_wanted(&mut self) -> Option<Task<Message>> {
        if !self.own.is_signed_in() || !self.live.status().is_online() {
            return None;
        }
        let channel = self.open_channel_now()?;
        let id = Snowflake::new(channel.0)?;
        let token = self.own.token()?.clone();
        if !self.asked.insert(channel) {
            return None;
        }
        let run = self.live.run();
        Some(
            Task::future(own_account::history(token, id, None))
                .map(move |result| Message::History(run, channel, result)),
        )
    }

    /// Forgets what was asked of Discord about messages: a new connection, or
    /// none, starts over.
    fn forget_history(&mut self) {
        self.asked.clear();
        self.history_problem = None;
        self.start_reached.clear();
        self.earlier_loading.clear();
        self.earlier_problem = None;
    }

    /// How a channel stands for reading further back, to draw above its messages.
    pub(crate) fn earlier(&self, channel: ChannelId) -> Earlier<'_> {
        let Some(id) = Snowflake::new(channel.0) else {
            return Earlier::Nothing;
        };
        if !self.own.is_signed_in() || self.data.earliest(id).is_none() {
            return Earlier::Nothing;
        }
        if self.earlier_loading.contains(&channel) {
            return Earlier::Loading;
        }
        if let Some((_, words)) = self
            .earlier_problem
            .as_ref()
            .filter(|(known, _)| *known == channel)
        {
            return Earlier::Failed(words);
        }
        if self.start_reached.contains(&channel) {
            Earlier::Start
        } else if self.data.is_full(id) {
            Earlier::Full
        } else if self.live.status().is_online() {
            Earlier::Offer
        } else {
            Earlier::Nothing
        }
    }

    /// The user asked for the messages older than the ones shown.
    fn load_earlier(&mut self) -> Task<Message> {
        let Some(channel) = self.open_channel_now() else {
            return Task::none();
        };
        // Only when the window offers it: a press that arrives late (the
        // answer came meanwhile) asks for nothing.
        if !matches!(self.earlier(channel), Earlier::Offer | Earlier::Failed(_)) {
            return Task::none();
        }
        let Some(id) = Snowflake::new(channel.0) else {
            return Task::none();
        };
        let (Some(before), Some(token)) = (self.data.earliest(id), self.own.token().cloned())
        else {
            return Task::none();
        };
        self.earlier_problem = None;
        self.earlier_loading.insert(channel);
        let run = self.live.run();
        Task::future(own_account::history(token, id, Some(before)))
            .map(move |result| Message::EarlierHistory(run, channel, result))
    }

    /// Takes in older messages of a channel.
    fn earlier_arrived(&mut self, run: u64, channel: ChannelId, result: Result<Vec<Chat>, String>) {
        if run != self.live.run() || !self.own.is_signed_in() {
            return;
        }
        self.earlier_loading.remove(&channel);
        let Some(id) = Snowflake::new(channel.0) else {
            return;
        };
        match result {
            Ok(messages) => {
                self.earlier_problem = None;
                self.note_page(channel, messages.len());
                let _ = self.data.add_history(id, &messages);
            }
            Err(words) => self.earlier_problem = Some((channel, words)),
        }
    }

    /// A page of history that is shorter than asked for is the beginning of the
    /// channel. (One that had a message Lumina could not read looks shorter than
    /// it was; the older messages then wait for the next connection.)
    fn note_page(&mut self, channel: ChannelId, count: usize) {
        if count < HISTORY_LIMIT {
            self.start_reached.insert(channel);
        }
    }

    /// The channel on screen, if the page shows one: the one open in the server,
    /// or the conversation open on Home.
    fn open_channel_now(&self) -> Option<ChannelId> {
        match self.shell.page() {
            Page::Server(server) => self.shell.channel(server),
            Page::Home => self.shell.home_channel(),
            Page::Settings => None,
        }
    }

    /// Takes in the history of a channel.
    fn history_arrived(&mut self, run: u64, channel: ChannelId, result: Result<Vec<Chat>, String>) {
        // The answer of an account that has since signed out, or of a session
        // that has since been replaced, is not wanted.
        if run != self.live.run() || !self.own.is_signed_in() {
            return;
        }
        let Some(id) = Snowflake::new(channel.0) else {
            return;
        };
        match result {
            Ok(messages) => {
                self.history_problem = None;
                self.note_page(channel, messages.len());
                let _ = self.data.add_history(id, &messages);
            }
            Err(words) => self.history_problem = Some((channel, words)),
        }
    }

    /// The user asked to read the messages of the channel open again.
    fn history_retry(&mut self) {
        if let Some(channel) = self.open_channel_now() {
            self.asked.remove(&channel);
            self.history_problem = None;
        }
    }

    /// Takes in something that happened on the connection.
    fn gateway_event(&mut self, event: &GatewayEvent) {
        match self.data.apply(event) {
            Change::Session | Change::Guild(_) => self.shell.sync(&self.data),
            Change::Direct(_) => self.shell.sync_direct(&self.data),
            Change::Messages(channel) => {
                // A message in a conversation moves it to the top of the list.
                let direct = self.data.direct_channel(channel).is_some();
                if direct {
                    self.shell.sync_direct(&self.data);
                }
                if let GatewayEvent::MessageCreate(message) = event {
                    let me = self.data.me();
                    // What the user wrote themselves, from another device, is
                    // not news to them.
                    let by_you = me.is_some_and(|me| me.id == message.author.id);
                    // Everything said to you in a direct conversation is for
                    // you, as Discord counts it.
                    let mentions_you = direct || me.is_some_and(|me| message.mentions(me.id));
                    if !by_you {
                        self.shell
                            .note_message(ChannelId(channel.get()), mentions_you);
                    }
                }
            }
            Change::Nothing => {}
        }
    }

    /// Whether the user can write to the channel on screen: only the account of
    /// the session tier, only while its connection to Discord's chat is up, and
    /// never in the preview or with the official sign-in. Everything that writes
    /// asks this first.
    pub(crate) fn can_write(&self) -> bool {
        self.own.is_signed_in()
            && self.live.status().is_online()
            && self.open_channel_now().is_some()
    }

    /// The message box.
    pub(crate) const fn composer(&self) -> &Composer {
        &self.composer
    }

    /// The channel on screen, as Discord numbers it.
    fn writing_channel(&self) -> Option<Snowflake> {
        self.open_channel_now()
            .and_then(|open| Snowflake::new(open.0))
    }

    /// The message of the channel on screen with this id, if it is held.
    pub(crate) fn held_message(&self, message: Snowflake) -> Option<&Chat> {
        let channel = self.writing_channel()?;
        self.data
            .messages(channel)
            .find(|candidate| candidate.id == message)
    }

    /// Whether `message` is one of the signed-in account's own that it may edit
    /// and delete.
    pub(crate) fn is_yours(&self, message: &Chat) -> bool {
        compose::is_yours(message, self.data.me().map(|me| me.id))
    }

    /// The time in microseconds, for the number that tells Discord a message is
    /// one and the same.
    fn clock_micros() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
            })
    }

    /// Goes back or forward through the pages seen; a link being asked about is
    /// forgotten.
    fn step_through(&mut self, step: fn(&mut Shell)) {
        self.link_asked = None;
        step(&mut self.shell);
    }

    /// The user pressed to send, or to save the edit.
    fn compose_submitted(&mut self) -> Task<Message> {
        let go = self.submit_go();
        self.write_now(go)
    }

    /// The user said yes to deleting.
    fn delete_confirmed(&mut self) -> Task<Message> {
        let go = self.delete_go();
        self.write_now(go)
    }

    /// The user pressed an emoji under a message.
    fn reaction_pressed(&mut self, message: Snowflake, emoji: &ReactionEmoji) -> Task<Message> {
        let go = self.reaction_go(message, emoji);
        self.write_now(go)
    }

    /// The user pressed to send, or to save the edit: the request to make, if
    /// there is one.
    fn submit_go(&mut self) -> Option<Go> {
        if !self.can_write() {
            return None;
        }
        self.composer.submit(Self::clock_micros(), Instant::now())
    }

    /// The user said yes to deleting: the request to make, if there is one.
    fn delete_go(&mut self) -> Option<Go> {
        if !self.can_write() {
            return None;
        }
        self.composer.delete(Instant::now())
    }

    /// The user pressed on a message: its actions are shown, or hidden.
    fn message_picked(&mut self, message: Snowflake) {
        if self.can_write() && self.held_message(message).is_some() {
            self.composer.select(message);
        }
    }

    /// The user chose to answer a message that is on screen: the keyboard goes to
    /// the box.
    fn reply_chosen(&mut self, message: Snowflake) -> Task<Message> {
        if self.can_write() && self.held_message(message).is_some() {
            self.composer.reply(message);
        }
        iced::widget::operation::focus(compose::FIELD)
    }

    /// The user chose to edit a message: only one of their own. The keyboard goes
    /// to the box.
    fn edit_chosen(&mut self, message: Snowflake) -> Task<Message> {
        let content = self
            .held_message(message)
            .filter(|held| self.can_write() && self.is_yours(held))
            .map(|held| held.content.clone());
        if let Some(content) = content {
            self.composer.edit(message, &content);
        }
        iced::widget::operation::focus(compose::FIELD)
    }

    /// The user chose to delete a message: only one of their own, and they are
    /// asked before it goes.
    fn delete_asked(&mut self, message: Snowflake) {
        if self.can_write()
            && self
                .held_message(message)
                .is_some_and(|held| self.is_yours(held))
        {
            self.composer.ask_delete(message);
        }
    }

    /// The user pressed an emoji under a message: the request to make, if there
    /// is one. They react with it, or take back the reaction they made.
    fn reaction_go(&mut self, message: Snowflake, emoji: &ReactionEmoji) -> Option<Go> {
        if !self.can_write() {
            return None;
        }
        let taken = self
            .held_message(message)?
            .reactions
            .iter()
            .any(|reaction| reaction.me && reaction.emoji.is_same(emoji));
        self.composer.react(message, emoji, !taken, Instant::now())
    }

    /// Makes the request the user asked for, once, if there is one.
    fn write_now(&mut self, go: Option<Go>) -> Task<Message> {
        let Some(Go { act, change }) = go else {
            return Task::none();
        };
        let Some(token) = self.own.token().cloned() else {
            // Nothing is made without the account's token; the box is told so
            // that it does not wait for an answer that cannot come.
            let failure = compose::Failure {
                words: "Lumina is not signed in to your account.".to_owned(),
                wait: None,
            };
            self.composer.finished(act, Err(&failure), Instant::now());
            return Task::none();
        };
        Task::future(own_account::write(token, change))
            .map(move |result| Message::Written(act, Box::new(result)))
    }

    /// Takes in what came of a request that writes. What Discord answers is put
    /// where the gateway would put it, so the window shows it at once; the
    /// gateway's own report of the same thing finds it there already.
    fn written(&mut self, act: Act, result: Result<Option<Chat>, compose::Failure>) {
        let outcome = result.as_ref().map(|_| ());
        if !self.composer.finished(act, outcome, Instant::now()) {
            return;
        }
        match (act, result) {
            (Act::Send { .. }, Ok(Some(mut sent))) => {
                self.name_server_of(&mut sent);
                self.gateway_event(&GatewayEvent::MessageCreate(Box::new(sent)));
            }
            (Act::Edit { .. }, Ok(Some(edited))) => {
                self.gateway_event(&GatewayEvent::MessageUpdate(Box::new(MessageEdit::of(
                    &edited,
                ))));
            }
            (Act::Delete { channel, message }, Ok(_)) => {
                self.gateway_event(&GatewayEvent::MessageDelete {
                    channel_id: channel,
                    id: message,
                });
            }
            // A reaction is shown when the gateway reports it; a failure was
            // already told to the box.
            _ => {}
        }
    }

    /// Discord's answer to a send does not say which server the message is in:
    /// the one on screen is.
    fn name_server_of(&self, message: &mut Chat) {
        if let (None, Page::Server(server)) = (message.guild_id, self.shell.page()) {
            message.guild_id = Snowflake::new(server.0);
        }
    }

    /// Opens the direct conversation `channel`, and Home with it.
    fn open_direct(&mut self, channel: ChannelId) {
        self.link_asked = None;
        match self.shell.select_direct(channel) {
            Ok(()) => {
                let _ = self.shell.open(Page::Home);
            }
            Err(error) => tracing::warn!(%error, "ignoring a request to open a conversation"),
        }
    }

    /// Opens `channel` of `server`, and the server with it.
    fn open_channel(&mut self, server: ServerId, channel: ChannelId) {
        self.link_asked = None;
        match self.shell.select_channel(server, channel) {
            Ok(()) => {
                let _ = self.shell.open(Page::Server(server));
            }
            Err(error) => tracing::warn!(%error, "ignoring a request to open a channel"),
        }
    }

    /// Does what a shortcut key asks for.
    fn run_shortcut(&mut self, shortcut: Shortcut) -> Task<Message> {
        let page = match shortcut {
            Shortcut::Back => {
                self.shell.back();
                return Task::none();
            }
            Shortcut::Forward => {
                self.shell.forward();
                return Task::none();
            }
            Shortcut::Home => Page::Home,
            Shortcut::Settings => Page::Settings,
            Shortcut::Server(place) => match self.shell.servers().get(place) {
                Some(server) => Page::Server(server.id),
                None => return Task::none(),
            },
            Shortcut::AdjacentServer(step) => self.shell.adjacent(step),
            Shortcut::AdjacentChannel(step) => {
                if let Some((server, channel)) = self.shell.adjacent_channel(step) {
                    self.open_channel(server, channel);
                }
                return Task::none();
            }
            Shortcut::Theme(step) => return self.step_theme(step),
            Shortcut::Focus(Step::Next) => return iced::widget::operation::focus_next(),
            Shortcut::Focus(Step::Previous) => return iced::widget::operation::focus_previous(),
        };
        let _ = self.shell.open(page);
        Task::none()
    }

    /// Switches to the theme after or before the current one in the list,
    /// going round at the ends.
    fn step_theme(&mut self, step: Step) -> Task<Message> {
        let themes = self.catalog.themes();
        let here = self
            .active
            .as_ref()
            .and_then(|id| themes.iter().position(|t| t.theme().meta.id == *id));
        let count = themes.len();
        let there = match (here, step) {
            (_, _) if count == 0 => return Task::none(),
            (None, Step::Next) => 0,
            (None, Step::Previous) => count - 1,
            (Some(index), Step::Next) => (index + 1) % count,
            (Some(index), Step::Previous) => (index + count - 1) % count,
        };
        let id = themes[there].theme().meta.id.clone();
        self.select_theme(&id)
    }

    fn start_import(&mut self) -> Task<Message> {
        let Some(request) = self.import.start(self.user_dir.as_deref()) else {
            return Task::none();
        };
        import_in_background(request)
    }

    /// Shows how the import ended and, if it worked, makes the new theme the
    /// current one.
    fn finish_import(&mut self, result: Result<ExtensionId, String>) -> Task<Message> {
        self.import.finish(&result);
        let Ok(id) = result else {
            return Task::none();
        };
        self.rescan();
        // The new theme is what the user wants to see.
        self.select_theme(&id)
    }

    /// Looks for themes again, and notes what the themes folder looks like now.
    ///
    /// The theme in use stays in use even if it is no longer in the list, for
    /// example because the edit being made to it has a typo: the last good
    /// version stays on screen, and the problem is reported (see
    /// [`check_theme`](Self::check_theme)).
    fn rescan(&mut self) {
        self.catalog = themes::load_catalog(self.user_dir.as_deref());
        themes::log_catalog(&self.catalog, self.user_dir.as_deref());
        self.folder_state = themes::folder_state(self.user_dir.as_deref());
    }

    /// Starts watching the folder of the theme in use if it is one of the
    /// user's, and stops watching anything else.
    fn watch_active(&mut self) {
        self.reload_error = None;
        self.reloader = self
            .active
            .as_ref()
            .and_then(|id| self.catalog.get(id))
            .and_then(|installed| match installed {
                InstalledTheme::User(loaded) => {
                    let mut reloader = ThemeReloader::new(loaded.dir.clone());
                    // The first look always "loads" the theme. It is the one we
                    // already have; this only records what the files look like.
                    let _ = reloader.poll();
                    Some(reloader)
                }
                InstalledTheme::BuiltIn(_) => None,
            });
    }

    /// The periodic look at the files: first the theme in use, then the whole
    /// themes folder.
    fn check_files(&mut self) -> Task<Message> {
        let edited = self.check_theme();
        // A theme added or removed by hand shows up in Settings without
        // restarting. An edit that `check_theme` already dealt with has been
        // noted by its rescan and does not count again.
        if themes::folder_state(self.user_dir.as_deref()) != self.folder_state {
            tracing::info!("the themes folder changed");
            self.rescan();
        }
        edited
    }

    /// Looks at the folder of the theme in use. If it was edited and still
    /// loads, the edit is shown; if it does not, the last good version stays and
    /// the reason is reported once.
    fn check_theme(&mut self) -> Task<Message> {
        let Some(reloader) = &mut self.reloader else {
            return Task::none();
        };
        match reloader.poll() {
            Reload::Unchanged => Task::none(),
            Reload::Failed(error) => {
                tracing::warn!(%error, "an edit of the theme in use cannot be loaded");
                self.reload_error = Some(error.to_string());
                Task::none()
            }
            Reload::Loaded(loaded) => {
                self.reload_error = None;
                // The id may have been edited too: follow the folder. Only the
                // theme from this very folder will do: an id that now belongs
                // to a built-in theme is that theme's, not ours.
                let id = loaded.theme.meta.id;
                self.rescan();
                let from_this_folder = self
                    .catalog
                    .get(&id)
                    .filter(|t| matches!(t, InstalledTheme::User(user) if user.dir == loaded.dir));
                let Some(installed) = from_this_folder else {
                    // The catalog says why, in the list of skipped themes.
                    self.reload_error = Some(
                        "the edited theme was left out of the list; see the problems below"
                            .to_owned(),
                    );
                    return Task::none();
                };
                let task = prepare_in_background(installed);
                self.active = Some(id.clone());
                self.switching = Some(id.clone());
                self.remember_theme(&id);
                task
            }
        }
    }

    fn select_theme(&mut self, id: &ExtensionId) -> Task<Message> {
        let Some(installed) = self.catalog.get(id) else {
            tracing::warn!(id = id.as_str(), "ignoring a request for an unknown theme");
            return Task::none();
        };
        if self.active.as_ref() == Some(id) && self.switching.is_none() {
            return Task::none();
        }
        let task = prepare_in_background(installed);
        self.active = Some(id.clone());
        self.switching = Some(id.clone());
        self.watch_active();
        self.remember_theme(id);
        task
    }

    /// Saves the choice for the next run. A file that cannot be written is
    /// logged and nothing more: the theme works for this run either way.
    ///
    /// The file is a few bytes, so this is written right away rather than from
    /// a task: two quick choices must not be saved in the wrong order.
    fn remember_theme(&mut self, id: &ExtensionId) {
        if self.settings.set_theme(id) {
            self.save_settings("the theme");
        }
    }

    /// Writes the settings, if there is a place for them. `what` says what
    /// changed, for the log if it cannot be written: the choice works for this
    /// run either way.
    fn save_settings(&self, what: &str) {
        let Some(path) = &self.settings_file else {
            return;
        };
        if let Err(error) = self.settings.save(path) {
            tracing::warn!(%error, "could not remember {what} for next time");
        }
    }

    /// Switches to a prepared theme, unless the user has chosen another one
    /// since it was asked for.
    fn apply(&mut self, prepared: Prepared) {
        if self.active.as_ref() != Some(&prepared.id) {
            return;
        }
        self.switching = None;
        self.theme_look = Look::new(
            &prepared.palette,
            prepared.effects,
            prepared.backdrop.is_some(),
        );
        self.restyle();
        self.backdrop = prepared
            .backdrop
            .map(|b| image::Handle::from_rgba(b.width, b.height, b.rgba));
        if let Some(problem) = &prepared.problem {
            tracing::warn!(theme = prepared.id.as_str(), %problem, "theme is not fully usable");
        }
        self.problem = prepared.problem;
    }

    /// Makes the look the theme's own, with the accent colour a plugin that runs
    /// asked for, if there is one and it reads on this theme.
    fn restyle(&mut self) {
        let wanted = self.running.accent();
        self.look = wanted
            .and_then(|rgb| self.theme_look.with_accent(rgb))
            .unwrap_or_else(|| self.theme_look.clone());
        self.styled_with = wanted;
    }

    /// What to say about the accent colour of the plugin `id`, if it is the one
    /// in use or asked for: that it is used, or that it was not because it is
    /// hard to read on this theme.
    pub(crate) fn plugin_accent(&self, id: &ExtensionId) -> Option<PluginAccent> {
        if self.running.accent_from() != Some(id) {
            return None;
        }
        let rgb = self.running.accent()?;
        Some(if self.theme_look.with_accent(rgb).is_some() {
            PluginAccent::Used
        } else {
            PluginAccent::TooFaint
        })
    }

    pub(crate) const fn catalog(&self) -> &ThemeCatalog {
        &self.catalog
    }

    /// What the connection told us: servers, channels and messages.
    pub(crate) const fn data(&self) -> &State {
        &self.data
    }

    pub(crate) const fn shell(&self) -> &Shell {
        &self.shell
    }

    /// Whether the user is signed in to Discord, and the sign-in under way.
    pub(crate) const fn sign_in(&self) -> &SignIn {
        &self.sign_in
    }

    /// Whether the user wants to stay signed in on this computer.
    pub(crate) fn keep_signed_in(&self) -> bool {
        self.settings.keep_signed_in()
    }

    /// Whether a sign-in is kept in the credential store, as far as is known.
    pub(crate) fn has_saved_sign_in(&self) -> bool {
        self.settings.has_saved_sign_in()
    }

    /// Whether the session tier's sign-in is kept in the credential store, as
    /// far as is known.
    pub(crate) fn has_saved_session(&self) -> bool {
        self.settings.has_saved_session()
    }

    /// Why the sign-in cannot be kept between runs, if the system has no
    /// credential store. `None` while it is being opened, too.
    pub(crate) fn vault_problem(&self) -> Option<&str> {
        match &self.vault {
            Some(Opened(Err(words))) => Some(words),
            _ => None,
        }
    }

    /// The notice of the session tier and the consent to it.
    pub(crate) fn session(&self) -> &Session {
        &self.session
    }

    /// Why what the session tier kept could not be removed.
    pub(crate) fn session_problem(&self) -> Option<&str> {
        self.session_problem.as_deref()
    }

    /// Why the last attempt to keep or remove the sign-in failed.
    pub(crate) fn keep_problem(&self) -> Option<&str> {
        self.keep_problem.as_deref()
    }

    /// Whether what the window shows is the user's own account and not the
    /// made-up preview.
    pub(crate) fn is_signed_in(&self) -> bool {
        self.sign_in.is_signed_in() || self.own.is_signed_in()
    }

    /// How the user is signed in, if they are: with Discord's official APIs or
    /// with their own account.
    pub(crate) fn access(&self) -> Option<Access> {
        if self.own.is_signed_in() {
            Some(Access::Session)
        } else if self.sign_in.is_signed_in() {
            Some(Access::Official)
        } else {
            None
        }
    }

    /// The plugins found in the plugins folder.
    pub(crate) const fn plugins(&self) -> &plugins::Scan {
        &self.plugins
    }

    /// The folder plugins are looked for in.
    pub(crate) fn plugins_dir(&self) -> Option<&Path> {
        self.plugins_dir.as_deref()
    }

    /// How a plugin that was asked to run is going.
    pub(crate) fn plugin_status(&self, id: &ExtensionId) -> Option<&plugin_run::Status> {
        self.running.status(id)
    }

    /// Whether avatars and server icons are fetched from Discord.
    pub(crate) fn pictures_on(&self) -> bool {
        self.settings.pictures()
    }

    /// The avatar of `user`, if it has come.
    pub(crate) fn avatar(&self, user: &User) -> Option<&image::Handle> {
        let hash = user.avatar.as_deref()?;
        let picture = self.pictures.get(&cdn::avatar(user.id, hash)?)?;
        Some(&picture.handle)
    }

    /// The icon of the server, if it has one and it has come.
    pub(crate) fn icon(&self, server: ServerId) -> Option<&image::Handle> {
        let guild = self.data.guild(Snowflake::new(server.0)?)?;
        let picture = self
            .pictures
            .get(&cdn::icon(guild.id, guild.icon.as_deref()?)?)?;
        Some(&picture.handle)
    }

    /// The picture attached to a message, if it is one that can be shown and it
    /// has come, with the address it was fetched from.
    pub(crate) fn thumbnail<'a>(
        &'a self,
        attachment: &'a Attachment,
    ) -> Option<(&'a pictures::Picture, &'a ImageUrl)> {
        let url = attachment.picture()?;
        Some((self.pictures.get(url)?, url))
    }

    /// The picture at `url`, if it has come: one of a card.
    pub(crate) fn picture(&self, url: &ImageUrl) -> Option<&pictures::Picture> {
        self.pictures.get(url)
    }

    /// What is on screen that has a picture to fetch: the user's own avatar,
    /// the icons of the servers, and the avatars of the authors and the pictures
    /// attached to the messages of the channel open or on their cards, newest
    /// first. Never more
    /// than a bounded number.
    fn pictures_on_screen(&self) -> Vec<ImageUrl> {
        /// Server icons, and avatars of authors, asked for at most.
        const MAX_ICONS: usize = 100;
        const MAX_AUTHORS: usize = 200;
        /// Pictures attached to messages, asked for at most: they are the
        /// biggest, and what is asked for must fit in the cache together.
        const MAX_THUMBNAILS: usize = 24;
        if !self.settings.pictures() {
            return Vec::new();
        }
        let mut urls = Vec::new();
        if let Some(me) = self.data.me() {
            urls.extend(
                me.avatar
                    .as_deref()
                    .and_then(|hash| cdn::avatar(me.id, hash)),
            );
        }
        for guild in self.data.guilds().iter().take(MAX_ICONS) {
            urls.extend(
                guild
                    .icon
                    .as_deref()
                    .and_then(|hash| cdn::icon(guild.id, hash)),
            );
        }
        if let Some(channel) = self
            .open_channel_now()
            .and_then(|channel| Snowflake::new(channel.0))
        {
            let mut seen = HashSet::new();
            let mut thumbnails = 0;
            let newest_first: Vec<&Chat> = self.data.messages(channel).collect();
            for message in newest_first.into_iter().rev() {
                let author = &message.author;
                if seen.len() < MAX_AUTHORS && seen.insert(author.id) {
                    urls.extend(
                        author
                            .avatar
                            .as_deref()
                            .and_then(|hash| cdn::avatar(author.id, hash)),
                    );
                }
                let attached = message.attachments.iter().filter_map(Attachment::picture);
                let of_cards = message
                    .embeds
                    .iter()
                    .flat_map(|card| [card.image.as_ref(), card.thumbnail.as_ref()])
                    .flatten();
                for url in attached.chain(of_cards) {
                    if thumbnails < MAX_THUMBNAILS {
                        urls.push(url.clone());
                        thumbnails += 1;
                    }
                }
            }
        }
        urls
    }

    /// Asks for the pictures that are on screen and not known yet, each on a
    /// thread of its own.
    fn pictures_wanted(&mut self) -> Task<Message> {
        let urls = self.pictures_on_screen();
        if urls.is_empty() {
            return Task::none();
        }
        let fetch = self.get_picture;
        Task::batch(self.pictures.wanted(urls).into_iter().map(|url| {
            Task::future(async move {
                let asked = url.clone();
                let result = blocking::in_thread("lumina-picture", move || fetch(&asked))
                    .await
                    .unwrap_or_else(|| Err("no thread to fetch it on".to_owned()));
                Message::PictureArrived(url, result)
            })
        }))
    }

    /// The user turned pictures on or off. Off forgets what came.
    fn pictures_toggled(&mut self, on: bool) {
        if self.settings.set_pictures(on) {
            self.save_settings("whether pictures are shown");
        }
        if !on {
            self.pictures.clear();
        }
    }

    /// The address the user clicked and is being asked about.
    pub(crate) fn link_asked(&self) -> Option<&str> {
        self.link_asked.as_deref()
    }

    /// Whether the spoilers of a message were shown.
    pub(crate) fn is_revealed(&self, message: Snowflake) -> bool {
        self.revealed.contains(&message)
    }

    /// A web address in a message was clicked: nothing is opened until the user
    /// has seen the whole address and said yes. Only what the markdown reader
    /// itself takes for a web address is asked about.
    fn link_clicked(&mut self, address: String) {
        if markdown::is_web_address(&address) {
            self.link_asked = Some(address);
        }
    }

    /// The user agreed to open the address.
    fn link_open(&mut self) {
        if let Some(address) = self.link_asked.take() {
            (self.open_link)(&address);
        }
    }

    /// Shows the spoilers of a message.
    fn reveal(&mut self, message: Snowflake) {
        if self.revealed.len() >= MAX_REVEALED {
            self.revealed.clear();
        }
        self.revealed.insert(message);
    }

    /// The text of the panels of the plugins that run, with the plugin's name.
    pub(crate) fn plugin_panels(&self) -> Vec<(&str, &str)> {
        self.running
            .panels()
            .map(|(id, text)| {
                let name = self
                    .plugins
                    .get(id)
                    .map_or_else(|| id.as_str(), |found| found.manifest.meta.name.as_str());
                (name, text)
            })
            .collect()
    }

    /// What the user decided about a plugin.
    pub(crate) fn plugin_choice(&self, id: &ExtensionId) -> PluginChoice {
        self.settings.plugin(id)
    }

    /// How the connection to Discord's chat is going.
    pub(crate) const fn live_status(&self) -> &live::Status {
        self.live.status()
    }

    /// Why the messages of `channel` could not be read, if that is so.
    pub(crate) fn history_problem(&self, channel: ChannelId) -> Option<&str> {
        self.history_problem
            .as_ref()
            .filter(|(known, _)| *known == channel)
            .map(|(_, words)| words.as_str())
    }

    /// The sign-in with the account's own credentials.
    pub(crate) fn own_account(&self) -> &OwnAccount {
        &self.own
    }

    pub(crate) fn active(&self) -> Option<&ExtensionId> {
        self.active.as_ref()
    }

    /// Whether the chosen theme is still being prepared.
    pub(crate) fn is_switching(&self) -> bool {
        self.switching.is_some()
    }

    pub(crate) const fn look(&self) -> &Look {
        &self.look
    }

    pub(crate) fn backdrop(&self) -> Option<&image::Handle> {
        self.backdrop.as_ref()
    }

    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Why the last edit of the active theme was not applied, if it was not.
    pub(crate) fn reload_error(&self) -> Option<&str> {
        self.reload_error.as_deref()
    }

    /// `true` while the folder of the active theme is being watched for edits.
    pub(crate) const fn is_watching(&self) -> bool {
        self.reloader.is_some()
    }

    pub(crate) const fn import(&self) -> &ImportForm {
        &self.import
    }

    /// Where the user's themes are looked for, for the Settings page.
    pub(crate) fn user_dir(&self) -> Option<&Path> {
        self.user_dir.as_deref()
    }
}

/// What an event from the window means to the application, if anything: a file
/// dropped on it, or a shortcut key that no widget has already used (typing in a
/// text field, say, is not a shortcut).
fn input_event(event: Event, status: event::Status) -> Option<Message> {
    match event {
        Event::Window(window::Event::FileDropped(file)) => Some(Message::FileDropped(file)),
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
            if status == event::Status::Ignored =>
        {
            keys::shortcut(&key, modifiers).map(Message::Shortcut)
        }
        _ => None,
    }
}

/// Imports a wallpaper as a theme without blocking the interface.
fn import_in_background(request: Request) -> Task<Message> {
    Task::future(async move { Message::Imported(request.run()) })
}

fn prepare_in_background(installed: &InstalledTheme) -> Task<Message> {
    let installed = installed.clone();
    Task::future(async move { Message::ThemeReady(Box::new(prepare(&installed))) })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lumina_theme::{ThemeScan, builtin_themes, scan_themes};

    use super::*;
    use crate::keep::tests::Flaky;
    use crate::test_util::TempDir;

    fn id(text: &str) -> ExtensionId {
        ExtensionId::new(text).unwrap()
    }

    fn built_in_catalog() -> ThemeCatalog {
        ThemeCatalog::new(builtin_themes().unwrap(), ThemeScan::default())
    }

    /// The moment the made-up session is set at, so that tests do not depend on
    /// the clock.
    fn preview_time() -> Timestamp {
        "2026-12-06T10:30:00Z".parse().unwrap()
    }

    /// An application with the made-up session running, as `boot` makes it.
    fn started(catalog: ThemeCatalog, active: Option<ExtensionId>) -> (App, Task<Message>) {
        let (mut app, task) = App::with(catalog, active);
        app.start_preview(preview_time());
        (app, task)
    }

    fn app() -> App {
        started(built_in_catalog(), Some(id("nocturne"))).0
    }

    /// The channels of `server`, in the order the sidebar lists them.
    fn channels_of(app: &App, server: ServerId) -> Vec<ChannelId> {
        app.shell()
            .entries(server)
            .iter()
            .filter_map(|entry| match entry {
                crate::shell::Entry::Channel(channel) => Some(channel.id),
                crate::shell::Entry::Heading(_)
                | crate::shell::Entry::Forum(_)
                | crate::shell::Entry::More(_) => None,
            })
            .collect()
    }

    #[test]
    fn the_starting_theme_is_asked_for_then_saved_then_the_default_then_the_first() {
        let catalog = built_in_catalog();
        let start = |asked, saved| initial_theme(&catalog, asked, saved);
        assert_eq!(
            start(Some("argent"), Some("sunset-lake")),
            Some(id("argent"))
        );
        assert_eq!(start(None, Some("sunset-lake")), Some(id("sunset-lake")));
        assert_eq!(start(None, None), Some(id("nocturne")));
        // Unknown, malformed and hostile values are skipped, not trusted: the
        // next one in line is used.
        for bad in ["no-such-theme", "", "../../etc", "NOCTURNE", "a b"] {
            assert_eq!(start(Some(bad), None), Some(id("nocturne")), "{bad:?}");
            assert_eq!(
                start(Some(bad), Some("argent")),
                Some(id("argent")),
                "{bad:?}"
            );
            assert_eq!(start(None, Some(bad)), Some(id("nocturne")), "{bad:?}");
        }
        assert_eq!(initial_theme(&ThemeCatalog::default(), None, None), None);
    }

    #[test]
    fn without_the_default_theme_the_first_one_starts() {
        let mut themes = builtin_themes().unwrap();
        themes.retain(|t| t.theme().meta.id.as_str() != DEFAULT_THEME);
        let first = themes[0].theme().meta.id.clone();
        let catalog = ThemeCatalog::new(themes, ThemeScan::default());
        assert_eq!(initial_theme(&catalog, None, None), Some(first));
    }

    #[test]
    fn without_any_theme_the_application_still_has_a_look() {
        let (app, _task) = App::with(ThemeCatalog::default(), None);
        assert!(app.active().is_none());
        assert_eq!(app.catalog().themes(), []);
        // The fallback palette is itself readable.
        let p = fallback_palette();
        assert!(p.text_contrast() >= lumina_theme::MIN_TEXT_CONTRAST);
        assert!(p.accent_text.contrast_ratio(p.accent) >= lumina_theme::MIN_TEXT_CONTRAST);
    }

    #[test]
    fn preparing_a_wallpaper_theme_gives_its_palette_and_backdrop() {
        let catalog = built_in_catalog();
        let installed = catalog.get(&id("sunset-lake")).unwrap();
        let prepared = prepare(installed);
        assert_eq!(prepared.id, id("sunset-lake"));
        assert!(prepared.backdrop.is_some());
        assert_ne!(prepared.palette, installed.theme().palette, "extracted");
        assert!(prepared.problem.is_none(), "{:?}", prepared.problem);
    }

    #[test]
    fn preparing_a_palette_only_theme_has_no_backdrop() {
        let catalog = built_in_catalog();
        let prepared = prepare(catalog.get(&id("nocturne")).unwrap());
        assert!(prepared.backdrop.is_none());
        assert!(prepared.problem.is_none());
    }

    #[test]
    fn a_broken_wallpaper_falls_back_to_the_manifest_and_says_why() {
        let tmp = TempDir::new();
        tmp.write("broken/bg.png", "not an image");
        tmp.write(
            "broken/theme.toml",
            r##"
[theme]
schema = 1
id = "broken-art"
name = "Broken art"
version = "0.1.0"

[palette]
background = "#000000"
surface = "#111111"
surface_raised = "#222222"
text = "#ffffff"
text_muted = "#aaaaaa"
accent = "#8888ff"
accent_text = "#000000"
success = "#00ff00"
warning = "#ffff00"
danger = "#ff0000"

[wallpaper]
path = "bg.png"
extract_palette = true
"##,
        );
        let catalog = ThemeCatalog::new(builtin_themes().unwrap(), scan_themes(tmp.path()));
        let installed = catalog
            .get(&id("broken-art"))
            .expect("the theme itself loads");

        let prepared = prepare(installed);

        assert_eq!(prepared.palette, installed.theme().palette);
        assert!(prepared.backdrop.is_none());
        let problem = prepared.problem.expect("the user is told");
        assert!(problem.contains("bg.png"), "{problem}");
    }

    #[test]
    fn navigation_messages_change_the_page() {
        let mut app = app();
        let _ = app.update(Message::Open(Page::Settings));
        assert_eq!(app.shell().page(), Page::Settings);
        let _ = app.update(Message::Back);
        assert_eq!(app.shell().page(), Page::Home);
        let _ = app.update(Message::Forward);
        assert_eq!(app.shell().page(), Page::Settings);
        // A page that does not exist is ignored.
        let _ = app.update(Message::Open(Page::Server(crate::shell::ServerId(404))));
        assert_eq!(app.shell().page(), Page::Settings);
    }

    #[test]
    fn choosing_a_theme_applies_it_when_it_is_ready() {
        let mut app = app();
        let catalog = built_in_catalog();

        let _task = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(app.active(), Some(&id("argent")));
        assert!(app.is_switching());

        let prepared = prepare(catalog.get(&id("argent")).unwrap());
        let expected = Look::new(&prepared.palette, prepared.effects, false);
        let _ = app.update(Message::ThemeReady(Box::new(prepared)));
        assert!(!app.is_switching());
        assert_eq!(app.look(), &expected);
    }

    #[test]
    fn a_theme_that_arrives_late_is_dropped() {
        let mut app = app();
        let catalog = built_in_catalog();
        let _ = app.update(Message::SelectTheme(id("sunset-lake")));
        let _ = app.update(Message::SelectTheme(id("argent")));

        // The slow one finishes after the user moved on.
        let late = prepare(catalog.get(&id("sunset-lake")).unwrap());
        let before = app.look().clone();
        let _ = app.update(Message::ThemeReady(Box::new(late)));

        assert_eq!(app.look(), &before, "the late theme must not be applied");
        assert!(app.backdrop().is_none());
        assert!(app.is_switching(), "still waiting for argent");
        assert_eq!(app.active(), Some(&id("argent")));
    }

    #[test]
    fn the_chosen_theme_is_remembered_for_the_next_run() {
        let tmp = TempDir::new();
        let file = tmp.path().join("config").join("settings.toml");
        let mut app = app();
        app.settings_file = Some(file.clone());

        let _ = app.update(Message::SelectTheme(id("sunset-lake")));
        assert_eq!(
            Settings::load(&file).unwrap().theme(),
            Some(&id("sunset-lake"))
        );

        // The last choice wins, and an unknown theme is not saved.
        let _ = app.update(Message::SelectTheme(id("argent")));
        let _ = app.update(Message::SelectTheme(id("no-such-theme")));
        assert_eq!(Settings::load(&file).unwrap().theme(), Some(&id("argent")));

        // A new run starts on it.
        let saved = Settings::load(&file).unwrap();
        let start = initial_theme(
            &built_in_catalog(),
            None,
            saved.theme().map(ExtensionId::as_str),
        );
        assert_eq!(start, Some(id("argent")));
    }

    // Plugins: what was found, and what the user decided about each.

    fn plugin_manifest(id: &str, permissions: &str, extra: &str) -> String {
        format!(
            "[plugin]\nschema = 1\nid = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\n\
             entry = \"main.wasm\"\n{extra}\n[permissions]\nrequested = [{permissions}]\n"
        )
    }

    /// An application that found two plugins, one asking for a sensitive
    /// permission, and a third that needs a newer Lumina.
    fn app_with_plugins(tmp: &TempDir) -> App {
        tmp.write(
            "plugins/word-count/plugin.toml",
            plugin_manifest("word-count", "\"ui.panels\", \"messages.read\"", ""),
        );
        tmp.write(
            "plugins/quiet/plugin.toml",
            plugin_manifest("quiet", "", ""),
        );
        tmp.write(
            "plugins/future/plugin.toml",
            plugin_manifest("future", "\"storage\"", "min_lumina_version = \"99.0.0\""),
        );
        let mut app = app();
        app.plugins_dir = Some(tmp.path().join("plugins"));
        app.settings_file = Some(tmp.path().join("settings.toml"));
        let _ = app.update(Message::PluginsRescan);
        app
    }

    #[test]
    fn plugins_are_found_and_start_off_with_nothing_allowed() {
        let tmp = TempDir::new();
        let app = app_with_plugins(&tmp);
        let ids: Vec<&str> = app
            .plugins()
            .installed
            .iter()
            .map(|p| p.id().as_str())
            .collect();
        assert_eq!(ids, ["future", "quiet", "word-count"]);
        for plugin in &app.plugins().installed {
            let choice = app.plugin_choice(plugin.id());
            assert!(!choice.enabled, "{}", plugin.id());
            assert!(choice.granted.is_empty(), "{}", plugin.id());
        }
        // Settings draws them.
        let mut app = app;
        let _ = app.update(Message::Open(Page::Settings));
        drop(crate::view::view(&app));
    }

    #[test]
    fn what_the_user_decides_about_a_plugin_is_kept_for_the_next_run() {
        let tmp = TempDir::new();
        let mut app = app_with_plugins(&tmp);
        let plugin = id("word-count");
        let _ = app.update(Message::PluginPermission(
            plugin.clone(),
            Permission::UiPanels,
            true,
        ));
        let _ = app.update(Message::PluginEnabled(plugin.clone(), true));
        let saved = Settings::load(&tmp.path().join("settings.toml")).unwrap();
        assert!(saved.plugin(&plugin).enabled);
        assert_eq!(
            saved
                .plugin(&plugin)
                .granted
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            [Permission::UiPanels]
        );
        // Nothing else was allowed on the way.
        assert!(
            !saved
                .plugin(&plugin)
                .granted
                .contains(&Permission::MessagesRead)
        );
        assert!(!saved.plugin(&id("quiet")).enabled);

        // Taking back what was given is kept too.
        let _ = app.update(Message::PluginPermission(
            plugin.clone(),
            Permission::UiPanels,
            false,
        ));
        let _ = app.update(Message::PluginEnabled(plugin.clone(), false));
        let saved = Settings::load(&tmp.path().join("settings.toml")).unwrap();
        assert_eq!(saved, Settings::default());
        drop(crate::view::view(&app));
    }

    #[test]
    fn a_plugin_cannot_be_allowed_what_it_did_not_ask_for_or_be_unknown() {
        let tmp = TempDir::new();
        let mut app = app_with_plugins(&tmp);
        let _ = app.update(Message::PluginPermission(
            id("quiet"),
            Permission::MessagesSend,
            true,
        ));
        let _ = app.update(Message::PluginPermission(
            id("word-count"),
            Permission::Network,
            true,
        ));
        let _ = app.update(Message::PluginPermission(
            id("ghost"),
            Permission::Storage,
            true,
        ));
        let _ = app.update(Message::PluginEnabled(id("ghost"), true));
        assert!(
            !tmp.path().join("settings.toml").exists(),
            "nothing was decided"
        );
        assert_eq!(app.settings, Settings::default());
    }

    #[test]
    fn a_plugin_with_a_problem_cannot_be_turned_on() {
        let tmp = TempDir::new();
        let mut app = app_with_plugins(&tmp);
        let _ = app.update(Message::PluginEnabled(id("future"), true));
        assert!(!app.plugin_choice(&id("future")).enabled);
        assert!(!tmp.path().join("settings.toml").exists());
        // Its permissions can still be looked at and decided.
        let _ = app.update(Message::PluginPermission(
            id("future"),
            Permission::Storage,
            true,
        ));
        assert!(
            app.plugin_choice(&id("future"))
                .granted
                .contains(&Permission::Storage)
        );
    }

    #[test]
    fn looking_again_finds_what_was_added_and_forgets_what_went() {
        let tmp = TempDir::new();
        let mut app = app_with_plugins(&tmp);
        std::fs::remove_dir_all(tmp.path().join("plugins/quiet")).unwrap();
        tmp.write("plugins/late/plugin.toml", plugin_manifest("late", "", ""));
        tmp.write("plugins/bad/plugin.toml", "nonsense [");
        let _ = app.update(Message::PluginsRescan);
        let ids: Vec<&str> = app
            .plugins()
            .installed
            .iter()
            .map(|p| p.id().as_str())
            .collect();
        assert_eq!(ids, ["future", "late", "word-count"]);
        assert_eq!(app.plugins().skipped.len(), 1);
        drop(crate::view::view(&{
            let mut app = app;
            let _ = app.update(Message::Open(Page::Settings));
            app
        }));
    }

    /// The commands that reached the plugin runner, in words.
    fn runner_commands(queue: &std::sync::mpsc::Receiver<plugin_run::Command>) -> Vec<String> {
        queue
            .try_iter()
            .map(|command| match command {
                plugin_run::Command::Load(want) => {
                    let allowed: Vec<&str> = want.allowed.iter().map(|p| p.as_str()).collect();
                    format!("load {} [{}]", want.id(), allowed.join(","))
                }
                plugin_run::Command::Unload(id) => format!("unload {id}"),
                plugin_run::Command::Message(_) => "message".to_owned(),
            })
            .collect()
    }

    /// An application with plugins found and a runner whose queue the test
    /// reads, so that no thread starts.
    fn app_with_runner(tmp: &TempDir) -> (App, std::sync::mpsc::Receiver<plugin_run::Command>) {
        let mut app = app_with_plugins(tmp);
        let (commands, queue) = std::sync::mpsc::sync_channel(64);
        app.running.attach(commands);
        (app, queue)
    }

    /// An application with a plugin that asks to style, and a runner.
    fn app_with_painter(tmp: &TempDir) -> (App, std::sync::mpsc::Receiver<plugin_run::Command>) {
        tmp.write(
            "plugins/painter/plugin.toml",
            plugin_manifest("painter", "\"ui.style\"", ""),
        );
        app_with_runner(tmp)
    }

    /// A colour that reads on the theme the test application shows, and one that
    /// does not: black and white cannot both be hard to read.
    fn accents(app: &App) -> (u32, u32) {
        let reads = |rgb: u32| app.theme_look.with_accent(rgb).is_some();
        let faint = [0x00_00_00, 0xff_ff_ff]
            .into_iter()
            .find(|rgb| !reads(*rgb))
            .expect("black or white is hard to read on any theme");
        let good = [0x00_00_00, 0xff_ff_ff, 0xff_d7_00, 0x00_ff_ff]
            .into_iter()
            .find(|rgb| reads(*rgb))
            .expect("one of these reads on the theme");
        (good, faint)
    }

    fn painter_on(app: &mut App) -> ExtensionId {
        let painter = id("painter");
        let _ = app.update(Message::PluginEnabled(painter.clone(), true));
        let _ = app.update(Message::PluginPermission(
            painter.clone(),
            Permission::UiStyle,
            true,
        ));
        painter
    }

    #[test]
    fn a_plugin_allowed_to_style_changes_the_accent_while_it_runs() {
        let tmp = TempDir::new();
        let (mut app, _queue) = app_with_painter(&tmp);
        let before = app.look().clone();
        let painter = painter_on(&mut app);
        let (good, _) = accents(&app);
        let _ = app.update(Message::PluginReport(plugin_run::Report::Accent(
            painter.clone(),
            good,
        )));
        assert_ne!(app.look(), &before);
        assert_eq!(
            app.look(),
            &app.theme_look.with_accent(good).unwrap(),
            "only the accent changes"
        );
        assert_eq!(app.theme_look, before, "the theme's own look is kept");
        assert_eq!(app.plugin_accent(&painter), Some(PluginAccent::Used));
        // Turned off, the theme's own accent is back.
        let _ = app.update(Message::PluginEnabled(painter.clone(), false));
        assert_eq!(app.look(), &before);
        assert_eq!(app.plugin_accent(&painter), None);
    }

    #[test]
    fn an_accent_that_cannot_be_read_on_the_theme_is_not_used_and_says_so() {
        let tmp = TempDir::new();
        let (mut app, _queue) = app_with_painter(&tmp);
        let before = app.look().clone();
        let painter = painter_on(&mut app);
        let (_, faint) = accents(&app);
        let _ = app.update(Message::PluginReport(plugin_run::Report::Accent(
            painter.clone(),
            faint,
        )));
        assert_eq!(app.look(), &before);
        assert_eq!(app.plugin_accent(&painter), Some(PluginAccent::TooFaint));
    }

    #[test]
    fn a_plugin_that_may_not_style_cannot_change_the_accent() {
        let tmp = TempDir::new();
        let (mut app, _queue) = app_with_painter(&tmp);
        let before = app.look().clone();
        let painter = id("painter");
        // On, but not allowed to style.
        let _ = app.update(Message::PluginEnabled(painter.clone(), true));
        let (good, _) = accents(&app);
        let _ = app.update(Message::PluginReport(plugin_run::Report::Accent(
            painter.clone(),
            good,
        )));
        assert_eq!(app.look(), &before);
        assert_eq!(app.plugin_accent(&painter), None);
    }

    #[test]
    fn a_plugin_that_stops_or_loses_the_permission_gives_the_accent_back() {
        let tmp = TempDir::new();
        let (mut app, _queue) = app_with_painter(&tmp);
        let before = app.look().clone();
        let painter = painter_on(&mut app);
        let (good, _) = accents(&app);
        let asked = plugin_run::Report::Accent(painter.clone(), good);
        let _ = app.update(Message::PluginReport(asked.clone()));
        assert_ne!(app.look(), &before);
        let _ = app.update(Message::PluginReport(plugin_run::Report::Stopped(
            painter.clone(),
            "it trapped".to_owned(),
        )));
        assert_eq!(app.look(), &before, "stopped");
        // Turned off and on again, loaded afresh: it asks again.
        let _ = app.update(Message::PluginEnabled(painter.clone(), false));
        let painter = painter_on(&mut app);
        let _ = app.update(Message::PluginReport(asked));
        assert_ne!(app.look(), &before);
        let _ = app.update(Message::PluginPermission(
            painter,
            Permission::UiStyle,
            false,
        ));
        assert_eq!(app.look(), &before, "permission taken back");
    }

    #[test]
    fn the_accent_of_a_plugin_follows_the_theme_that_is_shown() {
        let tmp = TempDir::new();
        let (mut app, _queue) = app_with_painter(&tmp);
        let painter = painter_on(&mut app);
        let (good, _) = accents(&app);
        let _ = app.update(Message::PluginReport(plugin_run::Report::Accent(
            painter.clone(),
            good,
        )));
        // Another theme, as if the user chose it.
        let catalog = built_in_catalog();
        let other = catalog
            .themes()
            .iter()
            .map(|theme| theme.theme().meta.id.clone())
            .find(|candidate| app.active() != Some(candidate))
            .unwrap();
        let _ = app.update(Message::SelectTheme(other.clone()));
        let prepared = prepare(catalog.get(&other).unwrap());
        let theme = Look::new(&prepared.palette, prepared.effects, false);
        let _ = app.update(Message::ThemeReady(Box::new(prepared)));
        assert_eq!(app.theme_look, theme);
        // The colour is used if it reads on this theme too, and the theme's own
        // accent stays if it does not; the window says which.
        if let Some(tinted) = theme.with_accent(good) {
            assert_eq!(app.look(), &tinted);
            assert_eq!(app.plugin_accent(&painter), Some(PluginAccent::Used));
        } else {
            assert_eq!(app.look(), &theme);
            assert_eq!(app.plugin_accent(&painter), Some(PluginAccent::TooFaint));
        }
    }

    #[test]
    fn nothing_runs_until_the_user_turns_a_plugin_on() {
        let tmp = TempDir::new();
        let (mut app, queue) = app_with_runner(&tmp);
        let _ = app.update(Message::PluginsRescan);
        let _ = app.update(Message::PluginPermission(
            id("word-count"),
            Permission::UiPanels,
            true,
        ));
        assert_eq!(
            runner_commands(&queue),
            Vec::<String>::new(),
            "allowed, but off"
        );
        assert!(app.plugin_status(&id("word-count")).is_none());

        let _ = app.update(Message::PluginEnabled(id("word-count"), true));
        assert_eq!(runner_commands(&queue), ["load word-count [ui.panels]"]);
        assert_eq!(
            app.plugin_status(&id("word-count")),
            Some(&plugin_run::Status::Starting)
        );
        // Others stay off.
        assert!(app.plugin_status(&id("quiet")).is_none());
    }

    #[test]
    fn a_plugin_is_loaded_afresh_with_what_it_is_allowed_now() {
        let tmp = TempDir::new();
        let (mut app, queue) = app_with_runner(&tmp);
        let word = id("word-count");
        let _ = app.update(Message::PluginEnabled(word.clone(), true));
        let _ = app.update(Message::PluginPermission(
            word.clone(),
            Permission::MessagesRead,
            true,
        ));
        let _ = app.update(Message::PluginPermission(
            word.clone(),
            Permission::MessagesRead,
            false,
        ));
        assert_eq!(
            runner_commands(&queue),
            [
                "load word-count []",
                "load word-count [messages.read]",
                "load word-count []"
            ]
        );
        // Off again: unloaded and forgotten, panel and all.
        let _ = app.update(Message::PluginReport(plugin_run::Report::Panel(
            word.clone(),
            "12 words".to_owned(),
        )));
        assert_eq!(app.plugin_panels(), [("word-count", "12 words")]);
        let _ = app.update(Message::PluginEnabled(word.clone(), false));
        assert_eq!(runner_commands(&queue), ["unload word-count"]);
        assert_eq!(app.plugin_panels(), []);
        assert!(app.plugin_status(&word).is_none());
    }

    #[test]
    fn a_grant_the_manifest_never_asked_for_is_not_passed_on() {
        let tmp = TempDir::new();
        let (mut app, queue) = app_with_runner(&tmp);
        // A hand-edited settings file can say anything.
        app.settings
            .set_plugin_permission(&id("quiet"), Permission::MessagesSend, true);
        app.settings.set_plugin_enabled(&id("quiet"), true);
        app.plugins_changed = true;
        let _ = app.update(Message::PluginsRescan);
        assert_eq!(runner_commands(&queue), ["load quiet []"]);
    }

    #[test]
    fn a_plugin_that_cannot_be_turned_on_is_not_run_even_if_the_file_says_so() {
        let tmp = TempDir::new();
        let (mut app, queue) = app_with_runner(&tmp);
        app.settings.set_plugin_enabled(&id("future"), true);
        let _ = app.update(Message::PluginsRescan);
        assert_eq!(runner_commands(&queue), Vec::<String>::new());
    }

    #[test]
    fn the_messages_on_screen_go_to_a_plugin_allowed_to_read_them_once() {
        let tmp = TempDir::new();
        let (mut app, queue) = app_with_runner(&tmp);
        let word = id("word-count");
        let _ = app.update(Message::PluginEnabled(word.clone(), true));
        runner_commands(&queue);
        let first = app.shell().servers()[0].id;
        let _ = app.update(Message::Open(Page::Server(first)));
        assert_eq!(
            runner_commands(&queue),
            Vec::<String>::new(),
            "not allowed to read"
        );

        let _ = app.update(Message::PluginPermission(
            word.clone(),
            Permission::MessagesRead,
            true,
        ));
        let channel = app.shell().channel(first).unwrap();
        let shown = app
            .data()
            .messages(Snowflake::new(channel.0).unwrap())
            .filter(|m| !m.is_system() && !m.content.is_empty())
            .count();
        assert!(shown > 0, "the preview has something to read");
        let got = runner_commands(&queue);
        assert_eq!(got[0], "load word-count [messages.read]");
        assert_eq!(got.len() - 1, shown, "each message once");
        // Updating again hands over nothing new.
        let _ = app.update(Message::Back);
        let _ = app.update(Message::Forward);
        assert_eq!(runner_commands(&queue), Vec::<String>::new());
        // A plugin that stopped is not fed.
        let _ = app.update(Message::PluginReport(plugin_run::Report::Stopped(
            word,
            "it failed".to_owned(),
        )));
        assert!(!app.running.reads_messages());
    }

    #[test]
    fn the_window_draws_plugins_that_run_stopped_and_with_panels() {
        let tmp = TempDir::new();
        let (mut app, _queue) = app_with_runner(&tmp);
        let word = id("word-count");
        let _ = app.update(Message::PluginEnabled(word.clone(), true));
        let _ = app.update(Message::Open(Page::Settings));
        drop(crate::view::view(&app));
        let _ = app.update(Message::PluginReport(plugin_run::Report::Running(
            word.clone(),
        )));
        let _ = app.update(Message::PluginReport(plugin_run::Report::Panel(
            word.clone(),
            "7 words".to_owned(),
        )));
        drop(crate::view::view(&app));
        let first = app.shell().servers()[0].id;
        let _ = app.update(Message::Open(Page::Server(first)));
        drop(crate::view::view(&app));
        let _ = app.update(Message::PluginReport(plugin_run::Report::Stopped(
            word,
            "the plugin failed: unreachable".to_owned(),
        )));
        let _ = app.update(Message::Open(Page::Settings));
        drop(crate::view::view(&app));
    }

    #[test]
    fn choosing_the_same_theme_again_does_not_touch_the_file() {
        let tmp = TempDir::new();
        let file = tmp.path().join("settings.toml");
        let mut app = app();
        app.settings_file = Some(file.clone());
        let _ = app.update(Message::SelectTheme(id("argent")));
        std::fs::remove_file(&file).unwrap();

        let _ = app.update(Message::SelectTheme(id("argent")));
        assert!(!file.exists(), "nothing changed, so nothing is written");
    }

    #[test]
    fn a_theme_that_cannot_be_remembered_still_applies() {
        let tmp = TempDir::new();
        let blocker = tmp.write("blocker", "a file, not a folder");
        let mut app = app();
        app.settings_file = Some(blocker.join("settings.toml"));

        let task = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(task.units(), 1);
        assert_eq!(app.active(), Some(&id("argent")));
    }

    #[test]
    fn without_a_settings_folder_nothing_is_saved() {
        let mut app = app();
        assert!(app.settings_file.is_none());
        let _ = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(app.active(), Some(&id("argent")));
    }

    /// An app whose user themes live in `tmp/themes`, with a wallpaper ready at
    /// the returned path.
    fn app_with_themes_dir(tmp: &TempDir) -> (App, PathBuf) {
        let lake = builtin_themes()
            .unwrap()
            .into_iter()
            .find(|t| t.theme().meta.id.as_str() == "sunset-lake")
            .unwrap();
        let image = tmp.write("my photo.jpg", lake.wallpaper_bytes().unwrap());
        let mut app = app();
        app.user_dir = Some(tmp.path().join("themes"));
        (app, image)
    }

    fn type_into_the_form(app: &mut App, path: &Path, name: &str) {
        let _ = app.update(Message::ImportPathEdited(path.display().to_string()));
        let _ = app.update(Message::ImportNameEdited(name.to_owned()));
    }

    #[test]
    fn submitting_an_incomplete_form_does_no_work() {
        let tmp = TempDir::new();
        let (mut app, _image) = app_with_themes_dir(&tmp);
        let task = app.update(Message::ImportSubmitted);
        assert_eq!(task.units(), 0);
        assert!(!app.import().is_working());
        assert!(matches!(
            app.import().state(),
            crate::import::State::Failed(_)
        ));
    }

    #[test]
    fn a_wallpaper_becomes_a_theme_that_is_then_shown() {
        let tmp = TempDir::new();
        let (mut app, image) = app_with_themes_dir(&tmp);
        type_into_the_form(&mut app, &image, "My Photo");
        let _ = app.update(Message::ImportSchemeChosen(Scheme::Dark));

        // What the background task will do, on a copy so that the form itself
        // can be submitted below.
        let result = app
            .import()
            .clone()
            .start(app.user_dir.as_deref())
            .unwrap()
            .run();
        let new_id = result.clone().unwrap();
        assert_eq!(new_id, id("my-photo"));

        let task = app.update(Message::ImportSubmitted);
        assert_eq!(task.units(), 1, "the import runs in the background");
        assert!(app.import().is_working());
        // Pressing again while it runs starts nothing.
        assert_eq!(app.update(Message::ImportSubmitted).units(), 0);

        let task = app.update(Message::Imported(result));
        assert!(task.units() >= 1, "the new theme is prepared");
        assert!(matches!(
            app.import().state(),
            crate::import::State::Done(_)
        ));
        assert_eq!(
            app.import().path(),
            "",
            "the form is ready for the next one"
        );
        assert_eq!(app.active(), Some(&new_id));
        assert!(app.is_switching());
        let installed = app
            .catalog()
            .get(&new_id)
            .expect("the catalog was reloaded");
        assert!(!installed.is_built_in());
        assert_eq!(installed.theme().meta.name, "My Photo");

        // When its wallpaper is ready the window shows it.
        let prepared = prepare(installed);
        let _ = app.update(Message::ThemeReady(Box::new(prepared)));
        assert!(app.backdrop().is_some());
        assert!(!app.is_switching());
    }

    #[test]
    fn a_failed_import_changes_nothing_but_the_message() {
        let tmp = TempDir::new();
        let (mut app, _image) = app_with_themes_dir(&tmp);
        let themes_before = app.catalog().themes().len();
        type_into_the_form(&mut app, &tmp.path().join("missing.png"), "Nope");
        let result = app
            .import()
            .clone()
            .start(app.user_dir.as_deref())
            .unwrap()
            .run();
        assert!(result.is_err());
        let _ = app.update(Message::ImportSubmitted);

        let task = app.update(Message::Imported(result));
        assert_eq!(task.units(), 0);
        assert!(matches!(
            app.import().state(),
            crate::import::State::Failed(_)
        ));
        assert_eq!(app.import().name(), "Nope", "what was typed is kept");
        assert_eq!(app.catalog().themes().len(), themes_before);
        assert_eq!(app.active(), Some(&id("nocturne")));
    }

    #[test]
    fn dropping_a_file_opens_settings_and_fills_the_form() {
        let mut first = app();
        assert_eq!(first.shell().page(), Page::Home);
        let _ = first.update(Message::FileDropped(PathBuf::from("/pics/lake_view.png")));
        assert_eq!(first.shell().page(), Page::Settings);
        assert_eq!(first.import().path(), "/pics/lake_view.png");
        assert_eq!(first.import().name(), "lake view");

        // Something that is not an image still brings the user to the message.
        let mut second = app();
        let _ = second.update(Message::FileDropped(PathBuf::from("/docs/notes.txt")));
        assert_eq!(second.shell().page(), Page::Settings);
        assert_eq!(second.import().path(), "");
        assert!(matches!(
            second.import().state(),
            crate::import::State::Failed(_)
        ));
    }

    /// A valid theme manifest (no wallpaper) with this id and name.
    fn manifest(id: &str, name: &str) -> String {
        format!(
            r##"
[theme]
schema = 1
id = "{id}"
name = "{name}"
version = "0.1.0"

[palette]
background = "#000000"
surface = "#111111"
surface_raised = "#222222"
text = "#ffffff"
text_muted = "#aaaaaa"
accent = "#8888ff"
accent_text = "#000000"
success = "#00ff00"
warning = "#ffff00"
danger = "#ff0000"
"##
        )
    }

    /// An app showing the user theme `mine`, whose files are in the returned
    /// folder (inside `tmp`).
    fn app_showing_a_user_theme(tmp: &TempDir) -> (App, PathBuf) {
        let file = tmp.write("themes/mine/theme.toml", manifest("mine", "Mine"));
        let mut app = app();
        app.user_dir = Some(tmp.path().join("themes"));
        app.rescan();
        let task = app.select_theme(&id("mine"));
        assert_eq!(task.units(), 1);
        assert_eq!(app.active(), Some(&id("mine")));
        (app, file)
    }

    fn name_of(app: &App, theme: &str) -> Option<String> {
        app.catalog()
            .get(&id(theme))
            .map(|t| t.theme().meta.name.clone())
    }

    #[test]
    fn only_a_theme_from_the_users_folder_is_watched() {
        let tmp = TempDir::new();
        let (mut app, _file) = app_showing_a_user_theme(&tmp);
        assert!(app.is_watching());

        let _ = app.update(Message::SelectTheme(id("argent")));
        assert!(!app.is_watching(), "built-in themes cannot change");
        assert_eq!(app.update(Message::CheckFiles).units(), 0);

        let _ = app.update(Message::SelectTheme(id("mine")));
        assert!(app.is_watching());
    }

    #[test]
    fn the_clock_runs_while_a_user_theme_is_in_use_or_settings_is_open() {
        let tmp = TempDir::new();
        let (mut app, _file) = app_showing_a_user_theme(&tmp);
        let with_clock = app.subscription().units();

        let _ = app.update(Message::SelectTheme(id("argent")));
        let without_clock = app.subscription().units();
        assert_eq!(without_clock, 1, "only the keys and dropped files");
        assert_eq!(with_clock, without_clock + 1, "and the clock");

        // Settings shows the list of themes, which has to be current.
        let _ = app.update(Message::Open(Page::Settings));
        assert_eq!(app.subscription().units(), without_clock + 1);
        let _ = app.update(Message::Open(Page::Home));
        assert_eq!(app.subscription().units(), without_clock);
    }

    #[test]
    fn a_theme_added_by_hand_shows_up_without_restarting() {
        let tmp = TempDir::new();
        let (mut app, _file) = app_showing_a_user_theme(&tmp);
        let _ = app.update(Message::Open(Page::Settings));
        assert!(app.catalog().get(&id("fresh")).is_none());
        assert_eq!(app.update(Message::CheckFiles).units(), 0);

        tmp.write("themes/fresh/theme.toml", manifest("fresh", "Fresh"));
        let task = app.update(Message::CheckFiles);

        assert_eq!(task.units(), 0, "nothing needs preparing");
        assert_eq!(name_of(&app, "fresh").as_deref(), Some("Fresh"));
        assert_eq!(app.active(), Some(&id("mine")), "the theme in use stays");
    }

    #[test]
    fn a_theme_deleted_by_hand_leaves_the_list_but_the_one_in_use_stays_shown() {
        let tmp = TempDir::new();
        let (mut app, _file) = app_showing_a_user_theme(&tmp);
        tmp.write("themes/other/theme.toml", manifest("other", "Other"));
        let _ = app.update(Message::CheckFiles);
        assert!(app.catalog().get(&id("other")).is_some());
        let look = app.look().clone();

        std::fs::remove_dir_all(tmp.path().join("themes/other")).unwrap();
        let _ = app.update(Message::CheckFiles);
        assert!(app.catalog().get(&id("other")).is_none());

        // The theme being shown can go too: it keeps its look, and says why.
        std::fs::remove_dir_all(tmp.path().join("themes/mine")).unwrap();
        let _ = app.update(Message::CheckFiles);
        assert!(app.catalog().get(&id("mine")).is_none());
        assert_eq!(app.active(), Some(&id("mine")));
        assert_eq!(app.look(), &look);
        assert!(app.reload_error().is_some());

        // Choosing another theme works, and the old complaint goes away.
        let _ = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(app.active(), Some(&id("argent")));
        assert_eq!(app.reload_error(), None);
    }

    #[test]
    fn a_typo_in_the_theme_in_use_does_not_switch_it_away() {
        let tmp = TempDir::new();
        let (mut app, file) = app_showing_a_user_theme(&tmp);
        let look = app.look().clone();

        // Both the theme and the folder checks see this edit in the same look.
        std::fs::write(&file, "typo {{").unwrap();
        let task = app.update(Message::CheckFiles);

        assert_eq!(task.units(), 0);
        assert_eq!(app.active(), Some(&id("mine")), "still the theme in use");
        assert_eq!(app.look(), &look, "still looks the same");
        assert!(app.reload_error().is_some());
        assert!(
            app.catalog().get(&id("mine")).is_none(),
            "not listed while broken"
        );
        assert!(
            matches!(
                app.catalog().errors(),
                [lumina_theme::LoadError::Invalid { .. }]
            ),
            "{:?}",
            app.catalog().errors()
        );

        // Fixing it brings it back, in the list and on screen.
        std::fs::write(&file, manifest("mine", "Mine, fixed")).unwrap();
        assert_eq!(app.update(Message::CheckFiles).units(), 1);
        assert_eq!(name_of(&app, "mine").as_deref(), Some("Mine, fixed"));
        assert_eq!(app.reload_error(), None);
        assert!(app.catalog().errors().is_empty());
    }

    #[test]
    fn renaming_the_theme_in_use_updates_what_is_remembered() {
        let tmp = TempDir::new();
        let (mut app, file) = app_showing_a_user_theme(&tmp);
        let saved = tmp.path().join("config").join("settings.toml");
        app.settings_file = Some(saved.clone());

        std::fs::write(&file, manifest("renamed", "Renamed")).unwrap();
        let _ = app.update(Message::CheckFiles);

        assert_eq!(
            Settings::load(&saved).unwrap().theme(),
            Some(&id("renamed"))
        );
    }

    #[test]
    fn an_edit_of_the_theme_in_use_is_shown_without_restarting() {
        let tmp = TempDir::new();
        let (mut app, file) = app_showing_a_user_theme(&tmp);
        assert_eq!(app.update(Message::CheckFiles).units(), 0, "nothing yet");

        std::fs::write(&file, manifest("mine", "Mine, edited")).unwrap();
        let task = app.update(Message::CheckFiles);

        assert_eq!(task.units(), 1, "the edited theme is prepared");
        assert_eq!(name_of(&app, "mine").as_deref(), Some("Mine, edited"));
        assert!(app.is_switching());
        assert_eq!(app.reload_error(), None);
        assert_eq!(app.active(), Some(&id("mine")));
        // And it is looked at once, not on every tick.
        assert_eq!(app.update(Message::CheckFiles).units(), 0);
    }

    #[test]
    fn a_broken_edit_keeps_the_last_good_theme_and_says_why_once() {
        let tmp = TempDir::new();
        let (mut app, file) = app_showing_a_user_theme(&tmp);
        let look = app.look().clone();

        std::fs::write(&file, "half saved {{").unwrap();
        assert_eq!(app.update(Message::CheckFiles).units(), 0);
        let error = app.reload_error().expect("the user is told").to_owned();
        assert_ne!(error, "");
        assert_eq!(app.look(), &look);
        assert_eq!(app.active(), Some(&id("mine")));

        // Still broken on the next look: nothing new happens.
        assert_eq!(app.update(Message::CheckFiles).units(), 0);
        assert_eq!(app.reload_error(), Some(error.as_str()));

        // Fixing it clears the message and applies the fix.
        std::fs::write(&file, manifest("mine", "Mine, fixed")).unwrap();
        assert_eq!(app.update(Message::CheckFiles).units(), 1);
        assert_eq!(app.reload_error(), None);
        assert_eq!(name_of(&app, "mine").as_deref(), Some("Mine, fixed"));
    }

    #[test]
    fn changing_the_id_in_the_manifest_follows_the_folder() {
        let tmp = TempDir::new();
        let (mut app, file) = app_showing_a_user_theme(&tmp);

        std::fs::write(&file, manifest("renamed", "Renamed")).unwrap();
        assert_eq!(app.update(Message::CheckFiles).units(), 1);

        assert_eq!(app.active(), Some(&id("renamed")));
        assert!(app.catalog().get(&id("mine")).is_none());
        assert_eq!(name_of(&app, "renamed").as_deref(), Some("Renamed"));
        assert!(app.is_watching());
    }

    #[test]
    fn taking_the_id_of_a_built_in_theme_is_reported_and_can_be_undone() {
        let tmp = TempDir::new();
        let (mut app, file) = app_showing_a_user_theme(&tmp);

        std::fs::write(&file, manifest("nocturne", "Impostor")).unwrap();
        assert_eq!(app.update(Message::CheckFiles).units(), 0);
        assert!(app.reload_error().is_some());
        assert!(app.catalog().get(&id("nocturne")).unwrap().is_built_in());
        assert!(matches!(
            app.catalog().errors(),
            [lumina_theme::LoadError::ShadowsBuiltIn { .. }]
        ));

        std::fs::write(&file, manifest("mine", "Mine again")).unwrap();
        assert_eq!(app.update(Message::CheckFiles).units(), 1);
        assert_eq!(app.reload_error(), None);
        assert_eq!(name_of(&app, "mine").as_deref(), Some("Mine again"));
        assert!(app.catalog().errors().is_empty());
    }

    #[test]
    fn choosing_another_theme_forgets_an_old_edit_error() {
        let tmp = TempDir::new();
        let (mut app, file) = app_showing_a_user_theme(&tmp);
        std::fs::write(&file, "broken {{").unwrap();
        let _ = app.update(Message::CheckFiles);
        assert!(app.reload_error().is_some());

        let _ = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(app.reload_error(), None);
    }

    #[test]
    fn shortcuts_navigate_like_the_buttons() {
        let mut app = app();
        let first = app.shell().servers()[0].id;
        let second = app.shell().servers()[1].id;
        let press = |app: &mut App, shortcut| {
            let task = app.update(Message::Shortcut(shortcut));
            assert_eq!(task.units(), 0, "{shortcut:?} needs no background work");
        };

        press(&mut app, Shortcut::Server(1));
        assert_eq!(app.shell().page(), Page::Server(second));
        press(&mut app, Shortcut::Server(0));
        assert_eq!(app.shell().page(), Page::Server(first));
        press(&mut app, Shortcut::Back);
        assert_eq!(app.shell().page(), Page::Server(second));
        press(&mut app, Shortcut::Forward);
        assert_eq!(app.shell().page(), Page::Server(first));
        press(&mut app, Shortcut::Settings);
        assert_eq!(app.shell().page(), Page::Settings);
        press(&mut app, Shortcut::Home);
        assert_eq!(app.shell().page(), Page::Home);
        press(&mut app, Shortcut::AdjacentServer(Step::Next));
        assert_eq!(app.shell().page(), Page::Server(first));
        press(&mut app, Shortcut::AdjacentServer(Step::Previous));
        assert_eq!(app.shell().page(), Page::Home);

        // A place with no server behind it does nothing.
        press(&mut app, Shortcut::Server(8));
        press(&mut app, Shortcut::Server(usize::MAX));
        assert_eq!(app.shell().page(), Page::Home);
        // Nothing to go back to is not an error either.
        let mut fresh = self::app();
        press(&mut fresh, Shortcut::Back);
        press(&mut fresh, Shortcut::Forward);
        assert_eq!(fresh.shell().page(), Page::Home);
    }

    fn key_press(key: keyboard::Key, modifiers: keyboard::Modifiers) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    }

    #[test]
    fn only_keys_no_widget_used_are_shortcuts_but_drops_always_count() {
        let settings_key = || {
            key_press(
                keyboard::Key::Character(",".into()),
                keyboard::Modifiers::COMMAND,
            )
        };
        assert!(matches!(
            input_event(settings_key(), event::Status::Ignored),
            Some(Message::Shortcut(Shortcut::Settings))
        ));
        // A text field already used this key press.
        assert!(input_event(settings_key(), event::Status::Captured).is_none());

        let dropped = || Event::Window(window::Event::FileDropped(PathBuf::from("/a/b.png")));
        assert!(matches!(
            input_event(dropped(), event::Status::Captured),
            Some(Message::FileDropped(_))
        ));

        // Plain typing and unrelated events mean nothing.
        let typing = key_press(
            keyboard::Key::Character("a".into()),
            keyboard::Modifiers::empty(),
        );
        assert!(input_event(typing, event::Status::Ignored).is_none());
        assert!(
            input_event(
                Event::Window(window::Event::Focused),
                event::Status::Ignored
            )
            .is_none()
        );
    }

    #[test]
    fn choosing_a_channel_opens_its_server_and_is_remembered() {
        let mut app = app();
        let (server, other) = (ServerId(2), ServerId(3));
        let channels = channels_of(&app, server);

        let _ = app.update(Message::OpenChannel(server, channels[1]));
        assert_eq!(app.shell().page(), Page::Server(server));
        assert_eq!(app.shell().channel(server), Some(channels[1]));

        // Going elsewhere and coming back finds the same channel.
        let _ = app.update(Message::Open(Page::Server(other)));
        assert_eq!(
            app.shell().channel(other),
            Some(channels_of(&app, other)[0])
        );
        let _ = app.update(Message::Open(Page::Server(server)));
        assert_eq!(app.shell().channel(server), Some(channels[1]));

        // Unknown servers and channels are ignored, whole.
        let before = app.shell().clone();
        let _ = app.update(Message::OpenChannel(ServerId(999), channels[0]));
        let _ = app.update(Message::OpenChannel(server, ChannelId(999)));
        assert_eq!(app.shell(), &before);
    }

    #[test]
    fn channel_shortcuts_stay_in_the_server_being_shown() {
        let mut app = app();
        let channels = channels_of(&app, ServerId(4));
        let press = |app: &mut App, step| {
            let task = app.update(Message::Shortcut(Shortcut::AdjacentChannel(step)));
            assert_eq!(task.units(), 0);
        };

        // On Home there is no channel to move through.
        let before = app.shell().clone();
        press(&mut app, Step::Next);
        assert_eq!(app.shell(), &before);

        let _ = app.update(Message::Open(Page::Server(ServerId(4))));
        press(&mut app, Step::Next);
        assert_eq!(app.shell().channel(ServerId(4)), Some(channels[1]));
        press(&mut app, Step::Previous);
        press(&mut app, Step::Previous);
        assert_eq!(
            app.shell().channel(ServerId(4)),
            channels.last().copied(),
            "round the top to the bottom"
        );
        assert_eq!(app.shell().page(), Page::Server(ServerId(4)));
        assert_eq!(
            app.shell().channel(ServerId(1)),
            Some(channels_of(&app, ServerId(1))[0]),
            "others untouched"
        );
    }

    /// A message in `channel` of server `server`, as the gateway would send it.
    fn arrives(channel: u64, number: u64, mentions_user: bool) -> GatewayEvent {
        let mentions = if mentions_user {
            r#"[{"id":"1000","username":"preview user"}]"#
        } else {
            "[]"
        };
        let text = format!(
            r#"{{"op":0,"s":99,"t":"MESSAGE_CREATE","d":{{"id":"{number}","channel_id":"{channel}",
                "author":{{"id":"1001","username":"mira"}},"content":"hello",
                "timestamp":"2026-12-06T10:29:00+00:00","mentions":{mentions}}}}}"#
        );
        match lumina_discord::gateway::parse(&text).unwrap() {
            lumina_discord::gateway::Incoming::Dispatch { event, .. } => event,
            other => panic!("{other:?}"),
        }
    }

    fn account(user: u64, servers: &[u64]) -> Account {
        Account {
            user: lumina_discord::User {
                id: Snowflake::new(user).unwrap(),
                username: "ada".to_owned(),
                global_name: Some("Ada".to_owned()),
                avatar: None,
                bot: false,
            },
            guilds: servers
                .iter()
                .map(|number| lumina_discord::Guild {
                    id: Snowflake::new(*number).unwrap(),
                    name: format!("Server {number}"),
                    icon: None,
                    channels: Vec::new(),
                    threads: Vec::new(),
                })
                .collect(),
            revocable: Token::new("the-refresh-secret"),
        }
    }

    fn client() -> Option<Snowflake> {
        Snowflake::new(1_234)
    }

    /// An application whose user went through the browser and came back as Ada,
    /// in servers 7 and 8.
    fn signed_in_app() -> App {
        let mut app = app();
        // The user was looking at a made-up server when they decided to sign in.
        let server = app.shell().servers()[0].id;
        let _ = app.update(Message::Open(Page::Server(server)));
        let _ = app.update(Message::Open(Page::Settings));
        let _ = app.start_sign_in(client(), How::InBrowser);
        let _ = app.update(Message::SignInProgress(Progress::Finished(Ok(account(
            42,
            &[7, 8],
        )))));
        app
    }

    fn shown_name(app: &App) -> Option<&str> {
        app.data().me().map(lumina_discord::User::display_name)
    }

    #[test]
    fn signing_in_without_a_registered_application_says_so_and_changes_nothing() {
        let mut app = app();
        let _ = app.start_sign_in(None, How::InBrowser);
        assert!(
            matches!(app.sign_in(), SignIn::Failed(text) if text.contains("not been registered")),
            "{:?}",
            app.sign_in()
        );
        assert!(!app.is_signed_in());
        assert_eq!(shown_name(&app), Some("Preview User"));
    }

    #[test]
    fn starting_a_sign_in_waits_for_the_browser_and_only_one_at_a_time() {
        let mut app = app();
        let _ = app.start_sign_in(client(), How::InBrowser);
        assert!(matches!(app.sign_in(), SignIn::Waiting { .. }));
        // The preview stays until the account arrives.
        assert_eq!(shown_name(&app), Some("Preview User"));

        // A second press neither starts another nor drops the first.
        let _ = app.start_sign_in(client(), How::InBrowser);
        assert!(matches!(app.sign_in(), SignIn::Waiting { .. }));

        let _ = app.update(Message::SignInCancelled);
        assert!(matches!(app.sign_in(), SignIn::Stopping));
        let _ = app.start_sign_in(client(), How::InBrowser);
        assert!(
            matches!(app.sign_in(), SignIn::Stopping),
            "not while the first is closing"
        );
        let _ = app.update(Message::SignInProgress(Progress::Finished(Err(
            account::Stop::Cancelled,
        ))));
        assert!(matches!(app.sign_in(), SignIn::Idle));
        assert_eq!(shown_name(&app), Some("Preview User"));
    }

    #[test]
    fn an_account_that_signs_in_replaces_the_whole_preview() {
        let app = signed_in_app();
        assert!(app.is_signed_in());
        assert_eq!(shown_name(&app), Some("Ada"));
        assert_eq!(app.shell().user().name, "Ada");
        let names: Vec<&str> = app
            .shell()
            .servers()
            .iter()
            .map(|server| server.name.as_str())
            .collect();
        assert_eq!(names, ["Server 7", "Server 8"]);
        // Nothing made up is left: no messages, nothing unread, no way back to
        // a server that is not there.
        let general = Snowflake::new(101).unwrap();
        assert_eq!(app.data().messages(general).count(), 0);
        assert!(
            app.shell()
                .servers()
                .iter()
                .all(|server| !server.unread && server.mentions == 0)
        );
        // The way back leads to Home, not to a made-up server that is gone.
        assert_eq!(app.shell().page(), Page::Settings);
        let mut shell = app.shell().clone();
        shell.back();
        assert_eq!(shell.page(), Page::Home);
        assert!(!shell.can_go_back());
        // The token that ends the grant is kept, for signing out.
        assert_eq!(
            app.grant.as_ref().map(Token::expose),
            Some("the-refresh-secret")
        );
    }

    #[test]
    fn the_account_of_a_user_with_no_servers_is_fine() {
        let mut app = app();
        let _ = app.start_sign_in(client(), How::InBrowser);
        let _ = app.update(Message::SignInProgress(Progress::Finished(Ok(account(
            42,
            &[],
        )))));
        assert!(app.is_signed_in());
        assert_eq!(app.shell().servers(), []);
        assert_eq!(app.shell().user().name, "Ada");
    }

    #[test]
    fn signing_out_brings_the_preview_back_and_hands_over_the_token_once() {
        let mut app = signed_in_app();
        let token = app.forget_account().expect("there was a sign-in");
        assert_eq!(token.expose(), "the-refresh-secret");

        assert!(!app.is_signed_in());
        assert!(matches!(app.sign_in(), SignIn::Idle));
        assert_eq!(shown_name(&app), Some("Preview User"));
        assert!(app.shell().servers().len() > 2, "the preview is back");
        assert!(app.shell().servers().iter().any(|server| server.unread));
        assert_eq!(app.shell().page(), Page::Settings);
        // Nothing is left to end the grant with.
        assert!(app.grant.is_none());
        assert!(app.forget_account().is_none(), "only once");
    }

    #[test]
    fn signing_out_when_not_signed_in_changes_nothing() {
        let mut app = app();
        let before = app.shell().servers().len();
        let _ = app.update(Message::SignOutPressed);
        assert_eq!(shown_name(&app), Some("Preview User"));
        assert_eq!(app.shell().servers().len(), before);
    }

    #[test]
    fn a_grant_that_arrives_after_cancelling_is_not_used() {
        let mut app = app();
        let _ = app.start_sign_in(client(), How::InBrowser);
        let _ = app.update(Message::SignInCancelled);
        let _ = app.update(Message::SignInProgress(Progress::Finished(Ok(account(
            42,
            &[7],
        )))));
        assert!(!app.is_signed_in());
        assert_eq!(shown_name(&app), Some("Preview User"));
        assert!(app.grant.is_none());
    }

    #[test]
    fn an_account_nobody_is_waiting_for_is_not_shown() {
        let mut app = app();
        let _ = app.update(Message::SignInProgress(Progress::Finished(Ok(account(
            42,
            &[7],
        )))));
        assert!(!app.is_signed_in());
        assert_eq!(shown_name(&app), Some("Preview User"));
        assert!(app.grant.is_none());
    }

    #[test]
    fn a_failed_sign_in_leaves_the_preview_and_says_why() {
        let mut app = app();
        let _ = app.start_sign_in(client(), How::InBrowser);
        let _ = app.update(Message::SignInProgress(Progress::Finished(Err(
            account::Stop::Failed("because".to_owned()),
        ))));
        assert!(matches!(app.sign_in(), SignIn::Failed(text) if text == "because"));
        assert_eq!(shown_name(&app), Some("Preview User"));
        // And it can be tried again.
        let _ = app.start_sign_in(client(), How::InBrowser);
        assert!(matches!(app.sign_in(), SignIn::Waiting { .. }));
    }

    #[test]
    fn a_grant_that_could_not_be_ended_is_told_but_never_over_something_newer() {
        let words = "could not end it".to_owned();

        let mut app = app();
        app.revoked(Err(words.clone()));
        assert!(matches!(app.sign_in(), SignIn::Failed(text) if *text == words));

        let mut signed_in = signed_in_app();
        signed_in.revoked(Err(words.clone()));
        assert!(signed_in.is_signed_in());

        let mut waiting = app_with_waiting_sign_in();
        waiting.revoked(Err(words));
        assert!(matches!(waiting.sign_in(), SignIn::Waiting { .. }));

        let mut fine = app_with_waiting_sign_in();
        fine.revoked(Ok(()));
        assert!(matches!(fine.sign_in(), SignIn::Waiting { .. }));
    }

    fn app_with_waiting_sign_in() -> App {
        let mut app = app();
        let _ = app.start_sign_in(client(), How::InBrowser);
        app
    }

    #[test]
    fn every_stage_of_signing_in_can_be_drawn() {
        let mut app = app();
        let draw = |app: &App| drop(crate::view::view(app));
        draw(&app);
        let _ = app.start_sign_in(None, How::InBrowser);
        draw(&app);
        let _ = app.start_sign_in(client(), How::InBrowser);
        draw(&app);
        let _ = app.update(Message::SignInProgress(Progress::Address(
            "https://example.test/".to_owned(),
        )));
        draw(&app);
        let _ = app.update(Message::SignInProgress(Progress::Returned));
        draw(&app);
        let _ = app.update(Message::SignInProgress(Progress::Finished(Ok(account(
            42,
            &[7, 8],
        )))));
        // Every page of a signed-in user: settings, home, a server.
        draw(&app);
        let _ = app.update(Message::Open(Page::Home));
        draw(&app);
        let _ = app.update(Message::Open(Page::Server(app.shell().servers()[0].id)));
        draw(&app);
        let _ = app.forget_account();
        draw(&app);

        // The credential store: missing, working, and what went wrong with it.
        let _ = app.update(Message::VaultOpened(Opened(Err("no bus".to_owned()))));
        draw(&app);
        let _ = app.update(Message::VaultOpened(Opened(Ok(
            Arc::new(Flaky::default()) as Vault
        ))));
        let _ = app.update(Message::SignInProgress(Progress::NotKept(
            "denied".to_owned(),
        )));
        draw(&app);
        let _ = app.update(Message::KeepToggled(false));
        draw(&app);
        let _ = app.start_sign_in(client(), How::FromSaved);
        draw(&app);
    }

    // Staying signed in.

    /// Gives `app` a credential store that works, and the store itself.
    fn with_vault(app: &mut App) -> Arc<Flaky> {
        let store = Arc::new(Flaky::default());
        app.vault = Some(Opened(Ok(Arc::clone(&store) as Vault)));
        store
    }

    fn finish_sign_in(app: &mut App) {
        let _ = app.update(Message::SignInProgress(Progress::Finished(Ok(account(
            42,
            &[7],
        )))));
    }

    #[test]
    fn a_sign_in_is_remembered_as_kept_when_there_is_a_store_and_the_user_wants_it() {
        let mut app = app();
        let _store = with_vault(&mut app);
        let _ = app.start_sign_in(client(), How::InBrowser);
        finish_sign_in(&mut app);
        assert!(app.has_saved_sign_in());
    }

    #[test]
    fn a_sign_in_is_not_remembered_as_kept_without_the_wish_a_store_or_when_keeping_failed() {
        // The user does not want to stay signed in.
        let mut app = app();
        let _store = with_vault(&mut app);
        let _ = app.update(Message::KeepToggled(false));
        let _ = app.start_sign_in(client(), How::InBrowser);
        finish_sign_in(&mut app);
        assert!(!app.has_saved_sign_in());

        // The system has no credential store.
        let mut app = self::app();
        app.vault = Some(Opened(Err("no secret service".to_owned())));
        let _ = app.start_sign_in(client(), How::InBrowser);
        finish_sign_in(&mut app);
        assert!(!app.has_saved_sign_in());

        // The store is still being opened.
        let mut app = self::app();
        let _ = app.start_sign_in(client(), How::InBrowser);
        finish_sign_in(&mut app);
        assert!(!app.has_saved_sign_in());

        // The store said no to the token.
        let mut app = self::app();
        let _store = with_vault(&mut app);
        let _ = app.start_sign_in(client(), How::InBrowser);
        let _ = app.update(Message::SignInProgress(Progress::NotKept(
            "denied".to_owned(),
        )));
        finish_sign_in(&mut app);
        assert!(!app.has_saved_sign_in());
        assert_eq!(app.keep_problem(), Some("denied"));
    }

    #[test]
    fn a_new_attempt_forgets_the_last_problem_with_keeping() {
        let mut app = app();
        let _ = app.update(Message::SignInProgress(Progress::NotKept("x".to_owned())));
        assert_eq!(app.keep_problem(), Some("x"));
        let _ = app.start_sign_in(client(), How::InBrowser);
        assert_eq!(app.keep_problem(), None);

        let _ = app.update(Message::Forgotten(Err("stuck".to_owned())));
        assert_eq!(app.keep_problem(), Some("stuck"));
        let _ = app.update(Message::Forgotten(Ok(())));
        assert_eq!(app.keep_problem(), None);
    }

    #[test]
    fn a_kept_sign_in_is_restored_when_the_store_opens() {
        let mut app = app();
        app.settings.set_saved_sign_in(true);
        let store = Arc::new(Flaky::default());
        let opened = Opened(Ok(store as Vault));
        let _ = app.vault_opened(opened, client());
        assert!(matches!(app.sign_in(), SignIn::Restoring));
        assert_eq!(app.vault_problem(), None);
    }

    #[test]
    fn nothing_is_restored_without_a_kept_sign_in_a_store_the_wish_or_an_application() {
        let usable = || Opened(Ok(Arc::new(Flaky::default()) as Vault));

        // Nothing was kept: the store is not even asked.
        let mut app = app();
        let _ = app.vault_opened(usable(), client());
        assert!(matches!(app.sign_in(), SignIn::Idle));

        // The store is not there.
        let mut app = self::app();
        app.settings.set_saved_sign_in(true);
        let _ = app.vault_opened(Opened(Err("no bus".to_owned())), client());
        assert!(matches!(app.sign_in(), SignIn::Idle));
        assert_eq!(app.vault_problem(), Some("no bus"));

        // The user does not want it.
        let mut app = self::app();
        app.settings.set_saved_sign_in(true);
        app.settings.set_keep_signed_in(false);
        let _ = app.vault_opened(usable(), client());
        assert!(matches!(app.sign_in(), SignIn::Idle));

        // The application is not registered.
        let mut app = self::app();
        app.settings.set_saved_sign_in(true);
        let _ = app.vault_opened(usable(), None);
        assert!(matches!(app.sign_in(), SignIn::Idle));
    }

    #[test]
    fn pressing_sign_in_uses_the_kept_sign_in_if_there_is_one_and_the_browser_if_not() {
        let mut app = app();
        let _ = app.sign_in_pressed(client());
        assert!(matches!(app.sign_in(), SignIn::Waiting { .. }));

        let mut app = self::app();
        app.settings.set_saved_sign_in(true);
        let _ = app.sign_in_pressed(client());
        assert!(matches!(app.sign_in(), SignIn::Restoring));

        // Not if the user no longer wants it kept.
        let mut app = self::app();
        app.settings.set_saved_sign_in(true);
        app.settings.set_keep_signed_in(false);
        let _ = app.sign_in_pressed(client());
        assert!(matches!(app.sign_in(), SignIn::Waiting { .. }));
    }

    #[test]
    fn a_kept_sign_in_that_is_gone_or_no_longer_good_is_forgotten_and_said() {
        let mut app = app();
        app.settings.set_saved_sign_in(true);
        let _ = app.start_sign_in(client(), How::FromSaved);
        let _ = app.update(Message::SignInProgress(Progress::Finished(Err(
            account::Stop::Expired,
        ))));
        assert!(!app.has_saved_sign_in());
        assert!(matches!(app.sign_in(), SignIn::Failed(text) if text == account::EXPIRED));

        let mut app = self::app();
        app.settings.set_saved_sign_in(true);
        let _ = app.start_sign_in(client(), How::FromSaved);
        let _ = app.update(Message::SignInProgress(Progress::Finished(Err(
            account::Stop::NothingSaved,
        ))));
        assert!(!app.has_saved_sign_in());
        assert!(matches!(app.sign_in(), SignIn::Idle));
    }

    #[test]
    fn a_kept_sign_in_that_could_not_be_tried_stays_kept() {
        let mut app = app();
        app.settings.set_saved_sign_in(true);
        let _ = app.start_sign_in(client(), How::FromSaved);
        let _ = app.update(Message::SignInProgress(Progress::Finished(Err(
            account::Stop::Failed("down".to_owned()),
        ))));
        assert!(app.has_saved_sign_in(), "the next try may work");
    }

    #[test]
    fn a_restored_sign_in_shows_the_account_and_stays_kept() {
        let mut app = app();
        let _store = with_vault(&mut app);
        app.settings.set_saved_sign_in(true);
        let _ = app.start_sign_in(client(), How::FromSaved);
        finish_sign_in(&mut app);
        assert!(app.is_signed_in());
        assert_eq!(shown_name(&app), Some("Ada"));
        assert!(app.has_saved_sign_in());
    }

    #[test]
    fn choosing_not_to_stay_signed_in_forgets_what_was_kept_and_is_remembered() {
        let tmp = TempDir::new();
        let file = tmp.path().join("settings.toml");
        let mut app = app();
        app.settings_file = Some(file.clone());
        app.settings.set_saved_sign_in(true);
        let _ = app.update(Message::KeepToggled(false));
        assert!(!app.keep_signed_in());
        assert!(!app.has_saved_sign_in());
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("keep_signed_in = false"), "{written}");
        assert!(!written.contains("saved_sign_in"), "{written}");

        // And back: nothing is kept until the next sign-in.
        let _ = app.update(Message::KeepToggled(true));
        assert!(app.keep_signed_in());
        assert!(!app.has_saved_sign_in());
        assert!(
            !std::fs::read_to_string(&file)
                .unwrap()
                .contains("keep_signed_in")
        );
    }

    #[test]
    fn signing_out_forgets_that_a_sign_in_was_kept() {
        let mut app = signed_in_app();
        app.settings.set_saved_sign_in(true);
        let _ = app.update(Message::SignOutPressed);
        assert!(!app.has_saved_sign_in());
        assert!(!app.is_signed_in());
    }

    #[test]
    fn the_store_is_a_problem_only_once_it_is_known_to_be_missing() {
        let mut app = app();
        assert_eq!(app.vault_problem(), None, "still being opened");
        let _ = app.update(Message::VaultOpened(Opened(Err("no bus".to_owned()))));
        assert_eq!(app.vault_problem(), Some("no bus"));
        let _ = app.update(Message::VaultOpened(Opened(Ok(
            Arc::new(Flaky::default()) as Vault
        ))));
        assert_eq!(app.vault_problem(), None);
    }

    #[test]
    fn the_keeper_follows_the_choice_and_the_store() {
        let mut app = app();
        assert!(!app.keeper().keeps(), "no store yet");
        let _store = with_vault(&mut app);
        assert!(app.keeper().keeps());
        let _ = app.update(Message::KeepToggled(false));
        assert!(!app.keeper().keeps());
    }

    #[test]
    fn the_preview_arrives_as_events_and_fills_the_data() {
        let app = app();
        assert_eq!(app.data().guilds().len(), app.shell().servers().len());
        assert_eq!(
            app.data().me().map(lumina_discord::User::display_name),
            Some("Preview User")
        );
        let general = lumina_discord::Snowflake::new(101).unwrap();
        assert!(app.data().messages(general).count() > 0);
        assert_eq!(app.shell().user().name, "Preview User");
    }

    #[test]
    fn the_preview_starts_with_only_what_it_marks_as_new() {
        let app = app();
        let unread: Vec<u64> = app
            .shell()
            .servers()
            .iter()
            .flat_map(|server| channels_of(&app, server.id))
            .filter(|channel| app.shell().is_unread(*channel))
            .map(|channel| channel.0)
            .collect();
        let mut expected: Vec<u64> = preview::UNREAD
            .iter()
            .map(|(server, room, _)| preview::channel_number(*server, *room))
            .collect();
        expected.sort_unstable();
        let mut unread = unread;
        unread.sort_unstable();
        assert_eq!(unread, expected);
        let flagged = app.shell().servers().iter().filter(|s| s.unread).count();
        assert_eq!(flagged, 4);
        assert_eq!(app.shell().server(ServerId(1)).unwrap().mentions, 2);
        assert_eq!(app.shell().server(ServerId(4)).unwrap().mentions, 11);
    }

    #[test]
    fn a_message_in_a_channel_not_on_screen_becomes_unread_and_counts_mentions() {
        let mut app = app();
        let channel = ChannelId(301); // server 3, "general": all read at the start
        assert!(!app.shell().is_unread(channel));
        let _ = app.update(Message::Gateway(arrives(301, 9_000_001, false)));
        assert!(app.shell().is_unread(channel));
        assert_eq!(app.shell().server(ServerId(3)).unwrap().mentions, 0);
        let _ = app.update(Message::Gateway(arrives(301, 9_000_002, true)));
        assert_eq!(app.shell().server(ServerId(3)).unwrap().mentions, 1);
        // And the message is in the data, last.
        let last = app
            .data()
            .messages(lumina_discord::Snowflake::new(301).unwrap())
            .last()
            .map(|m| m.id.get());
        assert_eq!(last, Some(9_000_002));
    }

    #[test]
    fn a_message_in_the_channel_on_screen_is_not_unread() {
        let mut app = app();
        let _ = app.update(Message::Open(Page::Server(ServerId(3))));
        let _ = app.update(Message::Gateway(arrives(301, 9_000_001, true)));
        assert!(!app.shell().is_unread(ChannelId(301)));
        assert!(!app.shell().server(ServerId(3)).unwrap().unread);
        // Opening a server later shows it with nothing new.
        let _ = app.update(Message::Open(Page::Settings));
        let _ = app.update(Message::Gateway(arrives(301, 9_000_002, true)));
        assert!(app.shell().is_unread(ChannelId(301)));
        let _ = app.update(Message::Open(Page::Server(ServerId(3))));
        assert!(!app.shell().is_unread(ChannelId(301)));
    }

    #[test]
    fn a_message_nobody_can_place_is_kept_but_marks_nothing() {
        let mut app = app();
        let before = app.shell().clone();
        let _ = app.update(Message::Gateway(arrives(424_242, 9_000_003, true)));
        assert_eq!(app.shell(), &before);
        let direct = lumina_discord::Snowflake::new(424_242).unwrap();
        assert_eq!(app.data().messages(direct).count(), 1);
    }

    #[test]
    fn a_new_server_appears_in_the_rail_and_a_new_session_clears_it() {
        let mut app = app();
        let servers = app.shell().servers().len();
        let text = r#"{"op":0,"s":5,"t":"GUILD_CREATE","d":{"id":"77","name":"Newcomer",
            "channels":[{"id":"7701","type":0,"name":"hello"}]}}"#;
        let lumina_discord::gateway::Incoming::Dispatch { event, .. } =
            lumina_discord::gateway::parse(text).unwrap()
        else {
            panic!("not an event");
        };
        let _ = app.update(Message::Gateway(event));
        assert_eq!(app.shell().servers().len(), servers + 1);
        assert_eq!(app.shell().channel(ServerId(77)), Some(ChannelId(7701)));

        // A page for a server that disappears is not a crash.
        let _ = app.update(Message::Open(Page::Server(ServerId(77))));
        let ready = r#"{"op":0,"s":1,"t":"READY","d":{"user":{"id":"5","username":"someone"},
            "session_id":"s","guilds":[]}}"#;
        let lumina_discord::gateway::Incoming::Dispatch { event, .. } =
            lumina_discord::gateway::parse(ready).unwrap()
        else {
            panic!("not an event");
        };
        let _ = app.update(Message::Gateway(event));
        assert_eq!(app.shell().servers(), []);
        assert_eq!(app.shell().user().name, "someone");
        drop(crate::view::view(&app));
    }

    #[test]
    fn theme_shortcuts_go_round_the_list() {
        let mut app = app();
        let order: Vec<ExtensionId> = app
            .catalog()
            .themes()
            .iter()
            .map(|t| t.theme().meta.id.clone())
            .collect();
        let start = order.iter().position(|i| *i == id("nocturne")).unwrap();
        assert_eq!(app.active(), Some(&order[start]));

        let task = app.update(Message::Shortcut(Shortcut::Theme(Step::Next)));
        assert_eq!(task.units(), 1, "the new theme is prepared");
        assert_eq!(app.active(), Some(&order[(start + 1) % order.len()]));

        let _ = app.update(Message::Shortcut(Shortcut::Theme(Step::Previous)));
        assert_eq!(app.active(), Some(&order[start]));

        // All the way round, in both directions.
        for _ in 0..order.len() {
            let _ = app.update(Message::Shortcut(Shortcut::Theme(Step::Next)));
        }
        assert_eq!(app.active(), Some(&order[start]));
        let _ = app.update(Message::Shortcut(Shortcut::Theme(Step::Previous)));
        let _ = app.update(Message::Shortcut(Shortcut::Theme(Step::Previous)));
        assert_eq!(
            app.active(),
            Some(&order[(start + order.len() - 2) % order.len()])
        );
    }

    #[test]
    fn theme_shortcuts_cope_with_no_theme_and_with_an_unlisted_one() {
        let (mut empty, _task) = started(ThemeCatalog::default(), None);
        assert_eq!(
            empty
                .update(Message::Shortcut(Shortcut::Theme(Step::Next)))
                .units(),
            0
        );

        // The theme in use may be missing from the list (an edit gave it a
        // built-in id): Next starts at the top and Previous at the bottom.
        let mut app = app();
        let first = app.catalog().themes()[0].theme().meta.id.clone();
        let last = app
            .catalog()
            .themes()
            .last()
            .unwrap()
            .theme()
            .meta
            .id
            .clone();
        app.active = Some(id("not-in-the-list"));
        let _ = app.update(Message::Shortcut(Shortcut::Theme(Step::Next)));
        assert_eq!(app.active(), Some(&first));
        app.active = Some(id("not-in-the-list"));
        let _ = app.update(Message::Shortcut(Shortcut::Theme(Step::Previous)));
        assert_eq!(app.active(), Some(&last));
    }

    #[test]
    fn the_focus_shortcuts_ask_the_toolkit_to_move_focus() {
        let mut app = app();
        for step in [Step::Next, Step::Previous] {
            let task = app.update(Message::Shortcut(Shortcut::Focus(step)));
            assert_eq!(task.units(), 1, "{step:?}");
        }
    }

    #[test]
    fn choosing_the_theme_already_in_use_does_no_work() {
        let mut app = app();
        let catalog = built_in_catalog();
        let ready = prepare(catalog.get(&id("nocturne")).unwrap());
        let _ = app.update(Message::ThemeReady(Box::new(ready)));
        assert!(!app.is_switching());

        let task = app.update(Message::SelectTheme(id("nocturne")));
        assert_eq!(task.units(), 0, "nothing to prepare");
        assert!(!app.is_switching());

        // A different theme does start work, and asking again while it is still
        // loading is not mistaken for "already in use".
        let task = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(task.units(), 1);
        assert!(app.is_switching());
        let task = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(task.units(), 1, "still loading, so ask again");
    }

    #[test]
    fn every_page_can_be_drawn_with_every_theme() {
        // Building the widget tree runs all of `view`: it must not panic for any
        // page, with or without a wallpaper behind it, with a theme problem
        // showing, or while a theme is still loading.
        let catalog = built_in_catalog();
        let ids: Vec<ExtensionId> = catalog
            .themes()
            .iter()
            .map(|t| t.theme().meta.id.clone())
            .collect();
        let mut app = app();
        let mut pages = vec![Page::Home, Page::Settings];
        pages.extend(app.shell().servers().iter().map(|s| Page::Server(s.id)));
        assert!(pages.len() >= 3, "{pages:?}");

        for theme_id in ids {
            let _ = app.update(Message::SelectTheme(theme_id.clone()));
            for page in &pages {
                let _ = app.update(Message::Open(*page));
                drop(crate::view::view(&app)); // still loading
            }
            let prepared = prepare(catalog.get(&theme_id).unwrap());
            let _ = app.update(Message::ThemeReady(Box::new(prepared)));
            for page in &pages {
                let _ = app.update(Message::Open(*page));
                drop(crate::view::view(&app));
            }
        }

        // With an unapplied edit, an import message and a theme problem showing.
        app.reload_error = Some("a typo".to_owned());
        app.problem = Some("the wallpaper is missing".to_owned());
        app.import.finish(&Err("not an image".to_owned()));
        for page in &pages {
            let _ = app.update(Message::Open(*page));
            drop(crate::view::view(&app));
        }
    }

    #[test]
    fn an_unknown_theme_is_ignored() {
        let mut app = app();
        let _ = app.update(Message::SelectTheme(id("no-such-theme")));
        assert_eq!(app.active(), Some(&id("nocturne")));
    }

    // ------------------------------------------------------------ session tier

    fn settings_text(file: &Path) -> String {
        std::fs::read_to_string(file).unwrap_or_default()
    }

    #[test]
    fn the_session_tier_is_off_at_first_and_nothing_is_written_about_it() {
        let tmp = TempDir::new();
        let file = tmp.path().join("settings.toml");
        let mut app = app();
        app.settings_file = Some(file.clone());
        assert!(app.session().consent().is_none());
        assert!(!app.session().is_reading());
        let _ = app.update(Message::Open(Page::Settings));
        assert!(!settings_text(&file).contains("session"));
    }

    #[test]
    fn accepting_without_the_notice_on_screen_does_nothing() {
        let tmp = TempDir::new();
        let file = tmp.path().join("settings.toml");
        let mut app = app();
        app.settings_file = Some(file.clone());
        let _ = app.update(Message::Open(Page::Settings));
        let _ = app.update(Message::SessionAccepted);
        assert!(app.session().consent().is_none());
        assert!(app.settings.session_consent().is_none());
        assert!(!file.exists(), "nothing was saved");
    }

    #[test]
    fn reading_the_notice_is_not_accepting_it() {
        let mut app = app();
        let _ = app.update(Message::Open(Page::Settings));
        let _ = app.update(Message::SessionNoticeRequested);
        assert!(app.session().is_reading());
        assert!(app.session().consent().is_none());
        assert!(app.settings.session_consent().is_none());
    }

    #[test]
    fn accepting_the_notice_is_remembered_with_its_version() {
        let tmp = TempDir::new();
        let file = tmp.path().join("settings.toml");
        let mut app = app();
        app.settings_file = Some(file.clone());
        let _ = app.update(Message::Open(Page::Settings));
        let _ = app.update(Message::SessionNoticeRequested);
        let _ = app.update(Message::SessionAccepted);

        assert!(app.session().consent().is_some());
        assert!(!app.session().is_reading());
        let written = settings_text(&file);
        assert!(written.contains("[session_consent]"), "{written}");
        assert!(
            written.contains(&format!(
                "notice_version = {}",
                lumina_discord::NOTICE_VERSION
            )),
            "{written}"
        );
        // A new run finds it.
        let again = Settings::load(&file).unwrap();
        assert_eq!(again.session_consent(), app.session().consent().copied());
    }

    #[test]
    fn cancelling_the_notice_leaves_the_session_tier_off() {
        let tmp = TempDir::new();
        let file = tmp.path().join("settings.toml");
        let mut app = app();
        app.settings_file = Some(file.clone());
        let _ = app.update(Message::Open(Page::Settings));
        let _ = app.update(Message::SessionNoticeRequested);
        let _ = app.update(Message::SessionDeclined);
        assert!(!app.session().is_reading());
        // The button went with the notice: pressing it again is nothing.
        let _ = app.update(Message::SessionAccepted);
        assert!(app.session().consent().is_none());
        assert!(!file.exists());
    }

    #[test]
    fn leaving_settings_closes_the_notice() {
        for leave in [Message::Open(Page::Home), Message::Back] {
            let mut app = app();
            let _ = app.update(Message::Open(Page::Settings));
            let _ = app.update(Message::SessionNoticeRequested);
            assert!(app.session().is_reading());
            let _ = app.update(leave);
            assert!(!app.session().is_reading());
            let _ = app.update(Message::Open(Page::Settings));
            let _ = app.update(Message::SessionAccepted);
            assert!(app.session().consent().is_none(), "it was not on screen");
        }
    }

    #[test]
    fn a_notice_already_accepted_is_not_asked_again() {
        let mut app = app();
        let _ = app.update(Message::Open(Page::Settings));
        let _ = app.update(Message::SessionNoticeRequested);
        let _ = app.update(Message::SessionAccepted);
        let _ = app.update(Message::SessionNoticeRequested);
        assert!(!app.session().is_reading());
    }

    #[test]
    fn turning_the_session_tier_off_removes_the_consent_from_the_file() {
        let tmp = TempDir::new();
        let file = tmp.path().join("settings.toml");
        let mut app = app();
        app.settings_file = Some(file.clone());
        let _ = app.update(Message::Open(Page::Settings));
        let _ = app.update(Message::SessionNoticeRequested);
        let _ = app.update(Message::SessionAccepted);
        assert!(settings_text(&file).contains("session_consent"));

        let _ = app.update(Message::SessionTurnedOff);
        assert!(app.session().consent().is_none());
        assert!(app.settings.session_consent().is_none());
        assert!(!settings_text(&file).contains("session"));
        // And the notice is needed again.
        let _ = app.update(Message::SessionNoticeRequested);
        assert!(app.session().is_reading());
    }

    #[test]
    fn what_the_session_tier_could_not_remove_is_told() {
        let mut app = app();
        let _ = app.update(Message::SessionForgotten(Err("locked".to_owned())));
        assert_eq!(app.session_problem(), Some("locked"));
        let _ = app.update(Message::SessionForgotten(Ok(())));
        assert_eq!(app.session_problem(), None);
    }

    #[test]
    fn the_official_sign_in_does_not_depend_on_the_session_tier() {
        // A user who never opened the notice signs in the official way as ever.
        let mut app = signed_in_app();
        assert!(app.is_signed_in());
        assert!(app.session().consent().is_none());
        let _ = app.update(Message::SessionNoticeRequested);
        assert!(app.is_signed_in());
    }

    // Signing in with the account's own credentials (the session tier).

    /// An application whose user accepted the notice.
    fn accepted_app() -> App {
        let mut app = app();
        let _ = app.update(Message::Open(Page::Settings));
        let _ = app.update(Message::SessionNoticeRequested);
        let _ = app.update(Message::SessionAccepted);
        app
    }

    fn own_loaded(user: u64, not_kept: Option<&str>) -> own_account::Update {
        let json = format!(r#"{{"id":"{user}","username":"nelly","global_name":"Nelly"}}"#);
        let guilds = (7..=8)
            .map(|id| serde_json::from_str(&format!(r#"{{"id":"{id}","name":"Server {id}"}}"#)))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        own_account::Update::Loaded(Ok(Box::new(own_account::Loaded {
            user: serde_json::from_str(&json).unwrap(),
            guilds,
            token: Token::new("own.token"),
            not_kept: not_kept.map(str::to_owned),
        })))
    }

    /// An application signed in with the account's own credentials. The steps
    /// before the account opens are those of `own_account`'s tests; here they
    /// are skipped, so that no request is made.
    fn own_signed_in_app() -> App {
        let mut app = accepted_app();
        assert!(app.own.restoring());
        let _ = app.own_update(own_loaded(42, None));
        app
    }

    #[test]
    fn the_form_of_the_session_tier_opens_only_after_the_notice_was_accepted() {
        let mut app = app();
        let _ = app.update(Message::OwnStarted);
        assert!(!app.own_account().is_active(), "no consent, no form");
        let _ = app.update(Message::OwnStarted);

        let mut app = accepted_app();
        let _ = app.update(Message::OwnStarted);
        assert!(matches!(
            app.own_account().step(),
            own_account::Step::Entering
        ));
        let _ = app.update(Message::OwnCancelled);
        assert!(!app.own_account().is_active());
    }

    #[test]
    fn typing_in_the_form_reaches_it_and_nothing_prints() {
        let mut app = accepted_app();
        let _ = app.update(Message::OwnStarted);
        let secret = Typed::new("hunter2-secret".to_owned());
        let message = Message::OwnEdited(Field::Password, secret);
        assert!(!format!("{message:?}").contains("hunter2"), "{message:?}");
        let _ = app.update(message);
        assert_eq!(app.own_account().field(Field::Password), "hunter2-secret");
        assert!(!format!("{:?}", app.own_account()).contains("hunter2"));
    }

    #[test]
    fn only_one_account_is_used_at_a_time() {
        // The official sign-in under way: the form does not open.
        let mut app = accepted_app();
        let _ = app.start_sign_in(client(), How::InBrowser);
        let _ = app.update(Message::OwnStarted);
        assert!(!app.own_account().is_active());

        // The form is open: the official sign-in does not start.
        let mut app = accepted_app();
        let _ = app.update(Message::OwnStarted);
        let _ = app.update(Message::SignInPressed);
        assert!(matches!(app.sign_in(), SignIn::Failed(text) if text.contains("your own account")));
        assert!(app.own_account().is_active());

        // The official sign-in done: neither.
        let mut app = signed_in_app();
        let _ = app.update(Message::SessionNoticeRequested);
        let _ = app.update(Message::SessionAccepted);
        let _ = app.update(Message::OwnStarted);
        assert!(!app.own_account().is_active());
    }

    #[test]
    fn an_account_that_signs_in_with_its_own_credentials_replaces_the_preview() {
        let app = own_signed_in_app();
        assert!(app.is_signed_in());
        assert_eq!(app.access(), Some(Access::Session));
        assert_eq!(app.shell().user().name, "Nelly");
        assert_eq!(app.shell().servers().len(), 2);
        assert!(
            app.shell()
                .servers()
                .iter()
                .all(|s| s.name.starts_with("Server")),
            "nothing of the preview stays"
        );
        assert!(!app.sign_in().is_signed_in(), "not the official one");
        // Every page draws, with the permanent note that this is not official.
        for page in [
            Page::Settings,
            Page::Home,
            Page::Server(app.shell().servers()[0].id),
        ] {
            let mut app = own_signed_in_app();
            let _ = app.update(Message::Open(page));
            drop(crate::view::view(&app));
        }
    }

    // The connection of the session tier to Discord's chat.

    fn from_gateway(text: &str) -> GatewayEvent {
        match lumina_discord::gateway::parse(text).unwrap() {
            lumina_discord::gateway::Incoming::Dispatch { event, .. } => event,
            other => panic!("{other:?}"),
        }
    }

    /// What the gateway says to the account of `own_signed_in_app` (user 42):
    /// two servers, the first with two text channels (11 and 12) and a voice one.
    fn own_ready() -> GatewayEvent {
        from_gateway(
            r#"{"op":0,"s":1,"t":"READY","d":{
                "user":{"id":"42","username":"nelly","global_name":"Nelly"},
                "session_id":"s","guilds":[
                  {"id":"7","name":"Workshop","channels":[
                     {"id":"11","type":0,"name":"general","position":0},
                     {"id":"12","type":0,"name":"plans","position":1},
                     {"id":"13","type":2,"name":"Voice","position":2}]},
                  {"id":"8","name":"Garden","channels":[]}],
                "private_channels":[
                  {"id":"502","type":3,"name":"Game night","last_message_id":"100",
                   "recipients":[{"id":"9","username":"mira"},{"id":"10","username":"bo"}]},
                  {"id":"501","type":1,"last_message_id":"900",
                   "recipients":[{"id":"9","username":"mira","global_name":"Mira"}]}]}}"#,
        )
    }

    fn history_entry(channel: u64, number: u64, author: u64) -> Chat {
        serde_json::from_str(&format!(
            r#"{{"id":"{number}","channel_id":"{channel}","author":{{"id":"{author}","username":"bo"}},
                "content":"earlier {number}","timestamp":"2026-12-06T10:00:00+00:00"}}"#
        ))
        .unwrap()
    }

    fn server(id: u64) -> Page {
        Page::Server(ServerId(id))
    }

    /// Signed in, connected and looking at the first server.
    fn own_online_app() -> App {
        let mut app = own_signed_in_app();
        let run = app.live.run();
        let _ = app.update(Message::Live(run, live::Report::Event(own_ready())));
        let _ = app.update(Message::Open(server(7)));
        app
    }

    #[test]
    fn signing_in_with_the_own_account_starts_the_connection_and_signing_out_ends_it() {
        let mut app = own_signed_in_app();
        assert_eq!(app.live_status(), &live::Status::Connecting);
        let run = app.live.run();
        let _ = app.update(Message::OwnSignedOut);
        assert_eq!(app.live_status(), &live::Status::Off);
        assert_ne!(app.live.run(), run, "what the old run says is not wanted");
        // The same when the tier is turned off.
        let mut app = own_signed_in_app();
        let _ = app.update(Message::SessionTurnedOff);
        assert_eq!(app.live_status(), &live::Status::Off);
        // Nothing starts for a sign-in that is not of the own account.
        let (preview, _task) = started(built_in_catalog(), Some(id("nocturne")));
        assert_eq!(preview.live_status(), &live::Status::Off);
    }

    #[test]
    fn what_the_connection_reports_fills_the_window_like_the_preview_did() {
        let mut app = own_signed_in_app();
        let run = app.live.run();
        // Connecting: the sign-in's list of servers, without channels.
        assert_eq!(app.shell().servers().len(), 2);
        let _ = app.update(Message::Live(run, live::Report::Event(own_ready())));
        assert_eq!(app.live_status(), &live::Status::Online);
        let _ = app.update(Message::Open(server(7)));
        assert_eq!(
            channels_of(&app, ServerId(7)),
            [ChannelId(11), ChannelId(12)],
            "no voice channel"
        );

        let message = |number: u64, author: u64| {
            from_gateway(&format!(
                r#"{{"op":0,"s":5,"t":"MESSAGE_CREATE","d":{{"id":"{number}","channel_id":"12",
                    "author":{{"id":"{author}","username":"bo"}},"content":"hi",
                    "timestamp":"2026-12-06T10:29:00+00:00"}}}}"#
            ))
        };
        // A message from someone else in a channel that is not open is unread;
        // the user's own, written on another device, is not.
        let _ = app.update(Message::Live(run, live::Report::Event(message(100, 9))));
        assert!(app.shell().is_unread(ChannelId(12)));
        let mut mine = own_online_app();
        let run = mine.live.run();
        let _ = mine.update(Message::Live(run, live::Report::Event(message(100, 42))));
        assert!(!mine.shell().is_unread(ChannelId(12)));
        assert_eq!(app.data().messages(Snowflake::new(12).unwrap()).count(), 1);
    }

    #[test]
    fn a_lost_and_a_refused_connection_say_so_and_keep_what_was_shown() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::Live(
            run,
            live::Report::Waiting(std::time::Duration::from_secs(4)),
        ));
        assert!(matches!(app.live_status(), live::Status::Waiting(_)));
        assert_eq!(app.shell().servers().len(), 2, "still there");
        drop(crate::view::view(&app));
        let _ = app.update(Message::Live(
            run,
            live::Report::Ended(Err("Discord refused.".to_owned())),
        ));
        assert_eq!(
            app.live_status(),
            &live::Status::Stopped("Discord refused.".to_owned())
        );
        drop(crate::view::view(&app));
        let _ = app.update(Message::Open(server(8)));
        drop(crate::view::view(&app));
    }

    #[test]
    fn what_a_run_that_was_ended_still_reports_changes_nothing() {
        let mut app = own_signed_in_app();
        let run = app.live.run();
        let _ = app.update(Message::OwnSignedOut);
        let before = app.shell().user().name.clone();
        let _ = app.update(Message::Live(run, live::Report::Event(own_ready())));
        assert_eq!(
            app.shell().user().name,
            before,
            "the preview, not the account"
        );
        assert!(!app.is_signed_in());
    }

    #[test]
    fn the_history_of_the_open_channel_is_asked_for_once_and_shown() {
        let mut app = own_online_app();
        assert!(app.asked.contains(&ChannelId(11)) || app.history_wanted().is_some());
        app.asked.clear();
        assert!(app.history_wanted().is_some(), "the channel on screen");
        assert!(app.asked.contains(&ChannelId(11)));
        assert!(app.history_wanted().is_none(), "only once");

        let run = app.live.run();
        let history = vec![history_entry(11, 5, 9), history_entry(11, 6, 9)];
        let _ = app.update(Message::History(run, ChannelId(11), Ok(history)));
        let shown: Vec<u64> = app
            .data()
            .messages(Snowflake::new(11).unwrap())
            .map(|message| message.id.get())
            .collect();
        assert_eq!(shown, [5, 6]);
        drop(crate::view::view(&app));

        // Another channel is asked for when it is opened, not before.
        assert!(!app.asked.contains(&ChannelId(12)));
        let _ = app.update(Message::OpenChannel(ServerId(7), ChannelId(12)));
        assert!(app.asked.contains(&ChannelId(12)));
    }

    #[test]
    fn nothing_is_asked_for_before_the_connection_is_ready_or_outside_the_session_tier() {
        // Signed in, but the connection has not said anything yet.
        let mut app = own_signed_in_app();
        let _ = app.update(Message::Open(server(7)));
        assert!(app.history_wanted().is_none());
        assert!(app.asked.is_empty());
        // The preview asks for nothing, wherever it is.
        let (mut preview, _task) = started(built_in_catalog(), Some(id("nocturne")));
        let first = preview.shell().servers()[0].id;
        let _ = preview.update(Message::Open(Page::Server(first)));
        assert!(preview.history_wanted().is_none());
        // An answer for a session that is gone is dropped.
        let mut app = own_online_app();
        let stale = app.live.run() - 1;
        let _ = app.update(Message::History(
            stale,
            ChannelId(11),
            Ok(vec![history_entry(11, 5, 9)]),
        ));
        assert_eq!(app.data().messages(Snowflake::new(11).unwrap()).count(), 0);
    }

    #[test]
    fn a_history_that_cannot_be_read_is_said_and_can_be_tried_again() {
        let mut app = own_online_app();
        assert!(app.asked.contains(&ChannelId(11)));
        let run = app.live.run();
        let _ = app.update(Message::History(
            run,
            ChannelId(11),
            Err("Your account may not read this channel.".to_owned()),
        ));
        assert_eq!(
            app.history_problem(ChannelId(11)),
            Some("Your account may not read this channel.")
        );
        assert_eq!(app.history_problem(ChannelId(12)), None);
        drop(crate::view::view(&app));
        // Not asked again by itself.
        assert!(app.history_wanted().is_none());
        // The user asks again: the request goes out with that very message.
        app.history_retry();
        assert_eq!(app.history_problem(ChannelId(11)), None);
        assert!(app.history_wanted().is_some());
        let _ = app.update(Message::HistoryRetry);
        assert!(app.asked.contains(&ChannelId(11)), "asked again at once");
    }

    /// `count` messages of channel 11 with the numbers from `first` on.
    fn page(first: u64, count: usize) -> Vec<Chat> {
        (first..first + u64::try_from(count).unwrap())
            .map(|number| history_entry(11, number, 9))
            .collect()
    }

    fn earliest(app: &App) -> Option<u64> {
        app.data()
            .earliest(Snowflake::new(11).unwrap())
            .map(Snowflake::get)
    }

    #[test]
    fn older_messages_are_offered_after_a_full_page_and_asked_from_the_oldest_shown() {
        let mut app = own_online_app();
        assert_eq!(app.earlier(ChannelId(11)), Earlier::Nothing, "no messages");
        let run = app.live.run();
        let _ = app.update(Message::History(run, ChannelId(11), Ok(page(100, 50))));
        assert_eq!(app.earlier(ChannelId(11)), Earlier::Offer);
        drop(crate::view::view(&app));

        let _ = app.update(Message::LoadEarlier);
        assert_eq!(app.earlier(ChannelId(11)), Earlier::Loading);
        drop(crate::view::view(&app));
        // A second press while it is under way asks for nothing more.
        let _ = app.update(Message::LoadEarlier);
        assert_eq!(app.earlier_loading.len(), 1);

        let _ = app.update(Message::EarlierHistory(
            run,
            ChannelId(11),
            Ok(page(50, 50)),
        ));
        assert_eq!(earliest(&app), Some(50));
        assert_eq!(
            app.data().messages(Snowflake::new(11).unwrap()).count(),
            100
        );
        assert_eq!(app.earlier(ChannelId(11)), Earlier::Offer);

        // A short page is the beginning.
        let _ = app.update(Message::LoadEarlier);
        let _ = app.update(Message::EarlierHistory(
            run,
            ChannelId(11),
            Ok(page(40, 10)),
        ));
        assert_eq!(earliest(&app), Some(40));
        assert_eq!(app.earlier(ChannelId(11)), Earlier::Start);
        drop(crate::view::view(&app));
        // Nothing more is asked for.
        let _ = app.update(Message::LoadEarlier);
        assert!(app.earlier_loading.is_empty());
    }

    std::thread_local! {
        /// The addresses the test window was asked to open in a browser.
        static OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn record_open(address: &str) {
        OPENED.with(|opened| opened.borrow_mut().push(address.to_owned()));
    }

    fn opened() -> Vec<String> {
        OPENED.with(|opened| opened.borrow().clone())
    }

    /// A message of channel 11 that says `content`.
    fn saying(number: u64, content: &str) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": number.to_string(),
            "channel_id": "11",
            "author": {"id": "9", "username": "bo"},
            "content": content,
            "timestamp": "2026-12-06T10:00:00+00:00",
        }))
        .unwrap()
    }

    #[test]
    fn every_kind_of_markup_can_be_drawn() {
        let mut app = own_online_app();
        let run = app.live.run();
        let said = [
            "**bold** *italic* __under__ ~~strike~~ `code` ```rust\nlet x = 1;\n```",
            "# Big\n## Medium\n### Small\n-# fine print",
            "> quoted\n> twice\n>>> and the rest\n- not an item",
            "- one\n  - two\n    - three\n1. first\n2. second",
            "||secret|| and ||https://example.com/hidden||",
            "see https://example.com/a_b_c, or (https://example.org/x).",
            "\u{1f600} **\u{e9}\u{e8}** > < & \\* \\_",
        ];
        let page: Vec<Chat> = said
            .iter()
            .zip(1u64..)
            .map(|(content, number)| saying(100 + number, content))
            .collect();
        let _ = app.update(Message::History(run, ChannelId(11), Ok(page)));
        drop(crate::view::view(&app));
        // Showing the spoilers draws it again, with them.
        let _ = app.update(Message::Reveal(Snowflake::new(105).unwrap()));
        assert!(app.is_revealed(Snowflake::new(105).unwrap()));
        assert!(!app.is_revealed(Snowflake::new(106).unwrap()));
        drop(crate::view::view(&app));
    }

    #[test]
    fn a_link_is_opened_only_after_the_user_says_yes() {
        let mut app = own_online_app();
        app.open_link = record_open;
        assert_eq!(app.link_asked(), None);
        let _ = app.update(Message::LinkClicked("https://example.com/a".to_owned()));
        assert_eq!(app.link_asked(), Some("https://example.com/a"));
        drop(crate::view::view(&app));
        assert_eq!(opened(), Vec::<String>::new(), "asked, not opened");
        let _ = app.update(Message::LinkOpen);
        assert_eq!(opened(), ["https://example.com/a"]);
        assert_eq!(app.link_asked(), None);
        // Saying yes again opens nothing.
        let _ = app.update(Message::LinkOpen);
        assert_eq!(opened().len(), 1);
    }

    #[test]
    fn a_link_that_is_declined_or_left_behind_is_not_opened() {
        let mut app = own_online_app();
        app.open_link = record_open;
        let _ = app.update(Message::LinkClicked("https://example.com/b".to_owned()));
        let _ = app.update(Message::LinkDismissed);
        assert_eq!(app.link_asked(), None);
        let _ = app.update(Message::LinkOpen);
        // Going somewhere else forgets the question too.
        let _ = app.update(Message::LinkClicked("https://example.com/c".to_owned()));
        let _ = app.update(Message::Open(Page::Settings));
        assert_eq!(app.link_asked(), None);
        let _ = app.update(Message::LinkClicked("https://example.com/d".to_owned()));
        let _ = app.update(Message::Back);
        assert_eq!(app.link_asked(), None);
        let _ = app.update(Message::LinkOpen);
        assert_eq!(opened(), Vec::<String>::new());
    }

    #[test]
    fn only_web_addresses_are_ever_asked_about() {
        let mut app = own_online_app();
        app.open_link = record_open;
        for address in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ssh://host",
            "https://example.com/a b",
            "",
            "https://",
            "calc.exe",
        ] {
            let _ = app.update(Message::LinkClicked(address.to_owned()));
            assert_eq!(app.link_asked(), None, "{address:?}");
            let _ = app.update(Message::LinkOpen);
        }
        assert_eq!(opened(), Vec::<String>::new());
    }

    #[test]
    fn the_messages_with_shown_spoilers_are_remembered_only_so_far() {
        let mut app = own_online_app();
        for number in 1..=u64::try_from(MAX_REVEALED + 50).unwrap() {
            let _ = app.update(Message::Reveal(Snowflake::new(number).unwrap()));
            assert!(app.revealed.len() <= MAX_REVEALED);
        }
        let last = Snowflake::new(u64::try_from(MAX_REVEALED + 50).unwrap()).unwrap();
        assert!(app.is_revealed(last));
    }

    std::thread_local! {
        /// The pictures the test window was asked to fetch.
        static FETCHED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Stands in for the network: records the address and gives a 2 by 2
    /// picture, except for the account 666, whose avatar is not to be had.
    fn fake_fetch(url: &ImageUrl) -> Result<pictures::Decoded, String> {
        FETCHED.with(|fetched| fetched.borrow_mut().push(url.as_str().to_owned()));
        if url.as_str().contains("/avatars/666/") {
            return Err("the server answered 404".to_owned());
        }
        Ok(pictures::Decoded {
            width: 2,
            height: 2,
            rgba: vec![255; 16],
        })
    }

    fn fetched() -> Vec<String> {
        FETCHED.with(|fetched| fetched.borrow().clone())
    }

    /// A message of channel 11 by `author`, who has an avatar.
    fn with_avatar(number: u64, author: u64) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": number.to_string(),
            "channel_id": "11",
            "author": {"id": author.to_string(), "username": "bo", "avatar": "abc123"},
            "content": "hello",
            "timestamp": "2026-12-06T10:00:00+00:00",
        }))
        .unwrap()
    }

    /// Does what the runtime would: `update` marked the pictures on screen as
    /// asked for, and the fetching is done here, on this thread, and handed back.
    fn settle_pictures(app: &mut App) {
        for url in app.pictures_on_screen() {
            if app.pictures.is_loading(&url) {
                let result = (app.get_picture)(&url);
                let _ = app.update(Message::PictureArrived(url, result));
            }
        }
    }

    #[test]
    fn the_pictures_on_screen_are_the_authors_avatars_asked_for_once_each() {
        let mut app = own_online_app();
        app.get_picture = fake_fetch;
        let run = app.live.run();
        let page = vec![
            with_avatar(101, 9),
            with_avatar(102, 8),
            with_avatar(103, 9),
        ];
        let _ = app.update(Message::History(run, ChannelId(11), Ok(page)));
        let wanted: Vec<String> = app
            .pictures_on_screen()
            .iter()
            .map(|url| url.as_str().to_owned())
            .collect();
        // Newest first, one for each author.
        assert_eq!(
            wanted,
            [
                "https://cdn.discordapp.com/avatars/9/abc123.png?size=128",
                "https://cdn.discordapp.com/avatars/8/abc123.png?size=128",
            ]
        );
        settle_pictures(&mut app);
        assert_eq!(fetched().len(), 2);
        let author = app
            .data()
            .messages(Snowflake::new(11).unwrap())
            .next()
            .unwrap()
            .author
            .clone();
        assert!(app.avatar(&author).is_some());
        drop(crate::view::view(&app));
        // Nothing is asked for twice.
        settle_pictures(&mut app);
        assert_eq!(fetched().len(), 2);
    }

    #[test]
    fn an_avatar_that_cannot_be_had_leaves_the_letter_and_is_not_asked_for_again() {
        let mut app = own_online_app();
        app.get_picture = fake_fetch;
        let run = app.live.run();
        let _ = app.update(Message::History(
            run,
            ChannelId(11),
            Ok(vec![with_avatar(101, 666)]),
        ));
        settle_pictures(&mut app);
        let author = app
            .data()
            .messages(Snowflake::new(11).unwrap())
            .next()
            .unwrap()
            .author
            .clone();
        assert!(app.avatar(&author).is_none());
        drop(crate::view::view(&app));
        let before = fetched().len();
        settle_pictures(&mut app);
        let _ = app.update(Message::LoadEarlier);
        settle_pictures(&mut app);
        assert_eq!(fetched().len(), before);
    }

    /// A message of channel 11 with `files`, each a JSON attachment.
    fn with_files(number: u64, files: &[String]) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": number.to_string(),
            "channel_id": "11",
            "author": {"id": "9", "username": "bo"},
            "content": "see",
            "timestamp": "2026-12-06T10:00:00+00:00",
            "attachments": files
                .iter()
                .map(|file| serde_json::from_str::<serde_json::Value>(file).unwrap())
                .collect::<Vec<_>>(),
        }))
        .unwrap()
    }

    fn file(name: &str, kind: &str, host: &str) -> String {
        format!(
            r#"{{"filename":"{name}","size":9,"content_type":"{kind}",
                "url":"https://{host}/attachments/1/2/{name}?ex=1&hm=ab"}}"#
        )
    }

    /// A message of channel 11 with these cards.
    fn with_cards(number: u64, cards: &serde_json::Value) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": number.to_string(),
            "channel_id": "11",
            "author": {"id": "9", "username": "bo"},
            "content": "look https://x.test/page",
            "timestamp": "2026-12-06T10:00:00+00:00",
            "embeds": cards,
        }))
        .unwrap()
    }

    #[test]
    fn the_pictures_of_cards_are_fetched_from_discord_only_and_drawn() {
        let mut app = own_online_app();
        app.get_picture = fake_fetch;
        let run = app.live.run();
        let proxied = "https://images-ext-1.discordapp.net/external/k/https/x.test/t.png";
        let cards = serde_json::json!([
            {"title": "A page", "url": "https://x.test/page",
             "thumbnail": {"url": "https://x.test/t.png", "proxy_url": proxied},
             "image": {"url": "https://cdn.discordapp.com/attachments/1/2/i.png"}},
            // A picture elsewhere is not fetched, and a card of only that is
            // named instead.
            {"url": "https://x.test/other", "image": {"url": "https://x.test/o.png"}},
        ]);
        let _ = app.update(Message::History(
            run,
            ChannelId(11),
            Ok(vec![with_cards(101, &cards)]),
        ));
        settle_pictures(&mut app);
        let asked = fetched();
        assert!(asked.contains(&proxied.to_owned()), "{asked:?}");
        assert!(asked.iter().any(|address| address.ends_with("/i.png")));
        assert!(asked.iter().all(|address| {
            ImageUrl::parse(address).is_ok() && !address.contains("x.test/o.png")
        }));
        let message = app
            .data()
            .messages(Snowflake::new(11).unwrap())
            .next()
            .unwrap()
            .clone();
        let first = &message.embeds[0];
        assert!(app.picture(first.thumbnail.as_ref().unwrap()).is_some());
        assert!(app.picture(first.image.as_ref().unwrap()).is_some());
        drop(crate::view::view(&app));
        // With pictures off, nothing is asked for and the view still draws.
        let _ = app.update(Message::PicturesToggled(false));
        assert!(app.picture(first.thumbnail.as_ref().unwrap()).is_none());
        assert_eq!(app.pictures_on_screen(), Vec::<ImageUrl>::new());
        drop(crate::view::view(&app));
    }

    #[test]
    fn pictures_attached_to_messages_are_fetched_and_shown_and_nothing_else_is() {
        let mut app = own_online_app();
        app.get_picture = fake_fetch;
        let run = app.live.run();
        let files = [
            file("cat.png", "image/png", "cdn.discordapp.com"),
            file("dog.webp", "image/webp", "media.discordapp.net"),
            file("clip.gif", "image/gif", "cdn.discordapp.com"),
            file("vector.svg", "image/svg+xml", "cdn.discordapp.com"),
            file("movie.mp4", "video/mp4", "cdn.discordapp.com"),
            file("evil.png", "image/png", "evil.example"),
        ];
        let _ = app.update(Message::History(
            run,
            ChannelId(11),
            Ok(vec![with_files(101, &files)]),
        ));
        settle_pictures(&mut app);
        let asked: Vec<String> = fetched()
            .into_iter()
            .filter(|address| address.contains("/attachments/"))
            .collect();
        assert_eq!(asked.len(), 3, "{asked:?}");
        assert!(asked.iter().all(|address| {
            address.starts_with("https://cdn.discordapp.com/")
                || address.starts_with("https://media.discordapp.net/")
        }));
        let message = app
            .data()
            .messages(Snowflake::new(11).unwrap())
            .next()
            .unwrap()
            .clone();
        let shown: Vec<bool> = message
            .attachments
            .iter()
            .map(|attachment| app.thumbnail(attachment).is_some())
            .collect();
        assert_eq!(shown, [true, true, true, false, false, false]);
        drop(crate::view::view(&app));
        // Turning pictures off takes them away.
        let _ = app.update(Message::PicturesToggled(false));
        assert!(app.thumbnail(&message.attachments[0]).is_none());
        drop(crate::view::view(&app));
    }

    #[test]
    fn only_so_many_attached_pictures_are_asked_for_at_a_time() {
        let mut app = own_online_app();
        app.get_picture = fake_fetch;
        let run = app.live.run();
        let many: Vec<String> = (0..10)
            .map(|n| file(&format!("p{n}.png"), "image/png", "cdn.discordapp.com"))
            .collect();
        let page: Vec<Chat> = (0..5).map(|n| with_files(200 + n, &many)).collect();
        let _ = app.update(Message::History(run, ChannelId(11), Ok(page)));
        let wanted = app.pictures_on_screen();
        let attachments = wanted
            .iter()
            .filter(|url| url.path().starts_with("/attachments/"))
            .count();
        assert_eq!(attachments, 24);
    }

    #[test]
    fn nothing_is_fetched_when_the_user_turned_pictures_off() {
        let mut app = own_online_app();
        app.get_picture = fake_fetch;
        let run = app.live.run();
        let _ = app.update(Message::History(
            run,
            ChannelId(11),
            Ok(vec![with_avatar(101, 9)]),
        ));
        settle_pictures(&mut app);
        assert_eq!(app.pictures.len(), 1);
        let _ = app.update(Message::PicturesToggled(false));
        assert!(!app.pictures_on());
        assert_eq!(app.pictures.len(), 0, "what came is forgotten");
        assert_eq!(app.pictures_on_screen(), []);
        drop(crate::view::view(&app));
        let _ = app.update(Message::PicturesToggled(true));
        assert_eq!(app.pictures_on_screen().len(), 1);
    }

    #[test]
    fn signing_out_forgets_the_pictures() {
        let mut app = own_online_app();
        app.get_picture = fake_fetch;
        let run = app.live.run();
        let _ = app.update(Message::History(
            run,
            ChannelId(11),
            Ok(vec![with_avatar(101, 9)]),
        ));
        settle_pictures(&mut app);
        assert_eq!(app.pictures.len(), 1);
        let _ = app.update(Message::OwnSignedOut);
        assert_eq!(app.pictures.len(), 0);
    }

    #[test]
    fn a_picture_that_arrives_late_or_bad_does_no_harm() {
        let mut app = own_online_app();
        let url =
            ImageUrl::parse("https://cdn.discordapp.com/avatars/9/abc123.png?size=128").unwrap();
        // Nobody asked for it.
        let _ = app.update(Message::PictureArrived(
            url.clone(),
            Ok(pictures::Decoded {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
            }),
        ));
        assert_eq!(app.pictures.len(), 0);
        let _ = app.update(Message::PictureArrived(
            url,
            Err("it is damaged".to_owned()),
        ));
        drop(crate::view::view(&app));
    }

    #[test]
    fn a_first_page_that_is_short_is_already_the_whole_channel() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::History(run, ChannelId(11), Ok(page(100, 3))));
        assert_eq!(app.earlier(ChannelId(11)), Earlier::Start);
    }

    #[test]
    fn older_messages_that_cannot_be_read_are_said_and_asked_for_again_on_request() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::History(run, ChannelId(11), Ok(page(100, 50))));
        let _ = app.update(Message::LoadEarlier);
        let _ = app.update(Message::EarlierHistory(
            run,
            ChannelId(11),
            Err("Lumina could not reach Discord.".to_owned()),
        ));
        assert_eq!(
            app.earlier(ChannelId(11)),
            Earlier::Failed("Lumina could not reach Discord.")
        );
        assert!(app.earlier_loading.is_empty());
        assert_eq!(earliest(&app), Some(100), "nothing was added");
        drop(crate::view::view(&app));
        let _ = app.update(Message::LoadEarlier);
        assert_eq!(app.earlier(ChannelId(11)), Earlier::Loading, "asked again");
        assert_eq!(app.earlier_problem, None);
    }

    #[test]
    fn older_messages_of_a_session_that_is_gone_are_dropped() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::History(run, ChannelId(11), Ok(page(100, 50))));
        let _ = app.update(Message::LoadEarlier);
        let _ = app.update(Message::EarlierHistory(
            run - 1,
            ChannelId(11),
            Ok(page(50, 50)),
        ));
        assert_eq!(earliest(&app), Some(100));
        // The same after a new session of the connection: it starts over.
        let _ = app.update(Message::Live(run, live::Report::Event(own_ready())));
        assert!(app.earlier_loading.is_empty());
        assert!(app.start_reached.is_empty());
    }

    #[test]
    fn a_channel_at_its_window_offers_no_older_messages() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::History(
            run,
            ChannelId(11),
            Ok(page(1_000, lumina_discord::WINDOW)),
        ));
        assert_eq!(app.earlier(ChannelId(11)), Earlier::Full);
        drop(crate::view::view(&app));
        let _ = app.update(Message::LoadEarlier);
        assert!(app.earlier_loading.is_empty());
    }

    #[test]
    fn older_messages_are_not_offered_while_the_connection_is_down_or_in_the_preview() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::History(run, ChannelId(11), Ok(page(100, 50))));
        let _ = app.update(Message::Live(
            run,
            live::Report::Waiting(std::time::Duration::from_secs(5)),
        ));
        assert_eq!(app.earlier(ChannelId(11)), Earlier::Nothing);
        let _ = app.update(Message::LoadEarlier);
        assert!(app.earlier_loading.is_empty());
        // The preview has no older messages to ask for.
        let (mut preview, _task) = started(built_in_catalog(), Some(id("nocturne")));
        let first = preview.shell().servers()[0].id;
        let _ = preview.update(Message::Open(Page::Server(first)));
        for channel in [11, 12, 1, 2] {
            assert_eq!(preview.earlier(ChannelId(channel)), Earlier::Nothing);
        }
        let _ = preview.update(Message::LoadEarlier);
        assert!(preview.earlier_loading.is_empty());
    }

    #[test]
    fn what_is_edited_or_deleted_on_the_connection_changes_what_is_shown() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::History(run, ChannelId(11), Ok(page(100, 3))));
        let channel = Snowflake::new(11).unwrap();
        let texts = |app: &App| -> Vec<String> {
            app.data()
                .messages(channel)
                .map(|m| m.content.clone())
                .collect()
        };
        let _ = app.update(Message::Gateway(from_gateway(
            r#"{"op":0,"s":9,"t":"MESSAGE_UPDATE","d":{"id":"101","channel_id":"11",
                "content":"fixed","edited_timestamp":"2026-12-06T11:00:00+00:00"}}"#,
        )));
        assert_eq!(texts(&app), ["earlier 100", "fixed", "earlier 102"]);
        drop(crate::view::view(&app));
        let _ = app.update(Message::Gateway(from_gateway(
            r#"{"op":0,"s":10,"t":"MESSAGE_DELETE","d":{"id":"100","channel_id":"11"}}"#,
        )));
        let _ = app.update(Message::Gateway(from_gateway(
            r#"{"op":0,"s":11,"t":"MESSAGE_DELETE_BULK","d":{"ids":["102"],"channel_id":"11"}}"#,
        )));
        assert_eq!(texts(&app), ["fixed"]);
        drop(crate::view::view(&app));
    }

    fn direct_message(channel: u64, number: u64, author: u64) -> GatewayEvent {
        from_gateway(&format!(
            r#"{{"op":0,"s":7,"t":"MESSAGE_CREATE","d":{{"id":"{number}","channel_id":"{channel}",
                "author":{{"id":"{author}","username":"mira"}},"content":"psst",
                "timestamp":"2026-12-06T10:29:00+00:00"}}}}"#
        ))
    }

    #[test]
    fn the_direct_conversations_are_listed_newest_first_and_opened_on_home() {
        let mut app = own_online_app();
        let names: Vec<&str> = app
            .shell()
            .direct()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, ["Mira", "Game night"]);
        let _ = app.update(Message::Open(Page::Home));
        assert_eq!(
            app.shell().home_channel(),
            None,
            "none is chosen for the user"
        );
        drop(crate::view::view(&app));

        let _ = app.update(Message::OpenDirect(ChannelId(501)));
        assert_eq!(app.shell().page(), Page::Home);
        assert_eq!(app.shell().home_channel(), Some(ChannelId(501)));
        assert_eq!(app.shell().home_channel_name(), Some("Mira"));
        assert!(
            app.asked.contains(&ChannelId(501)),
            "its history was asked for"
        );
        let run = app.live.run();
        let _ = app.update(Message::History(
            run,
            ChannelId(501),
            Ok(vec![history_entry(501, 800, 9)]),
        ));
        assert_eq!(app.data().messages(Snowflake::new(501).unwrap()).count(), 1);
        drop(crate::view::view(&app));

        // A conversation that is not listed cannot be opened.
        let _ = app.update(Message::OpenDirect(ChannelId(999)));
        assert_eq!(app.shell().home_channel(), Some(ChannelId(501)));
    }

    #[test]
    fn a_message_in_a_conversation_is_unread_for_the_home_button_and_moves_it_up() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::Open(Page::Home));
        assert_eq!(app.shell().home_unread(), (false, 0));
        let said = |app: &mut App, number, author| {
            let _ = app.update(Message::Live(
                run,
                live::Report::Event(direct_message(502, number, author)),
            ));
        };
        // Said by someone else, in a conversation that is not open.
        said(&mut app, 1000, 9);
        assert!(app.shell().is_unread(ChannelId(502)));
        assert_eq!(app.shell().home_unread(), (true, 1), "counts as a mention");
        assert_eq!(
            app.shell().direct()[0].name,
            "Game night",
            "moved to the top"
        );
        // Written by the user themselves elsewhere: not news.
        said(&mut app, 1001, 42);
        assert_eq!(app.shell().home_unread(), (true, 1));
        // Opening it reads it.
        let _ = app.update(Message::OpenDirect(ChannelId(502)));
        assert_eq!(app.shell().home_unread(), (false, 0));
        // A message in the conversation that is open is not unread either.
        said(&mut app, 1002, 9);
        assert!(!app.shell().is_unread(ChannelId(502)));
        drop(crate::view::view(&app));
    }

    #[test]
    fn a_new_conversation_appears_and_signing_out_forgets_them_all() {
        let mut app = own_online_app();
        let run = app.live.run();
        let created = from_gateway(
            r#"{"op":0,"s":8,"t":"CHANNEL_CREATE","d":{"id":"503","type":1,
                "recipients":[{"id":"11","username":"zed"}]}}"#,
        );
        let _ = app.update(Message::Live(run, live::Report::Event(created)));
        assert_eq!(app.shell().direct().len(), 3);
        let _ = app.update(Message::OpenDirect(ChannelId(503)));
        let _ = app.update(Message::OwnSignedOut);
        assert_eq!(app.shell().direct(), []);
        assert_eq!(app.shell().home_channel(), None);
        assert_eq!(app.shell().home_unread(), (false, 0));
    }

    #[test]
    fn a_new_session_of_the_connection_asks_again_for_what_it_forgot() {
        let mut app = own_online_app();
        assert!(app.asked.contains(&ChannelId(11)));
        let run = app.live.run();
        let _ = app.update(Message::Live(run, live::Report::Event(own_ready())));
        // The data started over, and so did what was asked.
        assert!(app.asked.contains(&ChannelId(11)), "asked again at once");
        assert_eq!(app.asked.len(), 1);
    }

    #[test]
    fn the_sign_in_is_noted_as_kept_only_with_a_store_the_wish_and_no_trouble() {
        let mut kept = accepted_app();
        let _store = with_vault(&mut kept);
        assert!(kept.own.restoring());
        let _ = kept.own_update(own_loaded(42, None));
        assert!(kept.has_saved_session());
        assert!(!kept.has_saved_sign_in(), "the other tier is not touched");

        // The store failed to keep it: not noted, and the user is told.
        let mut trouble = accepted_app();
        let _store = with_vault(&mut trouble);
        assert!(trouble.own.restoring());
        let _ = trouble.own_update(own_loaded(42, Some("denied")));
        assert!(!trouble.has_saved_session());
        assert_eq!(trouble.session_problem(), Some("denied"));

        // No store at all.
        let app = own_signed_in_app();
        assert!(!app.has_saved_session());
    }

    #[test]
    fn signing_out_of_the_own_account_brings_the_preview_back() {
        let mut app = own_signed_in_app();
        let _ = app.update(Message::OwnSignedOut);
        assert!(!app.is_signed_in());
        assert_eq!(app.access(), None);
        assert!(!app.own_account().is_active());
        assert!(!app.has_saved_session());
        assert!(
            app.session().consent().is_some(),
            "the notice stays accepted"
        );
        assert_ne!(app.shell().user().name, "Nelly", "the preview is back");
        let _ = app.update(Message::OwnSignedOut);
        assert!(!app.is_signed_in(), "nothing to sign out of");
    }

    #[test]
    fn turning_the_tier_off_signs_out_and_takes_the_consent_back() {
        let mut app = own_signed_in_app();
        let _ = app.update(Message::SessionTurnedOff);
        assert!(!app.is_signed_in());
        assert!(!app.own_account().is_active());
        assert!(app.session().consent().is_none());
        assert_ne!(app.shell().user().name, "Nelly");
        // Also while the form is open and nothing is signed in.
        let mut open = accepted_app();
        let _ = open.update(Message::OwnStarted);
        let _ = open.update(Message::SessionTurnedOff);
        assert!(!open.own_account().is_active());
    }

    #[test]
    fn a_kept_session_sign_in_is_restored_only_with_the_notice_accepted_and_the_wish() {
        let usable = || Opened(Ok(Arc::new(Flaky::default()) as Vault));
        let kept = |app: &mut App| {
            app.settings.set_saved_session(true);
        };

        let mut app = accepted_app();
        kept(&mut app);
        let _ = app.update(Message::VaultOpened(usable()));
        assert!(app.own_account().is_busy(), "being restored");

        // The notice was never accepted (or was withdrawn): nothing comes back.
        let mut app = self::app();
        kept(&mut app);
        let _ = app.update(Message::VaultOpened(usable()));
        assert!(!app.own_account().is_active());

        // The user chose not to stay signed in.
        let mut app = accepted_app();
        kept(&mut app);
        app.settings.set_keep_signed_in(false);
        let _ = app.update(Message::VaultOpened(usable()));
        assert!(!app.own_account().is_active());

        // Nothing is kept.
        let mut app = accepted_app();
        let _ = app.update(Message::VaultOpened(usable()));
        assert!(!app.own_account().is_active());

        // There is no store to read it from.
        let mut app = accepted_app();
        kept(&mut app);
        let _ = app.update(Message::VaultOpened(Opened(Err("no bus".to_owned()))));
        assert!(!app.own_account().is_active());
    }

    #[test]
    fn every_step_of_the_session_sign_in_draws() {
        let mut app = accepted_app();
        let draw = |app: &App| drop(crate::view::view(app));
        draw(&app);
        let _ = app.update(Message::OwnStarted);
        draw(&app);
        let _ = app.update(Message::OwnEdited(
            Field::Identifier,
            Typed::new("a@b.example".to_owned()),
        ));
        let _ = app.update(Message::OwnEdited(
            Field::Password,
            Typed::new("pw".to_owned()),
        ));
        let job = app.own.submit();
        assert!(job.is_some());
        draw(&app); // waiting for the answer
        let challenge = match lumina_discord::login::parse_login(
            200,
            None,
            r#"{"ticket":"t","totp":true,"sms":true,"backup":true}"#,
        )
        .unwrap()
        {
            lumina_discord::login::Outcome::SecondFactor(challenge) => challenge,
            lumina_discord::login::Outcome::SignedIn(_) => panic!(),
        };
        let _ = app.own.update(own_account::Update::Answered(Ok(
            lumina_discord::login::Outcome::SecondFactor(challenge),
        )));
        draw(&app); // asking for a code
        let _ = app.update(Message::OwnMethodChosen(Method::Sms));
        draw(&app);
        let _ = app.update(Message::OwnMethodChosen(Method::Totp));
        let _ = app.update(Message::OwnEdited(
            Field::Code,
            Typed::new("123456".to_owned()),
        ));
        let sent = app.own.submit();
        assert!(sent.is_some());
        draw(&app); // checking the code
        let _ = app
            .own
            .update(own_account::Update::Verified(Err("no".to_owned())));
        draw(&app); // with a problem
    }

    // ---- Writing, as the user's own acts -----------------------------------

    /// A message of the account of `own_signed_in_app` (user 42) in channel 11.
    fn own_message(number: u64, content: &str) -> Chat {
        serde_json::from_str(&format!(
            r#"{{"id":"{number}","channel_id":"11","author":{{"id":"42","username":"nelly"}},
                "content":"{content}","timestamp":"2026-12-06T10:30:00+00:00"}}"#
        ))
        .unwrap()
    }

    fn type_in_the_box(app: &mut App, text: &str) {
        let _ = app.update(Message::ComposerEdited(Typed::new(text.to_owned())));
    }

    fn texts_of_channel_11(app: &App) -> Vec<String> {
        app.data()
            .messages(Snowflake::new(11).unwrap())
            .map(|message| message.content.clone())
            .collect()
    }

    fn offline_failure(words: &str) -> compose::Failure {
        compose::Failure {
            words: words.to_owned(),
            wait: None,
        }
    }

    #[test]
    fn only_the_account_of_the_session_tier_with_a_connection_can_write() {
        // The preview is made up: nothing in it is sent anywhere.
        let (mut preview, _task) = started(built_in_catalog(), Some(id("nocturne")));
        let first = preview.shell().servers()[0].id;
        let _ = preview.update(Message::Open(Page::Server(first)));
        assert!(!preview.can_write());
        type_in_the_box(&mut preview, "hello");
        assert!(preview.submit_go().is_none());
        assert!(!preview.composer().is_busy());
        drop(crate::view::view(&preview));

        // The official sign-in has no channels and no messages to write to.
        let official = signed_in_app();
        assert!(!official.can_write());

        // The session tier before and after its connection is up, and when it
        // is lost.
        let mut app = own_signed_in_app();
        let _ = app.update(Message::Open(server(7)));
        assert!(!app.can_write(), "not connected yet");
        drop(crate::view::view(&app));
        let mut app = own_online_app();
        assert!(app.can_write());
        drop(crate::view::view(&app));
        let run = app.live.run();
        let _ = app.update(Message::Live(
            run,
            live::Report::Waiting(std::time::Duration::from_secs(4)),
        ));
        assert!(!app.can_write(), "the connection is down");
        type_in_the_box(&mut app, "hello");
        assert!(app.submit_go().is_none());
        drop(crate::view::view(&app));
        // On Settings, no channel is on screen.
        let mut app = own_online_app();
        let _ = app.update(Message::Open(Page::Settings));
        assert!(!app.can_write());
    }

    #[test]
    fn a_message_is_sent_only_when_the_user_presses_and_is_shown_when_it_is_sent() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::History(run, ChannelId(11), Ok(page(100, 2))));
        // Typing sends nothing.
        type_in_the_box(&mut app, "  hello there ");
        assert!(!app.composer().is_busy());
        assert_eq!(texts_of_channel_11(&app), ["earlier 100", "earlier 101"]);
        drop(crate::view::view(&app));

        let _ = app.update(Message::ComposerSubmitted);
        assert!(app.composer().is_busy());
        assert!(app.composer().is_locked());
        // A second press while it is on its way is no second request.
        assert!(app.submit_go().is_none());
        drop(crate::view::view(&app));

        let act = compose::Act::Send {
            channel: Snowflake::new(11).unwrap(),
        };
        let _ = app.update(Message::Written(
            act,
            Box::new(Ok(Some(own_message(500, "hello there")))),
        ));
        assert!(!app.composer().is_busy());
        assert_eq!(app.composer().text(), "");
        assert_eq!(
            texts_of_channel_11(&app),
            ["earlier 100", "earlier 101", "hello there"]
        );
        // The gateway reports the same message a moment later: it is not shown
        // twice, and it is not news to the one who wrote it.
        let _ = app.update(Message::Gateway(from_gateway(
            r#"{"op":0,"s":9,"t":"MESSAGE_CREATE","d":{"id":"500","channel_id":"11",
                "author":{"id":"42","username":"nelly"},"content":"hello there",
                "timestamp":"2026-12-06T10:30:00+00:00"}}"#,
        )));
        assert_eq!(texts_of_channel_11(&app).len(), 3);
        assert!(!app.shell().is_unread(ChannelId(11)));
        drop(crate::view::view(&app));
    }

    #[test]
    fn a_message_that_was_not_sent_stays_in_the_box_with_the_reason() {
        let mut app = own_online_app();
        type_in_the_box(&mut app, "keep this");
        let _ = app.update(Message::ComposerSubmitted);
        let act = compose::Act::Send {
            channel: Snowflake::new(11).unwrap(),
        };
        let _ = app.update(Message::Written(
            act,
            Box::new(Err(offline_failure("Lumina could not reach Discord."))),
        ));
        assert_eq!(app.composer().text(), "keep this");
        assert_eq!(
            app.composer().problem(),
            Some("Lumina could not reach Discord.")
        );
        assert_eq!(texts_of_channel_11(&app), Vec::<String>::new());
        drop(crate::view::view(&app));
        // Nothing was tried again by itself: the user presses again.
        assert!(!app.composer().is_busy());
        assert!(app.submit_go().is_some());
    }

    #[test]
    fn what_the_user_types_never_prints() {
        let message = Message::ComposerEdited(Typed::new("a private plan".to_owned()));
        assert!(!format!("{message:?}").contains("private"), "{message:?}");
        let mut app = own_online_app();
        let _ = app.update(message);
        assert!(!format!("{app:?}").contains("private"));
        let go = app.submit_go().unwrap();
        assert!(!format!("{go:?}").contains("private"));
    }

    #[test]
    fn a_reply_edit_and_delete_are_offered_only_for_what_they_fit() {
        let mut app = own_online_app();
        let run = app.live.run();
        let theirs = history_entry(11, 100, 9);
        let mine = own_message(101, "my words");
        let _ = app.update(Message::History(run, ChannelId(11), Ok(vec![theirs, mine])));
        let (theirs, mine) = (Snowflake::new(100).unwrap(), Snowflake::new(101).unwrap());

        // Pressing a message shows what can be done; pressing again hides it.
        let _ = app.update(Message::Picked(theirs));
        assert_eq!(app.composer().selected(), Some(theirs));
        drop(crate::view::view(&app));
        let _ = app.update(Message::Picked(theirs));
        assert_eq!(app.composer().selected(), None);
        // A message that is not on screen is not selected.
        let _ = app.update(Message::Picked(Snowflake::new(999).unwrap()));
        assert_eq!(app.composer().selected(), None);

        // Someone else's message cannot be edited or deleted.
        let _ = app.update(Message::EditChosen(theirs));
        assert_eq!(app.composer().purpose(), compose::Purpose::Write);
        let _ = app.update(Message::DeleteAsked(theirs));
        assert_eq!(app.composer().deleting(), None);
        // But it can be answered.
        let _ = app.update(Message::ReplyChosen(theirs));
        assert_eq!(app.composer().purpose(), compose::Purpose::Reply(theirs));
        drop(crate::view::view(&app));
        let _ = app.update(Message::ComposerCancelled);

        // One's own can be edited, and the box has what it said.
        let _ = app.update(Message::EditChosen(mine));
        assert_eq!(app.composer().purpose(), compose::Purpose::Edit(mine));
        assert_eq!(app.composer().text(), "my words");
        drop(crate::view::view(&app));
        let _ = app.update(Message::ComposerCancelled);
        assert_eq!(app.composer().text(), "");

        // And deleted, after the question.
        let _ = app.update(Message::DeleteAsked(mine));
        assert_eq!(app.composer().deleting(), Some(mine));
        drop(crate::view::view(&app));
        assert!(app.delete_go().is_some(), "after the yes");
    }

    #[test]
    fn nothing_is_deleted_without_the_yes() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::History(
            run,
            ChannelId(11),
            Ok(vec![own_message(101, "mine")]),
        ));
        let mine = Snowflake::new(101).unwrap();
        // The yes of a question nobody asked.
        assert!(app.delete_go().is_none());
        let _ = app.update(Message::DeleteConfirmed);
        assert!(!app.composer().is_busy());
        // A no ends the question.
        let _ = app.update(Message::DeleteAsked(mine));
        let _ = app.update(Message::DeleteDeclined);
        assert!(app.delete_go().is_none());
        assert_eq!(texts_of_channel_11(&app), ["mine"]);
    }

    #[test]
    fn what_was_edited_and_deleted_is_shown_when_discord_says_it_worked() {
        let mut app = own_online_app();
        let run = app.live.run();
        let _ = app.update(Message::History(
            run,
            ChannelId(11),
            Ok(vec![
                own_message(101, "old words"),
                own_message(102, "other"),
            ]),
        ));
        let channel = Snowflake::new(11).unwrap();
        let mine = Snowflake::new(101).unwrap();

        let _ = app.update(Message::EditChosen(mine));
        type_in_the_box(&mut app, "new words");
        let _ = app.update(Message::ComposerSubmitted);
        assert!(app.composer().is_busy());
        let mut edited = own_message(101, "new words");
        edited.edited = Some(Timestamp::from_unix_seconds(1_796_000_000));
        let act = compose::Act::Edit {
            channel,
            message: mine,
        };
        let _ = app.update(Message::Written(act, Box::new(Ok(Some(edited)))));
        assert_eq!(texts_of_channel_11(&app), ["new words", "other"]);
        assert_eq!(app.composer().purpose(), compose::Purpose::Write);
        drop(crate::view::view(&app));

        let _ = app.update(Message::DeleteAsked(mine));
        let _ = app.update(Message::DeleteConfirmed);
        assert!(app.composer().is_busy());
        let act = compose::Act::Delete {
            channel,
            message: mine,
        };
        let _ = app.update(Message::Written(act, Box::new(Ok(None))));
        assert_eq!(texts_of_channel_11(&app), ["other"]);
        drop(crate::view::view(&app));
    }

    #[test]
    fn a_reaction_is_added_or_taken_back_by_what_the_account_did() {
        let mut app = own_online_app();
        let run = app.live.run();
        let reacted: Chat = serde_json::from_str(
            r#"{"id":"100","channel_id":"11","author":{"id":"9","username":"bo"},
                "content":"hi","timestamp":"2026-12-06T10:00:00+00:00",
                "reactions":[{"emoji":{"name":"👍"},"count":2,"me":true},
                             {"emoji":{"name":"🎉"},"count":1,"me":false}]}"#,
        )
        .unwrap();
        let _ = app.update(Message::History(run, ChannelId(11), Ok(vec![reacted])));
        let message = Snowflake::new(100).unwrap();
        let emoji = |name: &str| ReactionEmoji {
            id: None,
            name: Some(name.to_owned()),
        };
        // Pressing a reaction of its own takes it back.
        let go = app.reaction_go(message, &emoji("\u{1f44d}")).unwrap();
        assert_eq!(go.change.method().as_str(), "DELETE");
        let _ = app.composer.finished(go.act, Ok(()), Instant::now());
        // One it did not make, it makes.
        let go = app.reaction_go(message, &emoji("\u{1f389}")).unwrap();
        assert_eq!(go.change.method().as_str(), "PUT");
        let _ = app.composer.finished(go.act, Ok(()), Instant::now());
        // One nobody made yet, too.
        let go = app.reaction_go(message, &emoji("\u{1f440}")).unwrap();
        assert_eq!(go.change.method().as_str(), "PUT");
        let _ = app.composer.finished(go.act, Ok(()), Instant::now());
        // A message that is not on screen gets none.
        assert!(
            app.reaction_go(Snowflake::new(999).unwrap(), &emoji("\u{1f44d}"))
                .is_none()
        );
        // The chips can be pressed now: the window draws them as buttons.
        drop(crate::view::view(&app));
        let _ = app.update(Message::Picked(message));
        drop(crate::view::view(&app));
    }

    #[test]
    fn what_was_typed_waits_in_its_channel_and_nothing_goes_to_another() {
        let mut app = own_online_app();
        type_in_the_box(&mut app, "for general");
        let _ = app.update(Message::OpenChannel(ServerId(7), ChannelId(12)));
        assert_eq!(app.composer().text(), "");
        type_in_the_box(&mut app, "for plans");
        let go = app.submit_go().unwrap();
        assert_eq!(go.act.channel_number(), 12);
        let _ = app.composer.finished(go.act, Ok(()), Instant::now());
        let _ = app.update(Message::OpenChannel(ServerId(7), ChannelId(11)));
        assert_eq!(app.composer().text(), "for general");
    }

    #[test]
    fn an_answer_that_comes_after_signing_out_changes_nothing() {
        let mut app = own_online_app();
        type_in_the_box(&mut app, "bye");
        let _ = app.update(Message::ComposerSubmitted);
        let act = compose::Act::Send {
            channel: Snowflake::new(11).unwrap(),
        };
        let _ = app.update(Message::OwnSignedOut);
        assert!(!app.composer().is_busy(), "the box was emptied");
        let _ = app.update(Message::Written(
            act,
            Box::new(Ok(Some(own_message(500, "bye")))),
        ));
        assert_eq!(texts_of_channel_11(&app), Vec::<String>::new());
        assert!(!app.can_write());
    }

    #[test]
    fn a_wait_that_discord_asked_for_stops_the_next_press_and_says_how_long() {
        let mut app = own_online_app();
        type_in_the_box(&mut app, "again");
        let _ = app.update(Message::ComposerSubmitted);
        let act = compose::Act::Send {
            channel: Snowflake::new(11).unwrap(),
        };
        let limited = compose::Failure {
            words: "Discord asks to wait 30 seconds before anything more is sent.".to_owned(),
            wait: Some(std::time::Duration::from_secs(30)),
        };
        let _ = app.update(Message::Written(act, Box::new(Err(limited))));
        assert!(app.submit_go().is_none());
        let words = app.composer().problem().unwrap();
        assert!(words.contains("more seconds"), "{words}");
        drop(crate::view::view(&app));
    }
}
