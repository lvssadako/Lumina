//! Turning a theme's wallpaper into pixels ready to draw behind the interface.
//!
//! A theme says how its wallpaper should look (`blur`, `dim`); this module does
//! that work once, on the CPU, so that any renderer can just paint the result.
//! No toolkit has a blur that is free and the same everywhere, and a blurred
//! image changes only when the theme does, so it is done ahead of time.
//!
//! The pixels come from [`decode`], so they obey the same limits as every other
//! wallpaper: a hostile image is refused before it costs anything.

use image::{RgbaImage, imageops};

use crate::{DecodeError, MAX_WALLPAPER_BLUR, Wallpaper, wallpaper::decode};

/// The width a wallpaper's `blur` radius is measured against. A blur of 12 means
/// 12 pixels on a 1920 pixel wide image, and proportionally less on a smaller one.
const REFERENCE_WIDTH: f32 = 1920.0;

/// Biggest blur radius, in pixels, that is applied to the image as it is
/// drawn. A stronger blur is done on a smaller copy instead, which looks the
/// same once the blurred result is scaled back up, and costs far less.
const MAX_WORKING_SIGMA: f32 = 6.0;

/// Smallest the working copy of a strongly blurred image may get.
const MIN_BLURRED_DIMENSION: u32 = 160;

/// Wallpaper pixels, scaled, blurred and dimmed as its theme asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backdrop {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height` opaque pixels as RGBA, row by row. Transparent parts of
    /// the original are shown over black.
    pub rgba: Vec<u8>,
}

impl Backdrop {
    /// Decodes `bytes` and applies the `blur` and `dim` of `wallpaper`.
    ///
    /// The image is shrunk to fit `max_dimension` pixels on its longer side (and
    /// further if the blur is strong), and never enlarged. Choose a size a little
    /// above the biggest window you expect: the renderer scales it to fit.
    ///
    /// # Errors
    ///
    /// Returns a [`DecodeError`] if the bytes are not a PNG, JPEG or WebP image,
    /// are too large, or are damaged.
    pub fn render(
        bytes: &[u8],
        wallpaper: &Wallpaper,
        max_dimension: u32,
    ) -> Result<Self, DecodeError> {
        let (_, decoded) = decode(bytes)?;

        let blur = wallpaper.blur.clamp(0.0, MAX_WALLPAPER_BLUR);
        let longest = working_size(max_dimension.max(1), blur);
        let fitted = if decoded.width().max(decoded.height()) > longest {
            decoded.resize(longest, longest, imageops::FilterType::Triangle)
        } else {
            decoded
        };
        let mut pixels = fitted.to_rgba8();

        // Measured against a 1920 pixel wide image, so the look does not depend
        // on the size we happened to work at.
        let width = f32::from(u16::try_from(pixels.width()).unwrap_or(u16::MAX));
        let sigma = blur * width / REFERENCE_WIDTH;
        if sigma >= 0.3 {
            pixels = imageops::blur(&pixels, sigma);
        }

        // `dim` is a black overlay: keeping `1 - dim` of each channel is the
        // same thing. Alpha is folded in the same way, over black.
        let keep = 1.0 - wallpaper.dim.clamp(0.0, 1.0);
        Ok(finish(&pixels, keep))
    }
}

/// Longest side the image should be worked at: `max_dimension`, or less when a
/// strong blur lets us get the same look from a smaller copy.
fn working_size(max_dimension: u32, blur: f32) -> u32 {
    if blur <= MAX_WORKING_SIGMA {
        return max_dimension;
    }
    let scaled = to_u32(
        f32::from(u16::try_from(max_dimension).unwrap_or(u16::MAX)) * MAX_WORKING_SIGMA / blur,
    );
    scaled.max(MIN_BLURRED_DIMENSION).min(max_dimension)
}

fn finish(pixels: &RgbaImage, keep: f32) -> Backdrop {
    let mut rgba = Vec::with_capacity(pixels.as_raw().len());
    for pixel in pixels.pixels() {
        let opacity = f32::from(pixel[3]) / 255.0 * keep;
        rgba.extend([
            to_u8(f32::from(pixel[0]) * opacity),
            to_u8(f32::from(pixel[1]) * opacity),
            to_u8(f32::from(pixel[2]) * opacity),
            255,
        ]);
    }
    Backdrop {
        width: pixels.width(),
        height: pixels.height(),
        rgba,
    }
}

/// Rounds to the nearest `u8`, saturating at both ends.
// The value is clamped to the range of `u8` first, so the cast can neither
// truncate nor change sign.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn to_u8(value: f32) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

/// Rounds to the nearest `u32`, saturating at zero and at 65535 (far more than
/// an image side can be here).
// Clamped to a range `u32` holds, so the cast neither truncates nor changes sign.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn to_u32(value: f32) -> u32 {
    value.round().clamp(0.0, 65_535.0) as u32
}

#[cfg(test)]
mod tests {
    use image::{ImageFormat, Rgba};

    use super::*;
    use crate::test_util::png;

    fn wallpaper(blur: f32, dim: f32) -> Wallpaper {
        Wallpaper {
            path: "wallpaper.png".into(),
            blur,
            dim,
            extract_palette: false,
            scheme: crate::Scheme::Auto,
        }
    }

