use std::time::Duration;

use gpui::prelude::*;
use gpui::{AnyElement, App, ElementId, Entity, Pixels, StyleRefinement, Window, div, px};

use ui::ActiveTheme as _;
use ui::{
    Button, Listing, Scrollbar, Scroller, Table, TableSource, TableState, Viewport, scrolled,
};

use crate::chrome::Chrome;

/// The width of the border around a framed table, which starts its rows this much lower than
/// the box the page measures the scroll from.
const TABLE_BORDER: Pixels = px(1.);

/// How long after the page last moved its glass still blurs the cheaper way, which outlasts
/// the gap between two frames of a slow scroll.
const SCROLL_HOLD: Duration = Duration::from_millis(120);

/// Draws the page's table once the page knows whether it stands framed.
type DrawTable = Box<dyn FnOnce(bool, &App) -> AnyElement>;

/// A screen's scrolling page. It stands centred in the page margin with `side` padding inside
/// that, leaves room for the player bar under its last child and starts its scrollbar below the
/// sheet's rounded corner. The page sets its own side padding, so a caller styles only its top
/// and bottom.
///
/// A page given a `table` fills its width with that table and keeps it in step: it claims the
/// table as the listing on show, fits its columns to the page and tells it which rows the scroll
/// shows. Once the page stands centred the table stands framed, inset with rounded corners and a
/// border, and until then its head sticks to the top of the page, where the scrollbar starts
/// below it.
#[derive(IntoElement)]
pub(crate) struct Page {
    id: ElementId,
    scroller: Scroller,
    bar: Entity<Scrollbar>,
    side: Pixels,
    /// Whether the side padding sits on whole pixels.
    snapped: bool,
    parts: Vec<Part>,
    /// The table the page keeps in step, and its place among the page's children.
    table: Option<(usize, Box<dyn Listing>)>,
}

/// One child of a page, in order.
enum Part {
    Element(AnyElement),
    Table(DrawTable),
}

/// Where a table sits in a page's scroll, which tells it which of its rows are on screen.
#[derive(Clone, Copy)]
pub(crate) struct Seat {
    /// The table's place among the scroller's direct children.
    pub place: usize,
    /// The padding above the scroller's first child.
    pub lead: Pixels,
    /// Whether the table stands framed, which starts its rows a border lower.
    pub framed: bool,
}

impl Page {
    #[track_caller]
    pub(crate) fn new(id: impl Into<ElementId>, bar: &Entity<Scrollbar>) -> Self {
        let id = id.into();
        Self {
            id: id.clone(),
            scroller: Scroller::new(id, bar),
            bar: bar.clone(),
            side: Pixels::ZERO,
            snapped: false,
            parts: Vec::new(),
            table: None,
        }
    }

    /// Keeps what is at the top of the page in place when the page changes width. See
    /// `Scroller::hold`.
    pub(crate) fn hold(mut self) -> Self {
        self.scroller = self.scroller.hold();
        self
    }

    /// Pads the content this far in from either side of the centred page.
    pub(crate) fn side(mut self, pad: Pixels) -> Self {
        self.side = pad;
        self
    }

    /// Sets the side padding on whole pixels, so content laid out from one width ends on the
    /// same pixel at either side.
    pub(crate) fn snapped(mut self) -> Self {
        self.snapped = true;
        self
    }

    /// Places the table that fills the page here among its children and keeps it in step with
    /// the page. A page keeps one table, so a second call takes over from the first.
    pub(crate) fn table<S: TableSource>(mut self, state: &Entity<TableState<S>>) -> Self {
        let table = ui::table(state);
        self.table = Some((self.parts.len(), state.boxed()));
        self.parts.push(Part::Table(Box::new(move |framed, cx| {
            bleed(table, framed, cx).into_any_element()
        })));
        self
    }

    /// Whether a table that fills the page stands framed. It does once the content area
    /// outgrows `metrics.page` and the page stands centred.
    pub(crate) fn framed(window: &Window, cx: &App) -> bool {
        Chrome::margin(window, cx) > Pixels::ZERO
    }

    /// The width of a framed table, which leaves room for the frame's inset and border on
    /// either side. Card grids that line up with a framed table take this width too.
    pub(crate) fn framed_width(window: &Window, cx: &App) -> Pixels {
        let inset = cx.theme().metrics.inset;
        Self::content_width(window, inset * 2. + TABLE_BORDER * 2., cx)
    }

    /// The width of a table that fills the page, framed or not.
    pub(crate) fn table_width(window: &Window, cx: &App) -> Pixels {
        match Self::framed(window, cx) {
            true => Self::framed_width(window, cx),
            false => Self::content_width(window, Pixels::ZERO, cx),
        }
    }

    /// The room a page leaves for its content once `inset` is taken off its width. On a wide
    /// window this is measured against the centred page, not the whole content area.
    pub(crate) fn content_width(window: &Window, inset: Pixels, cx: &App) -> Pixels {
        (Chrome::page(window, cx) - inset).max(ui::MIN_CONTENT)
    }

