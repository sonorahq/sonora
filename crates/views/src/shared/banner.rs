use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, Hsla, Pixels, StyleRefinement, Window, div, linear_color_stop,
    linear_gradient, px, relative,
};

use music::features::BannerShape;
use ui::ActiveTheme as _;
use ui::{Artwork, contrast, effects};

use crate::chrome::Chrome;

/// The least and the most room a banner adds above the hero, as shares of the cover's edge.
/// In between, the banner box keeps `BOX_ASPECT` as its aspect, so a narrow page lifts the
/// hero less.
const RISE_LEAST: f32 = 0.35;
const RISE_MOST: f32 = 1.;
const BOX_ASPECT: f32 = 2.7;
/// The room above the hero when only a washed picture lies behind it. The wash has no
/// proportions to keep, so it stays this tall at any width.
const RISE_WASH: f32 = 0.6;
/// How much of a picture wider than the box fades into the wash of its colours at its foot, as a
/// share of its height, so its bottom edge never shows.
const FOOT: f32 = 0.3;
/// How much of what the banner box cannot show is cut off above rather than below. Banners keep
/// their subject a little above the middle.
const ANCHOR: f32 = 0.35;
/// The tallest the banner picture grows, as a share of the banner's height. On a page wide enough
/// to grow it further it keeps this size in the middle, and both its sides fade into a washed out
/// copy over the room beside it, up to `SIDE_FADE` of its width, so faces are never blown up past
/// the box.
const OVERFLOW: f32 = 1.25;
const SIDE_FADE: f32 = 0.2;
/// How much wider than its span the banner is drawn, so it still reaches both edges while the
/// width it was measured from lags a resize by a frame.
const SLACK: f32 = 0.06;
/// The blurs the banner steps through on its way down, each with the share of the stretch from
/// the hero's top to the banner's bottom at which it has fully taken over from the one above.
/// Everything above the hero stays sharp, wherever the page width puts it, and the blur grows
/// slowly at first so it has no visible start.
const BLURS: [(f32, Pixels); 7] = [
    (0.25, px(1.)),
    (0.375, px(2.5)),
    (0.5, px(4.5)),
    (0.625, px(7.5)),
    (0.75, px(11.5)),
    (0.875, px(17.)),
    (1., px(24.)),
];
/// How far above its own mark each blur starts fading in, as a share of the same stretch. It is
/// longer than the gap between marks, so each blur is still fading in when the next starts.
const RAMP: f32 = 0.25;
/// How much of the page colour lies over the whole banner, so it sits back behind the page.
const DIM: f32 = 0.3;
/// The shade that deepens toward the banner's bottom on top of `DIM`: where it starts, as a
/// share of the way down to the hero's top, and how much of the page colour it reaches at the
/// bottom. The banner also fades out from the hero's top and is gone at its bottom.
const SHADE_FROM: f32 = 0.5;
const SHADE: f32 = 0.85;
/// The blur over a picture washed down to its colours, such as a portrait standing in for a
/// missing banner or an album's cover.
const WASH: Pixels = px(48.);
/// How much of the theme's accent an accent banner mixes into the page colour, for a darkened
/// accent that sits behind the hero without competing with it.
const ACCENT_MIX: f32 = 0.35;
/// The most contrast the accent fill keeps against the page colour. A light accent such as
/// orange mixes in less to stay under it, so it sits as quietly as a dark violet.
const ACCENT_CONTRAST: f32 = 1.2;
/// How far down the hero the accent banner has faded into the page, as a share of the hero's
/// height. It fades from its top, so the hero's cover tile stands on the page colour rather than
/// on an accent of nearly its own lightness.
const ACCENT_FADE_TO: f32 = 0.5;

/// A picture behind a page's hero, `height` tall with the hero's top `hero` below its own,
/// drawn across `span`, the width of the content area it bleeds to. The caller places it, as a
/// rule absolutely over the page's top edge. It is dimmed throughout and stays sharp above the
/// hero, then blurs, darkens and fades harder until it is gone at its bottom. A washed banner
/// blurs its picture down to its colours instead and draws nothing while blurs are off, and an
/// accent banner lays the darkened accent in its place. On a see-through window the banner keeps
/// the window's opacity, as the page under it does.
#[derive(IntoElement)]
pub(crate) struct Banner {
    base: Div,
    source: Source,
    span: Pixels,
    height: Pixels,
    hero: Pixels,
}

/// What a banner draws.
enum Source {
    Picture(Picture),
    /// The theme's accent darkened toward the page colour, for a page with no picture of its own.
    Accent,
}

/// The picture a banner shows.
struct Picture {
    url: String,
    /// The size the washed picture is decoded at, when the banner is washed.
    washed: Option<Pixels>,
    preview: Option<String>,
    shape: BannerShape,
}

impl Banner {
    pub(crate) fn new(url: String, span: Pixels, height: Pixels, hero: Pixels) -> Self {
        let picture = Picture {
            url,
            washed: None,
            preview: None,
            shape: BannerShape::USUAL,
        };
        Self::of(Source::Picture(picture), span, height, hero)
    }

