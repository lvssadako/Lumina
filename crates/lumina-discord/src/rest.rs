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
//! The session tier asks the same two questions with the user's own token
//! ([`user_token`]) and one more, which the official tier cannot: the newest
//! messages of a channel ([`history_url`], [`parse_history`]).
//!
//! Bodies come from a server across the network, so they are size-capped,
//! parsed into the checked types of this crate, and anything odd is an error.

use std::fmt;
use std::time::Duration;

use thiserror::Error;

use crate::rate_limit::{Route, parse_seconds};
use crate::{Guild, Message, Snowflake, Token, User};

/// Where the REST interface lives.
pub const API_BASE: &str = "https://discord.com/api/v10";

/// The largest response body that is read: far more than either question needs.
pub const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// The most servers one answer can hold. Discord never gives more than 200 in a
/// page, and no account is in more than that today.
pub const MAX_GUILDS: usize = 200;

/// How long a server name is shown at most (Discord's own limit is 100).
const MAX_NAME_CHARS: usize = 100;

/// How many messages one request for a channel's history asks for. Discord
/// allows up to 100; the window of a channel keeps [`crate::state::WINDOW`].
pub const HISTORY_LIMIT: usize = 50;

/// The most messages an answer for history may hold: what Discord allows.
const MAX_HISTORY: usize = 100;

/// How long the text of a message is kept at most. Discord's own limit is 2000
/// characters, 4000 for a subscriber; the rest is not Discord.
const MAX_CONTENT_CHARS: usize = 4000;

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

/// The address of the request for the newest messages of `channel`, or, with
/// `before`, for the ones just older than that message.
#[must_use]
pub fn history_url(channel: Snowflake, before: Option<Snowflake>) -> String {
    let base = format!("{API_BASE}/channels/{channel}/messages?limit={HISTORY_LIMIT}");
    match before {
        Some(before) => format!("{base}&before={before}"),
        None => base,
    }
}

