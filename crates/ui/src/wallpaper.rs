use std::io::Cursor;

use gpui::{App, Global, ImageCacheError, RenderImage};
use image::{
    AnimationDecoder, ColorType, DynamicImage, Frame, ImageDecoder, ImageFormat, Limits, RgbaImage,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
    imageops,
};

use crate::artwork::{affordable, bgra, picture_format};

/// The transparency a window takes when an image is first laid behind it. Any more and the
/// muted text is lost over a bright picture.
pub const WALLPAPER_TRANSPARENCY: f32 = 0.30;
/// The longest side a window background is held at, which a 4K screen fits inside and every
/// GPU takes as one texture.
const MAX_EDGE: u32 = 4096;
/// What the frames of an animated background may take together. Every frame is held decoded
/// and uploaded to the GPU once shown, so a long animation is kept at a lower resolution.
const ANIMATION_BYTES: usize = 128 * 1024 * 1024;
/// The most bytes an animated background may decode to at its own size, which bounds the time it
/// takes. It holds over two minutes of a GIF of 1920x1080 at 30 frames a second.
const ANIMATION_WORK: usize = 32 * 1024 * 1024 * 1024;

/// Whether an image is laid behind the window, which is then opaque to the desktop. A surface
/// that thins its own alpha to let the desktop through has nothing behind it there and would
/// come out dark, so it asks here and lets the image through instead. The root keeps it current.
#[derive(Clone, Copy)]
pub struct Backed(bool);

impl Global for Backed {}

impl Backed {
    pub fn get(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|backed| backed.0)
    }

    /// Records whether the window has an image behind it, touching the global only when the
    /// answer changed so its observers run once per change.
    pub fn set(backed: bool, cx: &mut App) {
        if !cx.has_global::<Self>() || Self::get(cx) != backed {
            cx.set_global(Self(backed));
        }
    }
}

/// Decodes the image in `bytes` to lay behind a window on a screen of `room` device pixels.
///
/// The image is scaled down until it just covers the screen, so it is never held larger than
/// it can be drawn. An animated GIF or WebP keeps all of its frames, halved in size as often as
/// it takes to fit them in `ANIMATION_BYTES`.
pub fn wallpaper(bytes: &[u8], room: (u32, u32)) -> Result<RenderImage, ImageCacheError> {
    let started = std::time::Instant::now();
    let room = (room.0.clamp(1, MAX_EDGE), room.1.clamp(1, MAX_EDGE));
    let format = picture_format(bytes)
        .ok_or_else(|| ImageCacheError::Asset("the format is not one a background shows".into()))?;
    let frames = match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
            decoder.set_limits(Limits::default())?;
            animation(decoder, room, ANIMATION_WORK)?
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
            // The WebP decoder ignores `set_limits`, so its canvas is checked against the
            // allocation limit here, before anything is decoded.
            let (width, height) = decoder.dimensions();
            Limits::default().reserve_buffer(width, height, ColorType::Rgba8)?;
            match decoder.has_animation() {
                true => {
                    let _ = decoder.set_background_color(image::Rgba([0, 0, 0, 0]));
                    animation(decoder, room, ANIMATION_WORK)?
                }
                false => vec![still(decoder, room)?],
            }
        }
        _ => {
            let decoder =
                image::ImageReader::with_format(Cursor::new(bytes), format).into_decoder()?;
            vec![still(decoder, room)?]
        }
    };
    let image = RenderImage::new(frames);
    let held = image.size(0);
    log::debug!(
        "wallpaper: {format:?} of {} bytes held at {}x{} in {} frames for a {}x{} screen, {:?}",
        bytes.len(),
        held.width.0,
        held.height.0,
        image.frame_count(),
        room.0,
        room.1,
        started.elapsed()
    );
    Ok(image)
}

