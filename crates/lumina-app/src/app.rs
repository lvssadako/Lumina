//! The application's state, the messages that change it, and how it changes.

use std::path::{Path, PathBuf};

use iced::{Task, widget::image};
use lumina_core::ExtensionId;
use lumina_theme::{Backdrop, Color, Effects, InstalledTheme, Palette, ThemeCatalog};

use crate::{
    look::Look,
    paths,
    settings::Settings,
    shell::{Page, Shell},
    themes,
};

/// Environment variable that picks the theme to start with, by id. Handy for
/// trying a theme and for taking screenshots.
pub(crate) const THEME_VAR: &str = "LUMINA_THEME";

/// The theme used when nothing else is asked for.
const DEFAULT_THEME: &str = "nocturne";

/// The name of the settings file inside the configuration folder.
const SETTINGS_FILE: &str = "settings.toml";

/// The wallpaper is prepared at most this many pixels on its longer side. A
/// little above a 1080p window; the renderer scales it to the window.
pub(crate) const BACKDROP_MAX_DIMENSION: u32 = 1920;

/// Everything the window needs to switch to a theme.
#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub id: ExtensionId,
    pub palette: Palette,
    pub effects: Effects,
    pub backdrop: Option<Backdrop>,
    /// Why the theme is not exactly as its author made it, if it is not.
    pub problem: Option<String>,
}

/// Works out the palette and the wallpaper of a theme.
///
/// This reads and processes the wallpaper, so it runs off the interface thread.
/// It never fails: a wallpaper that cannot be used is reported in `problem`, and
/// the theme is shown with the palette from its manifest and no wallpaper, so a
/// broken theme does not leave the user without an interface.
pub(crate) fn prepare(installed: &InstalledTheme) -> Prepared {
    let theme = installed.theme();
    let mut problems = Vec::new();

    let palette = installed.effective_palette().unwrap_or_else(|error| {
        problems.push(error.to_string());
        theme.palette.clone()
    });
    let backdrop = installed
        .backdrop(BACKDROP_MAX_DIMENSION)
        .unwrap_or_else(|error| {
            // The same file usually fails both ways; say it once.
            let message = error.to_string();
            if !problems.contains(&message) {
                problems.push(message);
            }
            None
        });

    Prepared {
        id: theme.meta.id.clone(),
        palette,
        effects: theme.effects,
        backdrop,
        problem: (!problems.is_empty()).then(|| problems.join("; ")),
    }
}

/// Which theme to start with: the first of the one asked for (`LUMINA_THEME`),
/// the one the user chose last time and the default that exists, else the first
/// theme there is. An id that is malformed or no longer installed is skipped,
/// not trusted.
fn initial_theme(
    catalog: &ThemeCatalog,
    asked: Option<&str>,
    saved: Option<&str>,
) -> Option<ExtensionId> {
    [asked, saved, Some(DEFAULT_THEME)]
        .into_iter()
        .flatten()
        .filter_map(|text| ExtensionId::new(text).ok())
        .find(|id| catalog.get(id).is_some())
        .or_else(|| catalog.themes().first().map(|t| t.theme().meta.id.clone()))
}

/// Used only if there is not a single theme, which would be a bug: the
/// built-in ones are checked by the tests.
fn fallback_palette() -> Palette {
    Palette {
        background: Color::rgb(0x12, 0x12, 0x18),
        surface: Color::rgb(0x1a, 0x1a, 0x24),
        surface_raised: Color::rgb(0x24, 0x24, 0x30),
        text: Color::rgb(0xee, 0xee, 0xf4),
        text_muted: Color::rgb(0xa8, 0xa8, 0xbc),
        accent: Color::rgb(0x8b, 0x9b, 0xff),
        accent_text: Color::rgb(0x12, 0x12, 0x18),
        success: Color::rgb(0x5e, 0xe0, 0xa0),
        warning: Color::rgb(0xff, 0xcf, 0x5c),
        danger: Color::rgb(0xff, 0x6b, 0x81),
    }
}

