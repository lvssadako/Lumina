//! Conversions between sRGB and OKLCH, used by palette extraction.
//!
//! OKLCH is a perceptual colour space: equal steps in lightness (`l`) look
//! equally different whatever the hue. That is what makes a generated palette
//! look balanced, where plain HSL gives a yellow that is far brighter than a
//! blue of the same "lightness". The matrices are the ones published by Björn
//! Ottosson with the `OKLab` colour space.

use crate::Color;

/// A colour in the OKLCH space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Oklch {
    /// Perceptual lightness, `0.0` (black) to `1.0` (white).
    pub l: f64,
    /// Chroma, the "colourfulness". Greys are `0.0`; sRGB tops out near `0.32`.
    pub c: f64,
    /// Hue angle in degrees, `0.0..360.0`.
    pub h: f64,
}

impl Oklch {
    pub(crate) const fn new(l: f64, c: f64, h: f64) -> Self {
        Self { l, c, h }
    }

    /// Converts an sRGB colour. The alpha channel is ignored.
    pub(crate) fn from_color(color: Color) -> Self {
        let [red, green, blue] = [color.r, color.g, color.b].map(decode_channel);

        // Linear sRGB to the (cube-rooted) cone responses of the eye.
        let cone_l =
            (0.412_221_470_8 * red + 0.536_332_536_3 * green + 0.051_445_992_9 * blue).cbrt();
        let cone_m =
            (0.211_903_498_2 * red + 0.680_699_545_1 * green + 0.107_396_956_6 * blue).cbrt();
        let cone_s =
            (0.088_302_461_9 * red + 0.281_718_837_6 * green + 0.629_978_700_5 * blue).cbrt();

        // Cone responses to lightness and the two opponent axes
        // (green-red and blue-yellow).
        let lightness =
            0.210_454_255_3 * cone_l + 0.793_617_785_0 * cone_m - 0.004_072_046_8 * cone_s;
        let green_red =
            1.977_998_495_1 * cone_l - 2.428_592_205_0 * cone_m + 0.450_593_709_9 * cone_s;
        let blue_yellow =
            0.025_904_037_1 * cone_l + 0.782_771_766_2 * cone_m - 0.808_675_766_0 * cone_s;

        Self {
            l: lightness,
            c: green_red.hypot(blue_yellow),
            h: blue_yellow.atan2(green_red).to_degrees().rem_euclid(360.0),
        }
    }

    /// Converts to an opaque sRGB colour.
    ///
    /// Lightness is clamped to `0.0..=1.0`. If the colour lies outside the sRGB
    /// gamut its chroma is reduced, keeping lightness and hue, until it fits.
    pub(crate) fn to_color(self) -> Color {
        let lightness = self.l.clamp(0.0, 1.0);
        let chroma = self.c.max(0.0);
        let hue = self.h;

        let mut linear = linear_rgb(lightness, chroma, hue);
        if !in_gamut(linear) {
            // Largest chroma that still fits, found by bisection.
            let (mut fits, mut too_much) = (0.0, chroma);
            for _ in 0..24 {
                let middle = f64::midpoint(fits, too_much);
                if in_gamut(linear_rgb(lightness, middle, hue)) {
                    fits = middle;
                } else {
                    too_much = middle;
                }
            }
            linear = linear_rgb(lightness, fits, hue);
        }
        let [red, green, blue] = linear.map(encode_channel);
        Color::rgb(red, green, blue)
    }
}

/// Linear-light RGB for an OKLCH colour. Components may fall outside `0..=1`.
fn linear_rgb(lightness: f64, chroma: f64, hue: f64) -> [f64; 3] {
    let (sin, cos) = hue.to_radians().sin_cos();
    let (green_red, blue_yellow) = (chroma * cos, chroma * sin);

    let cone_l = (lightness + 0.396_337_777_4 * green_red + 0.215_803_757_3 * blue_yellow).powi(3);
    let cone_m = (lightness - 0.105_561_345_8 * green_red - 0.063_854_172_8 * blue_yellow).powi(3);
    let cone_s = (lightness - 0.089_484_177_5 * green_red - 1.291_485_548_0 * blue_yellow).powi(3);

    [
        4.076_741_662_1 * cone_l - 3.307_711_591_3 * cone_m + 0.230_969_929_2 * cone_s,
        -1.268_438_004_6 * cone_l + 2.609_757_401_1 * cone_m - 0.341_319_396_5 * cone_s,
        -0.004_196_086_3 * cone_l - 0.703_418_614_7 * cone_m + 1.707_614_701_0 * cone_s,
    ]
}

