//! Covers as the rest of the app places them, over a cache that decodes each one at the size it
//! is drawn at.

mod cache;
mod decode;
mod decoder;
mod prefetch;
mod soften;

pub(crate) use cache::{artwork_departures, plate_ground, sample_palette};
pub use cache::{
    artwork_usage, clear_artwork_cache, cover_palette, on_covers_freed, settle_artwork_cache,
};
pub(crate) use decode::{affordable, bgra, resource, scaled};
pub use decode::{picture_format, read_picture, set_artwork_variants};
pub use prefetch::{Missing, PREFETCH_REACH, prefetch, prefetching};

use crate::metrics::snapped;
use crate::skeleton::Skeleton;
use crate::smiley::Smiley;
use crate::smooth::Smooth as _;
use crate::theme::ActiveTheme as _;
use crate::theme::legible;
use cache::ArtworkCache;
use decode::{ANIMATED, Picture, WIDE};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, BorderStyle, Div, ElementId, Hsla, ImageSource, Interactivity, ObjectFit,
    Pixels, RenderImage, SharedString, Size, StyleRefinement, Styled, Window, canvas, div, img, px,
    svg,
};
use prefetch::{ahead, note_missed};
use std::sync::Arc;

const FALLBACK_ICON: &str = "icons/music.svg";
/// How thick the outline of a cover is.
const OUTLINE: Pixels = px(1.);
/// How much of a veiled cover its glyph spans, and the least it may be.
const VEIL_GLYPH_RATIO: f32 = 0.34;
const VEIL_GLYPH_MIN: Pixels = px(12.);
/// The largest edge a cover is decoded at. It sits above a fullscreen cover on a 5K screen at
/// 2x, so it only ever stops a local original of several thousand pixels from being kept whole.
const MAX_SAMPLE_EDGE: u32 = 4096;
/// The step decode edges are rounded up to. A power of two would decode up to four times
/// the pixels drawn.
const EDGE_STEP: u32 = 64;
/// The width in pixels of a wide picture that is loaded ahead.
const SKETCH: u32 = 192;

