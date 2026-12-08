use std::borrow::Cow;
use std::io::{self, Cursor, Write as _};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use cosmic_text::{
    Attrs, Buffer, Color, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics, Shaping,
    SwashCache, Weight, Wrap, fontdb,
};
use gpui::{Hsla, Image, ImageFormat, RenderImage, Rgba as GpuiRgba};
use image::{ImageError, Pixel as _, Rgba, RgbaImage, imageops};
use state::LyricCardFormat;
use ui::{CoverPalette, Theme, contrast, mix};

const EDGE: u32 = 1080;
const INSET: u32 = 72;
const COVER: u32 = 156;
const WIDTH: u32 = EDGE - 2 * INSET;
const METADATA_X: u32 = INSET + COVER + 32;
const LYRICS_TOP: u32 = 290;
const LYRICS_BOTTOM: u32 = 924;
const RULE_Y: u32 = 946;
const FOOTER_Y: u32 = 970;
const COVER_LINE_PAD: u32 = 18;
const COVER_LINE_GAP: f32 = 0.10;
const COVER_LYRICS_TOP: u32 = 80;
const COVER_LYRICS_BOTTOM: u32 = 788;
const COVER_FOOTER_TOP: u32 = 836;
const VERSE_SIZES: [f32; 8] = [66., 60., 54., 48., 42., 36., 30., 24.];
pub(crate) const LINE_LIMIT: usize = 4;

pub(crate) type Cover = (Arc<RenderImage>, CoverPalette);
type ClipboardError = Box<dyn std::error::Error + Send + Sync>;

/// Why an excerpt could not be turned into a square PNG.
#[derive(Debug)]
pub(crate) enum Error {
    TooLong,
    Encode(ImageError),
}

/// How many pixels the artwork needs to fill on the exported card.
pub(crate) fn cover_edge(format: LyricCardFormat) -> u32 {
    match format {
        LyricCardFormat::Classic => COVER,
        LyricCardFormat::Cover => EDGE,
    }
}

/// Renders the card at its export resolution regardless of the window, zoom or display.
pub(crate) fn render(
    title: &str,
    artist: &str,
    lyrics: &str,
    signature: &str,
    cover: Option<Cover>,
    format: LyricCardFormat,
    lyric_background: Hsla,
) -> Result<Image, Error> {
    let canvas = raster(
        title,
        artist,
        lyrics,
        signature,
        cover,
        format,
        lyric_background,
    )?;
    let mut png = Vec::new();
    canvas
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(Error::Encode)?;
    Ok(Image::from_bytes(ImageFormat::Png, png))
}

/// Shows the export's exact layout at half resolution, without encoding and decoding a PNG.
pub(crate) fn preview(
    title: &str,
    artist: &str,
    lyrics: &str,
    signature: &str,
    cover: Option<Cover>,
    format: LyricCardFormat,
    lyric_background: Hsla,
) -> Result<Arc<RenderImage>, Error> {
    let canvas = raster(
        title,
        artist,
        lyrics,
        signature,
        cover,
        format,
        lyric_background,
    )?;
    let mut thumbnail =
        imageops::resize(&canvas, EDGE / 2, EDGE / 2, imageops::FilterType::Triangle);
    for pixel in thumbnail.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new([image::Frame::new(thumbnail)])))
}

