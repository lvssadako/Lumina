//! The official tier's sign-in: Discord's `OAuth2` authorization code grant
//! with PKCE, as a pure set of rules with no network and no randomness.
//!
//! The flow, for a program that cannot keep a secret ([ADR 0003]):
//!
//! 1. [`Login::new`] is given random bytes and a port, and makes the address of
//!    Discord's login page ([`Login::url`]). The user opens it in their browser.
//! 2. After they agree, the browser is sent to `http://127.0.0.1:<port>/callback`
//!    where the program is listening. [`Login::accept`] checks the first line of
//!    that request: the `state` must be the one made in step 1 (so a page that
//!    the user was tricked into opening cannot hand in someone else's code), the
//!    `iss` must be Discord's, and an `error` means they said no.
//! 3. [`Login::token_request`] is the form to post to [`TOKEN_URL`], proving
//!    with the PKCE verifier that the program asking is the one that started.
//! 4. [`parse_tokens`] reads the answer.
//!
//! Only two scopes are ever asked for ([`SCOPES`]): who the user is and which
//! servers they are in. That is all the official tier can show (see the ADR).
//!
//! Everything that comes back from the browser or from Discord is untrusted and
//! checked; every secret is a [`Token`] or a [`Form`], which do not print.
//!
//! [ADR 0003]: https://github.com/lvssadako/Lumina/blob/main/docs/adr/0003-discord-access-model.md

use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::{Snowflake, Token};

/// The application's client id. A client id is public (it is in the address of
/// the login page), but it exists only once the maintainer has registered the
/// application in Discord's developer portal; until then it is `None` and the
/// window says that signing in is not set up in this build.
///
/// To set it: create the application, turn on its public-client setting,
/// register every address from [`redirect_uri`] for [`REDIRECT_PORTS`], and
/// put the id here.
pub const OAUTH_CLIENT_ID: Option<&str> = None;

/// The ports the program listens on for the browser's return, tried in order.
/// Discord matches redirect addresses exactly, so each of them has to be
/// registered with the application, and there are a few in case one is taken.
pub const REDIRECT_PORTS: [u16; 5] = [49251, 49252, 49253, 49254, 49255];

/// The address of Discord's login page.
pub const AUTHORIZE_URL: &str = "https://discord.com/oauth2/authorize";
/// Where the authorization code and refresh tokens are exchanged.
pub const TOKEN_URL: &str = "https://discord.com/api/v10/oauth2/token";
/// Where a token is revoked when the user signs out.
pub const REVOKE_URL: &str = "https://discord.com/api/v10/oauth2/token/revoke";
/// What Discord names itself in the `iss` parameter of the answer (RFC 9207).
pub const ISSUER: &str = "https://discord.com";

/// The most bytes of a request line that [`Login::accept`] looks at.
pub const MAX_REQUEST_LINE: usize = 4096;

/// A permission Lumina can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Who the user is: name and avatar.
    Identify,
    /// Which servers the user is in, by name.
    Guilds,
}

impl Scope {
    /// The name Discord uses.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Identify => "identify",
            Self::Guilds => "guilds",
        }
    }
}

/// Every scope Lumina asks for, and no more.
pub const SCOPES: [Scope; 2] = [Scope::Identify, Scope::Guilds];

/// The scopes as Discord wants them: separated by spaces.
fn scope_param() -> String {
    SCOPES.map(Scope::as_str).join(" ")
}

/// The client id from [`OAUTH_CLIENT_ID`], if the application is registered.
#[must_use]
pub fn client_id() -> Option<Snowflake> {
    OAUTH_CLIENT_ID.and_then(|id| id.parse().ok())
}

/// The address the browser is sent back to, for `port`.
#[must_use]
pub fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}/callback")
}

/// Why a login could not be started.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum LoginError {
    /// The port is not one that the application has registered.
    #[error("port {0} is not one of the registered redirect ports")]
    UnregisteredPort(u16),
}

/// Why the browser's return was not accepted.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum CallbackError {
    /// Not a request for the callback address, or too long or badly formed.
    #[error("not the expected request")]
    NotTheCallback,
    /// The user said no, or Discord could not go on, and says why.
    #[error("sign-in was not completed ({0})")]
    Refused(String),
    /// The `state` is missing or is not the one this login made.
    #[error("the answer does not belong to this sign-in")]
    WrongState,
    /// The answer says it comes from somewhere other than Discord.
    #[error("the answer does not come from Discord")]
    WrongIssuer,
    /// No authorization code, or one that is not made of the usual characters.
    #[error("the answer has no usable code")]
    NoCode,
}

