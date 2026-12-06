# CLAUDE.md

Guidance for Claude Code (and any other coding agent) working in this repository.
Humans: see [CONTRIBUTING.md](CONTRIBUTING.md); the rules there apply to you too.

## What this project is

**Lumina** is a native, theme-first desktop client for Discord, written in Rust.
Its identity is wallpaper-driven themes (palette extracted from an image, blur
and glass effects) plus a safe plugin system. It is **pre-alpha**: the file
formats, a few safety types, a window shell on made-up data, the official
tier's sign-in, the session tier's sign-in, its chat connection and its writes, each only on the user's press (never
run against Discord) and a plugin runtime (the window runs the plugins the user turns on, for a subset of what the runtime offers) exist.
Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and
[docs/ROADMAP.md](docs/ROADMAP.md) before starting anything non-trivial.

## Commands

```sh
cargo build --workspace
cargo test --workspace --all-features
cargo fmt --all
cargo clippy --workspace --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
cargo run -p lumina-app            # the binary is called `lumina`
cargo test -p lumina-theme         # one crate
```

These exact checks run in CI on Linux, Windows and macOS. A change is not done
until fmt, clippy (warnings are errors), tests and docs all pass.

CI uses the latest stable Rust. If CI reports a lint you cannot reproduce, run
`rustup update stable` locally: newer clippy releases add lints.

## Layout

```text
crates/lumina-core      ExtensionId, is_safe_relative_path
crates/lumina-theme     theme.toml format, Color (WCAG contrast), validation,
                        theme folder loader, wallpaper decoding, palette extraction,
                        `Backdrop` (blurred, dimmed wallpaper pixels)
crates/lumina-plugin    plugin.toml format, Permission model
crates/lumina-plugin-host  the plugin runtime: WebAssembly (wasmi), permission-gated
                        host functions (`abi`), `Granted`, `Limits`, `Services`
crates/lumina-discord   Discord layer, no sockets: redacting `Token`, access tiers
                        and consent (`Access`, `Consent`, `NOTICE`), `Snowflake`, the
                        plain-data model (`User`, `Guild`, `Channel`, `Message`),
                        the gateway protocol as an I/O-free state machine (`gateway`),
                        the loop that keeps it alive over a `Socket` trait
                        (`connection`), the official tier's sign-in rules (`oauth`:
                        PKCE, scopes, callback checks, token parsing; `rest`:
                        account and server list), the session tier's sign-in
                        rules (`login`: redacting `Password`/`SecondFactorCode`,
                        requests, answers) `cdn`: checked addresses of avatars, icons and
                        attached pictures, and `State`, the bounded read
                        model the window shows
crates/lumina-net       the network, the only crate with sockets and TLS (rustls, ring):
                        the gateway WebSocket, the HTTPS client of the official
                        tier, the loopback listener for the sign-in's return,
                        the picture fetcher (no credential)
crates/lumina-app       binary `lumina`; the only crate that knows iced: window state
                        (`app`, `shell`, made-up `preview` session fed in as gateway events, `when`
                        for message times in the user's own time zone, via
                        `jiff`), styles from a
                        palette (`look`), drawing
                        (`view`), config and themes folders (`paths`), saved choices
                        (`settings`), wallpaper import form (`import`), theme
                        catalog (`themes`), a polling clock (`watch`),
                        keyboard shortcuts (`keys`), the official tier's sign-in
                        flow and what the window knows of it (`account`), the
                        system's credential store (`os_store`) and what is kept in
                        it (`keep`), work done off the interface's thread
                        (`blocking`), the session tier's consent shown and
                        remembered in Settings (`session`), the sign-in
                        with the account's credentials (`own_account`) and
                        the chat connection that follows it (`live`: the
                        gateway on a thread of its own), `compose` (the message
                        box: one request at a time, no retry, no queue), what a
                        message shows (`body`: mentions and emoji as words;
                        `markdown`: bold, italic, code, spoilers, quotes,
                        lists, links, all bounded; `pictures`: decoded
                        within limits, round, in a bounded cache).
                        Runs on made-up preview data until the user signs in; the
                        official sign-in shows the account and the server list
                        only, the session tier also channels and messages
themes/builtin/         built-in themes: `<id>.toml` (palette only) or `<id>/` with
                        theme.toml, wallpaper and PROVENANCE.toml (tests check all)
examples/plugins/       two example plugins (`.wat` source and its `.wasm`), tested by
                        `lumina-plugin-host/tests/examples.rs`
docs/                   ARCHITECTURE, THEMES, PLUGINS, ROADMAP, adr/
```

Dependency rules (details in ARCHITECTURE.md):

- `lumina-core` depends on no workspace crate.
- `lumina-theme` and `lumina-plugin` depend only on `lumina-core`, never on each
  other or on `lumina-discord`.
- `lumina-plugin-host` depends on `lumina-core`, `lumina-plugin` and the Wasm
  engine only: never on `lumina-discord`, the UI or the network, so that no
  credential can be reached from a plugin.
- `lumina-discord` depends on no UI, theme or plugin code, and on no socket or
  TLS library: those live in `lumina-net`, which depends on `lumina-discord`.
- GUI-toolkit code (iced) lives only in `lumina-app` (or a UI crate it depends on).
- No dependency cycles. Shared types go down into `lumina-core`.

## Conventions

- **Edition 2024**, stable toolchain (`rust-toolchain.toml`).
- Dependencies are declared once in the root `Cargo.toml` under
  `[workspace.dependencies]`; crates use `dep.workspace = true`. Add new
  dependencies there, with the narrowest feature set that works.
