/// Everything that can go wrong while loading a theme.
#[derive(Debug, thiserror::Error)]
pub enum ThemeError {
    /// The file is not valid TOML, or does not match the theme schema.
    #[error("invalid theme file: {0}")]
    Parse(#[from] toml::de::Error),

    /// The theme declares a schema version this build cannot read.
    #[error("unsupported theme schema version {found} (this build supports {supported})")]
    UnsupportedSchema {
        /// Version declared by the theme.
        found: u32,
        /// Version understood by this build.
        supported: u32,
    },

    /// The wallpaper path is absolute, empty, or tries to leave the theme folder.
    #[error("wallpaper path `{0}` must be a relative path using `/` and without `..`")]
    UnsafeWallpaperPath(String),

    /// The wallpaper blur radius is outside the allowed range.
    #[error("wallpaper blur must be between 0 and 64, got {0}")]
    BlurOutOfRange(f32),

    /// The wallpaper dim amount is outside `0.0..=1.0`.
    #[error("wallpaper dim must be between 0 and 1, got {0}")]
    DimOutOfRange(f32),

    /// The record of where a built-in wallpaper came from is missing a field,
    /// has an unknown one, or names a licence Lumina does not accept.
    #[error("invalid wallpaper provenance: {0}")]
    Provenance(#[source] Box<toml::de::Error>),

    /// A built-in theme and its embedded wallpaper do not match.
    #[error("built-in theme `{id}` {problem}")]
    BuiltInAsset {
        /// Identifier of the theme.
        id: Box<str>,
        /// What is wrong.
        problem: &'static str,
    },
}

/// Reason a palette could not be extracted from an image.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExtractError {
    /// The image has no pixels, or every pixel is (almost) transparent.
    #[error("the image has no visible pixels to extract a palette from")]
    NoVisiblePixels,
}
