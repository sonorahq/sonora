use crate::ground;
use crate::metrics::snapped;
use crate::palette::{CoverPalette, of_image};
use crate::skeleton::Skeleton;
use crate::smooth::Smooth as _;
use crate::theme::{ActiveTheme as _, legible};
use fast_image_resize::images::CroppedImage;
use fast_image_resize::{FilterType, ResizeAlg, ResizeError, ResizeOptions, Resizer};
use futures::channel::oneshot;
use futures::future::BoxFuture;
use futures::{AsyncReadExt as _, FutureExt as _};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Asset, AssetLogger, BorderStyle, Bounds, Div, ElementId, Entity, Global,
    GlobalElementId, Hsla, ImageCache, ImageCacheError, ImageSource, InspectorElementId,
    Interactivity, LayoutId, ObjectFit, Pixels, Position, RenderImage, Resource, SharedString,
    SharedUri, Style, StyleRefinement, Styled, Task, WeakEntity, Window, canvas, div, img, px, svg,
};
use image::{
    AnimationDecoder, ColorType, DynamicImage, Frame, ImageDecoder, ImageFormat, Limits, RgbaImage,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
    imageops,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::io::Cursor;
use std::panic::Location;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

const FILE_PREFIX: &str = "file://";
/// The most memory the frames of one animated cover may take at the size they are kept.
const ANIMATION_BYTES: usize = 128 * 1024 * 1024;
/// The most bytes one animated cover may decode to at its own size, which bounds the time it takes.
const ANIMATION_WORK: usize = 4 * 1024 * 1024 * 1024;

/// How many times its shorter side the longer one of a picture may be where it is kept whole.
const TALLEST: u32 = 4;

const FALLBACK_ICON: &str = "icons/music.svg";
/// How thick the outline of a cover is.
const OUTLINE: Pixels = px(1.);
/// How much of a veiled cover its glyph spans, and the least it may be.
const VEIL_GLYPH_RATIO: f32 = 0.34;
const VEIL_GLYPH_MIN: Pixels = px(12.);
/// What the cache trims back to at the least. The budget grows to one screenful of the
/// largest window a cover was drawn in, plus the `PREFETCH_REACH` laid out past both of its
/// edges, so a HiDPI grid never trims what it shows or is about to. The cache is allowed half
/// as much again past its budget while a scroll pulls covers in, since a trim asks every
/// window to redraw and is worth doing in one batch.
const CACHE_BYTES: usize = 16 * 1024 * 1024;
const CACHE_ITEMS: usize = 256;
/// The largest edge a cover is decoded at. It sits above a fullscreen cover on a 5K screen at
/// 2x, so it only ever stops a local original of several thousand pixels from being kept whole.
const MAX_SAMPLE_EDGE: u32 = 4096;
/// The step decode edges are rounded up to. A power of two would decode up to four times
/// the pixels drawn.
const EDGE_STEP: u32 = 64;
/// The edge a cover is decoded at when only its palette is wanted.
const PALETTE_EDGE: u32 = 128;
/// Set on a decode edge when the image keeps its own aspect and is scaled to that width, for
/// banners that a square crop would cut down. A wide decode never stands in for a square one.
const WIDE: u32 = 1 << 31;
/// Set on a decode edge when the cover should play every frame of an animated GIF, WebP or APNG.
/// Other covers keep the first frame, so lists never pay for an animation nobody asked to see.
const ANIMATED: u32 = 1 << 30;
const GRACE: Duration = Duration::from_secs(5);
const KEEP_ITEMS: usize = 96;
const IDLE: Duration = Duration::from_secs(120);
const ORPHAN: Duration = Duration::from_secs(20);
const SWEEP: Duration = Duration::from_secs(30);
/// How many softened covers are kept. Only the cover waiting on its large art is drawn
/// soft, so two cover the current track and a skip back.
const SOFT_ITEMS: usize = 2;
const SOFT_SIGMA: f32 = 1.6;
/// The longest side a softened cover is blurred at. It only stands in, blurred, for a cover
/// still loading, so a copy this small drawn larger looks the same, and costs a fraction of
/// a full decode to blur, hold and upload.
const SOFT_EDGE: u32 = 256;
const SMALL_BYTES: usize = 64 * 1024;
const BIG_BYTES: usize = 256 * 1024;
const MAX_PENDING: usize = 8;
/// How many of the `MAX_PENDING` loads a prefetched cover may take, so a cover on screen always
/// finds a free one.
const PREFETCH_PENDING: usize = MAX_PENDING / 2;
/// How far past each edge of a scrolled region rows are laid out unseen so their covers load
/// before they scroll in, as a share of the region's length.
pub const PREFETCH_REACH: f32 = 0.5;
/// How many covers decode at once. A decode holds the whole source image, so this bounds
/// the transient memory, and running decodes on their own threads keeps those buffers in a
/// couple of malloc arenas rather than one per worker thread.
const DECODERS: usize = 2;
/// How long a condemned cover is held before it is dropped. One redraw of every window
/// is all it takes for anything still on screen to ask for its cover again, and that
/// redraw is already on its way when the batch is condemned.
const REPRIEVE: Duration = Duration::from_millis(250);
/// How many cover palettes are kept. Each one is two colours, so the map costs
/// nothing beside the frames, and holding them past an eviction is what keeps a
/// button its colour while its cover is decoded again.
const TINT_ITEMS: usize = 4096;

type ArtworkKey = (Picture, u32);

/// What the cache draws: a cover, or the ground of a plate, which takes a while to draw as a cover
/// takes a while to load and is kept and let go the same way.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Picture {
    Cover(Resource),
    /// A cover that may play the animation of `fallback` instead when `cover` is a still, as an
    /// album's own art can when a track's own cover cannot animate.
    AnimatedCover {
        cover: Resource,
        fallback: Resource,
    },
    /// The ground of the plate called `name`, on its cover when it has one. Its edge is the width
    /// it is drawn at.
    Ground {
        name: SharedString,
        cover: Option<Resource>,
    },
}

thread_local! {
    /// Set while `prefetch` lays out rows that will not be drawn.
    static PREFETCHING: Cell<bool> = const { Cell::new(false) };
    /// Set when a cover laid out by `prefetch` was not ready yet, so its caller lays it out
    /// again on a later frame.
    static PREFETCH_MISSED: Cell<bool> = const { Cell::new(false) };
    /// Moves whenever a cover lands in the cache or is condemned, so a prefetch that found
    /// every cover ready holds only until the cache changes.
    static EPOCH: Cell<u64> = const { Cell::new(0) };
}

type Job = Box<dyn FnOnce() + Send>;
type Settled = Box<dyn FnOnce(&[bool])>;

#[derive(Clone, Hash)]
struct ArtworkSource {
    picture: Picture,
    edge: u32,
}

type ArtworkResize = fn(&str, u32) -> Option<String>;
type ArtworkOriginal = fn(&str) -> Option<String>;
type Fetched = BoxFuture<'static, Result<Vec<u8>, ImageCacheError>>;

struct ArtworkVariants(ArtworkResize);

impl Global for ArtworkVariants {}

/// Registers a CDN variant selector for artwork that has a known decode size.
pub fn set_artwork_variants(resize: ArtworkResize, cx: &mut App) {
    cx.set_global(ArtworkVariants(resize));
}

struct ArtworkOriginals(ArtworkOriginal);

impl Global for ArtworkOriginals {}

/// Registers the resolver for a cover's unmodified original, fetched when an animated cover is
/// wanted but the sized copy is static. Only the urls the provider handed out are rewritten.
pub fn set_artwork_originals(original: ArtworkOriginal, cx: &mut App) {
    cx.set_global(ArtworkOriginals(original));
}

#[derive(Clone)]
enum ArtworkAssetLoader {}

type ArtworkResourceLoader = AssetLogger<ArtworkAssetLoader>;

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
            Resource::Path(path) => Ok(std::fs::read(path.as_ref())?),
            Resource::Uri(uri) => {
                let mut response = match variant {
                    Some(variant) => {
                        let response = client.get(&variant, ().into(), true).await?;
                        if response.status().is_success() {
                            response
                        } else {
                            client.get(uri.as_ref(), ().into(), true).await?
                        }
                    }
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
struct Decoded {
    image: Arc<RenderImage>,
    palette: CoverPalette,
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
            Picture::AnimatedCover { cover, .. } => load_cover(cover, source.edge, cx).boxed(),
            Picture::Ground { name, cover } => load_ground(name, cover, source.edge, cx).boxed(),
        }
    }
}

