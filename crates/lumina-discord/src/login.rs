//! How the session tier signs in with the account's own credentials, with no
//! network.
//!
//! This is the sign-in the maintainer chose for the session tier (ADR 0003):
//! the user types their email (or phone number) and password into Lumina and,
//! if the account has a second factor, a code. Discord's answer is one of
//! three things: the account's token, a *ticket* that a second-factor code must
//! be sent with, or a refusal. The code that sends the requests is in
//! `lumina-net`; this module knows what to say ([`login_request`],
//! [`second_factor_request`], [`sms_request`]) and how to read the answers
//! ([`parse_login`], [`parse_second_factor`], [`parse_sms_sent`]).
//!
//! The requests are not documented by Discord. They are written from the
//! community's notes on how Discord's own apps sign in, and **nothing here has
//! been run against Discord**: a field that is not as the notes say shows up
//! as a refusal the user can read, never as a guess.
//!
//! # What this module holds to
//!
//! - The password and the second-factor code are [`Password`] and
//!   [`SecondFactorCode`]: they print as nothing, have no `Display` and no
//!   `Serialize`, are overwritten with zeroes when dropped, and are reachable
//!   only through `expose`, at the point the request is written. The request
//!   body that holds them ([`Body`]) is overwritten too. The program cannot reach
//!   the copies the toolkit and the network library make while the text is
//!   typed and sent; that is the limit of "held only for the sign-in".
//! - Nothing a server says is put in an error: an answer is classified, and the
//!   words of [`LoginError`] are Lumina's own.
//! - **A captcha is never solved, passed on or got around.** When Discord asks
//!   for one ([`LoginError::CaptchaRequired`]) the sign-in stops and says so.
//! - Lumina says what it is in its `User-Agent` (`lumina-net`) and does not
//!   copy the identification of Discord's own apps.
//! - A token that came from here is a [`Token`] like any other: it goes to the
//!   operating system's credential store and nowhere else.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::Token;
use crate::rate_limit::parse_seconds;

/// Where the interface the session tier signs in with lives.
pub const API_BASE: &str = "https://discord.com/api/v9";

/// The largest answer that is read: the answers are a few hundred bytes.
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// The most characters of an email address or phone number.
const MAX_IDENTIFIER_CHARS: usize = 320;
/// The most characters of a password. Discord's own limit is 72.
const MAX_PASSWORD_CHARS: usize = 128;
/// The most characters of a second-factor code. Backup codes are the longest.
const MAX_CODE_CHARS: usize = 16;
/// The most bytes of a token or a ticket.
const MAX_CREDENTIAL_BYTES: usize = 1024;
/// How long to wait after "too many requests" without a usable `Retry-After`.
const DEFAULT_RETRY: Duration = Duration::from_secs(1);

/// What is wrong with something the user typed.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum InputError {
    /// There is nothing in it.
    #[error("this is empty")]
    Empty,
    /// It is longer than anything Discord would take.
    #[error("this is too long")]
    TooLong,
    /// It holds a character that is not text (a line break, for example).
    #[error("this holds a character that cannot be part of it")]
    Control,
    /// A code is letters, digits and dashes.
    #[error("a code has only letters, digits and dashes")]
    NotACode,
}

/// The email address or phone number the account signs in with.
///
/// It is not a credential, but it is the user's, so it prints as nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct Identifier(String);

impl Identifier {
    /// Checks what the user typed: spaces around it are dropped.
    ///
    /// # Errors
    ///
    /// [`InputError::Empty`], [`InputError::TooLong`] or [`InputError::Control`].
    pub fn new(value: &str) -> Result<Self, InputError> {
        let value = value.trim();
        if value.is_empty() {
            return Err(InputError::Empty);
        }
        if value.chars().count() > MAX_IDENTIFIER_CHARS {
            return Err(InputError::TooLong);
        }
        if value.chars().any(char::is_control) {
            return Err(InputError::Control);
        }
        Ok(Self(value.to_owned()))
    }

    /// The text, for the request. Never log it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Identifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Identifier(<redacted>)")
    }
}

/// The account's password, for the sign-in and for nothing else.
///
/// It prints as nothing, cannot be displayed or serialised, and is overwritten
/// with zeroes when dropped. It is not [`Clone`]: there is one, and it is
/// consumed by the sign-in or dropped.
///
/// ```
/// use lumina_discord::login::Password;
///
/// let password = Password::new("correct horse".to_owned()).unwrap();
/// assert_eq!(format!("{password:?}"), "Password(<redacted>)");
/// ```
pub struct Password(Zeroizing<String>);