/// The route of that request, for the [`crate::RateLimiter`]: limits are counted
/// per channel.
#[must_use]
pub fn history_route(channel: Snowflake) -> Route {
    Route::new("GET", "/channels/{id}/messages", Some(channel))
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

/// Reads the answer to a write that gives the message back (sending one, or
/// editing one): the message, with its text cut to a showable length.
///
/// # Errors
///
/// [`RestError::TooLarge`] for a body over [`MAX_BODY_BYTES`],
/// [`RestError::Malformed`] for one that is not a message.
pub fn parse_message(body: &str) -> Result<Message, RestError> {
    if body.len() > MAX_BODY_BYTES {
        return Err(RestError::TooLarge);
    }
    let mut message: Message = serde_json::from_str(body).map_err(|_| RestError::Malformed)?;
    if message.content.chars().count() > MAX_CONTENT_CHARS {
        message.content = message.content.chars().take(MAX_CONTENT_CHARS).collect();
    }
    Ok(message)
}

/// Reads the answer to [`history_url`]: the messages, oldest first and each
/// once, with the text of each cut to a showable length.
///
/// A message that is not understood is left out rather than failing the rest:
/// Discord adds fields and kinds of message more often than it removes them.
///
/// # Errors
///
/// [`RestError::TooLarge`] for a body over [`MAX_BODY_BYTES`] or more than a
/// page of messages, [`RestError::Malformed`] for a body that is not a list.
pub fn parse_history(body: &str) -> Result<Vec<Message>, RestError> {
    if body.len() > MAX_BODY_BYTES {
        return Err(RestError::TooLarge);
    }
    let all: Vec<serde_json::Value> =
        serde_json::from_str(body).map_err(|_| RestError::Malformed)?;
    if all.len() > MAX_HISTORY {
        return Err(RestError::TooLarge);
    }
    let mut messages: Vec<Message> = all
        .into_iter()
        .filter_map(|value| match serde_json::from_value::<Message>(value) {
            Ok(message) => Some(message),
            Err(error) => {
                tracing::debug!(%error, "leaving out a message of the history that is not understood");
                None
            }
        })
        .collect();
    for message in &mut messages {
        if message.content.chars().count() > MAX_CONTENT_CHARS {
            message.content = message.content.chars().take(MAX_CONTENT_CHARS).collect();
        }
    }
    messages.sort_by_key(|message| message.id);
    messages.dedup_by_key(|message| message.id);
    Ok(messages)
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

    fn channel() -> Snowflake {
        "41771983423143937".parse().unwrap()
    }

    #[test]
    fn history_is_asked_for_a_page_of_one_channel() {
        assert_eq!(
            history_url(channel(), None),
            "https://discord.com/api/v10/channels/41771983423143937/messages?limit=50"
        );
        assert_eq!(
            history_url(channel(), Some("5".parse().unwrap())),
            "https://discord.com/api/v10/channels/41771983423143937/messages?limit=50&before=5"
        );
        let other: Snowflake = "5".parse().unwrap();
        assert_ne!(history_route(channel()), history_route(other));
        assert_eq!(history_route(channel()), history_route(channel()));
    }

    fn entry(id: u64, content: &str) -> String {
        format!(
            r#"{{"id":"{id}","channel_id":"41771983423143937","type":0,
                "author":{{"id":"2","username":"bo","avatar":null}},
                "content":"{content}","timestamp":"2021-03-04T05:06:07.123000+00:00",
                "edited_timestamp":null,"tts":false,"mention_everyone":false,
                "mentions":[],"attachments":[],"embeds":[],"pinned":false}}"#
        )
    }

    #[test]
    fn history_comes_oldest_first_each_once() {
        let body = format!(
            "[{},{},{}]",
            entry(30, "c"),
            entry(10, "a"),
            entry(30, "c again")
        );
        let messages = parse_history(&body).unwrap();
        let ids: Vec<u64> = messages.iter().map(|m| m.id.get()).collect();
        assert_eq!(ids, [10, 30]);
        assert_eq!(messages[0].content, "a");
        assert_eq!(messages[0].channel_id, channel());
        assert_eq!(parse_history("[]"), Ok(Vec::new()));
    }

    #[test]
    fn a_message_that_is_not_understood_does_not_lose_the_rest() {
        let body = format!(
            r#"[{},{{"id":"11","content":"no author"}},"text",null,{}]"#,
            entry(10, "a"),
            entry(12, "b")
        );
        let ids: Vec<u64> = parse_history(&body)
            .unwrap()
            .iter()
            .map(|m| m.id.get())
            .collect();
        assert_eq!(ids, [10, 12]);
    }

    #[test]
    fn the_text_of_a_message_is_cut_and_a_page_has_a_limit() {
        let long = "é".repeat(MAX_CONTENT_CHARS + 500);
        let messages = parse_history(&format!("[{}]", entry(10, &long))).unwrap();
        assert_eq!(messages[0].content.chars().count(), MAX_CONTENT_CHARS);
        let many: Vec<String> = (1..=101).map(|n| entry(n, "x")).collect();
        assert_eq!(
            parse_history(&format!("[{}]", many.join(","))),
            Err(RestError::TooLarge)
        );
        let huge = format!("[{}]", entry(1, &"a".repeat(MAX_BODY_BYTES)));
        assert_eq!(parse_history(&huge), Err(RestError::TooLarge));
    }

    #[test]
    fn an_answer_that_is_not_a_list_is_an_error() {
        for body in [
            "",
            "{}",
            "null",
            r#"{"message":"401: Unauthorized","code":0}"#,
        ] {
            assert_eq!(parse_history(body), Err(RestError::Malformed), "{body}");
        }
    }

    #[test]
    fn the_message_a_write_gives_back_is_read_and_cut() {
        let long = "x".repeat(MAX_CONTENT_CHARS + 10);
        let body = format!(
            r#"{{"id":"7","channel_id":"5","author":{{"id":"3","username":"me"}},
                "content":"{long}","timestamp":"2024-01-01T00:00:00.000000+00:00",
                "nonce":"1","flags":0,"extra":[1]}}"#
        );
        let message = parse_message(&body).unwrap();
        assert_eq!(message.id.get(), 7);
        assert_eq!(message.content.chars().count(), MAX_CONTENT_CHARS);
    }

    #[test]
    fn what_is_not_a_message_is_an_error_and_a_big_body_is_refused() {
        for body in ["", "[]", "null", r#"{"id":"7"}"#, r#"{"message":"No."}"#] {
            assert_eq!(parse_message(body), Err(RestError::Malformed), "{body}");
        }
        let huge = " ".repeat(MAX_BODY_BYTES + 1);
        assert_eq!(parse_message(&huge), Err(RestError::TooLarge));
    }

    #[test]
    fn a_write_that_was_refused_says_why_in_the_status_alone() {
        assert_eq!(check_status(204, None), Ok(()));
        assert_eq!(check_status(403, None), Err(RestError::Refused(403)));
        assert_eq!(check_status(404, None), Err(RestError::Refused(404)));
        assert_eq!(
            check_status(429, Some("2.5")),
            Err(RestError::RateLimited(Duration::from_millis(2500)))
        );
    }
}