/// Loads and decodes the cover at `resource` for drawing at `edge`.
///
/// An animated cover decodes every frame its primary copy holds and returns at once, even when
/// that copy is only a still. The cache then asks in the background for the provider's original
/// or the album's fallback animation and swaps it in when one has more than one frame, so a
/// slow original never keeps the still off screen.
fn load_cover(
    resource: Resource,
    edge: u32,
    cx: &App,
) -> impl std::future::Future<Output = Result<Decoded, ImageCacheError>> + Send + 'static {
    // the app's own drawings are the only vector pictures shown as covers
    let svg_renderer = matches!(resource, Resource::Embedded(_)).then(|| cx.svg_renderer());
    let animated = edge & ANIMATED != 0;
    let variant = cover_variant(&resource, edge, cx);
    let bytes = fetch(resource, variant, cx);

    async move {
        let bytes = bytes.await?;

        let Ok(format) = image::guess_format(&bytes) else {
            // a drawing of a few hundred bytes can overflow the stack or ask for gigabytes, which ends
            // the app wherever it is drawn
            let Some(svg_renderer) = svg_renderer else {
                return Err(ImageCacheError::Asset("the cover is no picture".into()));
            };
            let image = svg_renderer.render_single_frame(&bytes, 1.0)?;
            let palette = of_image(&image);
            return Ok(Decoded { image, palette });
        };
        let frames = on_decoder(move || raster_frames(&bytes, format, edge, animated))
            .await
            .unwrap_or_else(|| Err(ImageCacheError::Asset("artwork decoder stopped".into())))?;
        let image = Arc::new(RenderImage::new(frames));
        let palette = of_image(&image);
        Ok(Decoded { image, palette })
    }
}

/// The address a `cover_variant` or `cover_original` returned, as a resource this file can fetch.
fn uri_resource(url: &str) -> Resource {
    Resource::Uri(SharedUri::from(url.to_owned()))
}

/// The sized copy of `resource` a provider offers for drawing at `edge`, when it is a smaller
/// copy than the cover's own address. A wide cover is never swapped for a square one.
fn cover_variant(resource: &Resource, edge: u32, cx: &App) -> Option<String> {
    let size = edge & !(WIDE | ANIMATED);
    match resource {
        Resource::Uri(uri) if size > 0 && edge & WIDE == 0 => cx
            .try_global::<ArtworkVariants>()
            .and_then(|variants| (variants.0)(uri.as_ref(), size))
            .filter(|variant| variant != uri.as_ref()),
        _ => None,
    }
}

/// The unmodified original of `resource` when the provider registered a resolver for it.
fn cover_original(resource: &Resource, cx: &App) -> Option<String> {
    let Resource::Uri(uri) = resource else {
        return None;
    };
    cx.try_global::<ArtworkOriginals>()
        .and_then(|originals| (originals.0)(uri.as_ref()))
        .filter(|original| original != uri.as_ref())
}

/// The extra requests that may hold an animation for an animated `picture` whose primary copy
/// is a still: the cover's original, then the album's fallback, sized copy first and original
/// second.
fn animation_candidates(picture: &Picture, edge: u32, cx: &App) -> Vec<Fetched> {
    let original = |resource: &Resource| {
        cover_original(resource, cx)
            .map(|original| fetch(uri_resource(&original), None, cx).boxed())
    };
    let mut candidates: Vec<Fetched> = Vec::new();
    match picture {
        Picture::Cover(resource) => candidates.extend(original(resource)),
        Picture::AnimatedCover { cover, fallback } => {
            candidates.extend(original(cover));
            candidates.push(fetch(fallback.clone(), cover_variant(fallback, edge, cx), cx).boxed());
            candidates.extend(original(fallback));
        }
        Picture::Ground { .. } => {}
    }
    candidates
}

/// The frames of a candidate cover as an animation, or none when its bytes are not an image
/// with more than one frame, so a still fallback never replaces the cover the caller already
/// chose.
async fn animation(bytes: Result<Vec<u8>, ImageCacheError>, edge: u32) -> Option<Vec<Frame>> {
    let bytes = bytes.ok()?;
    let format = image::guess_format(&bytes).ok()?;
    on_decoder(move || raster_frames(&bytes, format, edge, true))
        .await
        .and_then(Result::ok)
        .filter(|frames| frames.len() > 1)
}

/// The first candidate whose bytes hold an animation, in the order [`animation_candidates`]
/// lists them.
async fn first_animation(candidates: Vec<Fetched>, edge: u32) -> Option<Vec<Frame>> {
    for candidate in candidates {
        if let Some(frames) = animation(candidate.await, edge).await {
            return Some(frames);
        }
    }
    None
}

/// Draws the ground of the plate called `name`, `width` pixels wide. One whose picture does not
/// load gets the light of its name.
fn load_ground(
    name: SharedString,
    cover: Option<Resource>,
    width: u32,
    cx: &App,
) -> impl std::future::Future<Output = Result<Decoded, ImageCacheError>> + Send + 'static {
    let bytes = cover.map(|cover| fetch(cover, None, cx));

    async move {
        let bytes = match bytes {
            None => None,
            Some(bytes) => bytes
                .await
                .inspect_err(|error| log::debug!("artwork: no picture for {name}: {error}"))
                .ok(),
        };
        on_decoder(move || Decoded {
            image: Arc::new(RenderImage::new(vec![Frame::new(ground::draw(
                &name,
                bytes.as_deref(),
                width,
            ))])),
            palette: CoverPalette::default(),
        })
        .await
        .ok_or_else(|| ImageCacheError::Asset("artwork decoder stopped".into()))
    }
}

/// Runs `decode` on one of the `DECODERS` artwork threads and resolves with its result, or
/// with none when the job died with its thread. A job whose caller stopped waiting is skipped.
fn on_decoder<T: Send + 'static>(
    decode: impl FnOnce() -> T + Send + 'static,
) -> impl std::future::Future<Output = Option<T>> + Send + 'static {
    static QUEUE: OnceLock<mpsc::Sender<Job>> = OnceLock::new();

    let (sender, receiver) = oneshot::channel();
    let job: Job = Box::new(move || {
        if !sender.is_canceled() {
            sender.send(decode()).ok();
        }
    });
    if let Err(mpsc::SendError(job)) = QUEUE.get_or_init(decoders).send(job) {
        job();
    }

    async move { receiver.await.ok() }
}

/// Starts the artwork decode threads and hands back the queue that feeds them. When none
/// could start, the queue refuses every job and `on_decoder` runs it in place.
fn decoders() -> mpsc::Sender<Job> {
    let (sender, receiver) = mpsc::channel::<Job>();
    let receiver = Arc::new(Mutex::new(receiver));
    for index in 0..DECODERS {
        let receiver = receiver.clone();
        let started = std::thread::Builder::new()
            .name(format!("artwork-{index}"))
            .spawn(move || {
                loop {
                    let next = receiver.lock().ok().and_then(|queue| queue.recv().ok());
                    let Some(job) = next else {
                        return;
                    };
                    job();
                }
            });
        if let Err(error) = started {
            log::warn!("artwork: cannot start a decoder: {error}");
        }
    }

    sender
}

fn raster_frames(
    bytes: &[u8],
    format: ImageFormat,
    edge: u32,
    animated: bool,
) -> Result<Vec<Frame>, ImageCacheError> {
    match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
            decoder.set_limits(Limits::default())?;
            affordable(&decoder)?;
            animated_frames(decoder, edge, animated)
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
            if decoder.has_animation() {
                // its frames come out with an alpha channel, which an opaque one does not count
                let (width, height) = decoder.dimensions();
                Limits::default().reserve_buffer(width, height, ColorType::Rgba8)?;
                let _ = decoder.set_background_color(image::Rgba([0, 0, 0, 0]));
                animated_frames(decoder, edge, animated)
            } else {
                static_frame(decoder, edge)
            }
        }
        ImageFormat::Png if animated => {
            // The animated decoder shares these limits for its canvas and every frame it mixes.
            let decoder = PngDecoder::with_limits(Cursor::new(bytes), Limits::default())?;
            if decoder.is_apng()? {
                animated_frames(decoder.apng()?, edge, true)
            } else {
                static_frame(decoder, edge)
            }
        }
        _ => {
            let decoder =
                image::ImageReader::with_format(Cursor::new(bytes), format).into_decoder()?;
            static_frame(decoder, edge)
        }
    }
}

/// Refuses an image that decodes to more than the `image` crate allows by default. A decoder built by
/// hand allocates whatever its header claims before it reads a pixel, and an allocation that fails
/// aborts the app.
pub(crate) fn affordable(decoder: &impl ImageDecoder) -> Result<(), ImageCacheError> {
    Ok(Limits::default().reserve(decoder.total_bytes())?)
}

