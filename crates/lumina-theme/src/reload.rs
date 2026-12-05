//! Noticing that a theme was edited, so it can be reloaded while the
//! application runs.
//!
//! This works by **polling**: the caller asks every so often (a few times a
//! second is plenty) and gets told whether anything changed. Polling needs no
//! dependency, behaves the same on every platform, and is trivial to test; a
//! file-watcher can replace it later without changing what the application
//! does with the answer.

use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use lumina_core::is_safe_relative_path;

use crate::{LoadError, LoadedTheme, THEME_FILE_NAME};

/// What a file looked like: when it was last modified and how long it was.
///
/// A change is noticed if either differs. A rewrite that leaves both exactly
/// the same (same length, within the filesystem's timestamp resolution) is
/// not, which is a limit of looking at metadata instead of reading the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok()?;
    Some(Stamp {
        modified: metadata.modified().ok(),
        len: metadata.len(),
    })
}

/// The files whose changes matter to a theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fingerprint {
    manifest: Option<Stamp>,
    wallpaper: Option<Stamp>,
}

/// The answer to [`ThemeReloader::poll`].
#[derive(Debug)]
pub enum Reload {
    /// Nothing changed since the last poll.
    Unchanged,
    /// The theme was (re)loaded: this is the first poll, or it was edited.
    Loaded(Box<LoadedTheme>),
    /// The theme changed but cannot be loaded, for example because it is
    /// half-saved or has a typo. Keep showing the last good theme and show the
    /// error. It is reported **once** per change, not on every poll; fixing the
    /// file produces [`Reload::Loaded`].
    Failed(LoadError),
}

/// Watches one theme folder for edits.
///
/// ```
/// use lumina_theme::{Reload, ThemeReloader};
///
/// let mut reloader = ThemeReloader::new("path/to/my-theme");
/// match reloader.poll() {
///     Reload::Loaded(theme) => println!("now using {}", theme.theme.meta.name),
///     Reload::Failed(error) => eprintln!("cannot load the theme: {error}"),
///     Reload::Unchanged => {}
/// }
/// ```
#[derive(Debug)]
pub struct ThemeReloader {
    dir: PathBuf,
    seen: Option<Fingerprint>,
    /// The wallpaper of the last theme that loaded, if it has one.
    wallpaper: Option<PathBuf>,
}

