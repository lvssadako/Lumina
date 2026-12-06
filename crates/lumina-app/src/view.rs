//! Drawing the window: server rail, sidebar with the user bar, and the main area.
//!
//! Everything here reads the [`App`] and builds widgets; nothing decides what
//! happens. Colours and shapes come from the [`Look`].

use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Font, Length, Padding,
    border::Radius,
    font::{self, Weight},
    widget::{
        Column, button, checkbox, column, container, image, mouse_area, rich_text, row, scrollable,
        space, span, stack, text, text::IntoFragment, text_input,
    },
};
use lumina_core::ExtensionId;
use lumina_discord::{
    Access, Message as Chat, ReactionEmoji, Snowflake, Timestamp, cdn::ImageUrl, login::Method,
    write::MAX_MESSAGE_CHARS,
};
use lumina_theme::{InstalledTheme, Scheme};

use crate::{
    account::{self, SignIn},
    app::{App, Earlier, Message, PluginAccent, now},
    body::{Card, Chip, Lookup, body},
    compose::{self, Purpose},
    import::State,
    keys,
    live::Status as ChatStatus,
    look::{Control, Look, Surface, color},
    markdown::{self, Block, Kind, Run},
    own_account::{Field, Step, Typed},
    pictures,
    plugin_run::{Status as PluginStatus, is_offered},
    shell::{ChannelEntry, ChannelId, Entry, Page, Presence, Server, ServerId},
    when::{Local, when},
};

const RAIL_WIDTH: f32 = 76.0;
const SIDEBAR_WIDTH: f32 = 264.0;
const RAIL_BUTTON: f32 = 48.0;

fn bold() -> Font {
    Font {
        weight: Weight::Bold,
        ..Font::DEFAULT
    }
}

/// The whole window.
pub(crate) fn view(app: &App) -> Element<'_, Message> {
    let interface = row![rail(app), sidebar(app), main_area(app)];
    match app.backdrop() {
        // The wallpaper fills the window and the panels are drawn over it.
        Some(wallpaper) => stack![
            image(wallpaper.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(ContentFit::Cover),
            interface,
        ]
        .into(),
        None => interface.into(),
    }
}

// The rail: Home, then the servers.

fn rail(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let page = app.shell().page();

    let (home_unread, home_mentions) = app.shell().home_unread();
    let home = rail_entry(
        "L",
        None,
        page == Page::Home,
        home_unread,
        home_mentions,
        Message::Open(Page::Home),
        app,
    );
    let servers = column(app.shell().servers().iter().map(|server| {
        let selected = page == Page::Server(server.id);
        rail_entry(
            &server.initials(),
            app.icon(server.id),
            selected,
            server.unread,
            server.mentions,
            Message::Open(Page::Server(server.id)),
            app,
        )
    }))
    .spacing(8);

    let divider = container(space())
        .width(32)
        .height(2)
        .style(move |_| container::Style {
            background: Some(Background::Color(look.muted().scale_alpha(0.35))),
            border: Border {
                radius: Radius::new(1.0),
                ..Border::default()
            },
            ..container::Style::default()
        });

    let content = column![
        home,
        divider,
        scrollable(servers).height(Length::Fill).width(Length::Fill)
    ]
    .spacing(10)
    .align_x(Alignment::Center)
    .padding(Padding::from([12.0, 0.0]));

    container(content)
        .width(RAIL_WIDTH)
        .height(Length::Fill)
        .style(move |_| look.surface(Surface::Rail))
        .into()
}

/// One round button in the rail, with the marker on its left that says whether
/// it is open or has something new, and a badge for mentions.
fn rail_entry<'a>(
    label: &str,
    icon: Option<&image::Handle>,
    selected: bool,
    unread: bool,
    mentions: u32,
    on_press: Message,
    app: &'a App,
) -> Element<'a, Message> {
    let look = app.look();
    let marker_height = if selected {
        32.0
    } else if unread {
        8.0
    } else {
        0.0
    };
    let marker = container(space())
        .width(4)
        .height(marker_height)
        .style(move |_| container::Style {
            background: Some(Background::Color(look.text())),
            border: Border {
                radius: Radius::new(2.0).right(2.0),
                ..Border::default()
            },
            ..container::Style::default()
        });

    // The server's icon if it has one and it came, else its letters.
    let content: Element<'a, Message> = match icon {
        Some(handle) => round_picture(handle, RAIL_BUTTON),
        None => text(label.to_owned())
            .font(bold())
            .size(16)
            .width(Length::Fill)
            .height(Length::Fill)
            .center()
            .into(),
    };
    let face = button(content)
        .width(RAIL_BUTTON)
        .height(RAIL_BUTTON)
        .padding(0)
        .on_press(on_press)
        .style(move |_theme, status| look.control(Control::Rail { selected }, status));

    let button: Element<'a, Message> = if mentions > 0 {
        let badge = container(text(mentions_label(mentions)).size(11).font(bold()))
            .padding(Padding::from([1.0, 5.0]))
            .style(move |_| look.surface(Surface::Badge));
        stack![
            face,
            container(badge)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::End)
                .align_y(Alignment::End)
        ]
        .into()
    } else {
        face.into()
    };

    row![
        container(marker)
            .height(RAIL_BUTTON)
            .align_y(Alignment::Center),
        container(button).width(Length::Fill).center_x(Length::Fill),
    ]
    .width(Length::Fill)
    .into()
}

fn mentions_label(mentions: u32) -> String {
    if mentions > 99 {
        "99+".to_owned()
    } else {
        mentions.to_string()
    }
}

// The sidebar: what is inside the current page, and the user bar.

fn sidebar(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let (title, body) = match app.shell().page() {
        Page::Home => ("Direct messages".to_owned(), direct_list(app)),
        Page::Server(id) => (
            app.shell()
                .server(id)
                .map_or_else(|| "Unknown server".to_owned(), |s| s.name.clone()),
            channel_list(app, id),
        ),
        Page::Settings => ("Settings".to_owned(), settings_menu(app)),
    };

    let header = container(text(title).font(bold()).size(15))
        .padding(Padding::from([16.0, 16.0]))
        .width(Length::Fill);

    container(column![
        header,
        container(body).height(Length::Fill).width(Length::Fill),
        user_bar(app)
    ])
    .width(SIDEBAR_WIDTH)
    .height(Length::Fill)
    .style(move |_| look.surface(Surface::Sidebar))
    .into()
}

/// The direct conversations, one button each, newest first; or why there are none.
fn direct_list(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let shell = app.shell();
    if shell.direct().is_empty() {
        return note(
            if is_own(app) {
                if app.live_status().is_online() {
                    "You have no direct messages."
                } else {
                    "Direct messages appear when Lumina is connected to Discord's chat."
                }
            } else if app.is_signed_in() {
                "Direct messages are not available with this sign-in."
            } else {
                "No conversations in the preview."
            },
            app,
        );
    }
    let open = shell.home_channel();
    let entries = column(shell.direct().iter().map(|entry| {
        let selected = Some(entry.id) == open;
        let unread = shell.is_unread(entry.id);
        let name = text(entry.name.as_str())
            .size(14)
            .font(if unread && !selected {
                bold()
            } else {
                Font::DEFAULT
            });
        let dot: Element<'_, Message> = if unread {
            container(space())
                .width(8)
                .height(8)
                .style(move |_| container::Style {
                    background: Some(Background::Color(look.accent())),
                    border: Border {
                        radius: Radius::new(4.0),
                        ..Border::default()
                    },
                    ..container::Style::default()
                })
                .into()
        } else {
            space().into()
        };
        button(
            row![name, space().width(Length::Fill), dot]
                .align_y(Alignment::Center)
                .spacing(8),
        )
        .width(Length::Fill)
        .padding(Padding::from([7.0, 12.0]))
        .on_press(Message::OpenDirect(entry.id))
        .style(move |_theme, status| look.control(Control::Row { selected }, status))
        .into()
    }))
    .spacing(2);
    column![
        scrollable(entries).height(Length::Fill),
        connection_note(app)
    ]
    .spacing(10)
    .padding(Padding::from([0.0, 8.0]))
    .into()
}

/// How far in a thread is listed, under its channel.
const THREAD_INDENT: f32 = 28.0;

/// A channel or a thread of a server, as the button that opens it.
fn channel_button<'a>(
    app: &'a App,
    server: ServerId,
    channel: &'a ChannelEntry,
) -> Element<'a, Message> {
    let look = app.look();
    let shell = app.shell();
    let selected = Some(channel.id) == shell.channel(server);
    let unread = shell.is_unread(channel.id);
    let name = text(if channel.thread {
        format!("↳ {}", channel.name)
    } else {
        format!("# {}", channel.name)
    })
    .size(if channel.thread { 13 } else { 14 })
    .font(if unread && !selected {
        bold()
    } else {
        Font::DEFAULT
    });
    let dot: Element<'_, Message> = if unread {
        container(space())
            .width(8)
            .height(8)
            .style(move |_| container::Style {
                background: Some(Background::Color(look.accent())),
                border: Border {
                    radius: Radius::new(4.0),
                    ..Border::default()
                },
                ..container::Style::default()
            })
            .into()
    } else {
        space().into()
    };
    button(
        row![name, space().width(Length::Fill), dot]
            .align_y(Alignment::Center)
            .spacing(8),
    )
    .width(Length::Fill)
    .padding(if channel.thread {
        Padding {
            top: 5.0,
            right: 12.0,
            bottom: 5.0,
            left: THREAD_INDENT,
        }
    } else {
        Padding::from([7.0, 12.0])
    })
    .on_press(Message::OpenChannel(server, channel.id))
    .style(move |_theme, status| look.control(Control::Row { selected }, status))
    .into()
}

