//! Where Lumina keeps the user's files.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// Environment variable that overrides the themes folder, for portable
/// installs and for testing.
pub(crate) const THEMES_DIR_VAR: &str = "LUMINA_THEMES_DIR";

/// Environment variable that overrides the plugins folder.
pub(crate) const PLUGINS_DIR_VAR: &str = "LUMINA_PLUGINS_DIR";

/// The operating system families that keep user data in different places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Platform {
    Windows,
    MacOs,
    Other,
}

impl Platform {
    pub(crate) const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Other
        }
    }
}

/// Environment variable that overrides the folder with all of the user's files
/// (settings and themes), for portable installs and for testing.
pub(crate) const CONFIG_DIR_VAR: &str = "LUMINA_CONFIG_DIR";

/// The folder where the user's own themes live, if it can be worked out.
///
/// `None` means the environment gives no usable location (no home folder, say),
/// in which case only the built-in themes are available.
pub(crate) fn user_themes_dir() -> Option<PathBuf> {
    themes_dir_from(Platform::current(), |name| std::env::var_os(name))
}

/// The folder where the user's plugins live, if it can be worked out.
pub(crate) fn user_plugins_dir() -> Option<PathBuf> {
    plugins_dir_from(Platform::current(), |name| std::env::var_os(name))
}

/// [`user_plugins_dir`] with the operating system and the environment passed
/// in: `LUMINA_PLUGINS_DIR` if that is set to an absolute path, and otherwise
/// the `plugins` folder inside the one [`config_dir_from`] finds.
pub(crate) fn plugins_dir_from(
    platform: Platform,
    get: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    absolute(&get, PLUGINS_DIR_VAR)
        .or_else(|| config_dir_from(platform, &get).map(|dir| dir.join("plugins")))
}

/// The folder where Lumina keeps the user's settings, if it can be worked out.
pub(crate) fn user_config_dir() -> Option<PathBuf> {
    config_dir_from(Platform::current(), |name| std::env::var_os(name))
}

/// [`user_themes_dir`] with the operating system and the environment passed in,
/// so that every platform's rules can be tested on any machine.
///
/// The folder is `LUMINA_THEMES_DIR` if that is set, and otherwise the `themes`
/// folder inside the one [`config_dir_from`] finds. A variable that is empty or
/// holds a relative path is ignored: a relative location would depend on the
/// directory Lumina was started from.
pub(crate) fn themes_dir_from(
    platform: Platform,
    get: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    absolute(&get, THEMES_DIR_VAR)
        .or_else(|| config_dir_from(platform, &get).map(|dir| dir.join("themes")))
}

/// [`user_config_dir`] with the operating system and the environment passed in.
///
/// The folder is, in order of preference:
///
/// 1. `LUMINA_CONFIG_DIR`, if set;
/// 2. Windows: `%APPDATA%\Lumina`;
/// 3. macOS: `~/Library/Application Support/Lumina`;
/// 4. elsewhere: `$XDG_CONFIG_HOME/lumina`, or `~/.config/lumina`.
pub(crate) fn config_dir_from(
    platform: Platform,
    get: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let join = |base: PathBuf, parts: &[&str]| parts.iter().fold(base, |p, part| p.join(part));

    if let Some(dir) = absolute(&get, CONFIG_DIR_VAR) {
        return Some(dir);
    }
    match platform {
        Platform::Windows => absolute(&get, "APPDATA").map(|base| base.join("Lumina")),
        Platform::MacOs => absolute(&get, "HOME")
            .map(|home| join(home, &["Library", "Application Support", "Lumina"])),
        Platform::Other => absolute(&get, "XDG_CONFIG_HOME")
            .or_else(|| absolute(&get, "HOME").map(|home| home.join(".config")))
            .map(|base| base.join("lumina")),
    }
}

