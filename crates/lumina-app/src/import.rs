//! The "make a theme from my own wallpaper" form in Settings.
//!
//! The form is plain data with its own rules (what is filled in, what is being
//! done, what to tell the user) so that all of it can be tested without a
//! window. The work itself is [`lumina_theme::import_wallpaper`]; this module
//! only decides when to call it and how to describe the outcome.

use std::path::{Path, PathBuf};

use lumina_core::ExtensionId;
use lumina_theme::{MAX_THEME_NAME_CHARS, Scheme, import_wallpaper};

/// File extensions offered by a drop. The file is checked by what it really
/// is when it is imported, so this only filters out the obviously wrong.
const IMAGE_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// Where the form is in its life.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    /// Waiting for the user.
    Idle,
    /// The wallpaper is being turned into a theme.
    Working,
    /// The last import worked; this is what to tell the user.
    Done(String),
    /// The last attempt did not work, or the form is incomplete.
    Failed(String),
}

/// What the user has typed so far, and what happened to the last attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportForm {
    path: String,
    name: String,
    scheme: Scheme,
    state: State,
}

impl Default for ImportForm {
    fn default() -> Self {
        Self {
            path: String::new(),
            name: String::new(),
            scheme: Scheme::Auto,
            state: State::Idle,
        }
    }
}

/// A complete, checked request to import a wallpaper: everything the worker
/// needs, owned, so that it can run on another thread.
#[derive(Debug)]
pub(crate) struct Request {
    image: PathBuf,
    themes_dir: PathBuf,
    name: String,
    scheme: Scheme,
}

impl Request {
    /// Imports the wallpaper. This reads, decodes and copies an image, so it
    /// runs off the interface thread. The error is text for the user.
    pub(crate) fn run(self) -> Result<ExtensionId, String> {
        import_wallpaper(&self.image, &self.themes_dir, &self.name, self.scheme)
            .map(|loaded| loaded.theme.meta.id)
            .map_err(|error| error.to_string())
    }
}

impl ImportForm {
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) const fn scheme(&self) -> Scheme {
        self.scheme
    }

    pub(crate) const fn state(&self) -> &State {
        &self.state
    }

    /// `true` while an import is running: the form cannot be submitted again.
    pub(crate) fn is_working(&self) -> bool {
        self.state == State::Working
    }

    pub(crate) fn set_path(&mut self, path: String) {
        self.path = path;
        self.forget_the_outcome();
    }

    pub(crate) fn set_name(&mut self, name: String) {
        self.name = name;
        self.forget_the_outcome();
    }

    pub(crate) fn set_scheme(&mut self, scheme: Scheme) {
        self.scheme = scheme;
        self.forget_the_outcome();
    }

    /// Once the user changes the form, what was said about the last attempt no
    /// longer applies. An import that is running is not touched.
    fn forget_the_outcome(&mut self) {
        if self.state != State::Working {
            self.state = State::Idle;
        }
    }

    /// A file was dropped on the window: use it, and suggest a name for the
    /// theme if none is typed yet. Anything that does not look like a PNG, JPEG
    /// or WebP image is refused with an explanation.
    pub(crate) fn drop_file(&mut self, file: &Path) {
        let is_image = file
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                IMAGE_EXTENSIONS
                    .iter()
                    .any(|known| extension.eq_ignore_ascii_case(known))
            });
        if !is_image {
            self.state = State::Failed(
                "Only PNG, JPEG and WebP images can be used as a wallpaper.".to_owned(),
            );
            return;
        }
        self.path = file.display().to_string();
        if self.name.trim().is_empty() {
            self.name = suggested_name(file);
        }
        self.state = State::Idle;
    }

    /// Checks the form. If it is complete, marks it as working and returns what
    /// to do; otherwise says what is missing and returns `None`.
    pub(crate) fn start(&mut self, themes_dir: Option<&Path>) -> Option<Request> {
        if self.is_working() {
            return None;
        }
        let request = self.request(themes_dir);
        match request {
            Ok(request) => {
                self.state = State::Working;
                Some(request)
            }
            Err(problem) => {
                self.state = State::Failed(problem.to_owned());
                None
            }
        }
    }

    fn request(&self, themes_dir: Option<&Path>) -> Result<Request, &'static str> {
        let themes_dir = themes_dir
            .ok_or("No folder for your themes could be worked out, so nothing can be imported.")?;
        let image = clean_path(&self.path);
        if image.as_os_str().is_empty() {
            return Err("Type the path of an image, or drop one on the window.");
        }
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Give the new theme a name.");
        }
        Ok(Request {
            image,
            themes_dir: themes_dir.to_owned(),
            name: name.to_owned(),
            scheme: self.scheme,
        })
    }

    /// Records how an import ended. A success empties the form, ready for the
    /// next one.
    pub(crate) fn finish(&mut self, result: &Result<ExtensionId, String>) {
        match result {
            Ok(id) => {
                let name = self.name.trim().to_owned();
                *self = Self {
                    scheme: self.scheme,
                    state: State::Done(format!(
                        "Created the theme “{name}” ({id}) and switched to it."
                    )),
                    ..Self::default()
                };
            }
            Err(problem) => self.state = State::Failed(problem.clone()),
        }
    }
}

