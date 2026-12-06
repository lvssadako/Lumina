use lumina_core::ExtensionId;

use crate::{
    Backdrop, BuiltInTheme, LoadError, LoadedTheme, Palette, Theme, ThemeScan, WallpaperError,
};

/// A theme that is available to the user.
#[derive(Debug, Clone, PartialEq)]
pub enum InstalledTheme {
    /// Ships with Lumina and is embedded in the binary.
    BuiltIn(BuiltInTheme),
    /// Loaded from a folder the user (or a theme author) provided.
    User(LoadedTheme),
}

impl InstalledTheme {
    /// The theme itself.
    #[must_use]
    pub fn theme(&self) -> &Theme {
        match self {
            Self::BuiltIn(built_in) => built_in.theme(),
            Self::User(loaded) => &loaded.theme,
        }
    }

    /// `true` for themes that ship with Lumina.
    #[must_use]
    pub fn is_built_in(&self) -> bool {
        matches!(self, Self::BuiltIn(_))
    }

    /// The palette to draw the interface with. See
    /// [`LoadedTheme::effective_palette`] and
    /// [`BuiltInTheme::effective_palette`].
    ///
    /// # Errors
    ///
    /// Returns a [`WallpaperError`] if the theme asks for its palette to be
    /// extracted from a wallpaper that cannot be used.
    pub fn effective_palette(&self) -> Result<Palette, WallpaperError> {
        match self {
            Self::BuiltIn(built_in) => built_in.effective_palette(),
            Self::User(loaded) => loaded.effective_palette(),
        }
    }

    /// The wallpaper as pixels ready to draw, or `None` if the theme has none.
    /// See [`LoadedTheme::backdrop`] and [`BuiltInTheme::backdrop`]. This does
    /// real work: call it off the interface thread and keep the result.
    ///
    /// # Errors
    ///
    /// Returns a [`WallpaperError`] if the wallpaper cannot be used.
    pub fn backdrop(&self, max_dimension: u32) -> Result<Option<Backdrop>, WallpaperError> {
        match self {
            Self::BuiltIn(built_in) => built_in.backdrop(max_dimension),
            Self::User(loaded) => loaded.backdrop(max_dimension),
        }
    }
}

/// Every theme the user can choose from, built-in and installed, with the
/// problems found while loading them.
///
/// Identifiers are the keys of the user's settings, so they must keep meaning
/// the same theme: a user theme **cannot reuse the id of a built-in one**. It
/// is left out and reported in [`errors`](Self::errors) as
/// [`LoadError::ShadowsBuiltIn`]. Built-in themes come first, then user themes
/// in the order they were scanned.
#[derive(Debug, Default)]
pub struct ThemeCatalog {
    themes: Vec<InstalledTheme>,
    errors: Vec<LoadError>,
}

impl ThemeCatalog {
    /// Combines the built-in themes with the result of
    /// [`scan_themes`](crate::scan_themes).
    #[must_use]
    pub fn new(built_in: Vec<BuiltInTheme>, user: ThemeScan) -> Self {
        let mut themes: Vec<InstalledTheme> =
            built_in.into_iter().map(InstalledTheme::BuiltIn).collect();
        let built_in_count = themes.len();
        let mut errors = user.errors;

        for loaded in user.themes {
            let id = &loaded.theme.meta.id;
            if themes[..built_in_count]
                .iter()
                .any(|t| t.theme().meta.id == *id)
            {
                errors.push(LoadError::ShadowsBuiltIn {
                    id: id.clone(),
                    folder: loaded.dir,
                });
            } else {
                themes.push(InstalledTheme::User(loaded));
            }
        }
        Self { themes, errors }
    }

    /// All available themes: built-in first, then user themes.
    #[must_use]
    pub fn themes(&self) -> &[InstalledTheme] {
        &self.themes
    }

    /// Folders that could not be loaded, and why. Show these to the user.
    #[must_use]
    pub fn errors(&self) -> &[LoadError] {
        &self.errors
    }

