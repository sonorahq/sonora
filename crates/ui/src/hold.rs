use std::cell::RefCell;
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Axis, Bounds, ElementId, Global, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Point, ScrollHandle, Size, Window, px,
};

use crate::glide::Glide;

/// How much a scrolling region's width has to change before its content is held in place.
const RESIZED: Pixels = px(0.5);

/// Keeps what sits at the leading edge of a scrolling region in place when the region changes
/// width and its content reflows. Each frame it notes which item or row the edge falls in and how
/// far into it, and on the frame the width changes it scrolls that spot back to the edge, in the
/// same frame and from the new layout. It wraps the element that scrolls and adds no layout of its
/// own. Only `held` items and `Deck`s built with `hold` under it are anchors, and the innermost
/// one under the edge wins, or the first one after it when the edge falls in a gap or padding.
/// While inactive it keeps taking notes but leaves the scroll alone.
pub struct Hold {
    id: ElementId,
    axis: Axis,
    scroll: ScrollHandle,
    active: bool,
    reflowed: bool,
    /// The anchor held in place of the spot at the edge.
    keep: Option<ElementId>,
    /// Where along the region the kept anchor stands when the region resizes or moves,
    /// as a share of its height.
    pin: Option<f32>,
    /// The glide that moves the scroll, settled when a pin places the scroll itself.
    glide: Option<Glide>,
    child: AnyElement,
    frame: Option<Rc<RefCell<Frame>>>,
}

/// An item of a held region, anchored by its `key`, which has to stay the same across frames and
/// be unique among the anchors of the region. It adds no layout of its own.
pub struct Held {
    key: ElementId,
    child: AnyElement,
    layout: Option<LayoutId>,
}

/// The rows of a `Deck` that anchors its hold. `keys` names the first item each row starts with,
/// for a grid whose rows regroup their items when it reflows. Without keys a row is its own item.
#[derive(Clone)]
pub struct Run {
    pub(crate) rows: Vec<Pixels>,
    pub(crate) gap: Pixels,
    pub(crate) keys: Option<Rc<[usize]>>,
}

/// What a hold remembers from the frame before: the width it was laid out at and where its edge
/// fell, innermost anchor last.
#[derive(Default)]
struct Memory {
    width: Option<Pixels>,
    /// The origin and length of the scrolling region along its axis last frame.
    view: Option<(Pixels, Pixels)>,
    marks: Vec<Mark>,
    kept: Option<Kept>,
    /// The first anchor after the edge on a frame with no mark, for gaps and padding.
    next: Option<Kept>,
}

/// Where the kept anchor was laid out: how far into the content its leading edge sat, leaving
/// the scroll out, so a scroll made since that frame is kept rather than undone.
#[derive(Clone)]
struct Kept {
    id: ElementId,
    start: Pixels,
}

/// Where the edge fell in one anchor: which item, and how far into it as a share of its length.
#[derive(Clone)]
struct Mark {
    id: ElementId,
    key: usize,
    share: f32,
}

/// What a hold gathers from its content during one frame: the anchors laid out under it, and
/// the marks they leave while they are prepainted against the edge.
struct Frame {
    axis: Axis,
    edge: Pixels,
    anchors: Vec<Anchor>,
    marks: Vec<Mark>,
}

struct Anchor {
    id: ElementId,
    layout: LayoutId,
    run: Option<Run>,
}

/// The holds an element is being laid out or prepainted under, innermost last.
#[derive(Default)]
struct Holds(Vec<Rc<RefCell<Frame>>>);

impl Global for Holds {}

impl Hold {
    /// Holds the element that scrolls along `axis` through `scroll`. `id` is that element's id,
    /// which keys what the hold remembers between frames.
    pub fn new(
        id: impl Into<ElementId>,
        axis: Axis,
        scroll: &ScrollHandle,
        child: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            axis,
            scroll: scroll.clone(),
            active: true,
            reflowed: false,
            keep: None,
            pin: None,
            glide: None,
            child: child.into_any_element(),
            frame: None,
        }
    }

    /// Leaves the scroll alone while `active` is false, for a region that places itself, such as
    /// lyrics following the line being sung.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Holds this frame even though the width stayed, for content that reflows a frame after
    /// the region resized, such as text the caller wraps to the width it measured last frame.
    pub fn reflowed(mut self, reflowed: bool) -> Self {
        self.reflowed = reflowed;
        self
    }

    /// Keeps the kept anchor at `share` of the region's height when the region resizes or moves.
    /// The lyrics sheet uses this to hold the verse being sung on its pin while the panel around
    /// it changes.
    pub fn pin(mut self, share: f32) -> Self {
        self.pin = Some(share);
        self
    }

    /// Stops `glide` when a pin places the scroll itself, so a glide under way settles at the
    /// pin instead of carrying its remaining travel past it.
    pub fn glide(mut self, glide: Glide) -> Self {
        self.glide = Some(glide);
        self
    }

    /// Holds the `held` item `key` in place of the spot at the edge, for a region that keeps one
    /// item in view, such as lyrics on the line being sung. Only what the reflow moves is taken
    /// back, so a glide under way carries on. Without it, or while that item was not laid out the
    /// frame before, the edge is held.
    pub fn keep(mut self, key: Option<ElementId>) -> Self {
        self.keep = key;
        self
    }
}

