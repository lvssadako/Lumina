# Architecture

This document explains how Lumina is organised and the rules that keep it that
way. It describes what exists **today** and marks what is still undecided.

## Overview

Lumina is a Cargo workspace. Each crate has one job, and dependencies only point
in one direction.

```mermaid
graph TD
    app[lumina-app<br/><i>binary: lumina</i>]
    theme[lumina-theme]
    plugin[lumina-plugin]
    discord[lumina-discord]
    net[lumina-net]
    core[lumina-core]

    app --> theme
    app --> plugin
    app --> discord
    app --> net
    app --> core
    net --> discord
    theme --> core
    plugin --> core
```

This is the **target** graph. Today `lumina-app` depends on `lumina-core`,
`lumina-theme`, `lumina-discord`, `lumina-net` (for the sign-in), the
credential-store crates of the operating system (`keyring-core` and one store
per OS) and the [iced](adr/0001-ui-framework.md) toolkit; the edge to `lumina-plugin` is added
when the plugin runtime exists.

`lumina-discord` has no dependency on the other library crates. It is shown
connected to the app and to `lumina-net` only, on purpose: the Discord layer
must stay usable and testable without a window, a theme, a plugin or a socket.

## Crates

| Crate | Responsibility | State |
| --- | --- | --- |
| `lumina-core` | Types shared by several crates: `ExtensionId` (validated kebab-case identifier) and `is_safe_relative_path` (path-traversal guard). Kept tiny on purpose. | Implemented |
| `lumina-theme` | The `theme.toml` format: `Theme`, `Palette`, `Color` (with WCAG contrast maths), wallpaper and effects. Parses and validates, loads theme folders from disk (`scan_themes`, `ThemeCatalog`, `ThemeReloader`), turns a wallpaper into a theme (`import_wallpaper`), decodes wallpaper images (untrusted input, with hard limits), derives a palette from their pixels (`extract_palette`) and prepares the wallpaper as a blurred, dimmed `Backdrop` of plain pixels; does not draw. | Implemented |
| `lumina-plugin` | The `plugin.toml` format and the `Permission` model. Parses and validates; does not run plugins. | Implemented |
| `lumina-plugin-host` | The plugin runtime ([ADR 0002](adr/0002-plugin-runtime.md)): loads a WebAssembly module with `wasmi`, links only the host functions whose permission was granted (`Granted`; the table is `abi::FUNCTIONS`), bounds every call (`Limits`: fuel, memory, host calls) and stops a plugin that fails. What a plugin can ask of the application is the `Services` trait, one per plugin. Sending a message works only while the plugin handles a user's action, never from an event. Depends on `lumina-core`, `lumina-plugin` and the engine only: no Discord, UI or theme code, so no credential can reach it. `lumina-app` runs the plugins the user turned on (`plugin_run`), on a thread of its own. | Partial |
| `lumina-discord` | Gateway, REST and (later) voice, in the two tiers of [ADR 0003](adr/0003-discord-access-model.md). Today no sockets: the redacting `Token` type, `Access` (official by default, session only as an opt-in), the notice the user must read first (`NOTICE`), the `Consent` record of having accepted it, `Snowflake` ids, `State` (the account, the servers and a bounded window of recent messages per channel, folded from gateway events: what the window reads), `RateLimiter` (how long to wait before a REST request, from the rate-limit headers, with no clock of its own), the `CredentialStore` trait with an in-memory `MemoryStore` (the store backed by the operating system belongs in the application), plain data for accounts, servers, channels and messages read from untrusted JSON (`User`, `Guild`, `Channel`, `Message`, `Timestamp`), and the gateway protocol as a state machine over plain text with no socket and no clock (`gateway::Link`: hello, identify, heartbeats, resume, close codes; messages are size-capped and the resume address must be a host of `discord.gg`), and `Link::for_account` (a user's account identifies without intents), `Ready::described` and `Ready::direct` (the servers a user's ready describes in full, and the account's direct conversations, which `State` keeps newest first and bounded), `rest::parse_history` (the newest messages of a channel, or the ones before a message, size-capped and read message by message), messages with their kind, edit time, attachments and cards (each list bounded; the parts of a card are read loosely and capped: a part of the wrong type is no part, an address is dropped rather than cut), and the edit, deletion and reaction events that `State` applies (a message keeps at most twenty different reactions, as Discord allows), the active threads of a server (`Guild::threads`: newest first, at most two hundred, read loosely from the server's description and kept up to date by the thread events; archived ones are not known), and the loop that keeps a `Link` alive over any `Socket` (`connection::run`: opens a connection through a `Connector`, feeds and answers the link, reconnects with a capped, jittered `Backoff`, stops on request or when Discord refuses for good), tested with a scripted socket and a clock that jumps; and the official tier's sign-in as pure rules with no network and no randomness (`oauth`: `OAuth2` authorization code grant with PKCE, the two scopes `identify` and `guilds`, the checks on the browser's return (`state`, issuer), token forms and answers; `rest`: the two questions it asks, what a status means, the size-capped parsing of the answers); and the session tier's sign-in with the account's credentials, also as rules with no network (`login`: `Identifier`, `Password` and `SecondFactorCode` that print as nothing and are overwritten when dropped, the request bodies written into one buffer that is overwritten too, how the answers to the password and to the code are read, how a refusal is told apart: wrong password, wrong code, captcha (only noticed, never solved), new place to confirm, disabled, suspended, too many requests; no word of what the server said is put in an error); and `cdn` (`ImageUrl`, an address checked to be `https` on Discord's content network, with no user name, port or `..`, which is the only kind of address the picture fetcher accepts; the addresses of avatars and icons are built from checked ids and hashes, and an attachment's address is dropped, and the file only named, if it is not one); and `write`, what the session tier writes, as rules with no network (`Draft`: a text with something in it and at most 2000 characters, never cut and never printed; `Nonce`; `Write`: the request for sending, replying, editing, deleting, reacting and taking a reaction back, with its address checked and the emoji percent-encoded; nothing here decides when to write, and every user of it is an act of the user in the window). | Partial |
| `lumina-net` | The code that touches the network, apart from `lumina-discord` so that the Discord layer stays testable without sockets: `WebSocketConnector` and `WebSocket`, the gateway transport (tungstenite over rustls with the bundled Mozilla roots, a time limit on every wait, messages capped at the protocol's limit; only ever connects to a `GatewayUrl`); `HttpsClient`, the blocking HTTPS requests of the official tier and of the session tier (its sign-in and the history of a channel) (ureq over the same rustls: only the addresses of `https://discord.com` that `lumina-discord` provides, no redirects, size and time limits, `Lumina/<version> (unofficial client)` as its `User-Agent`); `CallbackServer`, the listener on `127.0.0.1` that the browser returns to after Discord's login page; `HttpsClient::write`, which makes one `Write` for the user's token (one request, no redirect, no retry: a refusal, a wait or an answer that cannot be read is a typed error); `PictureClient`, the fetcher of avatars, icons and attached pictures (an `ImageUrl` only, so only Discord's content network and the proxy it serves link pictures through; no credential of any kind, no redirects, at most 8 MiB, `image/*` answers only, a time limit); and `random_bytes` from the operating system. Tested against servers on the loopback address; never run against Discord yet. | Partial |
| `lumina-app` | The `lumina` binary and the only crate that knows iced. It works out where the user's files live (`paths`), remembers the chosen theme (`settings`), turns a dropped wallpaper into a theme (`import`), applies edits to the theme in use (`watch`, `ThemeReloader`), maps keys to actions (`keys`), loads the built-in and user themes into a `ThemeCatalog` (`themes`), finds the plugins in the plugins folder, reads their manifests strictly and remembers what the user decided about each (`plugins`, `settings`: off, nothing allowed, until the user says so), runs the ones that are on and what they may do (`plugin_run`: a worker thread that owns the loaded plugins and does every call into them, so the window never waits; a `Services` of its own for each plugin, with a private storage whose keys never become paths, the text of its panel, and the text of the messages on screen only if it may read them; the accent colour is used by the window only if it reads on the theme, and goes back with the plugin; sending, notifications and the network answer "not available"; a plugin that fails is stopped and the window says so), keeps the state of the window as plain data (`app`, `shell`) next to a `lumina_discord::State` that the window reads its servers, channels and messages from, fills that state with a made-up session sent as gateway events (`preview`), formats message times in the computer's own time zone (`when`: the zone is a parameter, read from the system with `jiff`, so the rules are tested for any zone), turns a `Palette` and `Effects` into iced styles (`look`) and draws the window (`view`), and runs the official tier's sign-in (`account`: the order of the steps over two small traits that `lumina-net` implements, on a thread of its own that reports back as a stream, so the window never waits on the network; what the window shows of it; the words for what went wrong), keeps the sign-in between runs in the credential store of the operating system (`os_store`: the Credential Manager, the Keychain or the Secret Service behind the `CredentialStore` trait, through the `keyring-core` crates, which are only in this crate; `keep`: what becomes of each token Discord grants, according to the user's choice; `blocking`: store calls run on threads of their own, because the system may ask the user to unlock it), and restores that sign-in at the next start only if the settings say one was kept, and asks for the session tier's consent in Settings (`session`: the notice read in the window, accepted or declined, then the `Consent` record written to the settings file with the notice's version and the date, never read back for a different version; turning it off deletes the record and the credential the session tier keeps), and signs in to the session tier with the account's credentials (`own_account`: the form, the second-factor code, the account and the kept token as a state machine with no I/O, and the one request of each step on a thread of its own; the user bar says "Own account (not official)" while it is in use), and connects that account to Discord's chat (`live`: the gateway loop of `lumina-discord::connection` on a thread of its own, reporting back as a stream; a `Live` value says how it is going and ignores what a run that was stopped or replaced still reports; the newest messages of a channel are read over REST when it is first opened, older ones when the user asks; `body` works out what a message shows: its text with mentions, channels, emoji, times and links written as words, its files named, the cards Discord made from links turned into the words of their parts (its thumbnail and image are drawn if they are on those hosts, and a card that is only a video is named), a note of the system, the line above a reply and the reactions under a message; `markdown` reads what a person typed: bold, italic, underline, strikethrough, code, spoilers, quotes, headings, lists and web addresses, with bounds on length, blocks, depth and work, and anything unclosed stays as typed; a web address is opened only after the user says yes in the window, and only if it is `http` or `https`; both only read; `compose` is the message box of the session tier: what is typed and what it is for (a message, a reply, the edit of one of the user's own), which message was pressed, and the one request under way (one request at a time, no retry and no queue, the wait Discord asks for is honoured, one unsent text is kept per channel, and the same text to the same place is sent with the same `nonce`), and the window offers it only while the account of the session tier is connected, never in the preview or with the official sign-in; what the user typed is never printed; `pictures` turns what `PictureClient` returned into pixels: decoded as PNG, JPEG, WebP or GIF (first picture) within limits of size and memory, shrunk, cut round for avatars and icons, and kept in a cache bounded in entries and bytes, with a few fetches at a time, each on a thread of its own; only the pictures on screen are asked for, and Settings, "Pictures", turns it all off). The shell runs on **made-up preview data** until the user signs in; after that it shows the account and the server list, the only things the official tier gives (the session tier also shows channels and messages) ([ADR 0003](adr/0003-discord-access-model.md)). The token that ends the grant is kept in memory only; the refresh token is the one that may be kept, in the credential store and nowhere else, never in the settings file. Will wire in the gateway for the session tier and host the plugin runtime. | Partial |

## Dependency rules

1. `lumina-core` depends on no other workspace crate.
2. `lumina-theme` and `lumina-plugin` depend only on `lumina-core`. They never
   depend on each other or on `lumina-discord`.
3. `lumina-discord` depends on no UI, theme or plugin code, and on no socket or
   TLS library. `lumina-net` may depend on `lumina-discord` and on network
   libraries, never on UI, theme or plugin code.
4. Only `lumina-app` (or a future `lumina-ui` crate it depends on) may depend on
   a GUI toolkit. Every other crate stays free of rendering code so that it can
   be unit-tested headlessly.
5. No cycles. If two crates need the same type, move it down into `lumina-core`.

## Design principles

- **Themes are data, not code.** A theme is a validated TOML file. It can be
  shared, diffed and reviewed. It cannot execute anything.
- **Manifests are untrusted input.** Themes and plugins come from third parties.
  Schemas are strict (`deny_unknown_fields`), versioned (`schema`), and every
  path goes through `is_safe_relative_path`.
- **Parse, don't validate.** Invalid states are made unrepresentable with types
  (`ExtensionId`, `Color`, `Permission`) so the rest of the code never re-checks.
- **Secrets are hard to leak.** Credentials live in `Token`, which has no
  `Display` or `Serialize` and a redacting `Debug`.
- **Permissions are explicit.** A plugin can only use what its manifest
  requested and the user approved.
- **No `unsafe`.** `unsafe_code = "forbid"` is set for the whole workspace.

## Data flow (target design)

```text
theme.toml ──► lumina-theme ──► Theme ─────────────┐
                                                    ├──► lumina-app ──► window
wallpaper ───► palette extraction ──► Palette ──────┘        ▲
                                                             │
Discord ◄──► lumina-discord ──► events/state ────────────────┤
                                                             │
plugin.toml ─► lumina-plugin ─► lumina-plugin-host (wasmi) ──┘
```

## Open decisions

These are tracked as architecture decision records. Until they are decided, do
not build on assumptions about them.

| Decision | Record |
| --- | --- |
| Which UI framework renders the interface | [ADR 0001](adr/0001-ui-framework.md) (decided: iced) |
| How plugins are executed and sandboxed | [ADR 0002](adr/0002-plugin-runtime.md) (decided: WebAssembly) |
| How Lumina authenticates and talks to Discord | [ADR 0003](adr/0003-discord-access-model.md) (decided: official APIs by default, session access as an opt-in) |