/// The path as the user meant it: surrounding spaces and the quotes that
/// "Copy as path" puts around it on Windows are not part of it.
fn clean_path(typed: &str) -> PathBuf {
    let trimmed = typed.trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(trimmed);
    PathBuf::from(unquoted.trim())
}

/// A readable theme name from a file name: `night_sky-2.png` gives
/// `night sky 2`. Empty if nothing usable is left.
fn suggested_name(file: &Path) -> String {
    let stem = file
        .file_stem()
        .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
    let spaced: String = stem
        .chars()
        .map(|c| if matches!(c, '_' | '-') { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    spaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_THEME_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use lumina_theme::builtin_themes;

    use super::*;
    use crate::test_util::TempDir;

    fn filled(form: &mut ImportForm, path: &str, name: &str) {
        form.set_path(path.to_owned());
        form.set_name(name.to_owned());
    }

    fn failure(form: &ImportForm) -> &str {
        match form.state() {
            State::Failed(problem) => problem,
            other => panic!("expected a failure, found {other:?}"),
        }
    }

    /// A real wallpaper to import, written to `tmp` as `name`.
    fn image_in(tmp: &TempDir, name: &str) -> PathBuf {
        let theme = builtin_themes()
            .unwrap()
            .into_iter()
            .find(|t| t.theme().meta.id.as_str() == "sunset-lake")
            .unwrap();
        tmp.write(name, theme.wallpaper_bytes().unwrap())
    }

    #[test]
    fn an_empty_form_says_what_is_missing_and_starts_nothing() {
        let tmp = TempDir::new();
        let mut form = ImportForm::default();
        assert!(form.start(Some(tmp.path())).is_none());
        assert!(failure(&form).contains("path"), "{}", failure(&form));

        form.set_path("   ".to_owned());
        assert!(form.start(Some(tmp.path())).is_none());
        assert!(failure(&form).contains("path"));

        form.set_path("/some/where.png".to_owned());
        assert!(form.start(Some(tmp.path())).is_none());
        assert!(failure(&form).contains("name"), "{}", failure(&form));
        form.set_name("  \t ".to_owned());
        assert!(form.start(Some(tmp.path())).is_none());
        assert!(failure(&form).contains("name"));
        assert!(!form.is_working());
    }

    #[test]
    fn without_a_themes_folder_nothing_can_be_imported() {
        let mut form = ImportForm::default();
        filled(&mut form, "/some/where.png", "Night");
        assert!(form.start(None).is_none());
        assert!(failure(&form).contains("folder"), "{}", failure(&form));
    }

    #[test]
    fn a_complete_form_starts_once() {
        let tmp = TempDir::new();
        let mut form = ImportForm::default();
        filled(&mut form, "/some/where.png", "  Night  ");
        form.set_scheme(Scheme::Dark);

        let request = form.start(Some(tmp.path())).expect("complete");
        assert!(form.is_working());
        assert_eq!(request.name, "Night", "the name is trimmed");
        assert_eq!(request.scheme, Scheme::Dark);
        assert_eq!(request.image, PathBuf::from("/some/where.png"));
        assert_eq!(request.themes_dir, tmp.path());

        // A second press while it works does nothing.
        assert!(form.start(Some(tmp.path())).is_none());
        assert!(form.is_working());
    }

    #[test]
    fn quotes_and_spaces_around_a_pasted_path_are_not_part_of_it() {
        for (typed, expected) in [
            ("/a/b.png", "/a/b.png"),
            ("  /a/b.png  ", "/a/b.png"),
            ("\"/a/b.png\"", "/a/b.png"),
            ("  \"/a/b c.png\" ", "/a/b c.png"),
            ("\"/a/b.png", "\"/a/b.png"),
            ("", ""),
        ] {
            assert_eq!(clean_path(typed), PathBuf::from(expected), "{typed:?}");
        }
    }

    #[test]
    fn dropping_an_image_fills_the_path_and_suggests_a_name() {
        let mut form = ImportForm::default();
        form.drop_file(Path::new("/pictures/night_sky-over-lake.PNG"));
        assert_eq!(form.path(), "/pictures/night_sky-over-lake.PNG");
        assert_eq!(form.name(), "night sky over lake");
        assert_eq!(form.state(), &State::Idle);

        // A name the user already typed is kept.
        let mut form = ImportForm::default();
        form.set_name("Mine".to_owned());
        form.drop_file(Path::new("/pictures/other.webp"));
        assert_eq!(form.name(), "Mine");
        assert_eq!(form.path(), "/pictures/other.webp");
    }

    #[test]
    fn dropping_something_that_is_not_an_image_changes_nothing_but_the_message() {
        let mut form = ImportForm::default();
        filled(&mut form, "/keep/me.png", "Keep");
        for file in [
            "/x/notes.txt",
            "/x/archive.zip",
            "/x/no-extension",
            "/x/pic.png.exe",
            "/x/.png",
        ] {
            form.drop_file(Path::new(file));
            assert_eq!(form.path(), "/keep/me.png", "{file}");
            assert_eq!(form.name(), "Keep", "{file}");
            assert!(failure(&form).contains("PNG"), "{file}");
        }
    }

    #[test]
    fn suggested_names_are_short_clean_and_possibly_empty() {
        let name = |file: &str| suggested_name(Path::new(file));
        assert_eq!(name("/a/IMG_2024-05-01.jpg"), "IMG 2024 05 01");
        assert_eq!(name("/a/  spaced   out .png"), "spaced out");
        assert_eq!(name("/a/___.png"), "");
        let long = format!("/a/{}.png", "x".repeat(200));
        assert_eq!(name(&long).chars().count(), MAX_THEME_NAME_CHARS);
    }

    #[test]
    fn editing_the_form_clears_the_old_message_but_not_a_running_import() {
        let mut form = ImportForm::default();
        form.finish(&Err("it failed".to_owned()));
        form.set_name("x".to_owned());
        assert_eq!(form.state(), &State::Idle);

        form.finish(&Ok(ExtensionId::new("abc").unwrap()));
        assert!(matches!(form.state(), State::Done(_)));
        form.set_path("/a.png".to_owned());
        assert_eq!(form.state(), &State::Idle);

        form.set_scheme(Scheme::Dark);
        form.finish(&Err("again".to_owned()));
        form.set_scheme(Scheme::Light);
        assert_eq!(form.state(), &State::Idle);

        filled(&mut form, "/a.png", "Name");
        let tmp = TempDir::new();
        assert!(form.start(Some(tmp.path())).is_some());
        form.set_name("Other".to_owned());
        assert!(form.is_working(), "typing does not cancel the import");
    }

    #[test]
    fn a_failure_is_shown_and_the_form_keeps_what_was_typed() {
        let mut form = ImportForm::default();
        filled(&mut form, "/a/b.png", "Night");
        form.finish(&Err("the file is not an image".to_owned()));
        assert_eq!(failure(&form), "the file is not an image");
        assert_eq!((form.path(), form.name()), ("/a/b.png", "Night"));
    }

    #[test]
    fn a_success_empties_the_form_but_keeps_the_colour_scheme() {
        let mut form = ImportForm::default();
        filled(&mut form, "/a/b.png", "Night");
        form.set_scheme(Scheme::Light);
        form.finish(&Ok(ExtensionId::new("night").unwrap()));
        assert_eq!((form.path(), form.name()), ("", ""));
        assert_eq!(form.scheme(), Scheme::Light);
        assert!(
            matches!(form.state(), State::Done(message) if message.contains("Night") && message.contains("night")),
            "{:?}",
            form.state()
        );
    }

    #[test]
    fn importing_a_real_image_creates_the_theme() {
        let tmp = TempDir::new();
        let image = image_in(&tmp, "pictures/my photo.jpg");
        let themes = tmp.path().join("themes");
        let mut form = ImportForm::default();
        filled(&mut form, &format!("\"{}\"", image.display()), "My Photo");

        let id = form.start(Some(&themes)).unwrap().run().unwrap();

        assert_eq!(id.as_str(), "my-photo");
        assert!(themes.join("my-photo").join("theme.toml").is_file());
    }

    #[test]
    fn importing_what_cannot_be_imported_gives_a_message_and_writes_nothing() {
        let tmp = TempDir::new();
        let themes = tmp.path().join("themes");
        let not_an_image = tmp.write("fake.png", "this is not a png");
        let image = image_in(&tmp, "real.jpg");

        let cases = [
            (tmp.path().join("missing.png"), "Fresh", "a missing file"),
            (not_an_image, "Fresh", "a file that is not an image"),
            (image.clone(), "Nocturne", "the name of a built-in theme"),
            (image, "Bad\u{7}name", "a control character in the name"),
        ];
        for (path, name, what) in cases {
            let mut form = ImportForm::default();
            filled(&mut form, &path.display().to_string(), name);
            let problem = form.start(Some(&themes)).unwrap().run().unwrap_err();
            assert!(!problem.is_empty(), "{what}");
        }
        assert!(
            !themes.exists() || std::fs::read_dir(&themes).unwrap().next().is_none(),
            "nothing was left behind"
        );
    }

    #[test]
    fn importing_twice_under_one_name_is_refused() {
        let tmp = TempDir::new();
        let image = image_in(&tmp, "a.jpg");
        let themes = tmp.path().join("themes");
        let mut form = ImportForm::default();
        filled(&mut form, &image.display().to_string(), "Twice");
        form.start(Some(&themes)).unwrap().run().unwrap();

        let mut again = ImportForm::default();
        filled(&mut again, &image.display().to_string(), "Twice");
        let problem = again.start(Some(&themes)).unwrap().run().unwrap_err();
        assert!(problem.contains("already exists"), "{problem}");
    }
}
