//! Turning a theme into the colours and shapes the widgets are drawn with.
//!
//! This is the only place that knows about both a [`Palette`] and the toolkit's
//! styles. The rest of the application asks a [`Look`] for what to paint.

use iced::{
    Background, Border, Color, Shadow, Theme,
    border::Radius,
    theme,
    widget::{button, container, text_input},
};
use lumina_theme::{Color as ThemeColor, Effects, MIN_TEXT_CONTRAST, Palette};

/// Opacity of the "hovered" tint laid over a surface.
const HOVER_ALPHA: f32 = 0.10;
/// Opacity of the fill of a main button that cannot be pressed.
const DISABLED_FILL_ALPHA: f32 = 0.35;
/// Opacity of the accent tint that marks the selected row of a list.
const SELECTED_ALPHA: f32 = 0.24;
/// Opacity of the accent tint behind a message that mentions the user.
const MENTION_ALPHA: f32 = 0.16;
/// Opacity of side panels when the theme has a wallpaper and wants glass.
const GLASS_ALPHA: f32 = 0.62;

/// A theme, ready to paint with.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Look {
    palette: Palette,
    corner_radius: f32,
    /// Panels let the wallpaper show through.
    glass: bool,
}

/// The kinds of panel the window is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Surface {
    /// The narrow strip with the servers.
    Rail,
    /// The column next to the rail.
    Sidebar,
    /// The main area.
    Content,
    /// Something above the surface under it: the user bar, a card.
    Raised,
    /// A small notification badge.
    Badge,
    /// A message that mentions the user.
    Mention,
}

/// The kinds of button the window uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Control {
    /// A server in the rail.
    Rail { selected: bool },
    /// A row in a list.
    Row { selected: bool },
    /// A small button in a bar: back, forward, settings.
    Bar,
    /// The main action of a card.
    Primary,
    /// A reaction under a message that can be pressed: like [`Look::chip`], and
    /// outlined if the account reacted with it.
    Chip { mine: bool },
}

impl Look {
    /// `has_backdrop` is whether a wallpaper is drawn behind the interface.
    /// Only then do panels turn translucent for a theme that asks for glass.
    pub(crate) fn new(palette: &Palette, effects: Effects, has_backdrop: bool) -> Self {
        Self {
            palette: palette.clone(),
            corner_radius: f32::from(effects.corner_radius),
            glass: effects.glass && has_backdrop,
        }
    }

    /// This look with `rgb` (`0xRRGGBB`) as its accent colour, or `None` if that
    /// colour would be hard to read on this theme: the accent is drawn as text
    /// (links, the names of buttons) and outlines on the background, the panels
    /// and the raised plates, so it must stand out from all of them as much as
    /// body text does.
    pub(crate) fn with_accent(&self, rgb: u32) -> Option<Self> {
        let [_, red, green, blue] = rgb.to_be_bytes();
        let accent = ThemeColor::rgb(red, green, blue);
        let p = &self.palette;
        let readable = [p.background, p.surface, p.surface_raised]
            .into_iter()
            .all(|behind| accent.contrast_ratio(behind) >= MIN_TEXT_CONTRAST);
        if !readable {
            return None;
        }
        let mut palette = p.clone();
        palette.accent = accent;
        palette.accent_text = readable_on(accent, &palette);
        Some(Self {
            palette,
            ..self.clone()
        })
    }

    /// The toolkit theme: the palette's colours for the widgets we do not style
    /// ourselves (scrollbars, for instance).
    pub(crate) fn theme(&self) -> Theme {
        let p = &self.palette;
        Theme::custom(
            "Lumina",
            theme::Palette {
                background: color(p.background),
                text: color(p.text),
                primary: color(p.accent),
                success: color(p.success),
                warning: color(p.warning),
                danger: color(p.danger),
            },
        )
    }

    /// Background and text colour of the whole window, for when there is no
    /// wallpaper to draw.
    pub(crate) fn window_style(&self) -> theme::Style {
        theme::Style {
            background_color: color(self.palette.background),
            text_color: color(self.palette.text),
        }
    }

    pub(crate) fn text(&self) -> Color {
        color(self.palette.text)
    }

    pub(crate) fn muted(&self) -> Color {
        color(self.palette.text_muted)
    }

    pub(crate) fn accent(&self) -> Color {
        color(self.palette.accent)
    }

