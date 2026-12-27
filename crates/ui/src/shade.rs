use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ContentMask, Corners, Div, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, LayerFilter, LayoutId, Pixels, Position, Style, Window, div,
    linear_color_stop, linear_gradient, px,
};

use crate::glass::blurring;
use crate::metrics::snapped;
use crate::smooth::Smooth as _;
use crate::theme::ActiveTheme as _;
use crate::veil::{VeilEdge, VeilRamp, effects, veil};

/// How far below what is pinned the shade runs out.
pub const SHADE_TAIL: Pixels = px(44.);
/// How hard the shade blurs what passes under it, enough that no letter under the pinned text can
/// still be read.
const BLUR: Pixels = px(20.);
/// How far below the pinned text the blur ends, so the text keeps as much room under it as over
/// it.
const BLUR_TAIL: Pixels = px(18.);
/// How far up from its foot the blur takes to come in whole, long enough that no line shows where
/// it begins.
const BLUR_RISE: Pixels = px(44.);
/// How much of the page's colour lies over the blur at most, so the text on it keeps its contrast
/// over a bright cover while the blur still shows through.
const TINT: f32 = 0.65;
/// How far up from the foot of the blur the colour takes to reach [`TINT`].
const TINT_RISE: Pixels = px(76.);
/// How early in its rise the colour gains most of its strength, as the exponent in
/// `1 - (1 - t)^TINT_EASE`.
const TINT_EASE: f32 = 2.2;
/// How many straight pieces the haze runs out in, since a gradient only runs straight between
/// two stops.
const PIECES: usize = 8;

/// How the chrome pinned over the top of a page, its folded header and its table's head, keeps
/// what passes under it out of its text. It has no ground and no edge of its own: content blurs as
/// it comes under the text and stays blurred to the top, tinted ever more with the page's colour.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shade {
    /// How far down the viewport the pinned text reaches.
    pub depth: Pixels,
    /// How far below `depth` the shade runs out at most. A blur ends closer to it.
    pub tail: Pixels,
    /// How much of the shade is there, from 0 while nothing has passed under the chrome to 1.
    pub strength: f32,
}

impl Shade {
    /// Whether the shade cuts what passes under it out of the frame rather than lying over it. A
    /// see-through page has no colour that could cover anything, so its content fades itself.
    pub fn cuts(cx: &App) -> bool {
        cx.theme().transparent
    }

    /// The veil to lay over the content and under the pinned text, see [`ShadeVeil`], or `None`
    /// while the shade has no strength and where it `cuts`.
    pub fn veil(self, corners: Corners<Pixels>, cx: &App) -> Option<ShadeVeil> {
        let there = self.strength > 0. && self.depth + self.tail > Pixels::ZERO;
        (there && !Self::cuts(cx)).then_some(ShadeVeil {
            shade: self,
            corners,
            drawn: None,
        })
    }

    /// The veil's blur and colour, `width` wide.
    fn lay(self, width: Pixels, corners: Corners<Pixels>, window: &Window, cx: &App) -> Div {
        let page = cx.theme().background;
        let blurs = blurring(cx) && effects();
        let foot = match blurs {
            true => self.depth + self.tail.min(BLUR_TAIL),
            false => self.depth + self.tail,
        };
        div()
            .relative()
            .w(width)
            .h(foot)
            .when(self.strength < 1., |this| this.opacity(self.strength))
            .when(blurs && foot > Pixels::ZERO, |this| {
                let whole = (foot - BLUR_RISE).max(Pixels::ZERO);
                this.child(veil(
                    VeilEdge::Top,
                    VeilRamp::Shelf(whole / foot),
                    foot,
                    BLUR,
                    page,
                    corners,
                    window,
                ))
            })
            .child(self.haze(foot, page, blurs, corners, window))
    }

