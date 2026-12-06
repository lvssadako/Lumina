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
- [ ] [ADR 0003](adr/0003-discord-access-model.md): decide how Lumina connects to
      Discord, and write the user-facing risk notice that goes with it
- [ ] [ADR 0002](adr/0002-plugin-runtime.md): choose the plugin runtime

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
      (`ThemeReloader`); picking up new or deleted theme folders on its own is
      not done yet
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
cannot sign in yet ([ADR 0003](adr/0003-discord-access-model.md)), and the window
says so instead of pretending.

- [x] Window, layout and navigation scaffold: server rail, back and forward
      buttons, user bar, Home, server and Settings pages
- [x] Made-up channels and conversation (`sample`), to judge a theme on
      something that looks like chat: avatars, a highlighted mention, long
      lines that wrap, a composer that says why it does nothing
- [x] Theme applied to every surface, including glass and a pre-blurred wallpaper
- [x] Settings screen with the theme picker, theme credits and load problems
- [x] Remember the chosen theme between runs (`settings.toml`)
- [x] Keyboard: a shortcut for every navigation button, for switching theme and
      for moving between text fields, listed in Settings; text fields show a
      focus ring (`keys`)
- [ ] Accessibility, the rest: focus and focus rings for buttons, and
      screen-reader support. iced 0.14 has neither (buttons cannot take focus and
      there is no accessibility tree), so this waits on upstream or on a new ADR;
      see [ADR 0001](adr/0001-ui-framework.md)
- [ ] Check the remaining [ADR 0001](adr/0001-ui-framework.md) risks (IME and
      emoji input, accessibility) on all three systems

## M4: Discord, read-only

- [ ] Sign-in and secure credential storage in the OS credential store
- [ ] Gateway connection with heartbeat, resume and reconnect
- [ ] Servers, channels and direct messages
- [ ] Message list with virtualised scrolling, markdown, embeds and attachments

## M5: Messaging

- [ ] Sending messages and attachments
- [ ] Replies, reactions, edits and deletions
- [ ] Emoji and GIF pickers
- [ ] Threads and forum channels
- [ ] Notifications

## M6: Plugins

- [ ] Plugin runtime and API surface
- [ ] Permission prompts and enforcement
- [ ] Plugin manager UI
- [ ] Example plugins and a developer guide

## M7: Voice and video

- [ ] Voice channels, including Discord's end-to-end encrypted voice protocol
- [ ] Video calls and screen sharing

## M8: Distribution

- [ ] Signed installers for Windows, macOS and Linux
- [ ] Auto-update
- [ ] Theme gallery
- [ ] First tagged release