fn static_frame(mut decoder: impl ImageDecoder, edge: u32) -> Result<Vec<Frame>, ImageCacheError> {
    affordable(&decoder)?;
    // whatever it decodes to, it is held with four channels
    let (width, height) = decoder.dimensions();
    Limits::default().reserve_buffer(width, height, ColorType::Rgba8)?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(vec![Frame::new(artwork_frame(image, edge))])
}

/// The frames of an animation at `edge` a cover may take: every one when `animated`, otherwise
/// only the first still. Playback stops at the first broken frame or once the frames outgrow
/// what an animated cover may hold.
fn animated_frames<'a>(
    decoder: impl AnimationDecoder<'a>,
    edge: u32,
    animated: bool,
) -> Result<Vec<Frame>, ImageCacheError> {
    let mut frames = Vec::new();
    let (mut held, mut worked) = (0_usize, 0_usize);
    for frame in decoder.into_frames() {
        match frame {
            Ok(frame) => {
                let delay = frame.delay();
                worked = worked.saturating_add(frame.buffer().as_raw().len());
                let image = artwork_frame(DynamicImage::ImageRgba8(frame.into_buffer()), edge);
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
fn artwork_frame(image: DynamicImage, edge: u32) -> RgbaImage {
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
                    image,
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
            scaled(image, square, edge, edge, filter)
        }
    };
    let mut image = image.into_rgba8();
    bgra(&mut image);
    image
}

/// Scales the `crop` of `image`, given as left, top, width and height, to `width` by `height`
/// in the image's own pixel format with the SIMD resizer. Alpha is filtered straight, as
/// `imageops` does, so a translucent cover keeps the colours it had. The filter reads only pixels
/// inside the crop, so the margins cut off a non-square cover never bleed into its edges.
pub(crate) fn scaled(
    image: DynamicImage,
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
    let resized = CroppedImage::new(&image, left, top, across, down)
        .map_err(ResizeError::from)
        .and_then(|view| Resizer::new().resize(&view, &mut target, &options));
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

struct Cached {
    value: Result<Arc<RenderImage>, ImageCacheError>,
    bytes: usize,
    used: Instant,
}

/// A softened copy of a cover and when it was last drawn.
struct Soft {
    image: Arc<RenderImage>,
    used: Instant,
}

/// The covers a decoder thread is softening, each under the number of the job that brings it,
/// so each is softened once and a job a `clear` gave up on never settles a later one.
#[derive(Default)]
struct Softening {
    jobs: HashMap<ArtworkKey, u64>,
    /// The number the last job started under, which a clear never takes back.
    last: u64,
}

impl Softening {
    /// Starts a job for `key` and returns its number, or `None` while one is already under way.
    fn start(&mut self, key: &ArtworkKey) -> Option<u64> {
        if self.jobs.contains_key(key) {
            return None;
        }
        self.last += 1;
        self.jobs.insert(key.clone(), self.last);
        Some(self.last)
    }

    /// Whether `job` is the one `key` still waits for, which it then stops waiting for.
    fn finish(&mut self, key: &ArtworkKey, job: u64) -> bool {
        let current = self.jobs.get(key) == Some(&job);
        if current {
            self.jobs.remove(key);
        }
        current
    }

    /// Gives up on every job under way, whatever they bring.
    fn clear(&mut self) {
        self.jobs.clear();
    }
}

/// The decoded covers, with the edges each cover is held at listed apart, so a lookup by
/// cover alone reads that cover's few entries rather than every one in the cache.
#[derive(Default)]
struct Held {
    items: HashMap<ArtworkKey, Cached>,
    edges: HashMap<Picture, Vec<u32>>,
    bytes: usize,
}

impl Held {
    fn len(&self) -> usize {
        self.items.len()
    }

    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn contains(&self, key: &ArtworkKey) -> bool {
        self.items.contains_key(key)
    }

    /// Whether any decode of `picture` is held, at whatever edge.
    fn holds_cover(&self, picture: &Picture) -> bool {
        self.edges.contains_key(picture)
    }

    fn get_mut(&mut self, key: &ArtworkKey) -> Option<&mut Cached> {
        self.items.get_mut(key)
    }

    fn insert(&mut self, key: ArtworkKey, cached: Cached) -> Option<Cached> {
        self.bytes = self.bytes.saturating_add(cached.bytes);
        let (resource, edge) = (key.0.clone(), key.1);
        let replaced = self.items.insert(key, cached);
        match &replaced {
            Some(replaced) => self.bytes = self.bytes.saturating_sub(replaced.bytes),
            None => self.edges.entry(resource).or_default().push(edge),
        }
        replaced
    }

    fn remove(&mut self, key: &ArtworkKey) -> Option<Cached> {
        let cached = self.items.remove(key)?;
        self.bytes = self.bytes.saturating_sub(cached.bytes);
        if let Some(edges) = self.edges.get_mut(&key.0) {
            edges.retain(|edge| *edge != key.1);
            if edges.is_empty() {
                self.edges.remove(&key.0);
            }
        }
        Some(cached)
    }

    /// Takes every cover out, leaving the cache empty.
    fn drain(&mut self) -> impl Iterator<Item = (ArtworkKey, Cached)> + '_ {
        self.edges.clear();
        self.bytes = 0;
        self.items.drain()
    }

    /// The edge of the largest decode of `resource` that loaded and can stand in for one at
    /// `edge`.
    fn stand_in(&self, resource: &Picture, edge: u32) -> Option<u32> {
        self.edges
            .get(resource)?
            .iter()
            .copied()
            .filter(|held| {
                near(*held, edge)
                    && self
                        .items
                        .get(&(resource.clone(), *held))
                        .is_some_and(|cached| cached.value.is_ok())
            })
            .max()
    }

    /// The least recently drawn covers to let go, oldest first, until no more than `items` are
    /// left and they take no more than `bytes`. The newest one always stays.
    fn overflow(&self, bytes: usize, items: usize) -> Vec<ArtworkKey> {
        let mut ages: Vec<(Instant, &ArtworkKey, usize)> = self
            .items
            .iter()
            .map(|(key, cached)| (cached.used, key, cached.bytes))
            .collect();
        ages.sort_unstable_by_key(|(used, _, _)| *used);
        let (mut total, mut left) = (self.bytes, ages.len());
        let mut stale = Vec::new();
        for (_, key, size) in ages {
            if left <= 1 || (total <= bytes && left <= items) {
                break;
            }
            stale.push(key.clone());
            total = total.saturating_sub(size);
            left -= 1;
        }
        stale
    }

    fn count(&self, range: impl std::ops::RangeBounds<usize>) -> usize {
        self.items
            .values()
            .filter(|cached| range.contains(&cached.bytes))
            .count()
    }
}

struct ArtworkCache {
    held: Held,
    /// Covers taken out of `held` and kept alive until the windows have redrawn once. See
    /// `condemn`.
    condemned: HashMap<ArtworkKey, Cached>,
    condemned_soft: Vec<Arc<RenderImage>>,
    condemned_at: Option<Instant>,
    pending: HashMap<ArtworkKey, Instant>,
    /// Animated covers whose still has landed and whose optional animation is still being
    /// looked for, each under the number of the job that looks for it.
    upgrading: HashMap<ArtworkKey, u64>,
    upgrades: u64,
    soft: HashMap<ArtworkKey, Soft>,
    softening: Softening,
    /// The palette of every cover decoded this run, kept apart from the frames
    /// so an eviction never costs a button its colour.
    tints: HashMap<Picture, CoverPalette>,
    /// The size in bytes of the largest window a cover was drawn in, which sets the budget.
    screen: usize,
    /// Whether a timer is set to release the condemned covers, and whether the slower sweep
    /// runs. Each is set only while it has something to do, so neither wakes an idle app, or one
    /// closed to the tray.
    flushing: bool,
    sweeping: bool,
    this: WeakEntity<Self>,
}

struct Installed(Entity<ArtworkCache>);

impl Global for Installed {}

impl ArtworkCache {
    fn new(this: WeakEntity<Self>) -> Self {
        Self {
            held: Held::default(),
            condemned: HashMap::new(),
            condemned_soft: Vec::new(),
            condemned_at: None,
            pending: HashMap::new(),
            upgrading: HashMap::new(),
            upgrades: 0,
            soft: HashMap::new(),
            softening: Softening::default(),
            tints: HashMap::new(),
            screen: 0,
            flushing: false,
            sweeping: false,
            this,
        }
    }

    fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let cache = cx.new(|cx| Self::new(cx.weak_entity()));
            cx.set_global(Installed(cache));
        }
        cx.global::<Installed>().0.clone()
    }

    fn insert(
        &mut self,
        resource: ArtworkKey,
        decoded: Result<Decoded, ImageCacheError>,
        cx: &mut App,
    ) {
        if let Ok(decoded) = &decoded
            && !self.tints.contains_key(&resource.0)
        {
            self.trim_tints();
            self.tints.insert(resource.0.clone(), decoded.palette);
        }
        let value = decoded.map(|decoded| decoded.image);
        let still = value.as_ref().is_ok_and(|image| image.frame_count() == 1);
        let candidates = match still && resource.1 & ANIMATED != 0 {
            true => animation_candidates(&resource.0, resource.1, cx),
            false => Vec::new(),
        };
        let bytes = value.as_ref().map_or(0, |image| image_bytes(image));
        advance_epoch();
        self.held.insert(
            resource.clone(),
            Cached {
                value,
                bytes,
                used: Instant::now(),
            },
        );
        if !candidates.is_empty() {
            self.upgrade(resource, candidates, cx);
        }

        self.trim(cx);
        self.arm_sweep(cx);
    }

    /// Looks in the background for an animation to replace the still just stored under `key`,
    /// leaving the still on screen until one arrives.
    fn upgrade(&mut self, key: ArtworkKey, candidates: Vec<Fetched>, cx: &mut App) {
        if self.upgrading.contains_key(&key) {
            return;
        }
        self.upgrades = self.upgrades.wrapping_add(1);
        let job = self.upgrades;
        self.upgrading.insert(key.clone(), job);
        let edge = key.1;
        let this = self.this.clone();
        cx.spawn(async move |cx| {
            let frames = first_animation(candidates, edge).await;
            this.update(cx, |this, cx| this.upgraded(key, job, frames, cx))
                .ok();
        })
        .detach();
    }

    /// Swaps in the animation found for the still under `key`, when the cache still waits for
    /// this job and still holds the cover. A cover that found no animation, was condemned, or
    /// whose cache was cleared keeps what it already showed.
    fn upgraded(&mut self, key: ArtworkKey, job: u64, frames: Option<Vec<Frame>>, cx: &mut App) {
        if self.upgrading.get(&key) != Some(&job) {
            return;
        }
        self.upgrading.remove(&key);
        let Some(frames) = frames else {
            return;
        };
        if !self.held.contains(&key) {
            return;
        }
        let image = Arc::new(RenderImage::new(frames));
        let palette = of_image(&image);
        let bytes = image_bytes(&image);
        let previous = self.held.insert(
            key.clone(),
            Cached {
                value: Ok(image),
                bytes,
                used: Instant::now(),
            },
        );
        self.tints.insert(key.0, palette);
        advance_epoch();
        if let Some(Cached {
            value: Ok(previous),
            ..
        }) = previous
        {
            cx.drop_image(previous, None);
        }
        self.trim(cx);
        self.arm_sweep(cx);
        cx.refresh_windows();
    }

    /// Drops the palettes of covers no longer held, once the map has grown past
    /// its cap. Scrolling through more art than that pays one pass.
    fn trim_tints(&mut self) {
        if self.tints.len() < TINT_ITEMS {
            return;
        }
        let held = &self.held;
        self.tints.retain(|resource, _| held.holds_cover(resource));
    }

    /// Takes a cover out of the cache without dropping it. Dropping one frees its tile in
    /// the GPU atlas, and a view whose layout was cached redraws from the primitives it
    /// recorded last frame, so a cover still shown there would be painted with whatever art
    /// took its tile over. A condemned cover keeps its frames until `flush`, and `load_at`
    /// takes it back the moment anything asks for it again.
    fn condemn(&mut self, resource: &ArtworkKey) {
        let Some(cached) = self.held.remove(resource) else {
            return;
        };
        advance_epoch();
        self.condemned.insert(resource.clone(), cached);
    }

    /// Starts the reprieve of what was just condemned: every window redraws, and whatever none
    /// of them asks for again before the reprieve runs out is released. The timer runs only
    /// while something waits on it.
    fn reprieve(&mut self, cx: &mut App) {
        self.condemned_at = Some(Instant::now());
        cx.refresh_windows();
        if self.flushing {
            return;
        }
        self.flushing = true;
        let this = self.this.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(REPRIEVE).await;
                let waiting = this.update(cx, |this, cx| {
                    this.flush(cx);
                    this.flushing = this.condemned_at.is_some();
                    this.flushing
                });
                if !waiting.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Sweeps the cache every `SWEEP` while it holds or waits on anything, and stops once it is
    /// empty.
    fn arm_sweep(&mut self, cx: &mut App) {
        if self.sweeping {
            return;
        }
        self.sweeping = true;
        let this = self.this.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(SWEEP).await;
                let busy = this.update(cx, |this, cx| {
                    this.sweep(cx);
                    this.sweeping = this.busy();
                    this.sweeping
                });
                if !busy.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Whether the cache holds or waits on anything a sweep could let go of.
    fn busy(&self) -> bool {
        !self.held.is_empty() || !self.pending.is_empty() || !self.soft.is_empty()
    }

    /// What the cache trims back to: `CACHE_BYTES`, or one screenful of the largest window and
    /// its prefetched reach when that is more.
    fn budget(&self) -> usize {
        let reach = (self.screen as f32 * PREFETCH_REACH * 2.) as usize;
        CACHE_BYTES.max(self.screen + reach)
    }

    /// Condemns the least recently drawn covers until the cache is back inside its budget,
    /// then asks every window to redraw. The redraw is what makes the condemned batch safe
    /// to drop: it rebuilds every cached view, so nothing is replayed from last frame's
    /// primitives and everything still on screen asks for its cover again.
    fn trim(&mut self, cx: &mut App) {
        let budget = self.budget();
        if self.held.bytes <= budget + budget / 2 && self.held.len() <= CACHE_ITEMS {
            return;
        }
        let stale = self.held.overflow(budget, CACHE_ITEMS);
        if stale.is_empty() {
            return;
        }
        for resource in &stale {
            self.condemn(resource);
        }
        self.reprieve(cx);
    }

    /// Drops every cover still condemned once the redraw that `trim` asked for has been and
    /// gone. Whatever is left here was on no screen through a full rebuild of every view.
    fn flush(&mut self, cx: &mut App) {
        if self.condemned_at.is_none_or(|at| at.elapsed() < REPRIEVE) {
            return;
        }
        self.release(cx);
    }

    /// Drops every condemned cover now: its frames, its tiles in the GPU atlas and the copy
    /// the asset cache keeps.
    fn release(&mut self, cx: &mut App) {
        self.condemned_at = None;
        for (resource, cached) in std::mem::take(&mut self.condemned) {
            cx.remove_asset::<ArtworkResourceLoader>(&ArtworkSource {
                picture: resource.0,
                edge: resource.1,
            });
            if let Ok(image) = cached.value {
                cx.drop_image(image, None);
            }
        }
        for image in std::mem::take(&mut self.condemned_soft) {
            cx.drop_image(image, None);
        }
    }

    /// Lets go of every decoded cover and softened copy at once, keeping only the palettes, for
    /// an app with no window left to draw them in. Nothing is left to replay a frame, so
    /// nothing needs a reprieve.
    fn clear(&mut self, cx: &mut App) {
        for (picture, edge) in std::mem::take(&mut self.pending).into_keys() {
            cx.remove_asset::<ArtworkResourceLoader>(&ArtworkSource { picture, edge });
        }
        self.condemned.extend(self.held.drain());
        self.condemned_soft
            .extend(self.soft.drain().map(|(_, soft)| soft.image));
        self.softening.clear();
        self.upgrading.clear();
        advance_epoch();
        self.release(cx);
    }

    /// The softened copy of the cover at `resource` and `edge`, once one is made.
    fn prepared(&mut self, resource: &Picture, edge: u32, soft: bool) -> Option<Arc<RenderImage>> {
        if !soft {
            return None;
        }
        let soft = self.soft.get_mut(&(resource.clone(), edge))?;
        soft.used = Instant::now();
        Some(soft.image.clone())
    }

    /// Returns the image to draw, or none while a decoder thread prepares its softened copy.
    fn prepare(
        &mut self,
        resource: &Picture,
        edge: u32,
        soft: bool,
        image: Arc<RenderImage>,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        if !soft {
            return Some(image);
        }
        let key = (resource.clone(), edge);
        let job = self.softening.start(&key)?;
        let sharp = image.clone();
        let softening = on_decoder(move || blurred(&image));
        let this = self.this.clone();
        cx.spawn(async move |cx| {
            let softened = softening.await.flatten().unwrap_or(sharp);
            this.update(cx, |this, cx| this.softened(key, job, softened, cx))
                .ok();
        })
        .detach();
        None
    }

    /// Stores the softened copy, or the sharp cover when the blur failed, and redraws if the
    /// cache still expects it from this `job`.
    fn softened(&mut self, key: ArtworkKey, job: u64, image: Arc<RenderImage>, cx: &mut App) {
        if !self.softening.finish(&key, job) {
            return;
        }
        advance_epoch();
        match self.soft.len() >= SOFT_ITEMS {
            true => {
                self.condemned_soft
                    .extend(self.soft.drain().map(|(_, soft)| soft.image));
                self.reprieve(cx);
            }
            false => cx.refresh_windows(),
        }
        self.soft.insert(
            key,
            Soft {
                image,
                used: Instant::now(),
            },
        );
        self.arm_sweep(cx);
    }

    fn sweep(&mut self, cx: &mut App) {
        if cx.windows().is_empty() {
            self.clear(cx);
            return;
        }
        let held = self.held.len();
        let abandoned: Vec<ArtworkKey> = self
            .pending
            .iter()
            .filter(|(_, started)| started.elapsed() > ORPHAN)
            .map(|(resource, _)| resource.clone())
            .collect();

        for resource in &abandoned {
            self.pending.remove(resource);
            cx.remove_asset::<ArtworkResourceLoader>(&ArtworkSource {
                picture: resource.0.clone(),
                edge: resource.1,
            });
        }

        let mut ages: Vec<(ArtworkKey, Instant, usize)> = self
            .held
            .items
            .iter()
            .map(|(resource, cached)| (resource.clone(), cached.used, cached.bytes))
            .collect();
        ages.sort_unstable_by_key(|(_, used, _)| *used);

        let idle = ages
            .iter()
            .filter(|(_, used, _)| used.elapsed() > IDLE)
            .count();
        let protected = ages.len().saturating_sub(KEEP_ITEMS);
        let budget = self.budget();
        let mut bytes = self.held.bytes;
        let mut stale = Vec::new();

        for (index, (resource, used, size)) in ages.iter().enumerate() {
            if index >= protected || used.elapsed() <= GRACE {
                break;
            }
            if bytes <= budget && used.elapsed() <= IDLE {
                break;
            }
            stale.push(resource.clone());
            bytes = bytes.saturating_sub(*size);
        }

        for resource in &stale {
            self.condemn(resource);
        }
        let faded: Vec<ArtworkKey> = self
            .soft
            .iter()
            .filter(|(_, soft)| soft.used.elapsed() > IDLE)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &faded {
            if let Some(soft) = self.soft.remove(key) {
                self.condemned_soft.push(soft.image);
            }
        }
        if !stale.is_empty() || !faded.is_empty() {
            self.reprieve(cx);
        }

        let tiny = self.held.count(..SMALL_BYTES);
        let small = self.held.count(SMALL_BYTES..BIG_BYTES);
        let big = self.held.count(BIG_BYTES..);

        log::debug!(
            "artwork: {} held / {} KiB, dropped {}, idle {idle}, abandoned {}, waiting {}, soft {}, sizes {tiny}/{small}/{big}",
            self.held.len(),
            self.held.bytes / 1024,
            held - self.held.len(),
            abandoned.len(),
            self.pending.len(),
            self.soft.len()
        );
    }
}

impl ImageCache for ArtworkCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        self.load_at(&Picture::Cover(resource.clone()), 0, window, cx)
    }
}