- Every crate has `[lints] workspace = true`. The workspace enables clippy
  `pedantic` and forbids `unsafe_code`. Do not add `#[allow(...)]` to silence a
  lint without a comment explaining why; prefer fixing the code.
- Every public item has a doc comment (`missing_docs`), and fallible public
  functions have a `# Errors` section.
- Libraries return typed errors with `thiserror`; do not use `unwrap` or
  `expect` outside tests. Use `tracing` for logging, never `println!` in
  library code.
- Parse, don't validate: model invariants as types (`ExtensionId`, `Color`,
  `Permission`) rather than re-checking strings.
- Tests live next to the code (`#[cfg(test)] mod tests`). Cover failure cases,
  not only the happy path. Doc examples are tests too.
- Commit messages follow Conventional Commits (`feat(theme): ...`).
- `Cargo.lock` is committed (this is an application).

## Security and legal rules (do not bend these)

1. **Never log, print, serialise or put a Discord token in an error message.**
   Credentials are always the `lumina_discord::Token` type. Do not add `Display`,
   `Serialize` or a non-redacting `Debug` to it. Tokens go to the OS credential
   store, never to plain files.
2. **Manifests are untrusted input.** Keep `#[serde(deny_unknown_fields)]`, keep
   the `schema` version check, and pass every path from a manifest through
   `lumina_core::is_safe_relative_path` before using it.
3. **Plugin permissions are enforced, not advisory.** Never add a way for a
   plugin to act without having requested the matching `Permission`.
4. **Only artwork we may redistribute.** Built-in wallpapers are either original
   work or freely licensed images made by the community (the maintainer's
   decision), and nothing else. Accepted licences are CC0 and public domain
   only (the `License` enum in `lumina-theme`): the files are resized,
   re-encoded and shipped inside the binary, so no attribution, share-alike,
   non-commercial or no-derivatives terms. Every wallpaper folder has a
   `PROVENANCE.toml` (author, source page, file, licence, changes) that a test
   checks. Do not add wallpapers, icons or fonts from games, anime or other
   franchises, or fan art of them, even if some licence is attached, and do not
   name those franchises in built-in assets. Wallpaper-driven "inspired by"
   looks come from the user's own images plus palette extraction.
5. **No account automation.** No self-bot, mass-action, scraping or auto-reply
   features.
6. **Do not publish releases or installers** without the maintainer's explicit
   go-ahead, and do not remove the README disclaimer. ADR 0003 is accepted, but
   whether and how to distribute is still the maintainer's call and the risk
   notice has to be checked against Discord's current terms first.
   The session tier of ADR 0003 is never enabled by default, an update, a
   settings file, a plugin or a flag: only by the user, in the window, after the
   notice.
   A password or a second-factor code is held only for the sign-in, in a
   redacting type, and never logged or written anywhere.
7. No `unsafe` code.

## Open decisions: do not assume the answer

| Decision | Record | What it blocks |
| --- | --- | --- |
| ~~UI framework~~ | [ADR 0001](docs/adr/0001-ui-framework.md): **iced**, accepted 2026-12-05 | nothing; UI work may start |
| ~~Plugin runtime~~ | [ADR 0002](docs/adr/0002-plugin-runtime.md): **WebAssembly (wasmi)**, accepted 2026-12-06 | nothing; the runtime may be built, but not shipped in a release without the maintainer's go-ahead |
| ~~How Lumina talks to Discord~~ | [ADR 0003](docs/adr/0003-discord-access-model.md): **official APIs by default, session access only as a labelled opt-in** (option C), accepted 2026-12-06 | nothing, except the points it leaves open (distribution, notice text, registering the `OAuth2` application and its client id; the official tier itself signs in with an `OAuth2` application, decided 2026-12-06; the session tier signs in with the account's credentials or a QR code, decided 2026-12-06, and identifies itself honestly as Lumina, never as Discord's own app; the QR code is not built because its gateway wants the `Origin` of Discord's own web client): ask the maintainer |

If a task needs one of these, **stop and ask the maintainer** rather than picking
silently. If the maintainer decides, update the ADR (status, decision,
consequences) in the same change as the code, and update the index in
`docs/adr/README.md`.

## Suggested next steps

In order, see [docs/ROADMAP.md](docs/ROADMAP.md) for the full list:

1. M3, finish the application shell in `lumina-app`. The window, server rail,
   navigation, user bar, theme picker and live theme switching exist, on made-up
   preview data that the window labels as such: the Discord connection must not
   be faked as if it worked.
   Still open: screen-reader support and focus rings on buttons (iced 0.14 has
   neither; see ADR 0001, "What was found").
2. Check the remaining risks listed in ADR 0001 early (IME and emoji input,
   accessibility) on Windows, macOS and Linux. The long message list is measured
   (see "What was found"): keep a bounded window of rows.
3. M4, Discord, follows [ADR 0003](docs/adr/0003-discord-access-model.md): the
   official tier first, the session tier only behind its labelled opt-in. Stop
   and ask on the points the ADR leaves open. Plugins follow
   [ADR 0002](docs/adr/0002-plugin-runtime.md): WebAssembly, every permission
   a host function linked only if granted.

## Definition of done

- fmt, clippy, tests and `cargo doc` pass with no warnings.
- New behaviour has tests, including failure cases.
- Public items are documented; affected files in `docs/` are updated.
- Dependency rules and security rules above still hold.
