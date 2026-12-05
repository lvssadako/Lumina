use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

/// Shortest accepted identifier, in characters.
const MIN_LEN: usize = 3;
/// Longest accepted identifier, in characters.
const MAX_LEN: usize = 64;

/// Stable identifier of a theme or plugin.
///
/// Identifiers are lowercase kebab-case ASCII: 3 to 64 characters, starting
/// with a letter, using only `a-z`, `0-9` and single hyphens, and never ending
/// with a hyphen. They are used as directory names and as keys in user
/// settings, so the rules are intentionally strict and portable across
/// operating systems.
///
/// ```
/// use lumina_core::ExtensionId;
///
/// let id: ExtensionId = "midnight-glass".parse().unwrap();
/// assert_eq!(id.as_str(), "midnight-glass");
/// assert!("Midnight Glass".parse::<ExtensionId>().is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ExtensionId(String);

/// Reason an [`ExtensionId`] was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExtensionIdError {
    /// The identifier is shorter than 3 or longer than 64 characters.
    #[error("identifier must be between 3 and 64 characters long, got {0}")]
    InvalidLength(usize),
    /// The first character is not a lowercase ASCII letter.
    #[error("identifier must start with a lowercase ASCII letter")]
    InvalidStart,
    /// The identifier contains a character outside `a-z`, `0-9` and `-`.
    #[error("identifier may only contain lowercase ASCII letters, digits and hyphens")]
    InvalidCharacter,
    /// The identifier contains two hyphens in a row.
    #[error("identifier must not contain consecutive hyphens")]
    ConsecutiveHyphens,
    /// The identifier ends with a hyphen.
    #[error("identifier must not end with a hyphen")]
    TrailingHyphen,
}

impl ExtensionId {
    /// Validates `value` and wraps it in an [`ExtensionId`].
    ///
    /// # Errors
    ///
    /// Returns an [`ExtensionIdError`] describing the first rule the value
    /// breaks.
    pub fn new(value: impl Into<String>) -> Result<Self, ExtensionIdError> {
        let value = value.into();
        validate(&value)?;
        Ok(Self(value))
    }

    /// Returns the identifier as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn validate(value: &str) -> Result<(), ExtensionIdError> {
    let len = value.chars().count();
    if !(MIN_LEN..=MAX_LEN).contains(&len) {
        return Err(ExtensionIdError::InvalidLength(len));
    }
    if !value.starts_with(|c: char| c.is_ascii_lowercase()) {
        return Err(ExtensionIdError::InvalidStart);
    }
    if !value
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(ExtensionIdError::InvalidCharacter);
    }
    if value.contains("--") {
        return Err(ExtensionIdError::ConsecutiveHyphens);
    }
    if value.ends_with('-') {
        return Err(ExtensionIdError::TrailingHyphen);
    }
    Ok(())
}

impl fmt::Display for ExtensionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ExtensionId {
    type Err = ExtensionIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<String> for ExtensionId {
    type Error = ExtensionIdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<ExtensionId> for String {
    fn from(id: ExtensionId) -> Self {
        id.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_identifiers() {
        for id in ["abc", "midnight-glass", "theme-2", "a1b", &"a".repeat(64)] {
            assert!(ExtensionId::new(id).is_ok(), "{id} should be valid");
        }
    }

    #[test]
    fn rejects_bad_length() {
        assert_eq!(
            ExtensionId::new("ab"),
            Err(ExtensionIdError::InvalidLength(2))
        );
        assert_eq!(
            ExtensionId::new("a".repeat(65)),
            Err(ExtensionIdError::InvalidLength(65))
        );
    }

    #[test]
    fn rejects_bad_start() {
        assert_eq!(
            ExtensionId::new("1abc"),
            Err(ExtensionIdError::InvalidStart)
        );
        assert_eq!(
            ExtensionId::new("-abc"),
            Err(ExtensionIdError::InvalidStart)
        );
        assert_eq!(ExtensionId::new("Abc"), Err(ExtensionIdError::InvalidStart));
    }

    #[test]
    fn rejects_bad_characters() {
        for id in ["abC", "ab_c", "ab c", "ab.c", "ab/c", "abç"] {
            assert_eq!(
                ExtensionId::new(id),
                Err(ExtensionIdError::InvalidCharacter),
                "{id} should be rejected"
            );
        }
    }

    #[test]
    fn rejects_bad_hyphens() {
        assert_eq!(
            ExtensionId::new("ab--c"),
            Err(ExtensionIdError::ConsecutiveHyphens)
        );
        assert_eq!(
            ExtensionId::new("abc-"),
            Err(ExtensionIdError::TrailingHyphen)
        );
    }

    #[test]
    fn display_and_parse_round_trip() {
        let id: ExtensionId = "nocturne".parse().unwrap();
        assert_eq!(id.to_string(), "nocturne");
        assert_eq!(String::from(id), "nocturne");
    }
}
