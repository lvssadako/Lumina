# ADR 0001: UI framework

- **Status:** Proposed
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

**Not decided.** Run a time-boxed spike before choosing. Build the same small
prototype in the two or three most promising candidates:

- a window with a blurred, dimmed wallpaper behind a translucent panel,
- a scrolling list of 10,000 mixed messages (text, emoji, images),
- live switching between the two built-in themes,
- a text input with IME and emoji.

Compare frame rate, memory, binary size, text quality and the effort needed.
Record the result here and change the status to Accepted.

## Consequences

Until this is accepted:

- UI code belongs in `lumina-app` (or a UI crate it depends on), never in the
  other crates. Spike code may live there or on a throwaway branch.
- `lumina-theme` must stay free of rendering types, so it works with whichever
  framework wins.
