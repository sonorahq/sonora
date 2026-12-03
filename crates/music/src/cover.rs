//! Turns a picture the listener picked into a playlist cover a provider accepts, and picks the
//! size a cover server is asked for when a cover is drawn small.

use std::fmt;
use std::io::{Cursor, Read as _};
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageReader};

/// The largest picture Sonora reads before cropping, so a huge photo fails quickly instead of
/// holding hundreds of megabytes while it decodes.
const MAX_SOURCE: u64 = 40 * 1024 * 1024;
/// How many bytes of a file are enough to tell what kind of picture it is.
const SNIFF: u64 = 64;
/// The JPEG qualities tried in turn until the cover fits a provider's byte limit.
const QUALITIES: [u8; 6] = [90, 82, 74, 66, 58, 50];
/// The sides a cover server that scales to any size is asked for. Each is at most half again the
/// one before, so a thumbnail is never fetched more than half again as large as it is decoded,
/// and the server and the disk cache keep a handful of copies of each cover rather than one per
/// size it was ever drawn at.
const THUMBNAIL_SIDES: [u32; 10] = [64, 128, 192, 256, 384, 512, 768, 1024, 1536, 2048];

/// Why a file cannot become a cover. It travels in the `anyhow` chain, so a caller can tell
/// the listener's file apart from a provider that refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusable {
    /// The file could not be opened or read.
    Unopenable,
    /// The file is larger than Sonora reads.
    TooLarge,
    /// The file is not a JPEG, PNG or WebP picture, or one too damaged to decode.
    NotAPicture,
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unopenable => "the file cannot be read",
            Self::TooLarge => "the picture is too large",
            Self::NotAPicture => "the file is not a picture Sonora can read",
        })
    }
}

impl std::error::Error for Unusable {}

/// The [`Unusable`] somewhere in `error`'s chain, if the error is about the file.
pub fn unusable(error: &anyhow::Error) -> Option<Unusable> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref().copied())
}

/// Checks a file by its size and first bytes, without decoding it, so a wrong pick is
/// refused at once.
pub fn check_file(path: &Path) -> Result<(), Unusable> {
    let size = std::fs::metadata(path)
        .map_err(|_| Unusable::Unopenable)?
        .len();
    if size > MAX_SOURCE {
        return Err(Unusable::TooLarge);
    }
    let mut head = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(SNIFF).read_to_end(&mut head))
        .map_err(|_| Unusable::Unopenable)?;
    check(&head)
}

/// Whether `bytes` start like a picture [`square_jpeg`] can decode.
fn check(bytes: &[u8]) -> Result<(), Unusable> {
    let format = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.format());
    match format {
        Some(format) if format.reading_enabled() => Ok(()),
        _ => Err(Unusable::NotAPicture),
    }
}

/// What a provider takes as a playlist cover: a square JPEG at most `side` pixels wide and at
/// most `bytes` long.
#[derive(Clone, Copy, Debug)]
pub struct CoverLimits {
    pub side: u32,
    pub bytes: usize,
}

/// Crops `source` to its centre square, scales it down to `limits.side` and encodes it as a
/// baseline JPEG small enough for `limits.bytes`. A picture smaller than the side keeps its
/// own size. Fails with [`Unusable`] when the bytes are not a picture Sonora can decode, and
/// otherwise when no quality fits.
pub fn square_jpeg(source: &[u8], limits: CoverLimits) -> Result<Vec<u8>> {
    if source.len() as u64 > MAX_SOURCE {
        return Err(Unusable::TooLarge.into());
    }
    check(source)?;
    let decoded = ImageReader::new(Cursor::new(source))
        .with_guessed_format()
        .map_err(|_| Unusable::NotAPicture)?
        .decode()
        .map_err(|_| Unusable::NotAPicture)?;
    let square = squared(decoded, limits.side);

    for quality in QUALITIES {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&square)
            .context("cannot encode the cover")?;
        if out.len() <= limits.bytes {
            return Ok(out);
        }
    }
    bail!("the cover does not fit in {} bytes", limits.bytes)
}

/// The side to ask a cover server for so a cover decoded at `edge` pixels stays sharp: the
/// smallest of the thumbnail sides at or above `edge`. `None` when that is no smaller than the
/// `current` side the url already asks for, since a thumbnail is only ever a smaller copy.
pub fn thumbnail_side(edge: u32, current: u32) -> Option<u32> {
    THUMBNAIL_SIDES
        .into_iter()
        .find(|side| *side >= edge)
        .filter(|side| *side < current)
}

/// [`thumbnail_side`] for a server that fits the picture inside the square it is asked for
/// rather than filling it, so a picture up to 3:2 still covers `edge` on its shorter side.
pub fn fitted_thumbnail_side(edge: u32, current: u32) -> Option<u32> {
    thumbnail_side(edge.saturating_add(edge / 2), current)
}

fn squared(image: DynamicImage, side: u32) -> DynamicImage {
    let edge = image.width().min(image.height());
    let left = (image.width() - edge) / 2;
    let top = (image.height() - edge) / 2;
    let cropped = image.crop_imm(left, top, edge, edge);
    let rgb = DynamicImage::ImageRgb8(cropped.to_rgb8());
    match edge > side {
        true => rgb.resize_exact(side, side, FilterType::Lanczos3),
        false => rgb,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thumbnail_is_the_smallest_side_that_covers_the_edge() {
        assert_eq!(thumbnail_side(64, 600), Some(64));
        assert_eq!(thumbnail_side(128, 600), Some(128));
        assert_eq!(thumbnail_side(320, 1200), Some(384));
        assert_eq!(thumbnail_side(1152, 1200), None);
        assert_eq!(thumbnail_side(4096, 10_000), None);
    }

    #[test]
    fn a_thumbnail_never_grows_the_cover() {
        assert_eq!(thumbnail_side(320, 300), None);
        assert_eq!(thumbnail_side(256, 256), None);
    }

    #[test]
    fn a_fitted_thumbnail_leaves_room_for_a_wide_picture() {
        assert_eq!(fitted_thumbnail_side(64, 300), Some(128));
        assert_eq!(fitted_thumbnail_side(128, 300), Some(192));
        assert_eq!(fitted_thumbnail_side(192, 300), None);
        assert_eq!(fitted_thumbnail_side(640, 1200), Some(1024));
    }
}