    /// The page's colour, down to `foot`. Over a blur it only tints: it comes in from the foot and
    /// grows all the way up, so the blur shows across the whole of the shade. Without one it is
    /// all that keeps what passes out of the text, so it is whole down to the shade's depth.
    fn haze(
        self,
        foot: Pixels,
        color: Hsla,
        blurs: bool,
        corners: Corners<Pixels>,
        window: &Window,
    ) -> Div {
        let whole = match blurs {
            true => (foot - TINT_RISE).max(Pixels::ZERO),
            false => self.depth,
        };
        let edge = |piece: usize| {
            snapped(
                whole + (foot - whole) * (piece as f32 / PIECES as f32),
                window,
            )
        };
        let at = |edge: Pixels| {
            let across = match foot > whole {
                true => ((foot - edge) / (foot - whole)).clamp(0., 1.),
                false => 1.,
            };
            color.opacity(match blurs {
                true => TINT * (1. - (1. - across).powf(TINT_EASE)),
                false => VeilRamp::Gentle.at(across),
            })
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .h(edge(0))
                    .smooth_tl(corners.top_left)
                    .smooth_tr(corners.top_right)
                    .bg(at(whole)),
            )
            .children((0..PIECES).filter_map(|piece| {
                let (top, bottom) = (edge(piece), edge(piece + 1));
                (bottom > top).then(|| {
                    div()
                        .flex_none()
                        .w_full()
                        .h(bottom - top)
                        .bg(linear_gradient(
                            180.,
                            linear_color_stop(at(top), 0.),
                            linear_color_stop(at(bottom), 1.),
                        ))
                })
            }))
    }
}

/// A shade laid over the top of the viewport it is drawn in, across all of its width, wherever
/// in the content it stands. It takes no room, and a scroll never moves it by any fraction of a
/// pixel, which would show the seams between the strips it is made of.
///
/// With blurs on it blurs the content and tints it with the page's colour, which costs a blur
/// pass for each of the two columns of [`veil`]. Without them the page's colour covers it.
pub struct ShadeVeil {
    shade: Shade,
    /// How round the top corners of the viewport are.
    corners: Corners<Pixels>,
    drawn: Option<AnyElement>,
}

impl Element for ShadeVeil {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let view = window.content_mask().bounds;
        let mut veil = self
            .shade
            .lay(view.size.width, self.corners, window, cx)
            .into_any_element();
        veil.prepaint_as_root(view.origin, view.size.into(), window, cx);
        self.drawn = Some(veil);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(veil) = &mut self.drawn {
            veil.paint(window, cx);
        }
    }
}

/// Content that passes under the pinned chrome of a see-through page. Nothing of it shows above
/// the depth of its shade, hitboxes included, and it fades in over the tail below. The layout is
/// that of the content alone.
///
/// The depth counts from the top of the clip the content is drawn in, which is the viewport of the
/// page around it.
pub struct Shaded {
    child: AnyElement,
    shade: Shade,
}

impl Shaded {
    pub fn new(child: impl IntoElement, shade: Shade) -> Self {
        Self {
            child: child.into_any_element(),
            shade,
        }
    }

    /// The clip of the content around with the shade's depth taken off its top. It is read from
    /// the frame being drawn, since the scroll handle only learns the bounds as it is laid out.
    fn mask(&self, window: &Window) -> ContentMask<Pixels> {
        let mut bounds = window.content_mask().bounds;
        let cut = snapped(self.shade.depth, window).clamp(Pixels::ZERO, bounds.size.height);
        bounds.origin.y += cut;
        bounds.size.height -= cut;
        ContentMask { bounds }
    }
}

impl Element for Shaded {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = self.mask(window);
        window.with_content_mask(Some(mask), |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = self.mask(window);
        let fades = effects()
            && self.shade.tail > Pixels::ZERO
            && bounds.top() < mask.bounds.top() + self.shade.tail
            && bounds.bottom() > mask.bounds.top();
        window.with_content_mask(Some(mask), |window| match fades {
            true => window.with_filter(
                mask.bounds,
                LayerFilter {
                    fade_top: Some(self.shade.tail),
                    ..LayerFilter::default()
                },
                Pixels::ZERO,
                |window| self.child.paint(window, cx),
            ),
            false => self.child.paint(window, cx),
        });
    }
}