impl Run {
    /// The row that holds the item `key`, or `None` without rows.
    fn index_of(&self, key: usize) -> Option<usize> {
        let last = self.rows.len().checked_sub(1)?;
        match &self.keys {
            Some(keys) => Some(
                keys.partition_point(|first| *first <= key)
                    .saturating_sub(1),
            ),
            None => Some(key.min(last)),
        }
        .map(|index| index.min(last))
    }

    fn key_of(&self, index: usize) -> usize {
        match &self.keys {
            Some(keys) => keys.get(index).copied().unwrap_or(index),
            None => index,
        }
    }
}

/// Anchors `child` to the hold it is laid out under by `key`.
pub fn held(key: impl Into<ElementId>, child: impl IntoElement) -> Held {
    Held {
        key: key.into(),
        child: child.into_any_element(),
        layout: None,
    }
}

/// Registers a deck laid out under a hold along its axis as an anchor of that hold.
pub(crate) fn register_run(id: &ElementId, layout: LayoutId, run: Run, across: bool, cx: &mut App) {
    if let Some(frame) = nearest(Some(axis_of(across)), cx) {
        frame.borrow_mut().anchors.push(Anchor {
            id: id.clone(),
            layout,
            run: Some(run),
        });
    }
}

/// Notes where the edge of the hold a deck is prepainted under falls among its rows, when it
/// falls in them at all. `lead` is where the deck's run begins on screen.
pub(crate) fn mark_run(id: &ElementId, run: &Run, lead: Pixels, across: bool, cx: &mut App) {
    let Some(frame) = nearest(Some(axis_of(across)), cx) else {
        return;
    };
    let mut frame = frame.borrow_mut();
    let depth = frame.edge - lead;
    let mut top = Pixels::ZERO;
    for (index, row) in run.rows.iter().enumerate() {
        if depth >= top && depth < top + *row {
            frame.marks.push(Mark {
                id: id.clone(),
                key: run.key_of(index),
                share: share(depth - top, *row),
            });
            return;
        }
        top += *row + run.gap;
    }
}

impl gpui::Element for Hold {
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
        let frame = Rc::new(RefCell::new(Frame {
            axis: self.axis,
            edge: Pixels::ZERO,
            anchors: Vec::new(),
            marks: Vec::new(),
        }));
        cx.default_global::<Holds>().0.push(frame.clone());
        let layout = self.child.request_layout(window, cx);
        cx.default_global::<Holds>().0.pop();
        self.frame = Some(frame);