impl Password {
    /// Checks what the user typed. Spaces are part of a password and stay.
    ///
    /// # Errors
    ///
    /// [`InputError::Empty`], [`InputError::TooLong`] or [`InputError::Control`].
    /// The text is overwritten when it is refused.
    pub fn new(value: String) -> Result<Self, InputError> {
        let value = Zeroizing::new(value);
        if value.is_empty() {
            return Err(InputError::Empty);
        }
        if value.chars().count() > MAX_PASSWORD_CHARS {
            return Err(InputError::TooLong);
        }
        if value.chars().any(char::is_control) {
            return Err(InputError::Control);
        }
        Ok(Self(value))
    }

    /// The text, for the request. Never log it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(<redacted>)")
    }
}

/// A second-factor code: the six digits of an authenticator app or of a text
/// message, or a backup code. Held like a [`Password`].
pub struct SecondFactorCode(Zeroizing<String>);

impl SecondFactorCode {
    /// Checks what the user typed: spaces anywhere in it are dropped (codes are
    /// shown in groups), and what is left is letters, digits and dashes.
    ///
    /// # Errors
    ///
    /// [`InputError::Empty`], [`InputError::TooLong`] or [`InputError::NotACode`].
    /// The text is overwritten when it is refused.
    pub fn new(value: String) -> Result<Self, InputError> {
        let value = Zeroizing::new(value);
        let mut code = Zeroizing::new(String::with_capacity(MAX_CODE_CHARS));
        for c in value.chars().filter(|c| !c.is_whitespace()) {
            if code.chars().count() >= MAX_CODE_CHARS {
                return Err(InputError::TooLong);
            }
            if !(c.is_ascii_alphanumeric() || c == '-') {
                return Err(InputError::NotACode);
            }
            code.push(c);
        }
        if code.is_empty() {
            return Err(InputError::Empty);
        }
        Ok(Self(code))
    }

    /// The code, for the request. Never log it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecondFactorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecondFactorCode(<redacted>)")
    }
}

/// The ticket Discord gives when the account has a second factor. It is what
/// a code is sent *with*, so it is kept like a credential.
#[derive(Clone, PartialEq, Eq)]
pub struct Ticket(String);

impl Ticket {
    /// The text, for the request. Never log it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Ticket(<redacted>)")
    }
}

/// How a second-factor code is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// The code of an authenticator app, or a backup code.
    Totp,
    /// A code sent by text message ([`sms_request`] asks for it).
    Sms,
    /// A backup code, when the account has no authenticator app.
    Backup,
}

impl Method {
    /// The last part of the address the code is sent to.
    fn segment(self) -> &'static str {
        match self {
            Self::Totp => "totp",
            Self::Sms => "sms",
            Self::Backup => "backup",
        }
    }
}

/// Which second factors the account has, among those Lumina can use. A
/// security key (WebAuthn) is not one of them: it needs the browser.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Methods {
    /// An authenticator app (its codes and the backup codes are accepted).
    pub totp: bool,
    /// Codes by text message.
    pub sms: bool,
    /// Backup codes.
    pub backup: bool,
}

impl Methods {
    /// The ways to give a code, the best first: an authenticator app (which
    /// takes backup codes as well), then a text message, then backup codes
    /// alone.
    #[must_use]
    pub fn list(self) -> Vec<Method> {
        let mut methods = Vec::with_capacity(3);
        if self.totp {
            methods.push(Method::Totp);
        }
        if self.sms {
            methods.push(Method::Sms);
        }
        if self.backup && !self.totp {
            methods.push(Method::Backup);
        }
        methods
    }
}

/// What Discord asked for after the password: a code, to be sent with the
/// ticket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Challenge {
    ticket: Ticket,
    instance: Option<String>,
    methods: Methods,
}

impl Challenge {
    /// The ways the account can give a code.
    #[must_use]
    pub fn methods(&self) -> Methods {
        self.methods
    }
}

/// The request body, which holds a password or a code. It is overwritten with
/// zeroes when dropped and prints as its length.
pub struct Body(Zeroizing<Vec<u8>>);

impl Body {
    /// The JSON text, as bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Body({} bytes)", self.0.len())
    }
}

/// A `POST` to send, with its JSON body.
#[derive(Debug)]
pub struct Request {
    /// The whole address.
    pub url: String,
    /// What to send.
    pub body: Body,
}

