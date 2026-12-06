use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

use super::url::GatewayUrl;
use crate::model::{Channel, ChannelKind, Embed, Guild, Message, ReactionEmoji, Timestamp, User};
use crate::snowflake::Snowflake;

/// The most bytes of one gateway message Lumina reads. A big server's
/// description of itself is a few megabytes; anything past this is not Discord.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// The longest heartbeat interval accepted. Discord uses about 41 seconds; a
/// much longer one would hide a dead connection.
const MAX_HEARTBEAT: Duration = Duration::from_mins(10);

/// A message from the gateway, understood.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// Something happened (opcode 0). `sequence` is the number to send back in
    /// heartbeats and when resuming.
    Dispatch {
        /// The running count of events on this session.
        sequence: u64,
        /// What happened.
        event: Event,
    },
    /// Discord wants a heartbeat now (opcode 1).
    Heartbeat,
    /// Discord asks the client to reconnect and resume (opcode 7).
    Reconnect,
    /// The session is gone (opcode 9). `resumable` says whether it can still be
    /// resumed.
    InvalidSession {
        /// Whether resuming may work.
        resumable: bool,
    },
    /// The first message of a connection (opcode 10).
    Hello {
        /// How often to send a heartbeat.
        heartbeat_interval: Duration,
    },
    /// The answer to a heartbeat (opcode 11).
    HeartbeatAck,
    /// An opcode this version does not know. Ignored, so that new opcodes do
    /// not break an old client.
    Unknown(u8),
}

/// What happened, for the events Lumina understands so far.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The connection is authenticated and the session starts.
    Ready(Box<Ready>),
    /// A resumed session has caught up.
    Resumed,
    /// A server the account is in, with its channels. Sent for each server after
    /// ready, and when the account joins one.
    GuildCreate(Box<Guild>),
    /// A message was sent in a channel the connection can see.
    MessageCreate(Box<Message>),
    /// A message was edited, or Discord filled in more of it (the card of a link
    /// that it has now looked at).
    MessageUpdate(Box<MessageEdit>),
    /// A message was deleted.
    MessageDelete {
        /// The channel it was in.
        channel_id: Snowflake,
        /// The message.
        id: Snowflake,
    },
    /// Several messages were deleted at once.
    MessageDeleteBulk {
        /// The channel they were in.
        channel_id: Snowflake,
        /// The messages: at most [`MAX_BULK`], however many Discord names.
        ids: Vec<Snowflake>,
    },
    /// Someone reacted to a message.
    ReactionAdd {
        /// The channel the message is in.
        channel_id: Snowflake,
        /// The message.
        message_id: Snowflake,
        /// Who reacted.
        user_id: Snowflake,
        /// With what.
        emoji: ReactionEmoji,
    },
    /// Someone took their reaction back.
    ReactionRemove {
        /// The channel the message is in.
        channel_id: Snowflake,
        /// The message.
        message_id: Snowflake,
        /// Whose reaction it was.
        user_id: Snowflake,
        /// What it was.
        emoji: ReactionEmoji,
    },
    /// Every reaction was taken off a message.
    ReactionRemoveAll {
        /// The channel the message is in.
        channel_id: Snowflake,
        /// The message.
        message_id: Snowflake,
    },
    /// Every reaction with one emoji was taken off a message.
    ReactionRemoveEmoji {
        /// The channel the message is in.
        channel_id: Snowflake,
        /// The message.
        message_id: Snowflake,
        /// The emoji.
        emoji: ReactionEmoji,
    },
    /// A channel was created, or the account was added to a conversation. Only
    /// direct messages are of use to Lumina; the event is [`Event::Other`] for
    /// anything else, and for a channel that is not understood.
    ChannelCreate(Box<Channel>),
    /// A thread was created or changed. A thread that is now archived counts
    /// as gone.
    ThreadChanged {
        /// The server it is in.
        guild_id: Snowflake,
        /// The thread.
        thread: Box<Channel>,
    },
    /// A thread was deleted.
    ThreadDeleted {
        /// The server it was in.
        guild_id: Snowflake,
        /// The thread.
        id: Snowflake,
    },
    /// Discord says which threads are active, for some channels of a server or
    /// for all of it.
    ThreadsSynced {
        /// The server.
        guild_id: Snowflake,
        /// The channels the list is about; `None` is all of them. At most
        /// [`MAX_SYNCED_PARENTS`] are kept.
        parents: Option<Vec<Snowflake>>,
        /// The active threads, newest first, at most
        /// [`MAX_THREADS`](crate::model::MAX_THREADS).
        threads: Vec<Channel>,
    },
    /// Any other event, by name. Lumina ignores events it has no use for yet.
    Other(String),
}

/// What changed in a message that was updated: Discord sends only the fields
/// that changed, so each is optional.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct MessageEdit {
    /// The message.
    pub id: Snowflake,
    /// The channel it is in.
    pub channel_id: Snowflake,
    /// The new text, if it changed.
    #[serde(default)]
    pub content: Option<String>,
    /// When it was edited, if this update is an edit.
    #[serde(default, rename = "edited_timestamp")]
    pub edited: Option<Timestamp>,
    /// The cards now on it, if they changed. At most
    /// [`MAX_SHOWN`](crate::model::MAX_SHOWN) are kept.
    #[serde(default)]
    pub embeds: Option<Vec<Embed>>,
}

