# Plugin format

A Lumina plugin is a folder containing a `plugin.toml` manifest and the entry
file it points to. The manifest format and the permission model are implemented
and validated by the `lumina-plugin` crate.

> **The window runs the plugins the user turned on, for part of what the
> runtime offers.** Plugins are WebAssembly modules, see
> [ADR 0002](adr/0002-plugin-runtime.md); `entry` is a `.wasm` file. The runtime
> (`lumina-plugin-host`) loads and runs them with every permission enforced.
> Settings, "Plugins", lists the plugins in the plugins folder, shows what each
> asks for (sensitive permissions are marked and warned about) and lets the user
> turn each on and allow each permission separately; both start off, a
> permission can only be allowed if the manifest asked for it, and the choices
> are kept in `settings.toml`. A plugin that is on runs on a thread of its own,
> loaded afresh whenever what it is allowed changes, and is shown as running or
> stopped (a plugin that fails is stopped until it is turned off and on again).
> This build offers `log`, `storage` (its own folder, 128 keys and 1 MiB at
> most), `panel_set` (the text shows above the message box, in the plugin's
> name), `style_accent` (the accent colour, if it reads on the theme) and, for
> `messages.read`, the text of the messages on screen, once each;
> `send_message`, `notify` and `http_get` answer `-3` ("not available"): this
> client only reads, and nothing runs plugins in a release.
> The manifest below is stable enough to build tooling
> around; the interface in [Writing a plugin](#writing-a-plugin) is not stable
> before Lumina 1.0.
>
> ## Where plugins go
>
> One folder per plugin, named after its id, in the `plugins` folder next to the
> `themes` folder (`LUMINA_PLUGINS_DIR` overrides it): `plugins/word-count/` with
> `plugin.toml` and `main.wasm`. A folder whose name is not its manifest's id, or
> whose manifest is not valid, is skipped and the reason is shown. At most 64
> folders are looked at.

## Example

```toml
[plugin]
schema = 1
id = "word-count"
name = "Word Count"
version = "0.1.0"
entry = "main.wasm"
min_lumina_version = "0.1.0"
authors = ["Jane Doe"]
description = "Shows a live word count under the message box."
license = "MIT"

[permissions]
requested = ["ui.panels"]
```

## `[plugin]` (required)

| Key | Type | Required | Description |
| --- | --- | --- | --- |
| `schema` | integer | yes | Format version. Must be `1`. |
| `id` | string | yes | Unique identifier: lowercase kebab-case, 3 to 64 characters, starts with a letter. |
| `name` | string | yes | Display name. |
| `version` | string | yes | [Semantic version](https://semver.org) of the plugin. |
| `entry` | string | yes | File the runtime loads, relative to the plugin folder. |
| `min_lumina_version` | string | no | Oldest Lumina version the plugin supports. |
| `authors` | array of strings | no | Free-form. |
| `description` | string | no | One line. |
| `license` | string | no | SPDX expression. |

`entry` must be a portable relative path: `/` as separator, no leading `/`, no
`..` or `.` segments, no empty segments, no `\` and no `:`.

## `[permissions]` (optional)

```toml
[permissions]
requested = ["messages.read", "storage"]
```

A plugin that does not list a permission must never be able to use it. Unknown
permission names are errors. Duplicates are ignored.

| Permission | Allows | Sensitive |
| --- | --- | --- |
| `messages.read` | Reading the content of messages the user can see | **yes** |
| `messages.send` | Sending messages on the user's behalf | **yes** |
| `network` | Making requests to the internet | **yes** |
| `ui.style` | Injecting styles and adjusting existing interface parts | no |
| `ui.panels` | Adding its own panels, buttons and settings pages | no |
| `storage` | Persisting data in the plugin's private folder | no |
| `notifications` | Showing desktop notifications | no |

Sensitive permissions get a prominent warning in the install prompt.
`PluginManifest::sensitive_permissions` lists them.

## Strictness and versioning

Same rules as themes: unknown keys are errors, and a build that does not support
the declared `schema` refuses to load the plugin.

## Design intent for the runtime

The runtime ([ADR 0002](adr/0002-plugin-runtime.md)) must:

- enforce the permission model technically, not just by convention;
- keep plugins unable to read the user's credentials;
- isolate plugin crashes from the application;
- keep each plugin's storage private to it.
- link a host function only if the plugin was granted its permission (a plugin
  that imports one it was not granted does not load);
- let a plugin send a message only while it handles something the user just did,
  never from a timer or an incoming message, so a plugin cannot be an auto-reply;
- bound every call (fuel, memory), so a runaway plugin is stopped, not waited for.

## Writing a plugin

A plugin is a WebAssembly module (any language that compiles to it) next to its
`plugin.toml`. It has **no ambient authority**: no files, sockets, clock,
environment or WASI. All it can reach is the functions it imports from the module
`lumina`, and each of them belongs to a permission.

### Loading

Before anything of the module runs, Lumina checks that it is valid WebAssembly
within strict limits (no start function, one memory, a bounded number of
functions and so on) and that **every import is a function from the table
below whose permission the user granted**. A module that imports a function it
was not granted does not load, and the error names the permission; there is no
stub that fails later. Granting is never more than the plugin asked for in its
manifest, and a grant made for one plugin cannot load another.

### Functions a plugin may import

All are in the module `lumina`; text is UTF-8 in the plugin's memory, given as
a pointer and a length, and the plugin must export its memory as `memory`.

| Function | Permission | What it does |
| --- | --- | --- |
| `log(level, ptr, len) -> i32` | none | A line in Lumina's log (0 error, 1 warning, 2 info, 3 debug); cut at 1 KiB |
| `send_message(ptr, len) -> i32` | `messages.send` | Sends as the user to the channel they have open: only while handling `on_action`, once per action, five in ten seconds |
| `storage_get(key_ptr, key_len, out_ptr, out_cap) -> i32` | `storage` | The value under a key in the plugin's private storage; its length, or a code |
| `storage_set(key_ptr, key_len, value_ptr, value_len) -> i32` | `storage` | Keeps a value (at most 64 KiB; keys at most 128 bytes) |
| `panel_set(ptr, len) -> i32` | `ui.panels` | The text of the plugin's own panel (at most 4 KiB) |
| `style_accent(rgb) -> i32` | `ui.style` | The accent colour, as `0xRRGGBB`. Lumina uses it only while the plugin runs and only if it is as readable on the theme as text is (a colour too close to the background is ignored, and Settings says so); asking for the same colour again costs nothing |
| `notify(ptr, len) -> i32` | `notifications` | A desktop notification (at most 512 bytes), three in ten seconds |
| `http_get(url_ptr, url_len, out_ptr, out_cap) -> i32` | `network` | Fetches an address with the plugin's own request, never the user's session; the length of the answer, or a code |

`messages.read` is not a function: it is what lets Lumina give the plugin the
text of the messages the user can see, through `on_message`.

The answer of every function is a number. Zero or more is success (and, for the
functions that give data back, the number of bytes); these are the failures, and
none of them stops the plugin:

| Code | Meaning |
| --- | --- |
| `-1` | A wrong argument: a pointer outside the plugin's memory, text that is not UTF-8 or is too long, a value out of range |
| `-2` | Not now: sending outside of an action, too often, or too many host calls in one go (256 per call) |
| `-3` | Lumina tried and could not, or does not offer it in this build |
| `-4` | Nothing under that key |
| `-5` | The buffer given for the answer is too small; nothing was written |

### What a plugin may export

All are optional. A plugin that exports `on_message` or `on_action` must also
export `alloc` and `memory`.

| Export | Type | Called |
| --- | --- | --- |
| `init` | `() -> ()` | Once, as the plugin loads |
| `alloc` | `(len: i32) -> i32` | Before text is handed over: where Lumina may write `len` bytes. It never frees; return the same place every time if you like, since the text is only valid until the handler returns |
| `on_message` | `(ptr: i32, len: i32) -> ()` | For each message the user can see, with its text (cut at 16 KiB). Only with `messages.read` |
| `on_action` | `(ptr: i32, len: i32) -> ()` | When the user does something that belongs to the plugin (a click, a command), with its name |

### Why a plugin cannot be an auto-reply

`send_message` works only while the plugin handles `on_action`: something the user
just did. From `init`, from `on_message` or from anything else it answers
"not now" (`-2`). This is what keeps the rule that Lumina does not automate the
user's account ([ADR 0003](adr/0003-discord-access-model.md)) true for plugins.

### Limits

Every call into a plugin, `init` included, gets the same allowance of work (about
five million simple instructions), at most 16 MiB of memory, a bounded call
depth and at most 256 host calls. A plugin that goes over, traps or breaks the
rules of the interface is **stopped for good** and reported; the application
carries on, and loading the plugin again starts it afresh. A start function is
not allowed: use `init`.

### Examples

Two complete plugins are in [`examples/plugins`](../examples/plugins/README.md)
(a word counter, and a counter that keeps its total between runs), with how to
try and change them. They are tested against the runtime, so they cannot drift
from the interface described here. The smallest possible plugin:

```wat
(module
  (import "lumina" "panel_set" (func $panel_set (param i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "alloc") (param i32) (result i32) (i32.const 1024))
  ;; shows the text of each message in the plugin's panel
  (func (export "on_message") (param $ptr i32) (param $len i32)
    (drop (call $panel_set (local.get $ptr) (local.get $len)))))
```

with `requested = ["messages.read", "ui.panels"]` in its manifest.
