//! Where Lumina keeps the user's files.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// Environment variable that overrides the themes folder, for portable
/// installs and for testing.
pub(crate) const THEMES_DIR_VAR: &str = "LUMINA_THEMES_DIR";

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

/// The folder where the user's own themes live, if it can be worked out.
///
/// `None` means the environment gives no usable location (no home folder, say),
/// in which case only the built-in themes are available.
pub(crate) fn user_themes_dir() -> Option<PathBuf> {
    themes_dir_from(Platform::current(), |name| std::env::var_os(name))
}

/// [`user_themes_dir`] with the operating system and the environment passed in,
/// so that every platform's rules can be tested on any machine.
///
/// The folder is, in order of preference:
///
/// 1. `LUMINA_THEMES_DIR`, if set;
/// 2. Windows: `%APPDATA%\Lumina\themes`;
/// 3. macOS: `~/Library/Application Support/Lumina/themes`;
/// 4. elsewhere: `$XDG_CONFIG_HOME/lumina/themes`, or `~/.config/lumina/themes`.
///
/// A variable that is empty or holds a relative path is ignored: a relative
/// location would depend on the directory Lumina was started from.
pub(crate) fn themes_dir_from(
    platform: Platform,
    get: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let absolute = |name: &str| {
        get(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let join = |base: PathBuf, parts: &[&str]| parts.iter().fold(base, |p, part| p.join(part));

    if let Some(dir) = absolute(THEMES_DIR_VAR) {
        return Some(dir);
    }
    match platform {
        Platform::Windows => absolute("APPDATA").map(|base| join(base, &["Lumina", "themes"])),
        Platform::MacOs => absolute("HOME").map(|home| {
            join(
                home,
                &["Library", "Application Support", "Lumina", "themes"],
            )
        }),
        Platform::Other => absolute("XDG_CONFIG_HOME")
            .or_else(|| absolute("HOME").map(|home| home.join(".config")))
            .map(|base| join(base, &["lumina", "themes"])),
    }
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

    fn env(pairs: &[(&str, PathBuf)]) -> impl Fn(&str) -> Option<OsString> {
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
}