impl MessageEdit {
    /// What an edit says when the whole message is known, as it is after the
    /// account edited one: its text, when it was edited and its cards.
    #[must_use]
    pub fn of(message: &Message) -> Self {
        Self {
            id: message.id,
            channel_id: message.channel_id,
            content: Some(message.content.clone()),
            edited: message.edited,
            embeds: Some(message.embeds.clone()),
        }
    }
}

/// The most messages one bulk deletion is taken to name.
pub const MAX_BULK: usize = 1_000;

/// The most channels kept from a list of the threads of some channels.
pub const MAX_SYNCED_PARENTS: usize = 1_000;

/// The ready message: the account, the session to resume later and the servers
/// that will follow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    /// The account this connection is signed in as.
    pub user: User,
    /// The id of the session, needed to resume it.
    pub session_id: String,
    /// Where to resume, when Discord gave an address that passed the checks of
    /// [`GatewayUrl`].
    pub resume_url: Option<GatewayUrl>,
    /// The servers the account is in. A bot's ready names them only and each is
    /// described by a later event; a user's own account gets them described in
    /// the ready itself, and those are in [`Ready::described`] too.
    pub guilds: Vec<Snowflake>,
    /// The servers that the ready described in full (name and channels), in the
    /// order it gave them. Empty for a bot.
    pub described: Vec<Guild>,
    /// The direct messages and group conversations of a user's account, as the
    /// ready lists them. Empty for a bot. At most [`MAX_DIRECT`]: the newest.
    pub direct: Vec<Channel>,
}

/// The most direct conversations kept from a ready: Discord's own client shows
/// a few hundred at most, and this keeps a hostile or odd answer bounded.
pub const MAX_DIRECT: usize = 1_000;

/// Why a message could not be understood.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrameError {
    /// Bigger than [`MAX_FRAME_BYTES`].
    #[error("a gateway message of {0} bytes is larger than the {MAX_FRAME_BYTES} allowed")]
    TooLarge(usize),
    /// Not the JSON the gateway uses.
    #[error("a gateway message is not valid: {0}")]
    Malformed(String),
    /// A field the opcode needs is missing.
    #[error("a gateway message lacks `{0}`")]
    Missing(&'static str),
    /// A heartbeat interval of zero or of more than ten minutes.
    #[error("a heartbeat interval of {0} ms is not usable")]
    BadInterval(u64),
}

#[derive(Deserialize)]
struct Raw {
    op: u8,
    #[serde(default)]
    d: Value,
    #[serde(default)]
    s: Option<u64>,
    #[serde(default)]
    t: Option<String>,
}

#[derive(Deserialize)]
struct RawReady {
    user: User,
    session_id: String,
    #[serde(default)]
    resume_gateway_url: Option<String>,
    #[serde(default)]
    guilds: Vec<RawReadyGuild>,
    #[serde(default)]
    private_channels: Vec<Value>,
}

/// A server in the ready: described in full, or only named (as a bot's is, and
/// as an unavailable server is).
#[derive(Deserialize)]
#[serde(untagged)]
enum RawReadyGuild {
    Full(Box<Guild>),
    Named(RawGuild),
}

#[derive(Deserialize)]
struct RawGuild {
    id: Snowflake,
}

#[derive(Deserialize)]
struct RawDelete {
    id: Snowflake,
    channel_id: Snowflake,
}

/// A reaction added or taken back, as Discord sends it.
#[derive(Deserialize)]
struct RawReaction {
    channel_id: Snowflake,
    message_id: Snowflake,
    user_id: Snowflake,
    emoji: ReactionEmoji,
}

/// Every reaction, or those with one emoji, taken off a message.
#[derive(Deserialize)]
struct RawReactionsGone {
    channel_id: Snowflake,
    message_id: Snowflake,
    #[serde(default)]
    emoji: Option<ReactionEmoji>,
}

/// A thread that was created or changed: a channel with the server it is in.
#[derive(Deserialize)]
struct RawThread {
    guild_id: Snowflake,
    #[serde(flatten)]
    thread: Channel,
}

/// A thread that was deleted.
#[derive(Deserialize)]
struct RawThreadGone {
    id: Snowflake,
    guild_id: Snowflake,
}

/// The active threads of some channels of a server, or all of it.
#[derive(Deserialize)]
struct RawThreadSync {
    guild_id: Snowflake,
    #[serde(default)]
    channel_ids: Option<Vec<Snowflake>>,
    #[serde(default, deserialize_with = "crate::model::thread_list")]
    threads: Vec<Channel>,
}

#[derive(Deserialize)]
struct RawDeleteBulk {
    ids: Vec<Snowflake>,
    channel_id: Snowflake,
}

#[derive(Deserialize)]
struct RawHello {
    heartbeat_interval: u64,
}

fn malformed(error: &serde_json::Error) -> FrameError {
    FrameError::Malformed(error.to_string())
}

/// Reads one text message from the gateway.
///
/// # Errors
///
/// [`FrameError`] if the message is too big, is not JSON of the expected shape,
/// or lacks a field its opcode needs.
pub fn parse(text: &str) -> Result<Incoming, FrameError> {
    if text.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge(text.len()));
    }
    let raw: Raw = serde_json::from_str(text).map_err(|error| malformed(&error))?;
    match raw.op {
        0 => {
            let sequence = raw.s.ok_or(FrameError::Missing("s"))?;
            let name = raw.t.ok_or(FrameError::Missing("t"))?;
            let event = dispatch_event(name, raw.d)?;
            Ok(Incoming::Dispatch { sequence, event })
        }
        1 => Ok(Incoming::Heartbeat),
        7 => Ok(Incoming::Reconnect),
        9 => Ok(Incoming::InvalidSession {
            resumable: raw.d.as_bool().unwrap_or(false),
        }),
        10 => {
            let hello: RawHello =
                serde_json::from_value(raw.d).map_err(|error| malformed(&error))?;
            let interval = Duration::from_millis(hello.heartbeat_interval);
            if interval.is_zero() || interval > MAX_HEARTBEAT {
                return Err(FrameError::BadInterval(hello.heartbeat_interval));
            }
            Ok(Incoming::Hello {
                heartbeat_interval: interval,
            })
        }
        11 => Ok(Incoming::HeartbeatAck),
        other => Ok(Incoming::Unknown(other)),
    }
}

