//! The themes that ship with Lumina.

use std::path::Path;

use serde::Deserialize;

use crate::{
    Backdrop, Palette, Theme, ThemeError, WallpaperError, WallpaperImage, extract_palette,
};

/// A built-in theme as it exists in the repository: its manifest and, for a
/// wallpaper-driven theme, the image and the record of where it came from.
struct Source {
    /// Contents of the theme's `theme.toml`.
    manifest: &'static str,
    wallpaper: Option<WallpaperSource>,
}

struct WallpaperSource {
    /// File name of the image inside the theme folder, as the manifest names it.
    file: &'static str,
    bytes: &'static [u8],
    /// Contents of the theme's `PROVENANCE.toml`.
    provenance: &'static str,
}

/// A theme made of one file, `themes/builtin/<id>.toml`, with no artwork.
macro_rules! palette_only {
    ($id:literal) => {
        Source {
            manifest: include_str!(concat!("../../../themes/builtin/", $id, ".toml")),
            wallpaper: None,
        }
    };
}

/// A theme folder, `themes/builtin/<id>/`, holding `theme.toml`, the image
/// `$file` and `PROVENANCE.toml`.
macro_rules! with_wallpaper {
    ($id:literal, $file:literal) => {
        Source {
            manifest: include_str!(concat!("../../../themes/builtin/", $id, "/theme.toml")),
            wallpaper: Some(WallpaperSource {
                file: $file,
                bytes: include_bytes!(concat!("../../../themes/builtin/", $id, "/", $file)),
                provenance: include_str!(concat!(
                    "../../../themes/builtin/",
                    $id,
                    "/PROVENANCE.toml"
                )),
            }),
        }
    };
}

/// Every theme that ships with Lumina, embedded in the binary.
///
/// They are compiled in rather than read from disk so that they work wherever
/// the executable is installed. A test checks that this list matches
/// `themes/builtin/`, so a new theme cannot be added there and forgotten here.
const SOURCES: [Source; 4] = [
    palette_only!("argent"),
    palette_only!("nocturne"),
    with_wallpaper!("deep-galaxy", "wallpaper.jpg"),
    with_wallpaper!("sunset-lake", "wallpaper.jpg"),
];

/// The licences a built-in wallpaper may have.
///
/// Built-in artwork is resized, re-encoded and shipped inside the binary, so
/// only licences that allow that with no conditions are accepted: no
/// attribution, share-alike, non-commercial or no-derivatives terms. A
/// provenance file naming any other licence does not parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum License {
    /// Creative Commons Zero 1.0: the author waived all rights.
    #[serde(rename = "CC0-1.0")]
    Cc0,
    /// Out of copyright, or released into the public domain (for example work
    /// of a government agency that is not protected by copyright).
    #[serde(rename = "Public-Domain")]
    PublicDomain,
}

impl License {
    /// Identifier to use in an SPDX expression: the SPDX id for CC0, and a
    /// `LicenseRef` for the public domain, which SPDX has no id for.
    #[must_use]
    pub const fn spdx(self) -> &'static str {
        match self {
            Self::Cc0 => "CC0-1.0",
            Self::PublicDomain => "LicenseRef-Public-Domain",
        }
    }

    /// The licence's name as a person would write it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cc0 => "CC0 1.0",
            Self::PublicDomain => "Public domain",
        }
    }
}

/// Where a built-in wallpaper came from, as recorded in the theme's
/// `PROVENANCE.toml`. A credits screen can be built from this.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credit {
    /// Title of the work or of the file it was published as.
    pub title: String,
    /// Who made it, as its source credits them.
    pub author: String,
    /// Page the image was found on.
    pub source_url: String,
    /// The file that was downloaded, before it was resized.
    pub file_url: String,
    /// The licence, one of the few Lumina accepts.
    pub license: License,
    /// The licence as the source states it, in the source's own words.
    pub license_detail: String,
    /// Page with the text of the licence.
    pub license_url: String,
    /// Date the file was downloaded, `YYYY-MM-DD`.
    pub retrieved: String,
    /// Size of the downloaded file in pixels, for example `6000x4000`.
    pub original_size: String,
    /// What was done to the file before it was added here.
    pub changes: String,
}