/// Writes a JSON body into one buffer that is big enough from the start, so
/// that no smaller copy of a secret is left behind by the buffer growing.
fn body<T: Serialize>(value: &T, secret_bytes: usize) -> Body {
    // Quotes, backslashes and control characters grow by at most six bytes.
    let mut out = Zeroizing::new(Vec::with_capacity(secret_bytes * 6 + 256));
    // Writing to a `Vec` and these plain structs cannot fail; if it ever did,
    // the body would be empty and Discord would refuse it.
    let _ = serde_json::to_writer(&mut *out, value);
    Body(out)
}

fn url(path: &str) -> String {
    format!("{API_BASE}{path}")
}

/// The request that signs in with the account's credentials.
#[must_use]
pub fn login_request(identifier: &Identifier, password: &Password) -> Request {
    #[derive(Serialize)]
    struct Credentials<'a> {
        login: &'a str,
        password: &'a str,
        undelete: bool,
    }
    Request {
        url: url("/auth/login"),
        body: body(
            &Credentials {
                login: identifier.expose(),
                password: password.expose(),
                // A disabled or deleted account is restored in Discord, by the
                // user, not by a program that was only asked to sign in.
                undelete: false,
            },
            identifier.expose().len() + password.expose().len(),
        ),
    }
}

/// The request that sends the second-factor code with the ticket.
#[must_use]
pub fn second_factor_request(
    challenge: &Challenge,
    method: Method,
    code: &SecondFactorCode,
) -> Request {
    #[derive(Serialize)]
    struct Verify<'a> {
        code: &'a str,
        ticket: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        login_instance_id: Option<&'a str>,
    }
    Request {
        url: url(&format!("/auth/mfa/{}", method.segment())),
        body: body(
            &Verify {
                code: code.expose(),
                ticket: challenge.ticket.expose(),
                login_instance_id: challenge.instance.as_deref(),
            },
            code.expose().len() + challenge.ticket.expose().len(),
        ),
    }
}

/// The request that has Discord send a code by text message.
#[must_use]
pub fn sms_request(challenge: &Challenge) -> Request {
    #[derive(Serialize)]
    struct Send<'a> {
        ticket: &'a str,
    }
    Request {
        url: url("/auth/mfa/sms/send"),
        body: body(
            &Send {
                ticket: challenge.ticket.expose(),
            },
            challenge.ticket.expose().len(),
        ),
    }
}

/// The request that ends a session at Discord, sent with the token as its
/// `Authorization`.
#[must_use]
pub fn logout_request() -> Request {
    Request {
        url: url("/auth/logout"),
        body: body(&serde_json::json!({}), 0),
    }
}

/// What came of the password.
#[derive(Clone, Debug)]
pub enum Outcome {
    /// The account has no second factor, and Discord gave its token.
    SignedIn(SignedIn),
    /// A code is needed as well.
    SecondFactor(Challenge),
}

/// A completed sign-in.
#[derive(Clone, Debug)]
pub struct SignedIn {
    /// The account's token: keep it in the credential store, show it nowhere.
    pub token: Token,
    /// Discord wants the password changed before the account is used further.
    /// Lumina does not change passwords: it says so and the user does it in
    /// Discord.
    pub must_change_password: bool,
}

/// Why a sign-in step did not work.
///
/// The words are Lumina's own and say nothing of what the server sent.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum LoginError {
    /// The email or the password is not right.
    #[error("Discord does not accept this email or password")]
    InvalidCredentials,
    /// The second-factor code is not right, or has expired.
    #[error("Discord does not accept this code")]
    InvalidCode,
    /// Discord asks for a captcha before it lets this program sign in.
    #[error(
        "Discord asks for a captcha before it lets this program sign in. Lumina does not solve captchas, so it cannot sign in this way right now"
    )]
    CaptchaRequired,
    /// Discord wants the sign-in from a new place confirmed first, by email or
    /// text message.
    #[error(
        "Discord wants you to confirm this sign-in first (look in your email or your phone), then try again"
    )]
    VerificationRequired,
    /// The account is disabled.
    #[error("this account is disabled; restore it in Discord, Lumina does not")]
    AccountDisabled,
    /// The account is marked for deletion.
    #[error("this account is marked for deletion; restore it in Discord, Lumina does not")]
    MarkedForDeletion,
    /// Discord has suspended the account.
    #[error("Discord has suspended this account")]
    Suspended,
    /// The account has a second factor, but none that Lumina can use (a
    /// security key, for example).
    #[error("this account only has a second factor that Lumina cannot use yet (a security key)")]
    NoSupportedSecondFactor,
    /// Too many requests: try again after this long.
    #[error("Discord asks to wait {0:?}")]
    RateLimited(Duration),
    /// Discord had a problem; trying again later may work.
    #[error("Discord had a problem (status {0})")]
    Server(u16),
    /// Any other refusal.
    #[error("Discord refused the request (status {0})")]
    Refused(u16),
    /// The body is larger than [`MAX_BODY_BYTES`].
    #[error("the answer is too large")]
    TooLarge,
    /// The body is not what was asked for.
    #[error("the answer could not be understood")]
    Malformed,
}