/// The whole application.
#[derive(Debug)]
pub(crate) struct App {
    catalog: ThemeCatalog,
    user_dir: Option<PathBuf>,
    /// What the user chose in earlier runs, and where it is kept (`None` when
    /// the system gives no place for it).
    settings: Settings,
    settings_file: Option<PathBuf>,
    shell: Shell,
    /// The theme the user chose, which may still be being prepared.
    active: Option<ExtensionId>,
    /// The theme being prepared in the background, if any.
    switching: Option<ExtensionId>,
    look: Look,
    backdrop: Option<image::Handle>,
    /// Why the active theme is not exactly as made, to show in Settings.
    problem: Option<String>,
}

/// Something that happened.
#[derive(Debug, Clone)]
pub(crate) enum Message {
    Back,
    Forward,
    Open(Page),
    CyclePresence,
    SelectTheme(ExtensionId),
    /// A theme finished preparing.
    ThemeReady(Box<Prepared>),
}

impl App {
    /// Loads the themes and builds the first state. Returns the work to do next:
    /// preparing the wallpaper of the starting theme.
    pub(crate) fn boot() -> (Self, Task<Message>) {
        let user_dir = paths::user_themes_dir();
        let catalog = themes::load_catalog(user_dir.as_deref());
        themes::log_catalog(&catalog, user_dir.as_deref());

        let settings_file = paths::user_config_dir().map(|dir| dir.join(SETTINGS_FILE));
        let settings = settings_file
            .as_deref()
            .map_or_default(Settings::load_or_default);

        let asked = std::env::var(THEME_VAR).ok();
        let active = initial_theme(
            &catalog,
            asked.as_deref(),
            settings.theme().map(ExtensionId::as_str),
        );
        tracing::info!(
            theme = active.as_ref().map_or("none", ExtensionId::as_str),
            saved = settings.theme().map_or("none", ExtensionId::as_str),
            "starting theme"
        );
        let (mut app, task) = Self::with(catalog, Shell::preview(), active);
        app.user_dir = user_dir;
        app.settings = settings;
        app.settings_file = settings_file;
        (app, task)
    }

    /// The state for `catalog` showing `shell`, starting on `active`.
    fn with(
        catalog: ThemeCatalog,
        shell: Shell,
        active: Option<ExtensionId>,
    ) -> (Self, Task<Message>) {
        // Show the manifest palette straight away; the extracted one and the
        // wallpaper follow when they are ready.
        let first = active.as_ref().and_then(|id| catalog.get(id));
        let look = first.map_or_else(
            || Look::new(&fallback_palette(), Effects::default(), false),
            |t| Look::new(&t.theme().palette, t.theme().effects, false),
        );
        let task = first.map(prepare_in_background);
        let app = Self {
            catalog,
            user_dir: None,
            settings: Settings::default(),
            settings_file: None,
            shell,
            switching: active.clone(),
            active,
            look,
            backdrop: None,
            problem: None,
        };
        (app, task.unwrap_or_else(Task::none))
    }

    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Back => self.shell.back(),
            Message::Forward => self.shell.forward(),
            Message::CyclePresence => self.shell.cycle_presence(),
            Message::Open(page) => {
                if let Err(error) = self.shell.open(page) {
                    tracing::warn!(%error, "ignoring a request to open a page");
                }
            }
            Message::SelectTheme(id) => return self.select_theme(&id),
            Message::ThemeReady(prepared) => self.apply(*prepared),
        }
        Task::none()
    }

    fn select_theme(&mut self, id: &ExtensionId) -> Task<Message> {
        let Some(installed) = self.catalog.get(id) else {
            tracing::warn!(id = id.as_str(), "ignoring a request for an unknown theme");
            return Task::none();
        };
        if self.active.as_ref() == Some(id) && self.switching.is_none() {
            return Task::none();
        }
        let task = prepare_in_background(installed);
        self.active = Some(id.clone());
        self.switching = Some(id.clone());
        self.remember_theme(id);
        task
    }

    /// Saves the choice for the next run. A file that cannot be written is
    /// logged and nothing more: the theme works for this run either way.
    ///
    /// The file is a few bytes, so this is written right away rather than from
    /// a task: two quick choices must not be saved in the wrong order.
    fn remember_theme(&mut self, id: &ExtensionId) {
        if !self.settings.set_theme(id) {
            return;
        }
        let Some(path) = &self.settings_file else {
            return;
        };
        if let Err(error) = self.settings.save(path) {
            tracing::warn!(%error, "could not remember the theme for next time");
        }
    }

    /// Switches to a prepared theme, unless the user has chosen another one
    /// since it was asked for.
    fn apply(&mut self, prepared: Prepared) {
        if self.active.as_ref() != Some(&prepared.id) {
            return;
        }
        self.switching = None;
        self.look = Look::new(
            &prepared.palette,
            prepared.effects,
            prepared.backdrop.is_some(),
        );
        self.backdrop = prepared
            .backdrop
            .map(|b| image::Handle::from_rgba(b.width, b.height, b.rgba));
        if let Some(problem) = &prepared.problem {
            tracing::warn!(theme = prepared.id.as_str(), %problem, "theme is not fully usable");
        }
        self.problem = prepared.problem;
    }

    pub(crate) const fn catalog(&self) -> &ThemeCatalog {
        &self.catalog
    }

    pub(crate) const fn shell(&self) -> &Shell {
        &self.shell
    }

    pub(crate) fn active(&self) -> Option<&ExtensionId> {
        self.active.as_ref()
    }

    /// Whether the chosen theme is still being prepared.
    pub(crate) fn is_switching(&self) -> bool {
        self.switching.is_some()
    }

    pub(crate) const fn look(&self) -> &Look {
        &self.look
    }

    pub(crate) fn backdrop(&self) -> Option<&image::Handle> {
        self.backdrop.as_ref()
    }

    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Where the user's themes are looked for, for the Settings page.
    pub(crate) fn user_dir(&self) -> Option<&Path> {
        self.user_dir.as_deref()
    }
}