/// The channels of a server, one button each, under the headings of their
/// categories; the active threads of a channel are listed under it.
fn channel_list(app: &App, server: ServerId) -> Element<'_, Message> {
    let look = app.look();
    let shell = app.shell();
    let entries = column(shell.entries(server).iter().map(|entry| {
        match entry {
            Entry::Heading(name) => container(
                text(name.to_uppercase())
                    .size(11)
                    .font(bold())
                    .color(look.muted()),
            )
            .padding(Padding::from([10.0, 12.0]))
            .into(),
            Entry::Forum(name) => {
                container(text(format!("{name} · forum")).size(13).color(look.muted()))
                    .padding(Padding::from([7.0, 12.0]))
                    .into()
            }
            Entry::More(count) => container(
                text(if *count == 1 {
                    "1 more thread".to_owned()
                } else {
                    format!("{count} more threads")
                })
                .size(12)
                .color(look.muted()),
            )
            .padding(Padding {
                top: 4.0,
                right: 12.0,
                bottom: 4.0,
                left: THREAD_INDENT,
            })
            .into(),
            Entry::Channel(channel) => channel_button(app, server, channel),
        }
    }))
    .spacing(2);
    if app.is_signed_in() && !is_own(app) {
        // The official sign-in lists the servers and nothing inside them.
        return note("Channels are not available with this sign-in.", app);
    }
    let list: Element<'_, Message> = if shell.entries(server).is_empty() {
        if is_own(app) && !app.live_status().is_online() {
            // The connection has not said which channels there are.
            space().into()
        } else {
            note("This server has no text channels.", app)
        }
    } else {
        scrollable(entries).height(Length::Fill).into()
    };
    let footer = if is_own(app) {
        connection_note(app)
    } else {
        note("These channels are made up.", app)
    };
    container(column![list, footer].spacing(10))
        .padding(Padding::from([0.0, 8.0]))
        .into()
}

/// How the connection to Discord's chat is going, in a line, for the account of
/// the session tier.
fn connection_note(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let status = app.live_status();
    let Some(words) = status.words() else {
        return space().into();
    };
    let color = if matches!(status, ChatStatus::Stopped(_)) {
        look.warning()
    } else {
        look.muted()
    };
    container(text(words).size(13).color(color))
        .padding(Padding::from([4.0, 16.0]))
        .into()
}

/// Whether the user is signed in with their own account.
fn is_own(app: &App) -> bool {
    app.access() == Some(Access::Session)
}

fn note<'a>(message: impl IntoFragment<'a>, app: &'a App) -> Element<'a, Message> {
    let look = app.look();
    container(text(message).size(13).color(look.muted()))
        .padding(Padding::from([4.0, 16.0]))
        .into()
}

fn settings_menu(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let appearance = button(text("Account and appearance").size(14))
        .width(Length::Fill)
        .padding(Padding::from([8.0, 12.0]))
        .style(move |_theme, status| look.control(Control::Row { selected: true }, status));
    container(appearance)
        .padding(Padding::from([0.0, 8.0]))
        .into()
}

fn user_bar(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let user = app.shell().user();

    let initial: String = user
        .name
        .chars()
        .take(1)
        .flat_map(char::to_uppercase)
        .collect();
    let avatar: Element<'_, Message> = match app.data().me().and_then(|me| app.avatar(me)) {
        Some(handle) => round_picture(handle, 36.0),
        None => container(
            text(initial)
                .font(bold())
                .size(15)
                .width(Length::Fill)
                .height(Length::Fill)
                .center(),
        )
        .width(36)
        .height(36)
        .style(move |_| container::Style {
            text_color: Some(
                look.surface(Surface::Badge)
                    .text_color
                    .unwrap_or(look.text()),
            ),
            background: Some(Background::Color(look.accent())),
            border: Border {
                radius: Radius::new(18.0),
                ..Border::default()
            },
            ..container::Style::default()
        })
        .into(),
    };

    let presence_color = match user.presence {
        Presence::Online => look.success(),
        Presence::Idle => look.warning(),
        Presence::DoNotDisturb => look.danger(),
        Presence::Invisible => look.muted(),
    };
    let dot = container(space())
        .width(8)
        .height(8)
        .style(move |_| container::Style {
            background: Some(Background::Color(presence_color)),
            border: Border {
                radius: Radius::new(4.0),
                ..Border::default()
            },
            ..container::Style::default()
        });

    // The status is a toy of the preview: with a real account it would look as
    // if it were sent to Discord, which it is not.
    let status: Element<'_, Message> = if app.access() == Some(Access::Session) {
        // Always on screen while the riskier tier is in use (ADR 0003).
        text("Own account (not official)")
            .size(12)
            .color(look.warning())
            .into()
    } else if app.is_signed_in() {
        text("Signed in").size(12).color(look.muted()).into()
    } else {
        button(
            row![
                dot,
                text(user.presence.label()).size(12).color(look.muted())
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding(0)
        .on_press(Message::CyclePresence)
        .style(move |_theme, _status| button::Style {
            background: None,
            text_color: look.muted(),
            ..button::Style::default()
        })
        .into()
    };
    let who = column![text(user.name.clone()).font(bold()).size(13), status]
        .spacing(2)
        .width(Length::Fill);

    let settings = button(text("⚙").size(18))
        .padding(Padding::from([4.0, 8.0]))
        .on_press(Message::Open(Page::Settings))
        .style(move |_theme, status| look.control(Control::Bar, status));

    container(
        container(
            row![avatar, who, settings]
                .spacing(10)
                .align_y(Alignment::Center),
        )
        .padding(8)
        .style(move |_| look.surface(Surface::Raised)),
    )
    .padding(8)
    .into()
}

// The main area: navigation buttons on top, then the page.

fn main_area(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let shell = app.shell();

    let title = match shell.page() {
        Page::Home => shell
            .home_channel_name()
            .map_or_else(|| "Home".to_owned(), |name| format!("@ {name}")),
        Page::Server(id) => shell.server(id).map_or_else(
            || "Unknown server".to_owned(),
            |s| match shell.channel_name(id) {
                Some(channel) => format!(
                    "{} · {} {channel}",
                    s.name,
                    if shell.channel_is_thread(id) {
                        "↳"
                    } else {
                        "#"
                    }
                ),
                None => s.name.clone(),
            },
        ),
        Page::Settings => "Settings".to_owned(),
    };

    let nav_button = |glyph: &'static str, enabled: bool, message: Message| {
        button(
            text(glyph)
                .size(22)
                .width(Length::Fill)
                .height(Length::Fill)
                .center(),
        )
        .width(36)
        .height(36)
        .padding(0)
        .on_press_maybe(enabled.then_some(message))
        .style(move |_theme, status| look.control(Control::Bar, status))
    };
    let mut bar = row![
        nav_button("‹", shell.can_go_back(), Message::Back),
        nav_button("›", shell.can_go_forward(), Message::Forward),
        text(title).font(bold()).size(15),
        space().width(Length::Fill),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .padding(Padding::from([10.0, 14.0]));
    // A theme author who saves a typo must see that it was not applied, on
    // whatever page they are looking at.
    if app.reload_error().is_some() && shell.page() != Page::Settings {
        bar = bar.push(
            button(
                text("⚠ The last change to your theme was not applied")
                    .size(13)
                    .color(look.warning()),
            )
            .padding(Padding::from([6.0, 10.0]))
            .on_press(Message::Open(Page::Settings))
            .style(move |_theme, status| look.control(Control::Bar, status)),
        );
    }

    let page: Element<'_, Message> = match shell.page() {
        Page::Home if is_own(app) && shell.home_channel().is_some() => {
            conversation(app, shell.home_channel())
        }
        Page::Home => home_page(app),
        Page::Server(id) => shell.server(id).map_or_else(
            || note("This server is not in the list.", app),
            |s| server_page(app, s),
        ),
        Page::Settings => settings_page(app),
    };

    container(column![bar, page])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| look.surface(Surface::Content))
        .into()
}

fn heading(label: &str) -> iced::widget::Text<'_> {
    text(label).font(bold()).size(26)
}

