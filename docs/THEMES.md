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
| `extract_palette` | bool | `false` | Derive the palette from the image instead of using `[palette]` (see [Palette extraction](#palette-extraction)). `[palette]` is still required: it is the fallback when the image cannot be read. |
| `scheme` | string | `"auto"` | Only used with `extract_palette`: `"dark"`, `"light"` or `"auto"` (light for bright images, dark otherwise). Use `"dark"` to get a dark interface from a bright wallpaper. |

`path` must be a portable relative path: `/` as separator, no leading `/`, no
`..` or `.` segments, no empty segments, no `\` and no `:`. Anything else is
rejected, so a theme cannot read files outside its own folder.

### Wallpaper files

Wallpapers are **untrusted input** (image decoders have a history of bugs, and a
tiny file can claim to be gigantic), so they are read with hard limits:

- PNG, JPEG and WebP only. The format is decided from the file's header, never
  from its name or extension. Animated images use their first frame.
- At most 32 MiB on disk (`MAX_WALLPAPER_FILE_BYTES`) and 8192 pixels on a side
  (`MAX_WALLPAPER_DIMENSION`). The dimensions and the decoder's memory are
  checked *before* anything is allocated.
- Anything else is an error that names the file, never a panic or a silent
  default.

The image is shrunk to a 128-pixel sample before the palette is extracted, so
the size of the wallpaper does not affect how long that takes.

## `[effects]` (optional)

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `glass` | bool | `false` | Translucent, blurred panels over the wallpaper. |
| `corner_radius` | integer | `8` | Corner radius in logical pixels, `0` to `255`. |

## Palette extraction

`lumina_theme::extract_palette(pixels, scheme)` derives a complete `[palette]`
from the pixels of an image. It is what backs `extract_palette = true` (through
`LoadedTheme::effective_palette()`) and, later, the "import your own wallpaper"
flow. It is a pure function: it takes already decoded pixels (use
`WallpaperImage::read`, which decodes safely and downscales) and returns a
`Palette`.

- The **accent** is the dominant hue of the image. Pixels are weighted by their
  chroma squared, so a vivid subject wins over a large washed-out background.
- **Surfaces and text** are neutrals lightly tinted with that hue, more strongly
  the more colourful the image is. A monochrome image gives neutral greys and an
  indigo accent.
- `Scheme::Dark` and `Scheme::Light` choose the kind of interface;
  `Scheme::Auto` picks light for bright images and dark otherwise.
- **The result is always readable.** Text, muted text and the status colours reach
  a contrast ratio of at least 4.5 against `background`, `surface` and
  `surface_raised`, and `accent_text` reaches 4.5 against `accent`, whatever the
  image. A test sweeps the whole colour wheel to prove it. Colours are computed
  in OKLCH so that lightness looks even across hues.
- Fully transparent pixels are ignored; an image with no visible pixels is an
  error.

## Theme folders and loading

A theme lives in its own folder, with `theme.toml` at the top:

```text
themes/
  midnight/
    theme.toml
    art/background.webp
  sunrise/
    theme.toml
```

### Where the user's themes live

Lumina keeps the user's files in one configuration folder, and the themes are in
its `themes` folder. The folder is, in this order:

1. the one named by the `LUMINA_CONFIG_DIR` environment variable, if it is set
   to an absolute path (useful for portable installs);
2. Windows: `%APPDATA%\Lumina`;
3. macOS: `~/Library/Application Support/Lumina`;
4. Linux and others: `$XDG_CONFIG_HOME/lumina`, or `~/.config/lumina` when
   `XDG_CONFIG_HOME` is not set.

`LUMINA_THEMES_DIR`, if it is set to an absolute path, moves only the themes
folder somewhere else.

A variable that is empty or holds a relative path is ignored, because a
relative location would depend on the directory Lumina was started from. If no
location can be worked out, only the built-in themes are available and nothing
is remembered between runs. The themes folder does not need to exist, and
Lumina never creates it.

### What Lumina remembers

The configuration folder also holds `settings.toml`, written when the user
chooses a theme in Settings:

```toml
schema = 1
theme = "sunset-lake"
```

`theme` is a theme id. The file is treated as untrusted input like a theme
manifest: it is size-limited and strictly parsed, and a file that is damaged,
has unknown fields or comes from another `schema` is ignored with a warning
instead of stopping Lumina from starting. If the remembered theme is no longer
installed, Lumina starts on the default one and keeps the remembered id until
the user chooses another theme. `LUMINA_THEME` (an id) overrides the remembered
theme for one run.

### Trying a theme

Open a server in the application: its channels hold a **made-up conversation**
(people who do not exist, text that says nothing) with avatars, a highlighted
mention, long lines that wrap, muted timestamps and a composer, which is what a
theme has to look good on. Press `Ctrl+T` (`⌘T` on macOS) to move to the next
theme, and edit your own theme's files with the application open: the changes
appear as you save them. The window labels the conversation as a preview
everywhere it shows it.

### Scanning a folder

`lumina_theme::scan_themes(dir)` loads every theme folder directly inside
`dir`:

- A broken theme never stops the others from loading. The scan returns the
  themes that loaded **and** a list of errors (one per skipped folder) to show
  to the user.
- A folder that does not exist holds no themes; that is not an error.
- Files, and folders whose name starts with `.`, are ignored. Symbolic links to
  theme folders are followed.
- A folder without `theme.toml` is reported as an error rather than skipped
  silently.
- If two folders declare the same `id`, the first by folder name is kept and the
  other is reported. Theme ids must be unique among installed themes.
- `theme.toml` must be a regular file of at most 64 KiB (`MAX_THEME_FILE_BYTES`),
  and it must live inside the theme folder: a symbolic link to a file elsewhere
  is refused, so a hostile folder cannot get another file quoted back in a
  parse error.

Theme folders are **untrusted input**. `LoadedTheme::wallpaper_file()` resolves
the wallpaper to a file that exists and is a regular file *inside* the theme
folder. It checks the path again and follows symbolic links, so a link to a file
elsewhere on the machine is refused. Links that stay inside the folder are fine.

### Reloading while editing

`lumina_theme::ThemeReloader::new(dir)` watches one theme folder. The
application calls `poll()` every so often and gets one of:

- `Loaded(theme)`: the first poll, or the theme was edited (`theme.toml` or its
  wallpaper image). Apply it.
- `Failed(error)`: the theme changed but cannot be loaded (half-saved, a typo,
  deleted). Keep showing the last good theme and show the error. It is reported
  **once** per change, not on every poll, and fixing the file gives `Loaded`.
- `Unchanged`.

It compares modification time and length, so a rewrite that changes neither is
missed. That is a limit of polling metadata, and not a problem for editing by
hand.

**In the application**, when the theme in use is one of yours (not a built-in
one), Lumina looks at its folder once a second. Save `theme.toml` or the
wallpaper and the change appears without restarting. If the saved file cannot be
loaded, the last good version stays on screen and a warning explains why, on the
Settings page and in the title bar of every other page, until it is fixed. If
you change the theme's `id`, Lumina follows the folder and remembers the new id.
An id that belongs to a built-in theme is refused and reported, as ever.

While Settings is open, or a theme of yours is in use, Lumina also looks at the
whole themes folder once a second (one listing, and one `stat` of each
`theme.toml`, for at most 1000 folders). A theme you add, delete or edit by hand
appears in or leaves the list without restarting. A theme in use that is deleted,
or saved with a typo, is **not** replaced by another one: it keeps its last good
look on screen while the warning above is shown, even though it is not in the
list while it cannot be loaded.

The themes that ship with Lumina are embedded in the binary
(`lumina_theme::builtin_themes()`), so they work wherever it is installed. They
live in [`themes/builtin/`](../themes/builtin), either as one file,
`<id>.toml`, for a palette-only theme, or as a folder `<id>/` holding
`theme.toml`, the wallpaper and `PROVENANCE.toml`. A test fails if something
there is not registered, if a folder holds a file the theme does not use, or if
the embedded image is not the one on disk.

A `BuiltInTheme` carries its image (`wallpaper_bytes()`), its credit
(`credit()`) and its palette (`effective_palette()`, extracted from the image
when the theme asks for that). There is no folder to resolve a path against, so
the manifest's `path` only has to match the embedded file name.

### The catalog

`ThemeCatalog::new(builtin_themes()?, scan_themes(dir))` is the list the user
chooses from: built-in themes first, then installed ones, plus the errors found
while loading. **A user theme cannot reuse the id of a built-in theme**: ids are
the keys of the user's settings and must keep meaning the same theme, so the
impostor is left out and reported (`LoadError::ShadowsBuiltIn`).
`InstalledTheme::effective_palette()` gives the palette to draw with, for either
kind.

### Drawing the wallpaper

Neither iced nor the software renderer blurs, so `lumina-theme` prepares the
picture instead. `InstalledTheme::backdrop(max_dimension)` (also on
`LoadedTheme` and `BuiltInTheme`) decodes the wallpaper with the same limits as
everything else, scales it down so that neither side passes `max_dimension`,
blurs it by the wallpaper's `blur` (a radius in pixels on a 1920 pixel wide
image, proportionally less on a smaller one) and darkens it by its `dim`, and
returns a `Backdrop`: plain RGBA pixels with a width and a height, no rendering
type. It is real work, so the application calls it once per theme on a worker
thread and keeps the result; a theme without a wallpaper gives `None`. The
application draws the pixels to cover the window and puts translucent "glass"
panels over them when the theme's `[effects]` ask for `glass`.

### Importing a wallpaper

`import_wallpaper(image, themes_dir, name, scheme)` turns an image into a theme
folder: the core of the "import your own wallpaper" flow, with no interface
attached.

- The folder is named after the theme id, made from the name by keeping ASCII
  letters and digits and joining everything else with hyphens (`My *Night*
  Sky!` becomes `my-night-sky`). The id never contains a separator or a dot, so
  a name cannot place files outside `themes_dir`.
- It holds a byte-for-byte copy of the image, named by what the file really is
  (`wallpaper.png`, `.jpg` or `.webp`), and a `theme.toml` with
  `extract_palette = true`, a glass effect, and the palette extracted now as the
  fallback.
- The image is checked with the limits above **before** anything is written. If
  it is not usable, nothing is created, not even `themes_dir`.
- The theme is assembled in a hidden folder that scans ignore, read back, and
  moved into place in one step, so nobody sees a half-written theme. It is
  removed again if anything goes wrong.
- An existing theme is never overwritten (including an empty folder of the same
  name), and the id of a built-in theme is reserved.

In the application this is **Settings, Use your own wallpaper**. Drop a PNG,
JPEG or WebP file on the window (it opens Settings and fills in the path and a
name taken from the file name), or type the path (the quotes that Windows'
"Copy as path" adds are ignored), choose a name and whether the colours should
match the image or be dark or light, and press Import. The work runs in the
background; when it succeeds the new theme is added to the list, marked "Yours",
and switched to. When it fails, the reason is shown next to the button and
nothing is left behind. The file is checked by what it really is, not by its
extension.

## Strictness and versioning

- Unknown keys are **errors**, to catch typos such as `glas = true`.
- `schema` identifies the format version. A build that does not support the
  declared version refuses to load the theme instead of guessing.
- Changes that older builds cannot understand bump `schema`; additive, optional
  keys do not need to.

## Artwork policy

Themes that ship with Lumina contain only artwork that this project may
redistribute: original work, or free images made by the community. Official art
from games, anime or other franchises, and fan art of it, is **not** accepted as
a built-in asset, whatever licence is attached.

A community image is accepted only if it is **CC0** or in the **public
domain**. Lumina resizes it, re-encodes it and ships it inside the executable,
so licences that need attribution, share-alike, or that forbid commercial use or
changes are out. This is enforced by types: `PROVENANCE.toml` is parsed into a
`Credit` whose `license` can only be `CC0-1.0` or `Public-Domain`, and anything
else makes the theme fail to load, so the tests fail.

Each wallpaper folder contains:

- `wallpaper.jpg` (or `.png`, `.webp`): at most 1920 px on its longer side, at
  most 400 KiB, with no metadata, since it is embedded in every build;
- `PROVENANCE.toml`: `title`, `author`, `source_url`, `file_url`, `license`
  (`CC0-1.0` or `Public-Domain`), `license_detail` (the source's own wording),
  `license_url`, `retrieved` (`YYYY-MM-DD`), `original_size` and `changes`;
- `theme.toml` with `extract_palette = true`, and a `license` that mentions the
  artwork's licence (`CC0-1.0` or `LicenseRef-Public-Domain`), for example
  `(MIT OR Apache-2.0) AND CC0-1.0`.

Pick images without recognisable people, text, logos or watermarks, and check
the licence on the source page, not only in a search result.

Users are free to point their own themes at images on their own machine. A
planned import feature will let a user pick any image and have the palette
extracted from it, so that "a theme inspired by my favourite game" never
requires Lumina to redistribute that game's art.

## Not in the format yet

Planned, and documented here so nobody builds on assumptions:

- Fonts and font sizes.
- Per-server theme overrides.
- Animated or video wallpapers and parallax depth layers.
- Packaging and distribution of themes through a gallery.
