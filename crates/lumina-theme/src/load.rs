//! Loading themes from folders on disk.
//!
//! Theme folders come from third parties, so everything here treats them as
//! untrusted: the manifest is size-limited, parsed strictly, and the wallpaper
//! it names is only ever resolved to a file that really lives inside the
//! theme folder (symbolic links included).

use std::{
    collections::HashMap,
    fs, io,
    io::Read,
    path::{Path, PathBuf},
};

use lumina_core::{ExtensionId, is_safe_relative_path};

use crate::{
    Backdrop, Palette, Theme, ThemeError, WallpaperError, WallpaperImage, extract_palette,
};

/// Name of the manifest inside a theme folder.
pub const THEME_FILE_NAME: &str = "theme.toml";

/// Largest `theme.toml` accepted, in bytes. Real themes are around 1 KiB; the
/// limit stops a hostile folder from making the loader read a huge file.
pub const MAX_THEME_FILE_BYTES: u64 = 64 * 1024;

/// Everything that can go wrong while loading a theme from disk.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// A file or folder could not be read.
    #[error("cannot read `{}`: {source}", path.display())]
    Io {
        /// The file or folder involved.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: io::Error,
    },

    /// A path that must be a regular file is something else (a folder, a
    /// device, a pipe).
    #[error("`{}` is not a regular file", .0.display())]
    NotAFile(PathBuf),

    /// The manifest is bigger than [`MAX_THEME_FILE_BYTES`].
    #[error("`{}` is larger than {MAX_THEME_FILE_BYTES} bytes", .0.display())]
    TooLarge(PathBuf),

    /// The manifest was read but is not a valid theme.
    #[error("invalid theme `{}`: {source}", path.display())]
    Invalid {
        /// The manifest.
        path: PathBuf,
        /// What is wrong with it.
        #[source]
        source: ThemeError,
    },

    /// Two theme folders declare the same identifier.
    #[error(
        "theme id `{id}` in `{}` is already used by `{}`",
        folder.display(),
        first.display()
    )]
    DuplicateId {
        /// The identifier declared twice.
        id: ExtensionId,
        /// The folder that was ignored.
        folder: PathBuf,
        /// The folder that was kept.
        first: PathBuf,
    },

    /// A user theme has the same id as a built-in theme. Identifiers are the
    /// keys of the user's settings, so a built-in id can never be taken over.
    #[error("theme id `{id}` in `{}` is already used by a built-in theme", folder.display())]
    ShadowsBuiltIn {
        /// The identifier.
        id: ExtensionId,
        /// The folder that was ignored.
        folder: PathBuf,
    },

    /// A file of the theme (the manifest or the wallpaper) resolves to a place
    /// outside the theme folder, for example through a symbolic link.
    #[error("`{}` is outside the theme folder", .0.display())]
    OutsideThemeFolder(PathBuf),
}

impl LoadError {
    fn io(path: &Path, source: io::Error) -> Self {
        Self::Io {
            path: path.to_owned(),
            source,
        }
    }
}

/// A theme together with the folder it was loaded from.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedTheme {
    /// The validated theme.
    pub theme: Theme,
    /// The theme folder; relative paths in the theme are resolved against it.
    pub dir: PathBuf,
}

impl LoadedTheme {
    /// Loads and validates `<dir>/theme.toml`.
    ///
    /// # Errors
    ///
    /// Returns a [`LoadError`] if the manifest cannot be read, is not a
    /// regular file, is larger than [`MAX_THEME_FILE_BYTES`], or is not a valid
    /// theme.
    pub fn load(dir: &Path) -> Result<Self, LoadError> {
        let path = dir.join(THEME_FILE_NAME);
        // A manifest that is a link to some file elsewhere would let a hostile
        // folder get that file quoted back in a parse error.
        let resolved = resolve_inside(dir, &path)?;
        let source = read_manifest(&resolved, &path)?;
        let theme = Theme::from_toml(&source).map_err(|source| LoadError::Invalid {
            path: path.clone(),
            source,
        })?;
        Ok(Self {
            theme,
            dir: dir.to_owned(),
        })
    }

