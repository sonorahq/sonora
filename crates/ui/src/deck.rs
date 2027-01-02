use std::collections::HashMap;
use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, ElementId, Entity, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Render, Size, Style, StyleRefinement, Window, div, point,
    relative, size,
};

use crate::artwork::PREFETCH_REACH;
use crate::fed::Fed as _;
use crate::hold::{Run, mark_run, register_run};
use crate::table::Viewport;
use crate::unseen::{Reach, Unseen};

type Draw = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;
type Measure = Box<dyn Fn(Pixels, &mut Window, &mut App)>;

/// A run of rows of known heights inside a scrolling region, of which only the ones in view are
/// built. Rows within `PREFETCH_REACH` of the view are laid out unseen as well, one of them per
/// frame in turn, so their covers are loading before they scroll in. The element takes the extent
/// of the whole run, so the region scrolls and its scrollbar measures as if every row were there,
/// and it finds the rows on screen from its own bounds and the region's clip while it is laid
/// out, so it is never a frame behind the scroll and needs nothing measured by its caller.
/// `across` turns the run sideways for a rail. A rail its page has scrolled away builds none of its
/// rows, and lays the ones it would show out unseen at once so their covers load.
pub struct Deck {
    id: ElementId,
    style: StyleRefinement,
    rows: Vec<Pixels>,
    gap: Pixels,
    across: bool,
    held: bool,
    replayed: bool,
    stale: bool,
    keys: Option<Rc<[usize]>>,
    draw: Option<Draw>,
    measure: Option<Measure>,
}

impl Deck {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            style: StyleRefinement::default(),
            rows: Vec::new(),
            gap: Pixels::ZERO,
            across: false,
            held: false,
            replayed: false,
            stale: false,
            keys: None,
            draw: None,
            measure: None,
        }
    }

    pub fn across(mut self) -> Self {
        self.across = true;
        self
    }

    /// Draws each row as a view of its own, which a scroll moves as it was drawn before. A row is
    /// drawn again once something in it changes or its owner draws for more than a scroll, so
    /// `draw` may only show what the owner is notified about. What the elements of a row keep
    /// between frames belongs to the place of the row, so it is lost when an item moves to another.
    pub fn replayed(mut self) -> Self {
        self.replayed = true;
        self
    }

    /// Draws every row of a [`replayed`](Self::replayed) deck again this frame, for an owner that
    /// packs its rows anew inside its own `render`, as the library does once its page fits another
    /// number of columns. Nothing notified it, so the frame passes for a scroll.
    pub fn stale(mut self, stale: bool) -> Self {
        self.stale = stale;
        self
    }

    /// Makes the rows anchors of the `Hold` the deck scrolls under, so the row at the region's
    /// edge stays there when the region changes width.
    pub fn hold(mut self) -> Self {
        self.held = true;
        self
    }

    /// Like `hold`, for a grid whose rows regroup their items as it reflows. `keys` names the
    /// first item of each row, so the row that comes to hold the item at the edge is the anchor.
    pub fn hold_items(mut self, keys: impl IntoIterator<Item = usize>) -> Self {
        self.held = true;
        self.keys = Some(keys.into_iter().collect());
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = Pixels>) -> Self {
        self.rows = rows.into_iter().collect();
        self
    }

    pub fn gap(mut self, gap: Pixels) -> Self {
        self.gap = gap;
        self
    }

    /// Builds the row at an index. Asked only for the rows in view, every frame they are unless
    /// the deck is [`replayed`](Self::replayed).
    pub fn draw(
        mut self,
        draw: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.draw = Some(Rc::new(draw));
        self
    }

    /// Reports where the run's leading edge landed, in window coordinates, once it is laid
    /// out. A caller that aims a scroll at one of the rows needs that to know how far down the
    /// region the run begins.
    pub fn on_measure(mut self, measure: impl Fn(Pixels, &mut Window, &mut App) + 'static) -> Self {
        self.measure = Some(Box::new(measure));
        self
    }

    pub fn tops(rows: &[Pixels], gap: Pixels) -> Vec<Pixels> {
        tops(rows, gap)
    }

    pub fn at(rows: &[Pixels], gap: Pixels, offset: Pixels) -> (usize, Pixels) {
        if rows.is_empty() {
            return (0, Pixels::ZERO);
        }

        let tops = tops(rows, gap);
        let index = passed(&tops, rows, offset).min(rows.len() - 1);
        (index, (offset - tops[index]).max(Pixels::ZERO))
    }

    /// The rows in view and near it, for a run whose leading edge is at `lead`.
    fn reach(&self, tops: &[Pixels], lead: Pixels, window: &Window) -> Reach {
        // The region clips to its own bounds, so the mask is the part of the run on screen.
        let view = window.content_mask().bounds;
        let (top, length, breadth) = match self.across {
            true => (view.origin.x - lead, view.size.width, view.size.height),
            false => (view.origin.y - lead, view.size.height, view.size.width),
        };
        let within = |top: Pixels, height: Pixels| {
            let viewport = Viewport {
                top,
                height,
                ..Viewport::default()
            };
            span(tops, &self.rows, viewport)
        };
        let ahead = length * PREFETCH_REACH;
        let near = within(top - ahead, length + ahead * 2.);
        let shown = within(top, length);
        // Scrolled out the other way, as a rail below the end of its page is, nothing shows.
        match breadth <= Pixels::ZERO {
            true => Reach {
                near,
                drawn: shown.start..shown.start,
                at_once: shown,
            },
            false => Reach {
                near,
                drawn: shown,
                at_once: 0..0,
            },
        }
    }

    /// Where the row at `index` lands in the run laid out at `bounds`.
    fn place(&self, index: usize, tops: &[Pixels], bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        let (offset, size) = match self.across {
            true => (
                point(tops[index], Pixels::ZERO),
                size(self.rows[index], bounds.size.height),
            ),
            false => (
                point(Pixels::ZERO, tops[index]),
                size(bounds.size.width, self.rows[index]),
            ),
        };
        Bounds::new(bounds.origin + offset, size)
    }
}

