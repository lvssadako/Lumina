//! The gateway protocol, without any network.
//!
//! The gateway is the WebSocket over which Discord pushes events. This module
//! knows what its messages look like ([`parse`], [`Outbound`]) and how a
//! connection behaves ([`Link`]: hello, identify, heartbeats, resume), and
//! nothing else: it opens no socket and reads no clock, so all of it is tested
//! without a network.
//!
//! Everything that comes from Discord is untrusted input and is checked:
//! messages are size-capped, ids are parsed, and the address to resume at must
//! be a host of `discord.gg` ([`GatewayUrl`]).

mod incoming;
mod intents;
mod link;
mod outgoing;
mod url;

pub use incoming::{
    Event, FrameError, Incoming, MAX_BULK, MAX_DIRECT, MAX_FRAME_BYTES, MAX_SYNCED_PARENTS,
    MessageEdit, Ready, parse,
};
pub use intents::Intents;
pub use link::{Action, Link, LinkError, Retry, Stop};
pub use outgoing::Outbound;
pub use url::{API_VERSION, GatewayUrl, GatewayUrlError};