    /// Resolves the wallpaper to a file that exists inside the theme folder.
    ///
    /// Returns `Ok(None)` if the theme has no wallpaper. Otherwise the path is
    /// re-checked with [`is_safe_relative_path`], joined to the theme folder,
    /// and resolved through the filesystem. The result is the canonical path
    /// of a regular file, and is guaranteed to be inside the folder: a
    /// symbolic link that points elsewhere is rejected.
    ///
    /// The check is made at the time of the call. Open the returned path
    /// promptly, and do not treat it as safe to hand to anything that outlives
    /// the theme folder being left unchanged.
    ///
    /// # Errors
    ///
    /// Returns a [`LoadError`] if the path is unsafe, the file does not exist
    /// or is not a regular file, or it resolves outside the theme folder.
    pub fn wallpaper_file(&self) -> Result<Option<PathBuf>, LoadError> {
        let Some(wallpaper) = &self.theme.wallpaper else {
            return Ok(None);
        };
        // `theme` is a public field, so it may have been edited since it was
        // validated. Never trust a path without checking it right here.
        if !is_safe_relative_path(&wallpaper.path) {
            return Err(LoadError::Invalid {
                path: self.dir.join(THEME_FILE_NAME),
                source: ThemeError::UnsafeWallpaperPath(wallpaper.path.display().to_string()),
            });
        }

        let resolved = resolve_inside(&self.dir, &self.dir.join(&wallpaper.path))?;
        let metadata = fs::metadata(&resolved).map_err(|e| LoadError::io(&resolved, e))?;
        if !metadata.is_file() {
            return Err(LoadError::NotAFile(resolved));
        }
        Ok(Some(resolved))
    }
}

impl LoadedTheme {
    /// The palette to draw the interface with.
    ///
    /// That is `[palette]` from the manifest, unless the wallpaper asks for
    /// `extract_palette = true`: then the wallpaper is read (see
    /// [`wallpaper_file`](Self::wallpaper_file) and [`WallpaperImage`]) and a
    /// palette is derived from it with [`extract_palette`], for the theme's
    /// `scheme`.
    ///
    /// When the wallpaper cannot be used this is an error rather than a silent
    /// fallback, so the application can tell the user why their wallpaper had
    /// no effect; it can then fall back to `self.theme.palette` itself.
    ///
    /// # Errors
    ///
    /// Returns a [`WallpaperError`] if `extract_palette` is on and the
    /// wallpaper is missing, outside the theme folder, too large, not a usable
    /// image, or fully transparent.
    pub fn effective_palette(&self) -> Result<Palette, WallpaperError> {
        let Some(wallpaper) = self.theme.wallpaper.as_ref().filter(|w| w.extract_palette) else {
            return Ok(self.theme.palette.clone());
        };
        let Some(file) = self.wallpaper_file()? else {
            return Ok(self.theme.palette.clone());
        };
        let image = WallpaperImage::read(&file)?;
        Ok(extract_palette(&image.pixels, wallpaper.scheme)?)
    }

    /// The wallpaper as pixels ready to draw: blurred and dimmed as the theme
    /// asks, and no bigger than `max_dimension` on its longer side. See
    /// [`Backdrop::render`].
    ///
    /// Returns `Ok(None)` if the theme has no wallpaper. This reads the file and
    /// does real work, so call it off the interface thread and keep the result.
    ///
    /// # Errors
    ///
    /// Returns a [`WallpaperError`] if the wallpaper is missing, outside the
    /// theme folder, too large or not a usable image.
    pub fn backdrop(&self, max_dimension: u32) -> Result<Option<Backdrop>, WallpaperError> {
        let Some(wallpaper) = self.theme.wallpaper.as_ref() else {
            return Ok(None);
        };
        let Some(file) = self.wallpaper_file()? else {
            return Ok(None);
        };
        let image = WallpaperImage::read(&file)?;
        Backdrop::render(&image.bytes, wallpaper, max_dimension)
            .map(Some)
            .map_err(|source| WallpaperError::Image { path: file, source })
    }
}

