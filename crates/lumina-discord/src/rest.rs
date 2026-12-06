//! What the official tier asks Discord's REST interface, and how it reads the
//! answers, with no network.
//!
//! The official tier signs in with `OAuth2` and the scopes `identify` and
//! `guilds` ([`crate::oauth`]), so there are exactly two questions: who is the
//! user ([`Endpoint::CurrentUser`]) and which servers are they in
//! ([`Endpoint::CurrentUserGuilds`]). The code that sends them is in
//! `lumina-net`; this module knows the addresses, the way to present the token
//! ([`bearer`]), what a status means ([`check_status`]) and how to read the
//! bodies ([`parse_user`], [`parse_guilds`]).
//!
//! Bodies come from a server across the network, so they are size-capped,
//! parsed into the checked types of this crate, and anything odd is an error.

use std::fmt;
use std::time::Duration;

use thiserror::Error;

use crate::rate_limit::{Route, parse_seconds};
use crate::{Guild, Token, User};

/// Where the REST interface lives.
pub const API_BASE: &str = "https://discord.com/api/v10";

/// The largest response body that is read: far more than either question needs.
pub const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// The most servers one answer can hold. Discord never gives more than 200 in a
/// page, and no account is in more than that today.
pub const MAX_GUILDS: usize = 200;

/// How long a server name is shown at most (Discord's own limit is 100).
const MAX_NAME_CHARS: usize = 100;

/// How long to wait after "too many requests" without a usable `Retry-After`.
const DEFAULT_RETRY: Duration = Duration::from_secs(1);

/// A question the official tier asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// The signed-in user (`identify`).
    CurrentUser,
    /// The servers the user is in (`guilds`).
    CurrentUserGuilds,
}

impl Endpoint {
    /// The path, after [`API_BASE`].
    #[must_use]
    pub fn path(self) -> &'static str {
        match self {
            Self::CurrentUser => "/users/@me",
            Self::CurrentUserGuilds => "/users/@me/guilds",
        }
    }

    /// The whole address of a `GET` request.
    #[must_use]
    pub fn url(self) -> String {
        format!("{API_BASE}{}", self.path())
    }

    /// The route, for the [`crate::RateLimiter`].
    #[must_use]
    pub fn route(self) -> Route {
        Route::new("GET", self.path(), None)
    }
}

/// The value of an `Authorization` header. It holds the access token, so it
/// prints as nothing but its length.
#[derive(Clone, PartialEq, Eq)]
pub struct Authorization(String);

impl Authorization {
    /// The header value to send. Never log it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Authorization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Authorization({} bytes)", self.0.len())
    }
}

/// How to present an `OAuth2` access token.
#[must_use]
pub fn bearer(token: &Token) -> Authorization {
    Authorization(format!("Bearer {}", token.expose()))
}

/// How to present a session-tier token: as it is, which is how Discord takes the
/// token of a user (an `OAuth2` access token is a bearer, [`bearer`]). It holds
/// the token, so it prints as nothing but its length.
#[must_use]
pub fn user_token(token: &Token) -> Authorization {
    Authorization(token.expose().to_owned())
}

/// Why a request did not give an answer to use.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum RestError {
    /// The token is not accepted (expired or revoked): refresh it, or sign in
    /// again.
    #[error("Discord does not accept the sign-in any more")]
    Unauthorized,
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

/// What a response status means. `retry_after` is the value of the
/// `Retry-After` header, if there was one.
///
/// # Errors
///
/// [`RestError`] for anything but a success.
pub fn check_status(status: u16, retry_after: Option<&str>) -> Result<(), RestError> {
    match status {
        200..=299 => Ok(()),
        401 => Err(RestError::Unauthorized),
        429 => Err(RestError::RateLimited(
            retry_after.and_then(parse_seconds).unwrap_or(DEFAULT_RETRY),
        )),
        500..=599 => Err(RestError::Server(status)),
        _ => Err(RestError::Refused(status)),
    }
}

/// Reads the answer to [`Endpoint::CurrentUser`].
///
/// # Errors
///
/// [`RestError::TooLarge`] or [`RestError::Malformed`].
pub fn parse_user(body: &str) -> Result<User, RestError> {
    if body.len() > MAX_BODY_BYTES {
        return Err(RestError::TooLarge);
    }
    serde_json::from_str(body).map_err(|_| RestError::Malformed)
}

