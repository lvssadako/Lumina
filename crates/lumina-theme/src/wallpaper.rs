//! Reading wallpaper images.
//!
//! A wallpaper is a file chosen by the user or shipped inside a third-party
//! theme, so it is **untrusted input**: image decoders have a long history of
//! bugs, and a tiny file can claim to be enormous (a "decompression bomb"). The
//! code here bounds everything before it costs anything:
//!
//! - the file is at most [`MAX_WALLPAPER_FILE_BYTES`], and the read itself is
//!   bounded, not only the size reported by the filesystem;
//! - only PNG, JPEG and WebP are accepted, decided from the file's own header
//!   and never from its name;
//! - the decoder refuses images wider or taller than
//!   [`MAX_WALLPAPER_DIMENSION`], and caps its memory, *before* allocating;
//! - the result is shrunk to a small sample, which is all palette extraction
//!   needs.

use std::{
    fs,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
};

use image::{ImageError, ImageFormat, Limits, error::LimitErrorKind};

use crate::{Color, ExtractError, LoadError};

/// Largest wallpaper file accepted, in bytes (32 MiB).
pub const MAX_WALLPAPER_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// Widest and tallest wallpaper accepted, in pixels. Enough for an 8K display.
pub const MAX_WALLPAPER_DIMENSION: u32 = 8192;

/// Memory the decoder may allocate for one image, in bytes. Just above what a
/// [`MAX_WALLPAPER_DIMENSION`] square RGBA image needs (256 MiB).
const MAX_DECODE_BYTES: u64 = 320 * 1024 * 1024;

/// Longest side, in pixels, of the sample handed to palette extraction.
pub const WALLPAPER_SAMPLE_SIZE: u32 = 128;

/// The image formats a wallpaper may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageKind {
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
    /// WebP.
    WebP,
}

impl ImageKind {
    /// The usual file extension, without the dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::WebP => "webp",
        }
    }

    fn format(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpeg => ImageFormat::Jpeg,
            Self::WebP => ImageFormat::WebP,
        }
    }
}

/// Why image bytes could not be turned into pixels.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The bytes are not a PNG, JPEG or WebP image.
    #[error("not a PNG, JPEG or WebP image")]
    UnsupportedFormat,

    /// The image is wider or taller than [`MAX_WALLPAPER_DIMENSION`], or would
    /// need more memory to decode than is allowed.
    #[error("image is too large (at most {MAX_WALLPAPER_DIMENSION} pixels on a side)")]
    TooLarge,

    /// The image is damaged or uses a feature the decoder does not support.
    #[error("cannot decode the image: {0}")]
    Corrupt(String),
}

/// Everything that can go wrong while reading a wallpaper file.
#[derive(Debug, thiserror::Error)]
pub enum WallpaperError {
    /// The wallpaper path could not be resolved to a file inside the theme
    /// folder.
    #[error(transparent)]
    Theme(#[from] LoadError),

    /// The file could not be read.
    #[error("cannot read `{}`: {source}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: io::Error,
    },

    /// The path is not a regular file.
    #[error("`{}` is not a regular file", .0.display())]
    NotAFile(PathBuf),

    /// The file is bigger than [`MAX_WALLPAPER_FILE_BYTES`].
    #[error("`{}` is larger than {MAX_WALLPAPER_FILE_BYTES} bytes", .0.display())]
    FileTooLarge(PathBuf),

    /// The file is not a usable image.
    #[error("wallpaper `{}`: {source}", path.display())]
    Image {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        #[source]
        source: DecodeError,
    },

    /// The image has nothing to extract a palette from.
    #[error(transparent)]
    Extract(#[from] ExtractError),
}

/// A decoded wallpaper: the original bytes, their format, and a small sample of
/// pixels for palette extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperImage {
    /// The file exactly as it was read. Keep these, rather than reading the
    /// file again, if you want to copy a wallpaper you have just checked.
    pub bytes: Vec<u8>,
    /// The format found in the header.
    pub kind: ImageKind,
    /// The image shrunk to fit [`WALLPAPER_SAMPLE_SIZE`], row by row. Images
    /// already smaller than that are not enlarged.
    pub pixels: Vec<Color>,
}

