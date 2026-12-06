use std::f64::consts::TAU;

use serde::{Deserialize, Serialize};

use crate::{Color, ExtractError, MIN_TEXT_CONTRAST, Palette, oklch::Oklch};

/// Which kind of interface to generate a palette for.
///
/// In `theme.toml` it is written in lowercase: `scheme = "dark"`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    /// Dark surfaces with light text.
    Dark,
    /// Light surfaces with dark text.
    Light,
    /// Pick from the image: [`Scheme::Light`] for a bright image (average
    /// `OKLab` lightness of at least `0.7`), [`Scheme::Dark`] otherwise.
    #[default]
    Auto,
}

/// Pixels with an alpha below this are treated as transparent and ignored.
const MIN_VISIBLE_ALPHA: u8 = 128;

/// Number of hue buckets used to find the dominant hue, and the width of each.
const HUE_BUCKETS: usize = 24;
const BUCKET_DEGREES: f64 = 15.0;
const _: () = assert!(HUE_BUCKETS * 15 == 360, "the buckets must cover the circle");

/// Hue used when the image has no colour to speak of (OKLCH degrees, indigo).
const FALLBACK_HUE: f64 = 275.0;

/// Average chroma below which an image counts as monochrome.
const MONOCHROME_CHROMA: f64 = 0.02;

/// Average lightness from which [`Scheme::Auto`] chooses a light interface.
const BRIGHT_IMAGE_LIGHTNESS: f64 = 0.7;

/// Bounds of the accent chroma: enough to read as a colour, not so much that
/// it glares.
const ACCENT_CHROMA: (f64, f64) = (0.09, 0.19);

/// Largest chroma used to tint surfaces and text with the image's hue.
const MAX_TINT_CHROMA: f64 = 0.035;

/// Hues of the status colours, fixed so that "danger" is always red-ish.
const SUCCESS_HUE: f64 = 150.0;
const WARNING_HUE: f64 = 85.0;
const DANGER_HUE: f64 = 22.0;

/// Lightness step used when nudging a colour to reach a contrast ratio.
const CONTRAST_STEP: f64 = 0.01;

/// What the pixels say about the image.
struct Summary {
    /// Hue of the dominant colour, in OKLCH degrees.
    hue: f64,
    /// Typical chroma of the dominant colour.
    accent_chroma: f64,
    /// Average chroma of the whole image.
    mean_chroma: f64,
    /// Average lightness of the whole image.
    mean_lightness: f64,
}

/// Derives a [`Palette`] from the pixels of an image.
///
/// This is a pure function: it knows nothing about files or decoding, so any
/// source of pixels works (and it is easy to test). The caller decodes the
/// image and should **downscale it first**, for example to 256 pixels on the
/// long side: the cost is linear in the number of pixels and nothing is gained
/// from looking at every pixel of a 4K wallpaper.
///
/// How it works:
///
/// 1. Pixels that are mostly transparent are ignored.
/// 2. The **dominant hue** is found with a histogram of hues in which each
///    pixel is weighted by its chroma squared, so a vivid subject wins over a
///    large, washed-out background. The result is the accent.
/// 3. Surfaces and text are neutral colours lightly **tinted** with that hue,
///    more strongly the more colourful the image is. A monochrome image gives
///    neutral greys and an indigo accent.
/// 4. Every text colour and the accent are then nudged in lightness until they
///    meet [`MIN_TEXT_CONTRAST`], so the result is **always readable**
///    whatever the image looks like.
///
/// The output is deterministic for a given input on a given platform. Floating
/// point differences between platforms may change a colour channel by one.
///
/// # Errors
///
/// Returns [`ExtractError::NoVisiblePixels`] if `pixels` is empty or fully
/// transparent.
///
/// # Examples
///
/// ```
/// use lumina_theme::{extract_palette, Color, Scheme, MIN_TEXT_CONTRAST};
///
/// // A stand-in for a decoded wallpaper: mostly teal, a little grey.
/// let mut pixels = vec![Color::rgb(20, 150, 140); 900];
/// pixels.extend(vec![Color::rgb(120, 120, 120); 100]);
///
/// let palette = extract_palette(&pixels, Scheme::Dark)?;
/// assert!(palette.text_contrast() >= MIN_TEXT_CONTRAST);
/// # Ok::<(), lumina_theme::ExtractError>(())
/// ```
pub fn extract_palette(pixels: &[Color], scheme: Scheme) -> Result<Palette, ExtractError> {
    let summary = summarise(pixels).ok_or(ExtractError::NoVisiblePixels)?;
    let scheme = match scheme {
        Scheme::Auto if summary.mean_lightness >= BRIGHT_IMAGE_LIGHTNESS => Scheme::Light,
        Scheme::Auto => Scheme::Dark,
        explicit => explicit,
    };
    Ok(build_palette(&summary, scheme))
}