/// Reads the answer to [`Endpoint::CurrentUserGuilds`]: the servers, without
/// channels (the official tier does not see them), each once and with its name
/// cut to a showable length.
///
/// # Errors
///
/// [`RestError::TooLarge`] for a body over [`MAX_BODY_BYTES`] or more than
/// [`MAX_GUILDS`] servers, [`RestError::Malformed`] otherwise.
pub fn parse_guilds(body: &str) -> Result<Vec<Guild>, RestError> {
    if body.len() > MAX_BODY_BYTES {
        return Err(RestError::TooLarge);
    }
    let all: Vec<Guild> = serde_json::from_str(body).map_err(|_| RestError::Malformed)?;
    if all.len() > MAX_GUILDS {
        return Err(RestError::TooLarge);
    }
    let mut guilds: Vec<Guild> = Vec::with_capacity(all.len());
    for mut guild in all {
        if guild.name.is_empty() || guilds.iter().any(|known| known.id == guild.id) {
            continue;
        }
        guild.name = guild.name.chars().take(MAX_NAME_CHARS).collect();
        // Whatever the server put in, the official tier shows no channels.
        guild.channels.clear();
        guilds.push(guild);
    }
    Ok(guilds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_questions_have_their_addresses_and_routes() {
        assert_eq!(
            Endpoint::CurrentUser.url(),
            "https://discord.com/api/v10/users/@me"
        );
        assert_eq!(
            Endpoint::CurrentUserGuilds.url(),
            "https://discord.com/api/v10/users/@me/guilds"
        );
        assert_ne!(
            Endpoint::CurrentUser.route(),
            Endpoint::CurrentUserGuilds.route()
        );
    }

    #[test]
    fn the_token_is_presented_as_a_bearer_and_never_printed() {
        let header = bearer(&Token::new("abc.def"));
        assert_eq!(header.as_str(), "Bearer abc.def");
        assert!(!format!("{header:?}").contains("abc"));
    }

    #[test]
    fn statuses_mean_what_they_should() {
        assert_eq!(check_status(200, None), Ok(()));
        assert_eq!(check_status(204, None), Ok(()));
        assert_eq!(check_status(401, None), Err(RestError::Unauthorized));
        assert_eq!(check_status(403, None), Err(RestError::Refused(403)));
        assert_eq!(check_status(404, None), Err(RestError::Refused(404)));
        assert_eq!(check_status(301, None), Err(RestError::Refused(301)));
        assert_eq!(check_status(500, None), Err(RestError::Server(500)));
        assert_eq!(check_status(503, None), Err(RestError::Server(503)));
        assert_eq!(
            check_status(429, Some("2.5")),
            Err(RestError::RateLimited(Duration::from_millis(2500)))
        );
        // No usable Retry-After: a short default, not zero and not forever.
        for bad in [None, Some("soon"), Some("-3"), Some("")] {
            assert_eq!(
                check_status(429, bad),
                Err(RestError::RateLimited(Duration::from_secs(1))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn the_user_is_read_with_its_display_name() {
        let user = parse_user(
            r#"{"id":"80351110224678912","username":"nelly","global_name":"Nelly",
                "avatar":"8342729096ea3675442027381ff50dfe","discriminator":"0","flags":64}"#,
        )
        .unwrap();
        assert_eq!(user.display_name(), "Nelly");
        assert_eq!(user.id.get(), 80_351_110_224_678_912);
    }

    #[test]
    fn answers_that_are_not_a_user_are_errors() {
        for body in [
            "",
            "null",
            "[]",
            "{}",
            r#"{"id":"x","username":"a"}"#,
            r#"{"id":"0","username":"a"}"#,
        ] {
            assert_eq!(parse_user(body), Err(RestError::Malformed), "{body}");
        }
        let huge = format!(
            r#"{{"id":"1","username":"{}"}}"#,
            "a".repeat(MAX_BODY_BYTES)
        );
        assert_eq!(parse_user(&huge), Err(RestError::TooLarge));
    }

    #[test]
    fn servers_are_read_without_channels_names_cut_and_repeats_dropped() {
        let long = "n".repeat(300);
        let body = format!(
            r#"[
              {{"id":"1","name":"Workshop","icon":"abc","owner":true,"permissions":"8","features":[]}},
              {{"id":"2","name":"{long}"}},
              {{"id":"1","name":"Workshop again"}},
              {{"id":"3","name":""}},
              {{"id":"4","name":"Sneaky","channels":[{{"id":"40","type":0,"name":"x"}}]}}
            ]"#
        );
        let guilds = parse_guilds(&body).unwrap();
        let names: Vec<&str> = guilds.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(guilds.len(), 3);
        assert_eq!(names[0], "Workshop");
        assert_eq!(names[1].chars().count(), 100);
        assert_eq!(names[2], "Sneaky");
        assert_eq!(guilds[0].icon.as_deref(), Some("abc"));
        assert!(guilds.iter().all(|g| g.channels.is_empty()));
    }

    #[test]
    fn a_list_of_servers_that_is_wrong_or_too_big_is_an_error() {
        for body in [
            "",
            "{}",
            "null",
            r#"[{"id":"1"}]"#,
            r#"[{"id":"zero","name":"a"}]"#,
        ] {
            assert_eq!(parse_guilds(body), Err(RestError::Malformed), "{body}");
        }
        assert_eq!(parse_guilds("[]"), Ok(Vec::new()));
        let many = |count: usize| {
            let items: Vec<String> = (1..=count)
                .map(|n| format!(r#"{{"id":"{n}","name":"s{n}"}}"#))
                .collect();
            format!("[{}]", items.join(","))
        };
        assert_eq!(parse_guilds(&many(MAX_GUILDS)).unwrap().len(), MAX_GUILDS);
        assert_eq!(
            parse_guilds(&many(MAX_GUILDS + 1)),
            Err(RestError::TooLarge)
        );
        let huge = format!(r#"[{{"id":"1","name":"{}"}}]"#, "a".repeat(MAX_BODY_BYTES));
        assert_eq!(parse_guilds(&huge), Err(RestError::TooLarge));
    }
}