/// A thread event. Threads are a list to show: one that is not understood, or
/// is not a thread, is not an error.
fn thread_event(name: String, data: Value) -> Event {
    match name.as_str() {
        "THREAD_CREATE" | "THREAD_UPDATE" => match serde_json::from_value::<RawThread>(data) {
            Ok(RawThread { guild_id, thread }) if thread.kind == ChannelKind::Thread => {
                Event::ThreadChanged {
                    guild_id,
                    thread: Box::new(thread),
                }
            }
            _ => Event::Other(name),
        },
        "THREAD_DELETE" => match serde_json::from_value::<RawThreadGone>(data) {
            Ok(RawThreadGone { id, guild_id }) => Event::ThreadDeleted { guild_id, id },
            Err(_) => Event::Other(name),
        },
        _ => match serde_json::from_value::<RawThreadSync>(data) {
            Ok(mut sync) => {
                if let Some(parents) = &mut sync.channel_ids {
                    parents.truncate(MAX_SYNCED_PARENTS);
                }
                Event::ThreadsSynced {
                    guild_id: sync.guild_id,
                    parents: sync.channel_ids,
                    threads: sync.threads,
                }
            }
            Err(_) => Event::Other(name),
        },
    }
}

/// Reads the data of the dispatch `name`. An event Lumina has no use for, or one
/// about something it may not hold, is [`Event::Other`] rather than an error.
fn dispatch_event(name: String, data: Value) -> Result<Event, FrameError> {
    Ok(match name.as_str() {
        "READY" => {
            let ready: RawReady =
                serde_json::from_value(data).map_err(|error| malformed(&error))?;
            Event::Ready(Box::new(ready.into()))
        }
        "RESUMED" => Event::Resumed,
        "GUILD_CREATE" => Event::GuildCreate(Box::new(
            serde_json::from_value(data).map_err(|error| malformed(&error))?,
        )),
        "MESSAGE_CREATE" => Event::MessageCreate(Box::new(
            serde_json::from_value(data).map_err(|error| malformed(&error))?,
        )),
        // Edits and deletions are about messages Lumina may not hold;
        // one that is not understood is not an error.
        "MESSAGE_UPDATE" => match serde_json::from_value::<MessageEdit>(data) {
            Ok(mut edit) => {
                if let Some(embeds) = &mut edit.embeds {
                    embeds.truncate(crate::model::MAX_SHOWN);
                }
                Event::MessageUpdate(Box::new(edit))
            }
            Err(_) => Event::Other(name),
        },
        "THREAD_CREATE" | "THREAD_UPDATE" | "THREAD_DELETE" | "THREAD_LIST_SYNC" => {
            thread_event(name, data)
        }
        "MESSAGE_DELETE" => match serde_json::from_value::<RawDelete>(data) {
            Ok(RawDelete { id, channel_id }) => Event::MessageDelete { channel_id, id },
            Err(_) => Event::Other(name),
        },
        "MESSAGE_DELETE_BULK" => match serde_json::from_value::<RawDeleteBulk>(data) {
            Ok(mut bulk) => {
                bulk.ids.truncate(MAX_BULK);
                Event::MessageDeleteBulk {
                    channel_id: bulk.channel_id,
                    ids: bulk.ids,
                }
            }
            Err(_) => Event::Other(name),
        },
        // Reactions come in great numbers and are only a count to
        // show: one that is not understood, or has nothing to show, is
        // not an error.
        "MESSAGE_REACTION_ADD" => match serde_json::from_value::<RawReaction>(data) {
            Ok(reaction) if reaction.emoji.is_shown() => Event::ReactionAdd {
                channel_id: reaction.channel_id,
                message_id: reaction.message_id,
                user_id: reaction.user_id,
                emoji: reaction.emoji,
            },
            _ => Event::Other(name),
        },
        "MESSAGE_REACTION_REMOVE" => match serde_json::from_value::<RawReaction>(data) {
            Ok(reaction) if reaction.emoji.is_shown() => Event::ReactionRemove {
                channel_id: reaction.channel_id,
                message_id: reaction.message_id,
                user_id: reaction.user_id,
                emoji: reaction.emoji,
            },
            _ => Event::Other(name),
        },
        "MESSAGE_REACTION_REMOVE_ALL" => match serde_json::from_value::<RawReactionsGone>(data) {
            Ok(gone) => Event::ReactionRemoveAll {
                channel_id: gone.channel_id,
                message_id: gone.message_id,
            },
            Err(_) => Event::Other(name),
        },
        "MESSAGE_REACTION_REMOVE_EMOJI" => match serde_json::from_value::<RawReactionsGone>(data) {
            Ok(RawReactionsGone {
                channel_id,
                message_id,
                emoji: Some(emoji),
            }) if emoji.is_shown() => Event::ReactionRemoveEmoji {
                channel_id,
                message_id,
                emoji,
            },
            _ => Event::Other(name),
        },
        // Channels come and go all the time and Lumina uses few of
        // them: one that is not understood is not an error.
        "CHANNEL_CREATE" => match serde_json::from_value::<Channel>(data) {
            Ok(channel) if channel.is_direct() => Event::ChannelCreate(Box::new(channel)),
            _ => Event::Other(name),
        },
        _ => Event::Other(name),
    })
}

