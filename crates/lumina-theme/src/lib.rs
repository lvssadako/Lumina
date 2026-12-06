//! Theme model for Lumina.
//!
//! A theme is a TOML file (`theme.toml`) that describes a colour palette, an
//! optional wallpaper and a few visual effects. This crate parses and
//! validates that format; it knows nothing about rendering. The UI layer
//! consumes a validated [`Theme`] and turns it into widgets.
//!
//! The file format is documented in `docs/THEMES.md`.
//!
//! ```
//! use lumina_theme::Theme;
//!
//! let theme = Theme::from_toml(include_str!("../../../themes/builtin/nocturne.toml")).unwrap();
//! assert_eq!(theme.meta.id.as_str(), "nocturne");
//! ```

mod backdrop;
mod builtin;
mod catalog;
mod color;
mod error;
mod extract;
mod import;
mod load;
mod oklch;
mod reload;
#[cfg(test)]
mod test_util;
mod theme;
mod wallpaper;

pub use backdrop::Backdrop;
pub use builtin::{BuiltInTheme, Credit, License, builtin_themes};
pub use catalog::{InstalledTheme, ThemeCatalog};
pub use color::{Color, ColorParseError};
pub use error::{ExtractError, ThemeError};
pub use extract::{Scheme, extract_palette};
pub use import::{ImportError, MAX_THEME_NAME_CHARS, import_wallpaper};
pub use load::{
    LoadError, LoadedTheme, MAX_THEME_FILE_BYTES, THEME_FILE_NAME, ThemeScan, scan_themes,
};
pub use reload::{Reload, ThemeReloader};
pub use theme::{
    Effects, MAX_WALLPAPER_BLUR, MIN_TEXT_CONTRAST, Palette, SCHEMA_VERSION, Theme, ThemeMeta,
    Wallpaper,
};
pub use wallpaper::{
    DecodeError, ImageKind, MAX_WALLPAPER_DIMENSION, MAX_WALLPAPER_FILE_BYTES,
    WALLPAPER_SAMPLE_SIZE, WallpaperError, WallpaperImage,
};