/// Resolves `file` through the filesystem (following symbolic links) and
/// returns its canonical path, provided it lies inside `dir`.
///
/// This is the single place that decides whether a file named by a theme
/// really belongs to it. The check is made when called; see
/// [`LoadedTheme::wallpaper_file`] for what that does and does not guarantee.
fn resolve_inside(dir: &Path, file: &Path) -> Result<PathBuf, LoadError> {
    let resolved = fs::canonicalize(file).map_err(|e| LoadError::io(file, e))?;
    let root = fs::canonicalize(dir).map_err(|e| LoadError::io(dir, e))?;
    if resolved.starts_with(&root) {
        Ok(resolved)
    } else {
        Err(LoadError::OutsideThemeFolder(file.to_owned()))
    }
}

/// Reads a manifest, refusing anything that is not a small regular file.
/// `shown` is the path to name in errors (`path` may be an ugly canonical one).
fn read_manifest(path: &Path, shown: &Path) -> Result<String, LoadError> {
    let metadata = fs::metadata(path).map_err(|e| LoadError::io(shown, e))?;
    if !metadata.is_file() {
        return Err(LoadError::NotAFile(shown.to_owned()));
    }
    // Do not trust the size above: the file may grow before it is read, so the
    // read itself is bounded too, by one byte more than allowed.
    let file = fs::File::open(path).map_err(|e| LoadError::io(shown, e))?;
    let mut text = String::new();
    file.take(MAX_THEME_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| LoadError::io(shown, e))?;
    if u64::try_from(text.len()).map_or(true, |len| len > MAX_THEME_FILE_BYTES) {
        return Err(LoadError::TooLarge(shown.to_owned()));
    }
    Ok(text)
}

/// The result of scanning a folder of themes.
///
/// One broken theme must not stop the others from loading, nor the application
/// from starting, so problems are collected here instead of aborting the scan.
#[derive(Debug, Default)]
pub struct ThemeScan {
    /// Themes that loaded, ordered by folder name.
    pub themes: Vec<LoadedTheme>,
    /// Folders that were skipped, and why. Show these to the user.
    pub errors: Vec<LoadError>,
}

