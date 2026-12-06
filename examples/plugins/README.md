# Example plugins

Two small plugins, written in WebAssembly text so that nothing but a text editor
is needed to read them. Each folder is a complete plugin: a `plugin.toml`, the
module its `entry` names (`main.wasm`) and the text it was assembled from
(`main.wat`).

| Plugin | Asks for | What it does |
| --- | --- | --- |
| [`word-count`](word-count) | `messages.read`, `ui.panels` | Counts the words of the messages on screen and shows the total above the message box |
| [`remember-count`](remember-count) | `messages.read`, `ui.panels`, `storage` | Counts the messages on screen and keeps the total in its private storage, so it is still there at the next start |

## Trying one

1. Copy the folder into Lumina's plugins folder (Settings, "Plugins", says where
   it is; `LUMINA_PLUGINS_DIR` moves it).
2. In Settings, "Plugins", press "Look again", allow what the plugin asks for and
   turn it on. Both start off, and a plugin is given only what you allowed.
3. Open a channel (the made-up preview is enough): the plugin's panel shows above
   the message box.

## Changing one

`main.wasm` is assembled from `main.wat`. Any tool that does that will do, for
example [`wasm-tools`](https://github.com/bytecodealliance/wasm-tools):

```sh
wasm-tools parse main.wat -o main.wasm
```

A plugin does not have to be written in WebAssembly text: a Rust one, built for
`wasm32-unknown-unknown`, is a module of under 1 KiB. The recipe, with the code
of a word counter, is in [docs/PLUGINS.md](../../docs/PLUGINS.md), "Writing one
in Rust". It is not committed here because it needs `unsafe` at the boundary and
Lumina's repository holds none.

A test (`crates/lumina-plugin-host/tests/examples.rs`) fails if a `main.wasm` is
not what its `main.wat` assembles to, and runs each plugin against a stand-in for
the application. A plugin you write is not limited to this: any language that
produces a core WebAssembly module which imports only the functions of the
module `lumina` and exports its memory as `memory` works. The functions, the
limits and the rules are in [docs/PLUGINS.md](../../docs/PLUGINS.md).
