# ADR 0001: UI framework

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** project maintainers

## Context

Lumina's identity is its look: wallpaper-driven themes with blur, translucent
"glass" panels, smooth animation and user-customisable styling. It also has to
display a long, fast-moving message list with rich text, emoji, images and
embeds, and stay light on memory.

The choice of UI framework shapes almost everything else, so it needs to be made
deliberately and early.

## Requirements

1. **Visual effects.** Blurred wallpaper, translucent panels, shadows and
   animation at a steady frame rate.
2. **Theming.** Every colour, radius and effect must come from a `Theme`, and
   changing theme must be instant, without restarting.
3. **Text.** Good text shaping, emoji (colour), right-to-left and CJK text, and
   input method (IME) support. Chat is text.
4. **Long lists.** A virtualised message list that scrolls smoothly through
   thousands of messages with mixed content.
5. **Accessibility.** Keyboard navigation and screen-reader support.
6. **Footprint.** Noticeably lighter than an Electron application.
7. **Maintainability.** Healthy project, stable enough API, a licence that suits
   an open-source client.
8. **Cross-platform.** Windows, macOS and Linux (X11 and Wayland).

## Options

| Option | Model | Notes |
| --- | --- | --- |
| **egui** (with `wgpu`) | Immediate mode, Rust only | Quick to iterate; fully custom rendering is possible. Text, IME and accessibility need attention. |
| **iced** | Retained, Elm-style architecture, Rust only | Clean state model, `wgpu` renderer. Smaller widget set; custom widgets are common. |
| **Slint** | Declarative `.slint` markup with Rust bindings | Strong tooling and theming concepts. Check the licence terms against the project's licence. |
| **Tauri or another webview shell** | HTML, CSS and JavaScript UI in the system webview, Rust backend | CSS makes theming and effects (`backdrop-filter`) easy and familiar to theme authors, but it is a web UI again, with a different engine per platform. |

Existing community themes are written in CSS against Discord's own page
structure, so they would **not** work unchanged in any of these options. A
webview would make *authoring* themes in CSS natural, but it would not make old
themes drop in.

## Decision