impl From<RawReady> for Ready {
    fn from(raw: RawReady) -> Self {
        let resume_url = raw
            .resume_gateway_url
            .as_deref()
            .and_then(|address| match GatewayUrl::parse(address) {
                Ok(url) => Some(url),
                Err(error) => {
                    tracing::warn!(%error, "ignoring a resume address that is not a Discord gateway");
                    None
                }
            });
        let mut guilds = Vec::with_capacity(raw.guilds.len());
        let mut described = Vec::new();
        for guild in raw.guilds {
            match guild {
                RawReadyGuild::Full(full) => {
                    guilds.push(full.id);
                    described.push(*full);
                }
                RawReadyGuild::Named(named) => guilds.push(named.id),
            }
        }
        let mut direct: Vec<Channel> = raw
            .private_channels
            .into_iter()
            .filter_map(|value| serde_json::from_value::<Channel>(value).ok())
            .filter(Channel::is_direct)
            .collect();
        if direct.len() > MAX_DIRECT {
            // The newest conversations are the ones worth keeping.
            direct.sort_by_key(|channel| std::cmp::Reverse(channel.last_message_id));
            direct.truncate(MAX_DIRECT);
        }
        Self {
            user: raw.user,
            session_id: raw.session_id,
            resume_url,
            guilds,
            described,
            direct,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READY: &str = r#"{
        "op": 0, "s": 1, "t": "READY",
        "d": {
            "v": 10,
            "user": {"id": "80351110224678912", "username": "lumina-bot", "bot": true,
                     "avatar": null, "discriminator": "0", "verified": true},
            "guilds": [{"id": "41771983423143937", "unavailable": true},
                       {"id": "41771983423143938", "unavailable": true}],
            "session_id": "abc123",
            "resume_gateway_url": "wss://gateway-us-east1-b.discord.gg",
            "application": {"id": "80351110224678913", "flags": 0}
        }
    }"#;

    fn ready() -> Ready {
        match parse(READY).unwrap() {
            Incoming::Dispatch {
                event: Event::Ready(ready),
                ..
            } => *ready,
            other => panic!("not ready: {other:?}"),
        }
    }

    #[test]
    fn hello_gives_the_heartbeat_interval() {
        assert_eq!(
            parse(r#"{"op":10,"d":{"heartbeat_interval":41250},"s":null,"t":null}"#),
            Ok(Incoming::Hello {
                heartbeat_interval: Duration::from_millis(41_250)
            })
        );
    }

    #[test]
    fn a_useless_heartbeat_interval_is_refused() {
        for (millis, text) in [
            (0_u64, "0"),
            (600_001, "600001"),
            (u64::MAX, "18446744073709551615"),
        ] {
            assert_eq!(
                parse(&format!(
                    r#"{{"op":10,"d":{{"heartbeat_interval":{text}}}}}"#
                )),
                Err(FrameError::BadInterval(millis))
            );
        }
        assert!(parse(r#"{"op":10,"d":{"heartbeat_interval":600000}}"#).is_ok());
        assert!(parse(r#"{"op":10,"d":{"heartbeat_interval":1}}"#).is_ok());
    }

    #[test]
    fn hello_without_an_interval_is_malformed() {
        for text in [
            r#"{"op":10,"d":{}}"#,
            r#"{"op":10,"d":null}"#,
            r#"{"op":10}"#,
            r#"{"op":10,"d":{"heartbeat_interval":"41250"}}"#,
            r#"{"op":10,"d":{"heartbeat_interval":-5}}"#,
        ] {
            assert!(
                matches!(parse(text), Err(FrameError::Malformed(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn ready_carries_the_account_the_session_and_the_servers() {
        let ready = ready();
        assert_eq!(ready.user.username, "lumina-bot");
        assert_eq!(ready.user.id.get(), 80_351_110_224_678_912);
        assert!(ready.user.bot);
        assert_eq!(ready.user.avatar, None);
        assert_eq!(ready.session_id, "abc123");
        assert_eq!(
            ready.resume_url.as_ref().map(GatewayUrl::host),
            Some("gateway-us-east1-b.discord.gg")
        );
        assert_eq!(
            ready.guilds.iter().map(|id| id.get()).collect::<Vec<_>>(),
            [41_771_983_423_143_937, 41_771_983_423_143_938]
        );
        assert!(matches!(
            parse(READY),
            Ok(Incoming::Dispatch { sequence: 1, .. })
        ));
    }

    #[test]
    fn a_bots_ready_describes_no_server() {
        assert_eq!(ready().described, Vec::new());
    }

    #[test]
    fn a_users_ready_describes_the_servers_it_can_in_full() {
        let text = r#"{
            "op": 0, "s": 1, "t": "READY",
            "d": {
                "user": {"id": "7", "username": "someone"},
                "session_id": "abc",
                "guilds": [
                    {"id": "10", "name": "Workshop", "icon": "abc123", "extra": [1, 2],
                     "channels": [
                        {"id": "11", "type": 0, "name": "general", "position": 1,
                         "parent_id": null, "topic": "ignored"},
                        {"id": "12", "type": 2, "name": "Voice", "position": 2},
                        {"id": "13", "type": 99, "name": "something new"}
                     ]},
                    {"id": "20", "unavailable": true},
                    {"id": "30", "name": "Library", "channels": []}
                ]
            }
        }"#;
        let Ok(Incoming::Dispatch {
            event: Event::Ready(ready),
            ..
        }) = parse(text)
        else {
            panic!("not ready");
        };
        // Every server is named, in order; those with a name are described.
        assert_eq!(
            ready.guilds.iter().map(|id| id.get()).collect::<Vec<_>>(),
            [10, 20, 30]
        );
        assert_eq!(
            ready
                .described
                .iter()
                .map(|guild| (guild.id.get(), guild.name.as_str()))
                .collect::<Vec<_>>(),
            [(10, "Workshop"), (30, "Library")]
        );
        let workshop = &ready.described[0];
        assert_eq!(workshop.icon.as_deref(), Some("abc123"));
        assert_eq!(workshop.channels.len(), 3);
        assert_eq!(workshop.channels[0].kind, crate::model::ChannelKind::Text);
        assert_eq!(
            workshop.channels[2].kind,
            crate::model::ChannelKind::Other(99)
        );
    }

    #[test]
    fn a_users_ready_lists_its_direct_conversations_and_nothing_else_private() {
        let text = r#"{"op":0,"s":1,"t":"READY","d":{
            "user":{"id":"7","username":"me"},"session_id":"s","guilds":[],
            "private_channels":[
              {"id":"5","type":1,"last_message_id":"900",
               "recipients":[{"id":"2","username":"mira"}]},
              {"id":"6","type":3,"name":"Game night","recipients":[]},
              {"id":"9","type":0,"name":"not a conversation"},
              {"id":"nonsense","type":1},
              "text"]}}"#;
        let Ok(Incoming::Dispatch {
            event: Event::Ready(ready),
            ..
        }) = parse(text)
        else {
            panic!("not ready");
        };
        let ids: Vec<u64> = ready.direct.iter().map(|c| c.id.get()).collect();
        assert_eq!(ids, [5, 6]);
        assert_eq!(ready.direct[0].display_name(), "mira");
    }

    #[test]
    fn too_many_conversations_in_a_ready_keep_the_newest() {
        let items: Vec<String> = (1..=u64::try_from(MAX_DIRECT).unwrap() + 5)
            .map(|n| format!(r#"{{"id":"{n}","type":1,"last_message_id":"{n}"}}"#))
            .collect();
        let text = format!(
            r#"{{"op":0,"s":1,"t":"READY","d":{{"user":{{"id":"7","username":"me"}},
                "session_id":"s","guilds":[],"private_channels":[{}]}}}}"#,
            items.join(",")
        );
        let Ok(Incoming::Dispatch {
            event: Event::Ready(ready),
            ..
        }) = parse(&text)
        else {
            panic!("not ready");
        };
        assert_eq!(ready.direct.len(), MAX_DIRECT);
        let newest = ready.direct.iter().map(|c| c.id.get()).max();
        let oldest = ready.direct.iter().map(|c| c.id.get()).min();
        assert_eq!(newest, Some(u64::try_from(MAX_DIRECT).unwrap() + 5));
        assert_eq!(oldest, Some(6));
    }

    #[test]
    fn a_new_conversation_is_an_event_and_other_channels_are_not() {
        let dispatch = |data: &str| {
            parse(&format!(
                r#"{{"op":0,"s":2,"t":"CHANNEL_CREATE","d":{data}}}"#
            ))
        };
        assert!(matches!(
            dispatch(r#"{"id":"5","type":1,"recipients":[{"id":"2","username":"mira"}]}"#),
            Ok(Incoming::Dispatch {
                event: Event::ChannelCreate(_),
                ..
            })
        ));
        for other in [
            r#"{"id":"5","type":0,"name":"general","guild_id":"1"}"#,
            r#"{"id":"5","type":2,"name":"Voice"}"#,
            r#"{"type":1}"#,
            "null",
        ] {
            assert!(
                matches!(
                    dispatch(other),
                    Ok(Incoming::Dispatch {
                        event: Event::Other(_),
                        ..
                    })
                ),
                "{other}"
            );
        }
    }

    fn dispatch(name: &str, data: &str) -> Event {
        let text = format!(r#"{{"op":0,"s":2,"t":"{name}","d":{data}}}"#);
        match parse(&text) {
            Ok(Incoming::Dispatch { event, .. }) => event,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reactions_are_read_as_events_and_odd_ones_are_not_errors() {
        let up = || ReactionEmoji {
            id: None,
            name: Some("x".to_owned()),
        };
        let at = |number: u64| Snowflake::new(number).unwrap();
        let body =
            r#""channel_id":"4","message_id":"9","user_id":"3","emoji":{"id":null,"name":"x"}"#;
        assert_eq!(
            dispatch("MESSAGE_REACTION_ADD", &format!("{{{body}}}")),
            Event::ReactionAdd {
                channel_id: at(4),
                message_id: at(9),
                user_id: at(3),
                emoji: up()
            }
        );
        assert_eq!(
            dispatch("MESSAGE_REACTION_REMOVE", &format!("{{{body}}}")),
            Event::ReactionRemove {
                channel_id: at(4),
                message_id: at(9),
                user_id: at(3),
                emoji: up()
            }
        );
        assert_eq!(
            dispatch(
                "MESSAGE_REACTION_REMOVE_ALL",
                r#"{"channel_id":"4","message_id":"9"}"#
            ),
            Event::ReactionRemoveAll {
                channel_id: at(4),
                message_id: at(9)
            }
        );
        assert_eq!(
            dispatch(
                "MESSAGE_REACTION_REMOVE_EMOJI",
                r#"{"channel_id":"4","message_id":"9","emoji":{"name":"x"}}"#
            ),
            Event::ReactionRemoveEmoji {
                channel_id: at(4),
                message_id: at(9),
                emoji: up()
            }
        );
        for (name, data) in [
            ("MESSAGE_REACTION_ADD", r#"{"channel_id":"4"}"#),
            ("MESSAGE_REACTION_ADD", "[]"),
            (
                "MESSAGE_REACTION_ADD",
                r#"{"channel_id":"4","message_id":"9","user_id":"3","emoji":{"name":""}}"#,
            ),
            ("MESSAGE_REACTION_REMOVE", r#"{"user_id":"3"}"#),
            ("MESSAGE_REACTION_REMOVE_ALL", "5"),
            (
                "MESSAGE_REACTION_REMOVE_EMOJI",
                r#"{"channel_id":"4","message_id":"9"}"#,
            ),
            (
                "MESSAGE_REACTION_REMOVE_EMOJI",
                r#"{"channel_id":"4","message_id":"9","emoji":{"name":""}}"#,
            ),
        ] {
            assert_eq!(
                dispatch(name, data),
                Event::Other(name.to_owned()),
                "{data}"
            );
        }
    }

    #[test]
    fn an_edit_carries_only_what_changed() {
        let Event::MessageUpdate(edit) = dispatch(
            "MESSAGE_UPDATE",
            r#"{"id":"9","channel_id":"4","content":"new words",
                "edited_timestamp":"2021-03-04T06:00:00+00:00","guild_id":"1"}"#,
        ) else {
            panic!("not an edit");
        };
        assert_eq!(edit.id.get(), 9);
        assert_eq!(edit.channel_id.get(), 4);
        assert_eq!(edit.content.as_deref(), Some("new words"));
        assert!(edit.edited.is_some());
        assert_eq!(edit.embeds, None);
    }

    #[test]
    fn a_card_arriving_is_an_update_without_an_edit() {
        let Event::MessageUpdate(edit) = dispatch(
            "MESSAGE_UPDATE",
            r#"{"id":"9","channel_id":"4","embeds":[{"title":"A page","url":"https://x"}]}"#,
        ) else {
            panic!("not an edit");
        };
        assert_eq!(edit.content, None);
        assert_eq!(edit.edited, None);
        assert_eq!(edit.embeds.map(|cards| cards.len()), Some(1));
    }

    #[test]
    fn an_update_keeps_a_bounded_number_of_cards() {
        let cards = vec![r#"{"title":"t"}"#; 40].join(",");
        let Event::MessageUpdate(edit) = dispatch(
            "MESSAGE_UPDATE",
            &format!(r#"{{"id":"9","channel_id":"4","embeds":[{cards}]}}"#),
        ) else {
            panic!("not an edit");
        };
        assert_eq!(
            edit.embeds.map(|cards| cards.len()),
            Some(crate::model::MAX_SHOWN)
        );
    }

    #[test]
    fn deletions_name_the_channel_and_the_messages() {
        assert_eq!(
            dispatch("MESSAGE_DELETE", r#"{"id":"9","channel_id":"4"}"#),
            Event::MessageDelete {
                channel_id: Snowflake::new(4).unwrap(),
                id: Snowflake::new(9).unwrap()
            }
        );
        let Event::MessageDeleteBulk { channel_id, ids } = dispatch(
            "MESSAGE_DELETE_BULK",
            r#"{"ids":["7","8","9"],"channel_id":"4"}"#,
        ) else {
            panic!("not a bulk deletion");
        };
        assert_eq!(channel_id.get(), 4);
        assert_eq!(ids.iter().map(|id| id.get()).collect::<Vec<_>>(), [7, 8, 9]);
    }

    #[test]
    fn a_bulk_deletion_is_capped() {
        let many = (1..=MAX_BULK + 50)
            .map(|n| format!(r#""{n}""#))
            .collect::<Vec<_>>()
            .join(",");
        let Event::MessageDeleteBulk { ids, .. } = dispatch(
            "MESSAGE_DELETE_BULK",
            &format!(r#"{{"ids":[{many}],"channel_id":"4"}}"#),
        ) else {
            panic!("not a bulk deletion");
        };
        assert_eq!(ids.len(), MAX_BULK);
    }

    #[test]
    fn edits_and_deletions_that_are_not_understood_are_not_errors() {
        for (name, data) in [
            ("MESSAGE_UPDATE", r#"{"id":"9"}"#),
            ("MESSAGE_UPDATE", r#"{"id":"x","channel_id":"4"}"#),
            ("MESSAGE_UPDATE", "null"),
            ("MESSAGE_DELETE", r#"{"id":"9"}"#),
            ("MESSAGE_DELETE", "[]"),
            ("MESSAGE_DELETE_BULK", r#"{"channel_id":"4"}"#),
            ("MESSAGE_DELETE_BULK", r#"{"ids":"7","channel_id":"4"}"#),
        ] {
            assert!(
                matches!(dispatch(name, data), Event::Other(_)),
                "{name} {data}"
            );
        }
    }

    #[test]
    fn a_server_in_the_ready_without_an_id_is_malformed() {
        let text = r#"{"op":0,"s":1,"t":"READY","d":{
            "user":{"id":"7","username":"x"},"session_id":"s",
            "guilds":[{"name":"No id"}]}}"#;
        assert!(matches!(parse(text), Err(FrameError::Malformed(_))));
    }

    #[test]
    fn a_resume_address_outside_discord_is_dropped_not_followed() {
        let text = READY.replace("gateway-us-east1-b.discord.gg", "evil.example.com");
        match parse(&text).unwrap() {
            Incoming::Dispatch {
                event: Event::Ready(ready),
                ..
            } => assert_eq!(ready.resume_url, None),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn ready_without_a_session_or_user_is_malformed() {
        for field in ["session_id", "user"] {
            let text = READY.replace(&format!("\"{field}\""), "\"other\"");
            assert!(
                matches!(parse(&text), Err(FrameError::Malformed(_))),
                "{field}"
            );
        }
    }

    #[test]
    fn ready_with_a_bad_id_is_malformed() {
        let text = READY.replace("41771983423143937", "not-a-number");
        assert!(matches!(parse(&text), Err(FrameError::Malformed(_))));
    }

    #[test]
    fn resumed_and_unknown_events_are_told_apart() {
        assert_eq!(
            parse(r#"{"op":0,"s":9,"t":"RESUMED","d":{}}"#),
            Ok(Incoming::Dispatch {
                sequence: 9,
                event: Event::Resumed
            })
        );
        assert_eq!(
            parse(r#"{"op":0,"s":10,"t":"TYPING_START","d":{"x":1}}"#),
            Ok(Incoming::Dispatch {
                sequence: 10,
                event: Event::Other("TYPING_START".to_owned())
            })
        );
    }

    #[test]
    fn a_server_with_its_channels_is_an_event() {
        let text = r#"{"op":0,"s":2,"t":"GUILD_CREATE","d":{"id":"10","name":"Workshop",
            "channels":[{"id":"12","type":0,"name":"general"}]}}"#;
        match parse(text).unwrap() {
            Incoming::Dispatch {
                sequence: 2,
                event: Event::GuildCreate(guild),
            } => {
                assert_eq!(guild.name, "Workshop");
                assert_eq!(guild.channels.len(), 1);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_message_is_an_event() {
        let text = r#"{"op":0,"s":7,"t":"MESSAGE_CREATE","d":{"id":"100","channel_id":"12",
            "author":{"id":"2","username":"bo"},"content":"hi",
            "timestamp":"2021-03-04T05:06:07.5+00:00"}}"#;
        match parse(text).unwrap() {
            Incoming::Dispatch {
                sequence: 7,
                event: Event::MessageCreate(message),
            } => {
                assert_eq!(message.content, "hi");
                assert_eq!(message.timestamp.unix_seconds(), 1_614_834_367);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_server_or_message_that_cannot_be_read_is_malformed() {
        for text in [
            r#"{"op":0,"s":2,"t":"GUILD_CREATE","d":{"id":"10"}}"#,
            r#"{"op":0,"s":2,"t":"GUILD_CREATE","d":null}"#,
            r#"{"op":0,"s":2,"t":"GUILD_CREATE","d":{"id":"10","name":"x","channels":[{"id":"1"}]}}"#,
            r#"{"op":0,"s":3,"t":"MESSAGE_CREATE","d":{}}"#,
            r#"{"op":0,"s":3,"t":"MESSAGE_CREATE","d":[]}"#,
        ] {
            assert!(
                matches!(parse(text), Err(FrameError::Malformed(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn an_event_needs_a_sequence_and_a_name() {
        assert_eq!(
            parse(r#"{"op":0,"t":"RESUMED","d":{}}"#),
            Err(FrameError::Missing("s"))
        );
        assert_eq!(
            parse(r#"{"op":0,"s":1,"d":{}}"#),
            Err(FrameError::Missing("t"))
        );
        assert_eq!(
            parse(r#"{"op":0,"s":null,"t":"RESUMED","d":{}}"#),
            Err(FrameError::Missing("s"))
        );
    }

    #[test]
    fn the_small_opcodes() {
        assert_eq!(parse(r#"{"op":1,"d":null}"#), Ok(Incoming::Heartbeat));
        assert_eq!(parse(r#"{"op":7,"d":null}"#), Ok(Incoming::Reconnect));
        assert_eq!(parse(r#"{"op":11}"#), Ok(Incoming::HeartbeatAck));
        assert_eq!(parse(r#"{"op":99,"d":1}"#), Ok(Incoming::Unknown(99)));
    }

    #[test]
    fn an_invalid_session_says_whether_it_can_be_resumed() {
        assert_eq!(
            parse(r#"{"op":9,"d":true}"#),
            Ok(Incoming::InvalidSession { resumable: true })
        );
        assert_eq!(
            parse(r#"{"op":9,"d":false}"#),
            Ok(Incoming::InvalidSession { resumable: false })
        );
        // When in doubt, start over rather than resume.
        assert_eq!(
            parse(r#"{"op":9}"#),
            Ok(Incoming::InvalidSession { resumable: false })
        );
        assert_eq!(
            parse(r#"{"op":9,"d":"yes"}"#),
            Ok(Incoming::InvalidSession { resumable: false })
        );
    }

    #[test]
    fn messages_that_are_not_gateway_json_are_errors_not_panics() {
        for text in [
            "",
            "{",
            "[]",
            "null",
            "42",
            r#"{"d":1}"#,
            r#"{"op":"0"}"#,
            r#"{"op":300}"#,
            r#"{"op":-1}"#,
        ] {
            assert!(
                matches!(parse(text), Err(FrameError::Malformed(_))),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_huge_message_is_refused_before_it_is_parsed() {
        let text = format!(r#"{{"op":11,"pad":"{}"}}"#, "x".repeat(MAX_FRAME_BYTES));
        assert_eq!(parse(&text), Err(FrameError::TooLarge(text.len())));
    }

    #[test]
    fn deeply_nested_json_is_an_error_not_a_stack_overflow() {
        let text = format!(
            r#"{{"op":0,"s":1,"t":"X","d":{}{}}}"#,
            "[".repeat(100_000),
            "]".repeat(100_000)
        );
        assert!(matches!(parse(&text), Err(FrameError::Malformed(_))));
    }

    #[test]
    fn threads_are_read_as_events() {
        let made = r#"{"id":"31","guild_id":"1","type":11,"name":"talk","parent_id":"20",
                       "owner_id":"5","member_count":2,"newly_created":true,
                       "thread_metadata":{"archived":false,"locked":false}}"#;
        for name in ["THREAD_CREATE", "THREAD_UPDATE"] {
            let Event::ThreadChanged { guild_id, thread } = dispatch(name, made) else {
                panic!("{name}");
            };
            assert_eq!(guild_id.get(), 1);
            assert_eq!(
                (thread.id.get(), thread.name.as_deref()),
                (31, Some("talk"))
            );
            assert_eq!(thread.parent_id.map(Snowflake::get), Some(20));
            assert!(!thread.archived);
        }
        let put_away = r#"{"id":"31","guild_id":"1","type":11,"parent_id":"20",
                           "thread_metadata":{"archived":true}}"#;
        let Event::ThreadChanged { thread, .. } = dispatch("THREAD_UPDATE", put_away) else {
            panic!("archived");
        };
        assert!(thread.archived);
        assert_eq!(
            dispatch(
                "THREAD_DELETE",
                r#"{"id":"31","guild_id":"1","parent_id":"20","type":11}"#
            ),
            Event::ThreadDeleted {
                guild_id: Snowflake::new(1).unwrap(),
                id: Snowflake::new(31).unwrap()
            }
        );
    }

    #[test]
    fn a_thread_list_names_its_channels_or_all_of_them() {
        let Event::ThreadsSynced {
            guild_id,
            parents,
            threads,
        } = dispatch(
            "THREAD_LIST_SYNC",
            r#"{"guild_id":"1","channel_ids":["20","21"],"members":[{"id":"31"}],
                "threads":[{"id":"31","type":11,"parent_id":"20"}, 5,
                           {"id":"32","type":11,"parent_id":"21",
                            "thread_metadata":{"archived":true}}]}"#,
        )
        else {
            panic!("sync");
        };
        assert_eq!(guild_id.get(), 1);
        assert_eq!(parents.unwrap().len(), 2);
        assert_eq!(
            threads.len(),
            1,
            "an odd entry and an archived thread are left out"
        );
        let Event::ThreadsSynced {
            parents, threads, ..
        } = dispatch("THREAD_LIST_SYNC", r#"{"guild_id":"1","threads":[]}"#)
        else {
            panic!("sync of all");
        };
        assert_eq!((parents, threads.len()), (None, 0));
        // The channels named are bounded however many Discord names.
        let many = (1..=MAX_SYNCED_PARENTS + 20)
            .map(|n| format!(r#""{n}""#))
            .collect::<Vec<_>>()
            .join(",");
        let Event::ThreadsSynced { parents, .. } = dispatch(
            "THREAD_LIST_SYNC",
            &format!(r#"{{"guild_id":"1","channel_ids":[{many}]}}"#),
        ) else {
            panic!("many");
        };
        assert_eq!(parents.unwrap().len(), MAX_SYNCED_PARENTS);
    }

    #[test]
    fn odd_thread_events_are_not_errors() {
        for (name, data) in [
            ("THREAD_CREATE", r#"{"id":"31","type":11}"#),
            ("THREAD_CREATE", r#"{"id":"31","guild_id":"1","type":0}"#),
            ("THREAD_UPDATE", r#"{"guild_id":"1","type":11}"#),
            ("THREAD_UPDATE", r"[1]"),
            ("THREAD_DELETE", r#"{"id":"31"}"#),
            ("THREAD_LIST_SYNC", r#"{"threads":[]}"#),
            ("THREAD_LIST_SYNC", r#""x""#),
        ] {
            assert_eq!(
                dispatch(name, data),
                Event::Other(name.to_owned()),
                "{name} {data}"
            );
        }
    }

    #[test]
    fn an_edit_can_be_made_from_the_whole_message() {
        let message: Message = serde_json::from_str(
            r#"{"id":"7","channel_id":"5","author":{"id":"3","username":"me"},
                "content":"fixed","timestamp":"2024-01-01T00:00:00.000000+00:00",
                "edited_timestamp":"2024-01-01T00:05:00.000000+00:00"}"#,
        )
        .unwrap();
        let edit = MessageEdit::of(&message);
        assert_eq!((edit.id.get(), edit.channel_id.get()), (7, 5));
        assert_eq!(edit.content.as_deref(), Some("fixed"));
        assert_eq!(edit.edited, message.edited);
        assert_eq!(edit.embeds, Some(Vec::new()));
    }
}