fn raster(
    title: &str,
    artist: &str,
    lyrics: &str,
    signature: &str,
    cover: Option<Cover>,
    format: LyricCardFormat,
    lyric_background: Hsla,
) -> Result<RgbaImage, Error> {
    let mut fonts = fonts().lock().unwrap_or_else(|error| error.into_inner());
    let mut glyphs = SwashCache::new();
    let theme = Theme::dark();
    let (top, bottom, foreground) = match format {
        LyricCardFormat::Classic => (LYRICS_TOP, LYRICS_BOTTOM, theme.foreground),
        LyricCardFormat::Cover => (
            COVER_LYRICS_TOP,
            COVER_LYRICS_BOTTOM,
            verse_foreground(lyric_background, &theme),
        ),
    };
    let (verse, height) = fit_lyrics(&mut fonts, lyrics, bottom - top).ok_or(Error::TooLong)?;
    let mut accent = cover
        .as_ref()
        .and_then(|(_, palette)| palette.primary)
        .unwrap_or(theme.status_info);
    accent.l = 0.72;
    let tint = mix(theme.background, accent, 0.20);
    let mut canvas = RgbaImage::new(EDGE, EDGE);
    for (row, pixels) in canvas.rows_mut().enumerate() {
        let color = rgba(mix(tint, theme.background, row as f32 / EDGE as f32));
        pixels.for_each(|pixel| *pixel = color);
    }

    let cover = cover.and_then(|(frame, _)| cover_pixels(&frame, cover_edge(format)));
    let (metadata_x, title_y, artist_y) = match (format, cover) {
        (LyricCardFormat::Classic, Some(cover)) => {
            imageops::overlay(&mut canvas, &cover, INSET.into(), INSET.into());
            (METADATA_X, INSET + 28, INSET + 84)
        }
        (LyricCardFormat::Classic, None) => {
            let placeholder = RgbaImage::from_pixel(COVER, COVER, rgba(theme.muted));
            imageops::replace(&mut canvas, &placeholder, INSET.into(), INSET.into());
            let note = layout(&mut fonts, "♪", 66., COVER, Weight::NORMAL, true);
            paint(
                &mut canvas,
                &mut fonts,
                &mut glyphs,
                note,
                (INSET + 52, INSET + 38),
                accent,
            );
            (METADATA_X, INSET + 28, INSET + 84)
        }
        (LyricCardFormat::Cover, cover) => {
            if let Some(cover) = cover {
                imageops::overlay(&mut canvas, &cover, 0, 0);
            }
            shade_footer(&mut canvas, theme.background);
            (INSET, COVER_FOOTER_TOP + 12, COVER_FOOTER_TOP + 62)
        }
    };

    let metadata_width = EDGE - metadata_x - INSET;
    for (text, size, weight, y, color) in [
        (title, 42., Weight::BOLD, title_y, theme.foreground),
        (
            artist,
            30.,
            Weight::NORMAL,
            artist_y,
            theme.muted_foreground,
        ),
    ] {
        let shaped = layout(&mut fonts, text, size, metadata_width, weight, true);
        paint(
            &mut canvas,
            &mut fonts,
            &mut glyphs,
            shaped,
            (metadata_x, y),
            color,
        );
    }

    let height = height.ceil() as u32;
    let y = top + (bottom - top - height) / 2;
    if format == LyricCardFormat::Cover {
        highlight_lines(&mut canvas, &verse, y, lyric_background);
    }
    paint(
        &mut canvas,
        &mut fonts,
        &mut glyphs,
        verse,
        (INSET, y),
        foreground,
    );
    fill(
        &mut canvas,
        (INSET, RULE_Y, WIDTH, 1),
        mix(theme.background, theme.foreground, 0.20),
    );
    let mark = layout(&mut fonts, signature, 26., WIDTH, Weight::BOLD, true);
    paint(
        &mut canvas,
        &mut fonts,
        &mut glyphs,
        mark,
        (INSET, FOOTER_Y),
        accent,
    );

    Ok(canvas)
}

/// Publishes pixels in the OS clipboard's image format. X11 needs a live owner after copy.
pub(crate) fn copy(png: &Image) -> Result<(), ClipboardError> {
    static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
    let mut clipboard = CLIPBOARD.lock().unwrap_or_else(|error| error.into_inner());
    let clipboard = match &mut *clipboard {
        Some(clipboard) => clipboard,
        None => clipboard.insert(arboard::Clipboard::new()?),
    };
    let pixels =
        image::load_from_memory_with_format(&png.bytes, image::ImageFormat::Png)?.into_rgba8();
    let data = arboard::ImageData {
        width: pixels.width() as usize,
        height: pixels.height() as usize,
        bytes: Cow::Owned(pixels.into_raw()),
    };
    clipboard.set_image(data)?;
    Ok(())
}

