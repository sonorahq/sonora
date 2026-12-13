use std::cell::Cell;
use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Display, ElementId, ElementTooltip, EntityId,
    GlobalElementId, HighlightStyle, Hitbox, HitboxBehavior, InspectorElementId, LayoutId,
    MouseMoveEvent, Pixels, Point, Position, SharedString, Size, Style, StyledText, TooltipId,
    Window, canvas, div, point, px,
};

use crate::metrics::Text;
use crate::theme::ActiveTheme as _;

const MARGIN: Pixels = px(8.);
const OFFSET: Pixels = px(6.);
/// How long the pointer rests on an element before a perched tooltip shows. Long enough that
/// a pointer pausing on its way to a click raises none.
const DELAY: Duration = Duration::from_millis(800);
/// How wide a tooltip grows before its words wrap onto another line, so a long description
/// reads as a short paragraph rather than a strip across the window.
const MAX_WIDTH: Pixels = px(280.);

/// Where a tooltip sits relative to the element that owns it.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Perch {
    /// Centred below the element, or above it when the window has no room below.
    #[default]
    Below,
    /// Centred above the element, or below it when the window has no room above.
    Above,
    /// Centred to the right of the element, or to its left when the window has no room there.
    Trailing,
    /// Below and to the left of the pointer, shown the moment the pointer arrives and moved
    /// along with it. Near a window edge it stops at the window margin and waits there.
    Follow,
}

/// The bubble a hovered element shows. It is placed against the element's bounds as they were
/// when the pointer arrived, so it lands in the same spot wherever the pointer entered.
pub struct Tooltip {
    text: SharedString,
    raw: bool,
    perch: Perch,
    /// The owning element in window coordinates. A following tooltip ignores it.
    host: Bounds<Pixels>,
}

/// Attaches a tooltip to an element with the show delay its perch calls for. A tooltip perched
/// below or above adds an invisible child that records where the element sits.
pub trait Tipped: Sized {
    /// Shows the Fluent string `key` on hover.
    fn tip(self, key: impl Into<SharedString>, perch: Perch) -> Self;
    /// Shows `text` on hover as it is, without a Fluent lookup.
    fn tip_label(self, text: impl Into<SharedString>, perch: Perch) -> Self;
}

/// A line of text that shows itself in full in a tooltip when a truncating parent cut it short,
/// such as a title that ends in an ellipsis. Text that fits takes no hitbox, listener or element
/// state, so it costs what plain text costs. `id` keeps the tooltip's state across frames and
/// only has to be unique among the siblings under the nearest parent with an id.
pub struct ClippedText {
    id: ElementId,
    text: SharedString,
    styled: StyledText,
    perch: Perch,
    quiet: bool,
    /// What the tooltip says in place of the text itself.
    tip: Option<SharedString>,
}

/// What a `ClippedText` keeps from prepaint to paint while its text is cut short.
pub struct ClippedTip {
    tooltip: ElementTooltip,
    tooltip_id: Option<TooltipId>,
    hitbox: Hitbox,
}

/// Places a tooltip bubble centred against its host, on the preferred side when the window has
/// room there and on the other side otherwise, and keeps it inside the window margin. A
/// following bubble hangs below and left of a host that is the pointer itself.
struct Beside {
    host: Bounds<Pixels>,
    perch: Perch,
    child: AnyElement,
}

impl<E: StatefulInteractiveElement + ParentElement> Tipped for E {
    fn tip(self, key: impl Into<SharedString>, perch: Perch) -> Self {
        attach(self, key.into(), false, perch)
    }

    fn tip_label(self, text: impl Into<SharedString>, perch: Perch) -> Self {
        attach(self, text.into(), true, perch)
    }
}