impl ArtworkCache {
    fn reap_pending(&mut self, window: &mut Window, cx: &mut App) {
        let pending: Vec<ArtworkKey> = self.pending.keys().cloned().collect();
        for key in pending {
            let source = ArtworkSource {
                picture: key.0.clone(),
                edge: key.1,
            };
            let Some(value) = window.use_asset::<ArtworkResourceLoader>(&source, cx) else {
                continue;
            };
            self.pending.remove(&key);
            self.insert(key, value, cx);
        }
    }

    fn load_at(
        &mut self,
        resource: &Picture,
        edge: u32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = (resource.clone(), edge);
        if let Some(cached) = self.held.get_mut(&key) {
            cached.used = Instant::now();
            return Some(cached.value.clone());
        }
        // Still on screen after all, so it goes back in the cache rather than being dropped.
        if let Some(mut cached) = self.condemned.remove(&key) {
            cached.used = Instant::now();
            let value = cached.value.clone();
            self.held.insert(key, cached);
            return Some(value);
        }
        let viewport = window.viewport_size();
        let scale = window.scale_factor();
        let screen =
            (viewport.width.as_f32() * viewport.height.as_f32() * scale * scale) as usize * 4;
        self.screen = self.screen.max(screen);

        let room = match PREFETCHING.get() {
            true => PREFETCH_PENDING,
            false => MAX_PENDING,
        };
        if !self.pending.contains_key(&key) && self.pending.len() >= room {
            self.reap_pending(window, cx);
            if self.pending.len() >= room {
                return None;
            }
        }

        let source = ArtworkSource {
            picture: resource.clone(),
            edge,
        };
        let Some(value) = window.use_asset::<ArtworkResourceLoader>(&source, cx) else {
            self.pending.insert(key, Instant::now());
            self.arm_sweep(cx);
            return None;
        };

        let image = value.clone().map(|decoded| decoded.image);
        self.pending.remove(&key);
        self.insert(key, value, cx);
        Some(image)
    }

