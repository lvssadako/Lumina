use std::fmt;
use std::str::FromStr;

use serde::Deserialize;
use thiserror::Error;

/// A Discord identifier: servers, channels, users and messages all use one.
///
/// Discord sends them as strings of digits because they do not fit a JSON
/// number in every language. Parsing one rejects anything else, so the rest of
/// the code never handles an id that is not a number.
///
/// ```
/// use lumina_discord::Snowflake;
///
/// let id: Snowflake = "175928847299117063".parse().unwrap();
/// assert_eq!(id.get(), 175_928_847_299_117_063);
/// assert_eq!(id.to_string(), "175928847299117063");
/// assert!("12a".parse::<Snowflake>().is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
pub struct Snowflake(u64);

/// Why a string is not a [`Snowflake`].
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum SnowflakeError {
    /// Empty, or something other than ASCII digits (a sign, spaces, a letter).
    #[error("an id is made of digits only")]
    NotDigits,
    /// Too big for 64 bits.
    #[error("the id does not fit in 64 bits")]
    TooLarge,
    /// Zero is never a real id.
    #[error("an id is never zero")]
    Zero,
}

impl Snowflake {
    /// An id from a number, or `None` for zero, which is never a real id.
    ///
    /// ```
    /// use lumina_discord::Snowflake;
    ///
    /// assert_eq!(Snowflake::new(7).map(Snowflake::get), Some(7));
    /// assert_eq!(Snowflake::new(0), None);
    /// ```
    #[must_use]
    pub fn new(number: u64) -> Option<Self> {
        (number != 0).then_some(Self(number))
    }

    /// The number inside.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
}

impl FromStr for Snowflake {
    type Err = SnowflakeError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // `u64::from_str` would accept a leading `+`.
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(SnowflakeError::NotDigits);
        }
        match text.parse::<u64>() {
            Ok(0) => Err(SnowflakeError::Zero),
            Ok(number) => Ok(Self(number)),
            Err(_) => Err(SnowflakeError::TooLarge),
        }
    }
}

impl TryFrom<String> for Snowflake {
    type Error = SnowflakeError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for Snowflake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_parse_and_print_back() {
        let id: Snowflake = "80351110224678912".parse().unwrap();
        assert_eq!(id.get(), 80_351_110_224_678_912);
        assert_eq!(id.to_string(), "80351110224678912");
    }

    #[test]
    fn the_largest_id_parses_and_one_more_does_not() {
        assert_eq!(
            u64::MAX
                .to_string()
                .parse::<Snowflake>()
                .map(Snowflake::get),
            Ok(u64::MAX)
        );
        assert_eq!(
            "18446744073709551616".parse::<Snowflake>(),
            Err(SnowflakeError::TooLarge)
        );
    }

    #[test]
    fn anything_but_digits_is_refused() {
        for text in [
            "", "+1", "-1", " 1", "1 ", "1_000", "0x10", "１２", "1.0", "abc",
        ] {
            assert_eq!(
                text.parse::<Snowflake>(),
                Err(SnowflakeError::NotDigits),
                "{text:?}"
            );
        }
    }

    #[test]
    fn zero_is_refused_even_with_leading_zeros() {
        assert_eq!("0".parse::<Snowflake>(), Err(SnowflakeError::Zero));
        assert_eq!("000".parse::<Snowflake>(), Err(SnowflakeError::Zero));
        assert_eq!("007".parse::<Snowflake>().map(Snowflake::get), Ok(7));
    }

    #[test]
    fn an_id_made_from_a_number_is_never_zero() {
        assert_eq!(Snowflake::new(0), None);
        assert_eq!(Snowflake::new(1).map(Snowflake::get), Some(1));
        assert_eq!(Snowflake::new(u64::MAX).map(Snowflake::get), Some(u64::MAX));
        assert_eq!(Snowflake::new(42), "42".parse().ok());
    }

    #[test]
    fn json_wants_a_string_of_digits() {
        let id: Snowflake = serde_json::from_str("\"42\"").unwrap();
        assert_eq!(id.get(), 42);
        assert!(serde_json::from_str::<Snowflake>("42").is_err());
        assert!(serde_json::from_str::<Snowflake>("\"x\"").is_err());
        assert!(serde_json::from_str::<Snowflake>("null").is_err());
    }
}