fn home_page(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let to_settings = |label: &'static str| {
        button(text(label).size(14))
            .padding(Padding::from([8.0, 16.0]))
            .on_press(Message::Open(Page::Settings))
            .style(move |_theme, status| look.control(Control::Primary, status))
    };
    let body = if is_own(app) {
        column![
            text("You are signed in with your own account")
                .font(bold())
                .size(15),
            text(
                "Lumina shows who you are, which servers you are in and, through the \
                 connection to Discord's chat, their channels, your direct messages and \
                 the messages in them. It writes only what you ask for, when you press for it."
            )
            .size(14)
            .color(look.muted()),
            to_settings("Account and themes"),
        ]
    } else if app.is_signed_in() {
        column![
            text("You are signed in").font(bold()).size(15),
            text(
                "Lumina can show who you are and which servers you are in. Channels, \
                 messages and direct messages are not available with this kind of sign-in."
            )
            .size(14)
            .color(look.muted()),
            to_settings("Account and themes"),
        ]
    } else {
        column![
            text("This is a preview").font(bold()).size(15),
            text(
                "Lumina cannot show your Discord yet. The servers and the user you see \
                 are made up, so you can try the layout and the themes."
            )
            .size(14)
            .color(look.muted()),
            to_settings(if account::available() {
                "Sign in or choose a theme"
            } else {
                "Choose a theme"
            }),
        ]
    };
    let card = container(body.spacing(12))
        .padding(20)
        .max_width(520)
        .style(move |_| look.surface(Surface::Raised));

    column![heading("Welcome to Lumina"), card]
        .spacing(20)
        .padding(Padding::from([8.0, 28.0]))
        .into()
}

/// A server of a signed-in user: the official sign-in gives its name and no
/// more, and the page says so instead of showing an empty chat.
fn official_server_page<'a>(app: &'a App, server: &'a Server) -> Element<'a, Message> {
    let look = app.look();
    let card = container(
        column![
            text(if is_own(app) {
                "No channels to show yet"
            } else {
                "Only the list of servers is available"
            })
            .font(bold())
            .size(15),
            text(if is_own(app) {
                own_server_words(app)
            } else {
                "Lumina is signed in with Discord's official APIs, which let it show \
                 that you are in this server but not read its channels or messages."
                    .to_owned()
            })
            .size(14)
            .color(look.muted()),
        ]
        .spacing(12),
    )
    .padding(20)
    .max_width(520)
    .style(move |_| look.surface(Surface::Raised));
    column![heading(&server.name), card]
        .spacing(20)
        .padding(Padding::from([8.0, 28.0]))
        .into()
}

/// What the page of a server of the session tier says when there is no channel
/// to show: the connection is not up yet, was refused, or the server has none.
fn own_server_words(app: &App) -> String {
    let status = app.live_status();
    if status.is_online() {
        "Lumina is connected to Discord's chat, but this server has no text channel \
         that it can show."
            .to_owned()
    } else {
        let what = status
            .words()
            .unwrap_or_else(|| "Lumina is not connected to Discord's chat.".to_owned());
        format!("{what} Until it is connected Lumina can only show that you are in this server.")
    }
}

fn server_page<'a>(app: &'a App, server: &'a Server) -> Element<'a, Message> {
    let own = is_own(app);
    if app.is_signed_in() && (!own || app.shell().channel(server.id).is_none()) {
        return official_server_page(app, server);
    }
    conversation(app, app.shell().channel(server.id))
}

/// The messages of the channel `open`, under a line that says whose they are, with
/// the field to write in below (which sends only for the account of the session
/// tier, once its connection is up).
fn conversation(app: &App, open: Option<ChannelId>) -> Element<'_, Message> {
    let own = is_own(app);
    let look = app.look();
    let channel = open.and_then(channel_id);

    let notice = container(
        text(if own && app.can_write() {
            "Your own account: Lumina writes only what you ask for, when you press for it: \
             a message, a reply, a reaction, an edit or a deletion. It never answers or \
             sends anything by itself."
        } else if own {
            "Your own account, read only until the connection to Discord's chat is up."
        } else {
            "Preview: these messages are made up. Lumina cannot connect to Discord yet."
        })
        .size(12)
        .color(look.muted()),
    )
    .padding(Padding::from([0.0, 20.0]));
    let problem: Element<'_, Message> = match open.and_then(|open| app.history_problem(open)) {
        Some(words) => container(
            row![
                text(format!("Earlier messages could not be read. {words}"))
                    .size(12)
                    .color(look.warning()),
                button(text("Try again").size(12))
                    .padding(Padding::from([4.0, 10.0]))
                    .on_press(Message::HistoryRetry)
                    .style(move |_theme, status| look.control(Control::Bar, status)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([0.0, 20.0]))
        .into(),
        None => space().into(),
    };

    let now = now();
    let me = app.data().me().map(|me| me.id);
    let earlier = open.map_or_else(|| space().into(), |open| earlier_row(app, open));
    let messages = scrollable(
        column![
            earlier,
            column(
                channel
                    .into_iter()
                    .flat_map(|channel| app.data().messages(channel))
                    .map(|message| message_row(app, message, now, me)),
            )
            .spacing(6)
        ]
        .spacing(6)
        .padding(Padding::from([4.0, 12.0])),
    )
    .anchor_bottom()
    .width(Length::Fill)
    .height(Length::Fill);

    column![
        notice,
        problem,
        messages,
        link_question(app),
        plugin_panels(app),
        composer_box(app)
    ]
    .spacing(6)
    .into()
}

/// How many of the 2000 characters Discord takes are left before the count is
/// shown.
const COUNT_FROM: usize = MAX_MESSAGE_CHARS - 200;

/// The emoji offered under a message that was pressed.
const QUICK_REACTIONS: [&str; 5] = [
    "\u{1f44d}",
    "\u{2764}\u{fe0f}",
    "\u{1f602}",
    "\u{1f389}",
    "\u{1f440}",
];

