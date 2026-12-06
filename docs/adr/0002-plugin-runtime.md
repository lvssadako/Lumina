# ADR 0002: Plugin runtime

- **Status:** Accepted (2026-12-06), WebAssembly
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

**WebAssembly, accepted 2026-12-06** (the maintainer's choice among the options
above). A plugin is a Wasm module and the permission model is a capability
model: every permission maps to host functions that are **linked only if the
permission was requested and granted**. A module that imports a function of a
permission it does not have does not load; it is not given a stub that fails
later.

### Rules for the runtime

1. **No ambient authority.** There is no WASI and no function that is always
   present beyond a logging call. A plugin has no file, socket, clock or
   environment of its own: what it can touch is what the host links in.
2. **Permissions are imports.** `messages.read`, `messages.send`, `ui.style`,
   `ui.panels`, `storage`, `network` and `notifications` each own a set of host
   functions in the import module `lumina`. A plugin's imports are checked
   against its granted permissions before it is instantiated, and the error
   names the permission that is missing.
3. **No credential on the other side.** The runtime crate does not depend on
   `lumina-discord` and has no function that returns, derives or proxies a
   credential. Network access, when granted, is made by the host with the
   plugin's own requests and never with the user's session.
4. **Acting as the user is a user's act.** `messages.send` works only while the
   plugin is handling something the user just did (a click on its own button, a
   command) and never from a timer, an incoming message or any other event,
   and it is rate-limited. This is how the rule against automation
   ([ADR 0003](0003-discord-access-model.md), requirement 3) holds for
   plugins: a plugin cannot be a self-bot or an auto-reply.
5. **Bounded.** Every call into a plugin gets a fixed amount of fuel, and its
   memory, tables and instances are capped. A plugin that runs out of fuel, traps or
   exceeds a limit is stopped and reported; it never blocks or crashes the
   application, which calls plugins from a thread of its own.
6. **Private storage.** `storage` is a folder per plugin that the host opens
   and the plugin never names a path into.

### The engine

The engine is **wasmi**, a pure-Rust Wasm interpreter, chosen over Wasmtime. Plugins
here are small event handlers, not number crunching, so an interpreter is fast
enough; in exchange it has no code generator, is small, builds quickly, meters
execution exactly (fuel) and needs no `unsafe` of its own beyond what the
dependency decides. If a real plugin turns out too slow, switching to Wasmtime
behind the same host API is a change of engine only, and a new record.

The runtime lives in its own crate, `lumina-plugin-host`, which depends on
`lumina-plugin` (manifests and permissions), `lumina-core` and the engine, and
on no UI, theme or Discord code. The application hands it plain data and takes
plain data back.

## Consequences

- `entry` in `plugin.toml` is a `.wasm` file.
- The plugin runtime may be built and used from now on (the window runs the
  plugins the user turned on, with only what the user allowed); it still may not be
  shipped in a release without the maintainer's go-ahead, and plugin code never
  runs without the permission model being enforced.
- Plugins and themes keep being third-party input: the module is untrusted bytes
  and is validated by the engine before anything of it runs.
- A plugin API for authors (what the host functions are and how to build a
  module) is documented in [PLUGINS.md](../PLUGINS.md) as it appears.