fn still(mut decoder: impl ImageDecoder, room: (u32, u32)) -> Result<Frame, ImageCacheError> {
    affordable(&decoder)?;
    // whatever it decodes to, it is held with four channels
    let (width, height) = decoder.dimensions();
    Limits::default().reserve_buffer(width, height, ColorType::Rgba8)?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let size = covering((image.width(), image.height()), room);
    let mut image = scaled(premultiplied(image), size);
    bgra(&mut image);
    Ok(Frame::new(image))
}

/// Decodes every frame of an animation at the size that covers `room`, halving all of them
/// each time they outgrow `ANIMATION_BYTES`. The animation ends at the first frame that does not
/// decode or once its frames have decoded to more than `work` bytes. It fails when the first frame
/// does not decode or when its frames cannot be made to fit.
fn animation<'a>(
    decoder: impl AnimationDecoder<'a>,
    room: (u32, u32),
    work: usize,
) -> Result<Vec<Frame>, ImageCacheError> {
    let mut frames: Vec<Frame> = Vec::new();
    let mut size = None;
    let mut spent = 0_usize;
    let mut worked = 0_usize;

    for frame in decoder.into_frames() {
        let frame = match frame {
            Ok(frame) => frame,
            Err(error) if frames.is_empty() => return Err(error.into()),
            Err(error) => {
                log::debug!(
                    "wallpaper: the animation ends at a frame that does not decode: {error}"
                );
                break;
            }
        };
        worked = worked.saturating_add(frame.buffer().as_raw().len());
        if worked > work && !frames.is_empty() {
            log::debug!(
                "wallpaper: the animation ends after {} frames",
                frames.len()
            );
            break;
        }
        let delay = frame.delay();
        let mut buffer = frame.into_buffer();
        premultiply(&mut buffer);
        let image = DynamicImage::ImageRgba8(buffer);
        let (width, height) =
            *size.get_or_insert_with(|| covering((image.width(), image.height()), room));
        let image = scaled(image, (width, height));
        spent = spent.saturating_add(image.as_raw().len());
        frames.push(Frame::from_parts(image, 0, 0, delay));

        if spent > ANIMATION_BYTES {
            let half = ((width / 2).max(1), (height / 2).max(1));
            if half == (width, height) {
                return Err(ImageCacheError::Asset(
                    "the animation has more frames than a background may hold".into(),
                ));
            }
            for frame in &mut frames {
                let small = imageops::thumbnail(frame.buffer(), half.0, half.1);
                *frame = Frame::from_parts(small, 0, 0, frame.delay());
            }
            spent = frames
                .iter()
                .map(|frame| frame.buffer().as_raw().len())
                .sum();
            size = Some(half);
        }
    }
    if frames.is_empty() {
        return Err(ImageCacheError::Asset(
            "the animation holds no frame that decodes".into(),
        ));
    }
    for frame in &mut frames {
        bgra(frame.buffer_mut());
    }
    Ok(frames)
}

/// `image` with its colour premultiplied by alpha when it has an alpha channel. This has to
/// happen before any scaling, or the colour of transparent pixels bleeds into the visible edges.
fn premultiplied(image: DynamicImage) -> DynamicImage {
    if !image.color().has_alpha() {
        return image;
    }
    let mut image = image.into_rgba8();
    premultiply(&mut image);
    DynamicImage::ImageRgba8(image)
}