/// Stages beside the destination so a failed write cannot damage an existing image.
pub(crate) fn save(png: &Image, path: &Path) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(&png.bytes)?;
    temporary.persist(path).map_err(io::Error::from)?;
    Ok(())
}

/// Loads the bundled faces once and leaves system faces available for other writing systems.
fn fonts() -> &'static Mutex<FontSystem> {
    static FONTS: OnceLock<Mutex<FontSystem>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let bundled: &[&[u8]] = &[
            include_bytes!("../../../../assets/fonts/Inter-Regular.ttf"),
            include_bytes!("../../../../assets/fonts/Inter-Bold.ttf"),
            include_bytes!("../../../../assets/fonts/SonoraHangul.ttf"),
            include_bytes!("../../../../assets/fonts/Vazirmatn-Regular.ttf"),
            include_bytes!("../../../../assets/fonts/Vazirmatn-Bold.ttf"),
        ];
        let sources = bundled
            .iter()
            .map(|&face| fontdb::Source::Binary(Arc::new(face)));
        Mutex::new(FontSystem::new_with_fonts(sources))
    })
}

/// Finds the largest size that fits the complete excerpt after wrapping.
fn fit_lyrics(fonts: &mut FontSystem, lyrics: &str, max_height: u32) -> Option<(Buffer, f32)> {
    if lyrics.chars().nth(2048).is_some() {
        return None;
    }
    VERSE_SIZES.into_iter().find_map(|size| {
        let verse = layout(fonts, lyrics, size, WIDTH, Weight::BOLD, false);
        let last = verse.layout_runs().last()?;
        let height = last.line_top + last.line_height;
        (height <= max_height as f32).then_some((verse, height))
    })
}

fn layout(
    fonts: &mut FontSystem,
    text: &str,
    size: f32,
    width: u32,
    weight: Weight,
    single_line: bool,
) -> Buffer {
    let mut buffer = Buffer::new_empty(Metrics::relative(size, 1.24));
    let mut shaped = buffer.borrow_with(fonts);
    shaped.set_size(Some(width as f32), None);
    let text = match single_line {
        true => {
            shaped.set_wrap(Wrap::None);
            shaped.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
            text.lines().next().unwrap_or_default()
        }
        false => {
            shaped.set_wrap(Wrap::WordOrGlyph);
            text
        }
    };
    let attrs = Attrs::new().family(Family::Name("Inter")).weight(weight);
    shaped.set_text(text, &attrs, Shaping::Advanced, None);
    shaped.shape_until_scroll(false);
    buffer
}

fn paint(
    canvas: &mut RgbaImage,
    fonts: &mut FontSystem,
    glyphs: &mut SwashCache,
    mut text: Buffer,
    (left, top): (u32, u32),
    color: Hsla,
) {
    let [red, green, blue, _] = rgba(color).0;
    text.draw(
        fonts,
        glyphs,
        Color::rgb(red, green, blue),
        |x, y, width, height, ink| {
            let ink = Rgba([ink.r(), ink.g(), ink.b(), ink.a()]);
            for dx in 0..width {
                for dy in 0..height {
                    let x = (left as i32 + x + dx as i32) as u32;
                    let y = (top as i32 + y + dy as i32) as u32;
                    if let Some(pixel) = canvas.get_pixel_mut_checked(x, y) {
                        pixel.blend(&ink);
                    }
                }
            }
        },
    );
}