/// The value of an environment variable, if it is an absolute path.
fn absolute(get: &impl Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    get(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// `path` as a string for logs, lossily.
pub(crate) fn display(path: &Path) -> String {
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// A path that is absolute on whatever machine the tests run on.
    fn abs(name: &str) -> PathBuf {
        std::env::temp_dir().join(name)
    }

    fn env(pairs: &[(&str, PathBuf)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone().into_os_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn windows_uses_appdata() {
        let appdata = abs("roaming");
        let dir = themes_dir_from(Platform::Windows, env(&[("APPDATA", appdata.clone())]));
        assert_eq!(dir, Some(appdata.join("Lumina").join("themes")));
    }

    #[test]
    fn macos_uses_application_support() {
        let home = abs("someone");
        let dir = themes_dir_from(Platform::MacOs, env(&[("HOME", home.clone())]));
        assert_eq!(
            dir,
            Some(
                home.join("Library")
                    .join("Application Support")
                    .join("Lumina")
                    .join("themes")
            )
        );
    }

    #[test]
    fn other_systems_follow_xdg() {
        let home = abs("someone");
        let xdg = abs("config-home");

        let with_xdg = themes_dir_from(
            Platform::Other,
            env(&[("HOME", home.clone()), ("XDG_CONFIG_HOME", xdg.clone())]),
        );
        assert_eq!(with_xdg, Some(xdg.join("lumina").join("themes")));

        let without = themes_dir_from(Platform::Other, env(&[("HOME", home.clone())]));
        assert_eq!(
            without,
            Some(home.join(".config").join("lumina").join("themes"))
        );
    }

    #[test]
    fn plugins_live_beside_the_themes_unless_overridden() {
        let xdg = abs("config-home");
        assert_eq!(
            plugins_dir_from(Platform::Other, env(&[("XDG_CONFIG_HOME", xdg.clone())])),
            Some(xdg.join("lumina").join("plugins"))
        );
        let custom = abs("portable-plugins");
        assert_eq!(
            plugins_dir_from(
                Platform::Other,
                env(&[(PLUGINS_DIR_VAR, custom.clone()), ("XDG_CONFIG_HOME", xdg)])
            ),
            Some(custom)
        );
        let get = |name: &str| (name == PLUGINS_DIR_VAR).then(|| OsString::from("relative"));
        assert_eq!(plugins_dir_from(Platform::Other, get), None);
    }

    #[test]
    fn the_override_wins_on_every_system() {
        let custom = abs("portable-themes");
        for platform in [Platform::Windows, Platform::MacOs, Platform::Other] {
            let dir = themes_dir_from(
                platform,
                env(&[
                    (THEMES_DIR_VAR, custom.clone()),
                    ("APPDATA", abs("a")),
                    ("HOME", abs("h")),
                ]),
            );
            assert_eq!(dir, Some(custom.clone()), "{platform:?}");
        }
    }

    #[test]
    fn relative_and_empty_values_are_ignored() {
        let home = abs("someone");
        let get = |name: &str| match name {
            "LUMINA_THEMES_DIR" => Some(OsString::from("relative/themes")),
            "XDG_CONFIG_HOME" => Some(OsString::new()),
            "HOME" => Some(home.clone().into_os_string()),
            _ => None,
        };
        // Both the override and XDG are unusable, so it falls back to HOME.
        assert_eq!(
            themes_dir_from(Platform::Other, get),
            Some(home.join(".config").join("lumina").join("themes"))
        );
    }

    #[test]
    fn no_usable_environment_means_no_folder() {
        for platform in [Platform::Windows, Platform::MacOs, Platform::Other] {
            assert_eq!(themes_dir_from(platform, |_| None), None, "{platform:?}");
        }
        // A relative HOME is as good as none.
        let get = |_: &str| Some(OsString::from("not/absolute"));
        assert_eq!(themes_dir_from(Platform::Other, get), None);
    }

    #[test]
    fn settings_live_next_to_the_themes_on_every_system() {
        let appdata = abs("roaming");
        let home = abs("someone");
        let xdg = abs("config-home");
        let cases = [
            (
                Platform::Windows,
                env(&[("APPDATA", appdata.clone())]),
                appdata.join("Lumina"),
            ),
            (
                Platform::MacOs,
                env(&[("HOME", home.clone())]),
                home.join("Library")
                    .join("Application Support")
                    .join("Lumina"),
            ),
            (
                Platform::Other,
                env(&[("XDG_CONFIG_HOME", xdg.clone())]),
                xdg.join("lumina"),
            ),
            (
                Platform::Other,
                env(&[("HOME", home.clone())]),
                home.join(".config").join("lumina"),
            ),
        ];
        for (platform, get, expected) in cases {
            let config = config_dir_from(platform, &get);
            assert_eq!(config.as_deref(), Some(expected.as_path()), "{platform:?}");
            assert_eq!(
                themes_dir_from(platform, &get),
                Some(expected.join("themes")),
                "{platform:?}"
            );
        }
    }

    #[test]
    fn the_config_override_moves_the_themes_too_unless_they_have_their_own() {
        let config = abs("portable");
        let themes = abs("elsewhere");
        for platform in [Platform::Windows, Platform::MacOs, Platform::Other] {
            let only_config = env(&[(CONFIG_DIR_VAR, config.clone()), ("HOME", abs("h"))]);
            assert_eq!(
                config_dir_from(platform, &only_config),
                Some(config.clone())
            );
            assert_eq!(
                themes_dir_from(platform, &only_config),
                Some(config.join("themes"))
            );

            let both = env(&[
                (CONFIG_DIR_VAR, config.clone()),
                (THEMES_DIR_VAR, themes.clone()),
            ]);
            assert_eq!(config_dir_from(platform, &both), Some(config.clone()));
            assert_eq!(themes_dir_from(platform, &both), Some(themes.clone()));
        }
    }

    #[test]
    fn a_relative_config_override_is_ignored() {
        let home = abs("someone");
        let get = |name: &str| match name {
            "LUMINA_CONFIG_DIR" => Some(OsString::from("relative")),
            "HOME" => Some(home.clone().into_os_string()),
            _ => None,
        };
        assert_eq!(
            config_dir_from(Platform::Other, get),
            Some(home.join(".config").join("lumina"))
        );
    }
}