/// What stands under the messages: the box to write in, with what it is for and
/// what went wrong above it. Where nothing can be sent (the preview, or no
/// connection yet) it is only there so that the theme can be judged on it, and
/// says why it does nothing.
fn composer_box(app: &App) -> Element<'_, Message> {
    let look = app.look();
    if !app.can_write() {
        return container(
            text_input(
                if is_own(app) {
                    "Sending needs the connection to Discord's chat"
                } else {
                    "Messages cannot be sent in the preview"
                },
                "",
            )
            .size(14)
            .padding(Padding::from([10.0, 12.0]))
            .style(move |_theme, status| look.input(status)),
        )
        .padding(Padding::from([8.0, 16.0]))
        .into();
    }
    let composer = app.composer();
    let mut lines = column![].spacing(4);

    let purpose = match composer.purpose() {
        Purpose::Write => None,
        Purpose::Reply(message) => Some(format!(
            "Replying to {}",
            app.held_message(message)
                .map_or("a message", |held| held.author.display_name())
        )),
        Purpose::Edit(_) => Some("Editing your message".to_owned()),
    };
    if let Some(purpose) = purpose {
        lines = lines.push(
            row![
                text(purpose).size(12).color(look.muted()),
                button(text("Cancel").size(12))
                    .padding(Padding::from([2.0, 8.0]))
                    .on_press_maybe((!composer.is_locked()).then_some(Message::ComposerCancelled))
                    .style(move |_theme, status| look.control(Control::Bar, status)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    if let Some(problem) = composer.problem() {
        lines = lines.push(text(problem.to_owned()).size(12).color(look.warning()));
    }

    let mut field = text_input(
        match composer.purpose() {
            Purpose::Write => "Write a message",
            Purpose::Reply(_) => "Write your reply",
            Purpose::Edit(_) => "Change your message",
        },
        composer.text(),
    )
    .id(compose::FIELD)
    .size(14)
    .padding(Padding::from([10.0, 12.0]))
    .style(move |_theme, status| look.input(status));
    if !composer.is_locked() {
        field = field
            .on_input(|text| Message::ComposerEdited(Typed::new(text)))
            .on_submit(Message::ComposerSubmitted);
    }
    let send = button(
        text(if composer.is_locked() {
            "Sending\u{2026}"
        } else if matches!(composer.purpose(), Purpose::Edit(_)) {
            "Save"
        } else {
            "Send"
        })
        .size(14),
    )
    .padding(Padding::from([9.0, 14.0]))
    .on_press_maybe((!composer.is_busy()).then_some(Message::ComposerSubmitted))
    .style(move |_theme, status| look.control(Control::Primary, status));
    let mut input = row![field].spacing(8).align_y(Alignment::Center);
    if composer.length() >= COUNT_FROM {
        input = input.push(
            text(format!("{} / {MAX_MESSAGE_CHARS}", composer.length()))
                .size(12)
                .color(if composer.length() > MAX_MESSAGE_CHARS {
                    look.warning()
                } else {
                    look.muted()
                }),
        );
    }
    lines = lines.push(input.push(send));
    container(lines).padding(Padding::from([8.0, 16.0])).into()
}

/// What can be done with the message that was pressed: answer it, react to it,
/// and, if it is the account's own, edit or delete it (which asks first).
fn message_actions<'a>(app: &'a App, message: &'a Chat) -> Element<'a, Message> {
    let look = app.look();
    let idle = !app.composer().is_busy();
    let small = |label: &'static str, press: Message| {
        button(text(label).size(12))
            .padding(Padding::from([3.0, 8.0]))
            .on_press_maybe(idle.then_some(press))
            .style(move |_theme, status| look.control(Control::Bar, status))
    };
    if app.composer().deleting() == Some(message.id) {
        return row![
            text("Delete this message? It cannot be undone.").size(12),
            button(text("Delete").size(12))
                .padding(Padding::from([3.0, 10.0]))
                .on_press_maybe(idle.then_some(Message::DeleteConfirmed))
                .style(move |_theme, status| look.control(Control::Primary, status)),
            small("Keep it", Message::DeleteDeclined),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into();
    }
    let mut actions = row![small("Reply", Message::ReplyChosen(message.id))]
        .spacing(4)
        .align_y(Alignment::Center);
    for emoji in QUICK_REACTIONS {
        actions = actions.push(small(
            emoji,
            Message::ReactionPressed(
                message.id,
                ReactionEmoji {
                    id: None,
                    name: Some(emoji.to_owned()),
                },
            ),
        ));
    }
    if app.is_yours(message) {
        actions = actions
            .push(small("Edit", Message::EditChosen(message.id)))
            .push(small("Delete", Message::DeleteAsked(message.id)));
    }
    actions.wrap().into()
}

/// The question that stands above the message box after a link in a message
/// was clicked: where it goes, in full, and whether to open it. Nothing a
/// message says is opened without it.
fn link_question(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let Some(address) = app.link_asked() else {
        return space().into();
    };
    // The whole address is shown, wrapped, so that nothing is hidden at its end.
    container(
        column![
            text("Open this link in your browser?").size(13),
            text(address.to_owned()).size(12).color(look.muted()),
            row![
                button(text("Open").size(12))
                    .padding(Padding::from([4.0, 12.0]))
                    .on_press(Message::LinkOpen)
                    .style(move |_theme, status| look.control(Control::Primary, status)),
                button(text("Cancel").size(12))
                    .padding(Padding::from([4.0, 12.0]))
                    .on_press(Message::LinkDismissed)
                    .style(move |_theme, status| look.control(Control::Bar, status)),
            ]
            .spacing(8),
        ]
        .spacing(4),
    )
    .padding(Padding::from([8.0, 12.0]))
    .width(Length::Fill)
    .style(move |_| look.surface(Surface::Raised))
    .into()
}

/// The panels of the plugins that run, above the message box: one muted line
/// each, in the plugin's name. What a plugin says is only text, and bounded.
fn plugin_panels(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let panels = app.plugin_panels();
    if panels.is_empty() {
        return space().into();
    }
    container(
        column(panels.into_iter().map(|(name, said)| {
            let said: String = said.chars().take(400).collect();
            text(format!("{name}: {said}"))
                .size(12)
                .color(look.muted())
                .into()
        }))
        .spacing(2),
    )
    .padding(Padding::from([0.0, 20.0]))
    .into()
}

/// What stands above the first message: the way to older ones, or why there are
/// none to ask for.
fn earlier_row(app: &App, channel: ChannelId) -> Element<'_, Message> {
    let look = app.look();
    let line = |words: String| -> Element<'_, Message> {
        container(text(words).size(12).color(look.muted()))
            .padding(Padding::from([4.0, 8.0]))
            .into()
    };
    let ask = |label: &'static str| -> Element<'_, Message> {
        button(text(label).size(12))
            .padding(Padding::from([4.0, 10.0]))
            .on_press(Message::LoadEarlier)
            .style(move |_theme, status| look.control(Control::Bar, status))
            .into()
    };
    match app.earlier(channel) {
        Earlier::Nothing => space().into(),
        Earlier::Offer => ask("Load earlier messages"),
        Earlier::Loading => line("Loading earlier messages…".to_owned()),
        Earlier::Failed(words) => column![
            text(format!("Earlier messages could not be read. {words}"))
                .size(12)
                .color(look.warning()),
            ask("Try again"),
        ]
        .spacing(4)
        .into(),
        Earlier::Start => line("This is the start of the conversation.".to_owned()),
        Earlier::Full => line(format!(
            "Lumina keeps the newest {} messages of a channel; older ones are not loaded.",
            lumina_discord::WINDOW
        )),
    }
}

/// The id of a channel as the data knows it.
fn channel_id(channel: ChannelId) -> Option<Snowflake> {
    Snowflake::new(channel.0)
}

/// The name of a channel a message mentions: one of the server it is in, or one
/// of the conversations.
fn channel_name(app: &App, message: &Chat, id: Snowflake) -> Option<String> {
    message
        .guild_id
        .and_then(|guild| app.data().guild(guild))
        .and_then(|guild| guild.channels.iter().find(|channel| channel.id == id))
        .and_then(|channel| channel.name.clone())
        .or_else(|| {
            app.data()
                .direct_channel(id)
                .map(lumina_discord::Channel::display_name)
        })
}

/// One message: a round picture, who and when, and what was said. It stands
/// out if it mentions `me`.
fn message_row<'a>(
    app: &'a App,
    message: &'a Chat,
    now: Timestamp,
    me: Option<Snowflake>,
) -> Element<'a, Message> {
    let look = app.look();
    let author = message.author.display_name();
    let initial: String = author
        .chars()
        .take(1)
        .flat_map(char::to_uppercase)
        .collect();
    let picture: Element<'a, Message> = match app.avatar(&message.author) {
        Some(handle) => round_picture(handle, 36.0),
        None => container(text(initial).font(bold()).size(15).center())
            .width(36)
            .height(36)
            .center(36)
            .style(move |_| look.avatar(author))
            .into(),
    };
    let channel_name = |id| channel_name(app, message, id);
    let time = |seconds| when(Timestamp::from_unix_seconds(seconds), now, &Local);
    let shown = body(
        message,
        &Lookup {
            channel: &channel_name,
            time: &time,
        },
    );
    let mut who = row![
        text(author).font(bold()).size(14),
        text(when(message.timestamp, now, &Local))
            .size(12)
            .color(look.muted()),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if shown.edited {
        who = who.push(text("(edited)").size(11).color(look.muted()));
    }
    let mut body = column![].spacing(2).width(Length::Fill);
    if let Some(line) = shown.reply {
        body = body.push(text(line).size(12).color(look.muted()));
    }
    body = body.push(who);
    if shown.note {
        // What the system wrote is told apart from what people say.
        body = body.push(text(shown.text).size(13).color(look.muted()));
    } else if !shown.text.is_empty() {
        body = body.push(said(
            &shown.text,
            look,
            message.id,
            app.is_revealed(message.id),
        ));
    }
    for line in shown.extras {
        body = body.push(text(line).size(12).color(look.muted()));
    }
    let revealed = app.is_revealed(message.id);
    // The pictures that came, under the words; a click offers to open the
    // original in the browser, like any link.
    for attachment in &message.attachments {
        if let Some((picture, address)) = app.thumbnail(attachment) {
            body = body.push(thumbnail(picture, address.as_str(), 320.0));
        }
    }
    for card in shown.cards {
        if let Some(card) = card_view(card, app, message.id, revealed) {
            body = body.push(card);
        }
    }
    // Where the account can write, a reaction can be pressed: to react with the
    // same emoji, or to take its own reaction back.
    let writable = app.can_write();
    if !shown.reactions.is_empty() {
        body = body.push(reaction_chips(app, message.id, shown.reactions, writable));
    }
    let picked = writable && app.composer().selected() == Some(message.id);
    if picked {
        body = body.push(message_actions(app, message));
    }
    let content = row![picture, body].spacing(12);

    let framed = container(content)
        .padding(Padding::from([6.0, 8.0]))
        .width(Length::Fill);
    let framed = if picked {
        framed.style(move |_| look.surface(Surface::Raised))
    } else if me.is_some_and(|me| message.mentions(me)) {
        framed.style(move |_| look.surface(Surface::Mention))
    } else {
        framed
    };
    if writable {
        // Pressing anywhere on the message that nothing inside took shows what
        // can be done with it.
        mouse_area(framed)
            .on_press(Message::Picked(message.id))
            .into()
    } else {
        framed.into()
    }
}

/// The reactions under a message, as small pills. Where the account can write
/// they are buttons: pressing one reacts with the same emoji, or takes the
/// account's own reaction back.
fn reaction_chips(
    app: &App,
    message: Snowflake,
    chips: Vec<Chip>,
    writable: bool,
) -> Element<'_, Message> {
    let look = app.look();
    row(chips.into_iter().map(|chip| {
        let mine = chip.mine;
        let label = text(chip.label).size(12);
        if writable {
            button(label)
                .padding(Padding::from([2.0, 8.0]))
                .on_press(Message::ReactionPressed(message, chip.emoji))
                .style(move |_theme, status| look.control(Control::Chip { mine }, status))
                .into()
        } else {
            container(label)
                .padding(Padding::from([2.0, 8.0]))
                .style(move |_| look.chip(mine))
                .into()
        }
    }))
    .spacing(4)
    .wrap()
    .vertical_spacing(4)
    .into()
}

/// The widest a card is drawn.
const CARD_WIDTH: f32 = 520.0;

