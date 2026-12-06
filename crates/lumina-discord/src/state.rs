//! What the connection knows right now, as plain data built from events.
//!
//! [`State`] folds the events of the gateway ([`Event`]) into the account, the
//! servers and the recent messages of each channel. It is what the window
//! reads. It does no I/O, and it is bounded: a channel keeps a window of its
//! newest messages ([`WINDOW`]) and all channels together keep at most
//! [`BUDGET`], so a busy bot in a thousand channels cannot eat the memory, and
//! the message list the window builds from a channel stays short enough to lay
//! out in one frame (see ADR 0001, "What was found").

use std::collections::{HashMap, VecDeque};

use crate::gateway::{Event, MAX_DIRECT, MessageEdit};
use crate::model::{Channel, Guild, MAX_REACTIONS, Message, Reaction, User};
use crate::snowflake::Snowflake;

/// The most messages kept for one channel: the newest ones.
pub const WINDOW: usize = 500;

/// The most messages kept in all channels together.
pub const BUDGET: usize = 20_000;

/// What an event changed, so the window knows what to redraw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing the window shows.
    Nothing,
    /// The signed-in account, or everything: a new session replaced the old.
    Session,
    /// A server was added or replaced.
    Guild(Snowflake),
    /// A direct conversation was added or replaced.
    Direct(Snowflake),
    /// A message arrived in this channel.
    Messages(Snowflake),
}

#[derive(Debug, Default)]
struct Messages {
    /// Oldest first, sorted by id (ids grow with time) and without repeats.
    list: VecDeque<Message>,
    /// When the channel last got a message, as a count of events.
    touched: u64,
}

/// The account, the servers and the recent messages.
///
/// ```
/// use lumina_discord::gateway::{Event, parse, Incoming};
/// use lumina_discord::{Change, State};
///
/// let text = r#"{"op":0,"s":2,"t":"GUILD_CREATE","d":{"id":"10","name":"Workshop"}}"#;
/// let Ok(Incoming::Dispatch { event, .. }) = parse(text) else { panic!() };
/// let mut state = State::default();
/// assert_eq!(state.apply(&event), Change::Guild("10".parse().unwrap()));
/// assert_eq!(state.guilds()[0].name, "Workshop");
/// ```
#[derive(Debug, Default)]
pub struct State {
    me: Option<User>,
    guilds: Vec<Guild>,
    /// The direct conversations, the one with the newest message first.
    direct: Vec<Channel>,
    messages: HashMap<Snowflake, Messages>,
    stored: usize,
    clock: u64,
}

impl State {
    /// The account the connection is signed in as, once it is ready.
    #[must_use]
    pub fn me(&self) -> Option<&User> {
        self.me.as_ref()
    }

    /// The servers, in the order they were first seen.
    #[must_use]
    pub fn guilds(&self) -> &[Guild] {
        &self.guilds
    }

    /// The direct messages and group conversations, the one with the newest
    /// message first.
    #[must_use]
    pub fn direct(&self) -> &[Channel] {
        &self.direct
    }

    /// One direct conversation.
    #[must_use]
    pub fn direct_channel(&self, id: Snowflake) -> Option<&Channel> {
        self.direct.iter().find(|channel| channel.id == id)
    }

    /// One server.
    #[must_use]
    pub fn guild(&self, id: Snowflake) -> Option<&Guild> {
        self.guilds.iter().find(|guild| guild.id == id)
    }

    /// The recent messages of a channel, oldest first. Empty for a channel that
    /// has had none since the connection started.
    pub fn messages(&self, channel: Snowflake) -> impl Iterator<Item = &Message> {
        self.messages
            .get(&channel)
            .into_iter()
            .flat_map(|messages| messages.list.iter())
    }

    /// The oldest message kept for a channel: what to ask for the messages
    /// before, to read further back.
    #[must_use]
    pub fn earliest(&self, channel: Snowflake) -> Option<Snowflake> {
        self.messages
            .get(&channel)
            .and_then(|messages| messages.list.front())
            .map(|message| message.id)
    }

    /// Whether the channel holds as many messages as it ever will ([`WINDOW`]):
    /// older ones that arrived would be dropped, so there is no use asking.
    #[must_use]
    pub fn is_full(&self, channel: Snowflake) -> bool {
        self.messages
            .get(&channel)
            .is_some_and(|messages| messages.list.len() >= WINDOW)
    }

    /// How many messages are kept in all channels.
    #[must_use]
    pub fn stored_messages(&self) -> usize {
        self.stored
    }

    /// Starts over as `user` with these servers, as a gateway ready followed by
    /// a server event for each would, but for a sign-in that has no gateway: the
    /// official tier learns who the user is and which servers they are in from
    /// REST, and nothing else. A server that appears twice is kept once.
    pub fn sign_in(&mut self, user: User, guilds: Vec<Guild>) -> Change {
        *self = Self {
            me: Some(user),
            ..Self::default()
        };
        for guild in guilds {
            if !self.guilds.iter().any(|known| known.id == guild.id) {
                self.guilds.push(guild);
            }
        }
        Change::Session
    }

    /// Forgets the account, the servers and every message: the user signed out.
    pub fn sign_out(&mut self) -> Change {
        *self = Self::default();
        Change::Session
    }