/// Converts the artwork cache's first frame from BGRA to the card's RGBA pixels.
fn cover_pixels(frame: &RenderImage, edge: u32) -> Option<RgbaImage> {
    let size = frame.size(0);
    let mut pixels = frame.as_bytes(0)?.to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let pixels = RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, pixels)?;
    let square = pixels.width().min(pixels.height());
    let pixels = imageops::crop_imm(
        &pixels,
        (pixels.width() - square) / 2,
        (pixels.height() - square) / 2,
        square,
        square,
    );
    Some(imageops::resize(
        &*pixels,
        edge,
        edge,
        imageops::FilterType::Lanczos3,
    ))
}

/// Chooses the neutral text shade with the higher contrast on the custom background.
fn verse_foreground(background: Hsla, dark: &Theme) -> Hsla {
    let ink = Theme::light().foreground;
    match contrast(dark.foreground, background) >= contrast(ink, background) {
        true => dark.foreground,
        false => ink,
    }
}

/// Fades the cover into the same dark surface and divider that frame the classic signature.
fn shade_footer(canvas: &mut RgbaImage, background: Hsla) {
    let fade = COVER_FOOTER_TOP - COVER_LYRICS_BOTTOM;
    for (y, row) in canvas
        .rows_mut()
        .enumerate()
        .skip(COVER_LYRICS_BOTTOM as usize)
    {
        let opacity = ((y as u32 - COVER_LYRICS_BOTTOM) as f32 / fade as f32).min(1.);
        let shade = rgba(background.opacity(0.94 * opacity));
        row.for_each(|pixel| pixel.blend(&shade));
    }
}

/// Colours each visual line after wrapping. Actual glyph positions also cover right-to-left text.
fn highlight_lines(canvas: &mut RgbaImage, verse: &Buffer, y: u32, color: Hsla) {
    for run in verse.layout_runs() {
        let span = run
            .glyphs
            .iter()
            .filter(|glyph| {
                !run.text
                    .get(glyph.start..glyph.end)
                    .is_some_and(|cluster| cluster.trim().is_empty())
            })
            .map(|glyph| (glyph.x, glyph.x + glyph.w))
            .reduce(|(left, right), (start, end)| (left.min(start), right.max(end)));
        let Some((left, right)) = span else {
            continue;
        };
        let gap = run.line_height * COVER_LINE_GAP / 2.;
        let top = (run.line_top + gap).round() as u32;
        let bottom = (run.line_top + run.line_height - gap).round() as u32;
        let left = (INSET + left.floor() as u32).saturating_sub(COVER_LINE_PAD);
        let right = (INSET + right.ceil() as u32 + COVER_LINE_PAD).min(EDGE);
        fill(canvas, (left, y + top, right - left, bottom - top), color);
    }
}

fn fill(canvas: &mut RgbaImage, (x, y, width, height): (u32, u32, u32, u32), color: Hsla) {
    let ink = rgba(color);
    for row in canvas.rows_mut().skip(y as usize).take(height as usize) {
        for pixel in row.skip(x as usize).take(width as usize) {
            pixel.blend(&ink);
        }
    }
}

