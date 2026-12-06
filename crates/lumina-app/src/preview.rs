//! Made-up servers, channels and messages, so that a theme can be judged on
//! something that looks like a conversation.
//!
//! **None of this is real.** The people, the places and the words are invented
//! and refer to nobody. They are written as the events the gateway would send
//! (a ready message, a server with its channels, messages) and go through the
//! same [`State`](lumina_discord::State) that real data will, so the window
//! cannot tell the difference. It exists until Lumina can connect to Discord
//! (not built yet, see ADR 0003); the window says so wherever it shows it.

#[cfg(test)]
use lumina_discord::State;
use lumina_discord::{
    Channel, ChannelKind, Embed, Guild, Message, Reaction, ReactionEmoji, Reply, Snowflake,
    Timestamp, User,
    gateway::{Event, Ready},
};

use crate::shell::{ChannelId, Shell};

/// The name of the person using the preview.
pub(crate) const USER_NAME: &str = "Preview User";

/// The id of the person using the preview.
const USER_ID: u64 = 1000;

/// The servers, top to bottom in the rail.
const SERVERS: [&str; 8] = [
    "Lumina Lounge",
    "Rust Café",
    "Pixel Garden",
    "Late Night Radio",
    "Tabletop Club",
    "Study Hall",
    "Photo Walk",
    "Open Source Hub",
];

/// The people who talk, with their ids.
const PEOPLE: [(&str, u64); 4] = [
    ("Mira", 1001),
    ("Tobias", 1002),
    ("Ana", 1003),
    ("Kenji", 1004),
];

/// What a channel is: its number inside the server, its name and the category
/// it sits in (0 is "Community", 1 is "Hangout").
struct Room {
    number: u64,
    name: &'static str,
    category: usize,
}

const ROOMS: [Room; 4] = [
    Room {
        number: 1,
        name: "general",
        category: 0,
    },
    Room {
        number: 2,
        name: "showcase",
        category: 0,
    },
    Room {
        number: 3,
        name: "questions",
        category: 0,
    },
    Room {
        number: 4,
        name: "off-topic",
        category: 1,
    },
];

const CATEGORIES: [&str; 2] = ["Community", "Hangout"];

/// What is new since the user last looked, as `(server, channel number,
/// mentions)`. Servers 1 to 8 are numbered from 1 in [`SERVERS`] order.
pub(crate) const UNREAD: [(u64, u64, u32); 5] =
    [(1, 1, 1), (1, 2, 1), (2, 3, 0), (4, 1, 11), (7, 2, 0)];

/// One made-up message.
struct Line {
    author: &'static str,
    /// How long before "now" it was "posted", in minutes.
    minutes_ago: i64,
    text: &'static str,
    /// It mentions the user, so it is highlighted.
    mentions_you: bool,
    /// The card Discord would have made from the link in it, if there is one.
    card: Option<Card>,
    /// Who and what it replies to, if it is a reply.
    reply: Option<(&'static str, &'static str)>,
    /// What people reacted with: the emoji and how many, and whether the user
    /// did too.
    reactions: &'static [(&'static str, u32, bool)],
}

/// A made-up link card.
struct Card {
    provider: &'static str,
    title: &'static str,
    url: &'static str,
    description: &'static str,
    footer: &'static str,
    color: u32,
}

const fn line(
    author: &'static str,
    minutes_ago: i64,
    text: &'static str,
    mentions_you: bool,
) -> Line {
    Line {
        author,
        minutes_ago,
        text,
        mentions_you,
        card: None,
        reply: None,
        reactions: &[],
    }
}

impl Line {
    /// The same line as a reply to what `author` said.
    const fn replying_to(mut self, author: &'static str, text: &'static str) -> Self {
        self.reply = Some((author, text));
        self
    }

    /// The same line with these reactions under it.
    const fn reacted(mut self, reactions: &'static [(&'static str, u32, bool)]) -> Self {
        self.reactions = reactions;
        self
    }

    /// The same line with a card under it.
    const fn with_card(mut self, card: Card) -> Self {
        self.card = Some(card);
        self
    }
}