    /// A banner filled with the theme's accent, darkened toward the page colour, instead of a
    /// picture. It draws nothing while blurs are off, as a washed one does.
    pub(crate) fn accent(span: Pixels, height: Pixels, hero: Pixels) -> Self {
        Self::of(Source::Accent, span, height, hero)
    }

    fn of(source: Source, span: Pixels, height: Pixels, hero: Pixels) -> Self {
        Self {
            base: div(),
            source,
            span,
            height,
            hero,
        }
    }

    /// Blurs the picture down to a wash of its colours, for a picture that also shows sharp in
    /// the hero beside it as a square `cover` wide. The wash decodes the picture at that size,
    /// so it shares the hero's decode and shows as soon as the cover does.
    pub(crate) fn washed(mut self, cover: Pixels) -> Self {
        if let Source::Picture(picture) = &mut self.source {
            picture.washed = Some(cover);
        }
        self
    }

    /// A smaller copy of the picture already at hand, which a washed banner draws until the
    /// picture itself has been decoded.
    pub(crate) fn preview(mut self, preview: Option<String>) -> Self {
        if let Source::Picture(picture) = &mut self.source {
            picture.preview = preview;
        }
        self
    }

    /// The shape the picture is drawn at, Spotify's unless the provider says otherwise. Spotify's
    /// are a little narrower than the box, so they lose a strip at their top and bottom but
    /// never their sides. A picture wider than the box keeps its whole width and ends in the
    /// wash of its colours below it.
    pub(crate) fn shape(mut self, shape: BannerShape) -> Self {
        if let Source::Picture(picture) = &mut self.source {
            picture.shape = shape;
        }
        self
    }

    /// The room a banner across `span` adds above a hero whose cover is `cover` wide, on a page
    /// padded by `inset`. A washed or accent banner adds the same room at any width.
    pub(crate) fn rise(span: Pixels, inset: Pixels, cover: Pixels, washed: bool) -> Pixels {
        match washed {
            true => cover * RISE_WASH,
            false => (span / BOX_ASPECT - inset - cover)
                .max(cover * RISE_LEAST)
                .min(cover * RISE_MOST),
        }
    }
}

impl Styled for Banner {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Banner {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let overrides = std::mem::take(self.base.style());
        let (height, hero) = (self.height, self.hero);
        let theme = cx.theme();
        let page = theme.background;
        // The box meets the sheet's top corners, and the frame that rounds them only paints over
        // the page, which a see-through window cannot hide. The box takes their curve itself.
        let corners = Chrome::sheet_corners(cx);
        let opacity = theme.opacity;
        let base = div()
            .h(height)
            .rounded_tl(corners.top_left)
            .rounded_tr(corners.top_right);

        // The accent banner is one flat colour, so its dim and fade come down to a single
        // dithered gradient into the page, drawn straight into the frame. Inside a layer it would
        // pass through an offscreen texture whose dark steps no dither hides. On an opaque window
        // it ends on the page colour rather than fading out, since the dither is scaled down with
        // the alpha and would all but vanish toward the bottom.
        // A see-through window's page colour already carries the window's opacity, so the fill is
        // mixed from its opaque colour and takes the opacity once, at its top.
        let picture = match self.source {
            Source::Picture(picture) => picture,
            Source::Accent => {
                let opaque = Hsla { a: 1., ..page };
                let accent = accent_fill(opaque, theme.primary).blend(opaque.opacity(DIM));
                let end = match opacity < 1. {
                    true => accent.opacity(0.),
                    false => page,
                };
                let mut banner = base.when(effects(), |this| {
                    this.bg(linear_gradient(
                        180.,
                        linear_color_stop(accent.opacity(opacity), 0.),
                        linear_color_stop(end, (hero + (height - hero) * ACCENT_FADE_TO) / height),
                    ))
                });
                banner.style().refine(&overrides);
                return banner;
            }
        };
        // The box stretches to the page's edges at once, while the width measured here arrives a
        // frame later, so a window being resized would show the box's edge past the picture.
        // Everything is drawn a little wider than the box, centred in it, and the box clips the
        // rest.
        let width = self.span * (1. + SLACK);
        let shade =
            div()
                .absolute()
                .inset_0()
                .bg(page.opacity(DIM))
                .child(div().absolute().inset_0().bg(linear_gradient(
                    180.,
                    linear_color_stop(page.opacity(0.), hero / height * SHADE_FROM),
                    linear_color_stop(page.opacity(SHADE), 1.),
                )));
        let below = height - hero;
        let layers = match picture.washed.is_some() && !effects() {
            true => Vec::new(),
            false => {
                let mut layers = picture.layers(width, height, hero, window, cx);
                layers.push(shade.into_any_element());
                layers
            }
        };

        let mut banner = base
            .overflow_hidden()
            .clip_corners()
            .fade_edges(Pixels::ZERO, below)
            .when(opacity < 1., |this| this.opacity(opacity));
        banner.style().refine(&overrides);
        banner.children(layers)
    }
}

