//! Discord connectivity layer for Lumina.
//!
//! **Status: no sockets here, and nothing has been run against Discord yet.**
//! The access model is decided in `docs/adr/0003-discord-access-model.md`
//! (official APIs by default, signing in as the user's own account only as a
//! labelled opt-in); read it before adding anything that talks to Discord. The
//! code that touches the network is in the `lumina-net` crate, so that this one
//! is tested without one.
//!
//! # What exists
//!
//! - [`Token`]: a credential that cannot be logged by accident.
//! - [`Access`], [`Consent`] and [`NOTICE`]: the two tiers, the notice the user
//!   must read before the riskier one, and the record that they accepted it.
//! - [`gateway`]: the gateway protocol as a state machine ([`Link`]) over plain
//!   text messages, with no socket and no clock, so it is tested offline.
//! - [`connection`]: the loop that keeps a [`Link`] alive over any socket
//!   (heartbeats, reconnecting, backing off), with the socket, the clock and the
//!   dice passed in.
//! - [`oauth`] and [`rest`]: the official tier's sign-in (`OAuth2` with PKCE, the
//!   scopes `identify` and `guilds`) and its two questions, as rules with no
//!   network and no randomness.
//! - [`login`]: the session tier's sign-in with the account's own credentials
//!   (email, password, second-factor code), as rules with no network, and the
//!   types that hold a password and a code so that they cannot be logged.
//! - [`mod@write`]: what the session tier writes (a message, an edit, a deletion, a
//!   reaction), checked and built as requests with no network; every one is an act
//!   of the user, never automatic.
//! - [`cdn`]: the addresses of pictures (avatars, server icons, attached images)
//!   on Discord's content network, checked so that nothing else can be fetched.
//! - [`CredentialStore`] and [`MemoryStore`]: where a [`Token`] is kept between
//!   runs. The store backed by the operating system lives in the application.
//! - [`State`]: the account, the servers and a bounded window of recent messages
//!   per channel, built by folding gateway events: what the window reads.
//! - [`RateLimiter`]: how long to wait before a REST request, from the rate-limit
//!   headers, with no clock of its own.
//! - [`Snowflake`]: an id that has been checked to be a number.
//! - [`User`], [`Guild`], [`Channel`], [`Message`] and [`Timestamp`]: what Discord
//!   describes, as plain data read from untrusted JSON.
//!
//! # Planned scope
//!
//! - REST client: rate-limit aware, typed requests and responses.
//! - Voice and video transport (much later).
//!
//! # Rules for this crate
//!
//! - Credentials are always wrapped in [`Token`]; they are never logged,
//!   printed, serialised or put in error messages.
//! - No automation or "self-bot" features: only actions the user performs
//!   from the interface.
//! - Keep the crate UI-free so it can be tested without a window.

mod access;
pub mod cdn;
pub mod connection;
mod credentials;
pub mod gateway;
pub mod login;
mod model;
pub mod oauth;
mod rate_limit;
pub mod rest;
mod snowflake;
mod state;
mod token;
pub mod write;

pub use access::{Access, Consent, ConsentError, NOTICE, NOTICE_VERSION, Notice};
pub use credentials::{CredentialStore, MemoryStore, StoreError};
pub use gateway::{
    Action, GatewayUrl, GatewayUrlError, Intents, Link, LinkError, Outbound, Retry, Stop,
};
pub use model::{
    Attachment, Channel, ChannelKind, Embed, EmbedField, Guild, MAX_CARD_CHARS, MAX_FIELD_CHARS,
    MAX_FIELDS, MAX_LINK_CHARS, MAX_REACTIONS, MAX_SHOWN, MAX_THREADS, Message, Reaction,
    ReactionEmoji, Reply, Timestamp, TimestampError, User,
};
pub use rate_limit::{Limits, MAX_WAIT, RateLimiter, Route, parse_seconds};
pub use snowflake::{Snowflake, SnowflakeError};
pub use state::{BUDGET, Change, State, WINDOW};
pub use token::Token;
