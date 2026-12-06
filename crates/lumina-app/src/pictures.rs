//! The pictures the window shows: avatars and server icons.
//!
//! Which ones are wanted is worked out from what is on screen; each is fetched
//! once, on a thread of its own, from Discord's content network (addresses are
//! [`ImageUrl`]s, so nothing else can be asked for), decoded **within limits**
//! and shrunk, and then kept in a cache that is bounded in number and in bytes.
//! A picture that could not be had is remembered as such, so that a bad one is
//! not asked for over and over. Nothing here runs unless the user left pictures
//! on in Settings and is signed in: the made-up preview has none.

use std::collections::HashMap;
use std::fmt;
use std::io::Cursor;
use std::sync::OnceLock;

use iced::widget::image::Handle;
use image::{ImageError, ImageFormat, Limits, error::LimitErrorKind};
use lumina_discord::cdn::ImageUrl;
use lumina_net::{PictureClient, PictureError};

/// Pictures asked for at the same time.
pub(crate) const MAX_IN_FLIGHT: usize = 6;

/// Pictures kept, ready or failed.
pub(crate) const MAX_ENTRIES: usize = 400;

/// Bytes of pixels kept in all.
pub(crate) const MAX_BYTES: usize = 48 * 1024 * 1024;

/// The widest or tallest picture that is decoded at all.
const MAX_SOURCE_EDGE: u32 = 4096;

/// How much memory decoding one picture may take.
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;

/// A picture decoded and shrunk, as pixels: what a thread hands back.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Decoded {
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Four bytes a pixel, red, green, blue and alpha.
    pub(crate) rgba: Vec<u8>,
}

impl fmt::Debug for Decoded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not the pixels: a message carries one around.
        write!(f, "Decoded({}x{})", self.width, self.height)
    }
}

/// How a picture is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    /// As it is, only made smaller if it is large.
    Whole,
    /// Its middle as a circle, with the outside clear: the shape of an avatar or
    /// a server icon. It is done on the pixels, so it looks the same whatever
    /// the renderer is.
    Round,
}

/// Decodes `bytes`, a PNG, JPEG, WebP or GIF picture (the first picture of a
/// GIF), within limits, and shrinks it
/// so that neither side is longer than `longest_edge`; cut to `shape`.
///
/// # Errors
///
/// In words, if it is another format, is damaged or is too large.
pub(crate) fn decode(bytes: &[u8], longest_edge: u32, shape: Shape) -> Result<Decoded, String> {
    let Ok(format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif)) =
        image::guess_format(bytes)
    else {
        return Err("it is not a PNG, JPEG, WebP or GIF picture".to_owned());
    };
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    // `Limits` is non-exhaustive, so it cannot be built with a struct literal.
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_EDGE);
    limits.max_image_height = Some(MAX_SOURCE_EDGE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let picture = reader.decode().map_err(|error| match error {
        ImageError::Limits(limit)
            if matches!(
                limit.kind(),
                LimitErrorKind::DimensionError | LimitErrorKind::InsufficientMemory
            ) =>
        {
            "it is too large".to_owned()
        }
        other => format!("it is damaged: {other}"),
    })?;
    // A round picture is cut to the square in its middle first.
    let picture = if shape == Shape::Round && picture.width() != picture.height() {
        let side = picture.width().min(picture.height());
        picture.crop_imm(
            (picture.width() - side) / 2,
            (picture.height() - side) / 2,
            side,
            side,
        )
    } else {
        picture
    };
    let picture = if picture.width() > longest_edge || picture.height() > longest_edge {
        picture.thumbnail(longest_edge, longest_edge)
    } else {
        picture
    };
    let rgba = picture.to_rgba8();
    let decoded = Decoded {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    };
    Ok(match shape {
        Shape::Whole => decoded,
        Shape::Round => rounded(decoded),
    })
}

/// Makes the picture a circle: what is outside the circle that touches its
/// sides is clear, with a soft edge one pixel wide.
pub(crate) fn rounded(mut picture: Decoded) -> Decoded {
    let (width, height) = (picture.width, picture.height);
    // Pixel centres are at half units; the circle is in the middle.
    let (centre_x, centre_y) = (f64::from(width) / 2.0, f64::from(height) / 2.0);
    let radius = f64::from(width.min(height)) / 2.0;
    for y in 0..height {
        for x in 0..width {
            let dx = f64::from(x) + 0.5 - centre_x;
            let dy = f64::from(y) + 0.5 - centre_y;
            let inside = (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
            let at = (usize::try_from(y).unwrap_or(0) * usize::try_from(width).unwrap_or(0)
                + usize::try_from(x).unwrap_or(0))
                * 4
                + 3;
            if let Some(alpha) = picture.rgba.get_mut(at) {
                // The cast keeps a value between 0 and 255.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *alpha = (f64::from(*alpha) * inside).round() as u8;
                }
            }
        }
    }
    picture
}

