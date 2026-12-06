//! What Discord describes, as plain data: accounts, servers, channels and
//! messages.
//!
//! Only the fields Lumina uses are read; Discord sends many more and adds new
//! ones, which are ignored. All of it is untrusted input: ids are checked to be
//! numbers ([`Snowflake`]) and times are parsed ([`Timestamp`]), so the rest of
//! the program never handles a string that merely looks like one.

use std::str::FromStr;

use serde::Deserialize;
use thiserror::Error;

use crate::cdn::ImageUrl;
use crate::snowflake::Snowflake;

/// An account.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct User {
    /// The account's id.
    pub id: Snowflake,
    /// The login name.
    pub username: String,
    /// The name shown to others, if the account set one.
    #[serde(default)]
    pub global_name: Option<String>,
    /// The hash of the avatar image, if there is one.
    #[serde(default)]
    pub avatar: Option<String>,
    /// Whether the account is a bot.
    #[serde(default)]
    pub bot: bool,
}

impl User {
    /// The name to show: the display name if there is one, else the login name.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.global_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(&self.username)
    }
}

/// What a channel is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(from = "u8")]
pub enum ChannelKind {
    /// A text channel in a server.
    Text,
    /// A direct message with one person.
    DirectMessage,
    /// A voice channel in a server.
    Voice,
    /// A direct message with several people.
    GroupDirectMessage,
    /// A heading that groups channels.
    Category,
    /// A text channel whose messages can be followed from other servers.
    Announcement,
    /// A stage channel.
    Stage,
    /// A forum (or a media channel, which is the same with pictures), whose
    /// posts are threads.
    Forum,
    /// A thread: a conversation under a channel, or a post in a forum.
    Thread,
    /// A kind this version does not know, by Discord's number.
    Other(u8),
}

impl From<u8> for ChannelKind {
    fn from(number: u8) -> Self {
        match number {
            0 => Self::Text,
            1 => Self::DirectMessage,
            2 => Self::Voice,
            3 => Self::GroupDirectMessage,
            4 => Self::Category,
            5 => Self::Announcement,
            10..=12 => Self::Thread,
            13 => Self::Stage,
            15 | 16 => Self::Forum,
            other => Self::Other(other),
        }
    }
}

impl ChannelKind {
    /// Whether people talk in the channel rather than type: the Discord client
    /// lists these after the text channels of the same category.
    #[must_use]
    pub fn is_voice_like(self) -> bool {
        matches!(self, Self::Voice | Self::Stage)
    }

    /// Whether the channel is a plain list of messages that can be read.
    #[must_use]
    pub fn has_messages(self) -> bool {
        matches!(
            self,
            Self::Text
                | Self::DirectMessage
                | Self::GroupDirectMessage
                | Self::Announcement
                | Self::Thread
        )
    }
}

/// A channel of a server (or a direct message).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Channel {
    /// The channel's id.
    pub id: Snowflake,
    /// What the channel is for.
    #[serde(rename = "type")]
    pub kind: ChannelKind,
    /// The name; direct messages have none.
    #[serde(default)]
    pub name: Option<String>,
    /// The category the channel is in, if any.
    #[serde(default)]
    pub parent_id: Option<Snowflake>,
    /// Where the channel sits in the list.
    #[serde(default)]
    pub position: i32,
    /// The people in a direct message, other than the account itself. Empty
    /// for a channel of a server.
    #[serde(default)]
    pub recipients: Vec<User>,
    /// The newest message of the channel, if Discord says: direct messages are
    /// listed with the latest conversation first.
    #[serde(default)]
    pub last_message_id: Option<Snowflake>,
    /// Whether a thread has been put away (archived). Discord lists only the
    /// active threads of a server, and says when one is archived.
    #[serde(
        default,
        rename = "thread_metadata",
        deserialize_with = "archived_flag"
    )]
    pub archived: bool,
}

impl Channel {
    /// Whether this is a conversation with people rather than a channel of a
    /// server.
    #[must_use]
    pub fn is_direct(&self) -> bool {
        matches!(
            self.kind,
            ChannelKind::DirectMessage | ChannelKind::GroupDirectMessage
        )
    }

    /// The name to list the channel under: for a direct message the person's
    /// name, for a group its name or else the names of its people, for a
    /// channel of a server its name. Never empty.
    #[must_use]
    pub fn display_name(&self) -> String {
        if let Some(name) = self.name.as_deref().filter(|name| !name.is_empty()) {
            return name.to_owned();
        }
        let people: Vec<&str> = self.recipients.iter().map(User::display_name).collect();
        if people.is_empty() {
            "Unnamed conversation".to_owned()
        } else {
            people.join(", ")
        }
    }
}

/// A server, as sent when the connection starts.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Guild {
    /// The server's id.
    pub id: Snowflake,
    /// The name.
    pub name: String,
    /// The hash of the icon image, if there is one.
    #[serde(default)]
    pub icon: Option<String>,
    /// The channels, in no particular order.
    #[serde(default)]
    pub channels: Vec<Channel>,
    /// The active threads of the server, newest first, at most
    /// [`MAX_THREADS`]. Archived threads are not here: Discord does not send
    /// them with the server.
    #[serde(default, deserialize_with = "thread_list")]
    pub threads: Vec<Channel>,
}

/// The most active threads kept for one server. A busy server can have more;
/// the newest are kept.
pub const MAX_THREADS: usize = 200;

impl Guild {
    /// The active threads under `parent` (a text channel or a forum), newest
    /// first.
    pub fn threads_of(&self, parent: Snowflake) -> impl Iterator<Item = &Channel> {
        self.threads
            .iter()
            .filter(move |thread| thread.parent_id == Some(parent))
    }

    /// Takes in a thread that was created or changed: added if it is new,
    /// replaced if it is known, forgotten if it is now archived. Something
    /// that is not a thread is ignored. Says whether the list changed.
    pub fn put_thread(&mut self, thread: &Channel) -> bool {
        if thread.kind != ChannelKind::Thread {
            return false;
        }
        if thread.archived {
            return self.remove_thread(thread.id);
        }
        let before = self.threads.clone();
        match self.threads.iter_mut().find(|known| known.id == thread.id) {
            Some(known) => known.clone_from(thread),
            None => self.threads.push(thread.clone()),
        }
        self.threads
            .sort_by_key(|known| std::cmp::Reverse(known.id));
        self.threads.truncate(MAX_THREADS);
        self.threads != before
    }

    /// Forgets a thread. Says whether there was one.
    pub fn remove_thread(&mut self, id: Snowflake) -> bool {
        let before = self.threads.len();
        self.threads.retain(|known| known.id != id);
        self.threads.len() != before
    }

    /// Replaces the threads under the channels in `parents` with `threads`, or
    /// all of them if no channel is named, as Discord does when it tells what
    /// is active. Says whether the list changed.
    pub fn sync_threads(&mut self, parents: Option<&[Snowflake]>, threads: Vec<Channel>) -> bool {
        let before = self.threads.clone();
        self.threads.retain(|known| {
            parents.is_some_and(|named| {
                known
                    .parent_id
                    .is_none_or(|parent| !named.contains(&parent))
            })
        });
        for thread in threads {
            if thread.kind == ChannelKind::Thread
                && !thread.archived
                && !self.threads.iter().any(|known| known.id == thread.id)
            {
                self.threads.push(thread);
            }
        }
        self.threads
            .sort_by_key(|known| std::cmp::Reverse(known.id));
        self.threads.truncate(MAX_THREADS);
        self.threads != before
    }

    /// The channels in the order the Discord client lists them: those outside a
    /// category first, then each category (by position) followed by its
    /// channels. Inside each group text channels come before voice ones, then
    /// by position, then by id. A channel whose category is not in the list
    /// counts as outside any category.
    #[must_use]
    pub fn ordered_channels(&self) -> Vec<&Channel> {
        let key = |channel: &&Channel| (channel.kind.is_voice_like(), channel.position, channel.id);
        let is_category = |channel: &&Channel| channel.kind == ChannelKind::Category;
        let mut categories: Vec<&Channel> = self.channels.iter().filter(is_category).collect();
        categories.sort_by_key(key);
        let belongs_to =
            |channel: &Channel, category: &Channel| channel.parent_id == Some(category.id);
        let mut ordered: Vec<&Channel> = self
            .channels
            .iter()
            .filter(|channel| !is_category(channel))
            .filter(|channel| {
                !categories
                    .iter()
                    .any(|category| belongs_to(channel, category))
            })
            .collect();
        ordered.sort_by_key(key);
        for category in categories {
            ordered.push(category);
            let mut children: Vec<&Channel> = self
                .channels
                .iter()
                .filter(|channel| !is_category(channel) && belongs_to(channel, category))
                .collect();
            children.sort_by_key(key);
            ordered.extend(children);
        }
        ordered
    }
}

