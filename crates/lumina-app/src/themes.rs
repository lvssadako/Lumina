//! Finding the themes the user can choose from.

use std::path::Path;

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
}