    /// Folds one event into the state.
    pub fn apply(&mut self, event: &Event) -> Change {
        match event {
            Event::Ready(ready) => {
                // A new session starts from nothing: the servers follow as
                // events (a user's own account gets some already described in
                // the ready), and what was kept belongs to the old session.
                *self = Self {
                    me: Some(ready.user.clone()),
                    ..Self::default()
                };
                for guild in &ready.described {
                    self.put_guild(guild);
                }
                for channel in &ready.direct {
                    self.put_direct(channel);
                }
                Change::Session
            }
            Event::GuildCreate(guild) => {
                self.put_guild(guild);
                Change::Guild(guild.id)
            }
            Event::ThreadChanged { .. }
            | Event::ThreadDeleted { .. }
            | Event::ThreadsSynced { .. } => self.apply_thread(event),
            Event::MessageCreate(message) => {
                self.add(message);
                self.note_latest(message);
                Change::Messages(message.channel_id)
            }
            Event::MessageUpdate(edit) => self.edit(edit),
            Event::MessageDelete { channel_id, id } => self.remove(*channel_id, &[*id]),
            Event::MessageDeleteBulk { channel_id, ids } => self.remove(*channel_id, ids),
            Event::ReactionAdd {
                channel_id,
                message_id,
                user_id,
                emoji,
            } => {
                let mine = self.is_me(*user_id);
                self.react(*channel_id, *message_id, |reactions| {
                    if let Some(known) = reactions.iter_mut().find(|r| r.emoji.is_same(emoji)) {
                        known.count = known.count.saturating_add(1);
                        known.me |= mine;
                    } else if reactions.len() < MAX_REACTIONS {
                        reactions.push(Reaction {
                            emoji: emoji.clone(),
                            count: 1,
                            me: mine,
                        });
                    } else {
                        return false;
                    }
                    true
                })
            }
            Event::ReactionRemove {
                channel_id,
                message_id,
                user_id,
                emoji,
            } => {
                let mine = self.is_me(*user_id);
                self.react(*channel_id, *message_id, |reactions| {
                    let Some(at) = reactions.iter().position(|r| r.emoji.is_same(emoji)) else {
                        return false;
                    };
                    reactions[at].count = reactions[at].count.saturating_sub(1);
                    if mine {
                        reactions[at].me = false;
                    }
                    if reactions[at].count == 0 {
                        reactions.remove(at);
                    }
                    true
                })
            }
            Event::ReactionRemoveAll {
                channel_id,
                message_id,
            } => self.react(*channel_id, *message_id, |reactions| {
                let any = !reactions.is_empty();
                reactions.clear();
                any
            }),
            Event::ReactionRemoveEmoji {
                channel_id,
                message_id,
                emoji,
            } => self.react(*channel_id, *message_id, |reactions| {
                let before = reactions.len();
                reactions.retain(|r| !r.emoji.is_same(emoji));
                reactions.len() != before
            }),
            Event::ChannelCreate(channel) => {
                if channel.is_direct() {
                    self.put_direct(channel);
                    Change::Direct(channel.id)
                } else {
                    Change::Nothing
                }
            }
            Event::Resumed | Event::Other(_) => Change::Nothing,
        }
    }

    /// The message `id` of `channel`, if it is held.
    fn held(&mut self, channel: Snowflake, id: Snowflake) -> Option<&mut Message> {
        let messages = self.messages.get_mut(&channel)?;
        let at = messages.list.partition_point(|kept| kept.id < id);
        messages.list.get_mut(at).filter(|message| message.id == id)
    }

    /// Changes the reactions of a message that is held, with `change`, which
    /// says whether it changed them. A message that is not held is none of the
    /// window's business.
    fn react(
        &mut self,
        channel: Snowflake,
        id: Snowflake,
        change: impl FnOnce(&mut Vec<Reaction>) -> bool,
    ) -> Change {
        let changed = self
            .held(channel, id)
            .is_some_and(|message| change(&mut message.reactions));
        if changed {
            Change::Messages(channel)
        } else {
            Change::Nothing
        }
    }

    /// Whether `user` is the signed-in account.
    fn is_me(&self, user: Snowflake) -> bool {
        self.me.as_ref().is_some_and(|me| me.id == user)
    }

    /// Applies an edit to a message that is held; one that is not held is none
    /// of the window's business.
    fn edit(&mut self, edit: &MessageEdit) -> Change {
        let Some(message) = self.held(edit.channel_id, edit.id) else {
            return Change::Nothing;
        };
        if let Some(content) = &edit.content {
            message.content.clone_from(content);
        }
        if edit.edited.is_some() {
            message.edited = edit.edited;
        }
        if let Some(embeds) = &edit.embeds {
            message.embeds.clone_from(embeds);
        }
        Change::Messages(edit.channel_id)
    }

    /// Forgets messages that were deleted.
    fn remove(&mut self, channel: Snowflake, ids: &[Snowflake]) -> Change {
        let Some(messages) = self.messages.get_mut(&channel) else {
            return Change::Nothing;
        };
        let before = messages.list.len();
        messages.list.retain(|message| !ids.contains(&message.id));
        let removed = before - messages.list.len();
        self.stored -= removed;
        if messages.list.is_empty() {
            self.messages.remove(&channel);
        }
        if removed == 0 {
            Change::Nothing
        } else {
            Change::Messages(channel)
        }
    }

    /// Adds a direct conversation, or replaces the one with the same id, and
    /// keeps the list in order and within [`MAX_DIRECT`].
    fn put_direct(&mut self, channel: &Channel) {
        if !channel.is_direct() {
            return;
        }
        match self.direct.iter_mut().find(|known| known.id == channel.id) {
            Some(known) => known.clone_from(channel),
            None => self.direct.push(channel.clone()),
        }
        self.sort_direct();
        self.direct.truncate(MAX_DIRECT);
    }

    fn sort_direct(&mut self) {
        self.direct
            .sort_by_key(|channel| std::cmp::Reverse((channel.last_message_id, channel.id)));
    }

    /// A message arrived in a conversation that is listed: it is now the
    /// newest there.
    fn note_latest(&mut self, message: &Message) {
        let Some(channel) = self
            .direct
            .iter_mut()
            .find(|channel| channel.id == message.channel_id)
        else {
            return;
        };
        if channel.last_message_id < Some(message.id) {
            channel.last_message_id = Some(message.id);
            self.sort_direct();
        }
    }

