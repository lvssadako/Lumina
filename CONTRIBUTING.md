# Contributing to Lumina

Thanks for your interest in Lumina. This guide explains how to set up the
project and what a good contribution looks like.

## Ground rules

- **Never post a Discord token** in an issue, a pull request, a log or a
  screenshot. If you think you leaked one, reset your Discord password
  immediately: that invalidates the token.
- **Only artwork we may redistribute.** Wallpapers that ship with Lumina must
  be your own work or a community-made image under CC0 or in the public
  domain, with a `PROVENANCE.toml` recording the author, source page and
  licence (see [docs/THEMES.md](docs/THEMES.md#artwork-policy)). Do not add
  icons or fonts unless you created them or their licence allows
  redistribution under this project's terms. Official art from games and anime
  is copyrighted and will not be accepted, even as a "default theme".
- **No automation features.** Lumina is a client for a human to use. Features
  that automate an account (auto-replies, mass actions, scraping) will not be
  accepted.
- Be kind and constructive in reviews and discussions.

## Setting up

1. Install Rust with [rustup](https://rustup.rs). The pinned channel and
   components are applied automatically from `rust-toolchain.toml`.
2. Fork and clone the repository.
3. Verify your setup:

   ```sh
   cargo test --workspace
   ```

## Before you open a pull request

CI runs these checks on Linux, Windows and macOS. Run them locally first:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
```

Then check that your change:

- has tests for new behaviour and for the failure cases, not only the happy path;
- documents every public item (`missing_docs` is a warning, and CI denies warnings);
- updates the relevant file in `docs/` when it changes a file format, a public
  API or an architectural decision;
- adds no `unsafe` code (it is forbidden workspace-wide);
- never logs or prints credentials.

## Commits and pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org): `feat:`,
  `fix:`, `docs:`, `refactor:`, `test:`, `chore:`, optionally with a scope such
  as `feat(theme): ...`.
- Keep pull requests focused. One topic per pull request is easier to review.
- Describe *why* the change is needed, not only what it does.

## Proposing larger changes

For anything that affects the architecture (UI framework, plugin runtime,
how Lumina talks to Discord), open an issue first. Significant decisions are
recorded as short [architecture decision records](docs/adr/README.md).

## Contributing themes

Themes are plain TOML. See [docs/THEMES.md](docs/THEMES.md) for the format. A
built-in theme must:

- pass `cargo test -p lumina-theme` (the tests parse every file in
  `themes/builtin/`),
- reach a WCAG AA contrast ratio of 4.5 between text and its backgrounds,
- ship only artwork you have the right to distribute, with its `PROVENANCE.toml`.

## Licence

By contributing you agree that your work is licensed under the terms in the
[README](README.md#license): MIT OR Apache-2.0, at the user's option.