        (layout, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let Some(frame) = self.frame.clone() else {
            self.child.prepaint(window, cx);
            return;
        };
        let axis = self.axis;
        let global = window.with_global_id(self.id.clone(), |global, _| global.clone());
        window.with_element_state::<Memory, _>(&global, |memory, window| {
            let mut memory = memory.unwrap_or_default();
            let view_origin = along(bounds.origin, axis);
            let view_length = length(bounds.size, axis);
            let view_moved = memory
                .view
                .replace((view_origin, view_length))
                .is_some_and(|(origin, length)| origin != view_origin || length != view_length);
            let resized = memory
                .width
                .is_some_and(|width| self.reflowed || (width - bounds.size.width).abs() >= RESIZED);
            let (pinned, absolute) = match (self.keep.as_ref(), self.pin) {
                (Some(keep), Some(share)) if resized || view_moved => {
                    match pin_depth(&frame.borrow(), keep, bounds, axis, share, window) {
                        Some(depth) => (Some(depth), true),
                        None => (
                            resized
                                .then(|| {
                                    depth(
                                        &frame.borrow(),
                                        &memory,
                                        self.keep.as_ref(),
                                        bounds,
                                        &self.scroll,
                                        window,
                                    )
                                })
                                .flatten(),
                            false,
                        ),
                    }
                }
                _ if resized => (
                    depth(
                        &frame.borrow(),
                        &memory,
                        self.keep.as_ref(),
                        bounds,
                        &self.scroll,
                        window,
                    ),
                    false,
                ),
                _ => (None, false),
            };
            if self.active
                && let Some(depth) = pinned
            {
                match (absolute, &self.glide) {
                    (true, Some(glide)) => glide.pin(&self.scroll, axis, depth),
                    _ => {
                        let offset = self.scroll.offset();
                        self.scroll.set_offset(match axis {
                            Axis::Horizontal => Point::new(-depth, offset.y),
                            Axis::Vertical => Point::new(offset.x, -depth),
                        });
                    }
                }
            }

            {
                let mut frame = frame.borrow_mut();
                frame.edge = along(bounds.origin, axis);
                frame.marks.clear();
            }
            cx.default_global::<Holds>().0.push(frame.clone());
            self.child.prepaint(window, cx);
            cx.default_global::<Holds>().0.pop();

            memory.width = Some(bounds.size.width);
            memory.marks = std::mem::take(&mut frame.borrow_mut().marks);
            let frame = frame.borrow();
            memory.kept = self.keep.clone().and_then(|id| {
                let start = laid_start(&frame, &id, bounds, window)?;
                Some(Kept { id, start })
            });
            memory.next = match memory.marks.is_empty() {
                true => next_anchor(&frame, bounds, &self.scroll, window),
                false => None,
            };
            ((), memory)
        });
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

impl gpui::Element for Held {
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
        let layout = self.child.request_layout(window, cx);
        self.layout = Some(layout);
        if let Some(frame) = nearest(None, cx) {
            frame.borrow_mut().anchors.push(Anchor {
                id: self.key.clone(),
                layout,
                run: None,
            });
        }

        (layout, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if let Some(frame) = nearest(None, cx) {
            let mut frame = frame.borrow_mut();
            let axis = frame.axis;
            let depth = frame.edge - along(bounds.origin, axis);
            let length = length(bounds.size, axis);
            if depth >= Pixels::ZERO && depth < length {
                frame.marks.push(Mark {
                    id: self.key.clone(),
                    key: 0,
                    share: share(depth, length),
                });
            }
        }
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// How far into the content the kept anchor must scroll to stand at `share` of the viewport's
/// height from its origin, with the content above the top clamped as the scroll itself would.
fn pin_depth(
    frame: &Frame,
    keep: &ElementId,
    bounds: Bounds<Pixels>,
    axis: Axis,
    share: f32,
    window: &mut Window,
) -> Option<Pixels> {
    let anchor = frame.anchors.iter().find(|anchor| &anchor.id == keep)?;
    let laid = window.layout_bounds(anchor.layout);
    Some(pinned_depth(
        along(bounds.origin, axis),
        length(bounds.size, axis),
        along(laid.origin, axis),
        share,
    ))
}

fn pinned_depth(view: Pixels, length: Pixels, anchor: Pixels, share: f32) -> Pixels {
    (anchor - view - length * share).max(Pixels::ZERO)
}

/// How far into the content the edge has to be scrolled to stand where the last frame's marks
/// say it stood, using this frame's layout. The innermost mark whose anchor is laid out under
/// this hold again wins, and `None` means none is.
fn place(
    frame: &Frame,
    marks: &[Mark],
    bounds: Bounds<Pixels>,
    window: &mut Window,
) -> Option<Pixels> {
    let axis = frame.axis;
    marks.iter().rev().find_map(|mark| {
        let anchor = frame.anchors.iter().find(|anchor| anchor.id == mark.id)?;
        let laid = window.layout_bounds(anchor.layout);
        let start = along(laid.origin, axis) - along(bounds.origin, axis);
        let (top, length) = match &anchor.run {
            Some(run) => {
                let index = run.index_of(mark.key)?;
                let top = run.rows[..index]
                    .iter()
                    .fold(Pixels::ZERO, |top, row| top + *row + run.gap);
                (top, run.rows[index])
            }
            None => (Pixels::ZERO, length(laid.size, axis)),
        };
        Some((start + top + length * mark.share).max(Pixels::ZERO))
    })
}

/// How far into the content the edge has to be scrolled to hold what the last frame noted, the
/// kept anchor when it is still the one to keep and is laid out again, and the spot at the edge
/// otherwise.
fn depth(
    frame: &Frame,
    memory: &Memory,
    keep: Option<&ElementId>,
    bounds: Bounds<Pixels>,
    scroll: &ScrollHandle,
    window: &mut Window,
) -> Option<Pixels> {
    let depth = -along(scroll.offset(), frame.axis);
    let kept = memory.kept.as_ref().filter(|kept| Some(&kept.id) == keep);
    let kept = kept.and_then(|kept| {
        let start = laid_start(frame, &kept.id, bounds, window)?;
        Some((depth + start - kept.start).max(Pixels::ZERO))
    });
    kept.or_else(|| place(frame, &memory.marks, bounds, window))
        .or_else(|| {
            let next = memory.next.as_ref()?;
            let start = laid_start(frame, &next.id, bounds, window)?;
            Some((depth + start - next.start).max(Pixels::ZERO))
        })
}

/// The first anchor standing after the leading edge of `scroll` this frame.
fn next_anchor(
    frame: &Frame,
    bounds: Bounds<Pixels>,
    scroll: &ScrollHandle,
    window: &mut Window,
) -> Option<Kept> {
    let axis = frame.axis;
    let depth = -along(scroll.offset(), axis);
    let origin = along(bounds.origin, axis);
    frame.anchors.iter().fold(None, |next, anchor| {
        let laid = window.layout_bounds(anchor.layout);
        let start = along(laid.origin, axis) - origin;
        if start < depth || length(laid.size, axis) <= Pixels::ZERO {
            return next;
        }
        match next {
            Some(best) if best.start <= start => Some(best),
            _ => Some(Kept {
                id: anchor.id.clone(),
                start,
            }),
        }
    })
}

/// How far into the content the anchor `id` is laid out this frame, leaving the scroll out, or
/// `None` when it is not laid out under this hold.
fn laid_start(
    frame: &Frame,
    id: &ElementId,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) -> Option<Pixels> {
    let anchor = frame.anchors.iter().find(|anchor| &anchor.id == id)?;
    let laid = window.layout_bounds(anchor.layout);
    Some(along(laid.origin, frame.axis) - along(bounds.origin, frame.axis))
}

/// The innermost hold being laid out or prepainted, along `axis` when one is given.
fn nearest(axis: Option<Axis>, cx: &mut App) -> Option<Rc<RefCell<Frame>>> {
    cx.default_global::<Holds>()
        .0
        .iter()
        .rev()
        .find(|frame| axis.is_none_or(|axis| frame.borrow().axis == axis))
        .cloned()
}

fn axis_of(across: bool) -> Axis {
    match across {
        true => Axis::Horizontal,
        false => Axis::Vertical,
    }
}

fn along(point: Point<Pixels>, axis: Axis) -> Pixels {
    match axis {
        Axis::Horizontal => point.x,
        Axis::Vertical => point.y,
    }
}

fn length(size: Size<Pixels>, axis: Axis) -> Pixels {
    match axis {
        Axis::Horizontal => size.width,
        Axis::Vertical => size.height,
    }
}

fn share(into: Pixels, length: Pixels) -> f32 {
    match length > Pixels::ZERO {
        true => (into / length).clamp(0., 1.),
        false => 0.,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::prelude::*;
    use gpui::{Context, TestAppContext, div, point, size};

    struct Pinned {
        pad: Pixels,
        reflowed: bool,
        scroll: ScrollHandle,
        glide: Glide,
        anchor: ElementId,
    }

    impl Render for Pinned {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let surface = div()
                .id("lyrics")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .pt(self.pad)
                .child(div().h(px(300.)))
                .child(held(self.anchor.clone(), div().w_full().h(px(100.))))
                .child(div().h(px(1000.)));
            let hold = Hold::new("lyrics-hold", Axis::Vertical, &self.scroll, surface)
                .reflowed(self.reflowed)
                .keep(Some(self.anchor.clone()))
                .pin(0.3)
                .glide(self.glide.clone());
            div().size_full().child(hold)
        }
    }

    struct Manual {
        pad: Pixels,
        reflowed: bool,
        scroll: ScrollHandle,
        tail: Pixels,
    }

    impl Manual {
        fn new(pad: Pixels) -> Self {
            Self {
                pad,
                reflowed: false,
                scroll: ScrollHandle::new(),
                tail: px(1000.),
            }
        }
    }

    impl Render for Manual {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let surface = div()
                .id("manual")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .pt(self.pad)
                .flex()
                .flex_col()
                .gap(px(20.))
                .child(held("first", div().w_full().h(px(100.)).flex_none()))
                .child(held("second", div().w_full().h(px(100.)).flex_none()))
                .child(held("third", div().w_full().h(px(100.)).flex_none()))
                .child(div().h(self.tail).flex_none());
            div().size_full().child(
                Hold::new("manual-hold", Axis::Vertical, &self.scroll, surface)
                    .reflowed(self.reflowed),
            )
        }
    }

    fn scrolled(cx: &mut TestAppContext, at: Pixels) -> Pixels {
        let (page, mut cx) = cx.add_window_view(|_, _| Manual::new(px(120.)));
        cx.update(|window, _| window.set_scale_factor(1.));
        let scroll = page.read_with(&cx, |page, _| page.scroll.clone());
        cx.simulate_resize(size(px(400.), px(400.)));
        cx.run_until_parked_with_frame();

        page.update(&mut cx, |page, cx| {
            page.scroll.set_offset(point(px(0.), -at));
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        assert_eq!(scroll.offset().y, -at);

        page.update(&mut cx, |page, cx| {
            page.pad = px(170.);
            page.reflowed = true;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        let moved = -scroll.offset().y;
        assert!(moved >= Pixels::ZERO && moved <= scroll.max_offset().y);
        moved
    }

    #[test]
    fn pinned_depth_keeps_the_anchor_at_its_share_of_the_view() {
        let before = pinned_depth(px(100.), px(400.), px(500.), 0.3);
        assert_eq!(before, px(280.));

        let after = pinned_depth(px(0.), px(500.), px(500.), 0.3);
        assert_eq!(after, px(350.), "an expanding panel re-pins the line");
        assert_eq!(pinned_depth(px(0.), px(500.), px(100.), 0.3), px(0.));
    }

    #[gpui::test]
    fn top_padding_reflow_pins_the_kept_line_when_the_view_holds_still(cx: &mut TestAppContext) {
        let (page, mut cx) = cx.add_window_view(|_, _| Pinned {
            pad: px(120.),
            reflowed: false,
            scroll: ScrollHandle::new(),
            glide: Glide::default(),
            anchor: ElementId::from("line"),
        });
        cx.update(|window, _| window.set_scale_factor(1.));
        let (scroll, glide) =
            page.read_with(&cx, |page, _| (page.scroll.clone(), page.glide.clone()));

        // A 400px view with 120px of slack; the held line starts 420px down the content.
        cx.simulate_resize(size(px(400.), px(400.)));
        cx.run_until_parked_with_frame();

        // The view grows to 500px while the old top padding is still laid out.
        cx.simulate_resize(size(px(400.), px(500.)));
        cx.run_until_parked_with_frame();
        assert_eq!(scroll.offset().y, px(-270.));

        // The next frame moves the top padding to 150px with the viewport unchanged, while a
        // glide is heading elsewhere.
        cx.update(|window, _| {
            scroll.set_offset(point(px(0.), px(-270.)));
            glide.sync(&scroll);
            glide.aim(&scroll, point(px(0.), px(-600.)), window);
        });
        assert!(glide.gliding());
        page.update(&mut cx, |page, cx| {
            page.pad = px(150.);
            page.reflowed = true;
            cx.notify();
        });
        cx.run_until_parked_with_frame();

        assert_eq!(scroll.offset().y, px(-300.));
        assert_eq!(glide.goal(&scroll).y, px(-300.));
        assert!(!glide.gliding(), "the reflow settles the glide on the pin");
    }

    #[gpui::test]
    fn manual_hold_keeps_the_edge_inside_a_row(cx: &mut TestAppContext) {
        assert_eq!(scrolled(cx, px(150.)), px(200.));
    }

    #[gpui::test]
    fn manual_hold_keeps_the_edge_in_a_row_gap(cx: &mut TestAppContext) {
        assert_eq!(scrolled(cx, px(230.)), px(280.));
    }

    #[gpui::test]
    fn manual_hold_keeps_the_edge_in_leading_padding(cx: &mut TestAppContext) {
        assert_eq!(scrolled(cx, px(60.)), px(110.));
        assert_eq!(scrolled(cx, px(0.)), px(50.));
    }

    #[gpui::test]
    fn manual_hold_stays_in_bounds_when_the_content_cannot_scroll(cx: &mut TestAppContext) {
        let (page, mut cx) = cx.add_window_view(|_, _| Manual {
            tail: px(0.),
            ..Manual::new(px(120.))
        });
        cx.update(|window, _| window.set_scale_factor(1.));
        let scroll = page.read_with(&cx, |page, _| page.scroll.clone());
        cx.simulate_resize(size(px(400.), px(800.)));
        cx.run_until_parked_with_frame();

        page.update(&mut cx, |page, cx| {
            page.pad = px(170.);
            page.reflowed = true;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        assert_eq!(scroll.max_offset().y, px(0.));
        assert_eq!(scroll.offset().y, px(0.));
    }
}