impl ClippedText {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self {
            id: id.into(),
            styled: StyledText::new(text.clone()),
            text,
            perch: Perch::Below,
            quiet: false,
            tip: None,
        }
    }

    /// Styles byte ranges of the text, as `StyledText::with_highlights` does.
    pub fn highlights(
        mut self,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Self {
        self.styled = self.styled.with_highlights(highlights);
        self
    }

    /// Where the tooltip sits. `Perch::Follow` is not meant for it and falls back to below.
    pub fn perch(mut self, perch: Perch) -> Self {
        self.perch = perch;
        self
    }

    /// With `quiet`, draws the text without a tooltip, for text under an element whose own
    /// tooltip says something more useful.
    pub fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    /// Shows `tip` in the tooltip in place of the text, such as the names a cut-short line of
    /// links left out after this one.
    pub fn tip(mut self, tip: Option<SharedString>) -> Self {
        self.tip = tip;
        self
    }
}

impl Element for ClippedText {
    type RequestLayoutState = ();
    type PrepaintState = Option<ClippedTip>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.styled.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.styled
            .prepaint(None, inspector_id, bounds, state, window, cx);
        if self.quiet || !self.styled.layout().truncated() {
            return None;
        }
        // The global id and the element state are only made for text that is cut short. A
        // tooltip left over from a frame when it was is dropped with the unvisited state, and
        // one raised for other text is dropped when the text changes.
        let text = self.tip.clone().unwrap_or_else(|| self.text.clone());
        window.with_global_id(self.id.clone(), |global_id, window| {
            window.with_element_state(
                global_id,
                |state: Option<(SharedString, ElementTooltip)>, window| {
                    let tooltip = state
                        .filter(|(shown, _)| *shown == text)
                        .map(|(_, tooltip)| tooltip)
                        .unwrap_or_default();
                    let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                    let tip = ClippedTip {
                        tooltip_id: tooltip.prepaint(&hitbox, window),
                        hitbox,
                        tooltip: tooltip.clone(),
                    };
                    (Some(tip), (text, tooltip))
                },
            )
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        tip: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.styled
            .paint(None, inspector_id, bounds, state, &mut (), window, cx);
        let Some(tip) = tip.take() else {
            return;
        };
        let text = self.tip.clone().unwrap_or_else(|| self.text.clone());
        let perch = match self.perch {
            Perch::Follow => Perch::Below,
            perch => perch,
        };
        tip.tooltip.paint(
            tip.tooltip_id,
            &tip.hitbox,
            Some(DELAY),
            move |host, _, cx| {
                let text = text.clone();
                cx.new(|_| Tooltip {
                    text,
                    raw: true,
                    perch,
                    host,
                })
                .into()
            },
            window,
            cx,
        );
    }
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let follow = self.perch == Perch::Follow;
        let bubble = div()
            .max_w(MAX_WIDTH)
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_size(theme.text(Text::Small))
            .text_color(theme.popover_foreground)
            .child(match self.raw {
                true => self.text.clone(),
                false => i18n::lookup(&self.text, None),
            })
            .when(follow, |this| this.child(tracker(cx.entity_id())));

        let host = match follow {
            true => Bounds::new(window.mouse_position(), Default::default()),
            false => self.host,
        };
        Beside {
            host,
            perch: self.perch,
            child: bubble.into_any_element(),
        }
    }
}

impl Element for Beside {
    type RequestLayoutState = LayoutId;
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
        let child = self.child.request_layout(window, cx);
        let style = Style {
            position: Position::Absolute,
            display: Display::Flex,
            ..Style::default()
        };
        (window.request_layout(style, [child], cx), child)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let size = window.layout_bounds(*child).size;
        let viewport = window.viewport_size();
        let margin = MARGIN + window.client_inset().unwrap_or_default();

        let origin = spot(self.perch, self.host, size, viewport, margin);

