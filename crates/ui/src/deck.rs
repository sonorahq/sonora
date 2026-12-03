use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ElementId, GlobalElementId, InspectorElementId,
    LayoutId, Pixels, Style, StyleRefinement, Window, div, point, relative, size,
};

use crate::artwork::{PREFETCH_REACH, artwork_epoch, prefetch};
use crate::hold::{Run, mark_run, register_run};
use crate::table::Viewport;

type Draw = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;
type Measure = Box<dyn Fn(Pixels, &mut Window, &mut App)>;

/// A run of rows of known heights inside a scrolling region, of which only the ones in view are
/// built. Rows within `PREFETCH_REACH` of the view are laid out unseen as well, one of them per
/// frame in turn, so their covers are loading before they scroll in. A row whose covers were all
/// ready is left out until the view or the cover cache changes. The element takes the extent
/// of the whole run, so the region scrolls and its scrollbar measures as if every row were there,
/// and it finds the rows on screen from its own bounds and the region's clip while it is laid
/// out, so it is never a frame behind the scroll and needs nothing measured by its caller.
/// `across` turns the run sideways for a rail.
pub struct Deck {
    id: ElementId,
    style: StyleRefinement,
    rows: Vec<Pixels>,
    /// Where each row starts, worked out once a frame as the deck is laid out.
    tops: Vec<Pixels>,
    gap: Pixels,
    across: bool,
    held: bool,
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
            tops: Vec::new(),
            gap: Pixels::ZERO,
            across: false,
            held: false,
            keys: None,
            draw: None,
            measure: None,
        }
    }

    pub fn across(mut self) -> Self {
        self.across = true;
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

    /// Builds the row at an index. Asked only for the rows in view, every frame they are.
    pub fn draw(
        mut self,
        draw: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.draw = Some(Box::new(draw));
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
}

impl Styled for Deck {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Element for Deck {
    type RequestLayoutState = Option<Run>;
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
        self.tops = tops(&self.rows, self.gap);
        let reach = extent_of(&self.tops, &self.rows);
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
        // A held run takes the rows, which prepaint reads back from it.
        let run = self.held.then(|| Run {
            rows: std::mem::take(&mut self.rows),
            gap: self.gap,
            keys: self.keys.clone(),
        });
        if let Some(run) = &run {
            register_run(&self.id, layout, run.clone(), self.across, cx);
        }
        (layout, run)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        run: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let across = self.across;
        let lead = match across {
            true => bounds.origin.x,
            false => bounds.origin.y,
        };
        if let Some(run) = run {
            mark_run(&self.id, run, lead, across, cx);
        }
        let rows = match run {
            Some(run) => &run.rows,
            None => &self.rows,
        };
        if let Some(measure) = &self.measure {
            measure(lead, window, cx);
        }
        let Some(draw) = &self.draw else {
            return Vec::new();
        };

        // The region clips to its own bounds, so the mask is the part of the run on screen.
        let view = window.content_mask().bounds;
        let viewport = match across {
            true => Viewport {
                top: view.origin.x - lead,
                height: view.size.width,
                ..Viewport::default()
            },
            false => Viewport {
                top: view.origin.y - lead,
                height: view.size.height,
                ..Viewport::default()
            },
        };
        let tops = &self.tops;
        let shown = span(tops, rows, viewport);
        let reach = viewport.height * PREFETCH_REACH;
        let near = span(
            tops,
            rows,
            Viewport {
                top: viewport.top - reach,
                height: viewport.height + reach * 2.,
                ..Viewport::default()
            },
        );

        let mut built = Vec::with_capacity(shown.len());
        for index in shown.clone() {
            let (width, height) = match across {
                true => (rows[index], bounds.size.height),
                false => (bounds.size.width, rows[index]),
            };
            let mut element = div()
                .overflow_hidden()
                .w(width)
                .h(height)
                .child(draw(index, window, cx))
                .into_any_element();
            element.layout_as_root(
                size(
                    AvailableSpace::Definite(width),
                    AvailableSpace::Definite(height),
                ),
                window,
                cx,
            );
            let origin = bounds.origin
                + match across {
                    true => point(tops[index], Pixels::ZERO),
                    false => point(Pixels::ZERO, tops[index]),
                };
            element.prepaint_at(origin, window, cx);
            built.push(element);
        }
        let unseen: Vec<usize> = near
            .clone()
            .filter(|index| !shown.contains(index))
            .collect();
        if !unseen.is_empty()
            && let Some(id) = id
        {
            let seen = Reach {
                shown,
                near,
                rows: rows.len(),
                epoch: artwork_epoch(),
            };
            window.with_element_state::<Prefetched, _>(id, |prefetched, window| {
                let mut prefetched = prefetched.unwrap_or_default();
                if prefetched.reach.as_ref() != Some(&seen) {
                    prefetched.reach = Some(seen);
                    prefetched.ready.clear();
                }
                let pending: Vec<usize> = unseen
                    .into_iter()
                    .filter(|index| !prefetched.ready.contains(index))
                    .collect();
                if !pending.is_empty() {
                    let index = pending[prefetched.turn % pending.len()];
                    prefetched.turn = prefetched.turn.wrapping_add(1);
                    if prefetch(draw(index, window, cx), window, cx) {
                        prefetched.ready.push(index);
                    }
                }
                ((), prefetched)
            });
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

/// What a deck prefetches across frames. Each frame picks the next unseen row in turn, since
/// building every unseen row on every frame cost as much as the rows on screen, and the covers
/// they ask for queue behind a handful of load slots anyway. A row whose covers were all ready
/// is skipped until the reach it was prefetched in changes.
#[derive(Default)]
struct Prefetched {
    turn: usize,
    reach: Option<Reach>,
    ready: Vec<usize>,
}

/// The rows a deck shows and reaches and the state of the cover cache, which together decide
/// what a prefetched row loads.
#[derive(PartialEq)]
struct Reach {
    shown: Range<usize>,
    near: Range<usize>,
    rows: usize,
    epoch: u64,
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

/// How far a run reaches from the start of its first row to the end of its last, from where each
/// row starts.
fn extent_of(tops: &[Pixels], rows: &[Pixels]) -> Pixels {
    match (tops.last(), rows.last()) {
        (Some(top), Some(row)) => *top + *row,
        _ => Pixels::ZERO,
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

    use super::{Deck, extent_of, span, tops};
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
        let extent = |rows: &[gpui::Pixels]| extent_of(&tops(rows, px(10.)), rows);

        assert_eq!(extent(&heights(3, 100.)), px(320.));
        assert_eq!(extent(&heights(1, 100.)), px(100.));
        assert_eq!(extent(&[]), px(0.));
    }

    #[test]
    fn extent_ends_where_the_last_row_is_placed() {
        let rows = [px(52.5), px(31.25), px(77.75)];
        let tops = tops(&rows, px(7.25));

        assert_eq!(extent_of(&tops, &rows), tops[2] + rows[2]);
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