/// One sign-in in progress.
///
/// Holds the PKCE verifier and the `state` that tie the browser's return to
/// this program; both are made from the random bytes given to [`Login::new`].
#[derive(Clone)]
pub struct Login {
    client: Snowflake,
    port: u16,
    state: String,
    verifier: Token,
    challenge: String,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("client", &self.client)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Login {
    /// Starts a sign-in on `port`, one of [`REDIRECT_PORTS`]. `random` must come
    /// from the operating system's secure random source: the first 32 bytes
    /// make the verifier and the last 16 the `state`.
    ///
    /// # Errors
    ///
    /// [`LoginError::UnregisteredPort`] if `port` is not in [`REDIRECT_PORTS`].
    pub fn new(client: Snowflake, port: u16, random: [u8; 48]) -> Result<Self, LoginError> {
        if !REDIRECT_PORTS.contains(&port) {
            return Err(LoginError::UnregisteredPort(port));
        }
        let verifier = base64url(&random[..32]);
        let state = base64url(&random[32..]);
        let challenge = challenge(&verifier);
        Ok(Self {
            client,
            port,
            state,
            verifier: Token::new(verifier),
            challenge,
        })
    }

    /// The address the browser is sent back to.
    #[must_use]
    pub fn redirect_uri(&self) -> String {
        redirect_uri(self.port)
    }

    /// The address of Discord's login page, to open in the user's browser.
    #[must_use]
    pub fn url(&self) -> String {
        format!(
            "{AUTHORIZE_URL}?client_id={}&response_type=code&redirect_uri={}&scope={}\
             &state={}&code_challenge={}&code_challenge_method=S256",
            self.client,
            percent_encode(&self.redirect_uri()),
            percent_encode(&scope_param()),
            self.state,
            self.challenge,
        )
    }

    /// Checks the first line of the request the browser made on its return
    /// (`GET /callback?code=...&state=... HTTP/1.1`) and gives the
    /// authorization code in it.
    ///
    /// # Errors
    ///
    /// [`CallbackError`] if it is not the callback, the user refused, the
    /// `state` or the issuer is wrong, or there is no usable code.
    pub fn accept(&self, request_line: &str) -> Result<Token, CallbackError> {
        if request_line.len() > MAX_REQUEST_LINE {
            return Err(CallbackError::NotTheCallback);
        }
        let mut parts = request_line.trim_end_matches(['\r', '\n']).split(' ');
        let (Some("GET"), Some(target), Some("HTTP/1.1" | "HTTP/1.0"), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(CallbackError::NotTheCallback);
        };
        let query = target
            .strip_prefix("/callback?")
            .ok_or(CallbackError::NotTheCallback)?;
        let params = parse_query(query).ok_or(CallbackError::NotTheCallback)?;

        // A refusal is reported by Discord, but only believed if it is ours.
        if params.get("state") != Some(&self.state) {
            return Err(CallbackError::WrongState);
        }
        if let Some(issuer) = params.get("iss")
            && issuer != ISSUER
        {
            return Err(CallbackError::WrongIssuer);
        }
        if let Some(error) = params.get("error") {
            let reason: String = error
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .take(40)
                .collect();
            return Err(CallbackError::Refused(reason));
        }
        let code = params.get("code").ok_or(CallbackError::NoCode)?;
        let usable = !code.is_empty()
            && code.len() <= 512
            && code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b));
        if usable {
            Ok(Token::new(code.clone()))
        } else {
            Err(CallbackError::NoCode)
        }
    }

    /// The form to post to [`TOKEN_URL`] to trade `code` for tokens.
    #[must_use]
    pub fn token_request(&self, code: &Token) -> Form {
        Form::new(&[
            ("client_id", &self.client.to_string()),
            ("grant_type", "authorization_code"),
            ("code", code.expose()),
            ("redirect_uri", &self.redirect_uri()),
            ("code_verifier", self.verifier.expose()),
        ])
    }
}

/// The form to post to [`TOKEN_URL`] to get a new access token with a refresh
/// token.
#[must_use]
pub fn refresh_request(client: Snowflake, refresh: &Token) -> Form {
    Form::new(&[
        ("client_id", &client.to_string()),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh.expose()),
    ])
}