    /// Finds a theme by identifier.
    #[must_use]
    pub fn get(&self, id: &ExtensionId) -> Option<&InstalledTheme> {
        self.themes.iter().find(|t| t.theme().meta.id == *id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        builtin_themes, scan_themes,
        test_util::{TempDir, manifest},
    };

    fn id(text: &str) -> ExtensionId {
        ExtensionId::new(text).unwrap()
    }

    #[test]
    fn built_in_themes_come_first_then_user_themes() {
        let tmp = TempDir::new();
        tmp.write("b/theme.toml", manifest("zeta-theme", ""));
        tmp.write("a/theme.toml", manifest("alpha-theme", ""));
        let built_in = builtin_themes().unwrap();
        let mut expected: Vec<String> = built_in
            .iter()
            .map(|t| t.theme().meta.id.as_str().to_owned())
            .collect();
        let built_in_count = expected.len();
        expected.extend(["alpha-theme".to_owned(), "zeta-theme".to_owned()]);

        let catalog = ThemeCatalog::new(built_in, scan_themes(tmp.path()));

        let ids: Vec<_> = catalog
            .themes()
            .iter()
            .map(|t| t.theme().meta.id.as_str().to_owned())
            .collect();
        assert_eq!(ids, expected);
        assert!(catalog.errors().is_empty(), "{:?}", catalog.errors());
        for (index, installed) in catalog.themes().iter().enumerate() {
            assert_eq!(installed.is_built_in(), index < built_in_count, "{index}");
        }
    }

    #[test]
    fn a_user_theme_cannot_take_the_id_of_a_built_in_one() {
        let tmp = TempDir::new();
        tmp.write("impostor/theme.toml", manifest("nocturne", ""));
        tmp.write("fine/theme.toml", manifest("fine-theme", ""));

        let catalog = ThemeCatalog::new(builtin_themes().unwrap(), scan_themes(tmp.path()));

        // The real one is untouched...
        let nocturne = catalog.get(&id("nocturne")).unwrap();
        assert!(nocturne.is_built_in());
        assert_eq!(nocturne.theme().meta.name, "Nocturne");
        // ...the impostor is reported, and the other user theme still loads.
        assert!(catalog.get(&id("fine-theme")).is_some());
        assert!(matches!(
            catalog.errors(),
            [LoadError::ShadowsBuiltIn { id, folder }]
                if id.as_str() == "nocturne" && folder == &tmp.path().join("impostor")
        ));
    }

    #[test]
    fn errors_from_the_scan_are_kept() {
        let tmp = TempDir::new();
        tmp.write("broken/theme.toml", "not toml");
        let catalog = ThemeCatalog::new(builtin_themes().unwrap(), scan_themes(tmp.path()));
        assert!(matches!(catalog.errors(), [LoadError::Invalid { .. }]));
        assert_eq!(catalog.themes().len(), builtin_themes().unwrap().len());
    }

    #[test]
    fn get_returns_none_for_unknown_ids() {
        let catalog = ThemeCatalog::new(builtin_themes().unwrap(), ThemeScan::default());
        assert!(catalog.get(&id("no-such-theme")).is_none());
        assert!(catalog.get(&id("argent")).is_some());
    }

    #[test]
    fn effective_palette_works_for_both_kinds() {
        let tmp = TempDir::new();
        tmp.write("u/theme.toml", manifest("user-theme", ""));
        let catalog = ThemeCatalog::new(builtin_themes().unwrap(), scan_themes(tmp.path()));
        let mut extracted = 0;
        for installed in catalog.themes() {
            let palette = installed.effective_palette().unwrap();
            let from_image = installed
                .theme()
                .wallpaper
                .as_ref()
                .is_some_and(|w| w.extract_palette);
            if from_image {
                // Taken from the wallpaper, not copied from the manifest.
                extracted += 1;
                assert_ne!(palette, installed.theme().palette);
            } else {
                assert_eq!(palette, installed.theme().palette);
            }
        }
        assert!(extracted > 0, "no built-in theme extracts its palette");
    }

    #[test]
    fn an_empty_catalog_is_fine() {
        let catalog = ThemeCatalog::new(vec![], ThemeScan::default());
        assert_eq!(catalog.themes(), []);
        assert!(catalog.errors().is_empty());
    }
}
