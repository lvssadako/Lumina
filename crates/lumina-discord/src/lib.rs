//! Discord connectivity layer for Lumina.
//!
//! **Status: not implemented yet.** Only the credential type exists so far.
//! The access model (user session, `OAuth2` or bot) is an open decision, see
//! `docs/adr/0003-discord-access-model.md`; read it before adding any network
//! code here.
//!
//! # Planned scope
//!
//! - Gateway connection (WebSocket): heartbeat, resume, reconnect, events.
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

mod token;

pub use token::Token;
