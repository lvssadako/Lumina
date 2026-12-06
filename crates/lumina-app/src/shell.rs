//! What the application window is showing, as plain data.
//!
//! The server list, the signed-in user and the navigation history live here, with
//! no toolkit types, so that their rules can be tested without opening a window.
//! The view only reads this and sends messages that change it.
//!
//! Until Lumina can connect to Discord (ADR 0003 decides how; it is not built
//! yet) the data is a **preview**: made-up servers and a made-up user, so that
//! the layout and the themes can be seen and used. Nothing here claims to be a real account.

use std::collections::HashMap;

use lumina_discord::{Channel, ChannelKind, Guild, State};

use crate::keys::Step;

/// Longest navigation history kept in either direction. Going back further than
/// this would need a very long session; the limit only bounds memory.
const MAX_HISTORY: usize = 100;

/// What the user bar says when nobody is signed in.
const NOBODY: &str = "Not signed in";

/// Identifies a server in the list. Opaque to the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ServerId(pub u64);

/// Identifies a channel. Opaque to the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ChannelId(pub u64);

/// A server the user has joined, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Server {
    pub id: ServerId,
    pub name: String,
    /// Something new was posted since the user last looked.
    pub unread: bool,
    /// Times the user was mentioned since they last looked.
    pub mentions: u32,
}

impl Server {
    /// Up to two letters to draw in place of an icon: the first letters of the
    /// first two words, or the first two letters of a single word.
    pub(crate) fn initials(&self) -> String {
        let mut words = self.name.split_whitespace();
        let Some(first) = words.next() else {
            return "?".to_owned();
        };
        let letters: String = match words.next() {
            Some(second) => first
                .chars()
                .take(1)
                .chain(second.chars().take(1))
                .collect(),
            None => first.chars().take(2).collect(),
        };
        letters.to_uppercase()
    }
}

/// The most threads the sidebar lists under one channel; a line says how many
/// more there are.
pub(crate) const MAX_THREADS_LISTED: usize = 8;

/// A text channel, or a thread, as the sidebar lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChannelEntry {
    pub id: ChannelId,
    pub name: String,
    /// A thread, listed under the channel it belongs to.
    pub thread: bool,
}

/// A direct message or group conversation, as the Home sidebar lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectEntry {
    pub id: ChannelId,
    pub name: String,
}

/// One line of the channel list of a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Entry {
    /// A category, which groups the channels under it.
    Heading(String),
    Channel(ChannelEntry),
    /// A forum, which has no messages of its own: its posts follow it as
    /// threads.
    Forum(String),
    /// How many threads of the channel above are not listed.
    More(usize),
}

/// How the user shows up to others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Presence {
    Online,
    Idle,
    DoNotDisturb,
    Invisible,
}

impl Presence {
    /// The status after this one when cycling through them all.
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::Online => Self::Idle,
            Self::Idle => Self::DoNotDisturb,
            Self::DoNotDisturb => Self::Invisible,
            Self::Invisible => Self::Online,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Online => "Online",
            Self::Idle => "Idle",
            Self::DoNotDisturb => "Do not disturb",
            Self::Invisible => "Invisible",
        }
    }
}

/// The person using the application, as the user bar shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct User {
    pub name: String,
    pub presence: Presence,
}

/// A place the main area can show. Each navigation button leads to one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// The landing page, with the direct messages.
    Home,
    /// One server.
    Server(ServerId),
    /// Appearance and the other settings.
    Settings,
}

/// Where the user has been, with back and forward like a browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Navigator {
    current: Page,
    back: Vec<Page>,
    forward: Vec<Page>,
}

impl Navigator {
    pub(crate) const fn new(start: Page) -> Self {
        Self {
            current: start,
            back: Vec::new(),
            forward: Vec::new(),
        }
    }

    pub(crate) const fn current(&self) -> Page {
        self.current
    }

    pub(crate) fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub(crate) fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Opens `page`. Going to the page already shown changes nothing; going
    /// anywhere else forgets what could have been gone forward to.
    pub(crate) fn go(&mut self, page: Page) {
        if page == self.current {
            return;
        }
        self.back.push(self.current);
        if self.back.len() > MAX_HISTORY {
            self.back.remove(0);
        }
        self.forward.clear();
        self.current = page;
    }

    pub(crate) fn back(&mut self) {
        if let Some(previous) = self.back.pop() {
            self.forward.push(self.current);
            self.current = previous;
        }
    }

    pub(crate) fn forward(&mut self) {
        if let Some(next) = self.forward.pop() {
            self.back.push(self.current);
            self.current = next;
        }
    }
}

/// The page asked for does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("there is no server with id {0:?} in the list")]
pub(crate) struct UnknownServer(pub ServerId);

/// The server or channel asked for does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum UnknownPlace {
    #[error("there is no server with id {0:?} in the list")]
    Server(ServerId),
    #[error("there is no channel with id {0:?}")]
    Channel(ChannelId),
}

/// Everything the window shows apart from the theme and the data itself
/// (servers, channels and messages live in [`State`]): where the user is, what
/// they have not read and what they chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shell {
    user: User,
    servers: Vec<Server>,
    /// The channel list of each server, as the sidebar shows it.
    entries: HashMap<ServerId, Vec<Entry>>,
    /// Channels with something the user has not looked at, and how many of the
    /// new messages mention them.
    unread: HashMap<ChannelId, u32>,
    /// The channel last open in each server. A server not in here shows its
    /// first channel.
    channels: HashMap<ServerId, ChannelId>,
    /// The direct conversations, the one with the newest message first.
    direct: Vec<DirectEntry>,
    /// The conversation open on Home, if the user chose one.
    home_channel: Option<ChannelId>,
    /// Whether a conversation has something new, and how many new messages
    /// there are: what the Home button in the rail shows.
    home_unread: (bool, u32),
    nav: Navigator,
}

impl Shell {
    /// A shell that knows nothing yet: nobody signed in, no servers.
    pub(crate) fn new() -> Self {
        Self {
            user: User {
                name: NOBODY.to_owned(),
                presence: Presence::Online,
            },
            servers: Vec::new(),
            entries: HashMap::new(),
            unread: HashMap::new(),
            channels: HashMap::new(),
            direct: Vec::new(),
            home_channel: None,
            home_unread: (false, 0),
            nav: Navigator::new(Page::Home),
        }
    }

