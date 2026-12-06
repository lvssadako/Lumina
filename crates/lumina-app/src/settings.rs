//! The choices that survive a restart.
//!
//! The theme the user picked, and two choices about the Discord sign-in: whether
//! to keep it between runs, and whether one is kept. The file is `settings.toml`
//! in the folder [`paths::user_config_dir`](crate::paths::user_config_dir) finds.
//!
//! Like every file Lumina reads, it is **untrusted input**: it is size-limited,
//! strictly parsed (`deny_unknown_fields`), versioned (`schema`) and the theme
//! is an [`ExtensionId`], so a hand-edited or hostile file cannot smuggle in a
//! path or anything else. A file that cannot be used is reported and replaced
//! by the defaults: it must never stop the application from starting.
//!
//! Nothing secret belongs here. Credentials go to the operating system's
//! credential store, never to a plain file: the note that one is kept is only a
//! yes or no, so that Lumina does not go and ask the store when it is not.
//!
//! The one other thing the file records is the consent of
//! [ADR 0003](../../../docs/adr/0003-discord-access-model.md): which version of
//! the notice the user accepted, and when. It is what lets the window offer the
//! session tier; a file that merely says "session" is not a valid file, and a
//! record for another version of the notice does not count.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
};

use lumina_core::ExtensionId;
use lumina_discord::Consent;
use lumina_plugin::Permission;
use serde::{Deserialize, Serialize};

/// The version of the file format this build reads and writes.
const SCHEMA: u32 = 1;

/// Largest settings file that is read. Real ones are a few dozen bytes; the
/// room is for the choices about a few dozen plugins.
const MAX_BYTES: u64 = 64 * 1024;

/// What can go wrong reading or writing the settings.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SettingsError {
    /// The file exists but cannot be read, or is not text.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// The file is much bigger than any settings file can be.
    #[error("{} is larger than {MAX_BYTES} bytes", path.display())]
    TooLarge { path: PathBuf },
    /// The file is not valid settings.
    #[error("{} is not valid settings: {source}", path.display())]
    Invalid {
        path: PathBuf,
        #[source]
        source: Box<toml::de::Error>,
    },
    /// The file was written by a different version of the format.
    #[error("{} uses settings schema {found}, but this version understands {SCHEMA}", path.display())]
    UnsupportedSchema { path: PathBuf, found: u32 },
    /// The settings could not be turned into text.
    #[error("cannot encode the settings: {0}")]
    Encode(#[from] toml::ser::Error),
    /// The file or its folder cannot be written.
    #[error("cannot write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// The user's saved choices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    schema: u32,
    /// The theme chosen in Settings, by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theme: Option<ExtensionId>,
    /// `Some(false)` if the user asked not to be kept signed in. Absent means
    /// the default, which is to keep the sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keep_signed_in: Option<bool>,
    /// `Some(false)` if the user asked not to have avatars and server icons
    /// fetched from Discord. Absent means the default, which is to show them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pictures: Option<bool>,
    /// `Some(true)` while a sign-in is kept in the credential store. Absent
    /// means none is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saved_sign_in: Option<bool>,
    /// `Some(true)` while the session tier's sign-in is kept in the credential
    /// store. Absent means none is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saved_session: Option<bool>,
    /// The notice of the session tier the user accepted. Last, because it is a
    /// table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_consent: Option<ConsentRecord>,
    /// What the user decided about each plugin. Only plugins that are on or have
    /// a permission granted are listed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    plugins: BTreeMap<ExtensionId, PluginChoice>,
}

/// What the user decided about one plugin: nothing runs, and nothing is
/// allowed, until they say so.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PluginChoice {
    /// Whether the plugin is turned on.
    #[serde(default)]
    pub(crate) enabled: bool,
    /// The permissions the user granted it. Never more than its manifest
    /// asks for: whoever loads the plugin intersects the two.
    #[serde(default)]
    pub(crate) granted: BTreeSet<Permission>,
}

