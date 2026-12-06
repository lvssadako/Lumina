# Roadmap

A living plan, ordered by dependency rather than by date. Items move as
decisions are made; nothing here is a promise.

## M0: Foundations (done)

- [x] Cargo workspace, toolchain, formatting and lint configuration
- [x] `ExtensionId` and path-safety guard (`lumina-core`)
- [x] Theme format with validation and WCAG contrast checks (`lumina-theme`)
- [x] Two palette-only built-in themes
- [x] Plugin manifest and permission model (`lumina-plugin`)
- [x] Redacting credential type (`lumina-discord::Token`)
- [x] CI on Linux, Windows and macOS, dependency updates
- [x] Documentation, contribution and security policies

## M1: Decisions and spikes

- [x] [ADR 0001](adr/0001-ui-framework.md): UI framework, **iced** (accepted 2026-12-05)
      that renders a blurred wallpaper, a glass panel and a long scrolling list
- [x] [ADR 0003](adr/0003-discord-access-model.md): official APIs by default,
      session access only as a labelled opt-in (accepted 2026-12-06); the
      user-facing notice is drafted in [`DISCORD-ACCESS.md`](DISCORD-ACCESS.md) and
      still needs a maintainer's review against Discord's current terms
- [x] [ADR 0002](adr/0002-plugin-runtime.md): the plugin runtime is WebAssembly
      (wasmi), every permission a host function linked only if granted
      (accepted 2026-12-06)

## M2: Theme engine

- [x] Load themes from disk: user folders, with built-in themes embedded
      (`scan_themes`, `builtin_themes`)
- [x] Palette extraction as a pure function from pixels (`extract_palette`)
- [x] Decode a wallpaper safely and wire it to `extract_palette = true`
      (`WallpaperImage`, `LoadedTheme::effective_palette`)
- [x] Detect edits to a theme folder (`ThemeReloader`, by polling)
- [x] Switching theme live in the UI, with the wallpaper blurred and dimmed once
      per theme and size (`Backdrop`, `lumina-app`)
- [x] Applying edits to the theme in use in the UI, once a second
      (`ThemeReloader`), and noticing theme folders added or removed by hand
- [x] Freely licensed (CC0 or public domain) community wallpapers for the
      default wallpaper-driven themes, embedded with their credits
      (`BuiltInTheme`)
- [x] Import-your-own-wallpaper, core logic (`import_wallpaper`, `ThemeCatalog`)
- [x] The application loads the built-in and user themes at startup and logs
      what it found (`lumina-app`)
- [x] Import-your-own-wallpaper in the UI: drop an image or type its path
      (`import`, `lumina-app`)

## M3: Application shell

Built with [iced](adr/0001-ui-framework.md) on **made-up preview data**: Lumina
cannot sign in yet (see M4), and the window says so instead of pretending.

- [x] Window, layout and navigation scaffold: server rail, back and forward
      buttons, user bar, Home, server and Settings pages
- [x] A made-up session (`preview`), delivered as the same gateway events a real
      connection will send and kept in a `State`, to judge a theme on something
      that looks like chat: avatars, a highlighted mention, long
      lines that wrap, a composer that says why it does nothing
- [x] Theme applied to every surface, including glass and a pre-blurred wallpaper
- [x] Settings screen with the theme picker, theme credits and load problems
- [x] Remember the chosen theme between runs (`settings.toml`)
- [x] Message times and dates in the computer's own time zone, daylight saving
      included (`when`, with the zone from the system through `jiff`)
- [x] Keyboard: a shortcut for every navigation button, for switching theme and
      for moving between text fields, listed in Settings; text fields show a
      focus ring (`keys`)
- [ ] Accessibility, the rest: focus and focus rings for buttons, and
      screen-reader support. iced 0.14 has neither (buttons cannot take focus and
      there is no accessibility tree), so this waits on upstream or on a new ADR;
      see [ADR 0001](adr/0001-ui-framework.md)
- [ ] Check the remaining [ADR 0001](adr/0001-ui-framework.md) risks (IME and
      emoji input, accessibility) on all three systems. Done on Linux/X11 without
      an input method: accents, CJK, Arabic and colour emoji type and edit
      correctly. Open: a real input method, Windows, macOS, Wayland and the GPU
      renderer, which need those systems

## M4: Discord, read-only

Follows [ADR 0003](adr/0003-discord-access-model.md): the official tier first,
the session tier only behind its opt-in.

- [x] Access tiers and the consent record, with the notice text and its version
      (`lumina-discord`: `Access`, `Consent`, `NOTICE`)
- [x] The gateway protocol as a state machine without I/O: hello, identify,
      heartbeats, resume, close codes (`lumina-discord::Link`)
- [x] Accounts, servers, channels and messages as checked plain data, with the
      gateway events that carry them (`User`, `Guild`, `Channel`, `Message`)
- [x] Where a credential is kept: the `CredentialStore` trait and an in-memory
      store for "do not remember me" and tests (`lumina-discord`)