/// Fetches and decodes one picture. This blocks: it runs on a thread of its own.
pub(crate) fn fetch(
    client: &PictureClient,
    url: &ImageUrl,
    longest_edge: u32,
    shape: Shape,
) -> Result<Decoded, String> {
    let bytes = client.fetch(url).map_err(|error| match error {
        PictureError::Network(_) => "the network failed".to_owned(),
        PictureError::TooLarge => "it is too large".to_owned(),
        PictureError::Status(code) => format!("the server answered {code}"),
        PictureError::NotAPicture => "it is not a picture".to_owned(),
    })?;
    decode(&bytes, longest_edge, shape)
}

/// How big avatars and icons are made: twice what is drawn, so that they are
/// sharp on a dense screen.
pub(crate) const SMALL_EDGE: u32 = 128;

/// How big pictures attached to messages are made: a little more than the
/// 320 they are drawn at.
pub(crate) const LARGE_EDGE: u32 = 480;

/// How a picture is made, by what it is: avatars and server icons are small and
/// round, anything else (an attached image) is only kept to a size.
pub(crate) fn made_like(url: &ImageUrl) -> (u32, Shape) {
    let path = url.path();
    if path.starts_with("/avatars/") || path.starts_with("/icons/") {
        (SMALL_EDGE, Shape::Round)
    } else {
        (LARGE_EDGE, Shape::Whole)
    }
}

/// Fetches one picture from Discord's content network and decodes it. This is
/// what the window uses; a test puts its own in its place.
pub(crate) fn fetch_from_discord(url: &ImageUrl) -> Result<Decoded, String> {
    static CLIENT: OnceLock<PictureClient> = OnceLock::new();
    let (edge, shape) = made_like(url);
    fetch(CLIENT.get_or_init(PictureClient::new), url, edge, shape)
}

/// A picture that came, ready to draw.
#[derive(Debug, Clone)]
pub(crate) struct Picture {
    pub(crate) handle: Handle,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// What its pixels weigh.
    bytes: usize,
}

/// What is known of one picture.
#[derive(Debug, Clone)]
enum Entry {
    /// It was asked for and has not come yet.
    Loading,
    /// It is here.
    Ready(Picture),
    /// It could not be had.
    Failed,
}

#[derive(Debug, Clone)]
struct Slot {
    entry: Entry,
    /// When it was last wanted, as the number of the round.
    used: u64,
}

/// The pictures that were asked for, and the ones that came.
#[derive(Debug, Default)]
pub(crate) struct Pictures {
    slots: HashMap<ImageUrl, Slot>,
    round: u64,
    in_flight: usize,
    bytes: usize,
}

impl Pictures {
    /// The picture at `url`, if it has come.
    pub(crate) fn get(&self, url: &ImageUrl) -> Option<&Picture> {
        match &self.slots.get(url)?.entry {
            Entry::Ready(picture) => Some(picture),
            Entry::Loading | Entry::Failed => None,
        }
    }

    /// Notes that `urls` are what is on screen now, and says which of them are
    /// to be asked for: those not known yet, as many as there is room for at the
    /// same time. The others come on a later round, when one has arrived.
    pub(crate) fn wanted(&mut self, urls: impl IntoIterator<Item = ImageUrl>) -> Vec<ImageUrl> {
        self.round += 1;
        let mut asked = Vec::new();
        for url in urls {
            if let Some(slot) = self.slots.get_mut(&url) {
                slot.used = self.round;
            } else if self.in_flight < MAX_IN_FLIGHT {
                self.in_flight += 1;
                self.slots.insert(
                    url.clone(),
                    Slot {
                        entry: Entry::Loading,
                        used: self.round,
                    },
                );
                asked.push(url);
            }
        }
        self.evict();
        asked
    }

    /// A picture asked for came, or why it did not.
    pub(crate) fn arrived(&mut self, url: &ImageUrl, result: Result<Decoded, String>) {
        let Some(slot) = self.slots.get_mut(url) else {
            // Forgotten while it was on its way: it is not wanted any more, and
            // `clear` already stopped counting it.
            return;
        };
        if matches!(slot.entry, Entry::Loading) {
            self.in_flight = self.in_flight.saturating_sub(1);
        }
        slot.entry = match result {
            Ok(picture) => {
                let bytes = picture.rgba.len();
                self.bytes += bytes;
                Entry::Ready(Picture {
                    handle: Handle::from_rgba(picture.width, picture.height, picture.rgba),
                    width: picture.width,
                    height: picture.height,
                    bytes,
                })
            }
            Err(words) => {
                tracing::debug!(picture = ?url, %words, "a picture could not be had");
                Entry::Failed
            }
        };
        self.evict();
    }