/// A theme that ships with Lumina, with the artwork it draws.
///
/// Everything is embedded in the executable, so there is no folder to resolve
/// paths against: the image is held here instead.
#[derive(Debug, Clone, PartialEq)]
pub struct BuiltInTheme {
    theme: Theme,
    artwork: Option<Artwork>,
}

#[derive(Debug, Clone, PartialEq)]
struct Artwork {
    bytes: &'static [u8],
    // Boxed so that a built-in theme is no bigger than a loaded one.
    credit: Box<Credit>,
}

impl BuiltInTheme {
    fn from_source(source: &Source) -> Result<Self, ThemeError> {
        let theme = Theme::from_toml(source.manifest)?;
        let id = theme.meta.id.as_str();
        let problem = |problem| ThemeError::BuiltInAsset {
            id: id.into(),
            problem,
        };

        let artwork = match (&theme.wallpaper, &source.wallpaper) {
            (None, None) => None,
            (Some(_), None) => return Err(problem("names a wallpaper but none is embedded")),
            (None, Some(_)) => return Err(problem("embeds a wallpaper that it never uses")),
            (Some(declared), Some(embedded)) => {
                if declared.path != Path::new(embedded.file) {
                    return Err(problem(
                        "names a different wallpaper file than the one embedded",
                    ));
                }
                Some(Artwork {
                    bytes: embedded.bytes,
                    credit: toml::from_str(embedded.provenance)
                        .map(Box::new)
                        .map_err(|e| ThemeError::Provenance(Box::new(e)))?,
                })
            }
        };
        Ok(Self { theme, artwork })
    }

    /// The theme itself.
    #[must_use]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// The wallpaper file, exactly as embedded in the executable, or `None` for
    /// a theme that is only a palette.
    #[must_use]
    pub fn wallpaper_bytes(&self) -> Option<&'static [u8]> {
        self.artwork.as_ref().map(|artwork| artwork.bytes)
    }

    /// Where the wallpaper came from, or `None` if the theme has none.
    #[must_use]
    pub fn credit(&self) -> Option<&Credit> {
        self.artwork.as_ref().map(|artwork| &*artwork.credit)
    }

    /// The palette to draw the interface with: the one in the manifest, or the
    /// one extracted from the wallpaper if the theme asks for that.
    ///
    /// # Errors
    ///
    /// Returns a [`WallpaperError`] if the embedded wallpaper cannot be decoded.
    /// That is a bug in the repository, which the tests would have caught.
    pub fn effective_palette(&self) -> Result<Palette, WallpaperError> {
        let (Some(wallpaper), Some(artwork)) = (&self.theme.wallpaper, &self.artwork) else {
            return Ok(self.theme.palette.clone());
        };
        if !wallpaper.extract_palette {
            return Ok(self.theme.palette.clone());
        }
        let image = WallpaperImage::from_bytes(artwork.bytes.to_vec()).map_err(|source| {
            WallpaperError::Image {
                path: wallpaper.path.clone(),
                source,
            }
        })?;
        Ok(extract_palette(&image.pixels, wallpaper.scheme)?)
    }
}

impl BuiltInTheme {
    /// The wallpaper as pixels ready to draw. See
    /// [`LoadedTheme::backdrop`](crate::LoadedTheme::backdrop); this is the same
    /// for the embedded image.
    ///
    /// Returns `Ok(None)` for a theme with no wallpaper.
    ///
    /// # Errors
    ///
    /// Returns a [`WallpaperError`] if the embedded wallpaper cannot be decoded.
    /// That is a bug in the repository, which the tests would have caught.
    pub fn backdrop(&self, max_dimension: u32) -> Result<Option<Backdrop>, WallpaperError> {
        let (Some(wallpaper), Some(artwork)) = (&self.theme.wallpaper, &self.artwork) else {
            return Ok(None);
        };
        Backdrop::render(artwork.bytes, wallpaper, max_dimension)
            .map(Some)
            .map_err(|source| WallpaperError::Image {
                path: wallpaper.path.clone(),
                source,
            })
    }
}

