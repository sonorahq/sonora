//! Reading a picture from where it lives and turning it into frames of the size it is drawn at.

use super::decoder::{Spare, on_decoder};
use crate::ground;
use crate::palette::{CoverPalette, of_image};
use fast_image_resize::images::CroppedImage;
use fast_image_resize::{FilterType, ResizeAlg, ResizeError, ResizeOptions, Resizer};
use futures::AsyncReadExt as _;
use futures::FutureExt as _;
use gpui::{
    App, Asset, AssetLogger, Global, ImageCacheError, RenderImage, Resource, SharedString,
    SharedUri,
};
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{
    AnimationDecoder, ColorType, DynamicImage, Frame, ImageDecoder, ImageFormat, Limits, RgbImage,
    RgbaImage, imageops,
};
use std::io::Cursor;
use std::io::Read as _;
use std::path::Path;
use std::sync::Arc;

const FILE_PREFIX: &str = "file://";
/// The most bytes a picture file may take, well above a cover scanned without loss.
const LARGEST_FILE: u64 = 64 * 1024 * 1024;
/// The most memory the frames of one animated cover may take at the size they are kept.
const ANIMATION_BYTES: usize = 128 * 1024 * 1024;
/// The most bytes one animated cover may decode to at its own size, which bounds the time it takes.
const ANIMATION_WORK: usize = 4 * 1024 * 1024 * 1024;
/// How many times its shorter side the longer one of a picture may be where it is kept whole.
const TALLEST: u32 = 4;
/// The edge a cover is decoded at when only its palette is wanted.
pub(super) const PALETTE_EDGE: u32 = 128;
/// Set on a decode edge when the image keeps its own aspect and is scaled to that width, for
/// banners that a square crop would cut down. A wide decode never stands in for a square one.
pub(super) const WIDE: u32 = 1 << 31;
/// Set on a decode edge when the cover should play every frame of an animated GIF, WebP or APNG.
/// Other covers keep the first frame, so lists never pay for an animation nobody asked to see.
pub(super) const ANIMATED: u32 = 1 << 30;

/// What the cache draws: a cover, or the ground of a plate, which takes a while to draw as a cover
/// takes a while to load and is kept and let go the same way.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Picture {
    Cover(Resource),
    /// The ground of the plate called `name`, on its cover when it has one. Its edge is the width
    /// it is drawn at.
    Ground {
        name: SharedString,
        cover: Option<Resource>,
    },
    /// The glass that stands in for the banner of the person called `name`, in the colour of their
    /// `face`. Its edge is the width it is drawn at.
    Glass {
        name: SharedString,
        face: Option<Resource>,
        dark: bool,
        height: u32,
    },
}

#[derive(Clone, Hash)]
pub(super) struct ArtworkSource {
    pub(super) picture: Picture,
    pub(super) edge: u32,
}

type ArtworkResize = fn(&str, u32) -> Option<String>;

struct ArtworkVariants(ArtworkResize);

impl Global for ArtworkVariants {}

/// Registers a CDN variant selector for artwork that has a known decode size.
pub fn set_artwork_variants(resize: ArtworkResize, cx: &mut App) {
    cx.set_global(ArtworkVariants(resize));
}

#[derive(Clone)]
pub(super) enum ArtworkAssetLoader {}

pub(super) type ArtworkResourceLoader = AssetLogger<ArtworkAssetLoader>;

/// Reads a picture file. One larger than `LARGEST_FILE` is refused, since a file in a music folder
/// can be of any size and is held whole while it decodes.
pub fn read_picture(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(LARGEST_FILE + 1)
        .read_to_end(&mut bytes)?;
    match bytes.len() as u64 > LARGEST_FILE {
        true => Err(std::io::ErrorKind::FileTooLarge.into()),
        false => Ok(bytes),
    }
}