    /// Folds in an event about threads.
    fn apply_thread(&mut self, event: &Event) -> Change {
        match event {
            Event::ThreadChanged { guild_id, thread } => {
                self.change_threads(*guild_id, |guild| guild.put_thread(thread))
            }
            Event::ThreadDeleted { guild_id, id } => {
                self.change_threads(*guild_id, |guild| guild.remove_thread(*id))
            }
            Event::ThreadsSynced {
                guild_id,
                parents,
                threads,
            } => self.change_threads(*guild_id, |guild| {
                guild.sync_threads(parents.as_deref(), threads.clone())
            }),
            _ => Change::Nothing,
        }
    }

    /// Changes the threads of a server the state knows, if `change` says it
    /// did something. A thread of a server that is not known changes nothing.
    fn change_threads(&mut self, id: Snowflake, change: impl FnOnce(&mut Guild) -> bool) -> Change {
        match self.guilds.iter_mut().find(|known| known.id == id) {
            Some(guild) => {
                if change(guild) {
                    Change::Guild(id)
                } else {
                    Change::Nothing
                }
            }
            None => Change::Nothing,
        }
    }

    /// Adds a server, or replaces the one with the same id.
    fn put_guild(&mut self, guild: &Guild) {
        match self.guilds.iter_mut().find(|known| known.id == guild.id) {
            Some(known) => known.clone_from(guild),
            None => self.guilds.push(guild.clone()),
        }
    }

    /// Takes in the messages a channel had before the connection, from the
    /// history that was asked for (newest or oldest first, either way). They
    /// are kept under the same limits as live ones. Gives the change for the
    /// channel, or [`Change::Nothing`] if there were none.
    pub fn add_history(&mut self, channel: Snowflake, messages: &[Message]) -> Change {
        let mut any = false;
        for message in messages.iter().filter(|m| m.channel_id == channel) {
            self.add(message);
            any = true;
        }
        if any {
            Change::Messages(channel)
        } else {
            Change::Nothing
        }
    }

    fn add(&mut self, message: &Message) {
        self.clock += 1;
        let channel = self.messages.entry(message.channel_id).or_default();
        channel.touched = self.clock;
        // Ids grow with time, so this is where the message belongs.
        let at = channel.list.partition_point(|kept| kept.id < message.id);
        if channel
            .list
            .get(at)
            .is_some_and(|kept| kept.id == message.id)
        {
            return;
        }
        channel.list.insert(at, message.clone());
        self.stored += 1;
        if channel.list.len() > WINDOW {
            channel.list.pop_front();
            self.stored -= 1;
        }
        self.enforce_budget();
    }

