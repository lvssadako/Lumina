use crate::{Theme, ThemeError};

/// Source of every theme that ships with Lumina, embedded in the binary.
///
/// They are compiled in rather than read from disk so that they work wherever
/// the executable is installed. A test checks that this list matches the files
/// in `themes/builtin/`, so a new theme cannot be added there and forgotten
/// here.
const SOURCES: [&str; 2] = [
    include_str!("../../../themes/builtin/argent.toml"),
    include_str!("../../../themes/builtin/nocturne.toml"),
];

/// Parses the themes that ship with Lumina, ordered by identifier.
///
/// # Errors
///
/// Returns a [`ThemeError`] if an embedded theme is invalid. That is a bug in
/// the repository, not a runtime condition: the test suite parses every one.
///
/// ```
/// let themes = lumina_theme::builtin_themes()?;
/// let ids: Vec<_> = themes.iter().map(|t| t.meta.id.as_str()).collect();
/// assert!(ids.contains(&"nocturne"));
/// # Ok::<(), lumina_theme::ThemeError>(())
/// ```
pub fn builtin_themes() -> Result<Vec<Theme>, ThemeError> {
    let mut themes = SOURCES
        .iter()
        .map(|source| Theme::from_toml(source))
        .collect::<Result<Vec<_>, _>>()?;
    themes.sort_by(|a, b| a.meta.id.cmp(&b.meta.id));
    Ok(themes)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, fs, path::Path};

    use super::*;
    use crate::MIN_TEXT_CONTRAST;

    #[test]
    fn every_built_in_theme_parses_and_ids_are_unique() {
        let themes = builtin_themes().unwrap();
        let ids: BTreeSet<_> = themes.iter().map(|t| t.meta.id.as_str()).collect();
        assert_eq!(ids.len(), themes.len(), "duplicate built-in theme id");
        assert_eq!(
            themes
                .iter()
                .map(|t| t.meta.id.as_str())
                .collect::<Vec<_>>(),
            ids.into_iter().collect::<Vec<_>>(),
            "themes should be sorted by id"
        );
    }

    #[test]
    fn registry_matches_the_files_in_themes_builtin() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/builtin");
        let on_disk: BTreeSet<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
            .map(|path| {
                // The file name is the theme id by convention.
                path.file_stem().unwrap().to_string_lossy().into_owned()
            })
            .collect();
        let registered: BTreeSet<String> = builtin_themes()
            .unwrap()
            .iter()
            .map(|t| t.meta.id.as_str().to_owned())
            .collect();
        assert_eq!(
            registered, on_disk,
            "themes/builtin/ and builtin::SOURCES are out of sync"
        );
    }

    #[test]
    fn built_in_themes_are_palette_only_until_assets_can_be_embedded() {
        // A wallpaper path is resolved against a theme folder, and built-in
        // themes have none. Fail loudly if someone adds one.
        for theme in builtin_themes().unwrap() {
            assert!(
                theme.wallpaper.is_none(),
                "{}: built-in wallpapers are not supported yet",
                theme.meta.id.as_str()
            );
        }
    }

    #[test]
    fn built_in_themes_meet_contrast_guidelines() {
        for theme in builtin_themes().unwrap() {
            let p = &theme.palette;
            let name = &theme.meta.name;
            assert!(
                p.text_contrast() >= MIN_TEXT_CONTRAST,
                "{name}: text on background"
            );
            assert!(
                p.text.contrast_ratio(p.surface) >= MIN_TEXT_CONTRAST,
                "{name}: text on surface"
            );
            assert!(
                p.text.contrast_ratio(p.surface_raised) >= MIN_TEXT_CONTRAST,
                "{name}: text on raised surface"
            );
            assert!(
                p.accent_text.contrast_ratio(p.accent) >= MIN_TEXT_CONTRAST,
                "{name}: accent text on accent"
            );
            assert!(
                p.text_muted.contrast_ratio(p.background) >= MIN_TEXT_CONTRAST,
                "{name}: muted text on background"
            );
        }
    }
}