    pub(crate) fn success(&self) -> Color {
        color(self.palette.success)
    }

    pub(crate) fn warning(&self) -> Color {
        color(self.palette.warning)
    }

    pub(crate) fn danger(&self) -> Color {
        color(self.palette.danger)
    }

    /// The corner radius themes ask for, for panels and buttons.
    pub(crate) const fn radius(&self) -> f32 {
        self.corner_radius
    }

    fn panel_alpha(&self) -> f32 {
        if self.glass { GLASS_ALPHA } else { 1.0 }
    }

    /// The style of a panel.
    pub(crate) fn surface(&self, surface: Surface) -> container::Style {
        let p = &self.palette;
        let (fill, border) = match surface {
            Surface::Rail => (color(p.background).scale_alpha(self.panel_alpha()), None),
            Surface::Sidebar => (color(p.surface).scale_alpha(self.panel_alpha()), None),
            Surface::Content => (
                color(p.background).scale_alpha(self.panel_alpha() * 0.85),
                None,
            ),
            Surface::Raised => (
                color(p.surface_raised).scale_alpha(self.panel_alpha().max(0.92)),
                Some(self.radius()),
            ),
            Surface::Badge => (color(p.danger), Some(f32::MAX)),
            Surface::Mention => (
                color(p.accent).scale_alpha(MENTION_ALPHA),
                Some(self.radius().min(10.0)),
            ),
        };
        container::Style {
            text_color: Some(match surface {
                Surface::Badge => color(readable_on(p.danger, p)),
                _ => color(p.text),
            }),
            background: Some(Background::Color(fill)),
            border: Border {
                radius: Radius::new(border.unwrap_or(0.0)),
                ..Border::default()
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }

    /// The style of a text field in this state: a raised, outlined box, with the
    /// outline in the accent colour while it has the keyboard focus.
    pub(crate) fn input(&self, status: text_input::Status) -> text_input::Style {
        let p = &self.palette;
        let focused = matches!(status, text_input::Status::Focused { .. });
        let hovered = matches!(
            status,
            text_input::Status::Hovered | text_input::Status::Focused { is_hovered: true }
        );
        let outline = if focused {
            color(p.accent)
        } else if hovered {
            color(p.text_muted)
        } else {
            color(p.text_muted).scale_alpha(0.45)
        };
        text_input::Style {
            background: Background::Color(
                color(p.surface_raised).scale_alpha(self.panel_alpha().max(0.92)),
            ),
            border: Border {
                color: outline,
                width: if focused { 2.0 } else { 1.0 },
                radius: Radius::new(self.radius().min(10.0)),
            },
            icon: color(p.text_muted),
            placeholder: color(p.text_muted),
            value: color(p.text),
            selection: color(p.accent).scale_alpha(0.4),
        }
    }

    /// The style of the round picture that stands for `name` (a person or a
    /// place): one of the palette's colours, always the same for the same name,
    /// with text that reads on it.
    pub(crate) fn avatar(&self, name: &str) -> container::Style {
        let p = &self.palette;
        let choices = [p.accent, p.success, p.warning, p.danger];
        let sum = name
            .bytes()
            .fold(0_usize, |sum, byte| sum + usize::from(byte));
        let fill = choices[sum % choices.len()];
        container::Style {
            text_color: Some(color(readable_on(fill, p))),
            background: Some(Background::Color(color(fill))),
            border: Border {
                radius: Radius::new(f32::MAX),
                ..Border::default()
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }

    /// The style of a reaction under a message: a small pill with a quiet fill,
    /// outlined in the accent colour if the signed-in account reacted too.
    pub(crate) fn chip(&self, mine: bool) -> container::Style {
        let (fill, outline) = if mine {
            (self.accent().scale_alpha(0.25), self.accent())
        } else {
            (self.muted().scale_alpha(0.15), Color::TRANSPARENT)
        };
        container::Style {
            text_color: Some(self.text()),
            background: Some(Background::Color(fill)),
            border: Border {
                color: outline,
                width: 1.0,
                radius: Radius::new(9.0),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }

    /// The style of a button of this kind in this state.
    pub(crate) fn control(&self, control: Control, status: button::Status) -> button::Style {
        let p = &self.palette;
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let disabled = status == button::Status::Disabled;
        let text = color(p.text);
        let tint = |amount: f32| Some(Background::Color(text.scale_alpha(amount)));

        let (background, text_color, radius) = match control {
            Control::Rail { selected } => {
                // A circle that turns into the theme's shape when it is the
                // one open, or is about to be.
                let radius = if selected || hovered {
                    self.radius()
                } else {
                    24.0
                };
                if selected {
                    (
                        Some(Background::Color(color(p.accent))),
                        color(p.accent_text),
                        radius,
                    )
                } else {
                    let base = color(p.surface_raised);
                    let fill = if hovered {
                        mix(base, text, HOVER_ALPHA)
                    } else {
                        base
                    };
                    (Some(Background::Color(fill)), text, radius)
                }
            }
            Control::Row { selected } => {
                let background = if selected {
                    Some(Background::Color(
                        color(p.accent).scale_alpha(SELECTED_ALPHA),
                    ))
                } else if hovered {
                    tint(HOVER_ALPHA)
                } else {
                    None
                };
                (background, text, self.radius().min(10.0))
            }
            Control::Bar => (
                if hovered { tint(HOVER_ALPHA) } else { None },
                if disabled {
                    color(p.text_muted).scale_alpha(0.45)
                } else {
                    text
                },
                self.radius().min(8.0),
            ),
            Control::Chip { mine } => {
                let accent = color(p.accent);
                let base = if mine { accent } else { color(p.text_muted) };
                let amount = match (mine, hovered) {
                    (true, false) => 0.25,
                    (true, true) => 0.4,
                    (false, false) => 0.15,
                    (false, true) => 0.3,
                };
                (Some(Background::Color(base.scale_alpha(amount))), text, 9.0)
            }
            Control::Primary => {
                let accent = color(p.accent);
                let fill = if hovered {
                    mix(accent, text, HOVER_ALPHA)
                } else {
                    accent
                };
                // A button that does nothing must not look as if it did.
                let (fill, label) = if disabled {
                    (
                        fill.scale_alpha(DISABLED_FILL_ALPHA),
                        color(p.text_muted).scale_alpha(0.6),
                    )
                } else {
                    (fill, color(p.accent_text))
                };
                (Some(Background::Color(fill)), label, self.radius())
            }
        };
        // A reaction the account made is outlined, as its chip is.
        let outline = match control {
            Control::Chip { mine: true } => (color(p.accent), 1.0),
            Control::Chip { mine: false } => (Color::TRANSPARENT, 1.0),
            _ => (Color::TRANSPARENT, 0.0),
        };
        button::Style {
            background,
            text_color,
            border: Border {
                color: outline.0,
                width: outline.1,
                radius: Radius::new(radius),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

/// A palette colour as a toolkit colour.
pub(crate) fn color(c: ThemeColor) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, f32::from(c.a) / 255.0)
}

/// `base` with `amount` of `over` laid on top of it.
fn mix(base: Color, over: Color, amount: f32) -> Color {
    let channel = |a: f32, b: f32| a + (b - a) * amount;
    Color {
        r: channel(base.r, over.r),
        g: channel(base.g, over.g),
        b: channel(base.b, over.b),
        a: base.a,
    }
}

/// Text colour for something painted with `fill`: the palette's text colour or
/// its on-accent colour, whichever reads better.
fn readable_on(fill: ThemeColor, palette: &Palette) -> ThemeColor {
    if palette.text.contrast_ratio(fill) >= palette.accent_text.contrast_ratio(fill) {
        palette.text
    } else {
        palette.accent_text
    }
}

#[cfg(test)]
mod tests {
    use lumina_theme::{MIN_TEXT_CONTRAST, builtin_themes};

    use super::*;

    // The value is clamped to the range of `u8` first, so the cast can neither
    // truncate nor change sign.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn ours(c: Color) -> ThemeColor {
        let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        ThemeColor::rgb(byte(c.r), byte(c.g), byte(c.b))
    }

    #[test]
    fn colours_convert_exactly() {
        let converted = color(ThemeColor::rgba(255, 128, 0, 51));
        assert_eq!(ours(converted), ThemeColor::rgb(255, 128, 0));
        assert!((converted.a - 0.2).abs() < 1e-6);
    }

    #[test]
    fn mixing_moves_towards_the_other_colour() {
        let black = Color::BLACK;
        let white = Color::WHITE;
        assert_eq!(mix(black, white, 0.0), black);
        assert_eq!(mix(black, white, 1.0), white);
        assert!((mix(black, white, 0.25).r - 0.25).abs() < 1e-6);
    }

    #[test]
    fn glass_needs_both_the_theme_and_a_wallpaper() {
        let themes = builtin_themes().unwrap();
        let palette = &themes[0].theme().palette;
        let glass = Effects {
            glass: true,
            corner_radius: 12,
        };
        let flat = Effects {
            glass: false,
            corner_radius: 12,
        };

        let alpha = |look: &Look| match look.surface(Surface::Sidebar).background {
            Some(Background::Color(c)) => c.a,
            other => panic!("{other:?}"),
        };
        assert!((alpha(&Look::new(palette, glass, true)) - GLASS_ALPHA).abs() < 1e-6);
        assert_eq!(alpha(&Look::new(palette, glass, false)), 1.0);
        assert_eq!(alpha(&Look::new(palette, flat, true)), 1.0);
    }

    #[test]
    fn an_accent_is_taken_only_if_it_reads_on_every_surface() {
        for built_in in builtin_themes().unwrap() {
            let name = &built_in.theme().meta.name;
            let palette = built_in.effective_palette().unwrap();
            let look = Look::new(&palette, built_in.theme().effects, false);
            let p = &palette;
            let packed = |c: ThemeColor| u32::from_be_bytes([0, c.r, c.g, c.b]);
            // The theme's own text colour reads on all three: it is taken.
            let tinted = look.with_accent(packed(p.text)).unwrap();
            assert_eq!(tinted.accent(), color(p.text), "{name}");
            assert!(
                tinted.palette.accent_text.contrast_ratio(p.text) >= 1.0,
                "{name}"
            );
            // Nothing else about the look changes.
            assert_eq!(tinted.radius(), look.radius(), "{name}");
            assert_eq!(tinted.muted(), look.muted(), "{name}");
            // The colour of the background itself, and of a panel, is not.
            for behind in [p.background, p.surface, p.surface_raised] {
                assert_eq!(look.with_accent(packed(behind)), None, "{name}");
            }
        }
    }

    /// Text must stay readable on the tints we lay over surfaces, for every
    /// built-in theme, with the palette that is really used.
    #[test]
    fn text_stays_readable_on_hovered_and_selected_rows() {
        for built_in in builtin_themes().unwrap() {
            let name = &built_in.theme().meta.name;
            let p = built_in.effective_palette().unwrap();
            let text = color(p.text);
            for surface in [p.background, p.surface, p.surface_raised] {
                let base = color(surface);
                let hovered = mix(base, text, HOVER_ALPHA);
                let selected = mix(base, color(p.accent), SELECTED_ALPHA);
                for (what, fill) in [("hovered", hovered), ("selected", selected)] {
                    let ratio = p.text.contrast_ratio(ours(fill));
                    assert!(
                        ratio >= MIN_TEXT_CONTRAST,
                        "{name}: text on a {what} row over {surface} is {ratio:.2}"
                    );
                }
            }
            // Text on the accent button and on the notification badge.
            assert!(
                p.accent_text.contrast_ratio(p.accent) >= MIN_TEXT_CONTRAST,
                "{name}"
            );
            let on_badge = readable_on(p.danger, &p);
            assert!(
                on_badge.contrast_ratio(p.danger) >= 3.0,
                "{name}: badge text"
            );
        }
    }

    #[test]
    fn rail_buttons_change_shape_when_selected_or_hovered() {
        let themes = builtin_themes().unwrap();
        let look = Look::new(
            &themes[0].theme().palette,
            Effects {
                glass: false,
                corner_radius: 12,
            },
            false,
        );
        let radius = |selected, status| {
            look.control(Control::Rail { selected }, status)
                .border
                .radius
                .top_left
        };
        assert_eq!(radius(false, button::Status::Active), 24.0, "a circle");
        assert_eq!(radius(true, button::Status::Active), 12.0);
        assert_eq!(radius(false, button::Status::Hovered), 12.0);
    }

    #[test]
    fn disabled_bar_buttons_look_disabled() {
        let themes = builtin_themes().unwrap();
        let look = Look::new(&themes[0].theme().palette, Effects::default(), false);
        let active = look.control(Control::Bar, button::Status::Active);
        let disabled = look.control(Control::Bar, button::Status::Disabled);
        assert!(disabled.text_color.a < active.text_color.a);
    }

    #[test]
    fn disabled_main_buttons_look_disabled_on_every_theme() {
        for installed in builtin_themes().unwrap() {
            let look = Look::new(&installed.theme().palette, Effects::default(), false);
            let fill = |status| match look.control(Control::Primary, status).background {
                Some(Background::Color(fill)) => fill,
                other => panic!("expected a colour, got {other:?}"),
            };
            let active = fill(button::Status::Active);
            let disabled = fill(button::Status::Disabled);
            assert!(disabled.a < active.a, "{}", installed.theme().meta.id);
            // Hovering something that does nothing changes nothing more.
            let text = |status| look.control(Control::Primary, status).text_color;
            assert!(text(button::Status::Disabled).a < text(button::Status::Active).a);
        }
    }

    #[test]
    fn a_focused_text_field_is_outlined_in_the_accent_and_readable() {
        for built_in in builtin_themes().unwrap() {
            let name = &built_in.theme().meta.name;
            let p = built_in.effective_palette().unwrap();
            let look = Look::new(&p, built_in.theme().effects, true);

            let idle = look.input(text_input::Status::Active);
            let focused = look.input(text_input::Status::Focused { is_hovered: false });
            assert_eq!(focused.border.color, color(p.accent), "{name}");
            assert!(focused.border.width > idle.border.width, "{name}");
            assert_ne!(focused.border.color, idle.border.color, "{name}");

            // What is typed, and the hint before anything is typed, stand out
            // from the field they are on.
            let Background::Color(fill) = idle.background else {
                panic!("{name}: the field has a plain fill");
            };
            // The fill is slightly translucent: composite it over the background.
            let field = ours(mix(color(p.background), Color { a: 1.0, ..fill }, fill.a));
            assert!(
                p.text.contrast_ratio(field) >= MIN_TEXT_CONTRAST,
                "{name}: value"
            );
            assert!(
                p.text_muted.contrast_ratio(field) >= MIN_TEXT_CONTRAST,
                "{name}: placeholder"
            );
        }
    }

    #[test]
    fn avatars_are_stable_round_and_readable_on_every_theme() {
        for built_in in builtin_themes().unwrap() {
            let name = &built_in.theme().meta.name;
            let p = built_in.effective_palette().unwrap();
            let look = Look::new(&p, built_in.theme().effects, true);
            let mut fills = std::collections::HashSet::new();
            for person in ["Mira", "Tobias", "Ana", "Kenji", "Zed", "x", ""] {
                let style = look.avatar(person);
                assert_eq!(style, look.avatar(person), "{name}: stable");
                assert_eq!(style.border.radius.top_left, f32::MAX, "{name}: round");
                let Some(Background::Color(fill)) = style.background else {
                    panic!("{name}: avatars have a plain fill");
                };
                let text = style.text_color.expect("avatars set their text colour");
                assert!(
                    ours(text).contrast_ratio(ours(fill)) >= 3.0,
                    "{name}: {person} text on its picture"
                );
                fills.insert(ours(fill));
            }
            assert!(fills.len() > 1, "{name}: not all the same colour");
        }
    }

    #[test]
    fn a_mention_is_tinted_with_the_accent_and_stays_readable() {
        for built_in in builtin_themes().unwrap() {
            let name = &built_in.theme().meta.name;
            let p = built_in.effective_palette().unwrap();
            let look = Look::new(&p, built_in.theme().effects, true);
            let style = look.surface(Surface::Mention);
            let Some(Background::Color(tint)) = style.background else {
                panic!("{name}");
            };
            assert!(tint.a > 0.0 && tint.a < 0.5, "{name}: a tint, not a block");
            for base in [p.background, p.surface] {
                let under = mix(color(base), Color { a: 1.0, ..tint }, tint.a);
                let ratio = p.text.contrast_ratio(ours(under));
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{name}: text on a mention over {base} is {ratio:.2}"
                );
                let muted = p.text_muted.contrast_ratio(ours(under));
                assert!(
                    muted >= 3.0,
                    "{name}: muted text on a mention is {muted:.2}"
                );
            }
        }
    }
}