/// Reads the encoded bytes of a cover. Nothing holds on to them once the decode has
/// landed, because the HTTP disk cache makes a second read cheap.
fn fetch(
    resource: Resource,
    variant: Option<String>,
    cx: &App,
) -> impl std::future::Future<Output = Result<Vec<u8>, ImageCacheError>> + Send + 'static {
    let client = cx.http_client();
    let asset_source = cx.asset_source().clone();

    async move {
        match resource {
            Resource::Path(path) => Ok(read_picture(path.as_ref())?),
            Resource::Uri(uri) => {
                let mut response = match variant {
                    // offline, the listed cover may still be on disk when its variant is not
                    Some(variant) => match client.get(&variant, ().into(), true).await {
                        Ok(response) if response.status().is_success() => response,
                        _ => client.get(uri.as_ref(), ().into(), true).await?,
                    },
                    None => client.get(uri.as_ref(), ().into(), true).await?,
                };
                let mut body = Vec::new();
                response.body_mut().read_to_end(&mut body).await?;
                if !response.status().is_success() {
                    let mut body = String::from_utf8_lossy(&body).into_owned();
                    let first_line = body.lines().next().unwrap_or("").trim_end();
                    body.truncate(first_line.len());
                    return Err(ImageCacheError::BadStatus {
                        uri,
                        status: response.status(),
                        body,
                    });
                }
                Ok(body)
            }
            Resource::Embedded(path) => {
                let Some(data) = asset_source.load(&path)? else {
                    return Err(ImageCacheError::Asset(
                        format!("Embedded resource not found: {path}").into(),
                    ));
                };
                Ok(data.into_owned())
            }
        }
    }
}

/// A decoded cover with the palette sampled from it. The loader samples it on its own
/// thread, so a cover landing mid-scroll costs the frame nothing beyond storing it.
#[derive(Clone)]
pub(super) struct Decoded {
    pub(super) image: Arc<RenderImage>,
    pub(super) palette: CoverPalette,
}

impl Asset for ArtworkAssetLoader {
    type Source = ArtworkSource;
    type Output = Result<Decoded, ImageCacheError>;

    fn load(
        source: Self::Source,
        cx: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        match source.picture {
            Picture::Cover(resource) => load_cover(resource, source.edge, cx).boxed(),
            Picture::Ground { name, cover } => {
                let width = source.edge;
                load_drawn(cover, cx, move |cover| ground::draw(&name, cover, width)).boxed()
            }
            Picture::Glass {
                name,
                face,
                dark,
                height,
            } => {
                let width = source.edge;
                load_drawn(face, cx, move |face| {
                    ground::glass(&name, face, dark, width, height)
                })
                .boxed()
            }
        }
    }
}

/// Loads and decodes the cover at `resource` for drawing at `edge`.
pub(super) fn load_cover(
    resource: Resource,
    edge: u32,
    cx: &App,
) -> impl std::future::Future<Output = Result<Decoded, ImageCacheError>> + Send + 'static {
    // the app's own drawings are the only vector pictures shown as covers
    let svg_renderer = matches!(resource, Resource::Embedded(_)).then(|| cx.svg_renderer());
    let animated = edge & ANIMATED != 0;
    let side = edge & !ANIMATED;
    let variant = match &resource {
        Resource::Uri(uri) if side > 0 && side & WIDE == 0 => cx
            .try_global::<ArtworkVariants>()
            .and_then(|variants| (variants.0)(uri.as_ref(), side))
            .filter(|variant| variant != uri.as_ref()),
        _ => None,
    };
    let bytes = fetch(resource, variant, cx);

    async move {
        let bytes = bytes.await?;

        let Some(format) = picture_format(&bytes) else {
            // a drawing of a few hundred bytes can overflow the stack or ask for gigabytes, which ends
            // the app wherever it is drawn
            let Some(svg_renderer) = svg_renderer else {
                return Err(ImageCacheError::Asset("the cover is no picture".into()));
            };
            let image = svg_renderer.render_single_frame(&bytes, 1.0)?;
            let palette = of_image(&image);
            return Ok(Decoded { image, palette });
        };
        on_decoder(move |spare| {
            let frames = raster_frames(&bytes, format, edge, animated, spare)?;
            let image = Arc::new(RenderImage::new(frames));
            let palette = of_image(&image);
            Ok(Decoded { image, palette })
        })
        .await
        .unwrap_or_else(|| Err(ImageCacheError::Asset("artwork decoder stopped".into())))
    }
}

