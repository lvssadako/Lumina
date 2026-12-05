use std::path::PathBuf;

use lumina_core::{ExtensionId, is_safe_relative_path};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{Color, ThemeError};

/// Theme file schema version understood by this build.
pub const SCHEMA_VERSION: u32 = 1;

/// Minimum WCAG contrast ratio between body text and its background that
/// built-in themes must reach (level AA for normal text).
pub const MIN_TEXT_CONTRAST: f64 = 4.5;

/// Largest wallpaper blur radius, in logical pixels.
pub const MAX_WALLPAPER_BLUR: f32 = 64.0;

/// A fully parsed and validated theme.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    /// Identity and authorship (the `[theme]` table).
    #[serde(rename = "theme")]
    pub meta: ThemeMeta,
    /// Semantic colours (the `[palette]` table).
    pub palette: Palette,
    /// Optional wallpaper (the `[wallpaper]` table).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallpaper: Option<Wallpaper>,
    /// Visual effects (the `[effects]` table).
    #[serde(default)]
    pub effects: Effects,
}

/// Identity and authorship of a theme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeMeta {
    /// Schema version of the file. Must equal [`SCHEMA_VERSION`].
    pub schema: u32,
    /// Stable identifier, unique among installed themes.
    pub id: ExtensionId,
    /// Display name shown in the theme picker.
    pub name: String,
    /// Semantic version of the theme itself.
    pub version: Version,
    /// Authors, free-form (`"Name"` or `"Name <email>"`).
    #[serde(default)]
    pub authors: Vec<String>,
    /// One-line description.
    #[serde(default)]
    pub description: String,
    /// SPDX licence expression covering the theme and its assets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
}

/// Semantic colour roles. Every role is required so that a theme can never
/// leave part of the interface without a colour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Palette {
    /// Window background.
    pub background: Color,
    /// Panels and sidebars.
    pub surface: Color,
    /// Elements raised above a panel: popovers, menus, message hover.
    pub surface_raised: Color,
    /// Body text.
    pub text: Color,
    /// Secondary text: timestamps, hints.
    pub text_muted: Color,
    /// Primary accent: buttons, links, selection.
    pub accent: Color,
    /// Text drawn on top of the accent colour.
    pub accent_text: Color,
    /// Positive state.
    pub success: Color,
    /// Cautionary state.
    pub warning: Color,
    /// Destructive or error state.
    pub danger: Color,
}

impl Palette {
    /// Contrast ratio of body text over the window background.
    #[must_use]
    pub fn text_contrast(&self) -> f64 {
        self.text.contrast_ratio(self.background)
    }
}

/// Wallpaper drawn behind the interface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wallpaper {
    /// Image file, relative to the theme folder.
    pub path: PathBuf,
    /// Gaussian blur radius in logical pixels (`0..=64`).
    #[serde(default)]
    pub blur: f32,
    /// Black overlay opacity (`0.0..=1.0`) used to keep text readable.
    #[serde(default)]
    pub dim: f32,
    /// Reserved: derive the palette from the image instead of using
    /// `[palette]`. Not implemented yet.
    #[serde(default)]
    pub extract_palette: bool,
}

/// Visual effects applied to the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Effects {
    /// Translucent, blurred panels over the wallpaper.
    pub glass: bool,
    /// Corner radius of panels and buttons, in logical pixels.
    pub corner_radius: u8,
}

impl Default for Effects {
    fn default() -> Self {
        Self {
            glass: false,
            corner_radius: 8,
        }
    }
}

impl Theme {
    /// Parses and validates a theme from TOML source.
    ///
    /// # Errors
    ///
    /// Returns a [`ThemeError`] if the source is not valid TOML, does not
    /// match the schema, or breaks a validation rule (see [`Theme::validate`]).
    pub fn from_toml(source: &str) -> Result<Self, ThemeError> {
        let theme: Self = toml::from_str(source)?;
        theme.validate()?;
        Ok(theme)
    }