impl WallpaperImage {
    /// Reads and decodes the wallpaper at `path`.
    ///
    /// The path is used as given: when it comes from a theme, resolve it with
    /// [`LoadedTheme::wallpaper_file`](crate::LoadedTheme::wallpaper_file)
    /// first.
    ///
    /// # Errors
    ///
    /// Returns a [`WallpaperError`] if the file cannot be read, is not a
    /// regular file, is larger than [`MAX_WALLPAPER_FILE_BYTES`], or is not a
    /// usable PNG, JPEG or WebP image within the size limits.
    pub fn read(path: &Path) -> Result<Self, WallpaperError> {
        let io_error = |source| WallpaperError::Io {
            path: path.to_owned(),
            source,
        };
        let metadata = fs::metadata(path).map_err(io_error)?;
        if !metadata.is_file() {
            return Err(WallpaperError::NotAFile(path.to_owned()));
        }
        // The size above is only a hint: the file may grow before it is read,
        // so the read is bounded as well, by one byte more than allowed.
        let mut bytes = Vec::new();
        fs::File::open(path)
            .map_err(io_error)?
            .take(MAX_WALLPAPER_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_WALLPAPER_FILE_BYTES) {
            return Err(WallpaperError::FileTooLarge(path.to_owned()));
        }
        Self::from_bytes(bytes).map_err(|source| WallpaperError::Image {
            path: path.to_owned(),
            source,
        })
    }

    /// Decodes an image held in memory. It may be at most
    /// [`MAX_WALLPAPER_DIMENSION`] pixels on a side, and the pixels returned
    /// are a sample of at most [`WALLPAPER_SAMPLE_SIZE`]. The size of `bytes`
    /// itself is not checked here: that is the job of whoever read them.
    ///
    /// # Errors
    ///
    /// Returns a [`DecodeError`] if the bytes are not a PNG, JPEG or WebP image,
    /// are too large once decoded, or are damaged.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, DecodeError> {
        let (kind, decoded) = decode(&bytes)?;

        let sample = if decoded.width().max(decoded.height()) > WALLPAPER_SAMPLE_SIZE {
            decoded.thumbnail(WALLPAPER_SAMPLE_SIZE, WALLPAPER_SAMPLE_SIZE)
        } else {
            decoded
        };
        let pixels = sample
            .to_rgba8()
            .pixels()
            .map(|p| Color::rgba(p[0], p[1], p[2], p[3]))
            .collect();

        Ok(Self {
            bytes,
            kind,
            pixels,
        })
    }
}