/// Scales each pixel's colour by its own alpha, which is how the renderer expects a translucent
/// image. Left as decoded, a pixel that is only a little transparent draws brighter than the
/// ones around it and shows as a speck.
fn premultiply(image: &mut RgbaImage) {
    for pixel in image.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha == 255 {
            continue;
        }
        for channel in &mut pixel[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
}

/// The size an image of `size` is held at to cover `room`: scaled down, keeping its aspect,
/// until one side meets the room's and the other still reaches past it. An image that is
/// already no larger keeps its size. A side that would still be longer than `MAX_EDGE`, as a
/// panorama's is, brings the whole image down to it, since no texture may be larger.
fn covering(size: (u32, u32), room: (u32, u32)) -> (u32, u32) {
    let (width, height) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let cover = (room.0 as f32 / width).max(room.1 as f32 / height);
    let fit = MAX_EDGE as f32 / width.max(height);
    let scale = cover.min(fit);
    match scale < 1. {
        true => (
            ((width * scale).round() as u32).max(1),
            ((height * scale).round() as u32).max(1),
        ),
        false => (size.0.max(1), size.1.max(1)),
    }
}

/// `image` as RGBA at exactly `size`. More than halving an image goes through the cheaper
/// box filter, which is also the one that does not alias at that ratio.
fn scaled(image: DynamicImage, size: (u32, u32)) -> RgbaImage {
    let image = match (image.width(), image.height()) {
        held if held == size => image,
        (width, _) if width > size.0.saturating_mul(2) => image.thumbnail_exact(size.0, size.1),
        _ => image.resize_exact(size.0, size.1, imageops::FilterType::Triangle),
    };
    image.into_rgba8()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::codecs::gif::{GifDecoder, GifEncoder};
    use image::{DynamicImage, Frame, ImageFormat, Rgba, RgbaImage};

    use super::{animation, wallpaper};

    /// A 1x1 GIF of one frame.
    const GIF: &str = "47494638396101000100800000000000ffffff2c00000000010001000002024401003b";

    fn gif(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn animation_without_its_trailer_keeps_the_frames_before_it() {
        let image = wallpaper(&gif(&GIF[..GIF.len() - 2]), (1, 1)).unwrap();
        assert_eq!(image.frame_count(), 1);
    }

    #[test]
    fn animation_with_a_huge_logical_screen_is_refused_before_allocating_it() {
        let huge = format!("{}ffffffff{}", &GIF[..12], &GIF[20..]);
        assert!(wallpaper(&gif(&huge), (1, 1)).is_err());
    }

    /// A frame of a few bytes can cover the whole canvas, so a small file can ask for hours of work.
    #[test]
    fn animation_ends_once_its_frames_have_taken_enough_work() {
        let mut bytes = Vec::new();
        let frame = || Frame::new(RgbaImage::from_pixel(8, 8, Rgba([1, 2, 3, 255])));
        GifEncoder::new(&mut bytes)
            .encode_frames((0..10).map(|_| frame()))
            .unwrap();
        let decoder = GifDecoder::new(Cursor::new(&bytes)).unwrap();
        let frames = animation(decoder, (1, 1), 3 * 8 * 8 * 4).unwrap();
        assert_eq!(frames.len(), 3);
    }

    #[test]
    fn webp_with_a_huge_canvas_is_refused_before_allocating_it() {
        // An animated WebP whose canvas is 65535x65535 and whose one frame holds nothing.
        let mut webp = b"RIFF\x44\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0".to_vec();
        webp.extend_from_slice(&[0xfe, 0xff, 0x00, 0xfe, 0xff, 0x00]);
        webp.extend_from_slice(b"ANIM\x06\0\0\0\0\0\0\0\0\0");
        webp.extend_from_slice(b"ANMF\x18\0\0\0");
        webp.extend_from_slice(&[0; 16]);
        webp.extend_from_slice(b"VP8L\0\0\0\0");
        let error = wallpaper(&webp, (1, 1)).err().unwrap().to_string();
        assert!(error.to_lowercase().contains("limit"), "{error}");
    }

    #[test]
    fn transparent_pixels_do_not_darken_the_visible_ones_when_scaled() {
        let mut picture = RgbaImage::new(4, 2);
        for (x, _, pixel) in picture.enumerate_pixels_mut() {
            *pixel = match x % 2 {
                0 => Rgba([255, 255, 255, 255]),
                _ => Rgba([0, 0, 0, 0]),
            };
        }
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(picture)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();

        let image = wallpaper(&png, (2, 1)).unwrap();
        for pixel in image.as_bytes(0).unwrap().as_chunks::<4>().0 {
            assert_eq!(
                pixel[..3],
                [pixel[3]; 3],
                "white premultiplied is its own alpha"
            );
        }
    }
}