/// Parses the themes that ship with Lumina, ordered by identifier.
///
/// # Errors
///
/// Returns a [`ThemeError`] if an embedded theme is invalid. That is a bug in
/// the repository, not a runtime condition: the test suite parses every one.
///
/// ```
/// let themes = lumina_theme::builtin_themes()?;
/// let ids: Vec<_> = themes.iter().map(|t| t.theme().meta.id.as_str()).collect();
/// assert!(ids.contains(&"nocturne"));
/// # Ok::<(), lumina_theme::ThemeError>(())
/// ```
pub fn builtin_themes() -> Result<Vec<BuiltInTheme>, ThemeError> {
    let mut themes = SOURCES
        .iter()
        .map(BuiltInTheme::from_source)
        .collect::<Result<Vec<_>, _>>()?;
    themes.sort_by(|a, b| a.theme.meta.id.cmp(&b.theme.meta.id));
    Ok(themes)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, fs, path::Path};

    use super::*;
    use crate::{
        MIN_TEXT_CONTRAST,
        test_util::{manifest, png},
    };

    /// Biggest wallpaper we are willing to put in the executable.
    const MAX_WALLPAPER_BYTES: usize = 400 * 1024;
    /// Biggest total of embedded wallpapers.
    const MAX_ALL_WALLPAPERS_BYTES: usize = 2 * 1024 * 1024;

    fn themes_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/builtin")
    }

    fn assert_readable(name: &str, p: &Palette) {
        let checks = [
            ("text on background", p.text_contrast()),
            ("text on surface", p.text.contrast_ratio(p.surface)),
            (
                "text on raised surface",
                p.text.contrast_ratio(p.surface_raised),
            ),
            (
                "accent text on accent",
                p.accent_text.contrast_ratio(p.accent),
            ),
            (
                "muted text on background",
                p.text_muted.contrast_ratio(p.background),
            ),
        ];
        for (what, ratio) in checks {
            assert!(ratio >= MIN_TEXT_CONTRAST, "{name}: {what} is {ratio:.2}");
        }
    }

    #[test]
    fn every_built_in_theme_parses_and_ids_are_unique() {
        let themes = builtin_themes().unwrap();
        let ids: Vec<_> = themes.iter().map(|t| t.theme().meta.id.as_str()).collect();
        let unique: BTreeSet<_> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "duplicate built-in theme id");
        assert_eq!(
            ids,
            unique.into_iter().collect::<Vec<_>>(),
            "themes should be sorted by id"
        );
    }

    #[test]
    fn registry_matches_what_is_in_themes_builtin() {
        // A palette-only theme is `<id>.toml`; one with artwork is a folder
        // `<id>/`. Either way the name is the id.
        let on_disk: BTreeSet<String> = fs::read_dir(themes_dir())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_dir() || path.extension().is_some_and(|ext| ext == "toml"))
            .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        let registered: BTreeSet<String> = builtin_themes()
            .unwrap()
            .iter()
            .map(|t| t.theme().meta.id.as_str().to_owned())
            .collect();
        assert_eq!(
            registered, on_disk,
            "themes/builtin/ and builtin::SOURCES are out of sync"
        );
    }

    #[test]
    fn a_theme_folder_holds_exactly_what_the_theme_uses() {
        let mut folders = 0;
        for built_in in builtin_themes().unwrap() {
            let id = built_in.theme().meta.id.as_str();
            let folder = themes_dir().join(id);
            if !folder.is_dir() {
                assert!(built_in.credit().is_none(), "{id}");
                continue;
            }
            folders += 1;
            let wallpaper = built_in.theme().wallpaper.as_ref().expect(id);
            let found: BTreeSet<String> = fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            let expected: BTreeSet<String> = [
                "theme.toml".to_owned(),
                "PROVENANCE.toml".to_owned(),
                wallpaper.path.to_string_lossy().into_owned(),
            ]
            .into();
            assert_eq!(found, expected, "{id}: stray or missing files");
            // The embedded image is the file on disk, not a stale copy.
            assert_eq!(
                built_in.wallpaper_bytes().unwrap(),
                fs::read(folder.join(&wallpaper.path)).unwrap(),
                "{id}"
            );
        }
        assert!(folders > 0, "no built-in theme has a wallpaper");
    }

    #[test]
    fn embedded_wallpapers_decode_and_stay_small() {
        let mut total = 0;
        for built_in in builtin_themes().unwrap() {
            let (Some(bytes), Some(wallpaper)) =
                (built_in.wallpaper_bytes(), &built_in.theme().wallpaper)
            else {
                continue;
            };
            let id = built_in.theme().meta.id.as_str();
            total += bytes.len();
            assert!(
                bytes.len() <= MAX_WALLPAPER_BYTES,
                "{id}: {} KiB is too big to embed",
                bytes.len() / 1024
            );
            let image = WallpaperImage::from_bytes(bytes.to_vec())
                .unwrap_or_else(|e| panic!("{id}: wallpaper does not decode: {e}"));
            assert!(!image.pixels.is_empty(), "{id}");
            assert!(
                wallpaper.extract_palette,
                "{id}: a wallpaper theme should take its palette from the image"
            );
        }
        assert!(
            total <= MAX_ALL_WALLPAPERS_BYTES,
            "{} KiB in total",
            total / 1024
        );
    }

    #[test]
    fn every_wallpaper_says_where_it_came_from() {
        for built_in in builtin_themes().unwrap() {
            let Some(credit) = built_in.credit() else {
                continue;
            };
            let id = built_in.theme().meta.id.as_str();
            for (field, value) in [
                ("title", &credit.title),
                ("author", &credit.author),
                ("license_detail", &credit.license_detail),
                ("original_size", &credit.original_size),
                ("changes", &credit.changes),
            ] {
                assert!(!value.trim().is_empty(), "{id}: {field} is empty");
            }
            for (field, url) in [
                ("source_url", &credit.source_url),
                ("file_url", &credit.file_url),
                ("license_url", &credit.license_url),
            ] {
                assert!(url.starts_with("https://"), "{id}: {field} is `{url}`");
            }
            // `YYYY-MM-DD`.
            let date = credit.retrieved.as_bytes();
            assert!(
                date.len() == 10
                    && date.iter().enumerate().all(|(i, b)| if i == 4 || i == 7 {
                        *b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }),
                "{id}: retrieved is `{}`",
                credit.retrieved
            );
            // The theme's own licence field must cover its artwork.
            let declared = built_in.theme().meta.license.as_deref().unwrap_or_default();
            assert!(
                declared.contains(credit.license.spdx()),
                "{id}: license `{declared}` does not mention {}",
                credit.license.spdx()
            );
        }
    }

    #[test]
    fn wallpaper_themes_make_a_backdrop_and_palette_only_ones_do_not() {
        let mut with = 0;
        for built_in in builtin_themes().unwrap() {
            let id = built_in.theme().meta.id.as_str();
            let backdrop = built_in.backdrop(640).unwrap();
            if built_in.wallpaper_bytes().is_some() {
                with += 1;
                let backdrop = backdrop.unwrap_or_else(|| panic!("{id}: no backdrop"));
                assert!(backdrop.width.max(backdrop.height) <= 640, "{id}");
                assert_eq!(
                    backdrop.rgba.len(),
                    backdrop.width as usize * backdrop.height as usize * 4,
                    "{id}"
                );
            } else {
                assert!(backdrop.is_none(), "{id}");
            }
        }
        assert!(with > 0);
    }

    #[test]
    fn built_in_themes_meet_contrast_guidelines() {
        for built_in in builtin_themes().unwrap() {
            let name = &built_in.theme().meta.name;
            // The manifest palette is what is used if the image fails to load.
            assert_readable(name, &built_in.theme().palette);
            assert_readable(name, &built_in.effective_palette().unwrap());
        }
    }

    // How a theme and its artwork are put together. These use made-up data so
    // that they keep working whatever ships.

    const PROVENANCE: &str = r#"