/// Identifies the image from its header and decodes it within the limits above.
///
/// Every route from untrusted bytes to pixels goes through here, so the limits
/// cannot be forgotten by a caller.
pub(crate) fn decode(bytes: &[u8]) -> Result<(ImageKind, image::DynamicImage), DecodeError> {
    let kind = match image::guess_format(bytes) {
        Ok(ImageFormat::Png) => ImageKind::Png,
        Ok(ImageFormat::Jpeg) => ImageKind::Jpeg,
        Ok(ImageFormat::WebP) => ImageKind::WebP,
        _ => return Err(DecodeError::UnsupportedFormat),
    };

    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), kind.format());
    // `Limits` is non-exhaustive, so it cannot be built with a struct
    // literal outside its crate.
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_WALLPAPER_DIMENSION);
    limits.max_image_height = Some(MAX_WALLPAPER_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);

    let decoded = reader.decode().map_err(|e| match e {
        ImageError::Limits(limit)
            if matches!(
                limit.kind(),
                LimitErrorKind::DimensionError | LimitErrorKind::InsufficientMemory
            ) =>
        {
            DecodeError::TooLarge
        }
        other => DecodeError::Corrupt(other.to_string()),
    })?;
    Ok((kind, decoded))
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;
    use crate::test_util::{TempDir, png};

    /// A 16x16 solid orange JPEG (230, 120, 30), made once with an external
    /// tool: the decoder is built without a JPEG encoder, so the test cannot
    /// make its own.
    const ORANGE_JPEG: &[u8] = &[
        0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00,
        0x01, 0x00, 0x01, 0x00, 0x00, 0xff, 0xdb, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02, 0x03, 0x02,
        0x02, 0x03, 0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05, 0x05, 0x04, 0x04,
        0x05, 0x0a, 0x07, 0x07, 0x06, 0x08, 0x0c, 0x0a, 0x0c, 0x0c, 0x0b, 0x0a, 0x0b, 0x0b, 0x0d,
        0x0e, 0x12, 0x10, 0x0d, 0x0e, 0x11, 0x0e, 0x0b, 0x0b, 0x10, 0x16, 0x10, 0x11, 0x13, 0x14,
        0x15, 0x15, 0x15, 0x0c, 0x0f, 0x17, 0x18, 0x16, 0x14, 0x18, 0x12, 0x14, 0x15, 0x14, 0xff,
        0xdb, 0x00, 0x43, 0x01, 0x03, 0x04, 0x04, 0x05, 0x04, 0x05, 0x09, 0x05, 0x05, 0x09, 0x14,
        0x0d, 0x0b, 0x0d, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x10,
        0x00, 0x10, 0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0xff, 0xc4, 0x00,
        0x1f, 0x00, 0x00, 0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b,
        0xff, 0xc4, 0x00, 0xb5, 0x10, 0x00, 0x02, 0x01, 0x03, 0x03, 0x02, 0x04, 0x03, 0x05, 0x05,
        0x04, 0x04, 0x00, 0x00, 0x01, 0x7d, 0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21,
        0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08,
        0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a,
        0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37,
        0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56,
        0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75,
        0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93,
        0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9,
        0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6,
        0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
        0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7,
        0xf8, 0xf9, 0xfa, 0xff, 0xc4, 0x00, 0x1f, 0x01, 0x00, 0x03, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05,
        0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0xff, 0xc4, 0x00, 0xb5, 0x11, 0x00, 0x02, 0x01, 0x02,
        0x04, 0x04, 0x03, 0x04, 0x07, 0x05, 0x04, 0x04, 0x00, 0x01, 0x02, 0x77, 0x00, 0x01, 0x02,
        0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22,
        0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0, 0x15,
        0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
        0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47,
        0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66,
        0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84,
        0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a,
        0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7,
        0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4,
        0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea,
        0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xff, 0xda, 0x00, 0x0c, 0x03, 0x01,
        0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3f, 0x00, 0xea, 0x28, 0xa2, 0x8a, 0xfe, 0x54, 0x3f,
        0xa9, 0x4f, 0xff, 0xd9,
    ];

    fn close(a: Color, b: Color, tolerance: u8) -> bool {
        a.r.abs_diff(b.r) <= tolerance
            && a.g.abs_diff(b.g) <= tolerance
            && a.b.abs_diff(b.b) <= tolerance
    }

    #[test]
    fn decodes_a_png() {
        let image = WallpaperImage::from_bytes(png(10, 6, [10, 20, 30, 255])).unwrap();
        assert_eq!(image.kind, ImageKind::Png);
        assert_eq!(image.pixels.len(), 60);
        assert!(image.pixels.iter().all(|&p| p == Color::rgb(10, 20, 30)));
    }

    #[test]
    fn decodes_a_lossless_webp() {
        let mut out = Cursor::new(Vec::new());
        let raw = [40_u8, 90, 200, 255].repeat(8 * 8);
        image::codecs::webp::WebPEncoder::new_lossless(&mut out)
            .encode(&raw, 8, 8, image::ExtendedColorType::Rgba8)
            .unwrap();

        let image = WallpaperImage::from_bytes(out.into_inner()).unwrap();
        assert_eq!(image.kind, ImageKind::WebP);
        assert_eq!(image.pixels.len(), 64);
        assert!(image.pixels.iter().all(|&p| p == Color::rgb(40, 90, 200)));
    }

    #[test]
    fn decodes_a_jpeg() {
        let image = WallpaperImage::from_bytes(ORANGE_JPEG.to_vec()).unwrap();
        assert_eq!(image.kind, ImageKind::Jpeg);
        assert_eq!(image.pixels.len(), 256);
        // JPEG is lossy, so allow a few levels of error.
        assert!(
            image
                .pixels
                .iter()
                .all(|&p| close(p, Color::rgb(230, 120, 30), 6)),
            "{:?}",
            image.pixels[0]
        );
    }

    #[test]
    fn keeps_the_original_bytes() {
        let bytes = png(4, 4, [1, 2, 3, 255]);
        assert_eq!(
            WallpaperImage::from_bytes(bytes.clone()).unwrap().bytes,
            bytes
        );
    }

    #[test]
    fn keeps_transparency() {
        let image = WallpaperImage::from_bytes(png(4, 4, [255, 0, 0, 0])).unwrap();
        assert!(image.pixels.iter().all(|p| p.a == 0));
    }

    #[test]
    fn large_images_are_shrunk_to_a_sample_with_the_same_proportions() {
        let image = WallpaperImage::from_bytes(png(1000, 500, [200, 100, 50, 255])).unwrap();
        assert_eq!(image.pixels.len(), 128 * 64);
        assert!(
            image
                .pixels
                .iter()
                .all(|&p| close(p, Color::rgb(200, 100, 50), 1))
        );
    }

    #[test]
    fn small_images_are_not_enlarged() {
        let image = WallpaperImage::from_bytes(png(128, 100, [0, 0, 0, 255])).unwrap();
        assert_eq!(image.pixels.len(), 128 * 100);
    }

    #[test]
    fn rejects_images_beyond_the_dimension_limit_before_decoding_them() {
        // Tiny on disk (it compresses to almost nothing) yet one pixel too wide.
        let wide = png(MAX_WALLPAPER_DIMENSION + 1, 1, [0, 0, 0, 255]);
        assert!(wide.len() < 1000, "the fixture should be small");
        assert_eq!(WallpaperImage::from_bytes(wide), Err(DecodeError::TooLarge));

        let tall = png(1, MAX_WALLPAPER_DIMENSION + 1, [0, 0, 0, 255]);
        assert_eq!(WallpaperImage::from_bytes(tall), Err(DecodeError::TooLarge));
    }

    #[test]
    fn accepts_an_image_exactly_at_the_dimension_limit() {
        let image =
            WallpaperImage::from_bytes(png(MAX_WALLPAPER_DIMENSION, 1, [9, 9, 9, 255])).unwrap();
        assert_eq!(image.pixels.len(), 128);
    }

    #[test]
    fn rejects_anything_that_is_not_a_supported_image() {
        let cases: [(&str, &[u8]); 5] = [
            ("empty", b""),
            ("text", b"just some text, not an image"),
            ("gif", b"GIF89a\x01\x00\x01\x00\x00\x00\x00;"),
            ("svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>"),
            ("exe", b"MZ\x90\x00\x03\x00\x00\x00"),
        ];
        for (what, bytes) in cases {
            assert_eq!(
                WallpaperImage::from_bytes(bytes.to_vec()),
                Err(DecodeError::UnsupportedFormat),
                "{what}"
            );
        }
    }

    #[test]
    fn the_format_comes_from_the_header_not_from_a_name() {
        // Nothing here looks at a file name, but make the point explicit: PNG
        // bytes are a PNG whatever they are called.
        let image = WallpaperImage::from_bytes(png(2, 2, [0, 0, 0, 255])).unwrap();
        assert_eq!(image.kind.extension(), "png");
    }

    #[test]
    fn reports_a_damaged_image_instead_of_panicking() {
        let whole = png(64, 64, [10, 200, 30, 255]);
        // Cut inside the header and inside the pixel data. (Losing only the
        // closing `IEND` chunk leaves a complete image, which is fine.)
        for cut in [20, whole.len() / 4, whole.len() / 2] {
            let result = WallpaperImage::from_bytes(whole[..cut].to_vec());
            assert!(
                matches!(result, Err(DecodeError::Corrupt(_))),
                "cut at {cut}: {result:?}"
            );
        }
        let mut flipped = ORANGE_JPEG.to_vec();
        let middle = flipped.len() / 2;
        for byte in &mut flipped[middle..middle + 40] {
            *byte ^= 0xA5;
        }
        // Damaged entropy data may decode to garbage or fail; it must not panic.
        let _ = WallpaperImage::from_bytes(flipped);
    }

    #[test]
    fn reads_a_file() {
        let tmp = TempDir::new();
        let path = tmp.write("bg.png", png(8, 8, [5, 6, 7, 255]));
        let image = WallpaperImage::read(&path).unwrap();
        assert_eq!(image.pixels.len(), 64);
    }

    #[test]
    fn reports_missing_files_and_directories() {
        let tmp = TempDir::new();
        assert!(matches!(
            WallpaperImage::read(&tmp.path().join("missing.png")),
            Err(WallpaperError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound
        ));
        assert!(matches!(
            WallpaperImage::read(tmp.path()),
            Err(WallpaperError::NotAFile(_))
        ));
    }

    #[test]
    fn rejects_a_file_over_the_size_limit_without_decoding_it() {
        let tmp = TempDir::new();
        let path = tmp.path().join("huge.png");
        // A sparse file: reads as zeros, costs nothing to create.
        File::create(&path)
            .unwrap()
            .set_len(MAX_WALLPAPER_FILE_BYTES + 1)
            .unwrap();
        assert!(matches!(
            WallpaperImage::read(&path),
            Err(WallpaperError::FileTooLarge(_))
        ));
    }

    #[test]
    fn a_file_exactly_at_the_size_limit_is_read_then_judged_as_an_image() {
        let tmp = TempDir::new();
        let path = tmp.path().join("limit.bin");
        File::create(&path)
            .unwrap()
            .set_len(MAX_WALLPAPER_FILE_BYTES)
            .unwrap();
        assert!(matches!(
            WallpaperImage::read(&path),
            Err(WallpaperError::Image {
                source: DecodeError::UnsupportedFormat,
                ..
            })
        ));
    }

    #[test]
    fn errors_name_the_file() {
        let tmp = TempDir::new();
        let path = tmp.write("notes.png", "this is not a png");
        let message = WallpaperImage::read(&path).unwrap_err().to_string();
        assert!(message.contains("notes.png"), "{message}");
    }
}