    /// Whether a cover at `edge` can be drawn without waiting on a load, counting a failed load,
    /// which draws the placeholder, and a stand-in at a nearby edge.
    fn holds(&self, resource: &Picture, edge: u32, soft: bool) -> bool {
        let key = (resource.clone(), edge);
        match soft {
            true => {
                self.soft.contains_key(&key)
                    || self
                        .held
                        .items
                        .get(&key)
                        .or_else(|| self.condemned.get(&key))
                        .is_some_and(|cached| cached.value.is_err())
            }
            false => {
                self.held.contains(&key)
                    || self.condemned.contains_key(&key)
                    || self.held.stand_in(resource, edge).is_some()
            }
        }
    }

    /// The picture a cover at `edge` is drawn from now, or none while it loads or after it failed.
    fn drawn(&self, resource: &Picture, edge: u32, soft: bool) -> Option<&RenderImage> {
        let key = (resource.clone(), edge);
        if soft {
            return self.soft.get(&key).map(|soft| &*soft.image);
        }
        let edge = match self.held.contains(&key) {
            true => edge,
            false => self.held.stand_in(resource, edge)?,
        };
        let cached = self.held.items.get(&(key.0, edge))?;
        cached.value.as_deref().ok()
    }

    /// The largest decode the cache holds of the same cover at no less than half of `edge`, to
    /// draw while the one at `edge` loads. A resize that moves a cover to the next edge step
    /// keeps it on screen instead of flashing the skeleton.
    fn stand_in(&mut self, resource: &Picture, edge: u32) -> Option<Arc<RenderImage>> {
        let held = self.held.stand_in(resource, edge)?;
        let cached = self.held.get_mut(&(resource.clone(), held))?;
        cached.used = Instant::now();
        cached.value.clone().ok()
    }
}

/// A softened copy of every frame of `image`, scaled down to `SOFT_EDGE` before it is blurred.
/// Runs on a decoder thread.
fn blurred(image: &RenderImage) -> Option<Arc<RenderImage>> {
    let frames: Vec<Frame> = (0..image.frame_count())
        .filter_map(|index| {
            let size = image.size(index);
            let width = size.width.0.max(0) as u32;
            let height = size.height.0.max(0) as u32;
            let bytes = image.as_bytes(index)?.to_vec();
            let whole = RgbaImage::from_raw(width, height, bytes)?;

            Some(Frame::from_parts(
                imageops::fast_blur(&shrunk(whole, SOFT_EDGE), SOFT_SIGMA),
                0,
                0,
                image::Delay::from_saturating_duration(image.frame_duration(index)),
            ))
        })
        .collect();
    if frames.len() != image.frame_count() {
        return None;
    }

    Some(Arc::new(RenderImage::new(frames)))
}

/// `image` scaled down to fit `edge` on its longer side, or as it is when it already fits.
fn shrunk(image: RgbaImage, edge: u32) -> RgbaImage {
    let (width, height) = image.dimensions();
    let longer = width.max(height);
    if longer <= edge {
        return image;
    }
    let fit = |side: u32| ((u64::from(side) * u64::from(edge)) / u64::from(longer)).max(1) as u32;
    let whole = [0, 0, width, height];
    scaled(
        DynamicImage::ImageRgba8(image),
        whole,
        fit(width),
        fit(height),
        FilterType::Bilinear,
    )
    .into_rgba8()
}