/// Tolerance for rounding noise at the edges of the gamut.
const GAMUT_EPSILON: f64 = 1e-6;

fn in_gamut(rgb: [f64; 3]) -> bool {
    rgb.iter()
        .all(|c| (-GAMUT_EPSILON..=1.0 + GAMUT_EPSILON).contains(c))
}

/// sRGB transfer function, inverse: 8-bit channel to linear light.
fn decode_channel(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// sRGB transfer function: linear light to an 8-bit channel.
// The input is clamped to 0..=1 and the transfer function maps that range onto
// itself, so the rounded result is in 0..=255: the cast can neither truncate
// nor change sign.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn encode_channel(linear: f64) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let encoded = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64, tolerance: f64, what: &str) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{what}: expected {expected}, got {actual}"
        );
    }

    /// Distance between two angles in degrees, in `0.0..=180.0`.
    fn hue_distance(a: f64, b: f64) -> f64 {
        let d = (a - b).rem_euclid(360.0);
        d.min(360.0 - d)
    }

    #[test]
    fn matches_published_reference_values() {
        // Reference values from the OKLab specification.
        let cases = [
            (Color::rgb(255, 255, 255), 1.0, 0.0, None),
            (Color::rgb(0, 0, 0), 0.0, 0.0, None),
            (Color::rgb(255, 0, 0), 0.6280, 0.2577, Some(29.23)),
            (Color::rgb(0, 255, 0), 0.8664, 0.2948, Some(142.50)),
            (Color::rgb(0, 0, 255), 0.4520, 0.3132, Some(264.05)),
        ];
        for (color, l, c, h) in cases {
            let oklch = Oklch::from_color(color);
            assert_close(oklch.l, l, 1e-3, &format!("{color} lightness"));
            assert_close(oklch.c, c, 1e-3, &format!("{color} chroma"));
            if let Some(h) = h {
                assert_close(oklch.h, h, 0.1, &format!("{color} hue"));
            }
        }
    }

    #[test]
    fn round_trips_through_the_colour_space() {
        for r in (0..=255).step_by(15) {
            for g in (0..=255).step_by(15) {
                for b in (0..=255).step_by(15) {
                    let color = Color::rgb(r, g, b);
                    assert_eq!(Oklch::from_color(color).to_color(), color);
                }
            }
        }
    }

    #[test]
    fn greys_have_no_chroma() {
        for v in [0, 1, 64, 128, 200, 255] {
            let oklch = Oklch::from_color(Color::rgb(v, v, v));
            assert!(oklch.c < 1e-3, "grey {v} has chroma {}", oklch.c);
        }
    }

    #[test]
    fn out_of_gamut_colours_lose_chroma_but_keep_hue_and_lightness() {
        // Far more chroma than sRGB can show at this lightness.
        let wanted = Oklch::new(0.7, 0.4, 150.0);
        let shown = Oklch::from_color(wanted.to_color());
        assert!(shown.c < wanted.c, "chroma should be reduced");
        assert!(shown.c > 0.1, "but not collapse to grey");
        assert_close(shown.l, wanted.l, 0.01, "lightness");
        assert!(hue_distance(shown.h, wanted.h) < 3.0, "hue {}", shown.h);
    }

    #[test]
    fn extreme_inputs_do_not_panic_or_leave_the_gamut() {
        assert_eq!(Oklch::new(-1.0, 0.5, 10.0).to_color(), Color::rgb(0, 0, 0));
        assert_eq!(
            Oklch::new(2.0, 0.5, 10.0).to_color(),
            Color::rgb(255, 255, 255)
        );
        // Negative chroma and out-of-range hues are tolerated.
        let _ = Oklch::new(0.5, -1.0, -45.0).to_color();
        let _ = Oklch::new(0.5, 0.1, 725.0).to_color();
    }
}