- [x] The official tier's sign-in without a screen: `OAuth2` with PKCE, scopes
      `identify` and `guilds` only, the checks on the browser's return, token
      exchange and refresh, account and server list (`lumina-discord::oauth` and
      `rest`, `lumina-net`), tested on the loopback address
- [ ] The application registered with Discord and its client id put in
      `OAUTH_CLIENT_ID` (the maintainer: see
      [ADR 0003](adr/0003-discord-access-model.md) and
      [`DISCORD-ACCESS.md`](DISCORD-ACCESS.md))
- [x] The sign-in screen: Settings, Account. Opens Discord's page in the
      browser (the address can be copied if it does not open), waits for it
      on the loopback address, shows who signed in and the server list instead
      of the preview, and signs out (the grant is ended with Discord). Only
      the account and the servers: no channels or messages with this tier.
      Disabled, with the reason, while the application is not registered
      (`lumina-app::account`)
- [x] The credential store backed by the operating system's (Credential
      Manager, Keychain, Secret Service), so the refresh token survives a
      restart and the user does not sign in at every start. The user can turn
      it off in Settings ("Keep me signed in", on by default), which removes
      what was kept; signing out removes it too. Every refresh token Discord
      grants is kept at once, because each is good once. Tested with fakes and
      the `keyring-core` mock; **not yet run against the real Windows, macOS or
      Linux stores** (`lumina-app::{os_store, keep}`)
- [x] Gateway connection: the loop that drives `Link` over a socket, with
      capped backoff (`lumina-discord::connection`), and the WebSocket transport
      (`lumina-net`), tested on the loopback address. Not yet run against
      Discord, and not yet started from the window
- [x] The session tier's consent in the window: Settings, "Your own account"
      shows the notice, records that it was accepted (its version and the date,
      in the settings file; a record for another version is ignored), and turns
      it off again by deleting the record and the credential of that tier
      (`lumina-app::session`)
- [x] The session tier's sign-in with the account's credentials: email or phone
      number, password and the second factor the account has (authenticator
      app, text message, backup code); a captcha is not solved but said; the
      token goes to the credential store and the window shows the account and
      the servers, labelled "Own account (not official)". Written from the
      community's notes on an interface Discord does not document and **never
      run against Discord**
      (`lumina-discord::login`, `lumina-net`, `lumina-app::own_account`)
- [x] The session tier's chat connection, read only: once signed in, the
      window opens the gateway (no intents, and still says "lumina" in the
      identify message; the ready of a user's account describes its servers in
      full and lists its direct conversations), shows the servers, their text
      channels, the direct messages (newest first, with unread marks on Home)
      and live messages, reads
      the newest messages of a channel over REST the first time it is opened,
      and says in words how the connection is going (connecting, lost, refused).
      It ends when the user signs out or turns the tier off. **Never run against
      Discord.** Open: for the servers of a large account Discord may send a
      user's account only the events of servers it asks to follow (a
      subscription), which is not built, and not guessed: the community's notes
      (docs.discord.food, read 2026-12-06) list the commands (opcode 37, and 14,
      deprecated) and say a user's identify may ask Discord to "stop sending
      non-stateful events for guilds without a subscription", but give no
      payload and do not say which events are withheld. A frame invented from
      memory and sent from a real account could get the connection closed on
      every large server, so it waits for a source that states it
      (`lumina-discord::{gateway, rest, State}`, `lumina-net`, `lumina-app::live`)
- [ ] The session tier's QR code sign-in. Waits for the maintainer: the gateway
      behind it is documented as accepting only the `Origin` of Discord's own
      web client ([ADR 0003](adr/0003-discord-access-model.md))
- [x] REST rate-limit bookkeeping without I/O (`RateLimiter`)
- [x] What the connection knows, built from events, with a bounded window of
      messages per channel and in total (`State`)
- [x] Servers and their text channels (session tier; the official tier lists servers only)
- [x] Direct messages and group conversations (session tier; read only)
- [x] Messages as they are: attachments named, "(edited)", the notes of the system told as what the author did,
      edits and deletions followed live (`lumina-discord::State`,
      `lumina-app::body`)
- [x] Mentions, channels, custom emoji, times and links written as words, not
      as Discord's `<@123>` codes (`lumina-app::body`)
- [x] Markdown as Discord's chat uses it, read with a bounded parser: bold,
      italic, underline, strikethrough, code and code blocks, `||spoilers||`
      (hidden until clicked), quotes, headings, small print and lists
      (`lumina-app::markdown`)
- [x] Web addresses in messages are links. A click only asks; the address is
      shown in full and opened in the browser if the user says yes. Only
      `http` and `https` addresses are ever links, and `[words](address)` is
      shown as typed so that words cannot hide where a link goes
- [x] Older messages on request: a button above the first message reads the
      ones before it, until the beginning of the channel or the window of a
      channel (`WINDOW`) is reached