/// Loads every theme folder directly inside `root`.
///
/// Each sub-folder is expected to hold a `theme.toml` (see
/// `docs/THEMES.md`). Ordinary files, and folders whose name starts with `.`,
/// are ignored. Symbolic links to folders are followed, so a user can link a
/// theme they keep elsewhere. A folder with no `theme.toml` is reported as an
/// error rather than silently skipped, since it is probably a mistake.
///
/// A `root` that does not exist is not an error: it simply holds no themes,
/// which is the normal state on first run. If two folders declare the same
/// theme id, the first one (by folder name) is kept and the other is reported
/// as [`LoadError::DuplicateId`].
///
/// This does not know about built-in themes (see [`crate::builtin_themes`]);
/// merging the two and deciding which wins is up to the caller.
#[must_use]
pub fn scan_themes(root: &Path) -> ThemeScan {
    let mut scan = ThemeScan::default();

    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        // Checking `exists` as well keeps this the same on every platform: some
        // report "not found" when `root` is a file rather than a folder.
        Err(e) if e.kind() == io::ErrorKind::NotFound && !root.exists() => return scan,
        Err(e) => {
            scan.errors.push(LoadError::io(root, e));
            return scan;
        }
    };

    let mut folders = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let hidden = entry.file_name().to_string_lossy().starts_with('.');
                let path = entry.path();
                if !hidden && path.is_dir() {
                    folders.push(path);
                }
            }
            Err(e) => scan.errors.push(LoadError::io(root, e)),
        }
    }
    // `read_dir` order is arbitrary; sort so results do not depend on it.
    folders.sort();

    let mut first_seen: HashMap<ExtensionId, PathBuf> = HashMap::new();
    for folder in folders {
        match LoadedTheme::load(&folder) {
            Ok(loaded) => {
                let id = loaded.theme.meta.id.clone();
                if let Some(first) = first_seen.get(&id) {
                    scan.errors.push(LoadError::DuplicateId {
                        id,
                        folder,
                        first: first.clone(),
                    });
                } else {
                    first_seen.insert(id, folder);
                    scan.themes.push(loaded);
                }
            }
            Err(e) => scan.errors.push(e),
        }
    }
    scan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{TempDir, manifest, png};

    #[test]
    fn loads_a_theme_folder() {
        let tmp = TempDir::new();
        tmp.write("midnight/theme.toml", manifest("midnight", ""));
        let loaded = LoadedTheme::load(&tmp.path().join("midnight")).unwrap();
        assert_eq!(loaded.theme.meta.id.as_str(), "midnight");
        assert_eq!(loaded.dir, tmp.path().join("midnight"));
        assert_eq!(loaded.wallpaper_file().unwrap(), None);
    }

    #[test]
    fn reports_a_folder_without_a_manifest() {
        let tmp = TempDir::new();
        fs::create_dir(tmp.path().join("empty")).unwrap();
        let err = LoadedTheme::load(&tmp.path().join("empty")).unwrap_err();
        assert!(
            matches!(&err, LoadError::Io { source, .. } if source.kind() == io::ErrorKind::NotFound),
            "{err}"
        );
    }

    #[test]
    fn reports_an_invalid_manifest_with_its_path() {
        let tmp = TempDir::new();
        tmp.write(
            "bad/theme.toml",
            manifest("bad", "\n[effects]\nglas = true\n"),
        );
        let err = LoadedTheme::load(&tmp.path().join("bad")).unwrap_err();
        assert!(matches!(err, LoadError::Invalid { .. }), "{err}");
        assert!(err.to_string().contains("theme.toml"), "{err}");
    }

    #[test]
    fn rejects_a_manifest_that_is_a_directory() {
        let tmp = TempDir::new();
        fs::create_dir_all(tmp.path().join("odd/theme.toml")).unwrap();
        let err = LoadedTheme::load(&tmp.path().join("odd")).unwrap_err();
        assert!(matches!(err, LoadError::NotAFile(_)), "{err}");
    }

    #[test]
    fn rejects_an_oversized_manifest_without_parsing_it() {
        let tmp = TempDir::new();
        let padding = "#".repeat(usize::try_from(MAX_THEME_FILE_BYTES).unwrap());
        tmp.write("big/theme.toml", manifest("big", &padding));
        let err = LoadedTheme::load(&tmp.path().join("big")).unwrap_err();
        assert!(matches!(err, LoadError::TooLarge(_)), "{err}");
    }

    #[test]
    fn accepts_a_manifest_exactly_at_the_size_limit() {
        let tmp = TempDir::new();
        let base = manifest("limit", "");
        let padding = "#".repeat(usize::try_from(MAX_THEME_FILE_BYTES).unwrap() - base.len());
        tmp.write("limit/theme.toml", format!("{base}{padding}"));
        assert!(LoadedTheme::load(&tmp.path().join("limit")).is_ok());
    }

    #[test]
    fn rejects_a_manifest_that_is_not_utf8() {
        let tmp = TempDir::new();
        tmp.write("bin/theme.toml", [0xff, 0xfe, 0x00, 0x80]);
        let err = LoadedTheme::load(&tmp.path().join("bin")).unwrap_err();
        assert!(matches!(err, LoadError::Io { .. }), "{err}");
    }

    #[test]
    fn scan_of_a_missing_folder_is_empty_not_an_error() {
        let tmp = TempDir::new();
        let scan = scan_themes(&tmp.path().join("does-not-exist"));
        assert_eq!(scan.themes, []);
        assert!(scan.errors.is_empty());
    }

    #[test]
    fn scan_loads_good_themes_and_reports_bad_ones() {
        let tmp = TempDir::new();
        tmp.write("b-second/theme.toml", manifest("second-theme", ""));
        tmp.write("a-first/theme.toml", manifest("first-theme", ""));
        tmp.write("broken/theme.toml", "this is not toml");
        fs::create_dir(tmp.path().join("no-manifest")).unwrap();
        tmp.write("loose-file.toml", manifest("loose", ""));
        tmp.write(".hidden/theme.toml", manifest("hidden-theme", ""));

        let scan = scan_themes(tmp.path());

        let ids: Vec<_> = scan
            .themes
            .iter()
            .map(|t| t.theme.meta.id.as_str())
            .collect();
        assert_eq!(
            ids,
            ["first-theme", "second-theme"],
            "sorted by folder name"
        );
        assert_eq!(scan.errors.len(), 2, "{:?}", scan.errors);
        assert!(
            scan.errors
                .iter()
                .any(|e| matches!(e, LoadError::Invalid { .. }))
        );
        assert!(
            scan.errors
                .iter()
                .any(|e| matches!(e, LoadError::Io { .. }))
        );
    }

    #[test]
    fn scan_keeps_the_first_of_two_themes_with_the_same_id() {
        let tmp = TempDir::new();
        tmp.write("one/theme.toml", manifest("same-id", ""));
        tmp.write("two/theme.toml", manifest("same-id", ""));

        let scan = scan_themes(tmp.path());

        assert_eq!(scan.themes.len(), 1);
        assert_eq!(scan.themes[0].dir, tmp.path().join("one"));
        assert!(matches!(
            scan.errors.as_slice(),
            [LoadError::DuplicateId { folder, first, .. }]
                if folder == &tmp.path().join("two") && first == &tmp.path().join("one")
        ));
    }

    #[test]
    fn scan_of_a_file_reports_an_error() {
        let tmp = TempDir::new();
        let file = tmp.write("not-a-folder", "x");
        let scan = scan_themes(&file);
        assert_eq!(scan.themes, []);
        assert!(matches!(scan.errors.as_slice(), [LoadError::Io { .. }]));
    }

    #[test]
    fn resolves_a_wallpaper_inside_the_theme_folder() {
        let tmp = TempDir::new();
        tmp.write(
            "pretty/theme.toml",
            manifest("pretty", "\n[wallpaper]\npath = \"art/bg.png\"\n"),
        );
        tmp.write("pretty/art/bg.png", "not really a png");

        let loaded = LoadedTheme::load(&tmp.path().join("pretty")).unwrap();
        let resolved = loaded.wallpaper_file().unwrap().unwrap();
        assert!(resolved.is_absolute());
        assert!(resolved.ends_with("bg.png"));
        assert!(resolved.starts_with(fs::canonicalize(tmp.path()).unwrap()));
    }

    #[test]
    fn a_missing_wallpaper_is_an_error() {
        let tmp = TempDir::new();
        tmp.write(
            "gone/theme.toml",
            manifest("gone", "\n[wallpaper]\npath = \"bg.png\"\n"),
        );
        let loaded = LoadedTheme::load(&tmp.path().join("gone")).unwrap();
        assert!(matches!(
            loaded.wallpaper_file(),
            Err(LoadError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound
        ));
    }

    #[test]
    fn a_wallpaper_that_is_a_folder_is_an_error() {
        let tmp = TempDir::new();
        tmp.write(
            "dir/theme.toml",
            manifest("dir-wallpaper", "\n[wallpaper]\npath = \"bg\"\n"),
        );
        fs::create_dir(tmp.path().join("dir/bg")).unwrap();
        let loaded = LoadedTheme::load(&tmp.path().join("dir")).unwrap();
        assert!(matches!(
            loaded.wallpaper_file(),
            Err(LoadError::NotAFile(_))
        ));
    }

    #[test]
    fn wallpaper_paths_are_rechecked_even_after_loading() {
        let tmp = TempDir::new();
        tmp.write(
            "sneaky/theme.toml",
            manifest("sneaky", "\n[wallpaper]\npath = \"bg.png\"\n"),
        );
        tmp.write("secret.png", "outside the theme folder");
        let mut loaded = LoadedTheme::load(&tmp.path().join("sneaky")).unwrap();

        // `theme` is public, so nothing stops a caller from editing it.
        loaded.theme.wallpaper.as_mut().unwrap().path = PathBuf::from("../secret.png");
        assert!(matches!(
            loaded.wallpaper_file(),
            Err(LoadError::Invalid {
                source: ThemeError::UnsafeWallpaperPath(_),
                ..
            })
        ));
    }

    fn themed(tmp: &TempDir, wallpaper: &str) -> LoadedTheme {
        tmp.write("t/theme.toml", manifest("wall-theme", wallpaper));
        LoadedTheme::load(&tmp.path().join("t")).unwrap()
    }

    #[test]
    fn the_palette_comes_from_the_manifest_unless_extraction_is_requested() {
        let tmp = TempDir::new();
        let plain = themed(&tmp, "");
        assert_eq!(plain.effective_palette().unwrap(), plain.theme.palette);

        // A wallpaper that is not used for the palette is not even opened.
        let off = themed(&tmp, "\n[wallpaper]\npath = \"missing.png\"\n");
        assert_eq!(off.effective_palette().unwrap(), off.theme.palette);
    }

    #[test]
    fn a_backdrop_is_made_from_the_wallpaper() {
        let tmp = TempDir::new();
        tmp.write("t/bg.png", png(64, 32, [200, 100, 50, 255]));
        let loaded = themed(&tmp, "\n[wallpaper]\npath = \"bg.png\"\ndim = 0.5\n");

        let backdrop = loaded.backdrop(32).unwrap().unwrap();

        assert_eq!((backdrop.width, backdrop.height), (32, 16));
        assert_eq!(&backdrop.rgba[..4], &[100, 50, 25, 255], "dimmed by half");
    }

    #[test]
    fn no_wallpaper_means_no_backdrop_and_a_bad_one_is_an_error() {
        let tmp = TempDir::new();
        assert!(themed(&tmp, "").backdrop(100).unwrap().is_none());

        tmp.write("u/bad.png", "not an image");
        let broken = LoadedTheme::load(&tmp.path().join("u"));
        // No theme.toml there yet: the folder is not a theme.
        assert!(broken.is_err());
        tmp.write(
            "u/theme.toml",
            manifest("user-theme", "\n[wallpaper]\npath = \"bad.png\"\n"),
        );
        let broken = LoadedTheme::load(&tmp.path().join("u")).unwrap();
        assert!(matches!(
            broken.backdrop(100),
            Err(WallpaperError::Image { .. })
        ));

        let missing = themed(&tmp, "\n[wallpaper]\npath = \"missing.png\"\n");
        assert!(missing.backdrop(100).is_err());
    }

    #[test]
    fn the_palette_can_be_extracted_from_the_wallpaper() {
        let tmp = TempDir::new();
        tmp.write("t/bg.png", png(32, 32, [20, 60, 220, 255]));
        let loaded = themed(
            &tmp,
            "\n[wallpaper]\npath = \"bg.png\"\nextract_palette = true\nscheme = \"dark\"\n",
        );

        let palette = loaded.effective_palette().unwrap();

        assert_ne!(
            palette, loaded.theme.palette,
            "should not be the manifest's"
        );
        assert!(palette.text_contrast() >= crate::MIN_TEXT_CONTRAST);
        assert!(
            palette.background.relative_luminance() < 0.05,
            "dark scheme"
        );
        assert!(
            palette.accent.b > palette.accent.r,
            "{} is not bluish",
            palette.accent
        );
    }

    #[test]
    fn the_scheme_in_the_manifest_is_honoured() {
        let tmp = TempDir::new();
        tmp.write("t/bg.png", png(16, 16, [20, 60, 220, 255]));
        let light = themed(
            &tmp,
            "\n[wallpaper]\npath = \"bg.png\"\nextract_palette = true\nscheme = \"light\"\n",
        );
        assert!(
            light
                .effective_palette()
                .unwrap()
                .background
                .relative_luminance()
                > 0.8
        );

        // Without `scheme` it is `auto`, which makes a dark UI for a dark image.
        let auto = themed(
            &tmp,
            "\n[wallpaper]\npath = \"bg.png\"\nextract_palette = true\n",
        );
        assert_eq!(
            auto.theme.wallpaper.as_ref().unwrap().scheme,
            crate::Scheme::Auto
        );
        assert!(
            auto.effective_palette()
                .unwrap()
                .background
                .relative_luminance()
                < 0.05
        );
    }

    #[test]
    fn rejects_an_unknown_scheme() {
        let source = manifest(
            "bad-scheme",
            "\n[wallpaper]\npath = \"bg.png\"\nscheme = \"sepia\"\n",
        );
        assert!(matches!(
            Theme::from_toml(&source),
            Err(ThemeError::Parse(_))
        ));
    }

    #[test]
    fn extraction_fails_loudly_when_the_wallpaper_is_unusable() {
        let on = "\n[wallpaper]\npath = \"bg.png\"\nextract_palette = true\n";

        let tmp = TempDir::new();
        let missing = themed(&tmp, on);
        assert!(matches!(
            missing.effective_palette(),
            Err(WallpaperError::Theme(LoadError::Io { .. }))
        ));

        tmp.write("t/bg.png", "not an image");
        assert!(matches!(
            missing.effective_palette(),
            Err(WallpaperError::Image { .. })
        ));

        tmp.write("t/bg.png", png(8, 8, [255, 0, 0, 0]));
        assert!(matches!(
            missing.effective_palette(),
            Err(WallpaperError::Extract(
                crate::ExtractError::NoVisiblePixels
            ))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn extraction_never_reads_a_wallpaper_outside_the_theme_folder() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new();
        let outside = tmp.write("outside.png", png(8, 8, [255, 0, 0, 255]));
        let loaded = themed(
            &tmp,
            "\n[wallpaper]\npath = \"bg.png\"\nextract_palette = true\n",
        );
        symlink(&outside, tmp.path().join("t/bg.png")).unwrap();
        assert!(matches!(
            loaded.effective_palette(),
            Err(WallpaperError::Theme(LoadError::OutsideThemeFolder(_)))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_wallpaper_symlink_pointing_outside_the_folder_is_rejected() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new();
        let secret = tmp.write("secret.txt", "private");
        tmp.write(
            "evil/theme.toml",
            manifest("evil", "\n[wallpaper]\npath = \"bg.png\"\n"),
        );
        symlink(&secret, tmp.path().join("evil/bg.png")).unwrap();

        let loaded = LoadedTheme::load(&tmp.path().join("evil")).unwrap();
        assert!(matches!(
            loaded.wallpaper_file(),
            Err(LoadError::OutsideThemeFolder(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_manifest_symlink_pointing_outside_the_folder_is_rejected() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new();
        // Not a theme at all: the point is that it must never even be read,
        // since a parse error would quote its contents.
        let secret = tmp.write("secret.txt", "TOP-SECRET-VALUE = oops oops");
        fs::create_dir(tmp.path().join("evil")).unwrap();
        symlink(&secret, tmp.path().join("evil/theme.toml")).unwrap();

        let err = LoadedTheme::load(&tmp.path().join("evil")).unwrap_err();
        assert!(matches!(err, LoadError::OutsideThemeFolder(_)), "{err}");
        assert!(!err.to_string().contains("TOP-SECRET"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_manifest_symlink_inside_the_folder_is_fine() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new();
        tmp.write("ok/real/theme.toml", manifest("linked-manifest", ""));
        symlink("real/theme.toml", tmp.path().join("ok/theme.toml")).unwrap();
        assert!(LoadedTheme::load(&tmp.path().join("ok")).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_wallpaper_symlink_inside_the_folder_is_fine() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new();
        tmp.write(
            "ok/theme.toml",
            manifest("ok-link", "\n[wallpaper]\npath = \"bg.png\"\n"),
        );
        tmp.write("ok/art/real.png", "image");
        symlink("art/real.png", tmp.path().join("ok/bg.png")).unwrap();

        let loaded = LoadedTheme::load(&tmp.path().join("ok")).unwrap();
        let resolved = loaded.wallpaper_file().unwrap().unwrap();
        assert!(resolved.ends_with("real.png"));
    }

    #[cfg(unix)]
    #[test]
    fn scan_follows_a_symlinked_theme_folder() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new();
        tmp.write("elsewhere/linked/theme.toml", manifest("linked-theme", ""));
        fs::create_dir(tmp.path().join("themes")).unwrap();
        symlink(
            tmp.path().join("elsewhere/linked"),
            tmp.path().join("themes/linked"),
        )
        .unwrap();

        let scan = scan_themes(&tmp.path().join("themes"));
        assert_eq!(scan.themes.len(), 1, "{:?}", scan.errors);
    }
}