    /// Brings the lists in line with `data`: who is signed in, the servers and
    /// their channels. What the user chose and has not read is kept for the
    /// channels that still exist.
    pub(crate) fn sync(&mut self, data: &State) {
        data.me()
            .map_or(NOBODY, |me| me.display_name())
            .clone_into(&mut self.user.name);
        self.servers = data
            .guilds()
            .iter()
            .map(|guild| Server {
                id: ServerId(guild.id.get()),
                name: guild.name.clone(),
                unread: false,
                mentions: 0,
            })
            .collect();
        self.entries = data
            .guilds()
            .iter()
            .map(|guild| {
                let mut entries: Vec<Entry> = Vec::new();
                for channel in guild.ordered_channels() {
                    let name = channel.name.clone().unwrap_or_default();
                    if channel.kind == ChannelKind::Category {
                        entries.push(Entry::Heading(name));
                    } else if channel.kind.has_messages() {
                        entries.push(Entry::Channel(ChannelEntry {
                            id: ChannelId(channel.id.get()),
                            name,
                            thread: false,
                        }));
                        Self::push_threads(&mut entries, guild, channel);
                    } else if channel.kind == ChannelKind::Forum
                        && guild.threads_of(channel.id).next().is_some()
                    {
                        entries.push(Entry::Forum(name));
                        Self::push_threads(&mut entries, guild, channel);
                    }
                }
                // A category with no channel we can show is left out.
                let mut shown = Vec::with_capacity(entries.len());
                while let Some(entry) = entries.pop() {
                    let empty_heading = matches!(entry, Entry::Heading(_))
                        && !matches!(shown.last(), Some(Entry::Channel(_) | Entry::Forum(_)));
                    if !empty_heading {
                        shown.push(entry);
                    }
                }
                shown.reverse();
                (ServerId(guild.id.get()), shown)
            })
            .collect();
        self.direct = Self::direct_entries(data);
        let known = |channel: &ChannelId, entries: &HashMap<ServerId, Vec<Entry>>| {
            entries
                .values()
                .flatten()
                .any(|entry| matches!(entry, Entry::Channel(known) if known.id == *channel))
        };
        let entries = &self.entries;
        let direct = &self.direct;
        self.unread.retain(|channel, _| {
            known(channel, entries) || direct.iter().any(|d| d.id == *channel)
        });
        if self
            .home_channel
            .is_some_and(|open| !self.direct.iter().any(|d| d.id == open))
        {
            self.home_channel = None;
        }
        self.channels.retain(|server, channel| {
            entries.get(server).is_some_and(|list| {
                list.iter()
                    .any(|entry| matches!(entry, Entry::Channel(known) if known.id == *channel))
            })
        });
        self.refresh_flags();
    }

    /// Lists the active threads under `channel`, newest first, as many as
    /// [`MAX_THREADS_LISTED`] and a line for the rest.
    fn push_threads(entries: &mut Vec<Entry>, guild: &Guild, channel: &Channel) {
        let mut threads = guild.threads_of(channel.id);
        for thread in threads.by_ref().take(MAX_THREADS_LISTED) {
            entries.push(Entry::Channel(ChannelEntry {
                id: ChannelId(thread.id.get()),
                name: thread.name.clone().unwrap_or_default(),
                thread: true,
            }));
        }
        let more = threads.count();
        if more > 0 {
            entries.push(Entry::More(more));
        }
    }

    fn direct_entries(data: &State) -> Vec<DirectEntry> {
        data.direct()
            .iter()
            .map(|channel| DirectEntry {
                id: ChannelId(channel.id.get()),
                name: channel.display_name(),
            })
            .collect()
    }

    /// Brings the list of direct conversations in line with `data`, and nothing
    /// else: a new message there moves its conversation to the top, which is
    /// no reason to rebuild the lists of every server.
    pub(crate) fn sync_direct(&mut self, data: &State) {
        self.direct = Self::direct_entries(data);
        if self
            .home_channel
            .is_some_and(|open| !self.direct.iter().any(|d| d.id == open))
        {
            self.home_channel = None;
        }
        self.refresh_flags();
    }

    /// Marks what the user has not looked at on the servers in the rail and on
    /// Home.
    fn refresh_flags(&mut self) {
        self.home_unread = self
            .direct
            .iter()
            .filter_map(|entry| self.unread.get(&entry.id))
            .fold((false, 0), |(_, total), count| (true, total + count));
        for server in &mut self.servers {
            let (mut unread, mut mentions) = (false, 0);
            for entry in self.entries.get(&server.id).into_iter().flatten() {
                if let Entry::Channel(channel) = entry
                    && let Some(count) = self.unread.get(&channel.id)
                {
                    unread = true;
                    mentions += count;
                }
            }
            server.unread = unread;
            server.mentions = mentions;
        }
    }

    /// The channel the user is looking at: the one open in the server shown, or
    /// the conversation open on Home.
    fn viewing(&self) -> Option<ChannelId> {
        match self.page() {
            Page::Server(server) => self.channel(server),
            Page::Home => self.home_channel,
            Page::Settings => None,
        }
    }

    /// The user is looking at a channel, so it has nothing unread any more.
    fn mark_seen(&mut self) {
        if let Some(channel) = self.viewing()
            && self.unread.remove(&channel).is_some()
        {
            self.refresh_flags();
        }
    }

    /// A message arrived in `channel`. Unless the user is looking at that channel
    /// it becomes unread, counting `mentions_you` if it is for them.
    pub(crate) fn note_message(&mut self, channel: ChannelId, mentions_you: bool) {
        let known = self
            .entries
            .values()
            .flatten()
            .any(|entry| matches!(entry, Entry::Channel(known) if known.id == channel))
            || self.direct.iter().any(|entry| entry.id == channel);
        if !known || self.viewing() == Some(channel) {
            return;
        }
        *self.unread.entry(channel).or_insert(0) += u32::from(mentions_you);
        self.refresh_flags();
    }