/// A message.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Message {
    /// The message's id.
    pub id: Snowflake,
    /// The channel it was sent in.
    pub channel_id: Snowflake,
    /// The server, for messages in one.
    #[serde(default)]
    pub guild_id: Option<Snowflake>,
    /// Who sent it.
    pub author: User,
    /// The text. Empty when Discord withholds it: an application without the
    /// message content intent gets no text.
    #[serde(default)]
    pub content: String,
    /// When it was sent.
    pub timestamp: Timestamp,
    /// The accounts the text mentions by name.
    #[serde(default)]
    pub mentions: Vec<User>,
    /// Whether it mentions everyone.
    #[serde(default)]
    pub mention_everyone: bool,
    /// What kind of message it is, by Discord's number: 0 is an ordinary one,
    /// the others are replies, commands and the notes the system writes (a
    /// pin, someone joining).
    #[serde(default, rename = "type")]
    pub kind: u8,
    /// When it was last edited, if it was.
    #[serde(default, rename = "edited_timestamp")]
    pub edited: Option<Timestamp>,
    /// The files attached to it. At most [`MAX_SHOWN`] are kept.
    #[serde(default, deserialize_with = "bounded")]
    pub attachments: Vec<Attachment>,
    /// The cards Discord made from links in it. At most [`MAX_SHOWN`] are kept.
    #[serde(default, deserialize_with = "bounded")]
    pub embeds: Vec<Embed>,
    /// The message it replies to, if it is a reply and Discord says which. A
    /// reply to a message that is gone (kind 19 without this) has none.
    #[serde(default, rename = "referenced_message", deserialize_with = "reply_to")]
    pub reply: Option<Reply>,
    /// The emoji people reacted with, and how many did. At most
    /// [`MAX_REACTIONS`] are kept.
    #[serde(default, deserialize_with = "reaction_list")]
    pub reactions: Vec<Reaction>,
}

/// The most different reactions one message keeps: Discord allows twenty.
pub const MAX_REACTIONS: usize = 20;

/// An emoji people react with: a Unicode one has only a name (the emoji
/// itself), a custom one has an id as well.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ReactionEmoji {
    /// The id of a custom emoji.
    #[serde(default, deserialize_with = "loose_id")]
    pub id: Option<Snowflake>,
    /// Its name: the character of a Unicode emoji, the short name of a custom
    /// one (which Discord leaves out when the emoji was deleted).
    #[serde(default, deserialize_with = "short_text")]
    pub name: Option<String>,
}

impl ReactionEmoji {
    /// Whether it is something to show: it has an id or a name that is not
    /// empty.
    #[must_use]
    pub fn is_shown(&self) -> bool {
        self.id.is_some() || self.name.as_deref().is_some_and(|name| !name.is_empty())
    }

    /// Whether `other` is the same emoji: a custom one by its id, a Unicode one
    /// by its name.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        match (self.id, other.id) {
            (Some(mine), Some(theirs)) => mine == theirs,
            (None, None) => self.name == other.name,
            _ => false,
        }
    }

    /// What to write for it: a Unicode emoji as itself, a custom one as
    /// `:name:`.
    #[must_use]
    pub fn label(&self) -> String {
        let name = self.name.as_deref().filter(|name| !name.is_empty());
        match (self.id, name) {
            (None, Some(name)) => name.to_owned(),
            (Some(_), Some(name)) => format!(":{name}:"),
            _ => ":emoji:".to_owned(),
        }
    }
}

/// One emoji on a message, with how many people reacted with it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Reaction {
    /// The emoji.
    pub emoji: ReactionEmoji,
    /// How many people did.
    #[serde(default, deserialize_with = "loose_count")]
    pub count: u32,
    /// Whether the signed-in account is one of them.
    #[serde(default, deserialize_with = "loose_flag")]
    pub me: bool,
}

/// An id, if it is a text that is one: anything else is none.
fn loose_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Snowflake>, D::Error> {
    Ok(match Option::<Loose>::deserialize(deserializer)? {
        Some(Loose::Text(text)) => text.parse().ok(),
        _ => None,
    })
}

/// A count, if it is a number: at most `u32::MAX`, and 0 for anything else.
fn loose_count<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Number {
        Value(u64),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Option::<Number>::deserialize(deserializer)? {
        Some(Number::Value(value)) => u32::try_from(value).unwrap_or(u32::MAX),
        _ => 0,
    })
}

/// A flag, if it is one: false for anything else.
fn loose_flag<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flag {
        Value(bool),
        Other(serde::de::IgnoredAny),
    }
    Ok(matches!(
        Option::<Flag>::deserialize(deserializer)?,
        Some(Flag::Value(true))
    ))
}

/// The first [`MAX_REACTIONS`] reactions that have an emoji to show and at least
/// one person; anything that is not one is skipped.
fn reaction_list<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Reaction>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Item {
        Reaction(Reaction),
        Other(serde::de::IgnoredAny),
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Items {
        List(Vec<Item>),
        Other(serde::de::IgnoredAny),
    }
    let items = match Option::<Items>::deserialize(deserializer)? {
        Some(Items::List(items)) => items,
        _ => Vec::new(),
    };
    Ok(items
        .into_iter()
        .filter_map(|item| match item {
            Item::Reaction(reaction) if reaction.emoji.is_shown() && reaction.count > 0 => {
                Some(reaction)
            }
            _ => None,
        })
        .take(MAX_REACTIONS)
        .collect())
}

/// The message another one replies to: only what a line above the reply needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// Who wrote it.
    pub author: User,
    /// What it said, at most 200 characters. May be empty.
    pub content: String,
    /// Whether it had files attached.
    pub has_files: bool,
}

/// The message a reply points to, if Discord sent it and it can be read. Its own
/// reply and anything else in it are not read, so that a chain of replies is
/// not followed.
fn reply_to<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Reply>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Files {
        List(Vec<serde::de::IgnoredAny>),
        Other(serde::de::IgnoredAny),
    }
    #[derive(Deserialize)]
    struct Raw {
        author: User,
        #[serde(default, deserialize_with = "short_text")]
        content: Option<String>,
        #[serde(default)]
        attachments: Option<Files>,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Quoted {
        Message(Raw),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Option::<Quoted>::deserialize(deserializer)? {
        Some(Quoted::Message(raw)) => Some(Reply {
            author: raw.author,
            content: raw.content.unwrap_or_default(),
            has_files: matches!(raw.attachments, Some(Files::List(files)) if !files.is_empty()),
        }),
        _ => None,
    })
}

/// The most attachments and embeds of one message that are kept: Discord allows
/// ten of each.
pub const MAX_SHOWN: usize = 10;

/// How long a file name or the title of a card is kept at most.
const MAX_LABEL_CHARS: usize = 200;

/// A channel in a list that may hold things that are not understood.
#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeChannel {
    Channel(Box<Channel>),
    Other(serde::de::IgnoredAny),
}

/// What `thread_metadata` may be: only whether the thread is archived is read.
#[derive(Deserialize)]
#[serde(untagged)]
enum ThreadMetadata {
    Fields {
        #[serde(default, deserialize_with = "loose_flag")]
        archived: bool,
    },
    Other(serde::de::IgnoredAny),
}

/// Whether a thread's metadata says it is archived. A metadata that is not
/// understood says no.
fn archived_flag<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(matches!(
        Option::<ThreadMetadata>::deserialize(deserializer)?,
        Some(ThreadMetadata::Fields { archived: true })
    ))
}

/// The active threads of a list: the ones that are understood and are threads
/// and not archived, newest first, at most [`MAX_THREADS`]. One that is odd
/// does not lose the server.
pub(crate) fn thread_list<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Channel>, D::Error> {
    let mut threads: Vec<Channel> = Vec::<MaybeChannel>::deserialize(deserializer)?
        .into_iter()
        .filter_map(|maybe| match maybe {
            MaybeChannel::Channel(channel) => Some(*channel),
            MaybeChannel::Other(_) => None,
        })
        .filter(|channel| channel.kind == ChannelKind::Thread && !channel.archived)
        .collect();
    threads.sort_by_key(|thread| std::cmp::Reverse(thread.id));
    threads.truncate(MAX_THREADS);
    Ok(threads)
}

/// Keeps the first [`MAX_SHOWN`] of a list, so that a message cannot carry an
/// arbitrary number of them into memory.
fn bounded<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    let mut all = Vec::<T>::deserialize(deserializer)?;
    all.truncate(MAX_SHOWN);
    Ok(all)
}

/// Cuts a name from the network to a showable length.
fn short<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let text = String::deserialize(deserializer)?;
    Ok(text.chars().take(MAX_LABEL_CHARS).collect())
}

/// What Discord may send in place of a text: anything else is read as nothing,
/// so that one odd field does not lose the whole message.
#[derive(Deserialize)]
#[serde(untagged)]
enum Loose {
    Text(String),
    Other(serde::de::IgnoredAny),
}

/// The address of a file, if it is a text that [`ImageUrl::parse`] takes:
/// anything else is no address.
fn image_address<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ImageUrl>, D::Error> {
    Ok(match Option::<Loose>::deserialize(deserializer)? {
        Some(Loose::Text(text)) => ImageUrl::parse(&text).ok(),
        _ => None,
    })
}

/// A text cut to a showable length, if it is one.
fn short_text<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Loose>::deserialize(deserializer)? {
        Some(Loose::Text(text)) => Some(text.chars().take(MAX_LABEL_CHARS).collect()),
        _ => None,
    })
}

/// A file attached to a message. Only what the window shows is read: a file is
/// fetched only if it is a picture (see [`Attachment::picture`]).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Attachment {
    /// The file's name.
    #[serde(deserialize_with = "short")]
    pub filename: String,
    /// Its size in bytes.
    #[serde(default)]
    pub size: u64,
    /// Where it is, if that is on Discord's content network. Any other address
    /// is dropped here, so that nothing else is ever fetched.
    #[serde(default, deserialize_with = "image_address")]
    pub url: Option<ImageUrl>,
    /// What Discord says the file is, such as `image/png`.
    #[serde(default, deserialize_with = "short_text")]
    pub content_type: Option<String>,
}