impl Picture {
    /// The copies of the picture a banner `width` by `height` lays down, sharp with blurs
    /// stepping in below `hero`, or washed down to its colours from a square decode at `washed`.
    /// The steps and the copy spread under the sharp picture come only with blurs on.
    fn layers(
        self,
        width: Pixels,
        height: Pixels,
        hero: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let Self {
            url,
            washed,
            preview,
            shape,
        } = self;
        let wash = washed.map(|_| WASH);
        let aspect = match wash {
            Some(_) => BannerShape::USUAL.aspect(),
            None => shape.aspect(),
        };
        let whole = aspect > BOX_ASPECT;
        // Every copy reaches past the box by twice the widest blur, so no blur pulls in the
        // transparent edge, and they all share one geometry so they line up.
        let bleed = wash.unwrap_or(BLURS[BLURS.len() - 1].1) * 2.;
        let natural = width / aspect;
        let tall = match wash {
            Some(_) => natural,
            None => natural.min(height * OVERFLOW),
        };
        // a picture wider than the box would have to lose its sides to cover it, so it keeps its
        // shape and ends in the wash below it instead
        let tall = match whole {
            true => tall,
            false => tall.max(height),
        };
        let across = (tall * aspect).min(width);
        // The fade grows from nothing with the room either side, so a page whose width sits near
        // the point where the picture stops filling it does not flick the fade on and off.
        let side = bleed + ((width - across) / 2.).min(across * SIDE_FADE);
        let lifted = (tall - height).max(Pixels::ZERO) * ANCHOR;
        // The picture reaches `bleed` past the box either side. A whole picture grows by as much
        // in height, so it keeps its shape, and stands centred on the part that shows.
        let drawn = across + bleed * 2.;
        let (high, over) = match whole {
            true => (drawn / aspect, (drawn / aspect - tall) / 2.),
            false => (tall + bleed * 2., bleed),
        };
        let picture = |top: Pixels| {
            Artwork::new(Some(url.clone()))
                .size(drawn)
                .wide(high)
                .overlay()
                .absolute()
                .left(relative(0.5))
                .ml(-(drawn / 2.))
                .top(-top - lifted - over)
                .fade_sides(side, side)
                .when(whole, |art| {
                    art.fade_edges(Pixels::ZERO, over + tall * FOOT)
                })
        };
        if let Some(sample) = washed {
            // The wash is a square copy at the hero cover's decode, centred and cropped to the
            // picture's box the way the wide picture would be, so the blur only covers that box.
            // Under a blur this heavy no detail of a larger decode would show.
            let shown = match preview {
                Some(preview) if !Artwork::decoded(&url, sample, window, cx) => preview,
                _ => url.clone(),
            };
            let (wide, high) = (across + bleed * 2., tall + bleed * 2.);
            let edge = wide.max(high);
            let washed = div()
                .absolute()
                .left(relative(0.5))
                .ml(-wide / 2.)
                .top(-lifted - bleed)
                .w(wide)
                .h(high)
                .overflow_hidden()
                .fade_sides(side, side)
                .blur(WASH)
                .child(
                    Artwork::new(Some(shown))
                        .size(edge)
                        .sampled_at(sample)
                        .overlay()
                        .absolute()
                        .left((wide - edge) / 2.)
                        .top((high - edge) / 2.),
                );
            return vec![washed.into_any_element()];
        }
        let effects = effects();
        // The same picture lies under the banner across the whole box, washed out the same way,
        // so a picture narrower than the page has its colours either side.
        let spread = WASH * 2.;
        let backdrop = Artwork::new(Some(url.clone()))
            .size(width + spread * 2.)
            .wide(height + spread * 2.)
            .overlay()
            .absolute()
            .left(relative(0.5))
            .ml(-(width / 2. + spread))
            .top(-spread)
            .blur(WASH);
        let below = height - hero;
        let steps = BLURS.iter().map(|&(mark, blur)| {
            let top = hero + below * (mark - RAMP);
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(top)
                .bottom_0()
                .overflow_hidden()
                .fade_edges(below * RAMP, Pixels::ZERO)
                .child(picture(top).blur(blur))
                .into_any_element()
        });
        let mut layers = Vec::new();
        if effects {
            layers.push(backdrop.into_any_element());
        }
        layers.push(picture(Pixels::ZERO).into_any_element());
        if effects {
            layers.extend(steps);
        }
        layers
    }
}

/// The fill of an accent banner: `accent` mixed into `page` by `ACCENT_MIX`, or by as much less
/// as keeps it within `ACCENT_CONTRAST` of the page.
fn accent_fill(page: Hsla, accent: Hsla) -> Hsla {
    let mixed = |amount: f32| page.blend(accent.opacity(amount));
    let quiet = |amount: f32| contrast(mixed(amount), page) <= ACCENT_CONTRAST;
    if quiet(ACCENT_MIX) {
        return mixed(ACCENT_MIX);
    }
    let (mut low, mut high) = (0., ACCENT_MIX);
    for _ in 0..12 {
        let middle = (low + high) / 2.;
        match quiet(middle) {
            true => low = middle,
            false => high = middle,
        }
    }
    mixed(low)
}
