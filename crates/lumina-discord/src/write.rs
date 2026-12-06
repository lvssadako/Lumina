//! What the session tier writes to Discord, as rules with no network: sending a
//! message, editing and deleting one, adding and taking back a reaction.
//!
//! The maintainer allowed this on 2026-12-06 under limits that this module and
//! its users keep (ADR 0003): every write is an act of the user in the window,
//! one request at a time, with no retry, no queue and nothing written on a
//! timer or in answer to a message. Nothing here decides *when* to write; it
//! only checks *what* is written ([`Draft`]) and builds the request
//! ([`Write`]). The code that sends it is in `lumina-net`.
//!
//! What a message says is the user's own text: it is never logged and never
//! printed, not even by `Debug`.

use std::fmt;

use serde_json::json;
use thiserror::Error;

use crate::ReactionEmoji;
use crate::Snowflake;
use crate::rate_limit::Route;
use crate::rest::API_BASE;

/// The most characters Discord takes in a message from an account without a
/// subscription.
pub const MAX_MESSAGE_CHARS: usize = 2000;

/// Why a text is not a message.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum DraftError {
    /// There is nothing but spaces in it.
    #[error("there is nothing to send")]
    Empty,
    /// It is longer than Discord takes.
    #[error("the message is {chars} characters long and Discord takes {MAX_MESSAGE_CHARS}")]
    TooLong {
        /// How long it is.
        chars: usize,
    },
}

/// A text that may be sent as a message: it has something in it, without the
/// spaces and line breaks at its ends, and is not longer than
/// [`MAX_MESSAGE_CHARS`]. It is never cut: a text that is too long is refused,
/// so that the user decides what to leave out.
#[derive(Clone, PartialEq, Eq)]
pub struct Draft(String);

impl Draft {
    /// Checks a text.
    ///
    /// # Errors
    ///
    /// [`DraftError`] if there is nothing in it or it is too long.
    pub fn new(text: &str) -> Result<Self, DraftError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(DraftError::Empty);
        }
        let chars = text.chars().count();
        if chars > MAX_MESSAGE_CHARS {
            return Err(DraftError::TooLong { chars });
        }
        Ok(Self(text.to_owned()))
    }

    /// The text to send.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Draft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Draft({} characters)", self.0.chars().count())
    }
}

/// What lets Discord tell that two sends are one: a number that is new for each
/// message the user sends. Discord returns the message it already made instead
/// of making another when it sees the same one twice within a few minutes, so a
/// press that arrives twice, or a request that was repeated by the network, does
/// not post twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nonce(u64);

impl Nonce {
    /// A nonce from a number that has not been used for another send, such as
    /// the time in microseconds.
    #[must_use]
    pub const fn new(unique: u64) -> Self {
        Self(unique)
    }
}

impl fmt::Display for Nonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // At most 20 digits, and Discord takes 25 characters.
        write!(f, "{}", self.0)
    }
}

/// How a request is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// `POST`: make something (a message).
    Post,
    /// `PUT`: put something in place (a reaction).
    Put,
    /// `PATCH`: change something (the text of a message).
    Patch,
    /// `DELETE`: take something away.
    Delete,
}

impl Method {
    /// The word of the protocol.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// Why an emoji cannot be reacted with.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("that emoji cannot be used to react")]
pub struct EmojiError;

/// A request that writes, with the address checked and the body ready. It is
/// built here and sent by `lumina-net`, which adds the credential.
#[derive(Clone, PartialEq, Eq)]
pub struct Write {
    method: Method,
    url: String,
    body: Option<String>,
    route: Route,
}

impl fmt::Debug for Write {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The body is the user's text: only its length is shown.
        f.debug_struct("Write")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("body", &self.body.as_ref().map(String::len))
            .field("route", &self.route)
            .finish()
    }
}

impl Write {
    fn new(
        method: Method,
        path: &str,
        template: &str,
        channel: Snowflake,
        body: Option<String>,
    ) -> Self {
        Self {
            method,
            url: format!("{API_BASE}{path}"),
            body,
            route: Route::new(method.as_str(), template, Some(channel)),
        }
    }

    /// Sends `draft` to `channel`, as a reply to `reply_to` if there is one.
    /// Discord is asked not to make it twice (`nonce`) and to send it even if
    /// the message replied to was deleted meanwhile.
    #[must_use]
    pub fn send(
        channel: Snowflake,
        draft: &Draft,
        reply_to: Option<Snowflake>,
        nonce: Nonce,
    ) -> Self {
        let mut body = json!({
            "content": draft.as_str(),
            "nonce": nonce.to_string(),
            "enforce_nonce": true,
        });
        if let Some(message) = reply_to {
            body["message_reference"] = json!({
                "message_id": message.to_string(),
                "fail_if_not_exists": false,
            });
        }
        Self::new(
            Method::Post,
            &format!("/channels/{channel}/messages"),
            "/channels/{id}/messages",
            channel,
            Some(body.to_string()),
        )
    }