    /// Drops the whole window of the channel that went longest without a
    /// message, until the total fits. The channel that just got a message has the
    /// newest stamp, so it is the last one that could go.
    fn enforce_budget(&mut self) {
        while self.stored > BUDGET {
            let Some(oldest) = self
                .messages
                .iter()
                .min_by_key(|(_, messages)| messages.touched)
                .map(|(channel, _)| *channel)
            else {
                return;
            };
            if let Some(dropped) = self.messages.remove(&oldest) {
                self.stored -= dropped.list.len();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::{Incoming, parse};

    fn event(text: &str) -> Event {
        match parse(text).unwrap() {
            Incoming::Dispatch { event, .. } => event,
            other => panic!("{other:?}"),
        }
    }

    fn ready(user: &str) -> Event {
        event(&format!(
            r#"{{"op":0,"s":1,"t":"READY","d":{{"user":{{"id":"7","username":"{user}"}},
                "session_id":"s","guilds":[]}}}}"#
        ))
    }

    fn guild(id: u64, name: &str) -> Event {
        event(&format!(
            r#"{{"op":0,"s":2,"t":"GUILD_CREATE","d":{{"id":"{id}","name":"{name}"}}}}"#
        ))
    }

    fn user(id: u64, name: &str) -> User {
        User {
            id: Snowflake::new(id).unwrap(),
            username: name.to_owned(),
            global_name: None,
            avatar: None,
            bot: false,
        }
    }

    fn plain_guild(id: u64, name: &str) -> Guild {
        Guild {
            id: Snowflake::new(id).unwrap(),
            name: name.to_owned(),
            icon: None,
            channels: Vec::new(),
            threads: Vec::new(),
        }
    }

    #[test]
    fn signing_in_replaces_everything_with_the_account_and_its_servers() {
        let mut state = State::default();
        state.apply(&ready("old"));
        state.apply(&guild(10, "Old server"));
        state.apply(&message(100, 1, "old words"));
        let change = state.sign_in(
            user(8, "new"),
            vec![
                plain_guild(20, "A"),
                plain_guild(21, "B"),
                plain_guild(20, "A again"),
            ],
        );
        assert_eq!(change, Change::Session);
        assert_eq!(state.me().unwrap().username, "new");
        let names: Vec<&str> = state.guilds().iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["A", "B"]);
        assert_eq!(state.stored_messages(), 0);
        assert_eq!(state.messages(Snowflake::new(100).unwrap()).count(), 0);
    }

    #[test]
    fn signing_out_forgets_it_all() {
        let mut state = State::default();
        state.sign_in(user(8, "me"), vec![plain_guild(20, "A")]);
        state.apply(&message(100, 1, "words"));
        assert_eq!(state.sign_out(), Change::Session);
        assert!(state.me().is_none());
        assert_eq!(state.guilds(), []);
        assert_eq!(state.stored_messages(), 0);
        // Signing out twice is harmless.
        assert_eq!(state.sign_out(), Change::Session);
    }

    fn message(channel: u64, id: u64, content: &str) -> Event {
        event(&format!(
            r#"{{"op":0,"s":3,"t":"MESSAGE_CREATE","d":{{"id":"{id}","channel_id":"{channel}",
                "author":{{"id":"2","username":"bo"}},"content":"{content}",
                "timestamp":"2021-03-04T05:06:07+00:00"}}}}"#
        ))
    }

    fn id(number: u64) -> Snowflake {
        number.to_string().parse().unwrap()
    }

    fn ids(state: &State, channel: u64) -> Vec<u64> {
        state.messages(id(channel)).map(|m| m.id.get()).collect()
    }

    fn edit(channel: u64, message: u64, data: &str) -> Event {
        event(&format!(
            r#"{{"op":0,"s":4,"t":"MESSAGE_UPDATE","d":{{"id":"{message}","channel_id":"{channel}"{data}}}}}"#
        ))
    }

    fn deleted(channel: u64, message: u64) -> Event {
        event(&format!(
            r#"{{"op":0,"s":4,"t":"MESSAGE_DELETE","d":{{"id":"{message}","channel_id":"{channel}"}}}}"#
        ))
    }

    fn texts(state: &State, channel: u64) -> Vec<String> {
        state
            .messages(id(channel))
            .map(|m| m.content.clone())
            .collect()
    }

    #[test]
    fn an_edit_changes_the_text_and_says_when() {
        let mut state = State::default();
        for n in [100, 101, 102] {
            state.apply(&message(5, n, "old"));
        }
        let change = state.apply(&edit(
            5,
            101,
            r#","content":"new","edited_timestamp":"2021-03-04T06:00:00+00:00""#,
        ));
        assert_eq!(change, Change::Messages(id(5)));
        assert_eq!(texts(&state, 5), ["old", "new", "old"]);
        let edited: Vec<bool> = state.messages(id(5)).map(|m| m.edited.is_some()).collect();
        assert_eq!(edited, [false, true, false]);
    }

    /// A reaction event: `name` without the `MESSAGE_REACTION_` in front.
    fn reaction(name: &str, channel: u64, message: u64, user: u64, emoji: &str) -> Event {
        event(&format!(
            r#"{{"op":0,"s":3,"t":"MESSAGE_REACTION_{name}","d":{{"channel_id":"{channel}",
                "message_id":"{message}","user_id":"{user}","emoji":{emoji}}}}}"#
        ))
    }

    fn counts(state: &State, channel: u64, message: u64) -> Vec<(String, u32, bool)> {
        state
            .messages(id(channel))
            .find(|m| m.id == id(message))
            .unwrap()
            .reactions
            .iter()
            .map(|r| (r.emoji.label(), r.count, r.me))
            .collect()
    }

    #[test]
    fn reactions_are_counted_as_they_come_and_go() {
        const UP: &str = r#"{"id":null,"name":"\ud83d\udc4d"}"#;
        const PARTY: &str = r#"{"id":"77","name":"party"}"#;
        let mut state = State::default();
        state.apply(&ready("me")); // the account is user 7
        state.apply(&message(5, 100, "hello"));
        state.apply(&message(5, 101, "other"));
        let here = Change::Messages(id(5));
        assert_eq!(state.apply(&reaction("ADD", 5, 100, 1, UP)), here);
        assert_eq!(state.apply(&reaction("ADD", 5, 100, 2, UP)), here);
        assert_eq!(state.apply(&reaction("ADD", 5, 100, 7, PARTY)), here);
        assert_eq!(
            counts(&state, 5, 100),
            [
                ("\u{1f44d}".to_owned(), 2, false),
                (":party:".to_owned(), 1, true)
            ]
        );
        assert_eq!(counts(&state, 5, 101), []);
        // The account joins the first, and then takes it back.
        state.apply(&reaction("ADD", 5, 100, 7, UP));
        assert_eq!(counts(&state, 5, 100)[0], ("\u{1f44d}".to_owned(), 3, true));
        state.apply(&reaction("REMOVE", 5, 100, 7, UP));
        assert_eq!(
            counts(&state, 5, 100)[0],
            ("\u{1f44d}".to_owned(), 2, false)
        );
        // The last one to go takes the emoji with it.
        state.apply(&reaction("REMOVE", 5, 100, 7, PARTY));
        state.apply(&reaction("REMOVE", 5, 100, 1, UP));
        state.apply(&reaction("REMOVE", 5, 100, 2, UP));
        assert_eq!(counts(&state, 5, 100), []);
    }

    #[test]
    fn a_whole_emoji_or_every_reaction_can_go_at_once() {
        let mut state = State::default();
        state.apply(&message(5, 100, "hello"));
        for (user, emoji) in [(1, "a"), (2, "a"), (3, "b")] {
            state.apply(&reaction(
                "ADD",
                5,
                100,
                user,
                &format!(r#"{{"name":"{emoji}"}}"#),
            ));
        }
        let gone = |name: &str, emoji: &str| {
            event(&format!(
                r#"{{"op":0,"s":3,"t":"MESSAGE_REACTION_{name}","d":{{"channel_id":"5",
                    "message_id":"100"{emoji}}}}}"#
            ))
        };
        assert_eq!(
            state.apply(&gone("REMOVE_EMOJI", r#","emoji":{"name":"a"}"#)),
            Change::Messages(id(5))
        );
        assert_eq!(counts(&state, 5, 100), [("b".to_owned(), 1, false)]);
        assert_eq!(
            state.apply(&gone("REMOVE_EMOJI", r#","emoji":{"name":"a"}"#)),
            Change::Nothing
        );
        assert_eq!(
            state.apply(&gone("REMOVE_ALL", "")),
            Change::Messages(id(5))
        );
        assert_eq!(counts(&state, 5, 100), []);
        assert_eq!(state.apply(&gone("REMOVE_ALL", "")), Change::Nothing);
    }

    #[test]
    fn a_reaction_to_what_is_not_held_or_cannot_be_read_changes_nothing() {
        let mut state = State::default();
        state.apply(&message(5, 100, "hello"));
        let up = r#"{"name":"x"}"#;
        for unheld in [
            reaction("ADD", 5, 999, 1, up),
            reaction("ADD", 6, 100, 1, up),
            reaction("REMOVE", 5, 100, 1, up),
            reaction("REMOVE", 5, 999, 1, up),
        ] {
            assert_eq!(state.apply(&unheld), Change::Nothing, "{unheld:?}");
        }
        for odd in [
            reaction("ADD", 5, 100, 1, r#"{"name":""}"#),
            reaction("ADD", 5, 100, 1, "5"),
            reaction("REMOVE", 5, 100, 1, "{}"),
        ] {
            assert!(matches!(odd, Event::Other(_)), "{odd:?}");
            assert_eq!(state.apply(&odd), Change::Nothing);
        }
        assert_eq!(counts(&state, 5, 100), []);
    }

    #[test]
    fn a_message_keeps_no_more_different_reactions_than_it_may() {
        let mut state = State::default();
        state.apply(&message(5, 100, "hello"));
        for n in 0..MAX_REACTIONS + 5 {
            state.apply(&reaction(
                "ADD",
                5,
                100,
                1,
                &format!(r#"{{"name":"e{n}"}}"#),
            ));
        }
        assert_eq!(counts(&state, 5, 100).len(), MAX_REACTIONS);
        // One of those it has still counts.
        assert_eq!(
            state.apply(&reaction("ADD", 5, 100, 2, r#"{"name":"e0"}"#)),
            Change::Messages(id(5))
        );
        assert_eq!(counts(&state, 5, 100)[0].1, 2);
    }

    #[test]
    fn a_card_arriving_leaves_the_text_alone() {
        let mut state = State::default();
        state.apply(&message(5, 100, "look: https://x"));
        state.apply(&edit(5, 100, r#","embeds":[{"title":"A page"}]"#));
        let kept = state.messages(id(5)).next().unwrap();
        assert_eq!(kept.content, "look: https://x");
        assert_eq!(kept.edited, None);
        assert_eq!(kept.embeds.len(), 1);
    }

    #[test]
    fn an_edit_of_a_message_that_is_not_held_changes_nothing() {
        let mut state = State::default();
        state.apply(&message(5, 100, "old"));
        // Another message, another channel, a channel never seen.
        assert_eq!(
            state.apply(&edit(5, 99, r#","content":"x""#)),
            Change::Nothing
        );
        assert_eq!(
            state.apply(&edit(6, 100, r#","content":"x""#)),
            Change::Nothing
        );
        assert_eq!(texts(&state, 5), ["old"]);
        assert_eq!(state.stored_messages(), 1);
    }

    #[test]
    fn a_deleted_message_is_forgotten_and_not_counted() {
        let mut state = State::default();
        for n in [100, 101, 102] {
            state.apply(&message(5, n, "x"));
        }
        assert_eq!(state.apply(&deleted(5, 101)), Change::Messages(id(5)));
        assert_eq!(ids(&state, 5), [100, 102]);
        assert_eq!(state.stored_messages(), 2);
        // Deleting it again, or one never held, is nothing.
        assert_eq!(state.apply(&deleted(5, 101)), Change::Nothing);
        assert_eq!(state.apply(&deleted(9, 1)), Change::Nothing);
        assert_eq!(state.stored_messages(), 2);
    }

    #[test]
    fn deleting_the_last_message_frees_the_channel() {
        let mut state = State::default();
        state.apply(&message(5, 100, "x"));
        state.apply(&deleted(5, 100));
        assert_eq!(state.stored_messages(), 0);
        assert_eq!(state.messages(id(5)).count(), 0);
    }

    #[test]
    fn a_bulk_deletion_forgets_the_ones_it_names() {
        let mut state = State::default();
        for n in 100..110 {
            state.apply(&message(5, n, "x"));
        }
        let bulk = event(
            r#"{"op":0,"s":4,"t":"MESSAGE_DELETE_BULK",
                "d":{"ids":["101","103","999"],"channel_id":"5"}}"#,
        );
        assert_eq!(state.apply(&bulk), Change::Messages(id(5)));
        assert_eq!(ids(&state, 5), [100, 102, 104, 105, 106, 107, 108, 109]);
        assert_eq!(state.stored_messages(), 8);
    }

    #[test]
    fn a_new_state_knows_nothing() {
        let state = State::default();
        assert!(state.me().is_none());
        assert_eq!(state.guilds().len(), 0);
        assert_eq!(state.messages(id(1)).count(), 0);
        assert_eq!(state.stored_messages(), 0);
    }

    #[test]
    fn ready_says_who_we_are() {
        let mut state = State::default();
        assert_eq!(state.apply(&ready("lumina-bot")), Change::Session);
        assert_eq!(
            state.me().map(|me| me.username.as_str()),
            Some("lumina-bot")
        );
    }

    #[test]
    fn servers_are_kept_in_the_order_first_seen_and_replaced_by_id() {
        let mut state = State::default();
        assert_eq!(state.apply(&guild(10, "Workshop")), Change::Guild(id(10)));
        state.apply(&guild(11, "Garden"));
        state.apply(&guild(10, "Workshop 2"));
        let names: Vec<&str> = state.guilds().iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Workshop 2", "Garden"]);
        assert_eq!(state.guild(id(11)).map(|g| g.name.as_str()), Some("Garden"));
        assert!(state.guild(id(12)).is_none());
    }

    #[test]
    fn a_new_session_forgets_the_old_one() {
        let mut state = State::default();
        state.apply(&ready("old"));
        state.apply(&guild(10, "Workshop"));
        state.apply(&message(5, 100, "hi"));
        state.apply(&ready("new"));
        assert_eq!(state.me().map(|me| me.username.as_str()), Some("new"));
        assert_eq!(state.guilds().len(), 0);
        assert_eq!(state.stored_messages(), 0);
        assert_eq!(state.messages(id(5)).count(), 0);
    }

    #[test]
    fn a_resumed_session_keeps_everything() {
        let mut state = State::default();
        state.apply(&ready("me"));
        state.apply(&message(5, 100, "hi"));
        assert_eq!(state.apply(&Event::Resumed), Change::Nothing);
        assert_eq!(ids(&state, 5), [100]);
    }

    #[test]
    fn events_nobody_reads_change_nothing() {
        let mut state = State::default();
        assert_eq!(
            state.apply(&Event::Other("TYPING_START".to_owned())),
            Change::Nothing
        );
    }

    #[test]
    fn messages_are_kept_per_channel_oldest_first() {
        let mut state = State::default();
        assert_eq!(state.apply(&message(5, 100, "a")), Change::Messages(id(5)));
        state.apply(&message(6, 101, "other channel"));
        state.apply(&message(5, 102, "b"));
        assert_eq!(ids(&state, 5), [100, 102]);
        assert_eq!(ids(&state, 6), [101]);
        assert_eq!(state.stored_messages(), 3);
    }

    #[test]
    fn a_message_that_arrives_late_is_put_where_it_belongs() {
        let mut state = State::default();
        for number in [100, 300, 200, 50] {
            state.apply(&message(5, number, "x"));
        }
        assert_eq!(ids(&state, 5), [50, 100, 200, 300]);
    }

    #[test]
    fn a_message_delivered_twice_is_kept_once() {
        let mut state = State::default();
        state.apply(&message(5, 100, "first"));
        state.apply(&message(5, 100, "again"));
        assert_eq!(ids(&state, 5), [100]);
        assert_eq!(state.stored_messages(), 1);
        assert_eq!(state.messages(id(5)).next().unwrap().content, "first");
    }

    #[test]
    fn a_channel_keeps_only_its_newest_window_of_messages() {
        let mut state = State::default();
        let total = u64::try_from(WINDOW).unwrap() + 25;
        for number in 1..=total {
            state.apply(&message(5, number, "x"));
        }
        let kept = ids(&state, 5);
        assert_eq!(kept.len(), WINDOW);
        assert_eq!(kept.first(), Some(&26));
        assert_eq!(kept.last(), Some(&total));
        assert_eq!(state.stored_messages(), WINDOW);
    }

    #[test]
    fn an_old_message_arriving_into_a_full_window_does_not_push_out_newer_ones() {
        let mut state = State::default();
        for number in 1000..1000 + u64::try_from(WINDOW).unwrap() {
            state.apply(&message(5, number, "x"));
        }
        state.apply(&message(5, 1, "ancient"));
        // It was the oldest, so it is the one dropped.
        assert_eq!(ids(&state, 5).first(), Some(&1000));
        assert_eq!(state.stored_messages(), WINDOW);
    }

    #[test]
    fn all_channels_together_stay_within_the_budget() {
        let mut state = State::default();
        let per_channel = u64::try_from(WINDOW).unwrap();
        let channels = u64::try_from(BUDGET / WINDOW).unwrap() + 3;
        let mut number = 0;
        for channel in 1..=channels {
            for _ in 0..per_channel {
                number += 1;
                state.apply(&message(channel, number, "x"));
            }
        }
        assert!(
            state.stored_messages() <= BUDGET,
            "{}",
            state.stored_messages()
        );
        // The channels that went longest without a message were dropped, the
        // newest are whole.
        assert_eq!(ids(&state, 1), Vec::<u64>::new());
        assert_eq!(ids(&state, channels).len(), WINDOW);
        // Dropping a window keeps the count honest.
        let counted: usize = (1..=channels).map(|c| ids(&state, c).len()).sum();
        assert_eq!(counted, state.stored_messages());
    }

    #[test]
    fn a_new_channel_at_the_budget_pushes_out_the_stalest_one_not_itself() {
        let mut state = State::default();
        let per_channel = u64::try_from(WINDOW).unwrap();
        let mut number = 0;
        for channel in 1..=u64::try_from(BUDGET / WINDOW).unwrap() {
            for _ in 0..per_channel {
                number += 1;
                state.apply(&message(channel, number, "x"));
            }
        }
        assert_eq!(state.stored_messages(), BUDGET);
        number += 1;
        state.apply(&message(999, number, "new"));
        assert_eq!(ids(&state, 999), [number]);
        assert_eq!(ids(&state, 1), Vec::<u64>::new());
        assert_eq!(ids(&state, 2).len(), WINDOW);
        assert_eq!(state.stored_messages(), BUDGET - WINDOW + 1);
    }

    #[test]
    fn a_stale_channel_that_speaks_again_is_no_longer_the_stalest() {
        let mut state = State::default();
        let per_channel = u64::try_from(WINDOW).unwrap();
        let mut number = 0;
        for channel in 1..=u64::try_from(BUDGET / WINDOW).unwrap() {
            for _ in 0..per_channel {
                number += 1;
                state.apply(&message(channel, number, "x"));
            }
        }
        number += 1;
        state.apply(&message(1, number, "again"));
        number += 1;
        state.apply(&message(999, number, "new"));
        // Channel 1 spoke last of the old ones, so channel 2 went instead.
        assert_eq!(ids(&state, 2), Vec::<u64>::new());
        assert_eq!(ids(&state, 1).len(), WINDOW);
        assert!(state.stored_messages() <= BUDGET);
    }

    fn plain_message(channel: u64, number: u64) -> Message {
        match message(channel, number, "old") {
            Event::MessageCreate(message) => *message,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_ready_that_describes_servers_puts_them_in_the_state() {
        let mut state = State::default();
        state.apply(&guild(10, "From an earlier session"));
        let event = event(
            r#"{"op":0,"s":1,"t":"READY","d":{"user":{"id":"7","username":"me"},
                "session_id":"s","guilds":[
                    {"id":"20","name":"A","channels":[{"id":"21","type":0,"name":"general"}]},
                    {"id":"30","unavailable":true},
                    {"id":"20","name":"A again"},
                    {"id":"40","name":"B"}]}}"#,
        );
        assert_eq!(state.apply(&event), Change::Session);
        let names: Vec<&str> = state.guilds().iter().map(|g| g.name.as_str()).collect();
        // The old session's server is gone, the unavailable one has no name to
        // show, and a repeated id keeps the last description.
        assert_eq!(names, ["A again", "B"]);
        assert_eq!(state.me().map(|me| me.username.as_str()), Some("me"));
    }

    #[test]
    fn history_is_added_in_order_and_under_the_same_limits() {
        let mut state = State::default();
        state.apply(&message(5, 300, "live"));
        let history: Vec<Message> = [200, 100, 300]
            .map(|number| plain_message(5, number))
            .into();
        assert_eq!(state.add_history(id(5), &history), Change::Messages(id(5)));
        // Sorted, and the one already there is not doubled.
        assert_eq!(ids(&state, 5), [100, 200, 300]);
        assert_eq!(state.messages(id(5)).last().unwrap().content, "live");
        assert_eq!(state.stored_messages(), 3);
    }

    #[test]
    fn history_of_another_channel_is_not_taken_in() {
        let mut state = State::default();
        let history = [plain_message(6, 100), plain_message(5, 101)];
        assert_eq!(state.add_history(id(5), &history), Change::Messages(id(5)));
        assert_eq!(ids(&state, 5), [101]);
        assert_eq!(ids(&state, 6), Vec::<u64>::new());
        assert_eq!(state.add_history(id(7), &history), Change::Nothing);
        assert_eq!(state.add_history(id(5), &[]), Change::Nothing);
    }

    #[test]
    fn the_earliest_message_is_where_older_ones_are_asked_from() {
        let mut state = State::default();
        assert_eq!(state.earliest(id(5)), None);
        assert!(!state.is_full(id(5)));
        state.add_history(id(5), &[plain_message(5, 300), plain_message(5, 200)]);
        assert_eq!(state.earliest(id(5)), Some(id(200)));
        state.add_history(id(5), &[plain_message(5, 100)]);
        assert_eq!(state.earliest(id(5)), Some(id(100)));
        assert_eq!(state.earliest(id(6)), None);
    }

    #[test]
    fn a_channel_is_full_at_the_window() {
        let mut state = State::default();
        let total = u64::try_from(WINDOW).unwrap() + 10;
        let history: Vec<Message> = (11..total).map(|number| plain_message(5, number)).collect();
        state.add_history(id(5), &history);
        assert!(!state.is_full(id(5)));
        state.add_history(id(5), &[plain_message(5, total)]);
        assert!(state.is_full(id(5)));
        // Older ones are not kept at the cost of the newer ones.
        state.add_history(id(5), &[plain_message(5, 5)]);
        assert_eq!(state.earliest(id(5)), Some(id(11)));
        assert_eq!(state.messages(id(5)).count(), WINDOW);
    }

    #[test]
    fn a_long_history_keeps_only_the_newest_window() {
        let mut state = State::default();
        let total = u64::try_from(WINDOW).unwrap() + 10;
        let history: Vec<Message> = (1..=total).map(|number| plain_message(5, number)).collect();
        state.add_history(id(5), &history);
        assert_eq!(ids(&state, 5).len(), WINDOW);
        assert_eq!(ids(&state, 5).last(), Some(&total));
    }

    fn direct_ready(channels: &str) -> Event {
        event(&format!(
            r#"{{"op":0,"s":1,"t":"READY","d":{{"user":{{"id":"7","username":"me"}},
                "session_id":"s","guilds":[],"private_channels":[{channels}]}}}}"#
        ))
    }

    fn conversation(id: u64, last: Option<u64>, name: &str) -> String {
        let last = last.map_or("null".to_owned(), |last| format!("\"{last}\""));
        format!(
            r#"{{"id":"{id}","type":1,"last_message_id":{last},
                "recipients":[{{"id":"{}","username":"{name}"}}]}}"#,
            id + 1000
        )
    }

    fn direct_ids(state: &State) -> Vec<u64> {
        state.direct().iter().map(|c| c.id.get()).collect()
    }

    #[test]
    fn the_conversations_of_a_ready_are_listed_newest_first() {
        let mut state = State::default();
        let channels = [
            conversation(5, Some(300), "old"),
            conversation(6, Some(900), "new"),
            conversation(7, None, "never spoken"),
        ]
        .join(",");
        assert_eq!(state.apply(&direct_ready(&channels)), Change::Session);
        assert_eq!(direct_ids(&state), [6, 5, 7]);
        assert_eq!(state.direct_channel(id(6)).unwrap().display_name(), "new");
        assert!(state.direct_channel(id(99)).is_none());
        // A new session forgets them, and a state with none shows none.
        state.apply(&ready("again"));
        assert_eq!(state.direct(), []);
    }

    #[test]
    fn a_new_conversation_is_added_and_a_message_brings_its_conversation_to_the_top() {
        let mut state = State::default();
        state.apply(&direct_ready(
            &[
                conversation(5, Some(300), "a"),
                conversation(6, Some(900), "b"),
            ]
            .join(","),
        ));
        let created = event(&format!(
            r#"{{"op":0,"s":2,"t":"CHANNEL_CREATE","d":{}}}"#,
            conversation(8, None, "c")
        ));
        assert_eq!(state.apply(&created), Change::Direct(id(8)));
        assert_eq!(direct_ids(&state), [6, 5, 8]);
        // The same channel again replaces it rather than doubling it.
        state.apply(&created);
        assert_eq!(direct_ids(&state), [6, 5, 8]);

        state.apply(&message(8, 2000, "hello"));
        assert_eq!(direct_ids(&state), [8, 6, 5]);
        assert_eq!(
            state.direct()[0].last_message_id.map(Snowflake::get),
            Some(2000)
        );
        // An older message (history arriving late) does not move it back.
        state.apply(&message(5, 100, "old news"));
        assert_eq!(direct_ids(&state), [8, 6, 5]);
        assert_eq!(
            state.direct()[2].last_message_id.map(Snowflake::get),
            Some(300)
        );
    }

    #[test]
    fn a_channel_of_a_server_is_not_a_conversation() {
        let mut state = State::default();
        let created = event(
            r#"{"op":0,"s":2,"t":"CHANNEL_CREATE","d":{"id":"5","type":0,"name":"general"}}"#,
        );
        assert_eq!(state.apply(&created), Change::Nothing);
        assert_eq!(state.direct(), []);
    }

    #[test]
    fn conversations_are_bounded() {
        let mut state = State::default();
        let many = u64::try_from(MAX_DIRECT).unwrap() + 3;
        for number in 1..=many {
            let created = event(&format!(
                r#"{{"op":0,"s":2,"t":"CHANNEL_CREATE","d":{}}}"#,
                conversation(number, Some(number), "x")
            ));
            state.apply(&created);
        }
        assert_eq!(state.direct().len(), MAX_DIRECT);
        assert_eq!(state.direct()[0].id.get(), many, "the newest are kept");
    }

    fn with_threads(guild_id: u64, extra: &str) -> Event {
        event(&format!(
            r#"{{"op":0,"s":2,"t":"GUILD_CREATE","d":{{"id":"{guild_id}","name":"G",
                "channels":[{{"id":"20","type":0,"name":"chat"}}],"threads":[{extra}]}}}}"#
        ))
    }

    fn thread_event(name: &str, data: &str) -> Event {
        event(&format!(r#"{{"op":0,"s":3,"t":"{name}","d":{data}}}"#))
    }

    fn thread_ids(state: &State, guild: u64) -> Vec<u64> {
        state
            .guild(id(guild))
            .unwrap()
            .threads
            .iter()
            .map(|thread| thread.id.get())
            .collect()
    }

    #[test]
    fn the_active_threads_come_with_the_server_and_follow_the_events() {
        let mut state = State::default();
        state.apply(&ready("me"));
        let change = state.apply(&with_threads(
            1,
            r#"{"id":"31","type":11,"name":"first","parent_id":"20"}"#,
        ));
        assert_eq!(change, Change::Guild(id(1)));
        assert_eq!(thread_ids(&state, 1), [31]);

        let made = r#"{"id":"32","guild_id":"1","type":11,"name":"second","parent_id":"20"}"#;
        assert_eq!(
            state.apply(&thread_event("THREAD_CREATE", made)),
            Change::Guild(id(1))
        );
        assert_eq!(thread_ids(&state, 1), [32, 31]);
        // Nothing new, nothing to redraw.
        assert_eq!(
            state.apply(&thread_event("THREAD_UPDATE", made)),
            Change::Nothing
        );

        let archived = r#"{"id":"31","guild_id":"1","type":11,"parent_id":"20",
                           "thread_metadata":{"archived":true}}"#;
        assert_eq!(
            state.apply(&thread_event("THREAD_UPDATE", archived)),
            Change::Guild(id(1))
        );
        assert_eq!(thread_ids(&state, 1), [32]);
        assert_eq!(
            state.apply(&thread_event(
                "THREAD_DELETE",
                r#"{"id":"32","guild_id":"1"}"#
            )),
            Change::Guild(id(1))
        );
        assert_eq!(thread_ids(&state, 1), Vec::<u64>::new());
        assert_eq!(
            state.apply(&thread_event(
                "THREAD_DELETE",
                r#"{"id":"32","guild_id":"1"}"#
            )),
            Change::Nothing
        );

        let sync = r#"{"guild_id":"1","channel_ids":["20"],
                       "threads":[{"id":"40","type":11,"parent_id":"20"}]}"#;
        assert_eq!(
            state.apply(&thread_event("THREAD_LIST_SYNC", sync)),
            Change::Guild(id(1))
        );
        assert_eq!(thread_ids(&state, 1), [40]);
    }

    #[test]
    fn threads_of_a_server_that_is_not_known_change_nothing() {
        let mut state = State::default();
        state.apply(&ready("me"));
        state.apply(&with_threads(1, ""));
        let elsewhere = r#"{"id":"32","guild_id":"9","type":11,"name":"x","parent_id":"20"}"#;
        assert_eq!(
            state.apply(&thread_event("THREAD_CREATE", elsewhere)),
            Change::Nothing
        );
        assert_eq!(thread_ids(&state, 1), Vec::<u64>::new());
        assert_eq!(
            state.apply(&thread_event(
                "THREAD_DELETE",
                r#"{"id":"32","guild_id":"9"}"#
            )),
            Change::Nothing
        );
    }

    #[test]
    fn a_server_sent_again_has_the_threads_it_is_sent_with() {
        let mut state = State::default();
        state.apply(&with_threads(
            1,
            r#"{"id":"31","type":11,"parent_id":"20"}"#,
        ));
        state.apply(&with_threads(
            1,
            r#"{"id":"35","type":11,"parent_id":"20"}"#,
        ));
        assert_eq!(thread_ids(&state, 1), [35]);
    }

    #[test]
    fn messages_of_a_thread_are_kept_like_those_of_a_channel() {
        let mut state = State::default();
        state.apply(&with_threads(
            1,
            r#"{"id":"31","type":11,"parent_id":"20"}"#,
        ));
        state.apply(&message(31, 100, "in the thread"));
        assert_eq!(texts(&state, 31), ["in the thread"]);
    }
}