/// Collects the statistics the palette is built from. `None` if there is
/// nothing to look at.
fn summarise(pixels: &[Color]) -> Option<Summary> {
    #[derive(Clone, Copy, Default)]
    struct Bucket {
        weight: f64,
        /// Weighted sum of the hue as a unit vector, so that hues on either
        /// side of 0 degrees average correctly.
        x: f64,
        y: f64,
        /// Weighted sum of chroma.
        chroma: f64,
    }

    let mut buckets = [Bucket::default(); HUE_BUCKETS];
    let (mut count, mut chroma_sum, mut lightness_sum) = (0_u64, 0.0, 0.0);

    for pixel in pixels.iter().filter(|p| p.a >= MIN_VISIBLE_ALPHA) {
        let oklch = Oklch::from_color(*pixel);
        count += 1;
        chroma_sum += oklch.c;
        lightness_sum += oklch.l;

        let weight = oklch.c * oklch.c;
        let radians = oklch.h.to_radians();
        let bucket = &mut buckets[bucket_of(oklch.h)];
        bucket.weight += weight;
        bucket.x += weight * radians.cos();
        bucket.y += weight * radians.sin();
        bucket.chroma += weight * oklch.c;
    }
    if count == 0 {
        return None;
    }

    #[allow(clippy::cast_precision_loss)] // A pixel count far below 2^53.
    let count = count as f64;
    let (mean_chroma, mean_lightness) = (chroma_sum / count, lightness_sum / count);

    // The dominant hue is the busiest bucket together with its two neighbours,
    // so a hue that straddles a bucket edge is not split in half.
    let window = |centre: usize| {
        [centre + HUE_BUCKETS - 1, centre, centre + 1]
            .map(|i| buckets[i % HUE_BUCKETS])
            .into_iter()
            .fold(Bucket::default(), |sum, b| Bucket {
                weight: sum.weight + b.weight,
                x: sum.x + b.x,
                y: sum.y + b.y,
                chroma: sum.chroma + b.chroma,
            })
    };
    let dominant = (0..HUE_BUCKETS)
        .map(window)
        .fold(Bucket::default(), |best, w| {
            if w.weight > best.weight { w } else { best }
        });

    let (hue, accent_chroma) = if mean_chroma < MONOCHROME_CHROMA || dominant.weight <= 0.0 {
        (FALLBACK_HUE, ACCENT_CHROMA.0)
    } else {
        (
            dominant.y.atan2(dominant.x).rem_euclid(TAU).to_degrees(),
            (dominant.chroma / dominant.weight).clamp(ACCENT_CHROMA.0, ACCENT_CHROMA.1),
        )
    };

    Some(Summary {
        hue,
        accent_chroma,
        mean_chroma: if mean_chroma < MONOCHROME_CHROMA {
            0.0
        } else {
            mean_chroma
        },
        mean_lightness,
    })
}

/// Index of the hue bucket that `hue` (degrees) falls into.
fn bucket_of(hue: f64) -> usize {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    // `hue` is in 0..360 so the quotient is in 0..HUE_BUCKETS; `min` guards
    // the rounding edge at exactly 360.
    let bucket = (hue / BUCKET_DEGREES) as usize;
    bucket.min(HUE_BUCKETS - 1)
}