const GENERAL: [Line; 9] = [
    line(
        "Mira",
        60,
        "Good morning, everyone! Coffee first, then the changelog.",
        false,
    ),
    line(
        "Tobias",
        57,
        "Morning. I tried the new colours last night and the evening one is lovely.",
        false,
    ),
    line(
        "Ana",
        55,
        "Agreed. The muted text is easy to read on it too, which is not always true.",
        false,
    ),
    line(
        "Kenji",
        51,
        "Quick reminder that the meetup is on **Thursday**. Bring a laptop or a notebook, whichever you prefer.",
        false,
    ),
    line(
        "Mira",
        50,
        "@Preview User you said you could show the wallpaper trick, are you still up for it?",
        true,
    ),
    line(
        "Tobias",
        48,
        "Yes please! I have a photo of a lake I have been wanting to try.",
        false,
    ),
    line(
        "Ana",
        42,
        "A long message, to see how lines wrap: the quick brown fox jumps over the lazy dog, then thinks about it for a while, and jumps back again because the first jump was not quite right.",
        false,
    ),
    line("Kenji", 31, "Back in a bit, lunch. ||It is pizza.||", false),
    line("Mira", 20, "Enjoy! We will save you a seat.", false),
];

const SHOWCASE: [Line; 5] = [
    line(
        "Ana",
        1510,
        "Finished my first theme: deep blues with a warm accent.",
        false,
    ),
    line("Tobias", 1496, "Nice. How did you pick the accent?", false).replying_to(
        "Ana",
        "Finished my first theme: deep blues with a warm accent.",
    ),
    line(
        "Ana",
        1494,
        "Took it from the sunset in the wallpaper. *Lumina* does that for you.",
        false,
    )
    .reacted(&[
        ("\u{1f305}", 4, true),
        ("\u{2728}", 2, false),
        ("\u{1f44d}", 11, false),
    ]),
    line(
        "Kenji",
        1468,
        "@Preview User this would be a good one for the gallery.",
        true,
    ),
    line(
        "Mira",
        1460,
        "> deep blues with a warm accent\nSeconded. It would be a good one for the gallery.",
        false,
    ),
];

const QUESTIONS: [Line; 3] = [
    line(
        "Tobias",
        4304,
        "Is there a way to make the panels less see-through?",
        false,
    ),
    line(
        "Kenji",
        4301,
        "Two ways:\n- set `glass = false` in the theme's effects\n- or choose a darker wallpaper",
        false,
    ),
    line("Tobias", 4300, "That did it, thank you.", false),
];

const OFF_TOPIC: [Line; 2] = [
    line(
        "Mira",
        8604,
        "Anyone else watching the clouds today? https://example.com/clouds",
        false,
    )
    .with_card(Card {
        provider: "Example",
        title: "Reading the sky",
        url: "https://example.com/clouds",
        description: "**Cumulus** are the fluffy ones; *cirrus* are the thin ones high above them.",
        footer: "A made-up page, to show a link card",
        color: 0x004F_7FD1,
    }),
    line(
        "Ana",
        8600,
        "Yes, they are doing something wonderful over the hills.",
        false,
    ),
];

/// The talk under "general", in its own thread.
const INTROS_LINES: [Line; 3] = [
    line(
        "Mira",
        5200,
        "New here? Say hello and tell us what you make.",
        false,
    ),
    line(
        "Kenji",
        5100,
        "Hello! I paint wallpapers and turn them into themes.",
        false,
    ),
    line(
        "Ana",
        5000,
        "Welcome, Kenji. The showcase channel is a good place for them.",
        false,
    ),
];

/// The first post of the forum.
const DARK_MODE_LINES: [Line; 2] = [
    line(
        "Tobias",
        3000,
        "Could the member list follow the theme's raised plates?",
        false,
    ),
    line(
        "Mira",
        2900,
        "Good idea, it is the one part that looks flat.",
        false,
    ),
];

/// The id of a server in the preview.
pub(crate) const fn server_number(index: usize) -> u64 {
    index as u64 + 1
}

fn id(number: u64) -> Snowflake {
    // Every number made here is above zero.
    Snowflake::new(number).unwrap_or_else(|| unreachable!("preview ids are never zero"))
}

fn user(name: &str, number: u64) -> User {
    User {
        id: id(number),
        username: name.to_lowercase(),
        global_name: Some(name.to_owned()),
        avatar: None,
        bot: false,
    }
}

/// The id of channel `room` of server `server`.
pub(crate) const fn channel_number(server: u64, room: u64) -> u64 {
    server * 100 + room
}

