//! Turning an image the user picked into a theme folder: the core of the
//! "import your own wallpaper" flow, with no user interface attached.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use lumina_core::ExtensionId;
use semver::Version;

use crate::{
    Effects, LoadError, LoadedTheme, SCHEMA_VERSION, Scheme, THEME_FILE_NAME, Theme, ThemeError,
    ThemeMeta, Wallpaper, WallpaperError, WallpaperImage, builtin_themes, extract_palette,
};

/// Longest theme name accepted, in characters.
pub const MAX_THEME_NAME_CHARS: usize = 64;

/// Blur given to an imported wallpaper, in logical pixels.
const IMPORTED_BLUR: f32 = 12.0;

/// Dim given to an imported wallpaper, so text stays readable over it.
const IMPORTED_DIM: f32 = 0.35;

/// Everything that can go wrong while importing a wallpaper as a theme.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// The name is empty, has control characters, or is longer than
    /// [`MAX_THEME_NAME_CHARS`].
    #[error(
        "the theme name must be 1 to {MAX_THEME_NAME_CHARS} characters, without control characters"
    )]
    InvalidName,

    /// The name maps to the id of a theme that ships with Lumina.
    #[error("`{0}` is the id of a built-in theme; choose another name")]
    ReservedId(ExtensionId),

    /// A theme with that id is already installed. Nothing was changed.
    #[error("a theme with id `{0}` already exists; choose another name")]
    AlreadyExists(ExtensionId),

    /// The image could not be read or is not usable as a wallpaper.
    #[error(transparent)]
    Wallpaper(#[from] WallpaperError),

    /// The theme that was built is not valid (a bug, not a user error).
    #[error(transparent)]
    Theme(#[from] ThemeError),

    /// The theme was written but could not be read back (a bug, not a user
    /// error).
    #[error(transparent)]
    Load(#[from] LoadError),

    /// The theme file could not be produced (a bug, not a user error).
    #[error("cannot write the theme file: {0}")]
    Serialize(#[from] toml::ser::Error),

    /// A file or folder could not be written.
    #[error("cannot write `{}`: {source}", path.display())]
    Io {
        /// The file or folder involved.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: io::Error,
    },
}

/// Creates a theme from `image` inside `themes_dir` and returns it.
///
/// The new folder, named after the theme's id, holds a copy of the image
/// (`wallpaper.png`, `.jpg` or `.webp`, by what the file really is) and a
/// `theme.toml` with `extract_palette = true`, a glass effect, and the palette
/// extracted now as the fallback. The id is made from `name` by keeping ASCII
/// letters and digits and joining the rest with hyphens: "My *Night* Sky!"
/// becomes `my-night-sky`.
///
/// The image is checked first with the limits of [`WallpaperImage`]; if it is
/// not usable, **nothing is written**. The theme is assembled in a hidden
/// folder that [`scan_themes`](crate::scan_themes) ignores and moved into place
/// in one step, so nobody sees a half-written theme, and it is removed again if
/// anything goes wrong. An existing theme is never overwritten.
///
/// # Errors
///
/// Returns an [`ImportError`] if the name is invalid or its id is already
/// taken (by an installed theme or a built-in one), the image is not usable, or
/// the folder cannot be written.
pub fn import_wallpaper(
    image: &Path,
    themes_dir: &Path,
    name: &str,
    scheme: Scheme,
) -> Result<LoadedTheme, ImportError> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_THEME_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(ImportError::InvalidName);
    }
    let id = theme_id_for(name)?;
    if builtin_themes()?.iter().any(|t| t.theme().meta.id == id) {
        return Err(ImportError::ReservedId(id));
    }
    let target = themes_dir.join(id.as_str());
    // `symlink_metadata` also sees a dangling link, which `exists` would not.
    if fs::symlink_metadata(&target).is_ok() {
        return Err(ImportError::AlreadyExists(id));
    }

    // Everything that can fail because of the image happens before anything is
    // written.
    let wallpaper = WallpaperImage::read(image)?;
    let palette = extract_palette(&wallpaper.pixels, scheme).map_err(WallpaperError::Extract)?;
    let wallpaper_file = format!("wallpaper.{}", wallpaper.kind.extension());
    let theme = Theme {
        meta: ThemeMeta {
            schema: SCHEMA_VERSION,
            id: id.clone(),
            name: name.to_owned(),
            version: Version::new(0, 1, 0),
            authors: Vec::new(),
            description: "Created from a wallpaper.".to_owned(),
            license: None,
        },
        palette,
        wallpaper: Some(Wallpaper {
            path: PathBuf::from(&wallpaper_file),
            blur: IMPORTED_BLUR,
            dim: IMPORTED_DIM,
            extract_palette: true,
            scheme,
        }),
        effects: Effects {
            glass: true,
            corner_radius: 12,
        },
    };
    theme.validate()?;
    let manifest = format!(
        "# Created by Lumina from a wallpaper. Edit freely.\n{}",
        toml::to_string(&theme)?
    );

    fs::create_dir_all(themes_dir).map_err(|e| io_error(themes_dir, e))?;
    let staging = Staging::create(themes_dir, &id)?;
    let image_path = staging.path().join(&wallpaper_file);
    fs::write(&image_path, &wallpaper.bytes).map_err(|e| io_error(&image_path, e))?;
    let manifest_path = staging.path().join(THEME_FILE_NAME);
    fs::write(&manifest_path, manifest).map_err(|e| io_error(&manifest_path, e))?;

    // Read it back before publishing: what was written must be a valid theme.
    let written = LoadedTheme::load(staging.path())?;

    if let Err(source) = fs::rename(staging.path(), &target) {
        // Someone may have created the same theme in the meantime.
        return Err(if fs::symlink_metadata(&target).is_ok() {
            ImportError::AlreadyExists(id)
        } else {
            io_error(&target, source)
        });
    }
    staging.published();
    Ok(LoadedTheme {
        theme: written.theme,
        dir: target,
    })
}

fn io_error(path: &Path, source: io::Error) -> ImportError {
    ImportError::Io {
        path: path.to_owned(),
        source,
    }
}

/// Makes a valid theme id from a display name.
///
/// Letters and digits are kept (letters lowercased), every run of anything else
/// becomes one hyphen. Non-ASCII letters count as "anything else". A result
/// that is too short or does not start with a letter is prefixed with
/// `theme-`; one that is empty becomes `wallpaper-theme`.
fn theme_id_for(name: &str) -> Result<ExtensionId, ImportError> {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');

    let mut id = if slug.is_empty() {
        "wallpaper-theme".to_owned()
    } else if slug.len() < 3 || !slug.starts_with(|c: char| c.is_ascii_lowercase()) {
        format!("theme-{slug}")
    } else {
        slug.to_owned()
    };
    // Everything is ASCII, so cutting at a byte index is safe.
    id.truncate(64);
    let id = id.trim_end_matches('-');
    ExtensionId::new(id).map_err(|_| ImportError::InvalidName)
}

/// A hidden work folder that deletes itself unless it was published.
struct Staging(Option<PathBuf>);

impl Staging {
    fn create(parent: &Path, id: &ExtensionId) -> Result<Self, ImportError> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // The leading dot makes `scan_themes` skip it.
        let path = parent.join(format!(
            ".{}.importing-{}-{}",
            id.as_str(),
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).map_err(|e| io_error(&path, e))?;
        Ok(Self(Some(path)))
    }

    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or_else(|| Path::new(""))
    }

    /// The folder was moved into place; there is nothing left to clean up.
    fn published(mut self) {
        self.0 = None;
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_dir_all(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        LoadedTheme,
        test_util::{TempDir, png},
    };

    fn blue_image(tmp: &TempDir) -> PathBuf {
        tmp.write("in/photo.png", png(32, 32, [20, 60, 220, 255]))
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn ids_are_made_from_names() {
        let cases = [
            ("My Theme", "my-theme"),
            ("  Hello,   World!! ", "hello-world"),
            ("My *Night* Sky!", "my-night-sky"),
            ("under_score", "under-score"),
            ("Nocturne 2", "nocturne-2"),
            ("123", "theme-123"),
            ("9 lives", "theme-9-lives"),
            ("ab", "theme-ab"),
            ("a", "theme-a"),
            ("日本語", "wallpaper-theme"),
            ("!!!", "wallpaper-theme"),
            ("Café", "caf"),
            ("-dash-", "dash"),
        ];
        for (name, expected) in cases {
            assert_eq!(theme_id_for(name).unwrap().as_str(), expected, "{name:?}");
        }
    }

    #[test]
    fn every_name_gives_a_valid_id() {
        let long = "x".repeat(MAX_THEME_NAME_CHARS);
        let hyphens = format!("a{}b", "-".repeat(70));
        let weird = [
            "",
            " ",
            "../../etc/passwd",
            "C:\\Windows",
            "a/b\\c",
            "💥💥",
            "ÀÉÎÕÜ",
            "..",
            "CON",
            &long,
            &hyphens,
            "-",
            "a-b-c-d-e-f-g-h-i-j-k-l-m-n-o-p-q-r-s-t-u-v-w-x-y-z-0-1-2-3-4-5-6-7-8-9-a-b",
        ];
        for name in weird {
            let id = theme_id_for(name).unwrap_or_else(|e| panic!("{name:?}: {e}"));
            assert!(
                !id.as_str().contains(['/', '\\', '.', ':']),
                "{name:?} -> {id:?}"
            );
        }
    }

    #[test]
    fn imports_an_image_as_a_theme() {
        let tmp = TempDir::new();
        let image = blue_image(&tmp);
        let dir = tmp.path().join("themes");

        let loaded = import_wallpaper(&image, &dir, "  Deep Blue  ", Scheme::Dark).unwrap();

        assert_eq!(loaded.dir, dir.join("deep-blue"));
        assert_eq!(loaded.theme.meta.id.as_str(), "deep-blue");
        assert_eq!(loaded.theme.meta.name, "Deep Blue", "name is trimmed");
        assert_eq!(entries(&dir), ["deep-blue"], "no work folder left behind");
        assert_eq!(
            entries(&dir.join("deep-blue")),
            ["theme.toml", "wallpaper.png"]
        );

        let wallpaper = loaded.theme.wallpaper.as_ref().unwrap();
        assert!(wallpaper.extract_palette);
        assert_eq!(wallpaper.scheme, Scheme::Dark);
        assert!(loaded.theme.effects.glass);
        assert!(wallpaper.blur > 0.0 && wallpaper.dim > 0.0);
    }

    #[test]
    fn the_result_is_found_by_a_scan_and_survives_a_reload() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        let made = import_wallpaper(&blue_image(&tmp), &dir, "Round Trip", Scheme::Dark).unwrap();

        let scan = crate::scan_themes(&dir);
        assert!(scan.errors.is_empty(), "{:?}", scan.errors);
        assert_eq!(scan.themes, std::slice::from_ref(&made));
        assert_eq!(LoadedTheme::load(&dir.join("round-trip")).unwrap(), made);
    }

    #[test]
    fn the_stored_palette_is_the_one_the_wallpaper_gives() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        let made = import_wallpaper(&blue_image(&tmp), &dir, "Consistent", Scheme::Dark).unwrap();

        // The fallback written to `[palette]` is what extraction yields now.
        assert_eq!(made.effective_palette().unwrap(), made.theme.palette);
        assert!(made.theme.palette.accent.b > made.theme.palette.accent.r);
    }

    #[test]
    fn the_scheme_is_stored_and_used() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        let light = import_wallpaper(&blue_image(&tmp), &dir, "Bright", Scheme::Light).unwrap();
        assert_eq!(
            light.theme.wallpaper.as_ref().unwrap().scheme,
            Scheme::Light
        );
        assert!(light.theme.palette.background.relative_luminance() > 0.8);
    }

    #[test]
    fn the_extension_comes_from_the_file_not_its_name() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        // PNG bytes with a misleading name.
        let disguised = tmp.write("in/photo.jpg", png(8, 8, [1, 2, 3, 255]));
        let made = import_wallpaper(&disguised, &dir, "Disguised", Scheme::Auto).unwrap();
        assert_eq!(
            made.theme.wallpaper.as_ref().unwrap().path,
            PathBuf::from("wallpaper.png")
        );
    }

    #[test]
    fn the_copy_is_byte_for_byte_what_was_checked() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        let image = blue_image(&tmp);
        let original = fs::read(&image).unwrap();
        import_wallpaper(&image, &dir, "Same Bytes", Scheme::Auto).unwrap();
        assert_eq!(
            fs::read(dir.join("same-bytes/wallpaper.png")).unwrap(),
            original
        );
    }

    #[test]
    fn an_existing_theme_is_never_overwritten() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        let first = tmp.write("in/one.png", png(8, 8, [255, 0, 0, 255]));
        let second = tmp.write("in/two.png", png(8, 8, [0, 255, 0, 255]));
        import_wallpaper(&first, &dir, "Taken", Scheme::Dark).unwrap();
        let before = fs::read(dir.join("taken/theme.toml")).unwrap();

        // Different spelling, same id.
        let err = import_wallpaper(&second, &dir, "TAKEN!", Scheme::Dark).unwrap_err();

        assert!(
            matches!(err, ImportError::AlreadyExists(ref id) if id.as_str() == "taken"),
            "{err}"
        );
        assert_eq!(fs::read(dir.join("taken/theme.toml")).unwrap(), before);
        assert_eq!(entries(&dir), ["taken"]);
    }

    #[test]
    fn an_empty_folder_with_the_same_name_counts_as_taken() {
        // Moving a folder onto an empty one would silently replace it on Unix,
        // so the check has to be made before, not left to the move.
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        fs::create_dir_all(dir.join("mine")).unwrap();

        let err = import_wallpaper(&blue_image(&tmp), &dir, "Mine", Scheme::Dark).unwrap_err();

        assert!(matches!(err, ImportError::AlreadyExists(_)), "{err}");
        assert_eq!(entries(&dir), ["mine"]);
        assert_eq!(entries(&dir.join("mine")), Vec::<String>::new());
    }

    #[test]
    fn a_built_in_id_is_reserved() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        let err = import_wallpaper(&blue_image(&tmp), &dir, "Nocturne", Scheme::Dark).unwrap_err();
        assert!(
            matches!(err, ImportError::ReservedId(ref id) if id.as_str() == "nocturne"),
            "{err}"
        );
        assert!(!dir.exists(), "nothing should have been created");
    }

    #[test]
    fn an_unusable_image_writes_nothing() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        let cases = [
            tmp.write("in/text.png", "not an image"),
            tmp.write("in/clear.png", png(8, 8, [255, 0, 0, 0])),
            tmp.write("in/wide.png", png(8193, 1, [0, 0, 0, 255])),
            tmp.path().join("in/missing.png"),
            tmp.path().join("in"),
        ];
        for image in cases {
            let err = import_wallpaper(&image, &dir, "Never Made", Scheme::Dark).unwrap_err();
            assert!(matches!(err, ImportError::Wallpaper(_)), "{image:?}: {err}");
        }
        assert!(
            !dir.exists(),
            "the themes folder should not even be created"
        );
    }

    #[test]
    fn names_are_validated() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        let image = blue_image(&tmp);
        let too_long = "x".repeat(MAX_THEME_NAME_CHARS + 1);
        for name in [
            "",
            "   ",
            "tab\there",
            "new\nline",
            "nul\0byte",
            too_long.as_str(),
        ] {
            assert!(
                matches!(
                    import_wallpaper(&image, &dir, name, Scheme::Dark),
                    Err(ImportError::InvalidName)
                ),
                "{name:?}"
            );
        }
        assert!(!dir.exists());

        // The limit itself is fine.
        let longest = "x".repeat(MAX_THEME_NAME_CHARS);
        assert!(import_wallpaper(&image, &dir, &longest, Scheme::Dark).is_ok());
    }

    #[test]
    fn a_hostile_name_cannot_escape_the_themes_folder() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        let made = import_wallpaper(&blue_image(&tmp), &dir, "../../escape", Scheme::Dark).unwrap();
        assert_eq!(made.dir, dir.join("escape"));
        assert_eq!(entries(tmp.path()), ["in", "themes"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_with_the_same_name_counts_as_taken() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("themes");
        fs::create_dir(&dir).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("nowhere"), dir.join("ghost")).unwrap();
        let err = import_wallpaper(&blue_image(&tmp), &dir, "Ghost", Scheme::Dark).unwrap_err();
        assert!(matches!(err, ImportError::AlreadyExists(_)), "{err}");
    }

    #[test]
    fn the_work_folder_is_ignored_by_scans_and_cleaned_up_on_drop() {
        let tmp = TempDir::new();
        let id = ExtensionId::new("some-theme").unwrap();
        let staging = Staging::create(tmp.path(), &id).unwrap();
        let path = staging.path().to_owned();
        fs::write(path.join("theme.toml"), "junk").unwrap();

        let scan = crate::scan_themes(tmp.path());
        assert!(
            scan.themes.is_empty() && scan.errors.is_empty(),
            "{:?}",
            scan.errors
        );

        drop(staging);
        assert!(!path.exists());
    }
}