/// Runs `draw` on a decoder thread with the encoded picture at `resource`, or with none when there is
/// no picture or it does not load.
fn load_drawn(
    resource: Option<Resource>,
    cx: &App,
    draw: impl FnOnce(Option<&[u8]>) -> RgbaImage + Send + 'static,
) -> impl std::future::Future<Output = Result<Decoded, ImageCacheError>> + Send + 'static {
    let bytes = resource.map(|resource| fetch(resource, None, cx));

    async move {
        let bytes = match bytes {
            None => None,
            Some(bytes) => bytes
                .await
                .inspect_err(|error| log::debug!("artwork: no picture to draw on: {error}"))
                .ok(),
        };
        on_decoder(move |_| Decoded {
            image: Arc::new(RenderImage::new(vec![Frame::new(draw(bytes.as_deref()))])),
            palette: CoverPalette::default(),
        })
        .await
        .ok_or_else(|| ImageCacheError::Asset("artwork decoder stopped".into()))
    }
}

fn raster_frames(
    bytes: &[u8],
    format: ImageFormat,
    edge: u32,
    animated: bool,
    spare: &mut Spare,
) -> Result<Vec<Frame>, ImageCacheError> {
    match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
            decoder.set_limits(Limits::default())?;
            affordable(&decoder)?;
            animated_frames(decoder, edge, animated, spare)
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
            if decoder.has_animation() {
                // its frames come out with an alpha channel, which an opaque one does not count
                let (width, height) = decoder.dimensions();
                Limits::default().reserve_buffer(width, height, ColorType::Rgba8)?;
                let _ = decoder.set_background_color(image::Rgba([0, 0, 0, 0]));
                animated_frames(decoder, edge, animated, spare)
            } else {
                static_frame(decoder, edge, spare)
            }
        }
        ImageFormat::Png if animated => {
            // The animated decoder shares these limits for its canvas and every frame it mixes.
            let decoder = PngDecoder::with_limits(Cursor::new(bytes), Limits::default())?;
            let color = decoder.color_type();
            // Frames of 16 bits a channel cannot be composed, so such a cover shows its still.
            if decoder.is_apng()? && color.bytes_per_pixel() == color.channel_count() {
                animated_frames(decoder.apng()?, edge, true, spare)
            } else {
                static_frame(decoder, edge, spare)
            }
        }
        _ => {
            let decoder =
                image::ImageReader::with_format(Cursor::new(bytes), format).into_decoder()?;
            static_frame(decoder, edge, spare)
        }
    }
}

/// The format of an encoded picture, or `None` when it is none the app shows. OpenEXR and the other
/// formats linked with gpui stay out, since an OpenEXR picture allocates by the size of its blocks,
/// which `affordable` does not see.
pub fn picture_format(bytes: &[u8]) -> Option<ImageFormat> {
    image::guess_format(bytes).ok().filter(|format| {
        matches!(
            format,
            ImageFormat::Jpeg
                | ImageFormat::Png
                | ImageFormat::WebP
                | ImageFormat::Gif
                | ImageFormat::Bmp
                | ImageFormat::Tiff
                | ImageFormat::Ico
        )
    })
}

/// Refuses an image that decodes to more than the `image` crate allows by default. A decoder built by
/// hand allocates whatever its header claims before it reads a pixel, and an allocation that fails
/// aborts the app.
pub(crate) fn affordable(decoder: &impl ImageDecoder) -> Result<(), ImageCacheError> {
    Ok(Limits::default().reserve(decoder.total_bytes())?)
}

fn static_frame(
    mut decoder: impl ImageDecoder,
    edge: u32,
    spare: &mut Spare,
) -> Result<Vec<Frame>, ImageCacheError> {
    affordable(&decoder)?;
    // whatever it decodes to, it is held with four channels
    let (width, height) = decoder.dimensions();
    Limits::default().reserve_buffer(width, height, ColorType::Rgba8)?;
    let orientation = decoder.orientation()?;
    let mut image = decoded(decoder, spare)?;
    image.apply_orientation(orientation);
    Ok(vec![Frame::new(artwork_frame(image, edge, spare))])
}

/// Decodes a picture into the buffer an earlier cover left in `spare`.
fn decoded(decoder: impl ImageDecoder, spare: &mut Spare) -> Result<DynamicImage, ImageCacheError> {
    let color = decoder.color_type();
    if !matches!(color, ColorType::Rgb8 | ColorType::Rgba8) {
        return Ok(DynamicImage::from_decoder(decoder)?);
    }
    let (width, height) = decoder.dimensions();
    let mut pixels = spare.zeroed(decoder.total_bytes() as usize);
    decoder.read_image(&mut pixels)?;
    let image = match color {
        ColorType::Rgb8 => RgbImage::from_raw(width, height, pixels).map(DynamicImage::from),
        _ => RgbaImage::from_raw(width, height, pixels).map(DynamicImage::from),
    };
    image.ok_or_else(|| ImageCacheError::Asset("the cover is cut short".into()))
}