/// A card Discord made from a link: what it says, on a raised plate with a bar
/// along its left edge in its own colour, with its pictures if they have come
/// (the small one beside the words, the large one under them). Pressing a
/// picture, or the title, asks whether to open the card's address. A card that
/// says nothing and has no picture to show is only named, if it can be.
fn card_view(card: Card, app: &App, id: Snowflake, revealed: bool) -> Option<Element<'_, Message>> {
    let look = app.look();
    let opens = |url: &ImageUrl| card.link.clone().unwrap_or_else(|| url.as_str().to_owned());
    let picture = |url: &Option<ImageUrl>, largest| {
        let url = url.as_ref()?;
        Some(thumbnail(app.picture(url)?, &opens(url), largest))
    };
    let (small, large) = (
        picture(&card.thumbnail, 80.0),
        picture(&card.image, CARD_WIDTH - 40.0),
    );
    if !card.has_words() && small.is_none() && large.is_none() {
        return card.fallback.map(|label| {
            text(format!("Link preview: {label}"))
                .size(12)
                .color(look.muted())
                .into()
        });
    }
    let edge = card.color.map_or_else(
        || look.accent(),
        |rgb| {
            let [_, red, green, blue] = rgb.to_be_bytes();
            Color::from_rgb8(red, green, blue)
        },
    );
    let mut inside = card_words(card, look, id, revealed);
    if let Some(large) = large {
        inside = inside.push(large);
    }
    let inside: Element<'_, Message> = match small {
        Some(small) => row![inside.width(Length::Fill), small].spacing(12).into(),
        None => inside.into(),
    };
    // The words set the height; the bar is drawn over the space left of them.
    Some(
        container(stack![
            container(inside).padding(Padding {
                top: 8.0,
                right: 12.0,
                bottom: 8.0,
                left: 16.0,
            }),
            container(space())
                .width(4)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(edge)),
                    border: Border {
                        radius: 2.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
        ])
        .max_width(CARD_WIDTH)
        .style(move |_| look.surface(Surface::Raised))
        .into(),
    )
}

/// What a card says: provider, author, title (a link if it leads somewhere),
/// description, fields and footer, one under the other.
fn card_words<'a>(card: Card, look: &Look, id: Snowflake, revealed: bool) -> Column<'a, Message> {
    let mut inside = column![].spacing(3);
    if let Some(provider) = card.provider {
        inside = inside.push(text(provider).size(11).color(look.muted()));
    }
    if let Some(author) = card.author {
        inside = inside.push(text(author).font(bold()).size(12));
    }
    if let Some(title) = card.title {
        inside = inside.push(match card.link {
            Some(address) => rich_text::<Link, Message, _, _>([span(title)
                .font(bold())
                .color(look.accent())
                .underline(true)
                .link(Link::Address(address))])
            .size(15)
            .on_link_click(move |link| match link {
                Link::Address(address) => Message::LinkClicked(address),
                Link::Spoiler => Message::Reveal(id),
            })
            .into(),
            None => Element::from(text(title).font(bold()).size(15)),
        });
    }
    if let Some(description) = card.description {
        inside = inside.push(said(&description, look, id, revealed));
    }
    for (name, value) in card.fields {
        if !name.is_empty() {
            inside = inside.push(text(name).font(bold()).size(12));
        }
        if !value.is_empty() {
            inside = inside.push(said(&value, look, id, revealed));
        }
    }
    if let Some(footer) = card.footer {
        inside = inside.push(text(footer).size(11).color(look.muted()));
    }
    inside
}

/// A picture, no more than `largest` pixels on a side. Pressing it asks whether
/// to open `address` in the browser.
fn thumbnail<'a>(picture: &pictures::Picture, address: &str, largest: f32) -> Element<'a, Message> {
    let side = |pixels: u32| f32::from(u16::try_from(pixels).unwrap_or(u16::MAX));
    let (width, height) = (side(picture.width), side(picture.height));
    let scale = (largest / width.max(height).max(1.0)).min(1.0);
    button(
        image(picture.handle.clone())
            .width(width * scale)
            .height(height * scale),
    )
    .padding(0)
    .on_press(Message::LinkClicked(address.to_owned()))
    .style(|_theme, _status| button::Style::default())
    .into()
}

/// A picture `size` pixels across. Avatars and icons come already cut round
/// (see `pictures::Shape`), so that they look the same on every renderer.
fn round_picture<'a>(handle: &image::Handle, size: f32) -> Element<'a, Message> {
    image(handle.clone())
        .width(size)
        .height(size)
        .content_fit(ContentFit::Cover)
        .into()
}

/// What a click on part of a message means.
#[derive(Debug, Clone)]
enum Link {
    /// A web address, which is only opened after the user says yes.
    Address(String),
    /// A hidden part, which is shown.
    Spoiler,
}

/// What somebody said, with what they marked up: bold, italic, underline,
/// strikethrough, code, spoilers, links, quotes, headings and lists. Plain text,
/// which is most of it, stays a plain text widget.
fn said<'a>(words: &str, look: &Look, id: Snowflake, revealed: bool) -> Element<'a, Message> {
    let blocks = markdown::blocks(words);
    if let [only] = blocks.as_slice()
        && only.kind == Kind::Text
        && let [run] = only.runs.as_slice()
        && run.style == markdown::Style::default()
        && run.link.is_none()
    {
        return text(run.text.clone()).size(14).into();
    }
    column(
        blocks
            .into_iter()
            .map(|block| block_row(block, look, id, revealed)),
    )
    .spacing(2)
    .into()
}

/// One block of a message.
fn block_row<'a>(block: Block, look: &Look, id: Snowflake, revealed: bool) -> Element<'a, Message> {
    let (size, color) = match block.kind {
        Kind::Heading(1) => (22.0, None),
        Kind::Heading(2) => (18.0, None),
        Kind::Heading(_) => (16.0, None),
        Kind::Small => (11.0, Some(look.muted())),
        Kind::Text | Kind::Quote | Kind::Item { .. } => (14.0, None),
    };
    let spans: Vec<_> = block
        .runs
        .into_iter()
        .map(|run| styled(run, look, color, revealed))
        .collect();
    let words = rich_text::<Link, Message, _, _>(spans)
        .size(size)
        .on_link_click(move |link| match link {
            Link::Address(address) => Message::LinkClicked(address),
            Link::Spoiler => Message::Reveal(id),
        });
    match block.kind {
        Kind::Quote => {
            let bar = Color {
                a: 0.6,
                ..look.muted()
            };
            // The words set the height; the bar is drawn over the space left of
            // them, as tall as they are.
            stack![
                container(words).padding(Padding {
                    left: 11.0,
                    ..Padding::ZERO
                }),
                container(space())
                    .width(3)
                    .height(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(bar)),
                        border: Border {
                            radius: 2.0.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
            ]
            .into()
        }
        Kind::Item { depth, number } => {
            let marker = number.map_or_else(|| "•".to_owned(), |number| format!("{number}."));
            container(
                row![
                    text(marker).size(14).width(22).align_x(Alignment::End),
                    words
                ]
                .spacing(6),
            )
            .padding(Padding {
                left: f32::from(depth) * 16.0,
                ..Padding::ZERO
            })
            .into()
        }
        Kind::Text | Kind::Heading(_) | Kind::Small => words.into(),
    }
}

/// One run of a message as a span: `base` is the colour of the whole block, if
/// it is not the usual one, and `revealed` whether its spoilers are shown.
fn styled<'a>(
    run: Run,
    look: &Look,
    base: Option<Color>,
    revealed: bool,
) -> iced::widget::text::Span<'a, Link, Font> {
    let style = run.style;
    let font = Font {
        weight: if style.bold {
            Weight::Bold
        } else {
            Weight::Normal
        },
        style: if style.italic {
            font::Style::Italic
        } else {
            font::Style::Normal
        },
        family: if style.code {
            font::Family::Monospace
        } else {
            Font::DEFAULT.family
        },
        ..Font::DEFAULT
    };
    let mut piece = span(run.text)
        .font(font)
        .color_maybe(base)
        .underline(style.underline)
        .strikethrough(style.strike);
    if style.code {
        // A faint plate behind code, in the theme's own quiet colour.
        piece = piece
            .background(Color {
                a: 0.2,
                ..look.muted()
            })
            .padding(Padding::from([1.0, 0.0]));
    }
    if style.spoiler && !revealed {
        // A block of the same colour as the text on it, until it is clicked.
        piece = piece
            .color(look.muted())
            .background(look.muted())
            .link(Link::Spoiler);
    } else if style.spoiler {
        piece = piece.background(Color {
            a: 0.2,
            ..look.muted()
        });
    }
    // A hidden spoiler stays hidden, even if what is in it is a link.
    if let Some(address) = run.link
        && (revealed || !style.spoiler)
    {
        piece = piece
            .color(look.accent())
            .underline(true)
            .link(Link::Address(address));
    }
    piece
}

// Settings: choosing a theme.

/// Whether avatars and server icons are fetched from Discord, and what that
/// tells Discord.
fn pictures_section(app: &App) -> Element<'_, Message> {
    let look = app.look();
    column![
        checkbox(app.pictures_on())
            .label("Show avatars, server icons and attached pictures")
            .on_toggle(Message::PicturesToggled),
        text(
            "When this is on, Lumina asks Discord's picture servers (cdn.discordapp.com, \
             media.discordapp.net and Discord's proxy for pictures linked from elsewhere) for \
             the pictures on screen (PNG, JPEG, WebP and GIF, a GIF as its first picture), \
             which tells Discord your internet address, as any chat program does. Nothing is \
             asked for when it is off, or when you are not signed in."
        )
        .size(12)
        .color(look.muted()),
    ]
    .spacing(6)
    .into()
}