title = "File:Test.png"
author = "Someone"
source_url = "https://example.org/file"
file_url = "https://example.org/file.png"
license = "CC0-1.0"
license_detail = "Creative Commons Zero, Public Domain Dedication"
license_url = "https://creativecommons.org/publicdomain/zero/1.0/"
retrieved = "2026-01-02"
original_size = "100x100"
changes = "none"
"#;

    const WALLPAPER_TABLE: &str =
        "[wallpaper]\npath = \"bg.png\"\nextract_palette = true\nscheme = \"dark\"\n";

    fn leak<T: ?Sized>(value: Box<T>) -> &'static T {
        Box::leak(value)
    }

    fn source(manifest_extra: &str, wallpaper: Option<(&'static str, &str)>) -> Source {
        Source {
            manifest: leak(manifest("made-up", manifest_extra).into_boxed_str()),
            wallpaper: wallpaper.map(|(file, provenance)| WallpaperSource {
                file,
                bytes: leak(png(32, 32, [20, 60, 220, 255]).into_boxed_slice()),
                provenance: leak(provenance.to_owned().into_boxed_str()),
            }),
        }
    }

    fn problem(source: &Source) -> String {
        BuiltInTheme::from_source(source).unwrap_err().to_string()
    }

    #[test]
    fn a_theme_with_artwork_exposes_it_and_extracts_its_palette() {
        let built_in =
            BuiltInTheme::from_source(&source(WALLPAPER_TABLE, Some(("bg.png", PROVENANCE))))
                .unwrap();

        assert!(built_in.wallpaper_bytes().is_some());
        let credit = built_in.credit().unwrap();
        assert_eq!(credit.license, License::Cc0);
        assert_eq!(credit.author, "Someone");

        let palette = built_in.effective_palette().unwrap();
        assert_ne!(
            palette,
            built_in.theme().palette,
            "should come from the image"
        );
        assert!(
            palette.accent.b > palette.accent.r,
            "{} is not bluish",
            palette.accent
        );
    }

    #[test]
    fn extraction_is_off_unless_the_theme_asks_for_it() {
        let built_in = BuiltInTheme::from_source(&source(
            "[wallpaper]\npath = \"bg.png\"\n",
            Some(("bg.png", PROVENANCE)),
        ))
        .unwrap();
        assert_eq!(
            built_in.effective_palette().unwrap(),
            built_in.theme().palette
        );
    }

    #[test]
    fn a_palette_only_theme_has_no_artwork() {
        let built_in = BuiltInTheme::from_source(&source("", None)).unwrap();
        assert!(built_in.wallpaper_bytes().is_none());
        assert!(built_in.credit().is_none());
        assert_eq!(
            built_in.effective_palette().unwrap(),
            built_in.theme().palette
        );
    }

    #[test]
    fn a_theme_and_its_artwork_must_agree() {
        let missing = problem(&source(WALLPAPER_TABLE, None));
        assert!(missing.contains("none is embedded"), "{missing}");

        let unused = problem(&source("", Some(("bg.png", PROVENANCE))));
        assert!(unused.contains("never uses"), "{unused}");

        let renamed = problem(&source(WALLPAPER_TABLE, Some(("other.png", PROVENANCE))));
        assert!(renamed.contains("different wallpaper file"), "{renamed}");
        assert!(renamed.contains("made-up"), "{renamed}");
    }

    #[test]
    fn provenance_must_be_complete_and_use_an_accepted_licence() {
        let attempt =
            |provenance: &str| problem(&source(WALLPAPER_TABLE, Some(("bg.png", provenance))));

        // Licences that need attribution, share-alike or forbid commercial use.
        for licence in [
            "CC-BY-4.0",
            "CC-BY-SA-4.0",
            "CC-BY-NC-4.0",
            "All-Rights-Reserved",
            "",
        ] {
            let provenance = PROVENANCE.replace("CC0-1.0", licence);
            let message = attempt(&provenance);
            assert!(message.contains("provenance"), "{licence}: {message}");
        }
        // A missing field, and a field nobody asked for.
        let without_author = PROVENANCE.replace("author = \"Someone\"\n", "");
        assert!(attempt(&without_author).contains("author"));
        let extra = format!("{PROVENANCE}notes = \"hello\"\n");
        assert!(attempt(&extra).contains("notes"));
        assert!(attempt("this is not toml").contains("provenance"));

        // The other accepted licence works.
        let public_domain = PROVENANCE.replace("CC0-1.0", "Public-Domain");
        let built_in =
            BuiltInTheme::from_source(&source(WALLPAPER_TABLE, Some(("bg.png", &public_domain))))
                .unwrap();
        assert_eq!(built_in.credit().unwrap().license, License::PublicDomain);
    }

    #[test]
    fn an_unreadable_embedded_image_is_an_error_not_a_panic() {
        let mut broken = source(WALLPAPER_TABLE, Some(("bg.png", PROVENANCE)));
        broken.wallpaper.as_mut().unwrap().bytes = b"not an image";
        let built_in = BuiltInTheme::from_source(&broken).unwrap();
        let error = built_in.effective_palette().unwrap_err();
        assert!(matches!(error, WallpaperError::Image { .. }), "{error:?}");
        assert!(error.to_string().contains("bg.png"), "{error}");
    }
}