    fn pixel(backdrop: &Backdrop, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * backdrop.width + x) * 4) as usize;
        backdrop.rgba[at..at + 4].try_into().unwrap()
    }

    /// Left half black, right half white.
    fn split_png(size: u32) -> Vec<u8> {
        let image = RgbaImage::from_fn(size, size, |x, _| {
            if x < size / 2 {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([255, 255, 255, 255])
            }
        });
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn an_untouched_wallpaper_keeps_its_pixels() {
        let bytes = png(8, 4, [200, 100, 50, 255]);
        let backdrop = Backdrop::render(&bytes, &wallpaper(0.0, 0.0), 1000).unwrap();
        assert_eq!((backdrop.width, backdrop.height), (8, 4));
        assert_eq!(backdrop.rgba.len(), 8 * 4 * 4);
        assert_eq!(pixel(&backdrop, 3, 2), [200, 100, 50, 255]);
    }

    #[test]
    fn dim_darkens_towards_black() {
        let bytes = png(4, 4, [200, 100, 50, 255]);
        let half = Backdrop::render(&bytes, &wallpaper(0.0, 0.5), 100).unwrap();
        assert_eq!(pixel(&half, 0, 0), [100, 50, 25, 255]);
        let black = Backdrop::render(&bytes, &wallpaper(0.0, 1.0), 100).unwrap();
        assert_eq!(pixel(&black, 0, 0), [0, 0, 0, 255]);
        // Out-of-range values are clamped, not trusted.
        let clamped = Backdrop::render(&bytes, &wallpaper(0.0, -3.0), 100).unwrap();
        assert_eq!(pixel(&clamped, 0, 0), [200, 100, 50, 255]);
    }

    #[test]
    fn transparency_is_shown_over_black() {
        let bytes = png(2, 2, [200, 200, 200, 128]);
        let backdrop = Backdrop::render(&bytes, &wallpaper(0.0, 0.0), 100).unwrap();
        let [red, green, blue, alpha] = pixel(&backdrop, 0, 0);
        assert_eq!(alpha, 255);
        assert!(
            (99..=101).contains(&red) && red == green && green == blue,
            "{red}"
        );
    }

    #[test]
    fn big_images_shrink_to_fit_and_small_ones_are_not_enlarged() {
        let big = png(400, 200, [10, 10, 10, 255]);
        let backdrop = Backdrop::render(&big, &wallpaper(0.0, 0.0), 100).unwrap();
        assert_eq!((backdrop.width, backdrop.height), (100, 50));

        let small = png(10, 10, [10, 10, 10, 255]);
        let backdrop = Backdrop::render(&small, &wallpaper(0.0, 0.0), 100).unwrap();
        assert_eq!((backdrop.width, backdrop.height), (10, 10));

        // A zero limit is treated as the smallest usable one, not a panic.
        assert!(Backdrop::render(&big, &wallpaper(0.0, 0.0), 0).is_ok());
    }

    #[test]
    fn blur_softens_a_hard_edge() {
        let bytes = split_png(64);
        let sharp = Backdrop::render(&bytes, &wallpaper(0.0, 0.0), 64).unwrap();
        assert_eq!(pixel(&sharp, 31, 10)[0], 0);
        assert_eq!(pixel(&sharp, 32, 10)[0], 255);

        let soft = Backdrop::render(&bytes, &wallpaper(40.0, 0.0), 64).unwrap();
        let near_edge = pixel(&soft, soft.width / 2, 10)[0];
        assert!(
            (60..=195).contains(&near_edge),
            "the edge should be a grey, got {near_edge}"
        );
        // Still dark on the far left and light on the far right.
        assert!(pixel(&soft, 0, 10)[0] < pixel(&soft, soft.width - 1, 10)[0]);
    }

    #[test]
    fn a_strong_blur_works_on_a_smaller_copy() {
        let bytes = png(1000, 1000, [90, 90, 90, 255]);
        let backdrop = Backdrop::render(&bytes, &wallpaper(64.0, 0.0), 1000).unwrap();
        assert!(backdrop.width < 1000, "{}", backdrop.width);
        assert!(backdrop.width >= MIN_BLURRED_DIMENSION);
        assert_eq!(pixel(&backdrop, 5, 5), [90, 90, 90, 255]);
    }

    #[test]
    fn the_blur_radius_is_clamped() {
        let bytes = png(32, 32, [90, 90, 90, 255]);
        assert!(Backdrop::render(&bytes, &wallpaper(f32::MAX, 0.0), 32).is_ok());
        assert!(Backdrop::render(&bytes, &wallpaper(f32::NAN, f32::NAN), 32).is_ok());
    }

    #[test]
    fn what_is_not_an_image_is_refused() {
        assert_eq!(
            Backdrop::render(b"not an image", &wallpaper(0.0, 0.0), 100),
            Err(DecodeError::UnsupportedFormat)
        );
        let mut truncated = png(64, 64, [1, 2, 3, 255]);
        truncated.truncate(30);
        assert!(matches!(
            Backdrop::render(&truncated, &wallpaper(0.0, 0.0), 100),
            Err(DecodeError::Corrupt(_))
        ));
    }
}