/// The edge a cover drawn at `size` is decoded at: its physical size rounded up to the next
/// `EDGE_STEP`, so nearby sizes share one decode, and never past `MAX_SAMPLE_EDGE`.
fn sample_edge(size: Pixels, window: &Window) -> u32 {
    let physical = ((size / px(1.)) * window.scale_factor()).ceil().max(1.) as u32;
    physical.next_multiple_of(EDGE_STEP).min(MAX_SAMPLE_EDGE)
}

/// Whether a decode at `held` may stand in for one at `edge`: the same shape, square or wide,
/// and the same still or animated mode, at no less than half the size.
fn near(held: u32, edge: u32) -> bool {
    let flags = WIDE | ANIMATED;
    held & flags == edge & flags && held & !flags >= (edge & !flags) / 2
}

pub(crate) fn resource(url: impl Into<SharedString>) -> Resource {
    let url = url.into();
    match url.strip_prefix(FILE_PREFIX) {
        Some(path) => Resource::Path(Arc::from(Path::new(path))),
        None => Resource::Uri(SharedUri::from(url)),
    }
}

/// The palette of a cover the artwork cache has already decoded, or none while
/// it has not been drawn yet. Nothing is decoded here, so the colours land on
/// the frame the cover appears and never before it.
pub fn cover_palette(url: &str, cx: &App) -> Option<CoverPalette> {
    let installed = cx.try_global::<Installed>()?;
    let cover = Picture::Cover(resource(url.to_owned()));

    installed.0.read(cx).tints.get(&cover).copied()
}

/// The palette of the cover at `url` without keeping its pixels. A cover the cache has
/// drawn answers from its stored palette, and any other is decoded at `PALETTE_EDGE`,
/// which is plenty for a hue count and costs a fraction of the full-size frame.
pub(crate) fn sample_palette(url: SharedString, cx: &mut App) -> Task<CoverPalette> {
    if let Some(palette) = cover_palette(&url, cx) {
        return Task::ready(palette);
    }
    let load = load_cover(resource(url), PALETTE_EDGE, cx);

    cx.background_spawn(async move {
        load.await
            .map(|decoded| decoded.palette)
            .unwrap_or_default()
    })
}

pub fn artwork_usage(cx: &App) -> Option<(usize, usize)> {
    let installed = cx.try_global::<Installed>()?;
    let cache = installed.0.read(cx);
    let soft_bytes: usize = cache
        .soft
        .values()
        .map(|soft| image_bytes(&soft.image))
        .sum();
    Some((
        cache.held.len() + cache.soft.len(),
        cache.held.bytes + soft_bytes,
    ))
}

/// Drops every decoded cover with its tiles in the GPU atlas, and every softened copy, keeping
/// only the cover palettes. For when the last window closes and Sonora stays in the tray: the
/// covers decode again from the disk cache when a window opens.
pub fn clear_artwork_cache(cx: &mut App) {
    let Some(installed) = cx.try_global::<Installed>() else {
        return;
    };
    let cache = installed.0.clone();
    cache.update(cx, |cache, cx| cache.clear(cx));
}

/// Lays out `element` without drawing it, so the covers inside start loading before it
/// scrolls into view. Those loads take at most `PREFETCH_PENDING` of the slots, so a cover
/// already on screen never waits behind one that is not. Answers whether every cover it asked
/// for was ready, in which case laying it out again gains nothing until [`artwork_epoch`]
/// moves.
pub fn prefetch(mut element: AnyElement, window: &mut Window, cx: &mut App) -> bool {
    let outer = PREFETCHING.replace(true);
    let missed = PREFETCH_MISSED.replace(false);
    element.request_layout(window, cx);
    PREFETCHING.set(outer);
    let ready = !PREFETCH_MISSED.get();
    PREFETCH_MISSED.set(missed || !ready);
    ready
}

/// The ground of the plate called `name`, on the picture at `cover` when it has one, for drawing
/// `width` pixels wide. Until that width is drawn it answers one of about the same size to stretch,
/// and nothing when there is none.
pub(crate) fn plate_ground(
    name: &SharedString,
    cover: Option<&str>,
    width: u32,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let picture = Picture::Ground {
        name: name.clone(),
        cover: cover.map(|cover| resource(cover.to_owned())),
    };
    let width = width.clamp(1, MAX_SAMPLE_EDGE);
    let cache = ArtworkCache::entity(cx);
    cache.update(cx, |cache, cx| {
        match cache.load_at(&picture, width, window, cx) {
            Some(drawn) => drawn.ok(),
            None => {
                if PREFETCHING.get() {
                    PREFETCH_MISSED.set(true);
                }
                cache.stand_in(&picture, width)
            }
        }
    })
}

/// Counts the changes to the cover cache. A prefetch that found every cover ready under one
/// count finds them ready again under the same count, so it can be left out until it moves.
pub(crate) fn artwork_epoch() -> u64 {
    EPOCH.get()
}

fn advance_epoch() {
    EPOCH.set(EPOCH.get().wrapping_add(1));
}

/// Whether `prefetch` is laying out what is being built, which will not be drawn. An element
/// that draws a view through `cached` has to render it plainly then, since a cached view is
/// laid out without rendering and so would load no covers.
pub fn prefetching() -> bool {
    PREFETCHING.get()
}

/// Rows just past the edge of a list, laid out with `prefetch` while the list is, so their
/// covers are loading when they scroll in. It takes no room and draws nothing.
pub struct Prefetch {
    rows: Vec<AnyElement>,
    settled: Option<Settled>,
}

impl Prefetch {
    pub fn new(rows: impl IntoIterator<Item = AnyElement>) -> Self {
        Self {
            rows: rows.into_iter().collect(),
            settled: None,
        }
    }

    /// Tells `settled` once the rows are laid out whether every cover each of them asked for
    /// was ready, as [`prefetch`] answers it, in the order the rows were given.
    pub fn on_settled(mut self, settled: impl FnOnce(&[bool]) + 'static) -> Self {
        self.settled = Some(Box::new(settled));
        self
    }
}

impl Element for Prefetch {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let ready: Vec<bool> = self
            .rows
            .drain(..)
            .map(|row| prefetch(row, window, cx))
            .collect();
        if let Some(settled) = self.settled.take() {
            settled(&ready);
        }
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };

        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

fn image_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .filter_map(|frame| image.as_bytes(frame))
        .fold(0, |bytes, frame| bytes.saturating_add(frame.len()))
}

#[derive(IntoElement)]
pub struct Avatar {
    art: Artwork,
}