/// Lays out the ten roles for the chosen scheme.
fn build_palette(summary: &Summary, scheme: Scheme) -> Palette {
    let hue = summary.hue;
    let dark = scheme != Scheme::Light;

    // How strongly neutrals pick up the image's hue. Light surfaces are close
    // to white, so even a little chroma shows; they get a gentler tint.
    let tint = (summary.mean_chroma * 0.35).min(MAX_TINT_CHROMA) * if dark { 1.0 } else { 0.4 };
    let neutral = |l: f64, share: f64| Oklch::new(l, tint * share, hue).to_color();

    let (background, surface, surface_raised) = if dark {
        (neutral(0.17, 1.0), neutral(0.21, 1.0), neutral(0.26, 1.0))
    } else {
        (neutral(0.965, 1.0), neutral(0.99, 0.5), neutral(0.93, 1.0))
    };
    let surfaces = [background, surface, surface_raised];

    // Which way to push a colour so it moves away from the surfaces.
    let away = if dark {
        Direction::Lighter
    } else {
        Direction::Darker
    };

    let text = ensure_contrast(
        Oklch::new(if dark { 0.94 } else { 0.22 }, tint * 0.3, hue),
        &surfaces,
        away,
    );
    let text_muted = ensure_contrast(
        Oklch::new(if dark { 0.72 } else { 0.48 }, tint * 0.6, hue),
        &surfaces,
        away,
    );

    // The accent is the background of `accent_text`, which is the darkest (or
    // lightest) surface. It moves away from it, like any other text would.
    let accent_text = if dark { background } else { surface };
    let accent = ensure_contrast(
        Oklch::new(if dark { 0.74 } else { 0.52 }, summary.accent_chroma, hue),
        &[accent_text],
        away,
    );

    let status = |hue: f64| {
        ensure_contrast(
            Oklch::new(if dark { 0.74 } else { 0.50 }, 0.15, hue),
            &surfaces,
            away,
        )
    };

    Palette {
        background,
        surface,
        surface_raised,
        text,
        text_muted,
        accent,
        accent_text,
        success: status(SUCCESS_HUE),
        warning: status(WARNING_HUE),
        danger: status(DANGER_HUE),
    }
}

/// Direction in which a colour's lightness moves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Lighter,
    Darker,
}