impl Attachment {
    /// The address of the file if it is a picture Lumina can show: a PNG, a
    /// JPEG, a WebP or a GIF (its first picture), by its type or, if Discord
    /// gave none, its name.
    #[must_use]
    pub fn picture(&self) -> Option<&ImageUrl> {
        let url = self.url.as_ref()?;
        let shown = match self.content_type.as_deref() {
            Some(kind) => {
                let kind = kind.split(';').next().unwrap_or_default().trim();
                ["image/png", "image/jpeg", "image/webp", "image/gif"]
                    .iter()
                    .any(|known| kind.eq_ignore_ascii_case(known))
            }
            None => self
                .filename
                .rsplit_once('.')
                .is_some_and(|(_, extension)| {
                    ["png", "jpg", "jpeg", "webp", "gif"]
                        .iter()
                        .any(|known| extension.eq_ignore_ascii_case(known))
                }),
        };
        shown.then_some(url)
    }
}

/// A card Discord made from a link (or that an application sent). Only what the
/// window shows is read, and every part of it is bounded: a part of the wrong
/// type is no part, so that one odd field does not lose the whole message.
/// Its pictures are read only as addresses on Discord's content network (the
/// card's own picture is proxied there), and any other is dropped.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Embed {
    /// Its title, if it has one.
    #[serde(default, deserialize_with = "short_text")]
    pub title: Option<String>,
    /// The address it is about, if it has one and it is not longer than
    /// [`MAX_LINK_CHARS`]. An address is never cut: a cut one leads elsewhere.
    #[serde(default, deserialize_with = "link_text")]
    pub url: Option<String>,
    /// What it says: at most [`MAX_CARD_CHARS`] characters, cut with `…`.
    #[serde(default, deserialize_with = "card_text")]
    pub description: Option<String>,
    /// The name of the site or application it comes from.
    #[serde(default, deserialize_with = "provider_name")]
    pub provider: Option<String>,
    /// The name of whoever made it.
    #[serde(default, deserialize_with = "author_name")]
    pub author: Option<String>,
    /// The small print at its foot.
    #[serde(default, deserialize_with = "footer_text")]
    pub footer: Option<String>,
    /// The colour of its edge, as `0xRRGGBB`.
    #[serde(default, deserialize_with = "card_color")]
    pub color: Option<u32>,
    /// Its fields, the first [`MAX_FIELDS`] that have something in them.
    #[serde(default, deserialize_with = "card_fields")]
    pub fields: Vec<EmbedField>,
    /// A small picture beside its words, if it has one on the content network.
    #[serde(default, deserialize_with = "card_picture")]
    pub thumbnail: Option<ImageUrl>,
    /// A large picture under its words, if it has one on the content network.
    #[serde(default, deserialize_with = "card_picture")]
    pub image: Option<ImageUrl>,
}

/// A titled piece of text in a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedField {
    /// What it is called. May be empty if the value is not.
    pub name: String,
    /// What it says: at most [`MAX_FIELD_CHARS`] characters, cut with `…`.
    pub value: String,
}

/// The most characters of the description of a card that are kept.
pub const MAX_CARD_CHARS: usize = 1000;

/// The most characters of the value of a field that are kept.
pub const MAX_FIELD_CHARS: usize = 300;

/// The most fields of a card that are kept.
pub const MAX_FIELDS: usize = 8;

/// The longest address of a card that is kept.
pub const MAX_LINK_CHARS: usize = 2000;

/// The highest colour: `0xFFFFFF`.
const MAX_COLOR: u64 = 0x00FF_FFFF;

/// `text` if it has at most `max` characters, else its first `max - 1` and `…`.
fn cut(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let mut kept: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        kept.pop();
        kept.push('\u{2026}');
    }
    kept
}

/// A text of at most [`MAX_CARD_CHARS`] characters, if it is one.
fn card_text<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Loose>::deserialize(deserializer)? {
        Some(Loose::Text(text)) => Some(cut(&text, MAX_CARD_CHARS)),
        _ => None,
    })
}

/// An address that is not longer than [`MAX_LINK_CHARS`], if it is one.
fn link_text<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Loose>::deserialize(deserializer)? {
        Some(Loose::Text(text)) if text.len() <= MAX_LINK_CHARS => Some(text),
        _ => None,
    })
}

/// A colour, if it is a number in range.
fn card_color<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Number {
        Value(u64),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Option::<Number>::deserialize(deserializer)? {
        Some(Number::Value(value)) if value <= MAX_COLOR => u32::try_from(value).ok(),
        _ => None,
    })
}

/// What Discord nests a name or a text in: `{"name": "..."}` or
/// `{"text": "..."}`. Anything else is nothing.
#[derive(Deserialize)]
#[serde(untagged)]
enum Named {
    Object(Name),
    Other(serde::de::IgnoredAny),
}

/// The parts of such an object that are read.
#[derive(Deserialize)]
struct Name {
    #[serde(default, deserialize_with = "short_text")]
    name: Option<String>,
    #[serde(default, deserialize_with = "short_text")]
    text: Option<String>,
}

/// The `name` of an object, or nothing.
fn nested_name<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Named>::deserialize(deserializer)? {
        Some(Named::Object(object)) => object.name,
        _ => None,
    })
}

/// The name of the provider of a card.
fn provider_name<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    nested_name(deserializer)
}

/// The name of the author of a card.
fn author_name<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    nested_name(deserializer)
}

/// The text of the footer of a card.
fn footer_text<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Named>::deserialize(deserializer)? {
        Some(Named::Object(object)) => object.text,
        _ => None,
    })
}

/// The first [`MAX_FIELDS`] fields that have a name or a value; anything that is
/// not a field is skipped.
fn card_fields<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<EmbedField>, D::Error> {
    #[derive(Deserialize)]
    struct Raw {
        #[serde(default, deserialize_with = "short_text")]
        name: Option<String>,
        #[serde(default, deserialize_with = "field_value")]
        value: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Item {
        Field(Raw),
        Other(serde::de::IgnoredAny),
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Items {
        List(Vec<Item>),
        Other(serde::de::IgnoredAny),
    }
    let items = match Option::<Items>::deserialize(deserializer)? {
        Some(Items::List(items)) => items,
        _ => Vec::new(),
    };
    Ok(items
        .into_iter()
        .filter_map(|item| match item {
            Item::Field(raw) => {
                let (name, value) = (raw.name.unwrap_or_default(), raw.value.unwrap_or_default());
                (!name.is_empty() || !value.is_empty()).then_some(EmbedField { name, value })
            }
            Item::Other(_) => None,
        })
        .take(MAX_FIELDS)
        .collect())
}

/// The address of a card's picture: the one Discord proxies it through if it
/// gives one, else its own, and only if that is on the content network.
fn card_picture<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ImageUrl>, D::Error> {
    #[derive(Deserialize)]
    struct Source {
        #[serde(default, deserialize_with = "image_address")]
        proxy_url: Option<ImageUrl>,
        #[serde(default, deserialize_with = "image_address")]
        url: Option<ImageUrl>,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Picture {
        Source(Source),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Option::<Picture>::deserialize(deserializer)? {
        Some(Picture::Source(source)) => source.proxy_url.or(source.url),
        _ => None,
    })
}

/// A text of at most [`MAX_FIELD_CHARS`] characters, if it is one.
fn field_value<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Loose>::deserialize(deserializer)? {
        Some(Loose::Text(text)) => Some(cut(&text, MAX_FIELD_CHARS)),
        _ => None,
    })
}

impl Embed {
    /// Whether the card says anything besides where it points: a title, a
    /// description, a provider, an author, a footer or a field. One that does
    /// not (a bare picture or video) has nothing Lumina draws.
    #[must_use]
    pub fn has_text(&self) -> bool {
        let said = |part: &Option<String>| part.as_deref().is_some_and(|text| !text.is_empty());
        said(&self.title)
            || said(&self.description)
            || said(&self.provider)
            || said(&self.author)
            || said(&self.footer)
            || !self.fields.is_empty()
    }

    /// What to call the card: its title, else its address, else nothing.
    #[must_use]
    pub fn label(&self) -> Option<String> {
        self.title
            .as_deref()
            .filter(|title| !title.is_empty())
            .or(self.url.as_deref().filter(|url| !url.is_empty()))
            .map(|label| label.chars().take(MAX_LABEL_CHARS).collect())
    }
}

impl Message {
    /// Whether the message is a note the system wrote (someone joined, a pin)
    /// rather than something a person said. Replies, commands and thread
    /// starters are people's.
    #[must_use]
    pub fn is_system(&self) -> bool {
        !matches!(self.kind, 0 | 19..=21 | 23)
    }

    /// What a system note says of its author, in words, or `None` for a message
    /// that is not a note.
    #[must_use]
    pub fn system_text(&self) -> Option<&'static str> {
        if !self.is_system() {
            return None;
        }
        Some(match self.kind {
            1 => "added someone to the conversation",
            2 => "removed someone from the conversation",
            3 => "started a call",
            4 => "changed the channel name",
            5 => "changed the channel icon",
            6 => "pinned a message to this channel",
            7 => "joined the server",
            8..=11 => "boosted the server",
            _ => "sent a message that Lumina does not show",
        })
    }

    /// Whether the message calls for `user`'s attention: it mentions them by
    /// name, or everyone.
    #[must_use]
    pub fn mentions(&self, user: Snowflake) -> bool {
        self.mention_everyone || self.mentions.iter().any(|mentioned| mentioned.id == user)
    }
}