/// A token or a ticket as Discord sends them: letters, digits and a few signs,
/// and not absurdly long.
fn credential(value: &str) -> Option<String> {
    (!value.is_empty()
        && value.len() <= MAX_CREDENTIAL_BYTES
        && value.bytes().all(|b| b.is_ascii_graphic()))
    .then(|| value.to_owned())
}

#[derive(Deserialize)]
struct Answer {
    token: Option<String>,
    ticket: Option<String>,
    login_instance_id: Option<String>,
    totp: Option<bool>,
    sms: Option<bool>,
    backup: Option<bool>,
    #[serde(default)]
    required_actions: Vec<String>,
}

fn read<'a, T: Deserialize<'a>>(body: &'a str) -> Result<T, LoginError> {
    if body.len() > MAX_BODY_BYTES {
        return Err(LoginError::TooLarge);
    }
    serde_json::from_str(body).map_err(|_| LoginError::Malformed)
}

/// Reads the answer to [`login_request`].
///
/// # Errors
///
/// [`LoginError`]: for a refusal, which one it is; [`LoginError::Malformed`]
/// for a success that is not an account's token or a ticket.
pub fn parse_login(
    status: u16,
    retry_after: Option<&str>,
    body: &str,
) -> Result<Outcome, LoginError> {
    if !(200..300).contains(&status) {
        return Err(refusal(status, retry_after, body));
    }
    let answer: Answer = read(body)?;
    if let Some(token) = answer.token.as_deref() {
        let token = credential(token).ok_or(LoginError::Malformed)?;
        return Ok(Outcome::SignedIn(SignedIn {
            token: Token::new(token),
            must_change_password: answer
                .required_actions
                .iter()
                .any(|a| a == "update_password"),
        }));
    }
    let ticket = answer
        .ticket
        .as_deref()
        .and_then(credential)
        .ok_or(LoginError::Malformed)?;
    let methods = Methods {
        totp: answer.totp.unwrap_or(false),
        sms: answer.sms.unwrap_or(false),
        backup: answer.backup.unwrap_or(false),
    };
    if methods.list().is_empty() {
        return Err(LoginError::NoSupportedSecondFactor);
    }
    Ok(Outcome::SecondFactor(Challenge {
        ticket: Ticket(ticket),
        instance: answer.login_instance_id.as_deref().and_then(credential),
        methods,
    }))
}

/// Reads the answer to [`second_factor_request`]: the account's token.
///
/// # Errors
///
/// [`LoginError`]: [`LoginError::InvalidCode`] for a code that is not right,
/// and the others as for [`parse_login`].
pub fn parse_second_factor(
    status: u16,
    retry_after: Option<&str>,
    body: &str,
) -> Result<Token, LoginError> {
    if !(200..300).contains(&status) {
        return Err(refusal(status, retry_after, body));
    }
    let answer: Answer = read(body)?;
    answer
        .token
        .as_deref()
        .and_then(credential)
        .map(Token::new)
        .ok_or(LoginError::Malformed)
}

/// Reads the answer to [`sms_request`]: the phone number the message went to,
/// as Discord shows it (most of it hidden), if it said.
///
/// # Errors
///
/// [`LoginError`], as for [`parse_login`].
pub fn parse_sms_sent(
    status: u16,
    retry_after: Option<&str>,
    body: &str,
) -> Result<Option<String>, LoginError> {
    #[derive(Deserialize)]
    struct Sent {
        phone: Option<String>,
    }
    if !(200..300).contains(&status) {
        return Err(refusal(status, retry_after, body));
    }
    // An empty body is also a success; there is just nothing to show.
    let sent: Sent = read(body).unwrap_or(Sent { phone: None });
    Ok(sent.phone.filter(|phone| {
        !phone.is_empty()
            && phone.len() <= 32
            && phone
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '+' | '*' | ' ' | '-'))
    }))
}

/// How many of the codes in a form error are looked at.
const MAX_ERROR_CODES: usize = 64;

/// Collects the `code` of each entry under the `_errors` keys of a form error,
/// to a bounded depth and number.
fn form_codes<'a>(value: &'a Value, depth: usize, codes: &mut Vec<&'a str>) {
    if depth == 0 || codes.len() >= MAX_ERROR_CODES {
        return;
    }
    let Some(object) = value.as_object() else {
        return;
    };
    for (key, inner) in object {
        if key == "_errors" {
            for entry in inner.as_array().into_iter().flatten() {
                if let Some(code) = entry.get("code").and_then(Value::as_str) {
                    codes.push(code);
                }
            }
        } else {
            form_codes(inner, depth - 1, codes);
        }
    }
}

