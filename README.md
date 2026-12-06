# Lumina

**A native, theme-first desktop client for Discord, written in Rust.**

[![CI](https://github.com/lvssadako/Lumina/actions/workflows/ci.yml/badge.svg)](https://github.com/lvssadako/Lumina/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
![Status: pre-alpha](https://img.shields.io/badge/status-pre--alpha-orange.svg)

Lumina is built around one idea: your chat app should look and feel the way you
want. Themes are driven by wallpapers, with colours extracted automatically, and
everything from blur and glass effects to fonts and accents can be customised or
shared as a theme package. A plugin system, in the spirit of BetterDiscord and
Vencord, extends the client without touching its core.

> [!WARNING]
> **Lumina is pre-alpha and cannot connect to Discord yet.** Today it has the
> theme and plugin file formats with validation, a safe credential type, the
> theme engine, and a window that shows **made-up servers and messages** so that
> themes can be tried: you can switch theme, edit one and see it change, and make
> a theme from your own wallpaper. Read the [disclaimer](#disclaimer) before using
> any third-party Discord client.

## Goals

- **Theme-first.** Wallpaper-driven themes, with a palette extracted from the
  image, live switching and a shareable theme format.
- **Native and fast.** No Electron, no bundled browser. Low memory use, quick
  startup.
- **Extensible, but safe.** Plugins declare the permissions they need and run
  inside a sandbox the user controls.
- **Polished.** Consistent, accessible, carefully animated interface.
- **Cross-platform.** Windows, macOS and Linux.

## Status

| Area | State |
| --- | --- |
| Theme format and validation (`lumina-theme`) | Implemented |
| Plugin manifest and permission model (`lumina-plugin`) | Implemented |
| Safe credential type (`lumina-discord::Token`) | Implemented |
| Theme loading from disk, wallpaper decoding, palette extraction | Implemented |
| User interface | Early: window shell on made-up preview data (servers, channels, messages), live theme switching and editing, wallpaper import, keyboard shortcuts ([iced](docs/adr/0001-ui-framework.md)) |
| Discord connection (gateway and REST) | Started: the access model is decided ([official APIs by default, own-account access as an opt-in](docs/DISCORD-ACCESS.md)) and the gateway protocol and the loop that keeps it alive exist, and so do the rules, the HTTPS requests and the loopback listener of the official tier's `OAuth2` sign-in, all tested on the loopback address; Settings has a sign-in screen for it (which stays switched off, saying why, until the application is registered with Discord; with it the window shows the account and the server list, not channels or messages) and the sign-in is kept between runs in the system's credential store (Credential Manager, Keychain or Secret Service) unless you turn that off in Settings; Settings also shows the notice about signing in with your own account, and after you accept it, lets you sign in with your email, password and second-factor code (the window then shows your servers, their text channels and their messages, labelled as an unofficial sign-in, and lets you send a message, reply, react, and edit or delete your own messages, only when you press for it); nothing has been run against Discord, and the credential store has not been tried on the real Windows, macOS or Linux systems |
| Plugin runtime (`lumina-plugin-host`) | Started: WebAssembly ([ADR 0002](docs/adr/0002-plugin-runtime.md)), permissions enforced as host functions that are linked only if granted, bounded calls; tested with small modules; the window does not load plugins yet |
| Voice and video | Planned |

See the [roadmap](docs/ROADMAP.md) for the milestones and the
[architecture decision records](docs/adr/README.md) for the open questions.

## Building from source

You need a recent stable [Rust toolchain](https://rustup.rs). The repository pins
the channel and the required components in `rust-toolchain.toml`.

```sh
git clone https://github.com/lvssadako/Lumina.git
cd Lumina

cargo build --workspace       # build everything
cargo test --workspace        # run the tests
cargo run -p lumina-app       # open the window (preview data until you sign in)
```

On Linux the window needs the usual desktop libraries at run time (X11 or
Wayland, and `libxkbcommon`; on Debian and Ubuntu, `libxkbcommon-x11-0`). It uses
the GPU through `wgpu` and falls back to a software renderer if there is none, so
it also starts on a machine without a graphics driver, only more slowly. Building
and testing need no system packages.

Before sending a pull request, run the same checks as CI:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```

## Project layout

```text
crates/
  lumina-core/      Shared primitives: extension identifiers, path safety
  lumina-theme/     Theme file format, colours, validation
  lumina-plugin/    Plugin manifest and permission model
  lumina-plugin-host/ The plugin runtime: WebAssembly, permission-gated host functions
  lumina-discord/   Discord layer (gateway protocol, connection loop, state), credential type
  lumina-net/       The network: gateway WebSocket, HTTPS for sign-in, loopback listener
  lumina-app/       The desktop application (binary: `lumina`), built with iced
themes/builtin/     Themes that ship with Lumina
docs/               Architecture, file formats, roadmap, decision records
```

Start with [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Themes and plugins

- [Theme format](docs/THEMES.md): palette, wallpaper and effects, with an example.
- [Plugin format](docs/PLUGINS.md): manifest and permissions.

Built-in wallpapers are original work or community-made images released under
CC0 or into the public domain; each one is credited in its folder. Lumina does
not bundle game art or other copyrighted wallpapers. Users can point a theme at
their own images.

## Contributing

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first.
To report a vulnerability, follow [SECURITY.md](SECURITY.md) instead of opening a
public issue.

## Disclaimer

Lumina is an **unofficial** project. It is not affiliated with, endorsed by or
sponsored by Discord Inc. "Discord" is a trademark of Discord Inc.

Using a third-party client with a regular user account can violate
[Discord's Terms of Service](https://discord.com/terms) and may lead to
account restrictions or termination. Lumina therefore uses only what Discord's
official APIs allow by default, and anything beyond that is an opt-in you make
knowingly, after a clear warning: see
[how Lumina connects to Discord](docs/DISCORD-ACCESS.md) and
[ADR 0003](docs/adr/0003-discord-access-model.md). None of that is built yet.
Whatever you choose, you use Lumina at your own risk.

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT license](LICENSE-MIT)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in Lumina by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