/// The form to post to [`REVOKE_URL`] to end a grant when the user signs out.
/// Revoking the refresh token also ends the access tokens made from it.
#[must_use]
pub fn revoke_request(client: Snowflake, token: &Token) -> Form {
    Form::new(&[
        ("client_id", &client.to_string()),
        ("token", token.expose()),
        ("token_type_hint", "refresh_token"),
    ])
}

/// A `application/x-www-form-urlencoded` body that may hold a secret: it prints
/// as its length, and the text is reachable only through [`Form::as_str`].
#[derive(Clone, PartialEq, Eq)]
pub struct Form {
    text: String,
}

impl Form {
    fn new(fields: &[(&str, &str)]) -> Self {
        let text = fields
            .iter()
            .map(|(name, value)| format!("{name}={}", percent_encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        Self { text }
    }

    /// The body to send. Never log it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl fmt::Debug for Form {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Form({} bytes)", self.text.len())
    }
}

/// What a successful exchange gives.
#[derive(Clone)]
pub struct Tokens {
    /// Proves who the user is to Discord's REST interface, for a while.
    pub access: Token,
    /// Gets a new access token without asking the user again.
    pub refresh: Option<Token>,
    /// How long the access token lasts, from the moment of the answer.
    pub expires_in: Duration,
}

impl fmt::Debug for Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tokens")
            .field("expires_in", &self.expires_in)
            .finish_non_exhaustive()
    }
}

/// Why the answer to a token request was not accepted.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum TokenError {
    /// Discord refused, with the error name it gave.
    #[error("Discord refused the sign-in ({0})")]
    Refused(String),
    /// Not JSON of the expected shape.
    #[error("the answer could not be understood")]
    Malformed,
    /// A token type other than `Bearer`.
    #[error("the answer is for a kind of token Lumina does not use")]
    WrongType,
    /// Fewer permissions were granted than were asked for.
    #[error("the permissions granted are fewer than asked for")]
    MissingScope,
    /// A lifetime of zero, or one beyond what is plausible.
    #[error("the token's lifetime is not plausible")]
    BadLifetime,
}

/// The longest lifetime for an access token that is believed: a year.
const MAX_LIFETIME: u64 = 365 * 24 * 60 * 60;

#[derive(Deserialize)]
struct RawTokens {
    access_token: Option<String>,
    refresh_token: Option<String>,
    token_type: Option<String>,
    expires_in: Option<u64>,
    scope: Option<String>,
    error: Option<String>,
}

/// Reads Discord's answer to a token request.
///
/// # Errors
///
/// [`TokenError`] if Discord refused, the answer is not what a grant looks
/// like, or it gives fewer permissions than [`SCOPES`].
pub fn parse_tokens(json: &str) -> Result<Tokens, TokenError> {
    let raw: RawTokens = serde_json::from_str(json).map_err(|_| TokenError::Malformed)?;
    if let Some(error) = raw.error {
        let reason: String = error
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(40)
            .collect();
        return Err(TokenError::Refused(reason));
    }
    let access = raw
        .access_token
        .filter(|token| !token.is_empty())
        .ok_or(TokenError::Malformed)?;
    if !raw
        .token_type
        .as_deref()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("bearer"))
    {
        return Err(TokenError::WrongType);
    }
    let granted = raw.scope.unwrap_or_default();
    let granted: Vec<&str> = granted.split(' ').collect();
    if !SCOPES.iter().all(|scope| granted.contains(&scope.as_str())) {
        return Err(TokenError::MissingScope);
    }
    let seconds = raw.expires_in.ok_or(TokenError::Malformed)?;
    if seconds == 0 || seconds > MAX_LIFETIME {
        return Err(TokenError::BadLifetime);
    }
    Ok(Tokens {
        access: Token::new(access),
        refresh: raw
            .refresh_token
            .filter(|token| !token.is_empty())
            .map(Token::new),
        expires_in: Duration::from_secs(seconds),
    })
}

/// The PKCE challenge of a verifier: the unpadded base64url of its SHA-256.
fn challenge(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

/// Base64 with the URL-safe alphabet and no padding (RFC 4648, section 5).
fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let block = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let number = (u32::from(block[0]) << 16) | (u32::from(block[1]) << 8) | u32::from(block[2]);
        let letters = chunk.len() + 1;
        for index in 0..letters {
            let sextet = (number >> (18 - 6 * index)) & 0x3f;
            out.push(char::from(ALPHABET[sextet as usize]));
        }
    }
    out
}

