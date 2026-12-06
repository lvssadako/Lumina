# Plugin format

A Lumina plugin is a folder containing a `plugin.toml` manifest and the entry
file it points to. The manifest format and the permission model are implemented
and validated by the `lumina-plugin` crate.

> **The plugin runtime is being built.** Plugins are WebAssembly modules, see
> [ADR 0002](adr/0002-plugin-runtime.md); `entry` is a `.wasm` file. The
> manifest below is stable enough to build tooling around. Nothing runs
> plugins in a release yet.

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