/// The frames of an animation at `edge` a cover may take: every one when `animated`, otherwise
/// only the first still. Playback stops at the first broken frame or once the frames outgrow
/// what an animated cover may hold.
fn animated_frames<'a>(
    decoder: impl AnimationDecoder<'a>,
    edge: u32,
    animated: bool,
    spare: &mut Spare,
) -> Result<Vec<Frame>, ImageCacheError> {
    let mut frames = Vec::new();
    let (mut held, mut worked) = (0_usize, 0_usize);
    for frame in decoder.into_frames() {
        match frame {
            Ok(frame) => {
                let delay = frame.delay();
                worked = worked.saturating_add(frame.buffer().as_raw().len());
                let image =
                    artwork_frame(DynamicImage::ImageRgba8(frame.into_buffer()), edge, spare);
                held = held.saturating_add(image.as_raw().len());
                if !frames.is_empty() && (held > ANIMATION_BYTES || worked > ANIMATION_WORK) {
                    log::debug!(
                        "artwork: an animated cover ends after {} frames",
                        frames.len()
                    );
                    break;
                }
                frames.push(Frame::from_parts(image, 0, 0, delay));
                if !animated {
                    break;
                }
            }
            // a decoder may answer with the same error for ever
            Err(error) => {
                log::debug!("artwork: an animated cover ends at a broken frame: {error}");
                break;
            }
        }
    }
    if frames.is_empty() {
        return Err(ImageCacheError::Asset(
            "Animated artwork contained no decodable frames".into(),
        ));
    }
    Ok(frames)
}

/// Crops a decoded cover to its centre square, scales it down to `edge` and swaps it to
/// BGRA. The scaling happens in the decoder's own pixel format, so an RGB JPEG only grows
/// a fourth channel at the size it is drawn. An image no bigger than `edge`, or any image
/// when `edge` is zero, keeps its size, less what makes it longer than [`TALLEST`] allows.
/// An edge flagged `WIDE` keeps the image, up to [`TALLEST`] times its width, and scales its
/// width down to the rest of the edge. A cover shrunk by more than half takes the Hamming
/// filter, which comes closest to averaging every source pixel under each one drawn.
fn artwork_frame(image: DynamicImage, edge: u32, spare: &mut Spare) -> RgbaImage {
    let (width, height) = (image.width(), image.height());
    if edge & WIDE != 0 {
        let wide = edge & !(WIDE | ANIMATED);
        let most = width.saturating_mul(TALLEST);
        let (image, height) = match height > most {
            true => (image.crop_imm(0, (height - most) / 2, width, most), most),
            false => (image, height),
        };
        let image = match width <= wide {
            true => image,
            false => {
                let tall = (f64::from(height) * f64::from(wide) / f64::from(width)).round();
                let whole = [0, 0, width, height];
                scaled(
                    &image,
                    whole,
                    wide,
                    (tall as u32).max(1),
                    FilterType::Bilinear,
                )
            }
        };
        let mut image = image.into_rgba8();
        bgra(&mut image);
        return image;
    }
    let edge = edge & !ANIMATED;
    let side = width.min(height);
    let (left, top) = ((width - side) / 2, (height - side) / 2);
    let image = match edge == 0 || side <= edge {
        true if edge == 0 || width.max(height) <= side.saturating_mul(TALLEST) => image,
        true => {
            let long = side * TALLEST;
            let (across, down) = (width.min(long), height.min(long));
            image.crop_imm((width - across) / 2, (height - down) / 2, across, down)
        }
        false => {
            let square = [left, top, side, side];
            let filter = match side > edge.saturating_mul(2) {
                true => FilterType::Hamming,
                false => FilterType::Bilinear,
            };
            shrunk_square(image, square, edge, filter, spare)
        }
    };
    let mut image = image.into_rgba8();
    bgra(&mut image);
    image
}

