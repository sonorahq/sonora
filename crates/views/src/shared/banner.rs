use gpui::prelude::*;
use gpui::{
    App, Div, Pixels, StyleRefinement, Window, div, linear_color_stop, linear_gradient, px,
    relative,
};

use ui::ActiveTheme as _;
use ui::{Artwork, effects};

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
/// The aspect the banner picture is drawn at. Spotify's banners are this wide, and the box is
/// a little wider still, so the picture loses a strip at its top and bottom but never its sides.
const ASPECT: f32 = 2.33;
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

/// A picture behind a page's hero, `height` tall with the hero's top `hero` below its own,
/// drawn across `span`, the width of the content area it bleeds to. The caller places it, as a
/// rule absolutely over the page's top edge. It is dimmed throughout and stays sharp above the
/// hero, then blurs, darkens and fades harder until it is gone at its bottom. A washed banner
/// blurs its picture down to its colours instead and draws nothing while blurs are off. On a
/// see-through window the banner keeps the window's opacity, as the page under it does.
#[derive(IntoElement)]
pub(crate) struct Banner {
    base: Div,
    url: String,
    span: Pixels,
    height: Pixels,
    hero: Pixels,
    /// The size the washed picture is decoded at, when the banner is washed.
    washed: Option<Pixels>,
    preview: Option<String>,
}

impl Banner {
    pub(crate) fn new(url: String, span: Pixels, height: Pixels, hero: Pixels) -> Self {
        Self {
            base: div(),
            url,
            span,
            height,
            hero,
            washed: None,
            preview: None,
        }
    }

    /// Blurs the picture down to a wash of its colours, for a picture that also shows sharp in
    /// the hero beside it as a square `cover` wide. The wash decodes the picture at that size,
    /// so it shares the hero's decode and shows as soon as the cover does.
    pub(crate) fn washed(mut self, cover: Pixels) -> Self {
        self.washed = Some(cover);
        self
    }

    /// A smaller copy of the picture already at hand, which a washed banner draws until the
    /// picture itself has been decoded.
    pub(crate) fn preview(mut self, preview: Option<String>) -> Self {
        self.preview = preview;
        self
    }

    /// The room a banner across `span` adds above a hero whose cover is `cover` wide, on a page
    /// padded by `inset`. A washed banner adds the same room at any width.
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
        let wash = self.washed.map(|_| WASH);
        let (url, height, hero) = (self.url, self.height, self.hero);
        // The box stretches to the page's edges at once, while the width measured here arrives a
        // frame later, so a window being resized would show the box's edge past the picture.
        // Everything is drawn a little wider than the box, centred in it, and the box clips the
        // rest.
        let width = self.span * (1. + SLACK);
        let theme = cx.theme();
        let shade = div()
            .absolute()
            .inset_0()
            .bg(theme.background.opacity(DIM))
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(theme.background.opacity(0.), hero / height * SHADE_FROM),
                linear_color_stop(theme.background.opacity(SHADE), 1.),
            )));
        // Every copy reaches past the box by twice the widest blur, so no blur pulls in the
        // transparent edge, and they all share one geometry so they line up.
        let bleed = wash.unwrap_or(BLURS[BLURS.len() - 1].1) * 2.;
        let natural = width / ASPECT;
        let tall = match wash {
            Some(_) => natural,
            None => natural.min(height * OVERFLOW),
        }
        .max(height);
        let across = (tall * ASPECT).min(width);
        // The fade grows from nothing with the room either side, so a page whose width sits near
        // the point where the picture stops filling it does not flick the fade on and off.
        let side = bleed + ((width - across) / 2.).min(across * SIDE_FADE);
        let lifted = (tall - height) * ANCHOR;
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
        let picture = |top: Pixels| {
            Artwork::new(Some(url.clone()))
                .size(across + bleed * 2.)
                .wide(tall + bleed * 2.)
                .overlay()
                .absolute()
                .left(relative(0.5))
                .ml(-(across / 2. + bleed))
                .top(-top - lifted - bleed)
                .fade_sides(side, side)
        };
        // The wash is a square copy at the hero cover's decode, centred and cropped to the
        // picture's box the way the wide picture would be, so the blur only covers that box.
        // Under a blur this heavy no detail of a larger decode would show.
        let washed = self.washed.map(|sample| {
            let shown = match self.preview {
                Some(preview) if !Artwork::decoded(&url, sample, window, cx) => preview,
                _ => url.clone(),
            };
            let (wide, high) = (across + bleed * 2., tall + bleed * 2.);
            let edge = wide.max(high);
            div()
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
                )
        });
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
        });

        // The box meets the sheet's top corners, and the frame that rounds them only paints over
        // the page, which a see-through window cannot hide. The box takes their curve itself.
        let corners = Chrome::sheet_corners(cx);
        let opacity = cx.theme().opacity;
        let mut banner = div()
            .h(height)
            .overflow_hidden()
            .rounded_tl(corners.top_left)
            .rounded_tr(corners.top_right)
            .clip_corners()
            .fade_edges(Pixels::ZERO, below)
            .when(opacity < 1., |this| this.opacity(opacity));
        banner.style().refine(&overrides);
        banner.map(|this| match (washed, effects()) {
            (Some(_), false) => this,
            (Some(washed), true) => this.child(washed).child(shade),
            (None, effects) => this
                .when(effects, |this| this.child(backdrop))
                .child(picture(Pixels::ZERO))
                .when(effects, |this| this.children(steps))
                .child(shade),
        })
    }
}