    /// Checks the rules that the type system cannot express.
    ///
    /// # Errors
    ///
    /// Returns a [`ThemeError`] if the schema version is unsupported or the
    /// wallpaper settings are out of range or unsafe.
    pub fn validate(&self) -> Result<(), ThemeError> {
        if self.meta.schema != SCHEMA_VERSION {
            return Err(ThemeError::UnsupportedSchema {
                found: self.meta.schema,
                supported: SCHEMA_VERSION,
            });
        }
        if let Some(wallpaper) = &self.wallpaper {
            if !is_safe_relative_path(&wallpaper.path) {
                return Err(ThemeError::UnsafeWallpaperPath(
                    wallpaper.path.display().to_string(),
                ));
            }
            // `contains` is false for NaN, so NaN is rejected too.
            if !(0.0..=MAX_WALLPAPER_BLUR).contains(&wallpaper.blur) {
                return Err(ThemeError::BlurOutOfRange(wallpaper.blur));
            }
            if !(0.0..=1.0).contains(&wallpaper.dim) {
                return Err(ThemeError::DimOutOfRange(wallpaper.dim));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOCTURNE: &str = include_str!("../../../themes/builtin/nocturne.toml");
    const ARGENT: &str = include_str!("../../../themes/builtin/argent.toml");

    /// Smallest valid theme, used as a base that tests modify.
    fn minimal(extra: &str) -> String {
        format!(
            r##"
[theme]
schema = 1
id = "test-theme"
name = "Test"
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
{extra}
"##
        )
    }

    // Returns the body of the first TOML code block of a Markdown document.
    fn first_toml_block(markdown: &str) -> &str {
        markdown
            .split("```toml\n")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .expect("document has a toml code block")
    }

    #[test]
    fn documented_example_is_valid() {
        let example = first_toml_block(include_str!("../../../docs/THEMES.md"));
        let theme = Theme::from_toml(example).unwrap();
        assert!(
            theme.wallpaper.is_some(),
            "the example should show a wallpaper"
        );
    }

    #[test]
    fn built_in_themes_parse() {
        for (source, id) in [(NOCTURNE, "nocturne"), (ARGENT, "argent")] {
            let theme = Theme::from_toml(source).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(theme.meta.id.as_str(), id);
        }
    }

    #[test]
    fn built_in_themes_meet_contrast_guidelines() {
        for source in [NOCTURNE, ARGENT] {
            let theme = Theme::from_toml(source).unwrap();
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

    #[test]
    fn minimal_theme_gets_defaults() {
        let theme = Theme::from_toml(&minimal("")).unwrap();
        assert!(theme.wallpaper.is_none());
        assert_eq!(theme.effects, Effects::default());
        assert_eq!(theme.meta.authors, Vec::<String>::new());
    }

    #[test]
    fn serialises_back_to_an_equal_theme() {
        let theme = Theme::from_toml(NOCTURNE).unwrap();
        let text = toml::to_string(&theme).unwrap();
        assert_eq!(Theme::from_toml(&text).unwrap(), theme);
    }

    #[test]
    fn rejects_unknown_fields() {
        let source = minimal("\n[effects]\nglas = true\n");
        assert!(matches!(
            Theme::from_toml(&source),
            Err(ThemeError::Parse(_))
        ));
    }

    #[test]
    fn rejects_missing_palette_role() {
        let source = minimal("").replace("danger = \"#ff0000\"", "");
        assert!(matches!(
            Theme::from_toml(&source),
            Err(ThemeError::Parse(_))
        ));
    }

    #[test]
    fn rejects_invalid_colour_and_id() {
        let bad_colour = minimal("").replace("#ff0000", "red");
        assert!(matches!(
            Theme::from_toml(&bad_colour),
            Err(ThemeError::Parse(_))
        ));
        let bad_id = minimal("").replace("test-theme", "Test Theme");
        assert!(matches!(
            Theme::from_toml(&bad_id),
            Err(ThemeError::Parse(_))
        ));
    }

    #[test]
    fn rejects_unsupported_schema() {
        let source = minimal("").replace("schema = 1", "schema = 2");
        assert!(matches!(
            Theme::from_toml(&source),
            Err(ThemeError::UnsupportedSchema {
                found: 2,
                supported: 1
            })
        ));
    }

    #[test]
    fn accepts_a_valid_wallpaper() {
        let source = minimal("\n[wallpaper]\npath = \"art/bg.webp\"\nblur = 12.0\ndim = 0.35\n");
        let theme = Theme::from_toml(&source).unwrap();
        let wallpaper = theme.wallpaper.unwrap();
        assert_eq!(wallpaper.path, PathBuf::from("art/bg.webp"));
        assert!(!wallpaper.extract_palette);
    }

    #[test]
    fn rejects_wallpaper_paths_that_escape_the_theme_folder() {
        for path in ["../bg.webp", "/etc/passwd", "a/../../b.png", "C:\\\\bg.png"] {
            let source = minimal(&format!("\n[wallpaper]\npath = \"{path}\"\n"));
            assert!(
                matches!(
                    Theme::from_toml(&source),
                    Err(ThemeError::UnsafeWallpaperPath(_))
                ),
                "{path} should be rejected"
            );
        }
    }

    #[test]
    fn rejects_out_of_range_wallpaper_values() {
        let blur = minimal("\n[wallpaper]\npath = \"bg.png\"\nblur = 65.0\n");
        assert!(matches!(
            Theme::from_toml(&blur),
            Err(ThemeError::BlurOutOfRange(_))
        ));
        let dim = minimal("\n[wallpaper]\npath = \"bg.png\"\ndim = 1.5\n");
        assert!(matches!(
            Theme::from_toml(&dim),
            Err(ThemeError::DimOutOfRange(_))
        ));
        let nan = minimal("\n[wallpaper]\npath = \"bg.png\"\nblur = nan\n");
        assert!(matches!(
            Theme::from_toml(&nan),
            Err(ThemeError::BlurOutOfRange(_))
        ));
    }
}