/// Percent-encodes everything but the unreserved characters of RFC 3986.
fn percent_encode(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

/// Undoes [`percent_encode`], and `+` as a space. `None` for a bad escape or
/// bytes that are not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let hex = text.get(index + 1..index + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Splits a query into its names and values. `None` if a name is repeated or
/// anything is badly escaped.
fn parse_query(query: &str) -> Option<std::collections::HashMap<String, String>> {
    let mut params = std::collections::HashMap::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (name, value) = (percent_decode(name)?, percent_decode(value)?);
        if params.insert(name, value).is_some() {
            return None;
        }
    }
    Some(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> Snowflake {
        Snowflake::new(1_234_567_890_123_456_789).unwrap()
    }

    fn login() -> Login {
        let mut random = [0_u8; 48];
        for (index, byte) in random.iter_mut().enumerate() {
            *byte = u8::try_from(index).unwrap();
        }
        Login::new(client(), REDIRECT_PORTS[0], random).unwrap()
    }

    fn callback(query: &str) -> String {
        format!("GET /callback?{query} HTTP/1.1\r\n")
    }

    #[test]
    fn the_challenge_is_the_one_in_rfc_7636() {
        // Appendix B of RFC 7636.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn base64url_matches_the_rfc_4648_vectors_without_padding() {
        for (input, output) in [
            ("", ""),
            ("f", "Zg"),
            ("fo", "Zm8"),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg"),
            ("fooba", "Zm9vYmE"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64url(input.as_bytes()), output, "{input:?}");
        }
        // The URL-safe letters, not + and /.
        assert_eq!(base64url(&[0xfb, 0xff, 0xbf]), "-_-_");
    }

    #[test]
    fn the_verifier_is_long_enough_and_made_of_the_allowed_characters() {
        let login = login();
        let verifier = login.verifier.expose();
        assert_eq!(verifier.len(), 43, "32 bytes");
        assert!(
            verifier
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        );
        assert_eq!(login.challenge, challenge(verifier));
        assert_eq!(login.state.len(), 22, "16 bytes");
    }

    #[test]
    fn different_random_bytes_make_different_logins() {
        let a = Login::new(client(), REDIRECT_PORTS[0], [1; 48]).unwrap();
        let b = Login::new(client(), REDIRECT_PORTS[0], [2; 48]).unwrap();
        assert_ne!(a.state, b.state);
        assert_ne!(a.challenge, b.challenge);
        assert_ne!(a.url(), b.url());
    }

    #[test]
    fn only_registered_ports_start_a_login() {
        for port in [0, 80, 8080, 49250, 49256] {
            assert_eq!(
                Login::new(client(), port, [0; 48]).unwrap_err(),
                LoginError::UnregisteredPort(port)
            );
        }
        for port in REDIRECT_PORTS {
            assert!(Login::new(client(), port, [0; 48]).is_ok());
        }
    }

    #[test]
    fn the_login_address_asks_for_exactly_the_two_scopes_with_pkce() {
        let login = login();
        let url = login.url();
        assert!(
            url.starts_with("https://discord.com/oauth2/authorize?"),
            "{url}"
        );
        for part in [
            "client_id=1234567890123456789",
            "response_type=code",
            "redirect_uri=http%3A%2F%2F127.0.0.1%3A49251%2Fcallback",
            "scope=identify%20guilds",
            "code_challenge_method=S256",
        ] {
            assert!(url.contains(part), "{part} in {url}");
        }
        assert!(url.contains(&format!("state={}", login.state)));
        assert!(url.contains(&format!("code_challenge={}", login.challenge)));
        // The verifier itself never leaves the program in this address.
        assert!(!url.contains(login.verifier.expose()));
        // No other scope sneaks in.
        assert_eq!(scope_param(), "identify guilds");
        assert!(!url.contains("email") && !url.contains("messages"));
    }

    #[test]
    fn a_proper_return_gives_the_code() {
        let login = login();
        let line = callback(&format!(
            "code=abc123XYZ&state={}&iss=https%3A%2F%2Fdiscord.com",
            login.state
        ));
        assert_eq!(login.accept(&line).unwrap().expose(), "abc123XYZ");
        // `iss` is optional, the order does not matter and HTTP/1.0 is fine.
        let line = format!("GET /callback?state={}&code=abc HTTP/1.0", login.state);
        assert_eq!(login.accept(&line).unwrap().expose(), "abc");
    }

    #[test]
    fn a_return_with_the_wrong_or_missing_state_is_rejected() {
        let login = login();
        for query in [
            "code=abc&state=nope".to_owned(),
            "code=abc".to_owned(),
            "code=abc&state=".to_owned(),
            format!("code=abc&state={}x", login.state),
            // An error cannot get past the check either.
            "error=access_denied&state=nope".to_owned(),
        ] {
            assert_eq!(
                login.accept(&callback(&query)).unwrap_err(),
                CallbackError::WrongState,
                "{query}"
            );
        }
    }

    #[test]
    fn a_return_from_another_issuer_is_rejected() {
        let login = login();
        let line = callback(&format!(
            "code=abc&state={}&iss=https%3A%2F%2Fevil.example",
            login.state
        ));
        assert_eq!(login.accept(&line).unwrap_err(), CallbackError::WrongIssuer);
    }

    #[test]
    fn saying_no_is_a_refusal_not_a_crash() {
        let login = login();
        let line = callback(&format!(
            "error=access_denied&error_description=The+resource+owner&state={}",
            login.state
        ));
        assert_eq!(
            login.accept(&line).unwrap_err(),
            CallbackError::Refused("access_denied".to_owned())
        );
        // The reason is cut down to something harmless to show.
        let line = callback(&format!("error=%3Cscript%3Ealert(1)&state={}", login.state));
        assert_eq!(
            login.accept(&line).unwrap_err(),
            CallbackError::Refused("scriptalert1".to_owned())
        );
    }

    #[test]
    fn the_unreserved_characters_are_allowed_in_a_code_and_a_long_reason_is_cut() {
        let login = login();
        let line = callback(&format!("code=a-b.c_d~e&state={}", login.state));
        assert_eq!(login.accept(&line).unwrap().expose(), "a-b.c_d~e");
        let line = callback(&format!("error={}&state={}", "a".repeat(100), login.state));
        assert_eq!(
            login.accept(&line).unwrap_err(),
            CallbackError::Refused("a".repeat(40))
        );
        let reply = format!(r#"{{"error":"{}"}}"#, "b".repeat(100));
        assert_eq!(
            parse_tokens(&reply).unwrap_err(),
            TokenError::Refused("b".repeat(40))
        );
    }

    #[test]
    fn codes_that_are_empty_missing_or_odd_are_rejected() {
        let login = login();
        for query in [
            format!("state={}", login.state),
            format!("code=&state={}", login.state),
            format!("code=a%20b&state={}", login.state),
            format!("code=a%2Fb&state={}", login.state),
            format!("code={}&state={}", "a".repeat(513), login.state),
        ] {
            assert_eq!(
                login.accept(&callback(&query)).unwrap_err(),
                CallbackError::NoCode,
                "{query}"
            );
        }
    }

    #[test]
    fn requests_that_are_not_the_callback_are_rejected() {
        let login = login();
        let good = format!("code=abc&state={}", login.state);
        for line in [
            String::new(),
            "GET / HTTP/1.1".to_owned(),
            format!("POST /callback?{good} HTTP/1.1"),
            format!("GET /other?{good} HTTP/1.1"),
            format!("GET /callback/?{good} HTTP/1.1"),
            format!("GET /callbackx?{good} HTTP/1.1"),
            format!("GET /callback?{good} HTTP/2"),
            format!("GET /callback?{good}"),
            format!("GET  /callback?{good} HTTP/1.1"),
            format!("GET /callback?{good} HTTP/1.1 extra"),
            format!("GET http://evil.example/callback?{good} HTTP/1.1"),
            // The same name twice: which one counts?
            format!("GET /callback?{good}&code=other HTTP/1.1"),
            format!("GET /callback?{good}&bad=%zz HTTP/1.1"),
            format!("GET /callback?{good}&bad=%ff HTTP/1.1"),
            format!(
                "GET /callback?{good}&pad={} HTTP/1.1",
                "a".repeat(MAX_REQUEST_LINE)
            ),
        ] {
            assert_eq!(
                login.accept(&line).unwrap_err(),
                CallbackError::NotTheCallback,
                "{line:.80}"
            );
        }
    }

    #[test]
    fn the_token_request_proves_the_verifier_and_prints_nothing() {
        let login = login();
        let code = Token::new("the-code");
        let form = login.token_request(&code);
        let text = form.as_str();
        for part in [
            "client_id=1234567890123456789",
            "grant_type=authorization_code",
            "code=the-code",
            "redirect_uri=http%3A%2F%2F127.0.0.1%3A49251%2Fcallback",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert!(text.contains(&format!("code_verifier={}", login.verifier.expose())));
        assert!(!text.contains("client_secret"));
        let shown = format!("{form:?} {login:?} {code:?}");
        assert!(!shown.contains("the-code") && !shown.contains(login.verifier.expose()));
        assert!(!shown.contains(&login.state));
    }

    #[test]
    fn refresh_and_revoke_forms_say_what_they_are() {
        let token = Token::new("r/t+k");
        let refresh = refresh_request(client(), &token);
        assert_eq!(
            refresh.as_str(),
            "client_id=1234567890123456789&grant_type=refresh_token&refresh_token=r%2Ft%2Bk"
        );
        let revoke = revoke_request(client(), &token);
        assert_eq!(
            revoke.as_str(),
            "client_id=1234567890123456789&token=r%2Ft%2Bk&token_type_hint=refresh_token"
        );
        assert!(!format!("{refresh:?}{revoke:?}").contains("r%2Ft"));
    }

    const GRANT: &str = r#"{"access_token":"at","token_type":"Bearer","expires_in":604800,
        "refresh_token":"rt","scope":"identify guilds"}"#;

    #[test]
    fn a_grant_is_read_into_tokens_that_do_not_print() {
        let tokens = parse_tokens(GRANT).unwrap();
        assert_eq!(tokens.access.expose(), "at");
        assert_eq!(tokens.refresh.as_ref().map(Token::expose), Some("rt"));
        assert_eq!(tokens.expires_in, Duration::from_hours(168));
        let shown = format!("{tokens:?}");
        assert!(!shown.contains("at\"") && !shown.contains("rt"), "{shown}");
        // A grant without a refresh token is fine; with extra scopes too.
        let tokens = parse_tokens(
            r#"{"access_token":"a","token_type":"bearer","expires_in":60,"scope":"guilds identify email"}"#,
        )
        .unwrap();
        assert!(tokens.refresh.is_none());
    }

    #[test]
    fn answers_that_are_not_a_grant_are_errors() {
        let cases = [
            ("", TokenError::Malformed),
            ("[]", TokenError::Malformed),
            ("{}", TokenError::Malformed),
            (r#"{"access_token":""}"#, TokenError::Malformed),
            (
                r#"{"error":"invalid_grant","error_description":"Invalid code"}"#,
                TokenError::Refused("invalid_grant".to_owned()),
            ),
            (
                r#"{"access_token":"a","token_type":"Basic","expires_in":60,"scope":"identify guilds"}"#,
                TokenError::WrongType,
            ),
            (
                r#"{"access_token":"a","expires_in":60,"scope":"identify guilds"}"#,
                TokenError::WrongType,
            ),
            (
                r#"{"access_token":"a","token_type":"Bearer","expires_in":60,"scope":"identify"}"#,
                TokenError::MissingScope,
            ),
            (
                r#"{"access_token":"a","token_type":"Bearer","expires_in":60}"#,
                TokenError::MissingScope,
            ),
            (
                r#"{"access_token":"a","token_type":"Bearer","scope":"identify guilds"}"#,
                TokenError::Malformed,
            ),
            (
                r#"{"access_token":"a","token_type":"Bearer","expires_in":0,"scope":"identify guilds"}"#,
                TokenError::BadLifetime,
            ),
            (
                r#"{"access_token":"a","token_type":"Bearer","expires_in":99999999999,"scope":"identify guilds"}"#,
                TokenError::BadLifetime,
            ),
        ];
        for (json, expected) in cases {
            assert_eq!(parse_tokens(json).unwrap_err(), expected, "{json}");
        }
    }

    #[test]
    fn a_refusal_shows_only_harmless_characters() {
        let error = parse_tokens(r#"{"error":"<b>bad token</b>"}"#).unwrap_err();
        assert_eq!(error, TokenError::Refused("bbadtokenb".to_owned()));
    }

    #[test]
    fn percent_coding_round_trips_and_refuses_bad_escapes() {
        let text = "a b/c?d=e&f+g%h~é☃";
        assert_eq!(percent_decode(&percent_encode(text)).as_deref(), Some(text));
        assert_eq!(percent_encode("a b"), "a%20b");
        assert_eq!(percent_decode("a+b").as_deref(), Some("a b"));
        for bad in ["%", "%1", "%zz", "%ff", "%c3"] {
            assert_eq!(percent_decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_client_id_is_unset_until_the_application_exists() {
        // This build has no registered application, and says so by having no id.
        assert_eq!(OAUTH_CLIENT_ID, None);
        assert_eq!(client_id(), None);
        assert_eq!(redirect_uri(49251), "http://127.0.0.1:49251/callback");
    }
}