- [x] Pictures: avatars and server icons (cut round on the pixels), and the
      PNG, JPEG, WebP and GIF (first picture) pictures attached to messages as
      thumbnails that open the original after a question, and the thumbnail
      and image of a link card. Fetched from Discord's content network
      only (`lumina-discord::cdn::ImageUrl`), with no credential, no redirect,
      8 MiB at most, decoded with limits on a thread of their own and kept in a
      bounded cache; Settings, "Pictures" turns it off
      (`lumina-net::PictureClient`, `lumina-app::pictures`). **Never run
      against Discord.**
- [x] Reactions: the emoji under a message with how many people reacted, the
      account's own outlined, kept up to date from the gateway's reaction
      events (add, remove, remove all, remove one emoji); at most twenty
      different ones per message. Custom emoji are written `:name:`, not drawn
      (`lumina-discord::{Reaction, State}`, `lumina-app::{body, view}`)
- [x] Threads and forum posts, read only: the active threads of a server (the
      ones Discord sends with it, and those it announces: created, changed,
      archived, deleted, or listed again) are listed under their channel in the
      sidebar, newest first, eight at most with a line for the rest, and the
      posts of a forum under the forum; opening one reads its messages like
      any channel. Archived threads are not known (Discord lists only the
      active ones, the rest would be asked for over REST) and nothing can be
      written in one. Written from the community's notes like the rest of the
      session tier and never run against Discord
      (`lumina-discord::{Guild, Event, State}`, `lumina-app::{shell, view}`)
- [x] Replies: a line above the message says whom it replies to and what that
      said (the first line, shortened), or that the message is not available.
      Only what Discord sends with the reply is read: no chain of replies is
      followed and nothing is fetched (`lumina-discord::Reply`,
      `lumina-app::body`)
- [x] Link cards (what Discord calls embeds) drawn as cards: provider, author,
      title (a link that asks first), description with its markup, fields,
      footer and the colour of the edge, every part bounded and read loosely so
      that an odd one never loses the message
      (`lumina-discord::Embed`, `lumina-app::{body, view}`). The thumbnail and
      the image of a card are drawn when they are on Discord's content network
      or its proxy for links (`cdn::HOSTS`); anything else is never fetched.
      Open: videos are not played, so a card that is only a video is named
- [x] Message list with a bounded window of rows: a channel keeps its newest
      500 messages (`WINDOW`), paging back stops there and says so instead of
      dropping the newest, and scrolling does not rebuild the view (nothing
      listens to the scroll position). Measured in
      [ADR 0001](adr/0001-ui-framework.md), "What was found"

## M5: Messaging

- [x] Sending messages (session tier, text only): the user's own act, one
      request at a time, no retry and no queue, a `nonce` so that a repeat is not
      a second message ([ADR 0003](adr/0003-discord-access-model.md), "The
      session tier may write"). Never run against Discord
- [ ] Attachments
- [x] Replies, reactions, edits and deletions (session tier): press a message to
      reply, react with five quick emoji or press a chip, and edit or delete
      one of your own (deleting asks first)
- [ ] Emoji and GIF pickers
- [ ] Threads and forum channels: starting, writing in and finding archived
      ones (the read-only part is under M4)
- [ ] Notifications

## M6: Plugins

- [x] Plugin runtime and API surface: `lumina-plugin-host` loads a WebAssembly
      module (wasmi), links only the host functions whose permission was
      granted, bounds every call (fuel, memory, host calls) and stops a plugin
      that fails; the interface is in [`PLUGINS.md`](PLUGINS.md)
- [x] Permission enforcement in the runtime: a plugin that imports what it was
      not granted does not load; sending is only a user's act (no auto-reply)
- [x] Permission prompts and the plugin manager, without running anything:
      Settings, "Plugins" lists the plugins found, what each asks for (the
      sensitive ones warned about) and lets the user turn each on and allow each
      permission, all off by default (`lumina-app::{plugins, settings}`)
- [x] Running the plugins that are on, from the window, on a thread of their
      own: log, private storage, a panel above the message box and the text of
      the messages on screen (for those allowed to read them); a plugin that
      fails is stopped and the window says so (`lumina-app::plugin_run`)
- [x] Styling for plugins: a plugin allowed `ui.style` sets the accent colour
      of the window while it runs. The window uses it only if it reads on the
      theme (the same contrast text needs, on the background, the panels and
      the raised plates), says in Settings, "Plugins" when it does not, and goes
      back to the theme's own accent when the plugin is turned off, stopped,
      loaded afresh or loses the permission (`lumina-app::{plugin_run, look}`)
- [ ] What a plugin may do that this build does not offer yet: notifications,
      the network and, as a user's act only, sending
- [x] Example plugins (`examples/plugins`, tested against the runtime) and the
      guide to writing one ([`PLUGINS.md`](PLUGINS.md), "Writing a plugin"),
      with a recipe for Rust (`wasm32-unknown-unknown`, `no_std`), tried against
      the runtime

## M7: Voice and video

- [ ] Voice channels, including Discord's end-to-end encrypted voice protocol
- [ ] Video calls and screen sharing

## M8: Distribution

- [ ] Signed installers for Windows, macOS and Linux
- [ ] Auto-update
- [ ] Theme gallery
- [ ] First tagged release