/// Converts `colour` to sRGB, moving its lightness in `direction` until it
/// reaches [`MIN_TEXT_CONTRAST`] against every colour in `against`.
///
/// Contrast is measured on the final 8-bit colour, which is what the theme will
/// contain. If the limit of the range is reached first (pure black or white),
/// that is returned: the surfaces this is used with are far enough from the
/// extremes for that never to happen, and a test sweeps every hue to prove it.
fn ensure_contrast(mut colour: Oklch, against: &[Color], direction: Direction) -> Color {
    let step = match direction {
        Direction::Lighter => CONTRAST_STEP,
        Direction::Darker => -CONTRAST_STEP,
    };
    loop {
        let rgb = colour.to_color();
        let readable = against
            .iter()
            .all(|surface| rgb.contrast_ratio(*surface) >= MIN_TEXT_CONTRAST);
        if readable || colour.l <= 0.0 || colour.l >= 1.0 {
            return rgb;
        }
        colour.l = (colour.l + step).clamp(0.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLUE: Color = Color::rgb(30, 80, 220);
    const RED: Color = Color::rgb(220, 40, 40);
    const GREEN: Color = Color::rgb(30, 190, 70);

    /// `count` copies of each colour, in order.
    fn image(parts: &[(Color, usize)]) -> Vec<Color> {
        parts
            .iter()
            .flat_map(|&(color, count)| std::iter::repeat_n(color, count))
            .collect()
    }

    fn hue_of(color: Color) -> f64 {
        Oklch::from_color(color).h
    }

    /// Distance between two angles in degrees, in `0.0..=180.0`.
    fn hue_distance(a: f64, b: f64) -> f64 {
        let d = (a - b).rem_euclid(360.0);
        d.min(360.0 - d)
    }

    /// Every readability promise the extraction makes.
    fn assert_readable(p: &Palette, what: &str) {
        let surfaces = [
            ("background", p.background),
            ("surface", p.surface),
            ("raised", p.surface_raised),
        ];
        for (name, surface) in surfaces {
            for (role, color) in [
                ("text", p.text),
                ("muted text", p.text_muted),
                ("success", p.success),
                ("warning", p.warning),
                ("danger", p.danger),
            ] {
                let ratio = color.contrast_ratio(surface);
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{what}: {role} on {name} has contrast {ratio:.2}"
                );
            }
        }
        let ratio = p.accent_text.contrast_ratio(p.accent);
        assert!(
            ratio >= MIN_TEXT_CONTRAST,
            "{what}: accent text on accent has contrast {ratio:.2}"
        );
    }

    fn grey(lightness: f64) -> Oklch {
        Oklch::new(lightness, 0.0, 0.0)
    }

    #[test]
    fn ensure_contrast_moves_lightness_in_the_requested_direction() {
        // Each starting colour is too close to its surface to be readable. (A
        // single surface cannot be used for both directions: only a sliver of
        // mid greys can be reached from either side.)
        let dark_surface = grey(0.3).to_color();
        let too_close = grey(0.35);
        assert!(too_close.to_color().contrast_ratio(dark_surface) < MIN_TEXT_CONTRAST);
        let lighter = ensure_contrast(too_close, &[dark_surface], Direction::Lighter);
        assert!(lighter.contrast_ratio(dark_surface) >= MIN_TEXT_CONTRAST);
        assert!(lighter.relative_luminance() > dark_surface.relative_luminance());

        let light_surface = grey(0.85).to_color();
        let too_close = grey(0.8);
        assert!(too_close.to_color().contrast_ratio(light_surface) < MIN_TEXT_CONTRAST);
        let darker = ensure_contrast(too_close, &[light_surface], Direction::Darker);
        assert!(darker.contrast_ratio(light_surface) >= MIN_TEXT_CONTRAST);
        assert!(darker.relative_luminance() < light_surface.relative_luminance());
    }

    #[test]
    fn ensure_contrast_satisfies_every_surface_at_once() {
        // Readable on the dark surface alone, not on the lighter one.
        let (dark, mid) = (grey(0.2).to_color(), grey(0.5).to_color());
        let start = grey(0.6);
        assert!(start.to_color().contrast_ratio(dark) >= MIN_TEXT_CONTRAST);
        assert!(start.to_color().contrast_ratio(mid) < MIN_TEXT_CONTRAST);

        let result = ensure_contrast(start, &[dark, mid], Direction::Lighter);
        assert!(result.contrast_ratio(dark) >= MIN_TEXT_CONTRAST);
        assert!(result.contrast_ratio(mid) >= MIN_TEXT_CONTRAST);
    }

    #[test]
    fn ensure_contrast_stops_at_the_extreme_when_the_target_is_out_of_reach() {
        // White on #777777 is 4.48:1, just short, so the search must end at
        // white instead of looping forever.
        let surface = Color::rgb(0x77, 0x77, 0x77);
        let result = ensure_contrast(grey(0.8), &[surface], Direction::Lighter);
        assert_eq!(result, Color::rgb(255, 255, 255));
        assert!(result.contrast_ratio(surface) < MIN_TEXT_CONTRAST);
    }

    #[test]
    fn ensure_contrast_leaves_a_readable_colour_alone() {
        let surface = grey(0.2).to_color();
        let start = grey(0.9);
        assert_eq!(
            ensure_contrast(start, &[surface], Direction::Lighter),
            start.to_color()
        );
    }

    #[test]
    fn rejects_images_without_visible_pixels() {
        assert_eq!(
            extract_palette(&[], Scheme::Dark),
            Err(ExtractError::NoVisiblePixels)
        );
        let transparent = vec![Color::rgba(255, 0, 0, 0); 50];
        assert_eq!(
            extract_palette(&transparent, Scheme::Dark),
            Err(ExtractError::NoVisiblePixels)
        );
        // Just under the visibility threshold.
        let faint = vec![Color::rgba(255, 0, 0, MIN_VISIBLE_ALPHA - 1); 50];
        assert_eq!(
            extract_palette(&faint, Scheme::Dark),
            Err(ExtractError::NoVisiblePixels)
        );
    }

    #[test]
    fn transparent_pixels_do_not_vote() {
        let pixels = image(&[(Color::rgba(220, 40, 40, 0), 1000), (BLUE, 10)]);
        let palette = extract_palette(&pixels, Scheme::Dark).unwrap();
        assert!(hue_distance(hue_of(palette.accent), hue_of(BLUE)) < 12.0);
    }

    #[test]
    fn accent_follows_the_dominant_hue() {
        let mostly_blue = image(&[(BLUE, 800), (RED, 200)]);
        let mostly_red = image(&[(BLUE, 200), (RED, 800)]);
        for (pixels, expected) in [(mostly_blue, BLUE), (mostly_red, RED)] {
            let palette = extract_palette(&pixels, Scheme::Dark).unwrap();
            let distance = hue_distance(hue_of(palette.accent), hue_of(expected));
            assert!(distance < 12.0, "accent is {distance:.1} degrees off");
        }
    }

    #[test]
    fn vivid_colours_beat_washed_out_ones() {
        let pale_pink = Color::rgb(235, 215, 220);
        let pixels = image(&[(pale_pink, 700), (GREEN, 300)]);
        let palette = extract_palette(&pixels, Scheme::Dark).unwrap();
        assert!(hue_distance(hue_of(palette.accent), hue_of(GREEN)) < 12.0);
    }

    #[test]
    fn a_hue_straddling_zero_degrees_is_not_split() {
        // Two reds on either side of the 0/360 degree seam.
        let a = Oklch::new(0.62, 0.2, 5.0).to_color();
        let b = Oklch::new(0.62, 0.2, 355.0).to_color();
        let pixels = image(&[(a, 500), (b, 500), (BLUE, 300)]);
        let palette = extract_palette(&pixels, Scheme::Dark).unwrap();
        assert!(
            hue_distance(hue_of(palette.accent), 0.0) < 12.0,
            "accent hue is {}",
            hue_of(palette.accent)
        );
    }

    #[test]
    fn monochrome_images_get_neutral_surfaces_and_the_fallback_accent() {
        for grey in [0_u8, 90, 200, 255] {
            let pixels = vec![Color::rgb(grey, grey, grey); 100];
            let p = extract_palette(&pixels, Scheme::Dark).unwrap();
            for surface in [p.background, p.surface, p.surface_raised] {
                let spread = surface
                    .r
                    .abs_diff(surface.g)
                    .max(surface.g.abs_diff(surface.b));
                assert!(spread <= 1, "grey {grey}: {surface} is tinted");
            }
            assert!(
                hue_distance(hue_of(p.accent), FALLBACK_HUE) < 12.0,
                "grey {grey}: accent hue {}",
                hue_of(p.accent)
            );
            assert_readable(&p, &format!("grey {grey}"));
        }
    }

    #[test]
    fn colourful_images_tint_the_surfaces() {
        let pixels = image(&[(BLUE, 100)]);
        let p = extract_palette(&pixels, Scheme::Dark).unwrap();
        assert!(
            p.background.b > p.background.r,
            "{} is not bluish",
            p.background
        );
    }

    #[test]
    fn explicit_schemes_are_respected_whatever_the_image() {
        let bright = image(&[(Color::rgb(250, 250, 250), 100)]);
        let dark = image(&[(Color::rgb(5, 5, 5), 100)]);
        for pixels in [&bright, &dark] {
            let d = extract_palette(pixels, Scheme::Dark).unwrap();
            assert!(d.background.relative_luminance() < 0.05);
            assert!(d.text.relative_luminance() > 0.5);
            let l = extract_palette(pixels, Scheme::Light).unwrap();
            assert!(l.background.relative_luminance() > 0.8);
            assert!(l.text.relative_luminance() < 0.1);
        }
    }

    #[test]
    fn auto_scheme_follows_the_brightness_of_the_image() {
        let bright = image(&[(Color::rgb(245, 245, 235), 100)]);
        let dark = image(&[(Color::rgb(15, 20, 40), 100)]);
        let vivid = image(&[(BLUE, 100)]);

        let light_ui = extract_palette(&bright, Scheme::Auto).unwrap();
        assert!(light_ui.background.relative_luminance() > 0.8);
        for pixels in [&dark, &vivid] {
            let dark_ui = extract_palette(pixels, Scheme::Auto).unwrap();
            assert!(dark_ui.background.relative_luminance() < 0.05);
        }
    }

    #[test]
    fn every_hue_yields_a_readable_palette_in_both_schemes() {
        // The guarantee the module advertises, checked across the colour wheel
        // and several chroma levels, including the awkward yellows and blues.
        for scheme in [Scheme::Dark, Scheme::Light] {
            for hue in (0..360).step_by(5) {
                for (lightness, chroma) in [(0.3, 0.05), (0.6, 0.15), (0.85, 0.1), (0.5, 0.3)] {
                    let color = Oklch::new(lightness, chroma, f64::from(hue)).to_color();
                    let palette = extract_palette(&vec![color; 64], scheme).unwrap();
                    assert_readable(&palette, &format!("{scheme:?} hue {hue} {color}"));
                }
            }
        }
    }

    #[test]
    fn a_noisy_real_world_like_image_is_readable() {
        // Deterministic pseudo-random pixels: a cheap stand-in for a photo.
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let pixels: Vec<Color> = (0..5000)
            .map(|_| {
                let [r, g, b, ..] = next().to_le_bytes();
                Color::rgb(r, g, b)
            })
            .collect();
        for scheme in [Scheme::Dark, Scheme::Light, Scheme::Auto] {
            let palette = extract_palette(&pixels, scheme).unwrap();
            assert_readable(&palette, &format!("noise {scheme:?}"));
        }
    }

    #[test]
    fn output_is_opaque_and_deterministic() {
        let pixels = image(&[(BLUE, 300), (RED, 100), (GREEN, 50)]);
        let first = extract_palette(&pixels, Scheme::Auto).unwrap();
        let again = extract_palette(&pixels, Scheme::Auto).unwrap();
        assert_eq!(first, again);
        for color in [
            first.background,
            first.surface,
            first.surface_raised,
            first.text,
            first.text_muted,
            first.accent,
            first.accent_text,
            first.success,
            first.warning,
            first.danger,
        ] {
            assert_eq!(color.a, 255);
        }
    }

    #[test]
    fn dark_surfaces_get_lighter_as_they_rise() {
        let p = extract_palette(&image(&[(BLUE, 10)]), Scheme::Dark).unwrap();
        assert!(p.background.relative_luminance() < p.surface.relative_luminance());
        assert!(p.surface.relative_luminance() < p.surface_raised.relative_luminance());
    }

    #[test]
    fn status_colours_keep_their_meaning() {
        // Whatever the wallpaper, "danger" stays red-ish and "success" green.
        let p = extract_palette(&image(&[(BLUE, 10)]), Scheme::Dark).unwrap();
        assert!(hue_distance(hue_of(p.danger), DANGER_HUE) < 12.0);
        assert!(hue_distance(hue_of(p.success), SUCCESS_HUE) < 12.0);
        assert!(hue_distance(hue_of(p.warning), WARNING_HUE) < 12.0);
    }

    #[test]
    fn extracted_palette_makes_a_valid_theme() {
        use crate::{Effects, SCHEMA_VERSION, Theme, ThemeMeta};
        use lumina_core::ExtensionId;

        let palette = extract_palette(&image(&[(BLUE, 10)]), Scheme::Dark).unwrap();
        let theme = Theme {
            meta: ThemeMeta {
                schema: SCHEMA_VERSION,
                id: ExtensionId::new("from-wallpaper").unwrap(),
                name: "From wallpaper".into(),
                version: semver::Version::new(0, 1, 0),
                authors: vec![],
                description: String::new(),
                license: None,
            },
            palette,
            wallpaper: None,
            effects: Effects::default(),
        };
        let text = toml::to_string(&theme).unwrap();
        assert_eq!(Theme::from_toml(&text).unwrap(), theme);
    }
}