impl Avatar {
    #[track_caller]
    pub fn new(url: Option<impl Into<SharedString>>) -> Self {
        Self {
            art: Artwork::new(url).circle().flex_none(),
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.art = self.art.size(size);
        self
    }

    pub fn fallback(mut self, icon: impl Into<SharedString>) -> Self {
        self.art = self.art.fallback(icon);
        self
    }
}

impl Styled for Avatar {
    fn style(&mut self) -> &mut StyleRefinement {
        self.art.style()
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        self.art
    }
}

#[derive(IntoElement)]
pub struct Artwork {
    url: Option<SharedString>,
    size: Pixels,
    /// The height of a wide image, which is `size` wide. None keeps the square.
    tall: Option<Pixels>,
    circle: bool,
    radius: Option<Pixels>,
    fallback: SharedString,
    accent: bool,
    soft: bool,
    animated: bool,
    /// A second cover whose animation plays when `url` is a still, such as an album's own art
    /// beside a track's still cover.
    animated_fallback: Option<SharedString>,
    overlay: bool,
    /// Whether the cover goes without the thin outline along its edge.
    bare: bool,
    fit: ObjectFit,
    /// The size the image is decoded for, when it differs from the size it is drawn at.
    sample: Option<Pixels>,
    interactivity: Interactivity,
}

impl Artwork {
    #[track_caller]
    pub fn new(url: Option<impl Into<SharedString>>) -> Self {
        Self {
            url: url.map(Into::into),
            size: px(28.),
            tall: None,
            circle: false,
            radius: None,
            soft: false,
            animated: false,
            animated_fallback: None,
            overlay: false,
            bare: false,
            fallback: FALLBACK_ICON.into(),
            accent: false,
            fit: ObjectFit::Cover,
            sample: None,
            interactivity: Interactivity::new(),
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.interactivity.element_id = Some(id.into());
        self
    }

    /// Draws the image `size` wide and `height` tall, keeping its own aspect and covering the
    /// box instead of cropping it to a square first. Meant for banners.
    pub fn wide(mut self, height: Pixels) -> Self {
        self.tall = Some(height);
        self
    }

    pub fn circle(mut self) -> Self {
        self.circle = true;
        self
    }

    pub fn corner_radius(mut self, radius: Pixels) -> Self {
        self.radius = Some(radius);
        self
    }

    pub fn fallback(mut self, icon: impl Into<SharedString>) -> Self {
        self.fallback = icon.into();
        self
    }

    pub fn soft(mut self, soft: bool) -> Self {
        self.soft = soft;
        self
    }

    /// Plays every frame of an animated cover. Off by default, so a still cover stays a still
    /// and a list never animates. A still server copy of an animated cover is replaced by the
    /// original when the provider can name one.
    pub fn animated(mut self, animated: bool) -> Self {
        self.animated = animated;
        self
    }

    /// Plays the animation of `fallback` when the cover at `url` is a still, as an album's own
    /// animated cover can stand in for a track's still cover. A cover that animates itself keeps
    /// its own frames, and nothing is fetched when `animated` is off.
    pub fn animated_fallback(mut self, fallback: impl Into<SharedString>) -> Self {
        self.animated_fallback = Some(fallback.into());
        self
    }

    /// Keeps the whole image inside the square instead of cropping it to fill, for art whose
    /// edges matter, as in the full-size cover view.
    pub fn contain(mut self) -> Self {
        self.fit = ObjectFit::Contain;
        self
    }

    /// Decodes the image for drawing at `size` and stretches that decode to the drawn size, so a
    /// large copy can reuse the decode a smaller one already holds while its own loads.
    pub fn sampled_at(mut self, size: Pixels) -> Self {
        self.sample = Some(size);
        self
    }

    /// Whether the artwork cache holds `url` decoded for drawing at `size`, or near enough to
    /// stand in for it, for an overlay that fades in only once it has something to show.
    pub fn decoded(url: &str, size: Pixels, window: &Window, cx: &mut App) -> bool {
        Self::decoded_with(url, size, false, window, cx)
    }

    /// The same check for a cover drawn with [`Artwork::animated`], which is held apart from its
    /// still copy.
    pub fn decoded_animated(url: &str, size: Pixels, window: &Window, cx: &mut App) -> bool {
        Self::decoded_with(url, size, true, window, cx)
    }

    fn decoded_with(
        url: &str,
        size: Pixels,
        animated: bool,
        window: &Window,
        cx: &mut App,
    ) -> bool {
        let cache = ArtworkCache::entity(cx);
        let edge = sample_edge(snapped(size, window), window)
            | match animated {
                true => ANIMATED,
                false => 0,
            };
        cache
            .read(cx)
            .holds(&Picture::Cover(resource(url.to_owned())), edge, false)
    }

    /// Draws nothing while the image loads or after it fails, for a cover stacked over another
    /// that already shows, so neither the skeleton nor the placeholder hides it.
    pub fn overlay(mut self) -> Self {
        self.overlay = true;
        self
    }

    /// Leaves out the thin outline that sets a cover off from a page of its own colour, for a
    /// picture that is part of a ground or of a mock of another app.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    pub fn accent(mut self) -> Self {
        self.accent = true;
        self
    }
}

impl Styled for Artwork {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.interactivity.base_style
    }
}

impl InteractiveElement for Artwork {
    fn interactivity(&mut self) -> &mut Interactivity {
        &mut self.interactivity
    }
}

impl RenderOnce for Artwork {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            url,
            size,
            tall,
            circle,
            radius,
            fallback,
            accent,
            soft,
            animated,
            animated_fallback,
            overlay,
            bare,
            fit,
            sample,
            interactivity,
        } = self;
        let theme = *cx.theme();
        let muted = theme.muted_foreground;
        let glyph = match accent {
            true => legible(theme.primary, theme.background),
            false => muted.opacity(0.5),
        };
        let size = snapped(size, window);
        let wide = tall.is_some();
        let bare = bare || wide;
        let tall = tall.map_or(size, |tall| snapped(tall, window));
        let rounded = match (circle, radius) {
            (true, _) => size / 2.,
            (false, Some(radius)) => radius,
            (false, None) => theme.cover_radius(size),
        };
        let placeholder = {
            let fallback = fallback.clone();
            move || match overlay {
                true => div().w(size).h(tall).into_any_element(),
                false => {
                    blank(size, tall, rounded, muted, glyph, fallback.clone()).into_any_element()
                }
            }
        };

        match url {
            Some(url) => {
                let cache = ArtworkCache::entity(cx);
                let resource = match (animated, animated_fallback) {
                    (true, Some(fallback)) => Picture::AnimatedCover {
                        cover: resource(url.clone()),
                        fallback: resource(fallback),
                    },
                    _ => Picture::Cover(resource(url.clone())),
                };
                let sampled = sample.map_or(size, |sample| snapped(sample, window));
                let edge = sample_edge(sampled, window)
                    | match wide {
                        true => WIDE,
                        false => 0,
                    }
                    | match animated {
                        true => ANIMATED,
                        false => 0,
                    };
                if PREFETCHING.get() {
                    let loaded =
                        cache.update(cx, |cache, cx| cache.load_at(&resource, edge, window, cx));
                    if loaded.is_none() {
                        PREFETCH_MISSED.set(true);
                    }
                    return div().w(size).h(tall).into_any_element();
                }
                // Drawn at once rather than after `img`'s loading delay, and under the cover,
                // so a cover that lands mid-pulse simply covers it.
                let waiting = !overlay && !cache.read(cx).holds(&resource, edge, soft);
                let whole = matches!(fit, ObjectFit::Contain);
                let outlined = {
                    let (cache, resource) = (cache.clone(), resource.clone());
                    move |cx: &App| {
                        let cache = cache.read(cx);
                        match cache.drawn(&resource, edge, soft) {
                            // One kept whole may not reach the edges of its square.
                            Some(image) if whole => {
                                let size = image.size(0);
                                size.width == size.height
                            }
                            Some(_) => true,
                            None => !overlay && cache.holds(&resource, edge, soft),
                        }
                    }
                };
                let source = ImageSource::Custom(Arc::new({
                    let cache = cache.clone();
                    move |window, cx| {
                        if let Some(prepared) =
                            cache.update(cx, |cache, _| cache.prepared(&resource, edge, soft))
                        {
                            return Some(Ok(prepared));
                        }
                        let Some(loaded) = cache
                            .update(cx, |cache, cx| cache.load_at(&resource, edge, window, cx))
                        else {
                            return match soft {
                                true => None,
                                false => cache
                                    .update(cx, |cache, _| cache.stand_in(&resource, edge))
                                    .map(Ok),
                            };
                        };
                        match loaded {
                            Ok(image) => cache
                                .update(cx, |cache, cx| {
                                    cache.prepare(&resource, edge, soft, image, cx)
                                })
                                .map(Ok),
                            Err(error) => Some(Err(error)),
                        }
                    }
                }));
                refined(
                    div()
                        .relative()
                        .w(size)
                        .h(tall)
                        .when(waiting, |this| {
                            this.child(
                                Skeleton::new()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .w(size)
                                    .h(tall)
                                    .smooth(rounded),
                            )
                        })
                        .child(
                            // gpui keys frame playback and the redraw of an animated image on
                            // the image's own element id, so it needs one to play at all.
                            img(source)
                                .image_cache(&cache)
                                .w(size)
                                .h(tall)
                                .object_fit(fit)
                                .smooth(rounded)
                                .with_fallback(placeholder)
                                .id((url, edge as usize)),
                        )
                        .when(!bare, |this| this.child(outline(rounded, outlined))),
                    interactivity,
                )
                .into_any_element()
            }
            None => refined(
                blank(size, tall, rounded, muted, glyph, fallback).when(!bare, |this| {
                    this.relative().child(outline(rounded, |_| true))
                }),
                interactivity,
            )
            .into_any_element(),
        }
    }
}

fn refined<T: Styled + InteractiveElement>(mut element: T, mut caller: Interactivity) -> T {
    let mut style = std::mem::take(element.style());
    style.refine(&caller.base_style);
    caller.base_style = style;
    *element.interactivity() = caller;
    element
}