/// A moment, to the second, in UTC.
///
/// Discord writes times as RFC 3339 text (`2021-03-04T05:06:07.123000+00:00`).
/// Parsing turns that into a number of seconds, so comparing and sorting is
/// plain arithmetic and the fraction of a second is dropped.
///
/// ```
/// use lumina_discord::Timestamp;
///
/// let at: Timestamp = "2021-03-04T05:06:07.123000+00:00".parse().unwrap();
/// assert_eq!(at.unix_seconds(), 1_614_834_367);
/// assert_eq!(at.hour_and_minute(), (5, 6));
/// // A time zone is folded into UTC.
/// let same: Timestamp = "2021-03-04T07:06:07+02:00".parse().unwrap();
/// assert_eq!(same, at);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct Timestamp(i64);

/// Why a string is not a [`Timestamp`].
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("not a time in the form 2021-03-04T05:06:07+00:00")]
pub struct TimestampError;

impl Timestamp {
    /// Seconds since 1970-01-01 00:00:00 UTC.
    #[must_use]
    pub fn unix_seconds(self) -> i64 {
        self.0
    }

    /// The same moment from a number of seconds since 1970 in UTC.
    #[must_use]
    pub fn from_unix_seconds(seconds: i64) -> Self {
        Self(seconds)
    }

    /// The day this moment falls on in UTC, as days since 1970-01-01.
    #[must_use]
    pub fn day(self) -> i64 {
        self.0.div_euclid(86_400)
    }

    /// The day of the week in UTC, counted from Monday as 0 to Sunday as 6.
    ///
    /// ```
    /// use lumina_discord::Timestamp;
    ///
    /// // 1970-01-01 was a Thursday.
    /// assert_eq!(Timestamp::from_unix_seconds(0).weekday(), 3);
    /// ```
    #[must_use]
    pub fn weekday(self) -> u8 {
        // 1970-01-01 was a Thursday, which is 3 counting from Monday.
        u8::try_from((self.day() + 3).rem_euclid(7)).unwrap_or(0)
    }

    /// The year, month (1 to 12) and day of the month (1 to 31) in UTC.
    ///
    /// ```
    /// use lumina_discord::Timestamp;
    ///
    /// let at: Timestamp = "2021-03-04T05:06:07Z".parse().unwrap();
    /// assert_eq!(at.date(), (2021, 3, 4));
    /// ```
    #[must_use]
    pub fn date(self) -> (i64, u8, u8) {
        let (year, month, day) = civil_from_days(self.day());
        // A month and a day always fit in a `u8`.
        (
            year,
            u8::try_from(month).unwrap_or(1),
            u8::try_from(day).unwrap_or(1),
        )
    }

    /// The hour (0 to 23) and minute (0 to 59) of the day in UTC.
    #[must_use]
    pub fn hour_and_minute(self) -> (u8, u8) {
        let seconds_of_day = self.0.rem_euclid(86_400);
        // Both are under 24 and 60, which a `u8` holds.
        (
            u8::try_from(seconds_of_day / 3600).unwrap_or(0),
            u8::try_from(seconds_of_day % 3600 / 60).unwrap_or(0),
        )
    }
}

/// The number of days from 1970-01-01 to a date of the proleptic Gregorian
/// calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date of a number of days since 1970-01-01: the inverse of
/// [`days_from_civil`].
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Reads exactly `count` ASCII digits from the front of `bytes`.
fn digits(bytes: &mut &[u8], count: usize) -> Result<i64, TimestampError> {
    if bytes.len() < count || !bytes[..count].iter().all(u8::is_ascii_digit) {
        return Err(TimestampError);
    }
    let (head, rest) = bytes.split_at(count);
    *bytes = rest;
    Ok(head
        .iter()
        .fold(0, |number, digit| number * 10 + i64::from(digit - b'0')))
}

fn expect(bytes: &mut &[u8], byte: u8) -> Result<(), TimestampError> {
    match bytes.split_first() {
        Some((first, rest)) if *first == byte => {
            *bytes = rest;
            Ok(())
        }
        _ => Err(TimestampError),
    }
}

impl FromStr for Timestamp {
    type Err = TimestampError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bytes = &mut text.as_bytes();
        let year = digits(bytes, 4)?;
        expect(bytes, b'-')?;
        let month = digits(bytes, 2)?;
        expect(bytes, b'-')?;
        let day = digits(bytes, 2)?;
        expect(bytes, b'T')?;
        let hour = digits(bytes, 2)?;
        expect(bytes, b':')?;
        let minute = digits(bytes, 2)?;
        expect(bytes, b':')?;
        let second = digits(bytes, 2)?;
        if bytes.first() == Some(&b'.') {
            *bytes = &bytes[1..];
            let fraction = bytes
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            if fraction == 0 {
                return Err(TimestampError);
            }
            *bytes = &bytes[fraction..];
        }
        let offset = match bytes.first() {
            Some(b'Z') => {
                *bytes = &bytes[1..];
                0
            }
            Some(sign @ (b'+' | b'-')) => {
                let sign = if *sign == b'+' { 1 } else { -1 };
                *bytes = &bytes[1..];
                let hours = digits(bytes, 2)?;
                expect(bytes, b':')?;
                let minutes = digits(bytes, 2)?;
                if hours > 23 || minutes > 59 {
                    return Err(TimestampError);
                }
                sign * (hours * 3600 + minutes * 60)
            }
            _ => return Err(TimestampError),
        };
        if !bytes.is_empty()
            || year == 0
            || !(1..=12).contains(&month)
            || !(1..=days_in_month(year, month)).contains(&day)
            || hour > 23
            || minute > 59
            || second > 59
        {
            return Err(TimestampError);
        }
        let seconds =
            days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
        Ok(Self(seconds - offset))
    }
}

impl TryFrom<String> for Timestamp {
    type Error = TimestampError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(json: &str) -> Channel {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_direct_message_is_listed_under_the_person_and_a_group_under_its_name_or_people() {
        let person = channel(
            r#"{"id":"5","type":1,"last_message_id":"900","recipients":[
                {"id":"2","username":"mira","global_name":"Mira"}]}"#,
        );
        assert!(person.is_direct());
        assert_eq!(person.display_name(), "Mira");
        assert_eq!(person.last_message_id.map(Snowflake::get), Some(900));