    /// Marks `channel` as having `mentions` unread mentions, as the preview
    /// starts out. Nothing happens for a channel that does not exist.
    pub(crate) fn set_unread(&mut self, channel: ChannelId, mentions: u32) {
        let known = self
            .entries
            .values()
            .flatten()
            .any(|entry| matches!(entry, Entry::Channel(known) if known.id == channel));
        if known {
            self.unread.insert(channel, mentions);
            self.refresh_flags();
        }
    }

    /// Forgets everything marked as new: the user has read it all.
    pub(crate) fn clear_unread(&mut self) {
        self.unread.clear();
        self.refresh_flags();
    }

    /// Whether `channel` has something the user has not looked at.
    pub(crate) fn is_unread(&self, channel: ChannelId) -> bool {
        self.unread.contains_key(&channel)
    }

    /// The direct conversations, the one with the newest message first.
    pub(crate) fn direct(&self) -> &[DirectEntry] {
        &self.direct
    }

    /// The conversation open on Home, if the user chose one.
    pub(crate) const fn home_channel(&self) -> Option<ChannelId> {
        self.home_channel
    }

    /// The name of the conversation open on Home.
    pub(crate) fn home_channel_name(&self) -> Option<&str> {
        let open = self.home_channel?;
        self.direct
            .iter()
            .find(|entry| entry.id == open)
            .map(|entry| entry.name.as_str())
    }

    /// Whether a direct conversation has something new, and how many new
    /// messages there are in them.
    pub(crate) const fn home_unread(&self) -> (bool, u32) {
        self.home_unread
    }

    /// Opens the direct conversation `channel` on Home. Showing Home is a
    /// separate step ([`open`](Self::open)).
    ///
    /// # Errors
    ///
    /// Returns [`UnknownPlace::Channel`] if there is no such conversation;
    /// nothing changes.
    pub(crate) fn select_direct(&mut self, channel: ChannelId) -> Result<(), UnknownPlace> {
        if !self.direct.iter().any(|entry| entry.id == channel) {
            return Err(UnknownPlace::Channel(channel));
        }
        self.home_channel = Some(channel);
        self.mark_seen();
        Ok(())
    }

    /// The channel list of `server`.
    pub(crate) fn entries(&self, server: ServerId) -> &[Entry] {
        self.entries.get(&server).map_or(&[], Vec::as_slice)
    }

    /// The channels of `server`, without the headings.
    fn channel_entries(&self, server: ServerId) -> impl Iterator<Item = &ChannelEntry> {
        self.entries(server).iter().filter_map(|entry| match entry {
            Entry::Channel(channel) => Some(channel),
            Entry::Heading(_) | Entry::Forum(_) | Entry::More(_) => None,
        })
    }

    /// Whether the channel open in `server` is a thread.
    pub(crate) fn channel_is_thread(&self, server: ServerId) -> bool {
        self.channel(server).is_some_and(|open| {
            self.channel_entries(server)
                .any(|channel| channel.id == open && channel.thread)
        })
    }

    /// The name of the channel open in `server`.
    pub(crate) fn channel_name(&self, server: ServerId) -> Option<&str> {
        let open = self.channel(server)?;
        self.channel_entries(server)
            .find(|channel| channel.id == open)
            .map(|channel| channel.name.as_str())
    }

    pub(crate) const fn user(&self) -> &User {
        &self.user
    }

    pub(crate) fn servers(&self) -> &[Server] {
        &self.servers
    }

    pub(crate) fn server(&self, id: ServerId) -> Option<&Server> {
        self.servers.iter().find(|server| server.id == id)
    }

    pub(crate) const fn page(&self) -> Page {
        self.nav.current()
    }

    /// The channel open in `server`: the last one chosen there, else the first.
    /// `None` for a server with no channel that can be shown.
    pub(crate) fn channel(&self, server: ServerId) -> Option<ChannelId> {
        self.channels.get(&server).copied().or_else(|| {
            self.channel_entries(server)
                .next()
                .map(|channel| channel.id)
        })
    }

    /// Makes `channel` the one open in `server`. Opening the server is a
    /// separate step ([`open`](Self::open)).
    ///
    /// # Errors
    ///
    /// Returns [`UnknownPlace`] if there is no such server or channel; nothing
    /// changes.
    pub(crate) fn select_channel(
        &mut self,
        server: ServerId,
        channel: ChannelId,
    ) -> Result<(), UnknownPlace> {
        if self.server(server).is_none() {
            return Err(UnknownPlace::Server(server));
        }
        if !self
            .channel_entries(server)
            .any(|known| known.id == channel)
        {
            return Err(UnknownPlace::Channel(channel));
        }
        self.channels.insert(server, channel);
        self.mark_seen();
        Ok(())
    }

    /// The channel before or after the one open, in the server being shown,
    /// going round. `None` when no server is being shown or it has no channel.
    pub(crate) fn adjacent_channel(&self, step: Step) -> Option<(ServerId, ChannelId)> {
        let Page::Server(server) = self.page() else {
            return None;
        };
        let channels: Vec<ChannelId> = self.channel_entries(server).map(|c| c.id).collect();
        let open = self.channel(server)?;
        let here = channels.iter().position(|id| *id == open).unwrap_or(0);
        let there = match step {
            Step::Next => (here + 1) % channels.len(),
            Step::Previous => (here + channels.len() - 1) % channels.len(),
        };
        Some((server, channels[there]))
    }

    /// The page before or after the current one in the rail: Home, then the
    /// servers from top to bottom, going round. From Settings, which is not in
    /// the rail, it is counted from Home.
    pub(crate) fn adjacent(&self, step: Step) -> Page {
        let places = self.servers.len() + 1;
        let here = match self.page() {
            Page::Server(id) => self
                .servers
                .iter()
                .position(|server| server.id == id)
                .map_or(0, |index| index + 1),
            Page::Home | Page::Settings => 0,
        };
        let there = match step {
            Step::Next => (here + 1) % places,
            Step::Previous => (here + places - 1) % places,
        };
        match there.checked_sub(1) {
            None => Page::Home,
            Some(index) => Page::Server(self.servers[index].id),
        }
    }