**Lumina uses [iced](https://iced.rs) (0.14, MIT) with its `wgpu` renderer and
the `tiny-skia` software renderer as a fallback.**

The maintainer chose it from the options above. The reasons:

- It is Rust only and native: no web engine, which keeps the footprint low and
  matches the project's identity as a native client.
- Its Elm-style architecture (state, messages, a pure `view`) fits what Lumina
  already has: a `ThemeCatalog` that is plain data, edits reported by
  `ThemeReloader::poll`, and an `InstalledTheme::effective_palette()` to draw
  with. Switching theme is replacing one value in the state.
- The `wgpu` renderer gives a path to translucent panels, shadows and animation.
- The licence (MIT) is compatible with the project's MIT OR Apache-2.0.

The time-boxed spike proposed above was not completed in this repository, so the
comparison with egui, Slint and a webview was not made. These are the risks to
check **early** in the first milestones, each with a way out:

| Risk | Check | If it fails |
| --- | --- | --- |
| No built-in blur | Pre-blur the wallpaper on the CPU once per theme and image size (`lumina-app`), then draw it dimmed under translucent panels | Write a custom `wgpu` shader widget |
| Virtualised message list with mixed content | Measured, see below: a bounded window of rows, not a virtualised widget. Re-measure with real rows in M4 | Custom widget, or a new ADR |
| Text input with IME and colour emoji | Test on Windows, macOS and Linux before M4 | Report upstream, or a new ADR |
| Accessibility (screen readers) | Test during the M3 accessibility pass | Track upstream support, or a new ADR |

If a risk cannot be mitigated, write a new record that supersedes this one.

### What was found

Checked while building the application shell (2026-12-06), on Linux; Windows and
macOS were only compiled and linted, not run:

- **Blur.** Works as planned. The wallpaper is blurred and dimmed once per theme
  on the CPU (`Backdrop`, in `lumina-theme`, off the interface thread) and drawn
  under translucent panels. It looks right with both renderers; the software one
  starts on a machine with no GPU driver. Nothing moves yet, so animated blur is
  untested.
- **Long message list.** Measured headlessly (2026-12-06, release build, tiny-skia
  renderer, one thread of a cloud machine; source in
  [`0001-message-list-benchmark.rs`](0001-message-list-benchmark.rs)). A
  scrollable column of message rows (avatar, name, time, 3 to 60 words that wrap)
  that iced has to lay out in full whenever the view is rebuilt:

  | Rows | First layout | Rebuild on the kept widget tree | One scroll step, with rebuild | Rasterise |
  | ---: | ---: | ---: | ---: | ---: |
  | 100 | 112 ms | 0.1 ms | 0.4 ms | 15 ms |
  | 1,000 | 119 ms | 2 ms | 4 ms | 10 ms |
  | 5,000 | 577 ms | 8 ms | 17 ms | 8 ms |
  | 10,000 | 811 ms | 21 ms | 46 ms | 8 ms |
  | 20,000 | 1.6 s | 68 ms | 114 ms | 8 ms |
  | 50,000 | 4.8 s | 128 ms | 345 ms | 8 ms |

  Drawing and rasterising only touch what is on screen, so they stay flat. The
  cost is in building the rows and laying them out, and it grows with the number
  of rows, not with what is visible. iced 0.14 has no virtualised list. Up to
  about 2,000 rows a step fits in one 60 Hz frame (16 ms); at 5,000 it does not
  once the view is rebuilt on every scroll step, and the first layout of a big
  list is a visible stall. Real messages with embeds and markdown will cost more
  than these rows. **Conclusion:** no new ADR is needed, but the M4 message list
  must keep a window of messages (a few hundred to about 1,000 rows) instead of
  everything that was ever loaded, load older pages when the user scrolls to the
  top and drop the far end, and must not rebuild the list on every scroll step.
  The GPU renderer was not measured; layout is the same CPU work for both.
- **IME and colour emoji.** Checked on Linux only, 2026-12-06, in the one text
  field kind there is (Settings, "Name of the new theme"; the sign-in fields and
  a future composer are the same widget), on X11 (Xvfb, the `tiny-skia`
  renderer, keys sent by `xdotool`, so **no input method was involved**). Typed
  and drawn correctly: accented Latin, Han characters, Hangul, Arabic (shaped,
  right to left, and the cursor and Backspace follow the letters in reading
  order), colour emoji (Noto Color Emoji), a family emoji joined with
  zero-width joiners and an emoji with a skin tone. Backspace removes each of
  those as one character. Not checked, and not checkable from the container: a
  real input method (the preedit text of ibus, fcitx, the Windows IME, macOS
  dead keys and Japanese or Chinese conversion), Windows, macOS, Wayland, and the
  `wgpu` renderer. Those stay open.
- **Accessibility.** This one does not pass. iced 0.14 has no accessibility tree
  (no AccessKit), so screen readers see nothing, and its buttons cannot take
  keyboard focus. Text fields can (Tab, with a visible focus ring). The
  mitigation so far is a keyboard shortcut for every action in the window.
  iced 0.14.0 was still the newest release on crates.io on 2026-12-06, so there
  is nothing to upgrade to. If
  screen-reader support is a requirement, this needs upstream work or a new
  record that supersedes this one; that is the maintainer's call and has not
  been made.

## Consequences

- UI code, and the `iced` dependency, live only in `lumina-app` (or a UI crate it
  depends on), never in the other crates. `iced` is declared once in the root
  `Cargo.toml` with the narrowest feature set that works.
- `lumina-theme` stays free of rendering types. `lumina-app` translates a
  `Palette` and `Effects` into iced styles; the translation is the only place
  that knows both.
- The application state is plain data with its own tests (navigation, server
  list, selected theme); the `view` is thin. This keeps most behaviour testable
  without a window.
- Existing community themes written in CSS still do not drop in; that was never
  an option with a native toolkit.
