//! Network transports for Lumina.
//!
//! This crate holds the code that touches the network, so that
//! `lumina-discord` can stay free of sockets and TLS and be tested without one.
//! Today that is [`WebSocketConnector`]: the WebSocket the gateway runs over,
//! which plugs into [`lumina_discord::connection::run`].
//!
//! # What it guarantees
//!
//! - The gateway address is a [`lumina_discord::GatewayUrl`], so it is always
//!   `wss://` on a host of `discord.gg`: the credential never goes anywhere else
//!   and never over an unencrypted connection.
//! - The server's certificate is checked against the Mozilla root list bundled
//!   with the program (`webpki-roots`), not against whatever the system trusts.
//!   Behind a proxy that re-signs traffic the connection fails instead of
//!   trusting the proxy.
//! - Messages are size-capped, every wait has a time limit, and errors say what
//!   went wrong without repeating what was being sent: the text of an identify
//!   message holds the credential and is never logged.
//!
//! # What it does not do
//!
//! Nothing here has been run against Discord's servers yet; the tests use a
//! WebSocket server on the loopback address.

mod websocket;

pub use websocket::{TlsSetupError, WebSocket, WebSocketConnector};
