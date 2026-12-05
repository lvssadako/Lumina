# Theme format

A Lumina theme is a folder containing a `theme.toml` file and, optionally, the
image files it references. The format is implemented and validated by the
`lumina-theme` crate; this document is its specification.

## Example

```toml
[theme]
schema = 1
id = "nocturne"
name = "Nocturne"
version = "0.1.0"
authors = ["Lumina contributors"]
description = "Deep midnight blues with a cool periwinkle accent."
license = "MIT OR Apache-2.0"

[palette]
background = "#0b0d17"
surface = "#12162a"
surface_raised = "#1a2040"
text = "#e8eaf6"
text_muted = "#9aa3c7"
accent = "#8b9bff"
accent_text = "#0b0d17"
success = "#5ee0a0"
warning = "#ffcf5c"
danger = "#ff6b81"

# Optional
[wallpaper]
path = "art/background.webp"
blur = 12.0
dim = 0.35

# Optional
[effects]
glass = true
corner_radius = 12
```

The built-in themes in [`themes/builtin/`](../themes/builtin) are complete
working examples.

## `[theme]` (required)

| Key | Type | Required | Description |
| --- | --- | --- | --- |
| `schema` | integer | yes | Format version. Must be `1`. |
| `id` | string | yes | Unique identifier: lowercase kebab-case, 3 to 64 characters, starts with a letter. |
| `name` | string | yes | Display name. |
| `version` | string | yes | [Semantic version](https://semver.org) of the theme. |
| `authors` | array of strings | no | Free-form, for example `"Name <email>"`. |
| `description` | string | no | One line. |
| `license` | string | no | SPDX expression covering the theme **and its assets**. |

## `[palette]` (required)

Every role is required, so a theme can never leave part of the interface
uncoloured. Colours are `#rrggbb` or `#rrggbbaa`.

| Role | Used for |
| --- | --- |
| `background` | Window background |
| `surface` | Panels and sidebars |
| `surface_raised` | Popovers, menus, hovered messages |
| `text` | Body text |
| `text_muted` | Timestamps, hints |
| `accent` | Buttons, links, selection |
| `accent_text` | Text drawn on top of `accent` |
| `success` | Positive state |
| `warning` | Cautionary state |
| `danger` | Destructive or error state |

### Accessibility

Themes should keep a WCAG 2.x contrast ratio of at least **4.5** between `text`
and each of `background`, `surface` and `surface_raised`, between `accent_text`
and `accent`, and between `text_muted` and `background`. `Color::contrast_ratio`
computes it. Built-in themes are required to meet this, and a test enforces it.

## `[wallpaper]` (optional)

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `path` | string | none (required) | Image file, relative to the theme folder. |
| `blur` | float | `0.0` | Gaussian blur radius in logical pixels, `0` to `64`. |
| `dim` | float | `0.0` | Black overlay opacity, `0.0` to `1.0`, to keep text readable. |
| `extract_palette` | bool | `false` | **Reserved, not implemented yet.** Will derive the palette from the image. |

`path` must be a portable relative path: `/` as separator, no leading `/`, no
`..` or `.` segments, no empty segments, no `\` and no `:`. Anything else is
rejected, so a theme cannot read files outside its own folder.

## `[effects]` (optional)

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `glass` | bool | `false` | Translucent, blurred panels over the wallpaper. |
| `corner_radius` | integer | `8` | Corner radius in logical pixels, `0` to `255`. |

## Strictness and versioning

- Unknown keys are **errors**, to catch typos such as `glas = true`.
- `schema` identifies the format version. A build that does not support the
  declared version refuses to load the theme instead of guessing.
- Changes that older builds cannot understand bump `schema`; additive, optional
  keys do not need to.

## Artwork policy

Themes that ship with Lumina contain only artwork that this project owns or has a
licence to redistribute. Official art from games, anime or other franchises is
copyrighted by its owners and is **not** accepted as a built-in asset.

Users are free to point their own themes at images on their own machine. A
planned import feature will let a user pick any image and have the palette
extracted from it, so that "a theme inspired by my favourite game" never
requires Lumina to redistribute that game's art.

## Not in the format yet

Planned, and documented here so nobody builds on assumptions:

- Palette extraction from the wallpaper (`extract_palette`).
- Fonts and font sizes.
- Per-server theme overrides.
- Animated or video wallpapers and parallax depth layers.
- Packaging and distribution of themes through a gallery.
