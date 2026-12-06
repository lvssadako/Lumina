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

use crate::{
    keys::Step,
    sample::{self, ChannelId},
};

/// Longest navigation history kept in either direction. Going back further than
/// this would need a very long session; the limit only bounds memory.
const MAX_HISTORY: usize = 100;

/// Identifies a server in the list. Opaque to the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ServerId(pub u64);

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

/// Everything the window shows apart from the theme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shell {
    user: User,
    servers: Vec<Server>,
    /// The channel last open in each server. A server not in here shows its
    /// first channel.
    channels: HashMap<ServerId, ChannelId>,
    nav: Navigator,
}

impl Shell {
    /// A shell filled with made-up data, to be replaced by the real thing once
    /// Lumina can sign in. The names are invented and refer to nobody.
    pub(crate) fn preview() -> Self {
        let server = |id, name: &str, unread, mentions| Server {
            id: ServerId(id),
            name: name.to_owned(),
            unread,
            mentions,
        };
        Self {
            user: User {
                name: "Preview User".to_owned(),
                presence: Presence::Online,
            },
            servers: vec![
                server(1, "Lumina Lounge", true, 2),
                server(2, "Rust Café", true, 0),
                server(3, "Pixel Garden", false, 0),
                server(4, "Late Night Radio", true, 11),
                server(5, "Tabletop Club", false, 0),
                server(6, "Study Hall", false, 0),
                server(7, "Photo Walk", true, 0),
                server(8, "Open Source Hub", false, 0),
            ],
            channels: HashMap::new(),
            nav: Navigator::new(Page::Home),
        }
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
    pub(crate) fn channel(&self, server: ServerId) -> ChannelId {
        self.channels
            .get(&server)
            .copied()
            .or_else(|| sample::channels().first().map(|channel| channel.id))
            .unwrap_or(ChannelId(0))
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
        if sample::channel_by_id(channel).is_none() {
            return Err(UnknownPlace::Channel(channel));
        }
        self.channels.insert(server, channel);
        Ok(())
    }

    /// The channel before or after the one open, in the server being shown,
    /// going round. `None` when no server is being shown.
    pub(crate) fn adjacent_channel(&self, step: Step) -> Option<(ServerId, ChannelId)> {
        let Page::Server(server) = self.page() else {
            return None;
        };
        let channels = sample::channels();
        let here = channels
            .iter()
            .position(|channel| channel.id == self.channel(server))
            .unwrap_or(0);
        let there = match step {
            Step::Next => (here + 1) % channels.len(),
            Step::Previous => (here + channels.len() - 1) % channels.len(),
        };
        Some((server, channels[there].id))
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
        Ok(())
    }

    /// Moves to the next status. In the preview this is the whole feature:
    /// nothing is sent anywhere.
    pub(crate) fn cycle_presence(&mut self) {
        self.user.presence = self.user.presence.next();
    }

    pub(crate) fn back(&mut self) {
        self.nav.back();
    }

    pub(crate) fn forward(&mut self) {
        self.nav.forward();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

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
        let mut shell = Shell::preview();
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
        let mut shell = Shell::preview();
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
        let mut shell = Shell::preview();
        let first = Page::Server(shell.servers()[0].id);
        let last = Page::Server(shell.servers().last().unwrap().id);
        shell.open(Page::Settings).unwrap();
        assert_eq!(shell.adjacent(Step::Next), first);
        assert_eq!(shell.adjacent(Step::Previous), last);
    }

    #[test]
    fn an_empty_rail_only_has_home() {
        let mut shell = Shell::preview();
        shell.servers.clear();
        for step in [Step::Next, Step::Previous] {
            assert_eq!(shell.adjacent(step), Page::Home);
        }
    }

    #[test]
    fn each_server_remembers_its_own_channel() {
        let mut shell = Shell::preview();
        let (a, b) = (ServerId(1), ServerId(2));
        let first = sample::channels()[0].id;
        let other = sample::channels()[2].id;
        assert_eq!(shell.channel(a), first, "the first one until chosen");
        assert_eq!(shell.select_channel(a, other), Ok(()));
        assert_eq!(shell.channel(a), other);
        assert_eq!(shell.channel(b), first, "other servers are not affected");
        // Choosing a channel does not move to the server by itself.
        assert_eq!(shell.page(), Page::Home);
    }

    #[test]
    fn only_real_servers_and_channels_can_be_selected() {
        let mut shell = Shell::preview();
        let before = shell.clone();
        assert_eq!(
            shell.select_channel(ServerId(999), sample::channels()[0].id),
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
        let mut shell = Shell::preview();
        // Not on a server: nothing to move through.
        assert_eq!(shell.adjacent_channel(Step::Next), None);
        shell.open(Page::Settings).unwrap();
        assert_eq!(shell.adjacent_channel(Step::Previous), None);

        shell.open(Page::Server(ServerId(3))).unwrap();
        let ids: Vec<ChannelId> = sample::channels().iter().map(|c| c.id).collect();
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
        let mut shell = Shell::preview();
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
        let shell = Shell::preview();
        let ids: HashSet<_> = shell.servers().iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), shell.servers().len(), "ids are unique");
        assert!(shell.servers().len() >= 6, "enough to need scrolling");
        assert!(shell.servers().iter().any(|s| s.unread));
        assert!(shell.servers().iter().any(|s| s.mentions > 0));
        assert!(shell.servers().iter().all(|s| s.initials() != "?"));
        assert_ne!(shell.user().name, "");
        assert_eq!(shell.page(), Page::Home);
    }
}