fn lines(room: u64) -> &'static [Line] {
    match room {
        1 => &GENERAL,
        2 => &SHOWCASE,
        3 => &QUESTIONS,
        4 => &OFF_TOPIC,
        _ => &[],
    }
}

/// The number of the thread under "general" and of the forum, inside a server
/// (see [`thread_number`]).
const INTROS: u64 = 60;
const FORUM: u64 = 70;
/// The posts of the forum.
const POST_DARK_MODE: u64 = 71;
const POST_WALLPAPERS: u64 = 72;

/// The id of a thread, or of the forum, of server `server`.
pub(crate) const fn thread_number(server: u64, which: u64) -> u64 {
    server * 100 + which
}

fn channel(
    number: u64,
    kind: ChannelKind,
    name: &str,
    parent: Option<u64>,
    position: i32,
) -> Channel {
    Channel {
        id: id(number),
        kind,
        name: Some(name.to_owned()),
        parent_id: parent.map(id),
        position,
        recipients: Vec::new(),
        last_message_id: None,
        archived: false,
    }
}

fn guild(server: u64, name: &str) -> Guild {
    let category = |index: usize| server * 100 + 90 + index as u64;
    let mut channels = Vec::new();
    for (index, name) in CATEGORIES.iter().enumerate() {
        channels.push(channel(
            category(index),
            ChannelKind::Category,
            name,
            None,
            i32::try_from(index).unwrap_or(0),
        ));
    }
    for room in &ROOMS {
        channels.push(channel(
            channel_number(server, room.number),
            ChannelKind::Text,
            room.name,
            Some(category(room.category)),
            i32::try_from(room.number).unwrap_or(0),
        ));
    }
    // A voice channel: the window lists text channels only, for now.
    channels.push(channel(
        server * 100 + 50,
        ChannelKind::Voice,
        "Lounge",
        Some(category(1)),
        0,
    ));
    // A forum: its posts are threads, and so is the talk under "general".
    channels.push(channel(
        thread_number(server, FORUM),
        ChannelKind::Forum,
        "ideas",
        Some(category(0)),
        9,
    ));
    let under = |number, name, parent| channel(number, ChannelKind::Thread, name, Some(parent), 0);
    let forum = thread_number(server, FORUM);
    let threads = vec![
        under(
            thread_number(server, POST_WALLPAPERS),
            "Share your wallpaper setups",
            forum,
        ),
        under(
            thread_number(server, POST_DARK_MODE),
            "Dark mode for the member list?",
            forum,
        ),
        under(
            thread_number(server, INTROS),
            "welcome and introductions",
            channel_number(server, 1),
        ),
    ];
    Guild {
        id: id(server),
        name: name.to_owned(),
        icon: None,
        channels,
        threads,
    }
}