        window.with_element_offset(origin - bounds.origin, |window| {
            self.child.prepaint(window, cx)
        });
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _child: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// Wires a tooltip into `element`. A perched tooltip also lays a recorder over the element so
/// the tooltip knows where the element stood, and a following one drops the hover delay.
fn attach<E>(element: E, text: SharedString, raw: bool, perch: Perch) -> E
where
    E: StatefulInteractiveElement + ParentElement,
{
    match perch {
        Perch::Follow => element
            .tooltip_show_delay(Duration::ZERO)
            .tooltip(move |_, cx| {
                let text = text.clone();
                cx.new(|_| Tooltip {
                    text,
                    raw,
                    perch,
                    host: Bounds::default(),
                })
                .into()
            }),
        Perch::Below | Perch::Above | Perch::Trailing => {
            let host = Rc::new(Cell::new(None));
            element
                .child(recorder(host.clone()))
                .tooltip_show_delay(DELAY)
                .tooltip(move |window, cx| {
                    let text = text.clone();
                    let host = host.get().unwrap_or_else(|| {
                        Bounds::new(window.mouse_position(), Default::default())
                    });
                    cx.new(|_| Tooltip {
                        text,
                        raw,
                        perch,
                        host,
                    })
                    .into()
                })
        }
    }
}

/// Covers its parent without painting anything and stores the parent's bounds each frame.
fn recorder(host: Rc<Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement {
    canvas(move |bounds, _, _| host.set(Some(bounds)), |_, _, _, _| {})
        .absolute()
        .inset_0()
}

/// Where a bubble of `size` goes against `host` in a `viewport`, kept `margin` inside every edge.
fn spot(
    perch: Perch,
    host: Bounds<Pixels>,
    size: Size<Pixels>,
    viewport: Size<Pixels>,
    margin: Pixels,
) -> Point<Pixels> {
    let (x, y) = match perch {
        Perch::Follow => (host.left() - OFFSET - size.width, host.top() + OFFSET),
        Perch::Trailing => {
            let right = host.right() + OFFSET;
            let left = host.left() - OFFSET - size.width;
            let fits_right = right + size.width <= viewport.width - margin;
            let x = match fits_right || left < margin {
                true => right,
                false => left,
            };
            (x, host.center().y - size.height / 2.)
        }
        perch => {
            let below = host.bottom() + OFFSET;
            let above = host.top() - OFFSET - size.height;
            let fits_below = below + size.height <= viewport.height - margin;
            let fits_above = above >= margin;
            let up = match perch == Perch::Above {
                true => fits_above || !fits_below,
                false => fits_above && !fits_below,
            };
            let y = match up {
                true => above,
                false => below,
            };
            (host.center().x - size.width / 2., y)
        }
    };
    point(
        inside(x, size.width, viewport.width, margin),
        inside(y, size.height, viewport.height, margin),
    )
}

/// Moves a span starting at `start` to a whole pixel that keeps it `margin` inside `0..limit`,
/// keeping the start edge visible when the span is too long to fit.
fn inside(start: Pixels, len: Pixels, limit: Pixels, margin: Pixels) -> Pixels {
    start
        .round()
        .min((limit - margin - len).floor())
        .max(margin.ceil())
}

/// Notifies the tooltip `view` on every pointer move so a following tooltip renders at the new
/// position. Only the tooltip is dirtied, so cached views under it replay instead of rebuilding.
fn tracker(view: EntityId) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    cx.notify(view);
                }
            })
        },
    )
    .absolute()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A following bubble slides down with the pointer until it meets the bottom margin, then
    /// stays there, without dipping into the margin first.
    #[test]
    fn follow_stops_at_the_margin() {
        let size = Size::new(px(120.), px(30.5));
        let viewport = Size::new(px(800.), px(600.));
        let margin = px(18.);
        let floor = (viewport.height - margin - size.height).floor();
        let mut last = px(0.);
        for y in 500..600 {
            let pointer = Bounds::new(point(px(400.), px(y as f32)), Size::default());
            let top = spot(Perch::Follow, pointer, size, viewport, margin).y;
            assert!(top <= floor, "pointer at {y} put the bubble at {top:?}");
            assert!(top >= last, "pointer at {y} moved the bubble back up");
            last = top;
        }
        assert_eq!(last, floor);
    }
}