impl ThemeReloader {
    /// Starts watching `dir`, a theme folder. Nothing is read until the first
    /// [`poll`](Self::poll), which always loads the theme.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            seen: None,
            wallpaper: None,
        }
    }

    /// The folder being watched.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Checks whether the theme changed since the last call.
    ///
    /// Editing `theme.toml` or the image it names counts, as do creating or
    /// deleting them. The first call always loads the theme.
    pub fn poll(&mut self) -> Reload {
        let manifest = stamp(&self.dir.join(THEME_FILE_NAME));
        let current = Fingerprint {
            manifest,
            wallpaper: self.wallpaper.as_deref().and_then(stamp),
        };
        if self.seen == Some(current) {
            return Reload::Unchanged;
        }
        // Remember this state before loading, so that a file that stays broken
        // is reported once and not again on every poll.
        self.seen = Some(current);

        match LoadedTheme::load(&self.dir) {
            Ok(loaded) => {
                // The edit may have pointed the theme at another image.
                self.wallpaper = loaded
                    .theme
                    .wallpaper
                    .as_ref()
                    .filter(|w| is_safe_relative_path(&w.path))
                    .map(|w| self.dir.join(&w.path));
                self.seen = Some(Fingerprint {
                    manifest,
                    wallpaper: self.wallpaper.as_deref().and_then(stamp),
                });
                Reload::Loaded(Box::new(loaded))
            }
            Err(error) => Reload::Failed(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs::File,
        io,
        time::{Duration, UNIX_EPOCH},
    };

    use super::*;
    use crate::test_util::{TempDir, manifest, png};

    /// Sets a file's modification time, so tests do not depend on the clock
    /// or on how coarse the filesystem's timestamps are.
    fn set_mtime(path: &Path, seconds: u64) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000 + seconds))
            .unwrap();
    }

    fn name(reload: &Reload) -> &str {
        match reload {
            Reload::Loaded(theme) => &theme.theme.meta.name,
            other => panic!("expected a loaded theme, got {other:?}"),
        }
    }

    #[test]
    fn the_first_poll_loads_and_the_next_finds_nothing_new() {
        let tmp = TempDir::new();
        tmp.write("t/theme.toml", manifest("first-poll", ""));
        let mut reloader = ThemeReloader::new(tmp.path().join("t"));

        assert_eq!(name(&reloader.poll()), "Test first-poll");
        assert!(matches!(reloader.poll(), Reload::Unchanged));
        assert!(matches!(reloader.poll(), Reload::Unchanged));
    }

    #[test]
    fn editing_the_manifest_reloads_it_once() {
        let tmp = TempDir::new();
        let path = tmp.write("t/theme.toml", manifest("edited", ""));
        set_mtime(&path, 0);
        let mut reloader = ThemeReloader::new(tmp.path().join("t"));
        reloader.poll();

        let renamed = manifest("edited", "").replace("Test edited", "Renamed theme");
        fs::write(&path, renamed).unwrap();
        set_mtime(&path, 10);

        assert_eq!(name(&reloader.poll()), "Renamed theme");
        assert!(matches!(reloader.poll(), Reload::Unchanged));
    }

    #[test]
    fn a_rewrite_that_keeps_the_time_but_changes_the_length_is_noticed() {
        let tmp = TempDir::new();
        let path = tmp.write("t/theme.toml", manifest("same-time", ""));
        set_mtime(&path, 0);
        let mut reloader = ThemeReloader::new(tmp.path().join("t"));
        reloader.poll();

        fs::write(&path, manifest("same-time", "\n# a longer file now\n")).unwrap();
        set_mtime(&path, 0);

        assert!(matches!(reloader.poll(), Reload::Loaded(_)));
    }

    #[test]
    fn a_broken_edit_is_reported_once_and_fixing_it_recovers() {
        let tmp = TempDir::new();
        let path = tmp.write("t/theme.toml", manifest("typo", ""));
        set_mtime(&path, 0);
        let mut reloader = ThemeReloader::new(tmp.path().join("t"));
        reloader.poll();

        fs::write(&path, manifest("typo", "\n[effects]\nglas = true\n")).unwrap();
        set_mtime(&path, 10);
        assert!(matches!(
            reloader.poll(),
            Reload::Failed(LoadError::Invalid { .. })
        ));
        // Still broken, still the same edit: no repeat.
        assert!(matches!(reloader.poll(), Reload::Unchanged));
        assert!(matches!(reloader.poll(), Reload::Unchanged));

        fs::write(&path, manifest("typo", "")).unwrap();
        set_mtime(&path, 20);
        assert_eq!(name(&reloader.poll()), "Test typo");
    }

    #[test]
    fn a_missing_folder_fails_once_then_loads_when_it_appears() {
        let tmp = TempDir::new();
        let mut reloader = ThemeReloader::new(tmp.path().join("later"));

        assert!(matches!(
            reloader.poll(),
            Reload::Failed(LoadError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound
        ));
        assert!(matches!(reloader.poll(), Reload::Unchanged));

        tmp.write("later/theme.toml", manifest("appeared", ""));
        assert_eq!(name(&reloader.poll()), "Test appeared");
    }

    #[test]
    fn deleting_the_manifest_after_it_loaded_is_a_failure_not_a_silence() {
        let tmp = TempDir::new();
        let path = tmp.write("t/theme.toml", manifest("deleted", ""));
        let mut reloader = ThemeReloader::new(tmp.path().join("t"));
        reloader.poll();

        fs::remove_file(&path).unwrap();
        assert!(matches!(
            reloader.poll(),
            Reload::Failed(LoadError::Io { .. })
        ));
        assert!(matches!(reloader.poll(), Reload::Unchanged));
    }

    #[test]
    fn editing_the_wallpaper_reloads_the_theme() {
        let tmp = TempDir::new();
        tmp.write(
            "t/theme.toml",
            manifest("pretty", "\n[wallpaper]\npath = \"bg.png\"\n"),
        );
        let image = tmp.write("t/bg.png", png(4, 4, [255, 0, 0, 255]));
        set_mtime(&image, 0);
        let mut reloader = ThemeReloader::new(tmp.path().join("t"));
        assert!(matches!(reloader.poll(), Reload::Loaded(_)));
        assert!(matches!(reloader.poll(), Reload::Unchanged));

        fs::write(&image, png(4, 4, [0, 0, 255, 255])).unwrap();
        set_mtime(&image, 10);

        assert!(matches!(reloader.poll(), Reload::Loaded(_)));
        assert!(matches!(reloader.poll(), Reload::Unchanged));
    }

    #[test]
    fn pointing_the_theme_at_another_wallpaper_does_not_cause_a_second_reload() {
        let tmp = TempDir::new();
        let manifest_path = tmp.write(
            "t/theme.toml",
            manifest("moving", "\n[wallpaper]\npath = \"a.png\"\n"),
        );
        set_mtime(&manifest_path, 0);
        tmp.write("t/a.png", png(2, 2, [1, 1, 1, 255]));
        tmp.write("t/b.png", png(2, 2, [2, 2, 2, 255]));
        let mut reloader = ThemeReloader::new(tmp.path().join("t"));
        reloader.poll();

        fs::write(
            &manifest_path,
            manifest("moving", "\n[wallpaper]\npath = \"b.png\"\n"),
        )
        .unwrap();
        set_mtime(&manifest_path, 10);
        assert!(matches!(reloader.poll(), Reload::Loaded(_)));
        // It now watches b.png, and b.png has not changed since.
        assert!(matches!(reloader.poll(), Reload::Unchanged));

        // And a.png is no longer of interest.
        let old = tmp.path().join("t/a.png");
        fs::write(&old, png(2, 2, [9, 9, 9, 255])).unwrap();
        set_mtime(&old, 20);
        assert!(matches!(reloader.poll(), Reload::Unchanged));
    }

    #[test]
    fn reports_the_folder_it_watches() {
        let reloader = ThemeReloader::new("some/folder");
        assert_eq!(reloader.dir(), Path::new("some/folder"));
    }
}