/// Scales `crop` of a picture down to a square of `edge` as [`scaled`] does, and leaves its buffers
/// in `spare` for the next cover.
fn shrunk_square(
    image: DynamicImage,
    crop: [u32; 4],
    edge: u32,
    filter: FilterType,
    spare: &mut Spare,
) -> DynamicImage {
    let small = scaled_with(&mut spare.resizer, &image, crop, edge, edge, filter);
    match image {
        DynamicImage::ImageRgb8(image) => spare.keep(image.into_raw()),
        DynamicImage::ImageRgba8(image) => spare.keep(image.into_raw()),
        _ => {}
    }
    small
}

/// Scales the `crop` of `image`, given as left, top, width and height, to `width` by `height`
/// in the image's own pixel format with the SIMD resizer. Alpha is filtered straight, as
/// `imageops` does, so a translucent cover keeps the colours it had. The filter reads only pixels
/// inside the crop, so the margins cut off a non-square cover never bleed into its edges.
pub(crate) fn scaled(
    image: &DynamicImage,
    crop: [u32; 4],
    width: u32,
    height: u32,
    filter: FilterType,
) -> DynamicImage {
    scaled_with(&mut Resizer::new(), image, crop, width, height, filter)
}

/// [`scaled`] with the buffers of `resizer`.
fn scaled_with(
    resizer: &mut Resizer,
    image: &DynamicImage,
    crop: [u32; 4],
    width: u32,
    height: u32,
    filter: FilterType,
) -> DynamicImage {
    let [left, top, across, down] = crop;
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(filter))
        .use_alpha(false);
    let mut target = DynamicImage::new(width, height, image.color());
    let resized = CroppedImage::new(image, left, top, across, down)
        .map_err(ResizeError::from)
        .and_then(|view| resizer.resize(&view, &mut target, &options));
    match resized {
        Ok(()) => target,
        Err(error) => {
            log::warn!("artwork: cannot resize a cover: {error}");
            image.crop_imm(left, top, across, down).resize_exact(
                width,
                height,
                imageops::FilterType::Triangle,
            )
        }
    }
}