fn prepare_in_background(installed: &InstalledTheme) -> Task<Message> {
    let installed = installed.clone();
    Task::future(async move { Message::ThemeReady(Box::new(prepare(&installed))) })
}

#[cfg(test)]
mod tests {
    use lumina_theme::{ThemeScan, builtin_themes, scan_themes};

    use super::*;
    use crate::test_util::TempDir;

    fn id(text: &str) -> ExtensionId {
        ExtensionId::new(text).unwrap()
    }

    fn built_in_catalog() -> ThemeCatalog {
        ThemeCatalog::new(builtin_themes().unwrap(), ThemeScan::default())
    }

    fn app() -> App {
        App::with(built_in_catalog(), Shell::preview(), Some(id("nocturne"))).0
    }

    #[test]
    fn the_starting_theme_is_asked_for_then_saved_then_the_default_then_the_first() {
        let catalog = built_in_catalog();
        let start = |asked, saved| initial_theme(&catalog, asked, saved);
        assert_eq!(
            start(Some("argent"), Some("sunset-lake")),
            Some(id("argent"))
        );
        assert_eq!(start(None, Some("sunset-lake")), Some(id("sunset-lake")));
        assert_eq!(start(None, None), Some(id("nocturne")));
        // Unknown, malformed and hostile values are skipped, not trusted: the
        // next one in line is used.
        for bad in ["no-such-theme", "", "../../etc", "NOCTURNE", "a b"] {
            assert_eq!(start(Some(bad), None), Some(id("nocturne")), "{bad:?}");
            assert_eq!(
                start(Some(bad), Some("argent")),
                Some(id("argent")),
                "{bad:?}"
            );
            assert_eq!(start(None, Some(bad)), Some(id("nocturne")), "{bad:?}");
        }
        assert_eq!(initial_theme(&ThemeCatalog::default(), None, None), None);
    }

    #[test]
    fn without_the_default_theme_the_first_one_starts() {
        let mut themes = builtin_themes().unwrap();
        themes.retain(|t| t.theme().meta.id.as_str() != DEFAULT_THEME);
        let first = themes[0].theme().meta.id.clone();
        let catalog = ThemeCatalog::new(themes, ThemeScan::default());
        assert_eq!(initial_theme(&catalog, None, None), Some(first));
    }

