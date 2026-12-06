//! Network transports for Lumina.
//!
//! This crate holds the code that touches the network, so that
//! `lumina-discord` can stay free of sockets and TLS and be tested without one:
//!
//! - [`WebSocketConnector`]: the WebSocket the gateway runs over, which plugs
//!   into [`lumina_discord::connection::run`].
//! - [`HttpsClient`]: the HTTPS requests of the official tier (who the user is,
//!   which servers they are in, the exchange of the sign-in's tokens).
//!   The session tier's sign-in with the account's credentials goes through the
//!   same client ([`HttpsClient::sign_in`]), and so do the writes of the user's
//!   own acts ([`HttpsClient::write`]: a message, an edit, a deletion, a
//!   reaction), each made once and never repeated here.
//! - [`PictureClient`]: fetches avatars, server icons and attached images from
//!   Discord's content network, with no credential in the request.
//! - [`CallbackServer`]: the loopback listener the browser returns to after
//!   Discord's login page.
//! - [`random_bytes`]: the operating system's random numbers, for the secrets of
//!   a sign-in.
//!
//! # What it guarantees
//!
//! - The gateway address is a [`lumina_discord::GatewayUrl`], so it is always
//!   `wss://` on a host of `discord.gg`; the HTTPS client only knows the
//!   addresses of `https://discord.com` that `lumina-discord` gives it. A
//!   credential never goes anywhere else and never over an unencrypted
//!   connection.
//! - Servers' certificates are checked against the Mozilla root list bundled
//!   with the program (`webpki-roots`), not against whatever the system trusts.
//!   Behind a proxy that re-signs traffic the connection fails instead of
//!   trusting the proxy.
//! - Redirects are never followed, messages and answers are size-capped, every
//!   wait has a time limit, and errors say what went wrong without repeating
//!   what was being sent: the text of an identify message or a token request
//!   holds a credential and is never logged.
//! - The callback listener is on `127.0.0.1` only and does not let a stray
//!   request end a sign-in.
//!
//! # What it does not do
//!
//! Nothing here has been run against Discord's servers yet; the tests use
//! servers on the loopback address.

mod callback;
mod http;
mod pictures;
mod random;
mod tls;
mod websocket;

pub use callback::{BindError, CallbackServer, WaitError};
pub use http::{HttpError, HttpsClient, Response, SessionError, SignInError};
pub use pictures::{MAX_PICTURE_BYTES, PictureClient, PictureError};
pub use random::{RandomError, random_bytes};
pub use websocket::{TlsSetupError, WebSocket, WebSocketConnector};