fn settings_page(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let active = app.active();

    let rows = column(app.catalog().themes().iter().map(|installed| {
        let theme = installed.theme();
        let selected = active == Some(&theme.meta.id);
        theme_row(app, installed, selected)
    }))
    .spacing(4);

    let mut page = column![
        heading("Account"),
        account_section(app),
        heading("Your own account"),
        session_section(app),
        heading("Pictures"),
        pictures_section(app),
        heading("Appearance"),
        text("Pick a theme. It changes straight away.")
            .size(14)
            .color(look.muted()),
        rows,
    ]
    .spacing(14)
    .max_width(640);

    if app.is_switching() {
        page = page.push(
            text("Preparing the wallpaper…")
                .size(13)
                .color(look.muted()),
        );
    }
    if let Some(credit) = active
        .and_then(|id| app.catalog().get(id))
        .and_then(credit_line)
    {
        page = page.push(text(credit).size(12).color(look.muted()));
    }
    if let Some(problem) = app.problem() {
        page = page.push(
            text(format!("This theme is not fully usable: {problem}"))
                .size(13)
                .color(look.warning()),
        );
    }
    if let Some(error) = app.reload_error() {
        page = page.push(
            text(format!(
                "The last change to this theme could not be applied, so the previous \
                 version is still shown: {error}"
            ))
            .size(13)
            .color(look.warning()),
        );
    }
    for error in app.catalog().errors() {
        page = page.push(
            text(format!("Skipped a theme: {error}"))
                .size(13)
                .color(look.warning()),
        );
    }
    page = page.push(import_section(app));
    page = page.push(plugins_section(app));
    page = page.push(keyboard_section(app));
    if app.is_watching() {
        page = page.push(
            text("Changes you save to this theme's files show up straight away.")
                .size(12)
                .color(look.muted()),
        );
    }
    page = page.push(
        text(match app.user_dir() {
            Some(dir) => format!("Your own themes go in {}", dir.display()),
            None => "Your own themes cannot be loaded: no folder could be worked out.".to_owned(),
        })
        .size(12)
        .color(look.muted()),
    );

    scrollable(container(page).padding(Padding::from([8.0, 28.0])))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// How many servers, in words.
fn servers_label(count: usize) -> String {
    if count == 1 {
        "1 server".to_owned()
    } else {
        format!("{count} servers")
    }
}

/// "Keep me signed in", and what is known about whether that works.
fn keep_controls(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let problem = app.vault_problem();
    let toggle = checkbox(app.keep_signed_in() && problem.is_none())
        .label("Keep me signed in on this computer")
        .on_toggle_maybe(problem.is_none().then_some(Message::KeepToggled));
    let mut controls = column![toggle].spacing(4);
    controls = controls.push(
        text(match problem {
            Some(why) => format!(
                "Lumina cannot keep you signed in here ({why}), so you will sign in again \
                 each time it starts."
            ),
            None => "The sign-in is kept in your system's credential store, never in a \
                     file. Turning this off removes it."
                .to_owned(),
        })
        .size(12)
        .color(look.muted()),
    );
    if let Some(trouble) = app.keep_problem() {
        controls = controls.push(text(trouble).size(12).color(look.warning()));
    }
    controls.into()
}

/// Signing in to Discord, and out.
fn account_section(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let sign_in = app.sign_in();
    let action = |label: &'static str, message: Option<Message>, control: Control| {
        button(text(label).size(14))
            .padding(Padding::from([8.0, 18.0]))
            .on_press_maybe(message)
            .style(move |_theme, status| look.control(control, status))
    };
    let muted = |words: String| text(words).size(13).color(look.muted());

    let mut section = column![].spacing(10);
    match sign_in {
        SignIn::SignedIn => {
            section = section
                .push(text(format!("Signed in as {}", app.shell().user().name)).size(15))
                .push(muted(format!("Access: {}", Access::Official.name())))
                .push(muted(format!(
                    "You are in {}. Lumina signed in with Discord's official APIs, which \
                     show who you are and which servers you are in, and nothing inside \
                     them: no channels, no messages.",
                    servers_label(app.shell().servers().len())
                )))
                .push(muted(
                    if app.has_saved_sign_in() {
                        "You stay signed in on this computer until you sign out."
                    } else {
                        "Lumina is not keeping this sign-in: you will sign in again the \
                         next time it starts."
                    }
                    .to_owned(),
                ))
                .push(keep_controls(app))
                .push(action(
                    "Sign out",
                    Some(Message::SignOutPressed),
                    Control::Bar,
                ));
        }
        SignIn::Waiting { .. } => {
            section = section.push(text("Waiting for you in the browser…").size(15));
            section = section.push(muted(
                "Finish signing in on Discord's page. If no browser opened, copy the \
                 address and paste it into one."
                    .to_owned(),
            ));
            section = section.push(
                row![
                    action(
                        "Copy address",
                        sign_in.address().map(|_| Message::CopyAddress),
                        Control::Bar,
                    ),
                    action("Cancel", Some(Message::SignInCancelled), Control::Bar),
                ]
                .spacing(8),
            );
        }
        SignIn::Working => {
            section = section.push(text("Signing in…").size(15));
        }
        SignIn::Restoring => {
            section = section.push(text("Signing you back in…").size(15));
        }
        SignIn::Stopping => {
            section = section.push(text("Cancelling…").size(15));
        }
        SignIn::Idle | SignIn::Failed(_) => {
            section = section.push(muted(
                if account::available() {
                    "Sign in on Discord's own page, in your browser. Lumina asks only for \
                     your name and the list of servers you are in; it never sees your \
                     password, and it cannot read or send messages with this sign-in."
                } else {
                    "Signing in is not available in this version: the application that \
                     Discord needs for it has not been registered yet."
                }
                .to_owned()
                    + if account::available() || is_own(app) || app.is_signed_in() {
                        ""
                    } else {
                        " The servers and the user you see are made up."
                    },
            ));
            if let SignIn::Failed(problem) = sign_in {
                section = section.push(text(problem).size(13).color(look.danger()));
            }
            if account::available() {
                section = section.push(keep_controls(app));
            }
            section = section.push(action(
                "Sign in with Discord",
                account::available().then_some(Message::SignInPressed),
                Control::Primary,
            ));
        }
    }
    section.into()
}

/// The session tier: the notice that has to be read before anything else, and
/// what follows once it was accepted.
fn session_section(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let session = app.session();
    let action = |label: &'static str, message: Message| {
        button(text(label).size(14))
            .padding(Padding::from([8.0, 18.0]))
            .on_press(message)
            .style(move |_theme, status| look.control(Control::Bar, status))
    };
    let muted = |words: String| text(words).size(13).color(look.muted());

    let mut section = column![].spacing(10);
    if session.is_reading() {
        // Neither button is the primary one: nothing here asks to be pressed.
        let notice = lumina_discord::NOTICE;
        section = section.push(text(notice.title).font(bold()).size(16));
        for paragraph in notice.paragraphs {
            section = section.push(text(*paragraph).size(14));
        }
        section = section.push(text(notice.lead_in).size(14));
        for point in notice.points {
            section = section.push(text(format!("•  {point}")).size(14));
        }
        section = section.push(text(notice.closing).size(14));
        section = section.push(
            row![
                action(notice.accept, Message::SessionAccepted),
                action(notice.cancel, Message::SessionDeclined),
            ]
            .spacing(8),
        );
    } else if let Some(consent) = session.consent() {
        section = section.push(own_account_controls(app, consent.accepted_at()));
    } else {
        section = section
            .push(muted(
                "Discord's official APIs show your name and your servers, but not your \
                 channels or messages. Signing in with your own account can show them, \
                 but Discord's rules do not allow it from programs that are not its own, \
                 and it can get your account restricted or banned. It is off, and stays \
                 off until you read the notice and accept it."
                    .to_owned(),
            ))
            .push(action("Read the notice…", Message::SessionNoticeRequested));
    }
    if let Some(problem) = app.session_problem() {
        section = section.push(text(problem).size(13).color(look.warning()));
    }
    section.into()
}

