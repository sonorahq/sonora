use anyhow::{Context as _, Result};
use image::RgbaImage;

use super::MUSIC_NOTE;

/// Windows may request more than the 36 pixels used by the Retina tray icon.
const SOURCES: &[(u32, &[u8])] = &[
    (18, MUSIC_NOTE[0]),
    (36, MUSIC_NOTE[1]),
    (48, artwork!("tray/music-note-48.png")),
    (64, artwork!("tray/music-note-64.png")),
    (96, artwork!("tray/music-note-96.png")),
];

/// Chooses the smallest artwork that covers both dimensions, or the largest available.
fn source(width: u32, height: u32) -> &'static [u8] {
    SOURCES
        .iter()
        .find(|(size, _)| *size >= width.max(height))
        .unwrap_or(&SOURCES[SOURCES.len() - 1])
        .1
}

/// Renders the note at the Windows tray's requested pixel dimensions.
pub(super) fn render(width: u32, height: u32) -> Result<RgbaImage> {
    Ok(image::load_from_memory(source(width, height))
        .context("cannot decode the music note tray icon")?
        .resize_exact(width, height, image::imageops::FilterType::Lanczos3)
        .into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_uses_sufficient_artwork_at_high_dpi() {
        for (width, height, expected) in [
            (16, 16, 18),
            (18, 18, 18),
            (20, 20, 36),
            (36, 36, 36),
            (37, 36, 48),
            (48, 48, 48),
            (48, 64, 64),
            (64, 64, 64),
            (80, 80, 96),
            (96, 96, 96),
            (112, 112, 96),
        ] {
            let artwork = image::load_from_memory(source(width, height)).unwrap();
            assert_eq!((artwork.width(), artwork.height()), (expected, expected));
            let rendered = render(width, height).unwrap();
            assert_eq!(rendered.dimensions(), (width, height));
            assert_eq!(rendered.get_pixel(0, 0).0[3], 0);
            if width == expected && height == expected {
                assert_eq!(rendered, artwork.into_rgba8());
            }
        }
    }
}