fn rgba(color: Hsla) -> Rgba<u8> {
    let GpuiRgba { r, g, b, a } = color.into();
    Rgba([r, g, b, a].map(|part| (part * 255.).round() as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_a_square_with_artwork_and_rasterized_lyrics() {
        let cover_pixel = Rgba([30, 78, 195, 255]);
        let cover = image::Frame::new(RgbaImage::from_pixel(COVER, COVER, cover_pixel));
        let cover = (Arc::new(RenderImage::new([cover])), CoverPalette::default());
        let png = render(
            "Midnight Train",
            "The Night Lines",
            "A light beyond the window\nوالليل يمتد",
            "Made with Sonora",
            Some(cover),
            LyricCardFormat::Classic,
            Theme::dark().popover,
        )
        .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let exported = directory.path().join("card.png");
        std::fs::write(&exported, b"old image").unwrap();
        save(&png, &exported).unwrap();
        assert_eq!(std::fs::read(exported).unwrap(), png.bytes);

        let decoded = image::load_from_memory_with_format(&png.bytes, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (EDGE, EDGE));
        assert_eq!(
            *decoded.get_pixel(INSET + 1, INSET + 1),
            Rgba([195, 78, 30, 255])
        );
        assert!((LYRICS_TOP..LYRICS_BOTTOM).any(|y| {
            decoded
                .rows()
                .nth(y as usize)
                .unwrap()
                .any(|pixel| *pixel == rgba(Theme::dark().foreground))
        }));
    }

    #[test]
    fn cover_format_highlights_each_wrapped_line_and_leaves_artwork_visible() {
        let art = image::Frame::new(RgbaImage::from_pixel(
            COVER,
            COVER,
            Rgba([30, 78, 195, 255]),
        ));
        let cover = (Arc::new(RenderImage::new([art])), CoverPalette::default());
        let background = ui::parse_color("#F2D530").unwrap();
        let lyrics = "A light beyond the window and out over the dunes\nA light";
        let thumbnail = preview(
            "Midnight Train",
            "The Night Lines",
            lyrics,
            "Made with Sonora",
            Some(cover.clone()),
            LyricCardFormat::Cover,
            background,
        )
        .unwrap();
        let png = render(
            "Midnight Train",
            "The Night Lines",
            lyrics,
            "Made with Sonora",
            Some(cover),
            LyricCardFormat::Cover,
            background,
        )
        .unwrap();
        let decoded = image::load_from_memory_with_format(&png.bytes, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (EDGE, EDGE));
        let expected =
            imageops::resize(&decoded, EDGE / 2, EDGE / 2, imageops::FilterType::Triangle);
        assert_eq!(thumbnail.size(0).width.0 as u32, expected.width());
        assert_eq!(thumbnail.size(0).height.0 as u32, expected.height());
        assert!(
            thumbnail
                .as_bytes(0)
                .unwrap()
                .as_chunks::<4>()
                .0
                .iter()
                .zip(expected.pixels())
                .all(|(pixel, expected)| *pixel
                    == [expected[2], expected[1], expected[0], expected[3]])
        );
        let art = Rgba([195, 78, 30, 255]);
        assert_eq!(*decoded.get_pixel(0, 0), art);
        assert_ne!(*decoded.get_pixel(0, COVER_FOOTER_TOP), art);
        let tint = rgba(background);
        let stripes: Vec<_> = (COVER_LYRICS_TOP..COVER_LYRICS_BOTTOM)
            .filter(|&y| {
                *decoded.get_pixel(INSET - 1, y) == tint
                    && *decoded.get_pixel(INSET - 1, y - 1) != tint
            })
            .collect();
        assert_eq!(stripes.len(), 3);
        assert_eq!(*decoded.get_pixel(EDGE / 2, stripes[0]), tint);
        assert_eq!(*decoded.get_pixel(EDGE / 2, stripes[2]), art);
        assert_eq!(*decoded.get_pixel(INSET - 1, stripes[1] - 1), art);

        let ink = rgba(Theme::light().foreground);
        assert!((COVER_LYRICS_TOP..COVER_LYRICS_BOTTOM).any(|y| {
            decoded
                .rows()
                .nth(y as usize)
                .unwrap()
                .any(|pixel| *pixel == ink)
        }));
        let footer_ink = rgba(Theme::dark().foreground);
        assert!((COVER_FOOTER_TOP..EDGE).any(|y| {
            decoded
                .rows()
                .nth(y as usize)
                .unwrap()
                .any(|pixel| *pixel == footer_ink)
        }));
    }

    #[test]
    fn a_pathologically_long_verse_fails_instead_of_being_cut_off() {
        let mut fonts = fonts().lock().unwrap_or_else(|error| error.into_inner());
        assert!(
            fit_lyrics(
                &mut fonts,
                &"The lights are on ".repeat(112),
                LYRICS_BOTTOM - LYRICS_TOP
            )
            .is_none()
        );
    }
}
