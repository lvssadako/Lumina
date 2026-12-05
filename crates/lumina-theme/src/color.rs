use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

/// An sRGB colour with an alpha channel.
///
/// In theme files a colour is written as a hex string: `#rrggbb` (opaque) or
/// `#rrggbbaa`.
///
/// ```
/// use lumina_theme::Color;
///
/// let accent: Color = "#8b9bff".parse().unwrap();
/// assert_eq!((accent.r, accent.g, accent.b, accent.a), (0x8b, 0x9b, 0xff, 0xff));
/// assert_eq!(accent.to_string(), "#8b9bff");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
    /// Alpha channel (`255` is fully opaque).
    pub a: u8,
}

/// Reason a colour string was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ColorParseError {
    /// The string does not start with `#`.
    #[error("colour must start with `#`")]
    MissingHash,
    /// The string has neither 6 nor 8 hex digits after the `#`.
    #[error("colour must have 6 or 8 hex digits, got {0}")]
    InvalidLength(usize),
    /// The string contains a character that is not a hex digit.
    #[error("colour contains a character that is not a hex digit")]
    InvalidDigit,
}

impl Color {
    /// Creates an opaque colour.
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Creates a colour with an explicit alpha channel.
    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Parses `#rrggbb` or `#rrggbbaa`.
    ///
    /// # Errors
    ///
    /// Returns a [`ColorParseError`] if the string is not a valid hex colour.
    pub fn from_hex(text: &str) -> Result<Self, ColorParseError> {
        let digits = text.strip_prefix('#').ok_or(ColorParseError::MissingHash)?;
        if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(ColorParseError::InvalidDigit);
        }
        // Every character is an ASCII hex digit, so byte slicing is safe.
        let channel = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16);
        match digits.len() {
            6 => Ok(Self::rgb(
                channel(0).map_err(|_| ColorParseError::InvalidDigit)?,
                channel(2).map_err(|_| ColorParseError::InvalidDigit)?,
                channel(4).map_err(|_| ColorParseError::InvalidDigit)?,
            )),
            8 => Ok(Self::rgba(
                channel(0).map_err(|_| ColorParseError::InvalidDigit)?,
                channel(2).map_err(|_| ColorParseError::InvalidDigit)?,
                channel(4).map_err(|_| ColorParseError::InvalidDigit)?,
                channel(6).map_err(|_| ColorParseError::InvalidDigit)?,
            )),
            other => Err(ColorParseError::InvalidLength(other)),
        }
    }

    /// Relative luminance as defined by WCAG 2.x, in the range `0.0..=1.0`.
    ///
    /// The alpha channel is ignored: contrast checks are meant for opaque
    /// colours.
    #[must_use]
    pub fn relative_luminance(self) -> f64 {
        fn linear(channel: u8) -> f64 {
            let c = f64::from(channel) / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// WCAG 2.x contrast ratio between two colours, from `1.0` (identical) to
    /// `21.0` (black on white). The order of the arguments does not matter.
    #[must_use]
    pub fn contrast_ratio(self, other: Self) -> f64 {
        let (a, b) = (self.relative_luminance(), other.relative_luminance());
        let (lighter, darker) = if a >= b { (a, b) } else { (b, a) };
        (lighter + 0.05) / (darker + 0.05)
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)?;
        if self.a != 255 {
            write!(f, "{:02x}", self.a)?;
        }
        Ok(())
    }
}

impl FromStr for Color {
    type Err = ColorParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_hex(s)
    }
}

impl TryFrom<String> for Color {
    type Error = ColorParseError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::from_hex(&value)
    }
}

impl From<Color> for String {
    fn from(color: Color) -> Self {
        color.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_opaque_and_translucent_colours() {
        assert_eq!(Color::from_hex("#ff00aa"), Ok(Color::rgb(255, 0, 170)));
        assert_eq!(
            Color::from_hex("#FF00AA80"),
            Ok(Color::rgba(255, 0, 170, 128))
        );
    }

    #[test]
    fn rejects_malformed_colours() {
        assert_eq!(Color::from_hex("ff00aa"), Err(ColorParseError::MissingHash));
        assert_eq!(
            Color::from_hex("#fff"),
            Err(ColorParseError::InvalidLength(3))
        );
        assert_eq!(
            Color::from_hex("#ff00zz"),
            Err(ColorParseError::InvalidDigit)
        );
        assert_eq!(
            Color::from_hex("#ff00é"),
            Err(ColorParseError::InvalidDigit)
        );
        assert_eq!(Color::from_hex("#"), Err(ColorParseError::InvalidLength(0)));
    }

    #[test]
    fn display_round_trips() {
        for text in ["#000000", "#ffffff", "#8b9bff", "#12345678"] {
            assert_eq!(Color::from_hex(text).unwrap().to_string(), text);
        }
    }

    #[test]
    fn contrast_matches_wcag_reference_values() {
        let black = Color::rgb(0, 0, 0);
        let white = Color::rgb(255, 255, 255);
        assert!((black.contrast_ratio(white) - 21.0).abs() < 1e-9);
        assert!((white.contrast_ratio(black) - 21.0).abs() < 1e-9);
        assert!((white.contrast_ratio(white) - 1.0).abs() < 1e-9);
    }
}