/// The events of a made-up session, as of `now`: ready, then each server, then
/// the messages of each channel.
pub(crate) fn events(now: Timestamp) -> Vec<Event> {
    let me = user(USER_NAME, USER_ID);
    let mut events = vec![Event::Ready(Box::new(Ready {
        user: me.clone(),
        session_id: "preview".to_owned(),
        resume_url: None,
        guilds: (0..SERVERS.len())
            .map(|index| id(server_number(index)))
            .collect(),
        // The servers follow as events of their own, as a bot's do.
        described: Vec::new(),
        direct: Vec::new(),
    }))];
    for (index, name) in SERVERS.iter().enumerate() {
        events.push(Event::GuildCreate(Box::new(guild(
            server_number(index),
            name,
        ))));
    }
    for index in 0..SERVERS.len() {
        let server = server_number(index);
        // What is said where: a key for the ids of the messages, the channel and
        // the lines.
        let mut talk: Vec<(u64, u64, &'static [Line])> = ROOMS
            .iter()
            .map(|room| {
                (
                    room.number,
                    channel_number(server, room.number),
                    lines(room.number),
                )
            })
            .collect();
        talk.push((6, thread_number(server, INTROS), &INTROS_LINES));
        talk.push((7, thread_number(server, POST_DARK_MODE), &DARK_MODE_LINES));
        for (key, channel, list) in talk {
            for (count, line) in list.iter().enumerate() {
                let number = server * 1_000_000 + key * 1_000 + count as u64 + 1;
                let person = |name: &str| {
                    PEOPLE
                        .iter()
                        .copied()
                        .find(|(known, _)| *known == name)
                        .unwrap_or(("Mira", 1001))
                };
                let (author, author_number) = person(line.author);
                events.push(Event::MessageCreate(Box::new(Message {
                    id: id(number),
                    channel_id: id(channel),
                    guild_id: Some(id(server)),
                    author: user(author, author_number),
                    content: line.text.to_owned(),
                    timestamp: Timestamp::from_unix_seconds(
                        now.unix_seconds() - line.minutes_ago * 60,
                    ),
                    mentions: if line.mentions_you {
                        vec![me.clone()]
                    } else {
                        Vec::new()
                    },
                    mention_everyone: false,
                    kind: if line.reply.is_some() { 19 } else { 0 },
                    edited: None,
                    reactions: line
                        .reactions
                        .iter()
                        .map(|(emoji, count, mine)| Reaction {
                            emoji: ReactionEmoji {
                                id: None,
                                name: Some((*emoji).to_owned()),
                            },
                            count: *count,
                            me: *mine,
                        })
                        .collect(),
                    reply: line.reply.map(|(name, text)| {
                        let (name, number) = person(name);
                        Reply {
                            author: user(name, number),
                            content: text.to_owned(),
                            has_files: false,
                        }
                    }),
                    attachments: Vec::new(),
                    embeds: line
                        .card
                        .iter()
                        .map(|card| Embed {
                            title: Some(card.title.to_owned()),
                            url: Some(card.url.to_owned()),
                            description: Some(card.description.to_owned()),
                            provider: Some(card.provider.to_owned()),
                            footer: Some(card.footer.to_owned()),
                            color: Some(card.color),
                            ..Embed::default()
                        })
                        .collect(),
                })));
            }
        }
    }
    events
}

/// Marks what is new in the made-up session, as it starts out, and nothing
/// else: the history that arrived as events to fill the lists does not count
/// as new. `shell` must already know the servers.
pub(crate) fn mark_unread(shell: &mut Shell) {
    shell.clear_unread();
    for (server, room, mentions) in UNREAD {
        shell.set_unread(ChannelId(channel_number(server, room)), mentions);
    }
}

/// The state and the shell of a made-up session, as of `now`: every event
/// applied the way real ones are, and what is new marked.
#[cfg(test)]
pub(crate) fn start(now: Timestamp) -> (State, Shell) {
    let mut state = State::default();
    for event in events(now) {
        state.apply(&event);
    }
    let mut shell = Shell::new();
    shell.sync(&state);
    mark_unread(&mut shell);
    (state, shell)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn now() -> Timestamp {
        "2026-12-06T10:30:00Z".parse().unwrap()
    }

    fn state() -> State {
        let mut state = State::default();
        for event in events(now()) {
            state.apply(&event);
        }
        state
    }

    #[test]
    fn the_session_starts_with_ready_and_every_server_follows() {
        let events = events(now());
        assert!(matches!(events[0], Event::Ready(_)));
        let servers = events
            .iter()
            .filter(|event| matches!(event, Event::GuildCreate(_)))
            .count();
        assert_eq!(servers, SERVERS.len());
        // Servers come before the messages that belong to them.
        let first_message = events
            .iter()
            .position(|event| matches!(event, Event::MessageCreate(_)))
            .unwrap();
        assert_eq!(first_message, 1 + SERVERS.len());
    }

    #[test]
    fn the_state_ends_up_with_every_server_channel_and_message() {
        let state = state();
        assert_eq!(
            state.me().map(lumina_discord::User::display_name),
            Some(USER_NAME)
        );
        assert_eq!(state.guilds().len(), SERVERS.len());
        let per_server: usize = ROOMS
            .iter()
            .map(|room| lines(room.number).len())
            .sum::<usize>()
            + INTROS_LINES.len()
            + DARK_MODE_LINES.len();
        assert_eq!(state.stored_messages(), per_server * SERVERS.len());
        for guild in state.guilds() {
            let readable = guild
                .ordered_channels()
                .into_iter()
                .filter(|channel| channel.kind.has_messages())
                .count();
            assert_eq!(readable, ROOMS.len(), "{}", guild.name);
            for channel in guild.channels.iter().filter(|c| c.kind.has_messages()) {
                assert!(state.messages(channel.id).count() > 0, "{:?}", channel.name);
            }
            // The forum has no messages, its posts are threads: two, and one
            // more under "general". Two of the three have something said.
            assert_eq!(guild.threads.len(), 3, "{}", guild.name);
            let said = guild
                .threads
                .iter()
                .filter(|thread| state.messages(thread.id).count() > 0)
                .count();
            assert_eq!(said, 2, "{}", guild.name);
            assert_eq!(
                guild
                    .channels
                    .iter()
                    .filter(|channel| channel.kind == ChannelKind::Forum)
                    .count(),
                1
            );
        }
    }

    #[test]
    fn every_id_is_unique_where_it_has_to_be() {
        let events = events(now());
        let mut guilds = HashSet::new();
        let mut channels = HashSet::new();
        let mut messages = HashSet::new();
        for event in &events {
            match event {
                Event::GuildCreate(guild) => {
                    assert!(guilds.insert(guild.id), "{}", guild.name);
                    for channel in guild.channels.iter().chain(&guild.threads) {
                        assert!(channels.insert(channel.id), "{:?}", channel.name);
                    }
                }
                Event::MessageCreate(message) => {
                    assert!(messages.insert(message.id), "{}", message.content);
                    assert!(channels.contains(&message.channel_id));
                }
                _ => {}
            }
        }
    }

    #[test]
    fn what_is_new_points_at_channels_that_exist() {
        let state = state();
        for (server, room, _) in UNREAD {
            let guild = state.guild(id(server)).unwrap();
            let channel = id(channel_number(server, room));
            assert!(
                guild.channels.iter().any(|c| c.id == channel),
                "{server} {room}"
            );
        }
        let servers: HashSet<u64> = UNREAD.iter().map(|(server, _, _)| *server).collect();
        assert!(servers.len() < SERVERS.len(), "some servers are all read");
        assert!(UNREAD.iter().any(|(_, _, mentions)| *mentions > 0));
    }

    #[test]
    fn every_message_is_complete_and_the_set_has_something_to_show_off() {
        let state = state();
        let me = state.me().unwrap().id;
        let all: Vec<&Message> = state
            .guilds()
            .iter()
            .flat_map(|guild| guild.channels.iter())
            .flat_map(|channel| state.messages(channel.id))
            .collect();
        for message in &all {
            assert_ne!(message.author.display_name(), "");
            assert_ne!(message.content, "");
            assert!(message.timestamp <= now(), "{}", message.content);
        }
        assert!(all.iter().any(|m| m.mentions(me)), "a highlighted message");
        assert!(
            all.iter().any(|m| m.content.chars().count() > 120),
            "a long message, to see wrapping"
        );
        // A mention says so in its text, so the highlight is not a surprise.
        for message in all.iter().filter(|m| m.mentions(me)) {
            assert!(
                message.content.contains("@Preview User"),
                "{}",
                message.content
            );
        }
        // Reactions, to see how they look, one of them the user's own.
        let reactions: Vec<&lumina_discord::Reaction> =
            all.iter().flat_map(|message| &message.reactions).collect();
        assert!(reactions.len() > 1, "reactions");
        assert!(reactions.iter().any(|reaction| reaction.me));
        assert!(reactions.iter().any(|reaction| !reaction.me));
        // A reply, to see how one looks: to someone who said it.
        assert!(
            all.iter()
                .any(|m| m.kind == 19 && m.reply.as_ref().is_some_and(|r| !r.content.is_empty())),
            "a reply"
        );
        // A link card, to see how one looks: it has words, and a title that
        // leads to a web address.
        let cards: Vec<&lumina_discord::Embed> =
            all.iter().flat_map(|message| &message.embeds).collect();
        assert!(!cards.is_empty(), "a link card");
        for card in cards {
            assert!(card.has_text());
            assert!(crate::markdown::is_web_address(
                card.url.as_deref().unwrap_or_default()
            ));
        }
        // Several days, so that the time text has more than one form.
        let oldest = all.iter().map(|m| m.timestamp).min().unwrap();
        assert!(now().day() - oldest.day() >= 5);
    }

    #[test]
    fn channel_names_are_what_a_person_would_type() {
        for room in &ROOMS {
            assert!(
                room.name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-'),
                "{}",
                room.name
            );
            assert!(room.category < CATEGORIES.len());
            assert!(!lines(room.number).is_empty(), "{}", room.name);
        }
    }

    #[test]
    fn an_unknown_room_has_no_lines() {
        assert!(lines(0).is_empty());
        assert!(lines(99).is_empty());
    }
}