/// What the file says about the notice that was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsentRecord {
    /// The version of the notice.
    notice_version: u32,
    /// When it was accepted, as Unix time in seconds.
    accepted_at: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            theme: None,
            keep_signed_in: None,
            pictures: None,
            saved_sign_in: None,
            saved_session: None,
            session_consent: None,
            plugins: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// The theme the user chose last, if any.
    pub(crate) const fn theme(&self) -> Option<&ExtensionId> {
        self.theme.as_ref()
    }

    /// Remembers `theme`. Returns `false` if it already was the saved one.
    pub(crate) fn set_theme(&mut self, theme: &ExtensionId) -> bool {
        if self.theme.as_ref() == Some(theme) {
            return false;
        }
        self.theme = Some(theme.clone());
        true
    }

    /// Whether avatars and server icons are fetched from Discord. They are
    /// unless the user said not.
    pub(crate) fn pictures(&self) -> bool {
        self.pictures.unwrap_or(true)
    }

    /// Remembers the choice of [`pictures`](Self::pictures). `true` if that
    /// changed something.
    pub(crate) fn set_pictures(&mut self, on: bool) -> bool {
        if self.pictures() == on {
            return false;
        }
        self.pictures = (!on).then_some(false);
        true
    }

    /// Whether a sign-in is to be kept between runs. Yes unless the user said no.
    pub(crate) fn keep_signed_in(&self) -> bool {
        self.keep_signed_in.unwrap_or(true)
    }

    /// Remembers the choice of [`keep_signed_in`](Self::keep_signed_in).
    /// Returns `false` if it did not change.
    pub(crate) fn set_keep_signed_in(&mut self, keep: bool) -> bool {
        if self.keep_signed_in() == keep {
            return false;
        }
        self.keep_signed_in = (!keep).then_some(false);
        true
    }

    /// Whether a sign-in was kept in the credential store, as far as Lumina
    /// knows.
    pub(crate) fn has_saved_sign_in(&self) -> bool {
        self.saved_sign_in.unwrap_or(false)
    }

    /// Notes whether a sign-in is kept. Returns `false` if that is what was
    /// already noted.
    pub(crate) fn set_saved_sign_in(&mut self, saved: bool) -> bool {
        if self.has_saved_sign_in() == saved {
            return false;
        }
        self.saved_sign_in = saved.then_some(true);
        true
    }

    /// Whether the session tier's sign-in was kept in the credential store, as
    /// far as Lumina knows.
    pub(crate) fn has_saved_session(&self) -> bool {
        self.saved_session.unwrap_or(false)
    }

    /// Notes whether the session tier's sign-in is kept. Returns `false` if that
    /// is what was already noted.
    pub(crate) fn set_saved_session(&mut self, saved: bool) -> bool {
        if self.has_saved_session() == saved {
            return false;
        }
        self.saved_session = saved.then_some(true);
        true
    }

    /// The consent to the session tier on record, if there is one for the
    /// notice this build shows. A record for another version counts as none.
    pub(crate) fn session_consent(&self) -> Option<Consent> {
        let record = self.session_consent?;
        Consent::restore(record.notice_version, record.accepted_at).ok()
    }

    /// Records `consent`, or, for `None`, removes the record. Returns `false`
    /// if nothing changed.
    pub(crate) fn set_session_consent(&mut self, consent: Option<&Consent>) -> bool {
        let record = consent.map(|consent| ConsentRecord {
            notice_version: consent.notice_version(),
            accepted_at: consent.accepted_at(),
        });
        if self.session_consent == record {
            return false;
        }
        self.session_consent = record;
        true
    }

    /// What the user decided about a plugin: off, with nothing granted, until
    /// they say otherwise.
    pub(crate) fn plugin(&self, id: &ExtensionId) -> PluginChoice {
        self.plugins.get(id).cloned().unwrap_or_default()
    }

    /// Turns a plugin on or off. Returns `false` if it already was so.
    pub(crate) fn set_plugin_enabled(&mut self, id: &ExtensionId, enabled: bool) -> bool {
        self.change_plugin(id, |choice| {
            let changed = choice.enabled != enabled;
            choice.enabled = enabled;
            changed
        })
    }

    /// Grants a plugin a permission, or takes it back. Returns `false` if it
    /// already was so.
    pub(crate) fn set_plugin_permission(
        &mut self,
        id: &ExtensionId,
        permission: Permission,
        granted: bool,
    ) -> bool {
        self.change_plugin(id, |choice| {
            if granted {
                choice.granted.insert(permission)
            } else {
                choice.granted.remove(&permission)
            }
        })
    }

    /// Applies `change` to the choice about a plugin, and forgets the choice if
    /// it is back to the default, so that the file only lists what matters.
    fn change_plugin(
        &mut self,
        id: &ExtensionId,
        change: impl FnOnce(&mut PluginChoice) -> bool,
    ) -> bool {
        let mut choice = self.plugin(id);
        let changed = change(&mut choice);
        if choice == PluginChoice::default() {
            self.plugins.remove(id);
        } else {
            self.plugins.insert(id.clone(), choice);
        }
        changed
    }

    /// Reads the settings from `path`. A file that does not exist is not an
    /// error: it is a first run, and gives the defaults.
    ///
    /// # Errors
    ///
    /// Returns a [`SettingsError`] if the file exists but is unreadable, too
    /// large, not valid settings, or from another schema version.
    pub(crate) fn load(path: &Path) -> Result<Self, SettingsError> {
        let read_error = |source| SettingsError::Read {
            path: path.to_owned(),
            source,
        };
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(read_error(error)),
        };

        // One byte more than the limit tells "exactly full" from "too big"
        // without ever holding more than that in memory.
        let mut text = String::new();
        file.take(MAX_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(read_error)?;
        if text.len() as u64 > MAX_BYTES {
            return Err(SettingsError::TooLarge {
                path: path.to_owned(),
            });
        }

        let settings: Self = toml::from_str(&text).map_err(|source| SettingsError::Invalid {
            path: path.to_owned(),
            source: Box::new(source),
        })?;
        if settings.schema != SCHEMA {
            return Err(SettingsError::UnsupportedSchema {
                path: path.to_owned(),
                found: settings.schema,
            });
        }
        Ok(settings)
    }

    /// [`load`](Self::load), but a file that cannot be used is logged and
    /// replaced by the defaults, so that the application always starts.
    pub(crate) fn load_or_default(path: &Path) -> Self {
        Self::load(path).unwrap_or_else(|error| {
            tracing::warn!(%error, "ignoring the saved settings");
            Self::default()
        })
    }

    /// Writes the settings to `path`, creating its folder if needed.
    ///
    /// The text goes to a temporary file next to it which then replaces the
    /// real one, so a crash or a full disk cannot leave half a file behind.
    ///
    /// # Errors
    ///
    /// Returns a [`SettingsError`] if the folder or the file cannot be written.
    pub(crate) fn save(&self, path: &Path) -> Result<(), SettingsError> {
        let write_error = |source| SettingsError::Write {
            path: path.to_owned(),
            source,
        };
        let text = toml::to_string(self)?;

        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(write_error)?;
        }
        let mut temporary = path.as_os_str().to_owned();
        temporary.push(".tmp");
        let temporary = PathBuf::from(temporary);

        fs::write(&temporary, text).map_err(write_error)?;
        fs::rename(&temporary, path).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            write_error(error)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn id(text: &str) -> ExtensionId {
        ExtensionId::new(text).unwrap()
    }

    fn file(tmp: &TempDir, contents: &str) -> PathBuf {
        tmp.write("settings.toml", contents)
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let tmp = TempDir::new();
        let settings = Settings::load(&tmp.path().join("settings.toml")).unwrap();
        assert_eq!(settings, Settings::default());
        assert_eq!(settings.theme(), None);
    }

    #[test]
    fn a_sign_in_is_kept_unless_the_user_says_otherwise_and_none_is_saved_at_first() {
        let settings = Settings::default();
        assert!(settings.keep_signed_in());
        assert!(!settings.has_saved_sign_in());
    }

    #[test]
    fn the_sign_in_choices_change_report_it_and_survive_a_restart() {
        let tmp = TempDir::new();
        let path = tmp.path().join("settings.toml");
        let mut settings = Settings::default();
        assert!(!settings.set_keep_signed_in(true), "already so");
        assert!(settings.set_keep_signed_in(false));
        assert!(!settings.set_keep_signed_in(false));
        assert!(settings.set_saved_sign_in(true));
        assert!(!settings.set_saved_sign_in(true));
        settings.save(&path).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "schema = 1\nkeep_signed_in = false\nsaved_sign_in = true\n"
        );

        let mut loaded = Settings::load(&path).unwrap();
        assert!(!loaded.keep_signed_in());
        assert!(loaded.has_saved_sign_in());
        // Going back to the defaults leaves the file as small as it was.
        assert!(loaded.set_keep_signed_in(true));
        assert!(loaded.set_saved_sign_in(false));
        assert_eq!(loaded, Settings::default());
    }

    #[test]
    fn pictures_are_shown_unless_the_user_says_otherwise_and_the_choice_is_kept() {
        let tmp = TempDir::new();
        let path = tmp.path().join("settings.toml");
        let mut settings = Settings::default();
        assert!(settings.pictures());
        assert!(!settings.set_pictures(true), "already so");
        assert!(settings.set_pictures(false));
        assert!(!settings.set_pictures(false));
        settings.save(&path).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "schema = 1\npictures = false\n"
        );
        let mut loaded = Settings::load(&path).unwrap();
        assert!(!loaded.pictures());
        assert!(loaded.set_pictures(true));
        assert_eq!(loaded, Settings::default());
        // Only yes or no.
        let bad = file(&tmp, "schema = 1\npictures = \"sometimes\"\n");
        assert!(matches!(
            Settings::load(&bad),
            Err(SettingsError::Invalid { .. })
        ));
    }

    #[test]
    fn the_sign_in_choices_are_only_yes_or_no() {
        let tmp = TempDir::new();
        let path = file(&tmp, "schema = 1\nkeep_signed_in = \"maybe\"\n");
        assert!(matches!(
            Settings::load(&path),
            Err(SettingsError::Invalid { .. })
        ));
        let path = file(&tmp, "schema = 1\nsaved_sign_in = 1\n");
        assert!(matches!(
            Settings::load(&path),
            Err(SettingsError::Invalid { .. })
        ));
    }

    #[test]
    fn what_is_saved_is_loaded_back() {
        let tmp = TempDir::new();
        let path = tmp.path().join("settings.toml");
        let mut settings = Settings::default();
        assert!(settings.set_theme(&id("sunset-lake")));
        settings.save(&path).unwrap();

        let loaded = Settings::load(&path).unwrap();
        assert_eq!(loaded, settings);
        assert_eq!(loaded.theme(), Some(&id("sunset-lake")));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "schema = 1\ntheme = \"sunset-lake\"\n"
        );
    }

    #[test]
    fn saving_creates_the_folder_replaces_the_file_and_leaves_no_litter() {
        let tmp = TempDir::new();
        let path = tmp.path().join("deep").join("er").join("settings.toml");
        let mut settings = Settings::default();
        settings.set_theme(&id("argent"));
        settings.save(&path).unwrap();
        settings.set_theme(&id("nocturne"));
        settings.save(&path).unwrap();

        assert_eq!(
            Settings::load(&path).unwrap().theme(),
            Some(&id("nocturne"))
        );
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["settings.toml"], "no temporary file is left");
    }

    #[test]
    fn saving_where_it_cannot_is_an_error_not_a_panic() {
        let tmp = TempDir::new();
        // The "folder" is a file, so nothing can be created under it.
        let blocker = tmp.write("blocker", "x");
        let error = Settings::default()
            .save(&blocker.join("settings.toml"))
            .unwrap_err();
        assert!(matches!(error, SettingsError::Write { .. }), "{error}");
    }

    #[test]
    fn choosing_the_saved_theme_again_changes_nothing() {
        let mut settings = Settings::default();
        assert!(settings.set_theme(&id("argent")));
        assert!(!settings.set_theme(&id("argent")));
        assert!(settings.set_theme(&id("nocturne")));
    }

    #[test]
    fn a_file_without_a_theme_is_fine() {
        let tmp = TempDir::new();
        let settings = Settings::load(&file(&tmp, "schema = 1\n")).unwrap();
        assert_eq!(settings.theme(), None);
    }

    #[test]
    fn files_that_are_not_valid_settings_are_rejected() {
        let tmp = TempDir::new();
        for (name, contents) in [
            ("not toml", "this is {{ not toml"),
            ("no schema", "theme = \"argent\"\n"),
            ("unknown field", "schema = 1\ntoken = \"hunter2\"\n"),
            ("wrong type", "schema = 1\ntheme = 5\n"),
            ("path as id", "schema = 1\ntheme = \"../../etc/passwd\"\n"),
            ("not an id", "schema = 1\ntheme = \"Not An Id\"\n"),
            ("empty id", "schema = 1\ntheme = \"\"\n"),
        ] {
            let error = Settings::load(&file(&tmp, contents)).unwrap_err();
            assert!(
                matches!(error, SettingsError::Invalid { .. }),
                "{name}: {error}"
            );
        }
    }

    #[test]
    fn another_schema_version_is_rejected() {
        let tmp = TempDir::new();
        for found in [0, 2, u32::MAX] {
            let error = Settings::load(&file(&tmp, &format!("schema = {found}\n"))).unwrap_err();
            assert!(
                matches!(error, SettingsError::UnsupportedSchema { found: f, .. } if f == found),
                "{error}"
            );
        }
    }

    #[test]
    fn a_huge_file_is_refused_without_being_parsed() {
        let tmp = TempDir::new();
        let padding = "# padding\n".repeat(7000);
        assert!(padding.len() as u64 > MAX_BYTES);
        let error = Settings::load(&file(&tmp, &format!("schema = 1\n{padding}"))).unwrap_err();
        assert!(matches!(error, SettingsError::TooLarge { .. }), "{error}");

        // A file right at the limit is still accepted.
        let header = "schema = 1\n#";
        let limit = usize::try_from(MAX_BYTES).unwrap();
        let at_limit = format!("{header}{}", "x".repeat(limit - header.len()));
        assert_eq!(at_limit.len() as u64, MAX_BYTES);
        assert!(Settings::load(&file(&tmp, &at_limit)).is_ok());
    }

    #[test]
    fn a_file_that_is_not_text_is_an_error() {
        let tmp = TempDir::new();
        let path = tmp.write("settings.toml", [0xff, 0xfe, 0x00, 0x80]);
        let error = Settings::load(&path).unwrap_err();
        assert!(matches!(error, SettingsError::Read { .. }), "{error}");
    }

    #[test]
    fn a_folder_where_the_file_should_be_is_an_error() {
        let tmp = TempDir::new();
        fs::create_dir_all(tmp.path().join("settings.toml")).unwrap();
        let error = Settings::load(&tmp.path().join("settings.toml")).unwrap_err();
        assert!(matches!(error, SettingsError::Read { .. }), "{error}");
    }

    #[test]
    fn an_unusable_file_falls_back_to_the_defaults() {
        let tmp = TempDir::new();
        let path = file(&tmp, "schema = 99\n");
        assert_eq!(Settings::load_or_default(&path), Settings::default());
    }

    #[test]
    fn there_is_no_consent_at_first_and_the_file_says_nothing_about_it() {
        let tmp = TempDir::new();
        let path = tmp.path().join("settings.toml");
        let settings = Settings::default();
        assert_eq!(settings.session_consent(), None);
        settings.save(&path).unwrap();
        let written = fs::read_to_string(&path).unwrap();
        assert!(!written.contains("session"), "{written}");
    }

    #[test]
    fn a_consent_is_recorded_survives_a_restart_and_can_be_removed() {
        let tmp = TempDir::new();
        let path = tmp.path().join("settings.toml");
        let mut settings = Settings::default();
        let consent = Consent::accept(1_700_000_000);
        assert!(settings.set_session_consent(Some(&consent)));
        assert!(!settings.set_session_consent(Some(&consent)), "already so");
        settings.set_theme(&id("nocturne"));
        settings.save(&path).unwrap();

        let loaded = Settings::load(&path).unwrap();
        assert_eq!(loaded.session_consent(), Some(consent));
        assert_eq!(loaded.theme(), Some(&id("nocturne")));

        let mut loaded = loaded;
        assert!(loaded.set_session_consent(None));
        assert!(!loaded.set_session_consent(None));
        loaded.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap().session_consent(), None);
        assert!(!fs::read_to_string(&path).unwrap().contains("session"));
    }

    #[test]
    fn a_consent_for_another_notice_does_not_count() {
        let tmp = TempDir::new();
        for version in [0, lumina_discord::NOTICE_VERSION + 1] {
            let path = file(
                &tmp,
                &format!(
                    "schema = 1\n[session_consent]\nnotice_version = {version}\n\
                     accepted_at = 5\n"
                ),
            );
            let settings = Settings::load(&path).unwrap();
            assert_eq!(settings.session_consent(), None, "version {version}");
        }
    }

    #[test]
    fn a_file_that_just_says_session_is_not_a_consent() {
        let tmp = TempDir::new();
        for text in [
            "schema = 1\nsession = true\n",
            "schema = 1\naccess = \"session\"\n",
            "schema = 1\nsession_consent = true\n",
            "schema = 1\n[session_consent]\naccepted = true\n",
            "schema = 1\n[session_consent]\nnotice_version = 2\n",
        ] {
            let path = file(&tmp, text);
            assert!(Settings::load(&path).is_err(), "{text}");
            assert_eq!(Settings::load_or_default(&path).session_consent(), None);
        }
    }

    #[test]
    fn a_kept_session_sign_in_is_noted_apart_from_the_official_one() {
        let tmp = TempDir::new();
        let path = tmp.path().join("settings.toml");
        let mut settings = Settings::default();
        assert!(!settings.has_saved_session());
        assert!(settings.set_saved_session(true));
        assert!(!settings.set_saved_session(true), "already so");
        assert!(!settings.has_saved_sign_in(), "the other tier is untouched");
        settings.save(&path).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "schema = 1\nsaved_session = true\n"
        );
        let mut loaded = Settings::load(&path).unwrap();
        assert!(loaded.has_saved_session());
        assert!(loaded.set_saved_session(false));
        loaded.save(&path).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("saved_session"));
    }

    #[test]
    fn a_plugin_is_off_and_allowed_nothing_until_the_user_says_so() {
        let settings = Settings::default();
        assert_eq!(settings.plugin(&id("word-count")), PluginChoice::default());
        assert!(!settings.plugin(&id("word-count")).enabled);
        assert!(settings.plugin(&id("word-count")).granted.is_empty());
    }

    #[test]
    fn the_choices_about_a_plugin_change_report_it_and_survive_a_restart() {
        let tmp = TempDir::new();
        let path = tmp.path().join("settings.toml");
        let mut settings = Settings::default();
        let plugin = id("word-count");
        assert!(!settings.set_plugin_enabled(&plugin, false), "already off");
        assert!(settings.set_plugin_enabled(&plugin, true));
        assert!(!settings.set_plugin_enabled(&plugin, true));
        assert!(settings.set_plugin_permission(&plugin, Permission::UiPanels, true));
        assert!(!settings.set_plugin_permission(&plugin, Permission::UiPanels, true));
        assert!(settings.set_plugin_permission(&plugin, Permission::MessagesRead, true));
        assert!(!settings.set_plugin_permission(&plugin, Permission::Storage, false));
        settings.save(&path).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "schema = 1\n\n[plugins.word-count]\nenabled = true\n\
             granted = [\"messages.read\", \"ui.panels\"]\n"
        );
        let again = Settings::load(&path).unwrap();
        assert_eq!(again, settings);
        assert!(again.plugin(&plugin).enabled);
        assert!(
            again
                .plugin(&plugin)
                .granted
                .contains(&Permission::MessagesRead)
        );
        assert!(!again.plugin(&id("other")).enabled);
    }

    #[test]
    fn a_plugin_back_to_the_default_is_forgotten() {
        let mut settings = Settings::default();
        let plugin = id("word-count");
        settings.set_plugin_enabled(&plugin, true);
        settings.set_plugin_permission(&plugin, Permission::Storage, true);
        settings.set_plugin_enabled(&plugin, false);
        assert_ne!(
            settings,
            Settings::default(),
            "a permission is still granted"
        );
        settings.set_plugin_permission(&plugin, Permission::Storage, false);
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn plugin_choices_sit_beside_the_other_settings() {
        let tmp = TempDir::new();
        let path = tmp.path().join("settings.toml");
        let mut settings = Settings::default();
        settings.set_theme(&id("nocturne"));
        settings.set_session_consent(Some(&Consent::accept(1_700_000_000)));
        settings.set_plugin_enabled(&id("word-count"), true);
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
    }

    #[test]
    fn a_hand_edited_plugin_choice_that_makes_no_sense_is_refused() {
        let tmp = TempDir::new();
        for text in [
            "schema = 1\n[plugins.word-count]\ngranted = [\"root\"]\n",
            "schema = 1\n[plugins.word-count]\nenabled = \"yes\"\n",
            "schema = 1\n[plugins.word-count]\nextra = 1\n",
            "schema = 1\n[plugins.\"../escape\"]\nenabled = true\n",
            "schema = 1\n[plugins.Word_Count]\nenabled = true\n",
        ] {
            let path = file(&tmp, text);
            assert!(
                matches!(Settings::load(&path), Err(SettingsError::Invalid { .. })),
                "{text}"
            );
        }
    }
}