/// The sign-in with the account's own credentials, once the notice was
/// accepted: the form, the code, the account, and the way to turn it all off.
#[allow(clippy::too_many_lines)] // One screen per step, kept together to read in order.
fn own_account_controls(app: &App, accepted_at: u64) -> Element<'_, Message> {
    let look = app.look();
    let own = app.own_account();
    let busy = own.is_busy();
    let button_of = |label: &'static str, message: Option<Message>, control: Control| {
        button(text(label).size(14))
            .padding(Padding::from([8.0, 18.0]))
            .on_press_maybe(message)
            .style(move |_theme, status| look.control(control, status))
    };
    let muted = |words: String| text(words).size(13).color(look.muted());
    let field = |label: &'static str, placeholder: &'static str, which: Field, secure: bool| {
        let input = text_input(placeholder, own.field(which))
            .on_input_maybe(
                (!busy)
                    .then_some(move |typed: String| Message::OwnEdited(which, Typed::new(typed))),
            )
            .on_submit_maybe((!busy).then_some(Message::OwnSubmitted))
            .secure(secure)
            .size(14)
            .padding(Padding::from([8.0, 10.0]))
            .style(move |_theme, status| look.input(status));
        column![text(label).size(13).color(look.muted()), input].spacing(4)
    };
    let turn_off = button_of(
        "Turn this off",
        (!busy).then_some(Message::SessionTurnedOff),
        Control::Bar,
    );

    let mut section = column![].spacing(10);
    match own.step() {
        Step::Idle => {
            let can = app.sign_in().can_start();
            section = section
                .push(
                    text("You accepted the notice about signing in with your own account.")
                        .size(15),
                )
                .push(muted(format!(
                    "Accepted on {}. Sign in here with the email address (or phone number) \
                     and the password of your account, and the second-factor code if it has \
                     one. Lumina sends them to Discord and nowhere else, and does not keep \
                     them.",
                    crate::when::date(accepted_at, &Local)
                )));
            if !can {
                section = section.push(muted(
                    "Sign out of the other sign-in first: only one account is used at a time."
                        .to_owned(),
                ));
            }
            section = section.push(
                row![
                    button_of(
                        "Sign in with my account",
                        can.then_some(Message::OwnStarted),
                        Control::Primary
                    ),
                    turn_off,
                ]
                .spacing(8),
            );
        }
        Step::Entering | Step::SigningIn => {
            section = section
                .push(text("Sign in with your own account").font(bold()).size(16))
                .push(field(
                    "Email address or phone number",
                    "you@example.com",
                    Field::Identifier,
                    false,
                ))
                .push(field(
                    "Password",
                    "Your Discord password",
                    Field::Password,
                    true,
                ));
            let label = if busy { "Signing in…" } else { "Sign in" };
            section = section.push(
                row![
                    button_of(
                        label,
                        (!busy).then_some(Message::OwnSubmitted),
                        Control::Primary
                    ),
                    button_of(
                        "Cancel",
                        (!busy).then_some(Message::OwnCancelled),
                        Control::Bar
                    ),
                ]
                .spacing(8),
            );
        }
        Step::Code(code) | Step::Verifying(code) | Step::Texting(code) => {
            section = section.push(
                text("Your account asks for a second-factor code")
                    .font(bold())
                    .size(16),
            );
            let methods = code.methods();
            if methods.len() > 1 {
                let choices = methods.iter().fold(row![].spacing(6), |choices, &method| {
                    let (label, chosen) = match method {
                        Method::Totp => ("Authenticator app", code.method() == Method::Totp),
                        Method::Sms => ("Text message", code.method() == Method::Sms),
                        Method::Backup => ("Backup code", code.method() == Method::Backup),
                    };
                    choices.push(
                        button(text(label).size(13))
                            .padding(Padding::from([6.0, 12.0]))
                            .on_press_maybe((!busy).then_some(Message::OwnMethodChosen(method)))
                            .style(move |_theme, status| {
                                look.control(Control::Row { selected: chosen }, status)
                            }),
                    )
                });
                section = section.push(choices);
            }
            section = section.push(muted(match code.method() {
                Method::Totp => {
                    "Type the code your authenticator app shows (or one of your backup codes)."
                        .to_owned()
                }
                Method::Backup => "Type one of your backup codes.".to_owned(),
                Method::Sms => match code.texted() {
                    Some(phone) if !phone.is_empty() => {
                        format!("A text message with a code was sent to {phone}. Type it here.")
                    }
                    Some(_) => "A text message with a code was sent. Type it here.".to_owned(),
                    None => "Ask for a text message with the code, then type it here.".to_owned(),
                },
            }));
            section = section.push(field("Code", "123456", Field::Code, false));
            let mut buttons = row![button_of(
                if matches!(own.step(), Step::Verifying(_)) {
                    "Checking…"
                } else {
                    "Send the code"
                },
                (!busy).then_some(Message::OwnSubmitted),
                Control::Primary,
            ),]
            .spacing(8);
            if methods.contains(&Method::Sms) && code.method() == Method::Sms {
                buttons = buttons.push(button_of(
                    if matches!(own.step(), Step::Texting(_)) {
                        "Asking…"
                    } else {
                        "Text me a code"
                    },
                    (!busy).then_some(Message::OwnTextRequested),
                    Control::Bar,
                ));
            }
            buttons = buttons.push(button_of(
                "Cancel",
                (!busy).then_some(Message::OwnCancelled),
                Control::Bar,
            ));
            section = section.push(buttons);
        }
        Step::Opening => {
            section = section
                .push(text("Opening your account…").size(15))
                .push(turn_off);
        }
        Step::SignedIn => {
            section = section
                .push(text(format!("Signed in as {}", app.shell().user().name)).size(15))
                .push(muted(format!("Access: {}", Access::Session.name())))
                .push(muted(format!(
                    "You are in {}. {}",
                    servers_label(app.shell().servers().len()),
                    app.live_status().words().unwrap_or_default()
                )))
                .push(muted(
                    "Lumina reads your channels and messages and shows them. It does not \
                     send messages or answer anything for you."
                        .to_owned(),
                ))
                .push(
                    text(
                        "You are signed in as yourself, from a program that is not Discord's \
                         own. Discord can restrict or close the account for it. \"Turn this \
                         off\" signs you out and deletes what Lumina kept.",
                    )
                    .size(13)
                    .color(look.warning()),
                )
                .push(muted(
                    if app.has_saved_session() {
                        "You stay signed in on this computer until you sign out."
                    } else {
                        "Lumina is not keeping this sign-in: you will sign in again the next \
                         time it starts."
                    }
                    .to_owned(),
                ))
                .push(keep_controls(app))
                .push(
                    row![
                        button_of("Sign out", Some(Message::OwnSignedOut), Control::Bar),
                        turn_off,
                    ]
                    .spacing(8),
                );
        }
    }
    if let Some(notice) = own.notice() {
        section = section.push(text(notice.to_owned()).size(13).color(look.warning()));
    }
    if let Some(problem) = own.problem() {
        section = section.push(text(problem.to_owned()).size(13).color(look.danger()));
    }
    section.into()
}

/// The list of keyboard shortcuts.
fn keyboard_section(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let rows = column(keys::help().into_iter().map(|(shortcut, what)| {
        row![
            text(shortcut).size(13).width(Length::FillPortion(2)),
            text(what)
                .size(13)
                .color(look.muted())
                .width(Length::FillPortion(3)),
        ]
        .spacing(12)
        .into()
    }))
    .spacing(4);
    column![text("Keyboard").font(bold()).size(18), rows]
        .spacing(10)
        .into()
}