    pub(crate) fn can_go_back(&self) -> bool {
        self.nav.can_go_back()
    }

    pub(crate) fn can_go_forward(&self) -> bool {
        self.nav.can_go_forward()
    }

    /// Opens `page`.
    ///
    /// # Errors
    ///
    /// Returns [`UnknownServer`] if the page is a server that is not in the
    /// list; the current page is kept.
    pub(crate) fn open(&mut self, page: Page) -> Result<(), UnknownServer> {
        if let Page::Server(id) = page
            && self.server(id).is_none()
        {
            return Err(UnknownServer(id));
        }
        self.nav.go(page);
        self.mark_seen();
        Ok(())
    }

    /// Moves to the next status. In the preview this is the whole feature:
    /// nothing is sent anywhere.
    pub(crate) fn cycle_presence(&mut self) {
        self.user.presence = self.user.presence.next();
    }

    pub(crate) fn back(&mut self) {
        self.nav.back();
        self.mark_seen();
    }

    pub(crate) fn forward(&mut self) {
        self.nav.forward();
        self.mark_seen();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use lumina_discord::gateway::Event;

    use super::*;
    use crate::preview::{channel_number, server_number};

    fn now() -> lumina_discord::Timestamp {
        "2026-12-06T10:30:00Z".parse().unwrap()
    }

    /// The made-up session: the state and the shell built from it.
    fn session() -> (State, Shell) {
        crate::preview::start(now())
    }

    fn preview() -> Shell {
        session().1
    }

    /// The channels of `server`, in the order the sidebar lists them.
    fn channels_of(shell: &Shell, server: ServerId) -> Vec<ChannelId> {
        shell.channel_entries(server).map(|c| c.id).collect()
    }

    fn server(id: u64, name: &str) -> Server {
        Server {
            id: ServerId(id),
            name: name.to_owned(),
            unread: false,
            mentions: 0,
        }
    }

    #[test]
    fn initials_come_from_the_first_two_words_or_the_first_two_letters() {
        assert_eq!(server(1, "Rust Café").initials(), "RC");
        assert_eq!(server(1, "  open   source hub ").initials(), "OS");
        assert_eq!(server(1, "Radio").initials(), "RA");
        assert_eq!(server(1, "x").initials(), "X");
        assert_eq!(server(1, "élan vital").initials(), "ÉV");
        // Nothing to draw: a placeholder rather than an empty icon.
        assert_eq!(server(1, "").initials(), "?");
        assert_eq!(server(1, "   ").initials(), "?");
    }

    #[test]
    fn back_and_forward_walk_the_history_like_a_browser() {
        let mut nav = Navigator::new(Page::Home);
        assert!(!nav.can_go_back() && !nav.can_go_forward());

        nav.go(Page::Server(ServerId(1)));
        nav.go(Page::Settings);
        assert_eq!(nav.current(), Page::Settings);
        assert!(nav.can_go_back() && !nav.can_go_forward());

        nav.back();
        assert_eq!(nav.current(), Page::Server(ServerId(1)));
        nav.back();
        assert_eq!(nav.current(), Page::Home);
        assert!(!nav.can_go_back() && nav.can_go_forward());
        // Back at the start does nothing.
        nav.back();
        assert_eq!(nav.current(), Page::Home);

        nav.forward();
        nav.forward();
        assert_eq!(nav.current(), Page::Settings);
        nav.forward();
        assert_eq!(nav.current(), Page::Settings);
    }

    #[test]
    fn going_somewhere_new_forgets_the_forward_pages() {
        let mut nav = Navigator::new(Page::Home);
        nav.go(Page::Settings);
        nav.back();
        assert!(nav.can_go_forward());

        nav.go(Page::Server(ServerId(3)));
        assert!(!nav.can_go_forward());
        nav.back();
        assert_eq!(
            nav.current(),
            Page::Home,
            "settings is no longer in the history"
        );
    }

    #[test]
    fn opening_the_current_page_again_adds_no_history() {
        let mut nav = Navigator::new(Page::Home);
        nav.go(Page::Home);
        assert!(!nav.can_go_back());
        nav.go(Page::Settings);
        nav.go(Page::Settings);
        nav.back();
        assert_eq!(nav.current(), Page::Home);
        assert!(!nav.can_go_back());
    }

    #[test]
    fn history_is_bounded() {
        let mut nav = Navigator::new(Page::Home);
        for i in 0..(MAX_HISTORY as u64 * 3) {
            nav.go(Page::Server(ServerId(i)));
        }
        assert_eq!(nav.back.len(), MAX_HISTORY);
        // The oldest pages are the ones lost.
        assert_ne!(nav.back.first(), Some(&Page::Home));
    }

    #[test]
    fn a_server_must_exist_to_be_opened() {
        let mut shell = preview();
        assert_eq!(
            shell.open(Page::Server(ServerId(999))),
            Err(UnknownServer(ServerId(999)))
        );
        assert_eq!(shell.page(), Page::Home, "the page is kept");
        assert!(!shell.can_go_back(), "and nothing is added to the history");

        assert_eq!(shell.open(Page::Server(ServerId(2))), Ok(()));
        assert_eq!(shell.page(), Page::Server(ServerId(2)));
        assert_eq!(shell.server(ServerId(2)).unwrap().name, "Rust Café");
    }

    #[test]
    fn the_rail_goes_round_from_home_through_every_server() {
        let mut shell = preview();
        let ids: Vec<ServerId> = shell.servers().iter().map(|s| s.id).collect();
        assert!(ids.len() >= 3);

        // Forwards: Home, every server in order, and Home again.
        let mut visited = vec![shell.page()];
        for _ in 0..=ids.len() {
            let next = shell.adjacent(Step::Next);
            shell.open(next).unwrap();
            visited.push(shell.page());
        }
        let mut expected = vec![Page::Home];
        expected.extend(ids.iter().copied().map(Page::Server));
        expected.push(Page::Home);
        assert_eq!(visited, expected);

        // Backwards from Home gives the last server, then the one before.
        assert_eq!(
            shell.adjacent(Step::Previous),
            Page::Server(*ids.last().unwrap())
        );
        shell.open(Page::Server(ids[1])).unwrap();
        assert_eq!(shell.adjacent(Step::Previous), Page::Server(ids[0]));
        shell.open(Page::Server(ids[0])).unwrap();
        assert_eq!(shell.adjacent(Step::Previous), Page::Home);
    }

    #[test]
    fn settings_counts_as_home_for_the_rail() {
        let mut shell = preview();
        let first = Page::Server(shell.servers()[0].id);
        let last = Page::Server(shell.servers().last().unwrap().id);
        shell.open(Page::Settings).unwrap();
        assert_eq!(shell.adjacent(Step::Next), first);
        assert_eq!(shell.adjacent(Step::Previous), last);
    }

    #[test]
    fn an_empty_rail_only_has_home() {
        let mut shell = preview();
        shell.servers.clear();
        for step in [Step::Next, Step::Previous] {
            assert_eq!(shell.adjacent(step), Page::Home);
        }
    }

    #[test]
    fn each_server_remembers_its_own_channel() {
        let mut shell = preview();
        let (a, b) = (ServerId(1), ServerId(2));
        let first = channels_of(&shell, a)[0];
        let other = channels_of(&shell, a)[2];
        assert_eq!(shell.channel(a), Some(first), "the first one until chosen");
        assert_eq!(shell.select_channel(a, other), Ok(()));
        assert_eq!(shell.channel(a), Some(other));
        assert_eq!(
            shell.channel(b),
            Some(channels_of(&shell, b)[0]),
            "other servers are not affected"
        );
        // Choosing a channel does not move to the server by itself.
        assert_eq!(shell.page(), Page::Home);
    }

    #[test]
    fn only_real_servers_and_channels_can_be_selected() {
        let mut shell = preview();
        let before = shell.clone();
        assert_eq!(
            shell.select_channel(ServerId(999), channels_of(&shell, ServerId(1))[0]),
            Err(UnknownPlace::Server(ServerId(999)))
        );
        assert_eq!(
            shell.select_channel(ServerId(1), ChannelId(999)),
            Err(UnknownPlace::Channel(ChannelId(999)))
        );
        assert_eq!(shell, before, "nothing changed");
    }

    #[test]
    fn channels_go_round_in_the_server_being_shown() {
        let mut shell = preview();
        // Not on a server: nothing to move through.
        assert_eq!(shell.adjacent_channel(Step::Next), None);
        shell.open(Page::Settings).unwrap();
        assert_eq!(shell.adjacent_channel(Step::Previous), None);

        shell.open(Page::Server(ServerId(3))).unwrap();
        let ids = channels_of(&shell, ServerId(3));
        assert_eq!(
            shell.adjacent_channel(Step::Next),
            Some((ServerId(3), ids[1]))
        );
        assert_eq!(
            shell.adjacent_channel(Step::Previous),
            Some((ServerId(3), *ids.last().unwrap())),
            "from the first, backwards goes to the last"
        );
        shell
            .select_channel(ServerId(3), *ids.last().unwrap())
            .unwrap();
        assert_eq!(
            shell.adjacent_channel(Step::Next),
            Some((ServerId(3), ids[0])),
            "from the last, forwards goes to the first"
        );
    }

    #[test]
    fn the_status_cycles_through_all_four_and_comes_back() {
        let mut shell = preview();
        let start = shell.user().presence;
        let mut seen = vec![start];
        for _ in 0..3 {
            shell.cycle_presence();
            seen.push(shell.user().presence);
        }
        let distinct: HashSet<_> = seen.iter().map(|p| p.label()).collect();
        assert_eq!(distinct.len(), 4, "{seen:?}");
        shell.cycle_presence();
        assert_eq!(shell.user().presence, start);
    }

    #[test]
    fn the_preview_is_well_formed() {
        let shell = preview();
        let ids: HashSet<_> = shell.servers().iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), shell.servers().len(), "ids are unique");
        assert!(shell.servers().len() >= 6, "enough to need scrolling");
        assert!(shell.servers().iter().any(|s| s.unread));
        assert!(shell.servers().iter().any(|s| !s.unread));
        assert!(shell.servers().iter().any(|s| s.mentions > 0));
        assert!(shell.servers().iter().all(|s| s.initials() != "?"));
        assert_eq!(shell.user().name, crate::preview::USER_NAME);
        assert_eq!(shell.page(), Page::Home);
    }

    #[test]
    fn the_preview_marks_what_the_made_up_data_says_is_new() {
        let shell = preview();
        for (server, room, mentions) in crate::preview::UNREAD {
            assert!(shell.is_unread(ChannelId(channel_number(server, room))));
            assert!(shell.server(ServerId(server)).unwrap().unread);
            assert!(shell.server(ServerId(server)).unwrap().mentions >= mentions);
        }
        // Server 4 has eleven mentions waiting in one channel.
        assert_eq!(shell.server(ServerId(4)).unwrap().mentions, 11);
        assert!(!shell.server(ServerId(3)).unwrap().unread);
        assert_eq!(shell.server(ServerId(3)).unwrap().mentions, 0);
    }

    #[test]
    fn a_shell_that_knows_nothing_says_nobody_is_signed_in() {
        let shell = Shell::new();
        assert_eq!(shell.user().name, NOBODY);
        assert_eq!(shell.servers(), []);
        assert_eq!(shell.page(), Page::Home);
        assert_eq!(shell.adjacent(Step::Next), Page::Home);
        assert_eq!(shell.channel(ServerId(1)), None);
        assert_eq!(shell.entries(ServerId(1)), []);
    }

    #[test]
    fn the_sidebar_lists_categories_with_their_text_channels_only() {
        let shell = preview();
        let names: Vec<String> = shell
            .entries(ServerId(1))
            .iter()
            .map(|entry| match entry {
                Entry::Heading(name) => format!("# {name}"),
                Entry::Channel(channel) if channel.thread => format!("  {}", channel.name),
                Entry::Channel(channel) => channel.name.clone(),
                Entry::Forum(name) => format!("{name} (forum)"),
                Entry::More(count) => format!("  +{count}"),
            })
            .collect();
        // The voice channel is not listed, and nothing is left under "Hangout"
        // but the one text channel in it. The forum and the thread under
        // "general" are, with the posts of the forum.
        assert_eq!(
            names,
            [
                "# Community",
                "general",
                "  welcome and introductions",
                "showcase",
                "questions",
                "ideas (forum)",
                "  Share your wallpaper setups",
                "  Dark mode for the member list?",
                "# Hangout",
                "off-topic"
            ]
        );
    }

    #[test]
    fn a_category_with_nothing_to_show_is_left_out() {
        let (mut state, mut shell) = session();
        let text = r#"{"op":0,"s":9,"t":"GUILD_CREATE","d":{"id":"50","name":"Quiet",
            "channels":[{"id":"501","type":4,"name":"Empty"},
                        {"id":"502","type":2,"name":"Voice","parent_id":"501"},
                        {"id":"503","type":4,"name":"Full"},
                        {"id":"504","type":0,"name":"talk","parent_id":"503"}]}}"#;
        let Ok(lumina_discord::gateway::Incoming::Dispatch { event, .. }) =
            lumina_discord::gateway::parse(text)
        else {
            panic!("not an event");
        };
        state.apply(&event);
        shell.sync(&state);
        assert_eq!(
            shell.entries(ServerId(50)),
            [
                Entry::Heading("Full".to_owned()),
                Entry::Channel(ChannelEntry {
                    id: ChannelId(504),
                    name: "talk".to_owned(),
                    thread: false,
                })
            ]
        );
    }

    /// Applies a gateway message to the state and brings the shell in line.
    fn feed(state: &mut State, shell: &mut Shell, name: &str, data: &str) {
        let text = format!(r#"{{"op":0,"s":9,"t":"{name}","d":{data}}}"#);
        let Ok(lumina_discord::gateway::Incoming::Dispatch { event, .. }) =
            lumina_discord::gateway::parse(&text)
        else {
            panic!("not an event");
        };
        state.apply(&event);
        shell.sync(state);
    }

    /// What the sidebar of `server` says, one line per entry.
    fn lines_of(shell: &Shell, server: u64) -> Vec<String> {
        shell
            .entries(ServerId(server))
            .iter()
            .map(|entry| match entry {
                Entry::Heading(name) => format!("# {name}"),
                Entry::Channel(channel) if channel.thread => format!("  {}", channel.name),
                Entry::Channel(channel) => channel.name.clone(),
                Entry::Forum(name) => format!("{name} (forum)"),
                Entry::More(count) => format!("  +{count}"),
            })
            .collect()
    }

    const THREADED: &str = r#"{"id":"9060","name":"Threaded",
        "channels":[{"id":"9601","type":4,"name":"Talk"},
                    {"id":"9602","type":0,"name":"chat","parent_id":"9601"},
                    {"id":"9603","type":15,"name":"ideas","parent_id":"9601"},
                    {"id":"9604","type":15,"name":"quiet-forum","parent_id":"9601"},
                    {"id":"9605","type":4,"name":"Only a forum"},
                    {"id":"9606","type":15,"name":"posts","parent_id":"9605"},
                    {"id":"9607","type":4,"name":"Only an empty forum"},
                    {"id":"9608","type":15,"name":"nothing","parent_id":"9607"}],
        "threads":[{"id":"9701","type":11,"name":"plans","parent_id":"9602"},
                   {"id":"9702","type":11,"name":"a post","parent_id":"9603"},
                   {"id":"9703","type":11,"name":"under a hidden channel","parent_id":"9999"},
                   {"id":"9704","type":11,"name":"another post","parent_id":"9606"}]}"#;

    #[test]
    fn threads_are_listed_under_their_channel_and_a_forum_only_when_it_has_posts() {
        let (mut state, mut shell) = session();
        feed(&mut state, &mut shell, "GUILD_CREATE", THREADED);
        assert_eq!(
            lines_of(&shell, 9060),
            [
                "# Talk",
                "chat",
                "  plans",
                "ideas (forum)",
                "  a post",
                "# Only a forum",
                "posts (forum)",
                "  another post",
            ]
        );
        // A thread under a channel that is not listed is not listed.
        assert!(!channels_of(&shell, ServerId(9060)).contains(&ChannelId(9703)));
    }

    #[test]
    fn a_channel_lists_a_few_threads_and_counts_the_rest() {
        let (mut state, mut shell) = session();
        let many: Vec<String> = (1..=MAX_THREADS_LISTED + 3)
            .map(|n| {
                format!(
                    r#"{{"id":"{}","type":11,"name":"t{n}","parent_id":"9072"}}"#,
                    9800 + n
                )
            })
            .collect();
        let guild = format!(
            r#"{{"id":"9070","name":"Busy","channels":[{{"id":"9072","type":0,"name":"chat"}}],
                "threads":[{}]}}"#,
            many.join(",")
        );
        feed(&mut state, &mut shell, "GUILD_CREATE", &guild);
        let lines = lines_of(&shell, 9070);
        assert_eq!(lines.len(), 1 + MAX_THREADS_LISTED + 1);
        assert_eq!(
            lines[1],
            format!("  t{}", MAX_THREADS_LISTED + 3),
            "the newest first"
        );
        assert_eq!(lines.last().map(String::as_str), Some("  +3"));
        // One more is "1 more thread": the line only counts.
        feed(
            &mut state,
            &mut shell,
            "THREAD_DELETE",
            &format!(
                r#"{{"id":"{}","guild_id":"9070"}}"#,
                9800 + MAX_THREADS_LISTED + 3
            ),
        );
        assert_eq!(
            lines_of(&shell, 9070).last().map(String::as_str),
            Some("  +2")
        );
    }

    #[test]
    fn a_thread_can_be_opened_and_is_forgotten_when_it_is_put_away() {
        let (mut state, mut shell) = session();
        feed(&mut state, &mut shell, "GUILD_CREATE", THREADED);
        let server = ServerId(9060);
        shell.select_channel(server, ChannelId(9701)).unwrap();
        assert_eq!(shell.channel(server), Some(ChannelId(9701)));
        assert_eq!(shell.channel_name(server), Some("plans"));
        assert!(shell.channel_is_thread(server));
        shell.set_unread(ChannelId(9702), 0);
        assert!(shell.is_unread(ChannelId(9702)), "a post can be unread");
        // It is put away: the list loses it, and the open channel falls back
        // to the first of the server.
        feed(
            &mut state,
            &mut shell,
            "THREAD_UPDATE",
            r#"{"id":"9701","guild_id":"9060","type":11,"name":"plans","parent_id":"9602",
                "thread_metadata":{"archived":true}}"#,
        );
        assert!(!channels_of(&shell, server).contains(&ChannelId(9701)));
        assert_eq!(shell.channel(server), Some(ChannelId(9602)));
        assert!(
            !shell.channel_is_thread(server),
            "a channel is not a thread"
        );
        assert!(shell.select_channel(server, ChannelId(9701)).is_err());
        // A thread that is deleted takes its unread mark with it.
        feed(
            &mut state,
            &mut shell,
            "THREAD_DELETE",
            r#"{"id":"9702","guild_id":"9060"}"#,
        );
        assert!(!shell.is_unread(ChannelId(9702)));
    }

    #[test]
    fn the_keys_that_go_to_the_next_channel_visit_threads_too() {
        let (mut state, mut shell) = session();
        feed(&mut state, &mut shell, "GUILD_CREATE", THREADED);
        let server = ServerId(9060);
        shell.open(Page::Server(server)).unwrap();
        assert_eq!(shell.channel(server), Some(ChannelId(9602)));
        assert_eq!(
            shell.adjacent_channel(Step::Next),
            Some((server, ChannelId(9701)))
        );
        assert_eq!(
            shell.adjacent_channel(Step::Previous),
            Some((server, ChannelId(9704))),
            "going round"
        );
    }

    #[test]
    fn a_server_with_no_text_channel_has_no_channel_to_open() {
        let (mut state, mut shell) = session();
        let text = r#"{"op":0,"s":9,"t":"GUILD_CREATE","d":{"id":"51","name":"Voice only",
            "channels":[{"id":"511","type":2,"name":"Voice"}]}}"#;
        let Ok(lumina_discord::gateway::Incoming::Dispatch { event, .. }) =
            lumina_discord::gateway::parse(text)
        else {
            panic!("not an event");
        };
        state.apply(&event);
        shell.sync(&state);
        assert_eq!(shell.channel(ServerId(51)), None);
        assert_eq!(shell.channel_name(ServerId(51)), None);
        shell.open(Page::Server(ServerId(51))).unwrap();
        assert_eq!(shell.adjacent_channel(Step::Next), None);
        assert_eq!(shell.adjacent_channel(Step::Previous), None);
    }

    #[test]
    fn the_name_of_the_open_channel_follows_the_choice() {
        let mut shell = preview();
        let server = ServerId(2);
        assert_eq!(shell.channel_name(server), Some("general"));
        shell
            .select_channel(server, ChannelId(channel_number(2, 3)))
            .unwrap();
        assert_eq!(shell.channel_name(server), Some("questions"));
    }

    #[test]
    fn a_message_in_a_channel_nobody_is_looking_at_is_unread() {
        let mut shell = preview();
        let channel = ChannelId(channel_number(3, 2));
        assert!(!shell.is_unread(channel));
        shell.note_message(channel, false);
        assert!(shell.is_unread(channel));
        assert!(shell.server(ServerId(3)).unwrap().unread);
        assert_eq!(shell.server(ServerId(3)).unwrap().mentions, 0);
        shell.note_message(channel, true);
        shell.note_message(channel, true);
        assert_eq!(shell.server(ServerId(3)).unwrap().mentions, 2);
    }

    #[test]
    fn a_message_in_the_channel_being_looked_at_is_not_unread() {
        let mut shell = preview();
        shell.open(Page::Server(ServerId(3))).unwrap();
        let open = shell.channel(ServerId(3)).unwrap();
        shell.note_message(open, true);
        assert!(!shell.is_unread(open));
        assert!(!shell.server(ServerId(3)).unwrap().unread);
        // Another channel of the same server is not being looked at.
        let other = ChannelId(channel_number(3, 2));
        shell.note_message(other, false);
        assert!(shell.is_unread(other));
    }

    #[test]
    fn a_message_while_in_settings_or_home_is_unread_even_in_the_open_channel() {
        let mut shell = preview();
        let channel = shell.channel(ServerId(3)).unwrap();
        shell.open(Page::Settings).unwrap();
        shell.note_message(channel, false);
        assert!(shell.is_unread(channel));
    }

    #[test]
    fn a_message_for_a_channel_we_do_not_know_is_ignored() {
        let mut shell = preview();
        let before = shell.clone();
        shell.note_message(ChannelId(999_999), true);
        shell.set_unread(ChannelId(999_999), 5);
        assert_eq!(shell, before);
    }

    #[test]
    fn looking_at_a_channel_clears_what_was_unread_in_it_only() {
        let mut shell = preview();
        // Server 1 has general and showcase unread.
        let (general, showcase) = (
            ChannelId(channel_number(1, 1)),
            ChannelId(channel_number(1, 2)),
        );
        assert!(shell.is_unread(general) && shell.is_unread(showcase));
        shell.open(Page::Server(ServerId(1))).unwrap();
        assert!(!shell.is_unread(general), "the open channel was read");
        assert!(shell.is_unread(showcase), "the other one was not");
        assert!(shell.server(ServerId(1)).unwrap().unread);
        assert_eq!(shell.server(ServerId(1)).unwrap().mentions, 1);
        shell.select_channel(ServerId(1), showcase).unwrap();
        assert!(!shell.is_unread(showcase));
        assert!(!shell.server(ServerId(1)).unwrap().unread);
        assert_eq!(shell.server(ServerId(1)).unwrap().mentions, 0);
    }

    #[test]
    fn clearing_what_is_new_clears_the_rail_too() {
        let mut shell = preview();
        assert!(shell.servers().iter().any(|server| server.unread));
        shell.clear_unread();
        assert!(!shell.is_unread(ChannelId(channel_number(1, 1))));
        for server in shell.servers() {
            assert!(!server.unread, "{}", server.name);
            assert_eq!(server.mentions, 0, "{}", server.name);
        }
    }

    #[test]
    fn selecting_a_channel_of_a_server_not_shown_does_not_read_it() {
        let mut shell = preview();
        let showcase = ChannelId(channel_number(1, 2));
        shell.select_channel(ServerId(1), showcase).unwrap();
        assert!(shell.is_unread(showcase), "the server is not on screen");
        shell.open(Page::Server(ServerId(1))).unwrap();
        assert!(!shell.is_unread(showcase));
    }

    #[test]
    fn going_back_to_a_server_reads_its_open_channel() {
        let mut shell = preview();
        shell.open(Page::Server(ServerId(2))).unwrap();
        shell.open(Page::Settings).unwrap();
        let channel = shell.channel(ServerId(2)).unwrap();
        shell.note_message(channel, false);
        assert!(shell.is_unread(channel));
        shell.back();
        assert!(!shell.is_unread(channel));
        shell.forward();
        shell.note_message(channel, false);
        shell.back();
        assert!(!shell.is_unread(channel));
    }

    #[test]
    fn syncing_keeps_unread_and_choices_for_what_still_exists() {
        let (mut state, mut shell) = session();
        let showcase = ChannelId(channel_number(1, 2));
        shell
            .select_channel(ServerId(2), ChannelId(channel_number(2, 3)))
            .unwrap();
        // A new server arrives.
        let Event::GuildCreate(guild) = crate::preview::events(now())
            .into_iter()
            .find(|e| matches!(e, Event::GuildCreate(g) if g.id.get() == 3))
            .unwrap()
        else {
            panic!("not a server");
        };
        let mut other = (*guild).clone();
        other.id = lumina_discord::Snowflake::new(77).unwrap();
        other.name = "Newcomer".to_owned();
        other.channels.clear();
        state.apply(&Event::GuildCreate(Box::new(other)));
        shell.sync(&state);
        assert_eq!(shell.servers().len(), 9);
        assert!(shell.is_unread(showcase));
        assert_eq!(
            shell.channel(ServerId(2)),
            Some(ChannelId(channel_number(2, 3)))
        );
        assert_eq!(shell.channel(ServerId(77)), None);
    }

    #[test]
    fn syncing_forgets_unread_and_choices_for_what_is_gone() {
        let (mut state, mut shell) = session();
        shell
            .select_channel(ServerId(2), ChannelId(channel_number(2, 3)))
            .unwrap();
        assert!(shell.is_unread(ChannelId(channel_number(2, 3))));
        // A new session starts from nothing.
        let ready = crate::preview::events(now()).into_iter().next().unwrap();
        state.apply(&ready);
        shell.sync(&state);
        assert_eq!(shell.servers(), []);
        assert!(!shell.is_unread(ChannelId(channel_number(2, 3))));
        assert_eq!(shell.channel(ServerId(2)), None);
        assert_eq!(shell.user().name, crate::preview::USER_NAME);
    }

    #[test]
    fn server_numbers_match_the_rail_order() {
        let shell = preview();
        for (index, server) in shell.servers().iter().enumerate() {
            assert_eq!(server.id, ServerId(server_number(index)));
        }
    }

    /// A state with these direct conversations (by id), newest first.
    fn with_conversations(ids: &[u64]) -> State {
        let channels: Vec<String> = ids
            .iter()
            .map(|id| {
                format!(
                    r#"{{"id":"{id}","type":1,"last_message_id":"{id}",
                        "recipients":[{{"id":"1{id}","username":"person {id}"}}]}}"#
                )
            })
            .collect();
        let text = format!(
            r#"{{"op":0,"s":1,"t":"READY","d":{{"user":{{"id":"7","username":"me"}},
                "session_id":"s","guilds":[],"private_channels":[{}]}}}}"#,
            channels.join(",")
        );
        let Ok(lumina_discord::gateway::Incoming::Dispatch { event, .. }) =
            lumina_discord::gateway::parse(&text)
        else {
            panic!("not an event");
        };
        let mut state = State::default();
        let _ = state.apply(&event);
        state
    }

    #[test]
    fn a_conversation_is_chosen_from_the_list_and_forgotten_when_it_leaves_it() {
        let mut shell = Shell::new();
        shell.sync(&with_conversations(&[5, 6]));
        let names: Vec<&str> = shell.direct().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["person 6", "person 5"], "newest first");
        assert_eq!(shell.home_channel(), None);

        assert_eq!(
            shell.select_direct(ChannelId(404)),
            Err(UnknownPlace::Channel(ChannelId(404)))
        );
        assert_eq!(shell.home_channel(), None, "nothing changed");
        shell.select_direct(ChannelId(5)).unwrap();
        assert_eq!(shell.home_channel(), Some(ChannelId(5)));
        assert_eq!(shell.home_channel_name(), Some("person 5"));

        // The conversation goes away: so does the choice.
        shell.sync_direct(&with_conversations(&[6]));
        assert_eq!(shell.home_channel(), None);
        assert_eq!(shell.home_channel_name(), None);
    }

    #[test]
    fn unread_conversations_light_up_home_and_are_cleared_by_looking() {
        let mut shell = Shell::new();
        shell.sync(&with_conversations(&[5, 6]));
        shell.note_message(ChannelId(5), true);
        shell.note_message(ChannelId(5), true);
        shell.note_message(ChannelId(6), true);
        shell.note_message(ChannelId(404), true); // not listed: ignored
        assert_eq!(shell.home_unread(), (true, 3));
        assert!(shell.is_unread(ChannelId(5)));
        shell.select_direct(ChannelId(5)).unwrap();
        // Choosing it is not looking at it until Home is the page.
        shell.open(Page::Home).unwrap();
        shell.select_direct(ChannelId(5)).unwrap();
        assert_eq!(shell.home_unread(), (true, 1));
        // Something new in the one on screen is not unread.
        shell.note_message(ChannelId(5), true);
        assert!(!shell.is_unread(ChannelId(5)));
        // The unread of a conversation that left the list is forgotten.
        shell.sync(&with_conversations(&[5]));
        assert_eq!(shell.home_unread(), (false, 0));
    }
}