        let named = channel(
            r#"{"id":"6","type":3,"name":"Game night","recipients":[
                {"id":"2","username":"a"},{"id":"3","username":"b"}]}"#,
        );
        assert_eq!(named.display_name(), "Game night");

        let unnamed = channel(
            r#"{"id":"7","type":3,"name":null,"recipients":[
                {"id":"2","username":"a"},{"id":"3","username":"b","global_name":"Bo"}]}"#,
        );
        assert_eq!(unnamed.display_name(), "a, Bo");

        let empty = channel(r#"{"id":"8","type":3,"name":"","recipients":[]}"#);
        assert_eq!(empty.display_name(), "Unnamed conversation");
    }

    #[test]
    fn a_channel_of_a_server_is_not_direct() {
        let text = channel(r#"{"id":"5","type":0,"name":"general"}"#);
        assert!(!text.is_direct());
        assert_eq!(text.display_name(), "general");
        assert_eq!(text.recipients, Vec::new());
        assert_eq!(text.last_message_id, None);
        assert!(!channel(r#"{"id":"5","type":2,"name":"Voice"}"#).is_direct());
    }

    fn at(text: &str) -> i64 {
        text.parse::<Timestamp>()
            .unwrap_or_else(|_| panic!("{text}"))
            .unix_seconds()
    }

    #[test]
    fn known_moments_come_out_right() {
        assert_eq!(at("1970-01-01T00:00:00Z"), 0);
        assert_eq!(at("1970-01-01T00:00:01+00:00"), 1);
        assert_eq!(at("2000-02-29T12:00:00Z"), 951_825_600);
        assert_eq!(at("2021-03-04T05:06:07.123000+00:00"), 1_614_834_367);
        assert_eq!(at("2015-05-13T00:00:00Z"), 1_431_475_200); // around Discord's start
        assert_eq!(at("2038-01-19T03:14:08Z"), 2_147_483_648); // past 32 bits
        assert_eq!(at("1969-12-31T23:59:59Z"), -1);
    }

    #[test]
    fn a_zone_is_folded_into_utc() {
        assert_eq!(at("2021-03-04T07:06:07+02:00"), at("2021-03-04T05:06:07Z"));
        assert_eq!(at("2021-03-03T22:36:07-06:30"), at("2021-03-04T05:06:07Z"));
    }

    #[test]
    fn the_fraction_of_a_second_is_dropped_whatever_its_length() {
        for text in [
            "2021-03-04T05:06:07.1Z",
            "2021-03-04T05:06:07.999999999Z",
            "2021-03-04T05:06:07.000000Z",
        ] {
            assert_eq!(at(text), 1_614_834_367, "{text}");
        }
    }

    #[test]
    fn leap_days_exist_in_leap_years_only() {
        assert!("2024-02-29T00:00:00Z".parse::<Timestamp>().is_ok());
        assert!("2000-02-29T00:00:00Z".parse::<Timestamp>().is_ok());
        assert!("2023-02-29T00:00:00Z".parse::<Timestamp>().is_err());
        assert!("1900-02-29T00:00:00Z".parse::<Timestamp>().is_err());
        assert_eq!(
            at("2024-03-01T00:00:00Z") - at("2024-02-28T00:00:00Z"),
            2 * 86_400
        );
    }

    #[test]
    fn months_have_the_right_number_of_days() {
        for (month, days) in [
            (1, 31),
            (3, 31),
            (4, 30),
            (6, 30),
            (9, 30),
            (11, 30),
            (12, 31),
        ] {
            assert!(
                format!("2023-{month:02}-{days:02}T00:00:00Z")
                    .parse::<Timestamp>()
                    .is_ok(),
                "{month}"
            );
            assert!(
                format!("2023-{month:02}-{:02}T00:00:00Z", days + 1)
                    .parse::<Timestamp>()
                    .is_err(),
                "{month}"
            );
        }
    }

    #[test]
    fn text_that_is_not_a_time_is_refused() {
        for text in [
            "",
            "2021-03-04",
            "2021-03-04T05:06:07",
            "2021-03-04 05:06:07Z",
            "2021-03-04t05:06:07Z",
            "2021-3-4T05:06:07Z",
            "2021-03-04T05:06:07.Z",
            "2021-03-04T05:06:07+0200",
            "2021-03-04T05:06:07+2:00",
            "2021-03-04T05:06:07+24:00",
            "2021-03-04T05:06:07+02:60",
            "2021-03-04T05:06:07ZZ",
            "2021-03-04T05:06:07Z ",
            "2021-13-04T05:06:07Z",
            "2021-00-04T05:06:07Z",
            "2021-03-00T05:06:07Z",
            "2021-03-32T05:06:07Z",
            "2021-03-04T24:06:07Z",
            "2021-03-04T05:60:07Z",
            "2021-03-04T05:06:60Z",
            "0000-03-04T05:06:07Z",
            "+021-03-04T05:06:07Z",
            "２０２１-03-04T05:06:07Z",
            "2021-03-04T05:06:07\u{0}Z",
        ] {
            assert_eq!(text.parse::<Timestamp>(), Err(TimestampError), "{text:?}");
        }
    }

    #[test]
    fn the_hour_and_minute_are_in_utc_even_before_1970() {
        assert_eq!(
            Timestamp::from_unix_seconds(1_614_834_367).hour_and_minute(),
            (5, 6)
        );
        assert_eq!(Timestamp::from_unix_seconds(-1).hour_and_minute(), (23, 59));
        assert_eq!(Timestamp::from_unix_seconds(0).hour_and_minute(), (0, 0));
    }

    #[test]
    fn the_date_and_the_weekday_come_out_right() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        assert_eq!(at("1970-01-01T00:00:00Z").date(), (1970, 1, 1));
        assert_eq!(at("1969-12-31T23:59:59Z").date(), (1969, 12, 31));
        assert_eq!(at("2000-02-29T12:00:00Z").date(), (2000, 2, 29));
        assert_eq!(at("2000-03-01T00:00:00Z").date(), (2000, 3, 1));
        assert_eq!(at("2024-12-31T23:59:59Z").date(), (2024, 12, 31));
        assert_eq!(at("2026-12-06T10:00:00Z").date(), (2026, 12, 6));
        // 2026-12-06 is a Sunday; 2000-01-01 a Saturday; 1970-01-01 a Thursday.
        assert_eq!(at("2026-12-06T10:00:00Z").weekday(), 6);
        assert_eq!(at("2000-01-01T00:00:00Z").weekday(), 5);
        assert_eq!(at("1970-01-01T00:00:00Z").weekday(), 3);
        assert_eq!(at("1969-12-31T00:00:00Z").weekday(), 2);
        assert_eq!(at("2021-03-04T05:06:07Z").day(), 18_690);
    }

    #[test]
    fn every_day_for_a_few_centuries_converts_back_to_itself() {
        let mut expected_weekday = 3_u8; // 1970-01-01
        for day in 0..(366 * 100) {
            let at = Timestamp::from_unix_seconds(day * 86_400 + 12 * 3600);
            let (year, month, date) = at.date();
            let text = format!("{year:04}-{month:02}-{date:02}T12:00:00Z");
            assert_eq!(text.parse::<Timestamp>().unwrap(), at, "{text}");
            assert_eq!(at.weekday(), expected_weekday, "{text}");
            expected_weekday = (expected_weekday + 1) % 7;
        }
    }

    #[test]
    fn times_sort_in_time_order() {
        assert!(at("2021-03-04T05:06:07Z") < at("2021-03-04T05:06:08Z"));
        assert!(at("2020-12-31T23:59:59Z") < at("2021-01-01T00:00:00Z"));
    }

    fn user(json: &str) -> User {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_user_shows_the_display_name_when_there_is_one() {
        let plain = user(r#"{"id":"1","username":"ana"}"#);
        assert_eq!(plain.display_name(), "ana");
        assert!(!plain.bot);
        let named = user(r#"{"id":"1","username":"ana","global_name":"Ana M."}"#);
        assert_eq!(named.display_name(), "Ana M.");
        let blank = user(r#"{"id":"1","username":"ana","global_name":""}"#);
        assert_eq!(blank.display_name(), "ana");
        let null = user(r#"{"id":"1","username":"ana","global_name":null,"avatar":null}"#);
        assert_eq!(null.display_name(), "ana");
    }

    #[test]
    fn a_user_needs_an_id_and_a_name() {
        assert!(serde_json::from_str::<User>(r#"{"username":"ana"}"#).is_err());
        assert!(serde_json::from_str::<User>(r#"{"id":"1"}"#).is_err());
        assert!(serde_json::from_str::<User>(r#"{"id":1,"username":"ana"}"#).is_err());
    }

    #[test]
    fn channel_kinds_follow_discords_numbers() {
        let kinds: Vec<ChannelKind> = [0_u8, 1, 2, 3, 4, 5, 10, 11, 12, 13, 15, 16, 99]
            .into_iter()
            .map(ChannelKind::from)
            .collect();
        assert_eq!(
            kinds,
            [
                ChannelKind::Text,
                ChannelKind::DirectMessage,
                ChannelKind::Voice,
                ChannelKind::GroupDirectMessage,
                ChannelKind::Category,
                ChannelKind::Announcement,
                ChannelKind::Thread,
                ChannelKind::Thread,
                ChannelKind::Thread,
                ChannelKind::Stage,
                ChannelKind::Forum,
                ChannelKind::Forum,
                ChannelKind::Other(99),
            ]
        );
    }

    #[test]
    fn only_some_channels_are_lists_of_messages() {
        let readable: Vec<bool> = [0_u8, 1, 2, 3, 4, 5, 11, 13, 15, 99]
            .into_iter()
            .map(|number| ChannelKind::from(number).has_messages())
            .collect();
        assert_eq!(
            readable,
            [
                true, true, false, true, false, true, true, false, false, false
            ]
        );
    }

    #[test]
    fn a_guild_with_channels_is_read_and_unknown_fields_are_ignored() {
        let guild: Guild = serde_json::from_str(
            r#"{"id":"10","name":"Workshop","icon":"abc","unknown":[1,2,3],
                "members":[{"user":{}}],
                "channels":[
                  {"id":"11","type":4,"name":"Info","position":0},
                  {"id":"12","type":0,"name":"general","parent_id":"11","position":2,"topic":"x"},
                  {"id":"13","type":2,"name":"Voice","parent_id":null}
                ]}"#,
        )
        .unwrap();
        assert_eq!(guild.name, "Workshop");
        assert_eq!(guild.icon.as_deref(), Some("abc"));
        assert_eq!(guild.channels.len(), 3);
        assert_eq!(guild.channels[1].kind, ChannelKind::Text);
        assert_eq!(guild.channels[1].parent_id.map(Snowflake::get), Some(11));
        assert_eq!(guild.channels[1].position, 2);
        assert_eq!(guild.channels[2].parent_id, None);
        assert_eq!(guild.channels[2].position, 0);
    }

    fn names(guild: &Guild) -> Vec<&str> {
        guild
            .ordered_channels()
            .into_iter()
            .map(|channel| channel.name.as_deref().unwrap_or("?"))
            .collect()
    }

    fn guild_of(channels: &str) -> Guild {
        serde_json::from_str(&format!(
            r#"{{"id":"1","name":"G","channels":[{channels}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn channels_are_listed_like_the_discord_client_does() {
        let guild = guild_of(
            r#"{"id":"20","type":4,"name":"Voice Rooms","position":1},
               {"id":"21","type":2,"name":"lounge","parent_id":"20","position":0},
               {"id":"22","type":0,"name":"chat","parent_id":"20","position":5},
               {"id":"10","type":4,"name":"Info","position":0},
               {"id":"11","type":0,"name":"rules","parent_id":"10","position":1},
               {"id":"12","type":0,"name":"news","parent_id":"10","position":0},
               {"id":"30","type":2,"name":"afk","position":0},
               {"id":"31","type":0,"name":"welcome","position":3},
               {"id":"32","type":0,"name":"first","position":1},
               {"id":"33","type":13,"name":"stage","position":0}"#,
        );
        assert_eq!(
            names(&guild),
            [
                // Outside any category: text, then voice, by position.
                "first",
                "welcome",
                "afk",
                "stage",
                // Categories by position, their channels under them.
                "Info",
                "news",
                "rules",
                "Voice Rooms",
                "chat",
                "lounge",
            ]
        );
    }

    #[test]
    fn equal_positions_fall_back_to_the_id() {
        let guild = guild_of(
            r#"{"id":"9","type":0,"name":"nine","position":1},
               {"id":"8","type":0,"name":"eight","position":1}"#,
        );
        assert_eq!(names(&guild), ["eight", "nine"]);
    }

    #[test]
    fn a_channel_whose_category_is_missing_is_listed_outside_any() {
        let guild = guild_of(
            r#"{"id":"2","type":0,"name":"lost","parent_id":"999","position":0},
               {"id":"3","type":0,"name":"home","position":1}"#,
        );
        assert_eq!(names(&guild), ["lost", "home"]);
    }

    #[test]
    fn every_channel_is_listed_exactly_once() {
        let guild = guild_of(
            r#"{"id":"1","type":4,"position":0},{"id":"2","type":0,"parent_id":"1"},
               {"id":"3","type":0},{"id":"4","type":4},{"id":"5","type":15,"parent_id":"4"},
               {"id":"6","type":2,"parent_id":"7"}"#,
        );
        let mut listed: Vec<u64> = guild
            .ordered_channels()
            .iter()
            .map(|c| c.id.get())
            .collect();
        listed.sort_unstable();
        assert_eq!(listed, [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn a_guild_without_channels_lists_none() {
        assert_eq!(guild_of("").ordered_channels().len(), 0);
    }

    #[test]
    fn a_guild_without_channels_is_fine_and_one_without_a_name_is_not() {
        let guild: Guild = serde_json::from_str(r#"{"id":"10","name":"Empty"}"#).unwrap();
        assert_eq!(guild.channels.len(), 0);
        assert!(serde_json::from_str::<Guild>(r#"{"id":"10"}"#).is_err());
    }

    const MESSAGE: &str = r#"{
        "id":"100","channel_id":"12","guild_id":"10","type":0,
        "author":{"id":"2","username":"bo","global_name":"Bo"},
        "content":"hello <@3>","timestamp":"2021-03-04T05:06:07.123000+00:00",
        "edited_timestamp":null,"tts":false,"mention_everyone":false,
        "mentions":[{"id":"3","username":"cy"}],"attachments":[],"embeds":[]
    }"#;

    #[test]
    fn a_message_is_read() {
        let message: Message = serde_json::from_str(MESSAGE).unwrap();
        assert_eq!(message.id.get(), 100);
        assert_eq!(message.channel_id.get(), 12);
        assert_eq!(message.guild_id.map(Snowflake::get), Some(10));
        assert_eq!(message.author.display_name(), "Bo");
        assert_eq!(message.content, "hello <@3>");
        assert_eq!(message.timestamp.unix_seconds(), 1_614_834_367);
    }

    #[test]
    fn a_message_without_text_has_empty_content() {
        let text = MESSAGE.replace(r#""content":"hello <@3>","#, "");
        let message: Message = serde_json::from_str(&text).unwrap();
        assert_eq!(message.content, "");
    }

    #[test]
    fn a_message_names_who_it_mentions() {
        let message: Message = serde_json::from_str(MESSAGE).unwrap();
        assert!(message.mentions("3".parse().unwrap()));
        assert!(!message.mentions("2".parse().unwrap()));
        let everyone: Message = serde_json::from_str(
            &MESSAGE.replace(r#""mention_everyone":false"#, r#""mention_everyone":true"#),
        )
        .unwrap();
        assert!(everyone.mentions("2".parse().unwrap()));
    }

    #[test]
    fn a_message_with_a_bad_time_or_id_is_refused() {
        for text in [
            MESSAGE.replace("2021-03-04T05:06:07.123000+00:00", "yesterday"),
            MESSAGE.replace(r#""id":"100""#, r#""id":"x""#),
            MESSAGE.replace(r#""channel_id":"12""#, r#""channel_id":12"#),
            MESSAGE.replace(r#""author""#, r#""writer""#),
        ] {
            assert!(serde_json::from_str::<Message>(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn an_ordinary_message_has_no_extras() {
        let message: Message = serde_json::from_str(MESSAGE).unwrap();
        assert_eq!(message.kind, 0);
        assert!(!message.is_system());
        assert_eq!(message.system_text(), None);
        assert_eq!(message.edited, None);
        assert_eq!(message.attachments, Vec::new());
        assert_eq!(message.embeds, Vec::new());
    }

    #[test]
    fn a_message_with_none_of_the_new_fields_is_still_read() {
        // What older tests and fakes send: no type, no edit time, no lists.
        let text = r#"{"id":"1","channel_id":"2","author":{"id":"3","username":"a"},
            "timestamp":"2021-03-04T05:06:07+00:00"}"#;
        let message: Message = serde_json::from_str(text).unwrap();
        assert_eq!(message.kind, 0);
        assert!(!message.is_system());
    }

    #[test]
    fn an_edit_time_is_kept() {
        let text = MESSAGE.replace(
            r#""edited_timestamp":null"#,
            r#""edited_timestamp":"2021-03-04T06:00:00+00:00""#,
        );
        let message: Message = serde_json::from_str(&text).unwrap();
        // 06:00:00 is 53 minutes and 53 seconds after the message's 05:06:07.
        assert_eq!(
            message.edited.map(Timestamp::unix_seconds),
            Some(1_614_834_367 + 53 * 60 + 53)
        );
    }

    #[test]
    fn replies_and_commands_are_people_and_the_rest_are_notes() {
        for (kind, system) in [
            (0, false),
            (19, false),
            (20, false),
            (21, false),
            (1, true),
            (6, true),
            (7, true),
            (8, true),
            (18, true),
            (255, true),
        ] {
            let text = MESSAGE.replace(r#""type":0"#, &format!(r#""type":{kind}"#));
            let message: Message = serde_json::from_str(&text).unwrap();
            assert_eq!(message.is_system(), system, "type {kind}");
            assert_eq!(message.system_text().is_some(), system, "type {kind}");
        }
    }

    #[test]
    fn every_note_says_something() {
        for kind in 1..=255_u8 {
            let text = MESSAGE.replace(r#""type":0"#, &format!(r#""type":{kind}"#));
            let message: Message = serde_json::from_str(&text).unwrap();
            if let Some(words) = message.system_text() {
                assert!(!words.is_empty(), "type {kind}");
                assert_eq!(words, words.trim());
            }
        }
    }

    #[test]
    fn attachments_and_cards_are_read_and_bounded() {
        let many = vec![r#"{"filename":"a.png","size":5}"#; MAX_SHOWN + 5].join(",");
        let cards = vec![r#"{"title":"T","url":"https://x"}"#; MAX_SHOWN + 5].join(",");
        let text = MESSAGE.replace(
            r#""attachments":[],"embeds":[]"#,
            &format!(r#""attachments":[{many}],"embeds":[{cards}]"#),
        );
        let message: Message = serde_json::from_str(&text).unwrap();
        assert_eq!(message.attachments.len(), MAX_SHOWN);
        assert_eq!(message.embeds.len(), MAX_SHOWN);
        assert_eq!(message.attachments[0].filename, "a.png");
        assert_eq!(message.attachments[0].size, 5);
    }

    #[test]
    fn a_long_file_name_is_cut() {
        let name = "x".repeat(MAX_LABEL_CHARS * 3);
        let text = MESSAGE.replace(
            r#""attachments":[]"#,
            &format!(r#""attachments":[{{"filename":"{name}","size":1}}]"#),
        );
        let message: Message = serde_json::from_str(&text).unwrap();
        assert_eq!(
            message.attachments[0].filename.chars().count(),
            MAX_LABEL_CHARS
        );
    }

    fn attachment(json: &str) -> Attachment {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn only_pictures_on_the_content_network_are_pictures() {
        let on = "https://cdn.discordapp.com/attachments/1/2/cat.png?ex=1&hm=ab";
        let picture = |json: String| {
            attachment(&json)
                .picture()
                .map(|url| url.as_str().to_owned())
        };
        // By the type Discord gives.
        for kind in [
            "image/png",
            "image/jpeg",
            "image/webp",
            "image/gif",
            "IMAGE/PNG",
            "image/png; charset=binary",
        ] {
            assert_eq!(
                picture(format!(
                    r#"{{"filename":"cat","url":"{on}","content_type":"{kind}"}}"#
                )),
                Some(on.to_owned()),
                "{kind}"
            );
        }
        for kind in [
            "image/svg+xml",
            "text/html",
            "video/mp4",
            "application/pdf",
            "",
        ] {
            assert_eq!(
                picture(format!(
                    r#"{{"filename":"cat.png","url":"{on}","content_type":"{kind}"}}"#
                )),
                None,
                "{kind}"
            );
        }
        // By its name if there is no type.
        for name in ["cat.png", "CAT.JPG", "a.b.jpeg", "x.webp", "cat.gif"] {
            assert!(
                picture(format!(r#"{{"filename":"{name}","url":"{on}"}}"#)).is_some(),
                "{name}"
            );
        }
        for name in ["cat", "png", "cat.png.exe", ".bin", "cat.svg"] {
            assert!(
                picture(format!(r#"{{"filename":"{name}","url":"{on}"}}"#)).is_none(),
                "{name}"
            );
        }
    }

    #[test]
    fn an_address_that_is_not_on_the_content_network_is_dropped_not_fetched() {
        for url in [
            r#""http://cdn.discordapp.com/a/b.png""#,
            r#""https://evil.test/cat.png""#,
            r#""https://cdn.discordapp.com@evil.test/cat.png""#,
            r#""file:///etc/passwd""#,
            r#""https://cdn.discordapp.com/a b.png""#,
            "42",
            "null",
            r#"["https://cdn.discordapp.com/a.png"]"#,
            r#"{"x":1}"#,
        ] {
            let found = attachment(&format!(
                r#"{{"filename":"cat.png","content_type":"image/png","url":{url}}}"#
            ));
            assert_eq!(found.url, None, "{url}");
            assert_eq!(found.picture(), None, "{url}");
        }
        // No address at all is fine too, and an odd type is no type.
        let bare = attachment(r#"{"filename":"cat.png","content_type":7}"#);
        assert_eq!((bare.url, bare.content_type), (None, None));
    }

    #[test]
    fn an_attachment_needs_a_name() {
        let text = MESSAGE.replace(r#""attachments":[]"#, r#""attachments":[{"size":1}]"#);
        assert!(serde_json::from_str::<Message>(&text).is_err());
    }

    #[test]
    fn a_reply_says_what_it_replies_to() {
        let reply = |json: &str| {
            let text = MESSAGE.replace(r#""type":0"#, r#""type":19"#).replace(
                r#""embeds":[]"#,
                &format!(r#""embeds":[],"referenced_message":{json}"#),
            );
            serde_json::from_str::<Message>(&text).map(|message| message.reply)
        };
        let seen = reply(
            r#"{"id":"9","author":{"id":"5","username":"cy","global_name":"Cy"},
                "content":"original","attachments":[{"filename":"a"}],
                "referenced_message":{"id":"8","author":{"id":"6","username":"x"}}}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(seen.author.display_name(), "Cy");
        assert_eq!(seen.content, "original");
        assert!(seen.has_files);
        let plain = reply(r#"{"author":{"id":"5","username":"cy"},"content":"hi"}"#)
            .unwrap()
            .unwrap();
        assert!(!plain.has_files);
        // A message that is gone, or that cannot be read, is no reply: the
        // message itself is still read.
        for json in [
            "null",
            "1",
            r#""text""#,
            r#"{"content":"no author"}"#,
            r#"{"author":5,"content":"odd author"}"#,
            r#"{"author":{"id":"0","username":"zero id"}}"#,
        ] {
            assert_eq!(reply(json).unwrap(), None, "{json}");
        }
        let long = format!(
            r#"{{"author":{{"id":"5","username":"cy"}},"content":"{}","attachments":"odd"}}"#,
            "y".repeat(MAX_LABEL_CHARS * 3)
        );
        let cut = reply(&long).unwrap().unwrap();
        assert_eq!(cut.content.chars().count(), MAX_LABEL_CHARS);
        assert!(!cut.has_files);
    }

    #[test]
    fn reactions_are_read_and_bounded() {
        let with = |json: &str| {
            let text = MESSAGE.replace(
                r#""embeds":[]"#,
                &format!(r#""embeds":[],"reactions":{json}"#),
            );
            serde_json::from_str::<Message>(&text).unwrap().reactions
        };
        let seen = with(
            r#"[{"emoji":{"id":null,"name":"\ud83d\udc4d"},"count":3,"me":true,"count_details":{"burst":0}},
                {"emoji":{"id":"77","name":"party"},"count":12,"me":false},
                {"emoji":{"id":"78","name":null},"count":1}]"#,
        );
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].emoji.label(), "\u{1f44d}");
        assert_eq!((seen[0].count, seen[0].me), (3, true));
        assert_eq!(seen[1].emoji.label(), ":party:");
        assert_eq!(seen[1].emoji.id, Snowflake::new(77));
        assert_eq!(
            seen[2].emoji.label(),
            ":emoji:",
            "a deleted emoji has no name"
        );
        assert!(!seen[2].me);
        // Odd things are skipped or read as nothing, and never lose the message.
        assert_eq!(with("null"), []);
        assert_eq!(with(r#""no""#), []);
        assert_eq!(with(r#"[1,"x",null,{},{"emoji":5,"count":1}]"#), []);
        assert_eq!(
            with(r#"[{"emoji":{"name":""},"count":1},{"emoji":{"name":"a"},"count":0}]"#),
            [],
            "an empty emoji and an empty count are nothing to show"
        );
        let odd = with(r#"[{"emoji":{"id":5,"name":"a"},"count":"many","me":"yes"}]"#);
        assert!(odd.is_empty(), "a count that is no number is none: {odd:?}");
        let huge = with(r#"[{"emoji":{"name":"a"},"count":99999999999,"me":1}]"#);
        assert_eq!((huge[0].count, huge[0].me), (u32::MAX, false));
        let many = vec![r#"{"emoji":{"name":"a"},"count":1}"#; MAX_REACTIONS + 9].join(",");
        assert_eq!(with(&format!("[{many}]")).len(), MAX_REACTIONS);
    }

    #[test]
    fn a_message_that_is_not_a_reply_has_none() {
        let message: Message = serde_json::from_str(MESSAGE).unwrap();
        assert_eq!(message.reply, None);
    }

    #[test]
    fn a_card_is_read_part_by_part() {
        let card: Embed = serde_json::from_str(
            r#"{"type":"rich","title":"T","url":"https://x.test/a","description":"D",
                "provider":{"name":"P","url":"https://p.test"},"author":{"name":"A"},
                "footer":{"text":"F","icon_url":"https://i.test/f.png"},"color":16711680,
                "image":{"url":"https://cdn.discordapp.com/a.png"},
                "fields":[{"name":"n1","value":"v1","inline":true},{"name":"n2","value":"v2"}]}"#,
        )
        .unwrap();
        assert_eq!(card.title.as_deref(), Some("T"));
        assert_eq!(card.url.as_deref(), Some("https://x.test/a"));
        assert_eq!(card.description.as_deref(), Some("D"));
        assert_eq!(card.provider.as_deref(), Some("P"));
        assert_eq!(card.author.as_deref(), Some("A"));
        assert_eq!(card.footer.as_deref(), Some("F"));
        assert_eq!(card.color, Some(0x00FF_0000));
        assert_eq!(
            card.fields,
            vec![
                EmbedField {
                    name: "n1".into(),
                    value: "v1".into()
                },
                EmbedField {
                    name: "n2".into(),
                    value: "v2".into()
                }
            ]
        );
        assert!(card.has_text());
    }

    #[test]
    fn a_part_of_the_wrong_type_is_no_part_and_never_loses_the_message() {
        let card: Embed = serde_json::from_str(
            r#"{"title":5,"url":[1],"description":{"a":1},"provider":"P","author":7,
                "footer":{"text":1},"color":"red","fields":[1,"x",null,{"name":4,"value":[]},
                {"name":"ok","value":"fine"},{"value":"only a value"}]}"#,
        )
        .unwrap();
        assert_eq!(card.title, None);
        assert_eq!(card.url, None);
        assert_eq!(card.description, None);
        assert_eq!(card.provider, None);
        assert_eq!(card.author, None);
        assert_eq!(card.footer, None);
        assert_eq!(card.color, None);
        let names: Vec<_> = card.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["ok", ""]);
        // The same inside a whole message.
        let text = MESSAGE.replace(
            r#""embeds":[]"#,
            r#""embeds":[{"title":5,"fields":"no","color":-1,"footer":9},{"title":"T"}]"#,
        );
        let message: Message = serde_json::from_str(&text).unwrap();
        assert_eq!(message.embeds.last().unwrap().title.as_deref(), Some("T"));
        assert!(!message.embeds[0].has_text());
    }

    #[test]
    fn a_card_is_bounded() {
        let long = |n: usize| "é".repeat(n);
        let json = format!(
            r#"{{"title":"{}","description":"{}","footer":{{"text":"{}"}},"fields":[{}],"color":16777216}}"#,
            long(MAX_LABEL_CHARS * 2),
            long(MAX_CARD_CHARS * 5),
            long(MAX_LABEL_CHARS * 2),
            vec![
                format!(r#"{{"name":"n","value":"{}"}}"#, long(MAX_FIELD_CHARS * 3));
                MAX_FIELDS + 4
            ]
            .join(","),
        );
        let card: Embed = serde_json::from_str(&json).unwrap();
        let count = |text: &Option<String>| text.as_deref().map(|t| t.chars().count());
        assert_eq!(count(&card.title), Some(MAX_LABEL_CHARS));
        assert_eq!(count(&card.footer), Some(MAX_LABEL_CHARS));
        let description = card.description.unwrap();
        assert_eq!(description.chars().count(), MAX_CARD_CHARS);
        assert!(description.ends_with('\u{2026}'));
        assert_eq!(card.fields.len(), MAX_FIELDS);
        assert_eq!(card.fields[0].value.chars().count(), MAX_FIELD_CHARS);
        assert_eq!(card.color, None, "a colour out of range is none");
        // What fits is not marked as cut.
        let fits: Embed = serde_json::from_str(&format!(
            r#"{{"description":"{}"}}"#,
            "x".repeat(MAX_CARD_CHARS)
        ))
        .unwrap();
        assert_eq!(fits.description, Some("x".repeat(MAX_CARD_CHARS)));
    }

    #[test]
    fn a_card_keeps_only_pictures_on_the_content_network() {
        let card = |json: &str| serde_json::from_str::<Embed>(json).unwrap();
        let proxied = "https://images-ext-1.discordapp.net/external/k/https/x.test/a.png";
        let both = card(&format!(
            r#"{{"thumbnail":{{"url":"https://x.test/a.png","proxy_url":"{proxied}","width":64}},
                "image":{{"url":"https://cdn.discordapp.com/attachments/1/2/b.png"}}}}"#
        ));
        assert_eq!(both.thumbnail.unwrap().as_str(), proxied);
        assert_eq!(
            both.image.unwrap().as_str(),
            "https://cdn.discordapp.com/attachments/1/2/b.png"
        );
        // The card's own address elsewhere is never fetched, even if it has no
        // proxy; nor is anything that is not an address.
        for json in [
            r#"{"thumbnail":{"url":"https://x.test/a.png"}}"#,
            r#"{"thumbnail":{"url":"https://x.test/a.png","proxy_url":"https://x.test/p.png"}}"#,
            r#"{"thumbnail":{"proxy_url":"http://cdn.discordapp.com/a.png"}}"#,
            r#"{"thumbnail":"https://cdn.discordapp.com/a.png"}"#,
            r#"{"thumbnail":{"url":5,"proxy_url":[]}}"#,
            r#"{"thumbnail":null,"image":3}"#,
        ] {
            let found = card(json);
            assert_eq!((found.thumbnail, found.image), (None, None), "{json}");
        }
        // The one the card does not proxy but that is on the network is kept.
        let own = card(r#"{"image":{"url":"https://media.discordapp.net/a.png","proxy_url":"x"}}"#);
        assert!(own.image.is_some());
    }

    #[test]
    fn an_address_is_never_cut() {
        let at_most = format!("https://x.test/{}", "a".repeat(MAX_LINK_CHARS - 15));
        let too_long = format!("{at_most}a");
        let url = |address: &str| {
            serde_json::from_str::<Embed>(&format!(r#"{{"url":"{address}"}}"#))
                .unwrap()
                .url
        };
        assert_eq!(url(&at_most).as_deref(), Some(at_most.as_str()));
        assert_eq!(url(&too_long), None);
    }

    #[test]
    fn a_card_with_only_an_address_has_no_text() {
        let card: Embed =
            serde_json::from_str(r#"{"type":"image","url":"https://x.test/a.png"}"#).unwrap();
        assert!(!card.has_text());
        assert_eq!(card.label().as_deref(), Some("https://x.test/a.png"));
        assert!(!Embed::default().has_text());
        let blank: Embed =
            serde_json::from_str(r#"{"title":"","description":"","fields":[{"name":""}]}"#)
                .unwrap();
        assert!(!blank.has_text());
    }

    #[test]
    fn a_card_is_called_by_its_title_then_its_address() {
        let card = |json: &str| serde_json::from_str::<Embed>(json).unwrap().label();
        assert_eq!(
            card(r#"{"title":"T","url":"https://x"}"#).as_deref(),
            Some("T")
        );
        assert_eq!(card(r#"{"url":"https://x"}"#).as_deref(), Some("https://x"));
        assert_eq!(
            card(r#"{"title":"","url":"https://x"}"#).as_deref(),
            Some("https://x")
        );
        assert_eq!(card(r#"{"description":"d"}"#), None);
        assert_eq!(card(r"{}"), None);
        let long = format!(r#"{{"title":"{}"}}"#, "y".repeat(MAX_LABEL_CHARS * 2));
        assert_eq!(
            card(&long).map(|label| label.chars().count()),
            Some(MAX_LABEL_CHARS)
        );
    }

    fn thread(id: u64, parent: u64, extra: &str) -> Channel {
        serde_json::from_str(&format!(
            r#"{{"id":"{id}","type":11,"name":"t{id}","parent_id":"{parent}"{extra}}}"#
        ))
        .unwrap()
    }

    fn thread_ids(guild: &Guild) -> Vec<u64> {
        guild.threads.iter().map(|t| t.id.get()).collect()
    }

    fn id(number: u64) -> Snowflake {
        number.to_string().parse().unwrap()
    }

    #[test]
    fn a_server_lists_its_active_threads_newest_first() {
        let guild: Guild = serde_json::from_str(
            r#"{"id":"1","name":"G","channels":[{"id":"20","type":0,"name":"chat"}],
                "threads":[
                  {"id":"31","type":11,"name":"old","parent_id":"20",
                   "thread_metadata":{"archived":false,"auto_archive_duration":60}},
                  {"id":"33","type":12,"name":"private","parent_id":"20"},
                  {"id":"32","type":10,"name":"news","parent_id":"20"}]}"#,
        )
        .unwrap();
        assert_eq!(thread_ids(&guild), [33, 32, 31]);
        assert_eq!(guild.threads_of(id(20)).count(), 3);
        assert_eq!(guild.threads_of(id(21)).count(), 0);
        // They are not channels of the server.
        assert_eq!(guild.channels.len(), 1);
    }

    #[test]
    fn archived_threads_and_odd_entries_are_left_out_without_losing_the_server() {
        let guild: Guild = serde_json::from_str(
            r#"{"id":"1","name":"G","threads":[
                  {"id":"31","type":11,"name":"put away","parent_id":"20",
                   "thread_metadata":{"archived":true}},
                  7, "x", null, {"id":"nope"}, {"type":11},
                  {"id":"32","type":0,"name":"not a thread"},
                  {"id":"33","type":11,"name":"odd metadata","parent_id":"20",
                   "thread_metadata":"?"},
                  {"id":"34","type":11,"name":"odd flag","parent_id":"20",
                   "thread_metadata":{"archived":"yes"}},
                  {"id":"35","type":11,"name":"fine","parent_id":"20"}]}"#,
        )
        .unwrap();
        assert_eq!(thread_ids(&guild), [35, 34, 33]);
        assert!(guild.threads.iter().all(|thread| !thread.archived));
        // A thread that is not a list at all is an odd server, not a crash.
        assert!(
            serde_json::from_str::<Guild>(r#"{"id":"1","name":"G","threads":"many"}"#).is_err()
        );
    }

    #[test]
    fn a_server_keeps_no_more_threads_than_it_may() {
        let many: Vec<String> = (1..=MAX_THREADS as u64 + 30)
            .map(|n| format!(r#"{{"id":"{n}","type":11,"parent_id":"20"}}"#))
            .collect();
        let guild: Guild = serde_json::from_str(&format!(
            r#"{{"id":"1","name":"G","threads":[{}]}}"#,
            many.join(",")
        ))
        .unwrap();
        assert_eq!(guild.threads.len(), MAX_THREADS);
        assert_eq!(
            guild.threads[0].id.get(),
            MAX_THREADS as u64 + 30,
            "the newest"
        );
        // One that arrives later takes its place by age too.
        let mut guild = guild;
        assert!(guild.put_thread(&thread(5_000, 20, "")));
        assert_eq!(guild.threads.len(), MAX_THREADS);
        assert_eq!(guild.threads[0].id.get(), 5_000);
        assert!(
            !guild.put_thread(&thread(1, 20, "")),
            "the oldest is the one that goes"
        );
    }

    #[test]
    fn a_thread_is_added_replaced_and_put_away() {
        let mut guild = guild_of("");
        assert!(guild.put_thread(&thread(31, 20, "")));
        assert!(guild.put_thread(&thread(32, 20, "")));
        assert_eq!(thread_ids(&guild), [32, 31]);
        // The same thread again changes nothing; a new name does.
        assert!(!guild.put_thread(&thread(31, 20, "")));
        let mut renamed = thread(31, 20, "");
        renamed.name = Some("renamed".to_owned());
        assert!(guild.put_thread(&renamed));
        assert_eq!(guild.threads[1].name.as_deref(), Some("renamed"));
        // Archived is gone; archiving what is not there changes nothing.
        let archived = thread(31, 20, r#","thread_metadata":{"archived":true}"#);
        assert!(archived.archived);
        assert!(guild.put_thread(&archived));
        assert!(!guild.put_thread(&archived));
        assert_eq!(thread_ids(&guild), [32]);
        // Only threads are taken in.
        let text: Channel = serde_json::from_str(r#"{"id":"9","type":0,"name":"x"}"#).unwrap();
        assert!(!guild.put_thread(&text));
        assert!(guild.remove_thread(id(32)));
        assert!(!guild.remove_thread(id(32)));
    }

    #[test]
    fn a_list_of_active_threads_replaces_those_of_the_channels_it_names() {
        let mut guild = guild_of("");
        for (thread_id, parent) in [(31, 20), (32, 21), (33, 22)] {
            guild.put_thread(&thread(thread_id, parent, ""));
        }
        // Channel 20 and 21 are named: their threads are replaced, 22's stays.
        let changed = guild.sync_threads(
            Some(&[id(20), id(21)]),
            vec![thread(40, 20, ""), thread(41, 21, ""), thread(40, 20, "")],
        );
        assert!(changed);
        assert_eq!(thread_ids(&guild), [41, 40, 33]);
        // The same list again changes nothing.
        assert!(!guild.sync_threads(
            Some(&[id(20), id(21)]),
            vec![thread(41, 21, ""), thread(40, 20, "")]
        ));
        // No channel named: everything is replaced.
        assert!(guild.sync_threads(None, vec![thread(50, 20, "")]));
        assert_eq!(thread_ids(&guild), [50]);
        // What is not an active thread is not taken in.
        let text: Channel = serde_json::from_str(r#"{"id":"9","type":0}"#).unwrap();
        let archived = thread(51, 20, r#","thread_metadata":{"archived":true}"#);
        assert!(!guild.sync_threads(Some(&[id(20)]), vec![thread(50, 20, ""), text, archived]));
    }
}
