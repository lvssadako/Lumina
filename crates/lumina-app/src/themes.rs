//! Finding the themes the user can choose from.

use std::{ffi::OsString, fs, path::Path, time::SystemTime};

use lumina_theme::{ThemeCatalog, builtin_themes, scan_themes};

use crate::paths;

/// Loads the built-in themes and, if `user_dir` is given, the user's themes.
///
/// This never fails: a missing or unreadable themes folder, or a broken theme
/// in it, only shows up in the catalog's `errors()`, so the application can
/// always start.
pub(crate) fn load_catalog(user_dir: Option<&Path>) -> ThemeCatalog {
    let built_in = builtin_themes().unwrap_or_else(|error| {
        // A bug in the repository, which its tests would have caught.
        tracing::error!(%error, "the built-in themes are invalid");
        Vec::new()
    });
    let user = user_dir.map_or_default(scan_themes);
    ThemeCatalog::new(built_in, user)
}

/// The most theme folders that are looked at when checking for changes.
const MAX_WATCHED_FOLDERS: usize = 1000;

/// What the themes folder looked like at one moment: each theme folder's name
/// with the modification time and size of its `theme.toml`, sorted by name.
/// Two states that differ mean a theme was added, removed or edited.
pub(crate) type FolderState = Vec<(OsString, Option<(SystemTime, u64)>)>;

/// Looks at the themes folder, cheaply: one listing and one `stat` per theme.
///
/// A folder that is missing or unreadable is the same as an empty one. Folders
/// whose names start with a dot (where an import is put together) and anything
/// that is not a folder are left out, as they are when scanning. Past
/// [`MAX_WATCHED_FOLDERS`] folders the rest are not looked at.
pub(crate) fn folder_state(dir: Option<&Path>) -> FolderState {
    let Some(entries) = dir.and_then(|dir| fs::read_dir(dir).ok()) else {
        return Vec::new();
    };
    let mut state: FolderState = entries
        .filter_map(Result::ok)
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .take(MAX_WATCHED_FOLDERS)
        .map(|entry| {
            let manifest = fs::metadata(entry.path().join(lumina_theme::THEME_FILE_NAME))
                .ok()
                .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
            (entry.file_name(), manifest)
        })
        .collect();
    state.sort();
    state
}

/// Writes what was found to the log.
pub(crate) fn log_catalog(catalog: &ThemeCatalog, user_dir: Option<&Path>) {
    let built_in = catalog.themes().iter().filter(|t| t.is_built_in()).count();
    tracing::info!(
        built_in,
        installed = catalog.themes().len() - built_in,
        folder = user_dir.map_or_else(|| "none".to_owned(), paths::display),
        "themes available"
    );
    for installed in catalog.themes() {
        let meta = &installed.theme().meta;
        tracing::debug!(
            id = meta.id.as_str(),
            name = meta.name,
            built_in = installed.is_built_in()
        );
    }
    for error in catalog.errors() {
        tracing::warn!(%error, "skipped a theme");
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use lumina_theme::InstalledTheme;

    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("lumina-app-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const THEME: &str = r##"
[theme]
schema = 1
id = "installed-one"
name = "Installed"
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
"##;

    #[test]
    fn without_a_user_folder_only_built_in_themes_are_available() {
        let catalog = load_catalog(None);
        assert!(catalog.themes().iter().all(InstalledTheme::is_built_in));
        assert!(catalog.themes().len() >= 2);
        assert!(catalog.errors().is_empty());
    }

    #[test]
    fn a_missing_user_folder_is_not_a_problem() {
        let missing = scratch("missing").join("never-created");
        let catalog = load_catalog(Some(&missing));
        assert!(catalog.errors().is_empty());
        assert!(catalog.themes().iter().all(InstalledTheme::is_built_in));
    }

    #[test]
    fn user_themes_are_added_and_broken_ones_are_reported() {
        let dir = scratch("user");
        fs::create_dir_all(dir.join("good")).unwrap();
        fs::write(dir.join("good/theme.toml"), THEME).unwrap();
        fs::create_dir_all(dir.join("bad")).unwrap();
        fs::write(dir.join("bad/theme.toml"), "this is not toml").unwrap();

        let catalog = load_catalog(Some(&dir));

        assert!(
            catalog
                .themes()
                .iter()
                .any(|t| t.theme().meta.id.as_str() == "installed-one")
        );
        assert_eq!(catalog.errors().len(), 1, "{:?}", catalog.errors());
        // Logging must cope with all of it.
        log_catalog(&catalog, Some(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    mod folder_state {
        use super::super::*;
        use crate::test_util::TempDir;

        fn names(state: &FolderState) -> Vec<String> {
            state
                .iter()
                .map(|(name, _)| name.to_string_lossy().into_owned())
                .collect()
        }

        #[test]
        fn a_missing_folder_or_none_is_empty() {
            let tmp = TempDir::new();
            assert_eq!(folder_state(None), []);
            assert_eq!(folder_state(Some(&tmp.path().join("nope"))), []);
            assert_eq!(folder_state(Some(tmp.path())), []);
        }

        #[test]
        fn it_lists_theme_folders_by_name_with_their_manifest() {
            let tmp = TempDir::new();
            tmp.write("zeta/theme.toml", "a");
            tmp.write("alpha/theme.toml", "bb");
            tmp.write("empty/readme.txt", "no manifest");
            std::fs::create_dir_all(tmp.path().join("bare")).unwrap();
            // Not themes: files, and hidden staging folders.
            tmp.write("stray-file.toml", "x");
            tmp.write(".lumina-importing-x/theme.toml", "x");

            let state = folder_state(Some(tmp.path()));

            assert_eq!(names(&state), ["alpha", "bare", "empty", "zeta"]);
            let manifest = |name: &str| {
                state
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, manifest)| *manifest)
                    .unwrap()
            };
            assert_eq!(manifest("alpha").map(|(_, len)| len), Some(2));
            assert_eq!(manifest("zeta").map(|(_, len)| len), Some(1));
            assert_eq!(manifest("empty"), None, "a folder without a manifest");
            assert_eq!(manifest("bare"), None);
        }

        #[test]
        fn adding_editing_and_removing_a_theme_each_change_the_state() {
            let tmp = TempDir::new();
            tmp.write("one/theme.toml", "1");
            let start = folder_state(Some(tmp.path()));
            assert_eq!(
                start,
                folder_state(Some(tmp.path())),
                "stable when nothing happens"
            );

            tmp.write("two/theme.toml", "2");
            let added = folder_state(Some(tmp.path()));
            assert_ne!(added, start);

            tmp.write("one/theme.toml", "edited, and longer");
            let edited = folder_state(Some(tmp.path()));
            assert_ne!(edited, added);

            std::fs::remove_dir_all(tmp.path().join("two")).unwrap();
            let removed = folder_state(Some(tmp.path()));
            assert_ne!(removed, edited);
            assert_eq!(names(&removed), ["one"]);
        }

        #[test]
        fn only_so_many_folders_are_looked_at() {
            let tmp = TempDir::new();
            for n in 0..MAX_WATCHED_FOLDERS + 5 {
                std::fs::create_dir_all(tmp.path().join(format!("theme-{n}"))).unwrap();
            }
            assert_eq!(folder_state(Some(tmp.path())).len(), MAX_WATCHED_FOLDERS);
        }
    }
}