/// A thin line just inside the edges of the cover it lies on, whose corners are rounded to `corner`.
/// It asks `shown` as it is painted, since a cover may land after its element was built.
pub(crate) fn outline(corner: Pixels, shown: impl Fn(&App) -> bool + 'static) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            if !shown(cx) {
                return;
            }
            let color = cx.theme().cover_outline();
            window.paint_quad(
                gpui::outline(bounds, color, BorderStyle::Solid)
                    .border_widths(OUTLINE)
                    .corner_radii(corner)
                    .corner_smoothing(1.),
            );
        },
    )
    .absolute()
    .inset_0()
}

fn blank(
    size: Pixels,
    tall: Pixels,
    rounded: Pixels,
    muted: Hsla,
    glyph: Hsla,
    fallback: SharedString,
) -> Div {
    div()
        .w(size)
        .h(tall)
        .smooth(rounded)
        .bg(muted.opacity(0.12))
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .path(icons::path(fallback))
                .size(size.min(tall) * 0.46)
                .text_color(glyph),
        )
}

/// Lays `icon` over `cover`, a square `size` wide, under the theme's overlay veil rounded to
/// `corner`. It marks a cover that alone would pass for something else, as a folder wearing
/// the cover of a playlist inside it does.
pub fn marked(
    cover: impl IntoElement,
    size: Pixels,
    corner: Pixels,
    icon: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let glyph = px((size / px(1.) * VEIL_GLYPH_RATIO).round()).max(VEIL_GLYPH_MIN);

    div()
        .relative()
        .flex_none()
        .size(size)
        .child(cover)
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .smooth(corner)
                .bg(theme.overlay)
                .child(
                    svg()
                        .path(icons::path(icon.into()))
                        .size(glyph)
                        .flex_none()
                        .text_color(theme.overlay_foreground),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Rgba, codecs::gif::GifEncoder};

    /// A blur the cache gave up on in a clear, landing after a new one for the same cover
    /// started, neither stores its copy nor takes the new job's place.
    #[test]
    fn a_blur_given_up_in_a_clear_leaves_the_next_one_alone() {
        let cover = Resource::Path(Arc::from(Path::new("/cover.png")));
        let key: ArtworkKey = (Picture::Cover(cover), 64);
        let mut softening = Softening::default();
        let given_up = softening.start(&key).unwrap();
        assert_eq!(softening.start(&key), None);

        softening.clear();
        let current = softening.start(&key).unwrap();
        assert!(!softening.finish(&key, given_up));
        assert_eq!(softening.start(&key), None);
        assert!(softening.finish(&key, current));
        assert!(softening.start(&key).is_some());
    }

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
        assert!(raster_frames(&bytes, ImageFormat::Gif, 64, true).is_err());
    }

    /// Every frame of a tiny animation can cover a large canvas, so what is kept adds up.
    #[test]
    fn an_animation_ends_where_it_would_take_too_much() {
        let mut bytes = Vec::new();
        let frame = || Frame::new(RgbaImage::from_pixel(1024, 1024, Rgba([1, 2, 3, 255])));
        GifEncoder::new(&mut bytes)
            .encode_frames((0..40).map(|_| frame()))
            .unwrap();
        let frames = raster_frames(&bytes, ImageFormat::Gif, 0, true).unwrap();
        assert_eq!(frames.len(), ANIMATION_BYTES / (1024 * 1024 * 4));
    }

    /// A PNG of 45 bytes whose header claims a picture of petabytes.
    #[test]
    fn a_picture_that_claims_more_than_it_may_take_is_refused() {
        let bytes = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 15, 66, 64, 127, 255,
            255, 255, 8, 6, 0, 0, 0, 38, 34, 175, 243, 0, 0, 0, 0, 73, 68, 65, 84, 53, 175, 6, 30,
        ];
        assert!(raster_frames(&bytes, ImageFormat::Png, 64, false).is_err());
        assert!(raster_frames(&bytes, ImageFormat::Png, 64, true).is_err());
    }

    #[test]
    fn artwork_loader_targets_the_requested_edge() {
        let image = RgbaImage::from_pixel(240, 120, Rgba([20, 40, 60, 255]));
        let frame = artwork_frame(DynamicImage::ImageRgba8(image), 64);

        assert_eq!(frame.width(), 64);
        assert_eq!(frame.height(), 64);
    }

    /// A tall picture as narrow as it is drawn was held whole, gigabytes of it.
    #[test]
    fn a_narrow_picture_is_not_held_at_its_full_height() {
        let tall = || DynamicImage::ImageRgba8(RgbaImage::new(16, 4_000));
        assert_eq!(artwork_frame(tall(), 64).dimensions(), (16, 64));
        let small = DynamicImage::ImageRgba8(RgbaImage::new(16, 32));
        assert_eq!(artwork_frame(small, 64).dimensions(), (16, 32));
        assert_eq!(artwork_frame(tall(), WIDE | 64).dimensions(), (16, 64));
        assert_eq!(artwork_frame(tall(), WIDE | 8).dimensions(), (8, 32));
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

        let frames = raster_frames(&bytes, ImageFormat::Gif, 64, true).unwrap();

        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].buffer().dimensions(), (64, 64));
        assert_eq!(frames[0].delay(), Delay::from_numer_denom_ms(80, 1));
        assert_eq!(frames[1].delay(), Delay::from_numer_denom_ms(120, 1));

        let still = raster_frames(&bytes, ImageFormat::Gif, 64, false).unwrap();
        assert_eq!(still.len(), 1);
        assert_eq!(still[0].delay(), Delay::from_numer_denom_ms(80, 1));
    }

    /// An animated PNG keeps its frames only when a surface asks for animation, and plays them
    /// with the delays the file gives.
    #[test]
    fn an_apng_cover_plays_only_when_animated() {
        let bytes = include_bytes!("../tests/fixtures/two-frame.png");

        let frames = raster_frames(bytes, ImageFormat::Png, 0, true).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].delay(), Delay::from_numer_denom_ms(80, 1));
        assert_eq!(frames[1].delay(), Delay::from_numer_denom_ms(120, 1));

        let still = raster_frames(bytes, ImageFormat::Png, 0, false).unwrap();
        assert_eq!(still.len(), 1);
    }

    /// A fallback only replaces a still cover when it really animates, so a one-frame fallback
    /// or one that fails to load leaves the primary cover alone.
    #[test]
    fn only_an_animated_fallback_replaces_a_still() {
        let gif = |frames: usize| {
            let mut bytes = Vec::new();
            GifEncoder::new(&mut bytes)
                .encode_frames(
                    (0..frames)
                        .map(|_| Frame::new(RgbaImage::from_pixel(8, 8, Rgba([4, 5, 6, 255])))),
                )
                .unwrap();
            bytes
        };
        assert!(futures::executor::block_on(animation(Ok(gif(1)), 0)).is_none());
        assert_eq!(
            futures::executor::block_on(animation(Ok(gif(2)), 0)).map(|frames| frames.len()),
            Some(2)
        );
        let failed = Err(ImageCacheError::Asset("no cover".into()));
        assert!(futures::executor::block_on(animation(failed, 0)).is_none());
    }

    /// The background upgrade keeps the first candidate that really animates, skipping a
    /// failed one and a still ahead of it.
    #[test]
    fn first_animation_skips_failed_and_still_candidates() {
        use futures::FutureExt as _;

        let gif = |frames: usize| {
            let mut bytes = Vec::new();
            GifEncoder::new(&mut bytes)
                .encode_frames(
                    (0..frames)
                        .map(|_| Frame::new(RgbaImage::from_pixel(8, 8, Rgba([4, 5, 6, 255])))),
                )
                .unwrap();
            bytes
        };
        let failed = Err(ImageCacheError::Asset("no cover".into()));
        let candidates: Vec<Fetched> = vec![
            futures::future::ready(failed).boxed(),
            futures::future::ready(Ok(gif(1))).boxed(),
            futures::future::ready(Ok(gif(2))).boxed(),
            futures::future::ready(Ok(gif(3))).boxed(),
        ];
        let frames = futures::executor::block_on(first_animation(candidates, 0)).unwrap();
        assert_eq!(frames.len(), 2);
    }

    /// A still decode never stands in for an animated one, or the other way around, and the
    /// animation flag never counts as part of the edge.
    #[test]
    fn animation_sets_decodes_apart_from_stills() {
        assert!(!near(64 | ANIMATED, 64));
        assert!(!near(64, 64 | ANIMATED));
        assert!(near(128 | ANIMATED, 64 | ANIMATED));
        assert_eq!(
            artwork_frame(
                DynamicImage::ImageRgba8(RgbaImage::from_pixel(16, 16, Rgba([1, 2, 3, 255]))),
                8 | ANIMATED
            )
            .dimensions(),
            (8, 8)
        );
    }
}