    #[test]
    fn without_any_theme_the_application_still_has_a_look() {
        let (app, _task) = App::with(ThemeCatalog::default(), Shell::preview(), None);
        assert!(app.active().is_none());
        assert_eq!(app.catalog().themes(), []);
        // The fallback palette is itself readable.
        let p = fallback_palette();
        assert!(p.text_contrast() >= lumina_theme::MIN_TEXT_CONTRAST);
        assert!(p.accent_text.contrast_ratio(p.accent) >= lumina_theme::MIN_TEXT_CONTRAST);
    }

    #[test]
    fn preparing_a_wallpaper_theme_gives_its_palette_and_backdrop() {
        let catalog = built_in_catalog();
        let installed = catalog.get(&id("sunset-lake")).unwrap();
        let prepared = prepare(installed);
        assert_eq!(prepared.id, id("sunset-lake"));
        assert!(prepared.backdrop.is_some());
        assert_ne!(prepared.palette, installed.theme().palette, "extracted");
        assert!(prepared.problem.is_none(), "{:?}", prepared.problem);
    }

    #[test]
    fn preparing_a_palette_only_theme_has_no_backdrop() {
        let catalog = built_in_catalog();
        let prepared = prepare(catalog.get(&id("nocturne")).unwrap());
        assert!(prepared.backdrop.is_none());
        assert!(prepared.problem.is_none());
    }

    #[test]
    fn a_broken_wallpaper_falls_back_to_the_manifest_and_says_why() {
        let tmp = TempDir::new();
        tmp.write("broken/bg.png", "not an image");
        tmp.write(
            "broken/theme.toml",
            r##"
[theme]
schema = 1
id = "broken-art"
name = "Broken art"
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

[wallpaper]
path = "bg.png"
extract_palette = true
"##,
        );
        let catalog = ThemeCatalog::new(builtin_themes().unwrap(), scan_themes(tmp.path()));
        let installed = catalog
            .get(&id("broken-art"))
            .expect("the theme itself loads");

        let prepared = prepare(installed);

        assert_eq!(prepared.palette, installed.theme().palette);
        assert!(prepared.backdrop.is_none());
        let problem = prepared.problem.expect("the user is told");
        assert!(problem.contains("bg.png"), "{problem}");
    }

    #[test]
    fn navigation_messages_change_the_page() {
        let mut app = app();
        let _ = app.update(Message::Open(Page::Settings));
        assert_eq!(app.shell().page(), Page::Settings);
        let _ = app.update(Message::Back);
        assert_eq!(app.shell().page(), Page::Home);
        let _ = app.update(Message::Forward);
        assert_eq!(app.shell().page(), Page::Settings);
        // A page that does not exist is ignored.
        let _ = app.update(Message::Open(Page::Server(crate::shell::ServerId(404))));
        assert_eq!(app.shell().page(), Page::Settings);
    }

    #[test]
    fn choosing_a_theme_applies_it_when_it_is_ready() {
        let mut app = app();
        let catalog = built_in_catalog();

        let _task = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(app.active(), Some(&id("argent")));
        assert!(app.is_switching());

        let prepared = prepare(catalog.get(&id("argent")).unwrap());
        let expected = Look::new(&prepared.palette, prepared.effects, false);
        let _ = app.update(Message::ThemeReady(Box::new(prepared)));
        assert!(!app.is_switching());
        assert_eq!(app.look(), &expected);
    }

    #[test]
    fn a_theme_that_arrives_late_is_dropped() {
        let mut app = app();
        let catalog = built_in_catalog();
        let _ = app.update(Message::SelectTheme(id("sunset-lake")));
        let _ = app.update(Message::SelectTheme(id("argent")));

        // The slow one finishes after the user moved on.
        let late = prepare(catalog.get(&id("sunset-lake")).unwrap());
        let before = app.look().clone();
        let _ = app.update(Message::ThemeReady(Box::new(late)));

        assert_eq!(app.look(), &before, "the late theme must not be applied");
        assert!(app.backdrop().is_none());
        assert!(app.is_switching(), "still waiting for argent");
        assert_eq!(app.active(), Some(&id("argent")));
    }