    /// Changes the text of a message of the account's own.
    #[must_use]
    pub fn edit(channel: Snowflake, message: Snowflake, draft: &Draft) -> Self {
        Self::new(
            Method::Patch,
            &format!("/channels/{channel}/messages/{message}"),
            "/channels/{id}/messages/{id}",
            channel,
            Some(json!({ "content": draft.as_str() }).to_string()),
        )
    }

    /// Deletes a message of the account's own.
    #[must_use]
    pub fn delete(channel: Snowflake, message: Snowflake) -> Self {
        Self::new(
            Method::Delete,
            &format!("/channels/{channel}/messages/{message}"),
            "/channels/{id}/messages/{id}",
            channel,
            None,
        )
    }

    /// Reacts to a message with `emoji`, as the account.
    ///
    /// # Errors
    ///
    /// [`EmojiError`] if the emoji has no name to write.
    pub fn react(
        channel: Snowflake,
        message: Snowflake,
        emoji: &ReactionEmoji,
    ) -> Result<Self, EmojiError> {
        Ok(Self::new(
            Method::Put,
            &reaction_path(channel, message, emoji)?,
            "/channels/{id}/messages/{id}/reactions/{emoji}/@me",
            channel,
            None,
        ))
    }

    /// Takes back the account's reaction with `emoji`.
    ///
    /// # Errors
    ///
    /// [`EmojiError`] if the emoji has no name to write.
    pub fn unreact(
        channel: Snowflake,
        message: Snowflake,
        emoji: &ReactionEmoji,
    ) -> Result<Self, EmojiError> {
        Ok(Self::new(
            Method::Delete,
            &reaction_path(channel, message, emoji)?,
            "/channels/{id}/messages/{id}/reactions/{emoji}/@me",
            channel,
            None,
        ))
    }

    /// How the request is made.
    #[must_use]
    pub const fn method(&self) -> Method {
        self.method
    }

    /// The whole address, on Discord's REST interface.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The JSON to send, for the requests that have a body. It holds the text
    /// the user wrote: it is not to be logged.
    #[must_use]
    pub fn body(&self) -> Option<&str> {
        self.body.as_deref()
    }

    /// The route, for the [`crate::RateLimiter`]: limits are counted per channel.
    #[must_use]
    pub const fn route(&self) -> &Route {
        &self.route
    }
}

/// The path of the account's own reaction with `emoji` to a message.
fn reaction_path(
    channel: Snowflake,
    message: Snowflake,
    emoji: &ReactionEmoji,
) -> Result<String, EmojiError> {
    let name = emoji
        .name
        .as_deref()
        .filter(|name| !name.is_empty())
        .ok_or(EmojiError)?;
    // A Unicode emoji is its character; a custom one is `name:id`.
    let written = match emoji.id {
        Some(id) => format!("{}:{id}", percent_encoded(name)),
        None => percent_encoded(name),
    };
    Ok(format!(
        "/channels/{channel}/messages/{message}/reactions/{written}/@me"
    ))
}

