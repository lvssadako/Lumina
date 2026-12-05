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

- [ ] [ADR 0001](adr/0001-ui-framework.md): choose the UI framework after a spike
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
- [ ] Live switching and applying reloads in the UI (needs the UI framework)
- [x] Freely licensed (CC0 or public domain) community wallpapers for the
      default wallpaper-driven themes, embedded with their credits
      (`BuiltInTheme`)
- [x] Import-your-own-wallpaper, core logic (`import_wallpaper`, `ThemeCatalog`)
- [x] The application loads the built-in and user themes at startup and logs
      what it found (`lumina-app`)
- [ ] Import-your-own-wallpaper in the UI (needs the UI framework)

## M3: Application shell

- [ ] Window, layout and navigation scaffold in the chosen framework
- [ ] Theme applied to every surface, including glass and blur effects
- [ ] Settings screen, including the theme picker
- [ ] Accessibility pass: keyboard navigation, focus rings, screen-reader labels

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
