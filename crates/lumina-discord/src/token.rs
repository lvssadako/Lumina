use std::fmt;

/// A Discord credential.
///
/// The value is deliberately hard to leak by accident:
///
/// - [`Debug`] prints `Token(<redacted>)`,
/// - there is no `Display` and no `Serialize` implementation,
/// - the secret is only reachable through the explicit [`Token::expose`].
///
/// Persist tokens in the operating system's credential store, never in plain
/// text files.
///
/// ```
/// use lumina_discord::Token;
///
/// let token = Token::new("secret-value");
/// assert_eq!(format!("{token:?}"), "Token(<redacted>)");
/// assert_eq!(token.expose(), "secret-value");
/// ```
#[derive(Clone)]
pub struct Token(String);

impl Token {
    /// Wraps a raw credential.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Returns the raw credential. Call this only at the point where it is
    /// sent to Discord, and never log the result.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_contains_the_secret() {
        let token = Token::new("super-secret-value");
        assert!(!format!("{token:?}").contains("super-secret-value"));
        assert!(!format!("{token:#?}").contains("super-secret-value"));
    }

    #[test]
    fn debug_output_stays_redacted_inside_other_types() {
        #[derive(Debug)]
        #[allow(dead_code)]
        struct Session {
            token: Token,
        }
        let session = Session {
            token: Token::new("super-secret-value"),
        };
        assert!(!format!("{session:?}").contains("super-secret-value"));
    }

    #[test]
    fn expose_returns_the_original_value() {
        assert_eq!(Token::new("abc").expose(), "abc");
    }
}