    #[test]
    fn the_chosen_theme_is_remembered_for_the_next_run() {
        let tmp = TempDir::new();
        let file = tmp.path().join("config").join("settings.toml");
        let mut app = app();
        app.settings_file = Some(file.clone());

        let _ = app.update(Message::SelectTheme(id("sunset-lake")));
        assert_eq!(
            Settings::load(&file).unwrap().theme(),
            Some(&id("sunset-lake"))
        );

        // The last choice wins, and an unknown theme is not saved.
        let _ = app.update(Message::SelectTheme(id("argent")));
        let _ = app.update(Message::SelectTheme(id("no-such-theme")));
        assert_eq!(Settings::load(&file).unwrap().theme(), Some(&id("argent")));

        // A new run starts on it.
        let saved = Settings::load(&file).unwrap();
        let start = initial_theme(
            &built_in_catalog(),
            None,
            saved.theme().map(ExtensionId::as_str),
        );
        assert_eq!(start, Some(id("argent")));
    }

    #[test]
    fn choosing_the_same_theme_again_does_not_touch_the_file() {
        let tmp = TempDir::new();
        let file = tmp.path().join("settings.toml");
        let mut app = app();
        app.settings_file = Some(file.clone());
        let _ = app.update(Message::SelectTheme(id("argent")));
        std::fs::remove_file(&file).unwrap();

        let _ = app.update(Message::SelectTheme(id("argent")));
        assert!(!file.exists(), "nothing changed, so nothing is written");
    }

    #[test]
    fn a_theme_that_cannot_be_remembered_still_applies() {
        let tmp = TempDir::new();
        let blocker = tmp.write("blocker", "a file, not a folder");
        let mut app = app();
        app.settings_file = Some(blocker.join("settings.toml"));

        let task = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(task.units(), 1);
        assert_eq!(app.active(), Some(&id("argent")));
    }

    #[test]
    fn without_a_settings_folder_nothing_is_saved() {
        let mut app = app();
        assert!(app.settings_file.is_none());
        let _ = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(app.active(), Some(&id("argent")));
    }

    #[test]
    fn choosing_the_theme_already_in_use_does_no_work() {
        let mut app = app();
        let catalog = built_in_catalog();
        let ready = prepare(catalog.get(&id("nocturne")).unwrap());
        let _ = app.update(Message::ThemeReady(Box::new(ready)));
        assert!(!app.is_switching());

        let task = app.update(Message::SelectTheme(id("nocturne")));
        assert_eq!(task.units(), 0, "nothing to prepare");
        assert!(!app.is_switching());

        // A different theme does start work, and asking again while it is still
        // loading is not mistaken for "already in use".
        let task = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(task.units(), 1);
        assert!(app.is_switching());
        let task = app.update(Message::SelectTheme(id("argent")));
        assert_eq!(task.units(), 1, "still loading, so ask again");
    }

    #[test]
    fn every_page_can_be_drawn_with_every_theme() {
        // Building the widget tree runs all of `view`: it must not panic for any
        // page, with or without a wallpaper behind it, with a theme problem
        // showing, or while a theme is still loading.
        let catalog = built_in_catalog();
        let ids: Vec<ExtensionId> = catalog
            .themes()
            .iter()
            .map(|t| t.theme().meta.id.clone())
            .collect();
        let mut app = app();
        let mut pages = vec![Page::Home, Page::Settings];
        pages.extend(app.shell().servers().iter().map(|s| Page::Server(s.id)));
        assert!(pages.len() >= 3, "{pages:?}");

        for theme_id in ids {
            let _ = app.update(Message::SelectTheme(theme_id.clone()));
            for page in &pages {
                let _ = app.update(Message::Open(*page));
                drop(crate::view::view(&app)); // still loading
            }
            let prepared = prepare(catalog.get(&theme_id).unwrap());
            let _ = app.update(Message::ThemeReady(Box::new(prepared)));
            for page in &pages {
                let _ = app.update(Message::Open(*page));
                drop(crate::view::view(&app));
            }
        }
    }

    #[test]
    fn an_unknown_theme_is_ignored() {
        let mut app = app();
        let _ = app.update(Message::SelectTheme(id("no-such-theme")));
        assert_eq!(app.active(), Some(&id("nocturne")));
    }
}