    /// Lets the window blur the glass over the page more cheaply while the page scrolls, since
    /// rows sliding under the table head and the player bar hide the difference.
    fn coarsen_while_scrolling(&self, window: &mut Window, cx: &mut App) {
        let offset = self.bar.read(cx).scroll().offset().y;
        let last = window.use_keyed_state((self.id.clone(), "scrolled"), cx, |_, _| offset);
        if *last.read(cx) == offset {
            return;
        }
        last.update(cx, |last, _| *last = offset);
        window.coarsen_backdrops(SCROLL_HOLD, cx);
    }

    /// The padding the caller gave the top of the page, which is where the first child starts.
    fn lead(&mut self, window: &Window) -> Pixels {
        self.scroller
            .style()
            .padding
            .top
            .unwrap_or_default()
            .to_pixels(Pixels::ZERO.into(), window.rem_size())
    }
}

impl Seat {
    /// Claims `table` as the listing on show and tells it which of its rows the scroll behind
    /// `bar` shows now, with the band the player bar covers marked. The scroller's children are
    /// measured as they were laid out last frame.
    pub(crate) fn follow(
        self,
        table: &dyn Listing,
        bar: &Entity<Scrollbar>,
        window: &Window,
        cx: &mut App,
    ) {
        table.claim(cx);
        let viewport = {
            let bar = bar.read(cx);
            bar.quantize(window);
            let scroll = bar.scroll();
            let top = |place: usize| scroll.bounds_for_item(place).map(|bounds| bounds.origin.y);
            let above = match (top(0), top(self.place)) {
                (Some(first), Some(table)) => table - first,
                _ => Pixels::ZERO,
            };
            let start = scrolled(scroll) - self.lead - above;
            Viewport::measured(start, scroll.bounds().size.height, window)
                .covered(Chrome::bottom(cx))
        };
        let viewport = match self.framed {
            true => Viewport {
                top: (viewport.top - TABLE_BORDER).max(Pixels::ZERO),
                ..viewport
            },
            false => viewport,
        };
        table.set_viewport(viewport, cx);
    }
}

impl Styled for Page {
    fn style(&mut self) -> &mut StyleRefinement {
        self.scroller.style()
    }
}

impl ParentElement for Page {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.parts.extend(elements.into_iter().map(Part::Element));
    }
}

impl RenderOnce for Page {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let framed = Self::framed(window, cx);
        let lead = self.lead(window);
        let top = match &self.table {
            Some((place, table)) => {
                table.set_width(Self::table_width(window, cx), cx);
                let seat = Seat {
                    place: *place,
                    lead,
                    framed,
                };
                seat.follow(table.as_ref(), &self.bar, window, cx);
                self.coarsen_while_scrolling(window, cx);
                // The table is measured where last frame laid it out, so when a child that comes
                // or goes above it moves it to another place, the next frame measures it again.
                let laid = window.use_keyed_state((self.id.clone(), "table"), cx, |_, _| *place);
                if *laid.read(cx) != *place {
                    laid.update(cx, |laid, _| *laid = *place);
                    window.request_animation_frame();
                }
                below_head(window, cx)
            }
            None => Chrome::sheet_corners(cx).top_right,
        };
        let parts = self.parts.into_iter().map(|part| match part {
            Part::Element(element) => element,
            Part::Table(draw) => draw(framed, cx),
        });
        let scroller = self
            .scroller
            .bottom_inset(Chrome::track_bottom(cx))
            .top_inset(top)
            .children(parts);

        let sides = match self.snapped {
            true => Chrome::snapped_sides(self.side, window, cx),
            false => Chrome::sides(self.side, window, cx),
        };
        sides.pad(scroller)
    }
}

/// Wraps a table that fills the page, framed when `framed` is true.
fn bleed<S: TableSource>(table: Table<S>, framed: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .when(framed, |this| this.px(theme.metrics.inset))
        .child(match framed {
            true => table
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border),
            // Unframed, the head sticks to the top of the page, so it rounds with the page.
            false => table.stuck_corners(crate::chrome::inner_corners(cx)),
        })
}

/// How far below the top of the page its scrollbar starts when a table fills it, which is under
/// the table's head that sticks to the top as the page scrolls.
fn below_head(window: &Window, cx: &App) -> Pixels {
    ui::snapped(cx.theme().metrics.header, window).max(Chrome::sheet_corners(cx).top_right)
}

/// Aligns a page heading and its controls.
pub(crate) fn row(leading: impl IntoElement, trailing: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap_x_4()
        .justify_between()
        .child(leading)
        .child(trailing)
        .into_any_element()
}

/// Creates a small directional button used by paged decks and horizontal shelves.
pub(crate) fn arrow_button(id: impl Into<ElementId>, previous: bool) -> Button {
    Button::new(id)
        .small()
        .outline()
        .icon(match previous {
            true => "icons/chevron-left.svg",
            false => "icons/chevron-right.svg",
        })
        .tooltip(match previous {
            true => "common-previous",
            false => "common-next",
        })
}