/// Swaps a decoded image from RGBA to the BGRA the renderer draws from.
pub(crate) fn bgra(image: &mut RgbaImage) {
    for pixel in image.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

pub(crate) fn resource(url: impl Into<SharedString>) -> Resource {
    let url = url.into();
    match url.strip_prefix(FILE_PREFIX) {
        Some(path) => Resource::Path(Arc::from(Path::new(path))),
        None => Resource::Uri(SharedUri::from(url)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Rgba, codecs::gif::GifEncoder};

    /// The frames of a canvas past the limit fail without end, so none of them may be asked for.
    #[test]
    fn an_animation_on_a_giant_canvas_is_refused() {
        let mut bytes = Vec::new();
        GifEncoder::new(&mut bytes)
            .encode_frames([Frame::new(RgbaImage::from_pixel(
                2,
                2,
                Rgba([1, 2, 3, 255]),
            ))])
            .unwrap();
        bytes[6..10].copy_from_slice(&[0, 64, 0, 64]);
        assert!(raster_frames(&bytes, ImageFormat::Gif, 64, true, &mut Spare::default()).is_err());
    }

    #[test]
    fn a_picture_file_past_the_limit_is_not_read() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("cover.jpg");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(LARGEST_FILE).unwrap();
        assert!(read_picture(&path).is_ok());
        file.set_len(LARGEST_FILE + 1).unwrap();
        assert!(read_picture(&path).is_err());
    }

    /// Every frame of a tiny animation can cover a large canvas, so what is kept adds up.
    #[test]
    fn an_animation_ends_where_it_would_take_too_much() {
        let mut bytes = Vec::new();
        let frame = || Frame::new(RgbaImage::from_pixel(1024, 1024, Rgba([1, 2, 3, 255])));
        GifEncoder::new(&mut bytes)
            .encode_frames((0..40).map(|_| frame()))
            .unwrap();
        let frames =
            raster_frames(&bytes, ImageFormat::Gif, 0, true, &mut Spare::default()).unwrap();
        assert_eq!(frames.len(), ANIMATION_BYTES / (1024 * 1024 * 4));
    }

    /// A PNG of 45 bytes whose header claims a picture of petabytes.
    #[test]
    fn a_picture_that_claims_more_than_it_may_take_is_refused() {
        let bytes = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 15, 66, 64, 127, 255,
            255, 255, 8, 6, 0, 0, 0, 38, 34, 175, 243, 0, 0, 0, 0, 73, 68, 65, 84, 53, 175, 6, 30,
        ];
        assert!(raster_frames(&bytes, ImageFormat::Png, 64, false, &mut Spare::default()).is_err());
        assert!(raster_frames(&bytes, ImageFormat::Png, 64, true, &mut Spare::default()).is_err());
    }

    /// An OpenEXR picture that is drawn `shown` wide and tall and stores its one block `stored` wide.
    fn open_exr(shown: i32, stored: i32) -> Vec<u8> {
        let attribute = |name: &str, kind: &str, value: &[u8]| {
            let size = (value.len() as i32).to_le_bytes();
            [name.as_bytes(), b"\0", kind.as_bytes(), b"\0", &size, value].concat()
        };
        let window =
            |across: i32, down: i32| [0, 0, across - 1, down - 1].map(i32::to_le_bytes).concat();
        let channels: Vec<u8> = ["B", "G", "R"]
            .into_iter()
            .flat_map(|name| {
                let numbers = [1, 0, 1, 1].map(i32::to_le_bytes).concat();
                [name.as_bytes(), b"\0", &numbers].concat()
            })
            .chain([0])
            .collect();
        let one = 1_f32.to_le_bytes();
        let block = [120, 156, 3, 0, 0, 0, 0, 1];
        let head = [
            vec![0x76, 0x2f, 0x31, 0x01, 2, 0, 0, 0],
            attribute("channels", "chlist", &channels),
            attribute("compression", "compression", &[3]),
            attribute("dataWindow", "box2i", &window(stored, 16)),
            attribute("displayWindow", "box2i", &window(shown, shown)),
            attribute("lineOrder", "lineOrder", &[0]),
            attribute("pixelAspectRatio", "float", &one),
            attribute("screenWindowCenter", "v2f", &[0; 8]),
            attribute("screenWindowWidth", "float", &one),
            vec![0],
        ]
        .concat();
        let at = (head.len() as u64 + 8).to_le_bytes();
        let size = (block.len() as i32).to_le_bytes();
        [&head[..], &at, &[0; 4], &size, &block].concat()
    }

    /// The size of an OpenEXR picture says nothing about the block it is stored in, which is
    /// allocated whole.
    #[test]
    fn a_small_picture_stored_in_a_giant_block_is_refused() {
        let bytes = open_exr(1, 1_000_000_000);
        assert_eq!(image::guess_format(&bytes).unwrap(), ImageFormat::OpenExr);
        assert_eq!(picture_format(&bytes), None);
    }

    #[test]
    fn artwork_loader_targets_the_requested_edge() {
        let image = RgbaImage::from_pixel(240, 120, Rgba([20, 40, 60, 255]));
        let frame = artwork_frame(DynamicImage::ImageRgba8(image), 64, &mut Spare::default());

        assert_eq!(frame.width(), 64);
        assert_eq!(frame.height(), 64);
    }

    /// The buffer of the cover before is used again, and a file that ends early fills only a part.
    #[test]
    fn a_picture_cut_short_shows_nothing_of_the_one_before() {
        struct Cut;
        impl ImageDecoder for Cut {
            fn dimensions(&self) -> (u32, u32) {
                (4, 4)
            }

            fn color_type(&self) -> ColorType {
                ColorType::Rgba8
            }

            fn read_image(self, _: &mut [u8]) -> image::ImageResult<()> {
                Ok(())
            }

            fn read_image_boxed(self: Box<Self>, buffer: &mut [u8]) -> image::ImageResult<()> {
                (*self).read_image(buffer)
            }
        }

        let mut spare = Spare::default();
        spare.keep(vec![255; 64]);
        let image = decoded(Cut, &mut spare).unwrap().into_rgba8();
        assert!(image.as_raw().iter().all(|byte| *byte == 0));
    }

    /// A tall picture as narrow as it is drawn was held whole, gigabytes of it.
    #[test]
    fn a_narrow_picture_is_not_held_at_its_full_height() {
        let tall = || DynamicImage::ImageRgba8(RgbaImage::new(16, 4_000));
        assert_eq!(
            artwork_frame(tall(), 64, &mut Spare::default()).dimensions(),
            (16, 64)
        );
        let small = DynamicImage::ImageRgba8(RgbaImage::new(16, 32));
        assert_eq!(
            artwork_frame(small, 64, &mut Spare::default()).dimensions(),
            (16, 32)
        );
        assert_eq!(
            artwork_frame(tall(), WIDE | 64, &mut Spare::default()).dimensions(),
            (16, 64)
        );
        assert_eq!(
            artwork_frame(tall(), WIDE | 8, &mut Spare::default()).dimensions(),
            (8, 32)
        );
    }

    #[test]
    fn artwork_loader_preserves_animated_frames() {
        let mut bytes = Vec::new();
        GifEncoder::new(&mut bytes)
            .encode_frames([
                Frame::from_parts(
                    RgbaImage::from_pixel(120, 120, Rgba([20, 40, 60, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(80, 1),
                ),
                Frame::from_parts(
                    RgbaImage::from_pixel(120, 120, Rgba([80, 100, 120, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(120, 1),
                ),
            ])
            .unwrap();

        let frames =
            raster_frames(&bytes, ImageFormat::Gif, 64, true, &mut Spare::default()).unwrap();

        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].buffer().dimensions(), (64, 64));
        assert_eq!(frames[0].delay(), Delay::from_numer_denom_ms(80, 1));
        assert_eq!(frames[1].delay(), Delay::from_numer_denom_ms(120, 1));

        let still =
            raster_frames(&bytes, ImageFormat::Gif, 64, false, &mut Spare::default()).unwrap();
        assert_eq!(still.len(), 1);
        assert_eq!(still[0].delay(), Delay::from_numer_denom_ms(80, 1));
    }

    /// An animated PNG keeps its frames only when a surface asks for animation, and plays them
    /// with the delays the file gives.
    #[test]
    fn an_apng_cover_plays_only_when_animated() {
        let bytes = include_bytes!("../../tests/fixtures/two-frame.png");

        let frames =
            raster_frames(bytes, ImageFormat::Png, 0, true, &mut Spare::default()).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].delay(), Delay::from_numer_denom_ms(80, 1));
        assert_eq!(frames[1].delay(), Delay::from_numer_denom_ms(120, 1));

        let still =
            raster_frames(bytes, ImageFormat::Png, 0, false, &mut Spare::default()).unwrap();
        assert_eq!(still.len(), 1);
    }

    /// The decoder composes no animation of 16 bits a channel, and the cover must not go missing.
    #[test]
    fn a_16_bit_apng_cover_shows_its_still() {
        let bytes = include_bytes!("../../tests/fixtures/two-frame-16-bit.png");

        assert_eq!(
            raster_frames(bytes, ImageFormat::Png, 0, true, &mut Spare::default())
                .unwrap()
                .len(),
            1
        );
    }

    /// Offline a sized variant fails with an error rather than a status, and the listed cover may
    /// still answer from the disk cache.
    #[gpui::test]
    async fn a_cover_whose_variant_cannot_be_reached_loads_as_listed(
        cx: &mut gpui::TestAppContext,
    ) {
        let client = gpui::http_client::FakeHttpClient::create(|request| async move {
            match request.uri().path() {
                "/listed.jpg" => Ok(gpui::http_client::Response::new("listed".into())),
                _ => Err(std::io::Error::from(std::io::ErrorKind::NetworkUnreachable).into()),
            }
        });
        let bytes = cx.update(|cx| {
            cx.set_http_client(client);
            let listed = Resource::Uri(SharedUri::from("https://covers.test/listed.jpg"));
            fetch(listed, Some("https://covers.test/hd.jpg".into()), cx).boxed()
        });
        assert_eq!(bytes.await.ok().as_deref(), Some(b"listed".as_slice()));
    }

    /// The animation flag never counts as part of the edge.
    #[test]
    fn an_animated_cover_is_scaled_to_its_edge() {
        let image = RgbaImage::from_pixel(16, 16, Rgba([1, 2, 3, 255]));
        let frame = artwork_frame(
            DynamicImage::ImageRgba8(image),
            8 | ANIMATED,
            &mut Spare::default(),
        );
        assert_eq!(frame.dimensions(), (8, 8));
    }
}