/// The edge a cover drawn at `size` is decoded at: its physical size rounded up to the next
/// `EDGE_STEP`, so nearby sizes share one decode, and never past `MAX_SAMPLE_EDGE`.
fn sample_edge(size: Pixels, window: &Window) -> u32 {
    let physical = ((size / px(1.)) * window.scale_factor()).ceil().max(1.) as u32;
    physical.next_multiple_of(EDGE_STEP).min(MAX_SAMPLE_EDGE)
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

    /// The picture at `url` of the person called `name`, or a smiling face of their own without one.
    #[track_caller]
    pub fn person(name: impl Into<SharedString>, url: Option<impl Into<SharedString>>) -> Self {
        Self {
            art: Artwork::new(url).circle().flex_none().person(name),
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
    /// Whose picture it is, for a face in place of the fallback icon.
    person: Option<SharedString>,
    accent: bool,
    soft: bool,
    animated: bool,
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
            overlay: false,
            bare: false,
            fallback: FALLBACK_ICON.into(),
            person: None,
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

    /// Stands a smiling face in for the picture of the person called `name` while there is none.
    /// Meant for circles.
    pub fn person(mut self, name: impl Into<SharedString>) -> Self {
        self.person = Some(name.into());
        self
    }

    pub fn soft(mut self, soft: bool) -> Self {
        self.soft = soft;
        self
    }

    /// Plays every frame of an animated cover. Off by default, so a list never animates.
    pub fn animated(mut self, animated: bool) -> Self {
        self.animated = animated;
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

    /// Loads `url` for drawing at `size` and says whether it can be drawn without waiting, which a
    /// failed load can too. For a view that shows something only together with its cover: called
    /// while the view renders, it has the view drawn again once the cover is there.
    pub fn load(url: &str, size: Pixels, window: &mut Window, cx: &mut App) -> bool {
        let cache = ArtworkCache::entity(cx);
        let edge = sample_edge(snapped(size, window), window);
        let picture = Picture::Cover(resource(url.to_owned()));
        cache
            .update(cx, |cache, cx| cache.load_at(&picture, edge, window, cx))
            .is_some()
    }

    /// The picture at `url` in its own aspect for drawing `width` wide, or `None` while it loads and
    /// when it cannot. The view that asks is drawn again once it is there.
    pub(crate) fn panorama(
        url: &str,
        width: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        Self::landscape(url, sample_edge(width, window), window, cx)
    }

    /// Loads the picture at `url` like [`Self::panorama`], but so small that many of them are kept at
    /// once. It takes only the loads that covers on screen leave free.
    pub(crate) fn prepare_wide(url: &str, window: &mut Window, cx: &mut App) {
        ahead(|| Self::landscape(url, SKETCH, window, cx));
    }

    /// What [`Self::prepare_wide`] loaded of the picture at `url`.
    pub(crate) fn sketch(url: &str, window: &Window, cx: &mut App) -> Option<Arc<RenderImage>> {
        let picture = Picture::Cover(resource(url.to_owned()));
        let cache = ArtworkCache::entity(cx).read(cx);
        cache.exact(&picture, SKETCH | WIDE, window)
    }

    fn landscape(
        url: &str,
        edge: u32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        let cache = ArtworkCache::entity(cx);
        let picture = Picture::Cover(resource(url.to_owned()));
        cache
            .update(cx, |cache, cx| {
                cache.load_at(&picture, edge | WIDE, window, cx)
            })?
            .ok()
    }

    /// The glass that stands in for the banner of the person called `name`, in the colour of the picture
    /// at `face`, or `None` while it is drawn. The view that asks is drawn again once it is there.
    pub(crate) fn glass(
        name: &SharedString,
        face: Option<&str>,
        area: Size<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        let scale = window.scale_factor();
        let [width, height] = [area.width, area.height]
            .map(|side| ((side / px(1.) * scale).round() as u32).clamp(1, MAX_SAMPLE_EDGE));
        let picture = Picture::Glass {
            name: name.clone(),
            face: face.map(|face| resource(face.to_owned())),
            dark: cx.theme().background.l < 0.5,
            height,
        };
        let cache = ArtworkCache::entity(cx);
        cache
            .update(cx, |cache, cx| cache.load_at(&picture, width, window, cx))?
            .ok()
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
        cache.read(cx).holds(
            &Picture::Cover(resource(url.to_owned())),
            edge,
            false,
            window,
        )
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
            person,
            accent,
            soft,
            animated,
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
        let stand_in = move || match &person {
            Some(name) => div().child(Smiley::new(name, size)),
            None => blank(size, tall, rounded, muted, glyph, fallback.clone()),
        };

        match url {
            Some(url) => {
                let cache = ArtworkCache::entity(cx);
                let resource = Picture::Cover(resource(url.clone()));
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
                if prefetching() {
                    let loaded =
                        cache.update(cx, |cache, cx| cache.load_at(&resource, edge, window, cx));
                    if loaded.is_none() {
                        note_missed(&resource, edge);
                    }
                    return div().w(size).h(tall).into_any_element();
                }
                // Drawn at once rather than after `img`'s loading delay, and under the cover,
                // so a cover that lands mid-pulse simply covers it.
                let waiting = !overlay && !cache.read(cx).holds(&resource, edge, soft, window);
                let whole = matches!(fit, ObjectFit::Contain);
                let outlined = {
                    let (cache, resource) = (cache.clone(), resource.clone());
                    move |window: &Window, cx: &App| {
                        let cache = cache.read(cx);
                        match cache.drawn(&resource, edge, soft, window) {
                            // One kept whole may not reach the edges of its square.
                            Some(image) if whole => {
                                let size = image.size(0);
                                size.width == size.height
                            }
                            Some(_) => true,
                            None => !overlay && cache.holds(&resource, edge, soft, window),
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
                                    .update(cx, |cache, _| cache.stand_in(&resource, edge, window))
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
                                .with_fallback(move || match overlay {
                                    true => div().w(size).h(tall).into_any_element(),
                                    false => stand_in().into_any_element(),
                                })
                                .id((url, edge as usize)),
                        )
                        .when(!bare, |this| this.child(outline(rounded, outlined))),
                    interactivity,
                )
                .into_any_element()
            }
            None => refined(
                stand_in().when(!bare, |this| {
                    this.relative().child(outline(rounded, |_, _| true))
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
pub(crate) fn outline(
    corner: Pixels,
    shown: impl Fn(&Window, &App) -> bool + 'static,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            if !shown(window, cx) {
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
