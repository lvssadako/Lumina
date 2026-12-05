# ADR 0002: Plugin runtime

- **Status:** Proposed
- **Deciders:** project maintainers

## Context

Lumina wants a plugin system in the spirit of BetterDiscord and Vencord, but
safer. The manifest format and permission model already exist (see
[PLUGINS.md](../PLUGINS.md)). What is missing is the thing that actually runs a
plugin.

Plugins are third-party code that will run next to the user's Discord session.
The runtime therefore has to be a real security boundary, not a convenience.

## Requirements

1. **Enforceable permissions.** A plugin that did not request `network` must
   have no way to open a socket; one without `messages.read` must never see a
   message. The runtime enforces this, not the plugin's good manners.
2. **Credential isolation.** A plugin can never read the user's Discord token.
3. **Fault isolation.** A crashing or runaway plugin must not take down the
   application. It needs limits on time and memory.
4. **Author experience.** Writing a plugin should be approachable.
5. **Cost.** Reasonable binary size and startup time.
6. **No `unsafe`.** The workspace forbids it. Anything that needs it must live
   behind a well-maintained dependency.

## Options

| Option | Isolation | Authoring | Notes |
| --- | --- | --- | --- |
| **WebAssembly** (for example Wasmtime) | Strong: memory-safe sandbox, capabilities granted explicitly | Any language that compiles to Wasm | Fits a permission model very well; the tooling for authors is heavier. |
| **Embedded scripting** (Lua, Rhai or similar) | Moderate: depends on how the host API is exposed | Easy, small scripts | Smaller and simpler; sandbox strength depends on the engine and on disciplined API design. |
| **Embedded JavaScript** (QuickJS, Boa or similar) | Moderate | Familiar to the existing plugin community | Closest to what plugin authors already know. Engine maturity and size vary. |
| **Native dynamic libraries** | None | Rust or C | Rejected: no sandbox, and loading code needs `unsafe`. |

## Decision

**Not decided.** The leading idea is a capability-based sandbox where each
permission maps to a host function that is only linked if the permission was
granted. That maps most naturally to WebAssembly, with an embedded scripting
language as the friendlier alternative for simple plugins.

Decide after the UI framework (ADR 0001) and the Discord access model (ADR 0003),
because both limit what the host API can offer.

## Consequences

- `entry` in `plugin.toml` is an opaque relative path until this is decided.
- Do not ship plugin execution in a release before this record is Accepted, and
  never run plugin code without the permission model being enforced.