/// What a refusal means.
fn refusal(status: u16, retry_after: Option<&str>, body: &str) -> LoginError {
    if body.len() > MAX_BODY_BYTES {
        return LoginError::TooLarge;
    }
    let json: Option<Value> = serde_json::from_str(body).ok();
    let object = json.as_ref().and_then(Value::as_object);
    let has = |key: &str| object.is_some_and(|o| o.contains_key(key));
    match status {
        429 => {
            return LoginError::RateLimited(
                retry_after
                    .and_then(parse_seconds)
                    .or_else(|| {
                        object
                            .and_then(|o| o.get("retry_after"))
                            .and_then(Value::as_f64)
                            .and_then(|s| parse_seconds(&s.to_string()))
                    })
                    .unwrap_or(DEFAULT_RETRY),
            );
        }
        500..=599 => return LoginError::Server(status),
        // The suspended token it carries only opens the appeal pages, and is
        // not read.
        403 if has("suspended_user_token") => return LoginError::Suspended,
        _ => {}
    }
    // The key that Discord's own captcha answer carries. It is only noticed.
    if has("captcha_key") || has("captcha_sitekey") {
        return LoginError::CaptchaRequired;
    }
    match object.and_then(|o| o.get("code")).and_then(Value::as_u64) {
        Some(20011) => return LoginError::MarkedForDeletion,
        Some(20013) => return LoginError::AccountDisabled,
        Some(70007) => return LoginError::VerificationRequired,
        Some(60008) => return LoginError::InvalidCode,
        _ => {}
    }
    let mut codes = Vec::new();
    if let Some(errors) = object.and_then(|o| o.get("errors")) {
        form_codes(errors, 4, &mut codes);
    }
    if codes.contains(&"INVALID_LOGIN") {
        LoginError::InvalidCredentials
    } else if codes.contains(&"ACCOUNT_LOGIN_VERIFICATION_EMAIL") {
        LoginError::VerificationRequired
    } else {
        LoginError::Refused(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password(text: &str) -> Password {
        Password::new(text.to_owned()).unwrap()
    }

    fn identifier(text: &str) -> Identifier {
        Identifier::new(text).unwrap()
    }

    fn challenge() -> Challenge {
        match parse_login(
            200,
            None,
            r#"{"user_id":"1","mfa":true,"totp":true,"sms":true,"backup":true,
                "ticket":"ticket-secret.abc","login_instance_id":"c438b7cd-4963"}"#,
        )
        .unwrap()
        {
            Outcome::SecondFactor(challenge) => challenge,
            Outcome::SignedIn(_) => panic!("expected a challenge"),
        }
    }

    #[test]
    fn what_the_user_types_is_checked() {
        assert_eq!(
            Identifier::new("  a@b.example  ").unwrap().expose(),
            "a@b.example"
        );
        assert_eq!(Identifier::new("   "), Err(InputError::Empty));
        assert_eq!(Identifier::new("a\nb"), Err(InputError::Control));
        assert_eq!(
            Identifier::new(&"a".repeat(MAX_IDENTIFIER_CHARS + 1)),
            Err(InputError::TooLong)
        );
        assert!(Identifier::new(&"a".repeat(MAX_IDENTIFIER_CHARS)).is_ok());

        // Spaces belong to a password and are kept.
        assert_eq!(password(" a b ").expose(), " a b ");
        assert_eq!(Password::new(String::new()).err(), Some(InputError::Empty));
        assert_eq!(
            Password::new("pass\nword".to_owned()).err(),
            Some(InputError::Control)
        );
        assert_eq!(
            Password::new("p".repeat(MAX_PASSWORD_CHARS + 1)).err(),
            Some(InputError::TooLong)
        );
        assert!(Password::new("p".repeat(MAX_PASSWORD_CHARS)).is_ok());
    }

    #[test]
    fn codes_are_cleaned_and_checked() {
        let code = |text: &str| SecondFactorCode::new(text.to_owned());
        assert_eq!(code("123 456").unwrap().expose(), "123456");
        assert_eq!(code(" abcd-efgh ").unwrap().expose(), "abcd-efgh");
        assert_eq!(code("").err(), Some(InputError::Empty));
        assert_eq!(code("   ").err(), Some(InputError::Empty));
        assert_eq!(code("12 34;56").err(), Some(InputError::NotACode));
        assert_eq!(code("é12345").err(), Some(InputError::NotACode));
        assert_eq!(
            code(&"1".repeat(MAX_CODE_CHARS + 1)).err(),
            Some(InputError::TooLong)
        );
        assert!(code(&"1".repeat(MAX_CODE_CHARS)).is_ok());
    }

    #[test]
    fn nothing_secret_prints() {
        let id = identifier("someone@example.invalid");
        let pw = password("hunter2-hunter2");
        let code = SecondFactorCode::new("987654".to_owned()).unwrap();
        let challenge = challenge();
        let request = login_request(&id, &pw);
        let second = second_factor_request(&challenge, Method::Totp, &code);
        let shown = format!(
            "{id:?} {pw:?} {code:?} {challenge:?} {request:?} {second:?} {:?} {:#?}",
            sms_request(&challenge),
            second
        );
        for secret in ["someone@example", "hunter2", "987654", "ticket-secret"] {
            assert!(!shown.contains(secret), "{secret} printed in {shown}");
        }
    }

    #[test]
    fn the_login_request_says_what_discord_expects_and_nothing_more() {
        let request = login_request(&identifier("me@example.invalid"), &password("p\"w\\d"));
        assert_eq!(request.url, "https://discord.com/api/v9/auth/login");
        let json: Value = serde_json::from_slice(request.body.as_bytes()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "login": "me@example.invalid",
                "password": "p\"w\\d",
                "undelete": false
            })
        );
    }

    #[test]
    fn the_second_factor_request_carries_the_ticket_and_the_instance() {
        let challenge = challenge();
        let code = SecondFactorCode::new("123456".to_owned()).unwrap();
        for (method, path) in [
            (Method::Totp, "totp"),
            (Method::Sms, "sms"),
            (Method::Backup, "backup"),
        ] {
            let request = second_factor_request(&challenge, method, &code);
            assert_eq!(
                request.url,
                format!("https://discord.com/api/v9/auth/mfa/{path}")
            );
            let json: Value = serde_json::from_slice(request.body.as_bytes()).unwrap();
            assert_eq!(
                json,
                serde_json::json!({
                    "code": "123456",
                    "ticket": "ticket-secret.abc",
                    "login_instance_id": "c438b7cd-4963"
                })
            );
        }
        // Without an instance id, the field is not sent at all.
        let plain = match parse_login(200, None, r#"{"ticket":"t","totp":true}"#).unwrap() {
            Outcome::SecondFactor(c) => c,
            Outcome::SignedIn(_) => panic!(),
        };
        let request = second_factor_request(&plain, Method::Totp, &code);
        let json: Value = serde_json::from_slice(request.body.as_bytes()).unwrap();
        assert!(json.get("login_instance_id").is_none());
    }

    #[test]
    fn the_text_message_and_logout_requests() {
        let request = sms_request(&challenge());
        assert_eq!(request.url, "https://discord.com/api/v9/auth/mfa/sms/send");
        let json: Value = serde_json::from_slice(request.body.as_bytes()).unwrap();
        assert_eq!(json, serde_json::json!({"ticket": "ticket-secret.abc"}));
        let logout = logout_request();
        assert_eq!(logout.url, "https://discord.com/api/v9/auth/logout");
        assert_eq!(logout.body.as_bytes(), b"{}");
    }

    #[test]
    fn a_long_secret_fits_the_buffer_without_it_growing() {
        // Every character of the password needs escaping: the worst case.
        let nasty = "\"\\".repeat(MAX_PASSWORD_CHARS / 2);
        let request = login_request(
            &identifier(&"a".repeat(MAX_IDENTIFIER_CHARS)),
            &password(&nasty),
        );
        let json: Value = serde_json::from_slice(request.body.as_bytes()).unwrap();
        assert_eq!(json["password"], nasty);
        assert!(request.body.0.len() <= request.body.0.capacity());
    }

    #[test]
    fn a_login_without_a_second_factor_gives_the_token() {
        let outcome = parse_login(
            200,
            None,
            r#"{"user_id":"852892297661906993","token":"a-token-made-up-for-this-test",
                "user_settings":{"locale":"en-US","theme":"midnight"}}"#,
        )
        .unwrap();
        let Outcome::SignedIn(signed_in) = outcome else {
            panic!("expected a token");
        };
        assert_eq!(signed_in.token.expose(), "a-token-made-up-for-this-test");
        assert!(!signed_in.must_change_password);
        assert!(!format!("{signed_in:?}").contains("made-up"));

        let Outcome::SignedIn(asked) = parse_login(
            200,
            None,
            r#"{"token":"a.b.c","required_actions":["update_password"]}"#,
        )
        .unwrap() else {
            panic!("expected a token");
        };
        assert!(asked.must_change_password);
    }

    #[test]
    fn a_login_that_needs_a_code_gives_a_ticket_and_the_ways_to_give_one() {
        let challenge = challenge();
        assert_eq!(
            challenge.methods().list(),
            vec![Method::Totp, Method::Sms],
            "an authenticator app also takes backup codes"
        );
        assert_eq!(challenge.ticket.expose(), "ticket-secret.abc");
        assert_eq!(challenge.instance.as_deref(), Some("c438b7cd-4963"));

        let sms_only = parse_login(200, None, r#"{"ticket":"t","sms":true}"#).unwrap();
        let Outcome::SecondFactor(sms_only) = sms_only else {
            panic!()
        };
        assert_eq!(sms_only.methods().list(), vec![Method::Sms]);
        let backup_only = parse_login(200, None, r#"{"ticket":"t","backup":true}"#).unwrap();
        let Outcome::SecondFactor(backup_only) = backup_only else {
            panic!()
        };
        assert_eq!(backup_only.methods().list(), vec![Method::Backup]);
    }

    #[test]
    fn a_security_key_alone_is_said_plainly() {
        let body = r#"{"ticket":"t","mfa":true,"webauthn":"{\"publicKey\":{}}"}"#;
        assert_eq!(
            parse_login(200, None, body).unwrap_err(),
            LoginError::NoSupportedSecondFactor
        );
    }

    #[test]
    fn answers_that_are_neither_a_token_nor_a_ticket_are_errors() {
        for body in [
            "",
            "null",
            "[]",
            "{}",
            r#"{"user_id":"1"}"#,
            r#"{"token":""}"#,
            r#"{"token":"has space"}"#,
            r#"{"token":"new\nline"}"#,
            r#"{"ticket":""}"#,
            r#"{"ticket":"a b","totp":true}"#,
            r#"{"token":5}"#,
        ] {
            assert_eq!(
                parse_login(200, None, body).unwrap_err(),
                LoginError::Malformed,
                "{body}"
            );
        }
        let long = "a".repeat(MAX_CREDENTIAL_BYTES + 1);
        assert_eq!(
            parse_login(200, None, &format!(r#"{{"token":"{long}"}}"#)).unwrap_err(),
            LoginError::Malformed
        );
        let huge = format!(r#"{{"token":"{}"}}"#, "a".repeat(MAX_BODY_BYTES));
        assert_eq!(
            parse_login(200, None, &huge).unwrap_err(),
            LoginError::TooLarge
        );
    }

    #[test]
    fn a_code_that_is_accepted_gives_the_token() {
        let token =
            parse_second_factor(200, None, r#"{"token":"a.b.c","user_settings":{}}"#).unwrap();
        assert_eq!(token.expose(), "a.b.c");
        for body in ["", "{}", r#"{"token":""}"#, r#"{"token":"a b"}"#] {
            assert_eq!(
                parse_second_factor(200, None, body).unwrap_err(),
                LoginError::Malformed,
                "{body}"
            );
        }
        assert_eq!(
            parse_second_factor(
                400,
                None,
                r#"{"message":"Invalid two-factor code","code":60008}"#
            )
            .unwrap_err(),
            LoginError::InvalidCode
        );
    }

    #[test]
    fn the_phone_number_a_message_went_to_is_shown_only_if_it_looks_like_one() {
        let sent = |body: &str| parse_sms_sent(200, None, body).unwrap();
        assert_eq!(
            sent(r#"{"phone":"+*******0085"}"#).as_deref(),
            Some("+*******0085")
        );
        assert_eq!(sent(r#"{"phone":"<b>x</b>"}"#), None);
        assert_eq!(sent(r#"{"phone":""}"#), None);
        assert_eq!(
            sent(r#"{"phone":"+1234567890123456789012345678901234"}"#),
            None
        );
        assert_eq!(sent("{}"), None);
        // Nothing in the body is still a message sent.
        assert_eq!(sent(""), None);
        assert_eq!(
            parse_sms_sent(429, Some("3"), "").unwrap_err(),
            LoginError::RateLimited(Duration::from_secs(3))
        );
    }

    fn refused(status: u16, body: &str) -> LoginError {
        parse_login(status, None, body).unwrap_err()
    }

    #[test]
    fn a_wrong_email_or_password_is_said_as_such() {
        let body = r#"{"message":"Invalid Form Body","code":50035,"errors":{"login":{"_errors":[
            {"code":"INVALID_LOGIN","message":"Login or password is invalid."}]},
            "password":{"_errors":[{"code":"INVALID_LOGIN","message":"x"}]}}}"#;
        assert_eq!(refused(400, body), LoginError::InvalidCredentials);
        // Other form errors are a plain refusal, whatever words they have.
        let other =
            r#"{"code":50035,"errors":{"login":{"_errors":[{"code":"BASE_TYPE_REQUIRED"}]}}}"#;
        assert_eq!(refused(400, other), LoginError::Refused(400));
    }

    #[test]
    fn a_captcha_is_recognised_and_never_carried_further() {
        let body = r#"{"captcha_key":["captcha-required"],"captcha_sitekey":"abc",
            "captcha_service":"hcaptcha","captcha_rqdata":"zzz"}"#;
        let error = refused(400, body);
        assert_eq!(error, LoginError::CaptchaRequired);
        // Nothing of the challenge is in the words.
        let words = error.to_string();
        assert!(!words.contains("abc") && !words.contains("zzz"));
        assert!(words.contains("does not solve captchas"));
        // Whatever the status.
        assert_eq!(refused(403, body), LoginError::CaptchaRequired);
    }

    #[test]
    fn the_known_account_states_have_their_words() {
        assert_eq!(
            refused(400, r#"{"code":20013}"#),
            LoginError::AccountDisabled
        );
        assert_eq!(
            refused(400, r#"{"code":20011}"#),
            LoginError::MarkedForDeletion
        );
        assert_eq!(
            refused(400, r#"{"code":70007}"#),
            LoginError::VerificationRequired
        );
        let email = r#"{"errors":{"login":{"_errors":[
            {"code":"ACCOUNT_LOGIN_VERIFICATION_EMAIL","message":"New login location detected"}]}}}"#;
        assert_eq!(refused(400, email), LoginError::VerificationRequired);
        let suspended = r#"{"user_id":"1","suspended_user_token":"must-not-be-read"}"#;
        let error = refused(403, suspended);
        assert_eq!(error, LoginError::Suspended);
        assert!(!format!("{error} {error:?}").contains("must-not-be-read"));
        // A 403 without that key is only a refusal.
        assert_eq!(refused(403, "{}"), LoginError::Refused(403));
    }

    #[test]
    fn statuses_without_a_story_are_refusals_and_servers_having_trouble() {
        assert_eq!(refused(401, ""), LoginError::Refused(401));
        assert_eq!(refused(404, "<html>"), LoginError::Refused(404));
        assert_eq!(refused(302, ""), LoginError::Refused(302));
        assert_eq!(refused(500, ""), LoginError::Server(500));
        assert_eq!(refused(503, "{}"), LoginError::Server(503));
        assert_eq!(
            refused(
                400,
                &format!("{{\"code\":1,\"x\":\"{}\"}}", "a".repeat(MAX_BODY_BYTES))
            ),
            LoginError::TooLarge
        );
    }

    #[test]
    fn too_many_requests_say_how_long_to_wait() {
        let wait = |retry: Option<&str>, body: &str| parse_login(429, retry, body).unwrap_err();
        assert_eq!(
            wait(Some("2.5"), ""),
            LoginError::RateLimited(Duration::from_millis(2500))
        );
        assert_eq!(
            wait(None, r#"{"retry_after":4.0}"#),
            LoginError::RateLimited(Duration::from_secs(4))
        );
        assert_eq!(
            wait(None, ""),
            LoginError::RateLimited(Duration::from_secs(1))
        );
        assert_eq!(
            wait(Some("soon"), "not json"),
            LoginError::RateLimited(Duration::from_secs(1))
        );
    }

    #[test]
    fn a_deeply_nested_form_error_is_not_followed_forever() {
        let mut body = String::from(r#"{"errors":"#);
        for _ in 0..50 {
            body.push_str(r#"{"a":"#);
        }
        body.push_str(r#"{"_errors":[{"code":"INVALID_LOGIN"}]}"#);
        body.push_str(&"}".repeat(50));
        body.push('}');
        // Too deep to be what it says: a refusal, not credentials.
        assert_eq!(refused(400, &body), LoginError::Refused(400));
    }

    #[test]
    fn errors_never_hold_what_the_server_said() {
        let body = r#"{"message":"secret words from the server","code":12345}"#;
        let error = refused(400, body);
        assert!(!format!("{error} {error:?}").contains("secret words"));
        let error = parse_login(200, None, "secret words").unwrap_err();
        assert!(!format!("{error} {error:?}").contains("secret words"));
    }
}