    /// Forgets everything, as when the account changes.
    pub(crate) fn clear(&mut self) {
        // What is still on its way will find nothing to land in.
        self.slots.clear();
        self.bytes = 0;
        self.in_flight = 0;
    }

    /// Drops the pictures wanted longest ago while there are too many or they
    /// weigh too much. What is on its way stays.
    fn evict(&mut self) {
        while self.slots.len() > MAX_ENTRIES || self.bytes > MAX_BYTES {
            let oldest = self
                .slots
                .iter()
                .filter(|(_, slot)| !matches!(slot.entry, Entry::Loading))
                .min_by_key(|(_, slot)| slot.used)
                .map(|(url, _)| url.clone());
            let Some(oldest) = oldest else {
                return;
            };
            if let Some(Slot {
                entry: Entry::Ready(picture),
                ..
            }) = self.slots.remove(&oldest)
            {
                self.bytes = self.bytes.saturating_sub(picture.bytes);
            }
        }
    }

    /// Whether the picture was asked for and has not come.
    #[cfg(test)]
    pub(crate) fn is_loading(&self, url: &ImageUrl) -> bool {
        self.slots
            .get(url)
            .is_some_and(|slot| matches!(slot.entry, Entry::Loading))
    }

    /// How many are known, whatever became of them.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(number: usize) -> ImageUrl {
        ImageUrl::parse(&format!(
            "https://cdn.discordapp.com/avatars/1/{number:04x}.png?size=128"
        ))
        .unwrap()
    }

    fn picture(width: u32, height: u32) -> Decoded {
        Decoded {
            width,
            height,
            rgba: vec![255; usize::try_from(width * height * 4).unwrap()],
        }
    }

    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([10, 200, 30, 255]));
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn a_picture_is_decoded_to_pixels() {
        let decoded = decode(&encoded(20, 10, ImageFormat::Png), 128, Shape::Whole).unwrap();
        assert_eq!((decoded.width, decoded.height), (20, 10));
        assert_eq!(decoded.rgba.len(), 20 * 10 * 4);
        assert_eq!(&decoded.rgba[..4], &[10, 200, 30, 255]);
        let decoded = decode(&encoded(8, 8, ImageFormat::Jpeg), 128, Shape::Whole).unwrap();
        assert_eq!((decoded.width, decoded.height), (8, 8));
    }

    #[test]
    fn a_large_picture_is_shrunk_and_keeps_its_shape() {
        let decoded = decode(&encoded(400, 200, ImageFormat::Png), 100, Shape::Whole).unwrap();
        assert_eq!((decoded.width, decoded.height), (100, 50));
        assert_eq!(decoded.rgba.len(), 100 * 50 * 4);
    }

    #[test]
    fn what_cannot_be_trusted_is_refused() {
        for bytes in [
            Vec::new(),
            b"not a picture at all".to_vec(),
            b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec(),
            b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
        ] {
            assert!(decode(&bytes, 128, Shape::Whole).is_err());
        }
        // The right start and nothing more.
        let mut cut = encoded(20, 20, ImageFormat::Png);
        cut.truncate(40);
        assert!(
            decode(&cut, 128, Shape::Whole)
                .unwrap_err()
                .contains("damaged")
        );
        // Wider than anything that is decoded.
        let wide = encoded(MAX_SOURCE_EDGE + 1, 1, ImageFormat::Png);
        assert_eq!(
            decode(&wide, 128, Shape::Whole).unwrap_err(),
            "it is too large"
        );
    }

    #[test]
    fn a_round_picture_is_the_circle_in_its_middle() {
        // 40 wide and 20 tall: the middle square is 20 by 20.
        let decoded = decode(&encoded(40, 20, ImageFormat::Png), 128, Shape::Round).unwrap();
        assert_eq!((decoded.width, decoded.height), (20, 20));
        let alpha = |x: usize, y: usize| decoded.rgba[(y * 20 + x) * 4 + 3];
        assert_eq!(alpha(0, 0), 0, "the corners are clear");
        assert_eq!(alpha(19, 0), 0);
        assert_eq!(alpha(0, 19), 0);
        assert_eq!(alpha(19, 19), 0);
        assert_eq!(alpha(10, 10), 255, "the middle is solid");
        assert_eq!(alpha(10, 1), 255);
        // The colour is untouched.
        assert_eq!(&decoded.rgba[(10 * 20 + 10) * 4..][..3], &[10, 200, 30]);
        // Somewhere along the edge it is part way.
        assert!((0..20).any(|x| (1..254).contains(&alpha(x, 1))));
        // Shrinking comes first, so the circle is made at the size it is drawn.
        let small = decode(&encoded(300, 300, ImageFormat::Png), 50, Shape::Round).unwrap();
        assert_eq!((small.width, small.height), (50, 50));
        assert_eq!(small.rgba[3], 0);
    }

    #[test]
    fn avatars_and_icons_are_made_small_and_round_and_attachments_are_not() {
        let made = |address: &str| made_like(&ImageUrl::parse(address).unwrap());
        assert_eq!(
            made("https://cdn.discordapp.com/avatars/1/ab.png?size=128"),
            (SMALL_EDGE, Shape::Round)
        );
        assert_eq!(
            made("https://cdn.discordapp.com/icons/1/ab.png?size=128"),
            (SMALL_EDGE, Shape::Round)
        );
        assert_eq!(
            made("https://cdn.discordapp.com/attachments/1/2/cat.png?ex=1"),
            (LARGE_EDGE, Shape::Whole)
        );
        // A file called after a folder of avatars is still an attachment.
        assert_eq!(
            made("https://cdn.discordapp.com/attachments/1/2/avatars.png"),
            (LARGE_EDGE, Shape::Whole)
        );
        assert_eq!(
            made("https://media.discordapp.net/attachments/1/avatars/x.png"),
            (LARGE_EDGE, Shape::Whole)
        );
    }

    #[test]
    fn a_picture_is_asked_for_once_and_a_few_at_a_time() {
        let mut pictures = Pictures::default();
        let first = pictures.wanted((0..10).map(url));
        assert_eq!(first.len(), MAX_IN_FLIGHT);
        // Asking again asks for nothing already under way.
        let again = pictures.wanted((0..MAX_IN_FLIGHT).map(url));
        assert_eq!(again, []);
        // When one arrives there is room for the next.
        pictures.arrived(&first[0], Ok(picture(4, 4)));
        assert!(pictures.get(&first[0]).is_some());
        let next = pictures.wanted((0..10).map(url));
        assert_eq!(next, [url(MAX_IN_FLIGHT)]);
        assert!(pictures.get(&url(9)).is_none());
    }

    #[test]
    fn a_picture_that_failed_is_not_asked_for_again() {
        let mut pictures = Pictures::default();
        let asked = pictures.wanted([url(1)]);
        pictures.arrived(&asked[0], Err("the network failed".to_owned()));
        assert!(pictures.get(&url(1)).is_none());
        assert_eq!(pictures.wanted([url(1)]), []);
        assert_eq!(pictures.in_flight, 0);
    }

    #[test]
    fn the_least_recently_wanted_go_first_when_there_are_too_many() {
        let mut pictures = Pictures::default();
        for round in 0..(MAX_ENTRIES + 50) {
            for asked in pictures.wanted([url(round)]) {
                pictures.arrived(&asked, Ok(picture(1, 1)));
            }
            // This one is always on screen.
            let _ = pictures.wanted([url(0), url(round)]);
        }
        assert!(pictures.len() <= MAX_ENTRIES);
        assert!(pictures.get(&url(0)).is_some(), "kept because it is wanted");
        assert!(pictures.get(&url(1)).is_none(), "forgotten");
        assert!(pictures.get(&url(MAX_ENTRIES + 49)).is_some());
    }

    #[test]
    fn the_pictures_kept_are_limited_in_bytes_too() {
        let mut pictures = Pictures::default();
        // About 1 MiB each.
        for number in 0..(MAX_BYTES / (512 * 512 * 4) + 20) {
            for asked in pictures.wanted([url(number)]) {
                pictures.arrived(&asked, Ok(picture(512, 512)));
            }
        }
        assert!(pictures.bytes <= MAX_BYTES, "{}", pictures.bytes);
        assert!(pictures.get(&url(0)).is_none());
    }

    #[test]
    fn a_picture_that_lands_after_the_cache_was_cleared_is_dropped() {
        let mut pictures = Pictures::default();
        let asked = pictures.wanted([url(1), url(2)]);
        pictures.clear();
        assert_eq!(pictures.len(), 0);
        pictures.arrived(&asked[0], Ok(picture(2, 2)));
        assert!(pictures.get(&asked[0]).is_none());
        assert_eq!(pictures.bytes, 0);
        assert_eq!(pictures.in_flight, 0);
        // And what is asked for next is not held back by the dead ones.
        assert_eq!(
            pictures.wanted((0..MAX_IN_FLIGHT).map(url)).len(),
            MAX_IN_FLIGHT
        );
    }
}