/// `words` with a capital first letter.
fn sentence(words: &str) -> String {
    let mut chars = words.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// "Plugins": the ones found, what each asks for, and the user's say over it.
fn plugins_section(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let found = app.plugins();
    let mut section = column![
        text("Plugins").font(bold()).size(18),
        text(
            "A plugin adds something to Lumina. Each one starts off, and nothing it asks \
             for is allowed until you allow it. This version lets plugins read the \
             messages on screen, show a panel above the message box and keep their own \
             values; sending, notifications, the network and styling are not available \
             yet.",
        )
        .size(12)
        .color(look.muted()),
    ]
    .spacing(10);

    for plugin in &found.installed {
        section = section.push(plugin_card(app, plugin));
    }
    for skipped in &found.skipped {
        section = section.push(
            text(format!(
                "Skipped the plugin folder {}: {}",
                skipped.folder, skipped.reason
            ))
            .size(12)
            .color(look.warning()),
        );
    }
    if found.installed.is_empty() && found.skipped.is_empty() {
        section = section.push(text("No plugins found.").size(13).color(look.muted()));
    }
    let folder = match app.plugins_dir() {
        Some(dir) => format!("Your plugins go in {}", dir.display()),
        None => "Plugins cannot be loaded: no folder could be worked out.".to_owned(),
    };
    section
        .push(
            row![
                text(folder).size(12).color(look.muted()),
                button(text("Look again").size(12))
                    .padding(Padding::from([4.0, 10.0]))
                    .on_press(Message::PluginsRescan)
                    .style(move |_theme, status| look.control(Control::Bar, status)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .into()
}

/// One plugin: who it is, whether it is on, and each permission it asks for.
fn plugin_card<'a>(app: &'a App, plugin: &'a crate::plugins::Installed) -> Element<'a, Message> {
    let look = app.look();
    let meta = &plugin.manifest.meta;
    let choice = app.plugin_choice(plugin.id());

    let mut card = column![
        text(format!("{} {}", meta.name, meta.version))
            .font(bold())
            .size(14)
    ]
    .spacing(6);
    if !meta.description.is_empty() {
        card = card.push(text(meta.description.as_str()).size(13));
    }
    if !meta.authors.is_empty() {
        card = card.push(
            text(format!("By {}", meta.authors.join(", ")))
                .size(12)
                .color(look.muted()),
        );
    }
    if let Some(problem) = &plugin.problem {
        card = card.push(
            text(format!("It cannot be turned on: {problem}."))
                .size(12)
                .color(look.warning()),
        );
    }
    if choice.enabled {
        card = card.push(status_note(app, plugin.id()));
    }
    if choice.enabled
        && let Some(note) = accent_note(app, plugin.id())
    {
        card = card.push(note);
    }
    let id = plugin.id().clone();
    let can_toggle = plugin.problem.is_none() || choice.enabled;
    card =
        card.push(checkbox(choice.enabled).label("Turn on").on_toggle_maybe(
            can_toggle.then_some(move |on| Message::PluginEnabled(id.clone(), on)),
        ));

    let requested = &plugin.manifest.permissions.requested;
    if requested.is_empty() {
        card = card.push(
            text("It asks for no permissions.")
                .size(12)
                .color(look.muted()),
        );
    } else {
        card = card.push(
            text("It asks to be allowed to:")
                .size(12)
                .color(look.muted()),
        );
    }
    for permission in requested.iter().copied() {
        let id = plugin.id().clone();
        let mut line = row![
            checkbox(choice.granted.contains(&permission))
                .label(format!(
                    "{} ({permission})",
                    sentence(permission.describe())
                ))
                .on_toggle(move |on| Message::PluginPermission(id.clone(), permission, on)),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if permission.is_sensitive() {
            line = line.push(text("sensitive").size(12).color(look.warning()));
        }
        if !is_offered(permission) {
            line = line.push(text("not available yet").size(12).color(look.muted()));
        }
        card = card.push(line);
    }
    if plugin.manifest.sensitive_permissions().next().is_some() {
        card = card.push(
            text(
                "Sensitive permissions can expose your private messages or act as you. \
                 Allow them only for a plugin you trust.",
            )
            .size(12)
            .color(look.warning()),
        );
    }
    container(card)
        .padding(Padding::from([10.0, 12.0]))
        .width(Length::Fill)
        .style(move |_| look.surface(Surface::Raised))
        .into()
}

/// How a plugin that is turned on is going, in words.
fn status_note<'a>(app: &'a App, id: &ExtensionId) -> Element<'a, Message> {
    let look = app.look();
    let (words, warn) = match app.plugin_status(id) {
        Some(PluginStatus::Running) => ("Running.".to_owned(), false),
        Some(PluginStatus::Stopped(why)) => (
            format!("Stopped: {why} Turn it off and on again to try again."),
            true,
        ),
        Some(PluginStatus::Starting) | None => ("Starting…".to_owned(), false),
    };
    text(words)
        .size(12)
        .color(if warn { look.warning() } else { look.muted() })
        .into()
}

/// What became of the accent colour a plugin asked for, if it did.
fn accent_note<'a>(app: &'a App, id: &ExtensionId) -> Option<Element<'a, Message>> {
    let look = app.look();
    Some(match app.plugin_accent(id)? {
        PluginAccent::Used => text("Its accent colour is in use.")
            .size(12)
            .color(look.muted())
            .into(),
        PluginAccent::TooFaint => text(
            "It asked for an accent colour that is hard to read on this theme, \
             so the theme's own is used.",
        )
        .size(12)
        .color(look.warning())
        .into(),
    })
}

/// "Make a theme from your own wallpaper".
fn import_section(app: &App) -> Element<'_, Message> {
    let look = app.look();
    let form = app.import();
    let working = form.is_working();

    let field = |label: &'static str,
                 placeholder: &'static str,
                 value: &str,
                 edited: fn(String) -> Message| {
        let input = text_input(placeholder, value)
            .on_input_maybe((!working).then_some(edited))
            .on_submit_maybe((!working).then_some(Message::ImportSubmitted))
            .size(14)
            .padding(Padding::from([8.0, 10.0]))
            .style(move |_theme, status| look.input(status));
        column![text(label).size(13).color(look.muted()), input].spacing(4)
    };

    let scheme_button = |label: &'static str, scheme: Scheme| {
        button(text(label).size(13))
            .padding(Padding::from([6.0, 12.0]))
            .on_press_maybe((!working).then_some(Message::ImportSchemeChosen(scheme)))
            .style(move |_theme, status| {
                look.control(
                    Control::Row {
                        selected: form.scheme() == scheme,
                    },
                    status,
                )
            })
    };
    let schemes = row![
        text("Colours").size(13).color(look.muted()),
        scheme_button("Match the image", Scheme::Auto),
        scheme_button("Dark", Scheme::Dark),
        scheme_button("Light", Scheme::Light),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let submit = button(text(if working { "Importing…" } else { "Import" }).size(14))
        .padding(Padding::from([8.0, 18.0]))
        .on_press_maybe((!working).then_some(Message::ImportSubmitted))
        .style(move |_theme, status| look.control(Control::Primary, status));

    let mut section = column![
        text("Use your own wallpaper").font(bold()).size(18),
        text(
            "Lumina makes a theme from an image of yours, taking its colours from \
             the picture. Drop a PNG, JPEG or WebP file on the window, or type where it is."
        )
        .size(13)
        .color(look.muted()),
        field(
            "Image",
            "Path to a PNG, JPEG or WebP file",
            form.path(),
            Message::ImportPathEdited,
        ),
        field(
            "Name of the new theme",
            "For example: Night over the bay",
            form.name(),
            Message::ImportNameEdited,
        ),
        schemes,
    ]
    .spacing(10);

    let outcome: Element<'_, Message> = match form.state() {
        State::Idle | State::Working => space().into(),
        State::Done(message) => text(message).size(13).color(look.success()).into(),
        State::Failed(problem) => text(problem).size(13).color(look.danger()).into(),
    };
    section = section.push(
        row![submit, container(outcome).width(Length::Fill)]
            .spacing(12)
            .align_y(Alignment::Center),
    );
    section.into()
}

fn theme_row<'a>(
    app: &'a App,
    installed: &'a InstalledTheme,
    selected: bool,
) -> Element<'a, Message> {
    let look = app.look();
    let theme = installed.theme();
    let p = &theme.palette;

    let swatch = |c| {
        container(space())
            .width(20)
            .height(20)
            .style(move |_| container::Style {
                background: Some(Background::Color(color(c))),
                border: Border {
                    color: look.muted().scale_alpha(0.5),
                    width: 1.0,
                    radius: Radius::new(5.0),
                },
                ..container::Style::default()
            })
    };
    let swatches = row![swatch(p.background), swatch(p.surface), swatch(p.accent)].spacing(4);

    let origin = if installed.is_built_in() {
        "Built in"
    } else {
        "Yours"
    };
    let details = column![
        text(theme.meta.name.clone()).font(bold()).size(14),
        text(theme.meta.description.clone())
            .size(12)
            .color(look.muted()),
    ]
    .spacing(2)
    .width(Length::Fill);

    button(
        row![swatches, details, text(origin).size(12).color(look.muted())]
            .spacing(14)
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding::from([10.0, 12.0]))
    .on_press(Message::SelectTheme(theme.meta.id.clone()))
    .style(move |_theme, status| look.control(Control::Row { selected }, status))
    .into()
}

/// "Wallpaper: title, by author (licence)" for a built-in theme that has one.
fn credit_line(installed: &InstalledTheme) -> Option<String> {
    let InstalledTheme::BuiltIn(built_in) = installed else {
        return None;
    };
    let credit = built_in.credit()?;
    let title = credit
        .title
        .strip_prefix("File:")
        .unwrap_or(&credit.title)
        .rsplit_once('.')
        .map_or(credit.title.as_str(), |(name, _)| name);
    Some(format!(
        "Wallpaper: {title}, by {} ({}).",
        credit.author,
        credit.license.name()
    ))
}

#[cfg(test)]
mod tests {
    use lumina_theme::builtin_themes;

    use super::*;

    #[test]
    fn servers_are_counted_in_words() {
        assert_eq!(servers_label(0), "0 servers");
        assert_eq!(servers_label(1), "1 server");
        assert_eq!(servers_label(2), "2 servers");
    }

    #[test]
    fn mentions_are_capped_for_the_badge() {
        assert_eq!(mentions_label(1), "1");
        assert_eq!(mentions_label(99), "99");
        assert_eq!(mentions_label(100), "99+");
        assert_eq!(mentions_label(u32::MAX), "99+");
    }

    #[test]
    fn the_credit_line_names_the_work_its_author_and_the_licence() {
        let themes = builtin_themes().unwrap();
        let lake = themes
            .into_iter()
            .find(|t| t.theme().meta.id.as_str() == "sunset-lake")
            .unwrap();
        let line = credit_line(&InstalledTheme::BuiltIn(lake)).unwrap();
        assert_eq!(
            line,
            "Wallpaper: Mount Fuji at sunset, March 2025, by Romain Guy from San Francisco, USA (CC0 1.0)."
        );
    }

    #[test]
    fn a_theme_without_a_wallpaper_has_no_credit_line() {
        let nocturne = builtin_themes()
            .unwrap()
            .into_iter()
            .find(|t| t.theme().meta.id.as_str() == "nocturne")
            .unwrap();
        assert_eq!(credit_line(&InstalledTheme::BuiltIn(nocturne)), None);
    }
}