impl Styled for Deck {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// A row of a [`Deck::replayed`] deck.
struct Row {
    index: usize,
    draw: Draw,
}

impl Render for Row {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .overflow_hidden()
            .child((self.draw)(self.index, window, cx))
    }
}

/// The rows a deck showed in its last frame, by index.
#[derive(Default)]
struct Rows(HashMap<usize, Entity<Row>>);

impl Rows {
    /// The rows at `shown`, which build with `draw` from now on. The others are dropped.
    fn show(&mut self, shown: Range<usize>, draw: &Draw, cx: &mut App) -> Vec<Entity<Row>> {
        let mut before = std::mem::take(&mut self.0);
        shown
            .map(|index| {
                let draw = draw.clone();
                let row = match before.remove(&index) {
                    Some(row) => {
                        row.update(cx, |row, _| row.draw = draw);
                        row
                    }
                    None => cx.new(|_| Row { index, draw }),
                };
                self.0.insert(index, row.clone());
                row
            })
            .collect()
    }
}

/// What a deck learns while it is laid out.
pub struct Asked {
    run: Option<Run>,
    /// Whether the view around the deck draws for more than a scroll. Only its layout can tell,
    /// since a view that is not cached is prepainted as a part of the one around it.
    changed: bool,
}

impl Element for Deck {
    type RequestLayoutState = Asked;
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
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
        let reach = extent(&self.rows, self.gap);
        let mut style = Style::default();
        match self.across {
            true => {
                style.size.width = reach.into();
                style.size.height = relative(1.).into();
            }
            false => {
                style.size.width = relative(1.).into();
                style.size.height = reach.into();
            }
        }
        style.flex_shrink = 0.;
        style.refine(&self.style);

        let layout = window.request_layout(style, [], cx);
        let run = self.held.then(|| Run {
            rows: self.rows.clone(),
            gap: self.gap,
            keys: self.keys.clone(),
        });
        if let Some(run) = &run {
            register_run(&self.id, layout, run.clone(), self.across, cx);
        }
        let changed = self.stale || !window.only_scrolled();
        (layout, Asked { run, changed })
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        asked: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let across = self.across;
        let lead = match across {
            true => bounds.origin.x,
            false => bounds.origin.y,
        };
        if let Some(run) = &asked.run {
            mark_run(&self.id, run, lead, across, cx);
        }
        if let Some(measure) = &self.measure {
            measure(lead, window, cx);
        }
        let (Some(draw), Some(id)) = (self.draw.clone(), id) else {
            return Vec::new();
        };

        let tops = tops(&self.rows, self.gap);
        let reach = self.reach(&tops, lead, window);
        let mut views = match self.replayed {
            true => window.with_element_state::<Rows, _>(id, |rows, _| {
                let mut rows = rows.unwrap_or_default();
                (rows.show(reach.drawn.clone(), &draw, cx), rows)
            }),
            false => Vec::new(),
        }
        .into_iter();