/// The digits of a hexadecimal number.
const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// A text as a piece of an address: every byte that is not a letter, a digit or
/// one of `-_.~` becomes `%` and its two hexadecimal digits, so that nothing in
/// it can end the piece or start another.
fn percent_encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0F)]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(number: u64) -> Snowflake {
        Snowflake::new(number).unwrap()
    }

    fn unicode(name: &str) -> ReactionEmoji {
        ReactionEmoji {
            id: None,
            name: Some(name.to_owned()),
        }
    }

    fn body(write: &Write) -> serde_json::Value {
        serde_json::from_str(write.body().unwrap()).unwrap()
    }

    #[test]
    fn a_draft_is_what_is_left_after_the_spaces_at_its_ends() {
        assert_eq!(Draft::new("  hello \n").unwrap().as_str(), "hello");
        assert_eq!(Draft::new("a\n\nb").unwrap().as_str(), "a\n\nb");
        assert_eq!(Draft::new("日本語 😀").unwrap().as_str(), "日本語 😀");
    }

    #[test]
    fn nothing_is_not_a_message() {
        for text in ["", " ", "\n\t \r\n", "\u{3000}"] {
            assert_eq!(Draft::new(text), Err(DraftError::Empty), "{text:?}");
        }
    }

    #[test]
    fn a_message_is_never_cut_to_fit() {
        let exact = "é".repeat(MAX_MESSAGE_CHARS);
        assert_eq!(Draft::new(&exact).unwrap().as_str(), exact);
        // Characters are counted, not bytes: 2000 two-byte ones are allowed.
        assert!(exact.len() > MAX_MESSAGE_CHARS);
        let long = "x".repeat(MAX_MESSAGE_CHARS + 1);
        assert_eq!(
            Draft::new(&long),
            Err(DraftError::TooLong {
                chars: MAX_MESSAGE_CHARS + 1
            })
        );
        // The spaces at the ends do not count against it.
        let padded = format!("  {}  ", "x".repeat(MAX_MESSAGE_CHARS));
        assert!(Draft::new(&padded).is_ok());
        assert!(
            DraftError::TooLong { chars: 2001 }
                .to_string()
                .contains("2001")
        );
    }

    #[test]
    fn a_draft_and_a_request_never_show_the_text() {
        let draft = Draft::new("my secret plans").unwrap();
        assert!(!format!("{draft:?}").contains("secret"));
        let write = Write::send(id(5), &draft, None, Nonce::new(1));
        let shown = format!("{write:?}");
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.contains("Post"));
        assert!(shown.contains("/channels/5/messages"));
    }

    #[test]
    fn sending_posts_to_the_channel_with_a_nonce_that_is_checked() {
        let draft = Draft::new("hi \"there\"\n<b>").unwrap();
        let write = Write::send(id(5), &draft, None, Nonce::new(1_700_000_000_123_456));
        assert_eq!(write.method(), Method::Post);
        assert_eq!(
            write.url(),
            "https://discord.com/api/v10/channels/5/messages"
        );
        assert_eq!(
            body(&write),
            json!({
                "content": "hi \"there\"\n<b>",
                "nonce": "1700000000123456",
                "enforce_nonce": true
            })
        );
        assert_eq!(
            *write.route(),
            Route::new("POST", "/channels/{id}/messages", Some(id(5)))
        );
        // The nonce is within what Discord takes: 25 characters.
        assert!(Nonce::new(u64::MAX).to_string().len() <= 25);
    }

    #[test]
    fn a_reply_names_the_message_and_does_not_fail_if_it_is_gone() {
        let draft = Draft::new("agreed").unwrap();
        let write = Write::send(id(5), &draft, Some(id(77)), Nonce::new(2));
        assert_eq!(
            body(&write)["message_reference"],
            json!({"message_id": "77", "fail_if_not_exists": false})
        );
    }

    #[test]
    fn editing_and_deleting_name_the_message() {
        let edit = Write::edit(id(5), id(77), &Draft::new("fixed").unwrap());
        assert_eq!(edit.method(), Method::Patch);
        assert_eq!(
            edit.url(),
            "https://discord.com/api/v10/channels/5/messages/77"
        );
        assert_eq!(body(&edit), json!({"content": "fixed"}));
        let delete = Write::delete(id(5), id(77));
        assert_eq!(delete.method(), Method::Delete);
        assert_eq!(delete.url(), edit.url());
        assert_eq!(delete.body(), None);
        assert_ne!(delete.route(), edit.route(), "the method is part of it");
    }

    #[test]
    fn a_reaction_is_the_emoji_written_as_an_address_would() {
        let thumbs = Write::react(id(5), id(77), &unicode("👍")).unwrap();
        assert_eq!(thumbs.method(), Method::Put);
        assert_eq!(
            thumbs.url(),
            "https://discord.com/api/v10/channels/5/messages/77/reactions/%F0%9F%91%8D/@me"
        );
        assert_eq!(thumbs.body(), None);
        let back = Write::unreact(id(5), id(77), &unicode("👍")).unwrap();
        assert_eq!(back.method(), Method::Delete);
        assert_eq!(back.url(), thumbs.url());
        // A custom emoji is `name:id`.
        let custom = ReactionEmoji {
            id: Some(id(900)),
            name: Some("party_parrot".to_owned()),
        };
        assert!(
            Write::react(id(5), id(77), &custom)
                .unwrap()
                .url()
                .ends_with("/reactions/party_parrot:900/@me")
        );
    }

    #[test]
    fn nothing_in_an_emoji_can_change_the_address() {
        let sneaky = unicode("../../x?y=1#z /\\");
        let url = Write::react(id(5), id(77), &sneaky)
            .unwrap()
            .url()
            .to_owned();
        let path = url.strip_prefix("https://discord.com/api/v10").unwrap();
        // The emoji is one piece of the path between the two that were made.
        let piece = path
            .strip_prefix("/channels/5/messages/77/reactions/")
            .and_then(|rest| rest.strip_suffix("/@me"))
            .unwrap();
        for forbidden in ['/', '?', '#', ' ', '\\'] {
            assert!(!piece.contains(forbidden), "{forbidden:?} in {piece}");
        }
        assert!(piece.contains("%2F") && piece.contains("%3F"), "{piece}");
        // An emoji with no name is refused, and so is one whose name is empty.
        for emoji in [
            ReactionEmoji {
                id: None,
                name: None,
            },
            unicode(""),
            ReactionEmoji {
                id: Some(id(9)),
                name: None,
            },
        ] {
            assert_eq!(Write::react(id(5), id(77), &emoji), Err(EmojiError));
            assert_eq!(Write::unreact(id(5), id(77), &emoji), Err(EmojiError));
        }
    }
}