        let mut built = Vec::with_capacity(reach.drawn.len() + 1);
        for index in reach.drawn.clone() {
            let place = self.place(index, &tops, bounds);
            let row = match views.next() {
                Some(row) => row
                    .compared(
                        StyleRefinement::default()
                            .w(place.size.width)
                            .h(place.size.height),
                        asked.changed,
                    )
                    .movable()
                    .into_any_element(),
                None => div()
                    .overflow_hidden()
                    .w(place.size.width)
                    .h(place.size.height)
                    .child(draw(index, window, cx))
                    .into_any_element(),
            };
            built.push(prepainted(row, place, window, cx));
        }
        if reach.near != reach.drawn {
            let unseen = window.with_element_state::<Entity<Unseen>, _>(id, |unseen, _| {
                let unseen = unseen.unwrap_or_else(|| cx.new(|_| Unseen::new()));
                (unseen.clone(), unseen)
            });
            let unseen = Unseen::element(&unseen, reach, asked.changed, draw, cx);
            let place = Bounds::new(bounds.origin, Size::default());
            built.push(prepainted(unseen, place, window, cx));
        }
        built
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        built: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        for element in built {
            element.paint(window, cx);
        }
    }
}

/// `element` laid out and prepainted at `place`, in window coordinates.
fn prepainted(
    mut element: AnyElement,
    place: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    element.layout_as_root(place.size.map(AvailableSpace::Definite), window, cx);
    element.prepaint_at(place.origin, window, cx);
    element
}

fn tops(rows: &[Pixels], gap: Pixels) -> Vec<Pixels> {
    let mut top = Pixels::ZERO;
    rows.iter()
        .map(|height| {
            let start = top;
            top += *height + gap;
            start
        })
        .collect()
}

fn extent(rows: &[Pixels], gap: Pixels) -> Pixels {
    match rows.is_empty() {
        true => Pixels::ZERO,
        false => {
            rows.iter()
                .fold(Pixels::ZERO, |total, height| total + *height)
                + gap * (rows.len() - 1) as f32
        }
    }
}

/// The rows that overlap the viewport, `top` being how far into the run the viewport starts.
fn span(tops: &[Pixels], rows: &[Pixels], viewport: Viewport) -> Range<usize> {
    if tops.is_empty() {
        return 0..0;
    }

    let bottom = viewport.top + viewport.height;
    let first = passed(tops, rows, viewport.top);
    let last = tops.partition_point(|top| *top < bottom);

    first..last.max(first)
}

fn passed(tops: &[Pixels], rows: &[Pixels], top: Pixels) -> usize {
    let mut low = 0;
    let mut high = tops.len();
    while low < high {
        let mid = (low + high) / 2;
        match tops[mid] + rows[mid] <= top {
            true => low = mid + 1,
            false => high = mid,
        }
    }
    low
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::{Deck, extent, span, tops};
    use crate::table::Viewport;

    fn heights(count: usize, height: f32) -> Vec<gpui::Pixels> {
        (0..count).map(|_| px(height)).collect()
    }

    #[test]
    fn tops_stack_rows_with_gaps() {
        let rows = heights(3, 100.);

        assert_eq!(tops(&rows, px(10.)), [px(0.), px(110.), px(220.)]);
    }

    #[test]
    fn extent_covers_every_row_and_the_gaps_between() {
        assert_eq!(extent(&heights(3, 100.), px(10.)), px(320.));
        assert_eq!(extent(&heights(1, 100.), px(10.)), px(100.));
        assert_eq!(extent(&[], px(10.)), px(0.));
    }

    #[test]
    fn span_covers_the_visible_rows() {
        let rows = heights(20, 100.);
        let tops = tops(&rows, px(0.));

        let shown = span(
            &tops,
            &rows,
            Viewport {
                top: px(500.),
                height: px(200.),
                ..Viewport::default()
            },
        );

        assert!(shown.contains(&5));
        assert!(shown.contains(&6));
        assert!(!shown.contains(&9));
    }

    #[test]
    fn span_starts_at_the_top_of_a_short_deck() {
        let rows = heights(2, 100.);
        let tops = tops(&rows, px(0.));

        assert_eq!(
            span(
                &tops,
                &rows,
                Viewport {
                    top: px(0.),
                    height: px(800.),
                    ..Viewport::default()
                }
            ),
            0..2
        );
    }

    #[test]
    fn at_finds_the_row_under_an_offset() {
        let rows = heights(4, 100.);

        assert_eq!(Deck::at(&rows, px(10.), px(0.)), (0, px(0.)));
        assert_eq!(Deck::at(&rows, px(10.), px(150.)), (1, px(40.)));
        assert_eq!(Deck::at(&rows, px(10.), px(105.)), (1, px(0.)));
        assert_eq!(Deck::at(&rows, px(10.), px(9000.)), (3, px(8670.)));
        assert_eq!(Deck::at(&[], px(10.), px(50.)), (0, px(0.)));
    }

    #[test]
    fn span_is_empty_without_rows() {
        assert_eq!(
            span(
                &[],
                &[],
                Viewport {
                    top: px(0.),
                    height: px(800.),
                    ..Viewport::default()
                }
            ),
            0..0
        );
    }
}
