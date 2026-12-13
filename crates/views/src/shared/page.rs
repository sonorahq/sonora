use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, Entity, GlobalElementId,
    InspectorElementId, Interactivity, LayoutId, Pixels, StyleRefinement, Window, div, px,
};

use ui::ActiveTheme as _;
use ui::{Listing, Scrollbar, Scroller, Table, TableSource, TableState, Viewport, scrolled};

use crate::chrome::Chrome;
use crate::shared::hero::PageHero;
use crate::shared::stage::Stage;

/// The width of the border around a framed table, which starts its rows this much lower than
/// the box the page measures the scroll from.
const TABLE_BORDER: Pixels = px(1.);

/// How long after the page last moved its glass still blurs the cheaper way, which outlasts
/// the gap between two frames of a slow scroll.
const SCROLL_HOLD: Duration = Duration::from_millis(120);

/// Draws the page's table once the page knows whether it stands framed.
type DrawTable = Box<dyn FnOnce(bool, bool, &App) -> AnyElement>;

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
    frame_table: bool,
    /// The sticky hero's covered height. It is zero while the hero still scrolls with the page.
    header_height: Option<Pixels>,
}

/// One child of a page, in order.
enum Part {
    Header(AnyElement),
    Element(AnyElement),
    Table(DrawTable),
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
            frame_table: false,
            header_height: None,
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

    /// Starts the page with a banner and one hero that compacts as it reaches the top.
    pub(crate) fn sticky_header(
        mut self,
        stage: Stage,
        hero: PageHero,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let (stage, height) = stage.pin(
            hero,
            self.lead(window),
            self.frame_table || Self::framed(window, cx),
            window,
            cx,
        );
        self.header_height = Some(height);
        self.parts.push(Part::Header(stage.into_any_element()));
        self
    }

    /// Places the table that fills the page here among its children and keeps it in step with
    /// the page. A page keeps one table, so a second call takes over from the first.
    pub(crate) fn table<S: TableSource>(mut self, state: &Entity<TableState<S>>) -> Self {
        let table = ui::table(state);
        self.table = Some((self.parts.len(), state.boxed()));
        self.parts
            .push(Part::Table(Box::new(move |framed, under_hero, cx| {
                bleed(table, framed, under_hero, cx).into_any_element()
            })));
        self
    }

    /// Keeps a table framed even when the page fills a narrow sheet.
    pub(crate) fn framed_table(mut self) -> Self {
        self.frame_table = true;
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
        Self::width_for(Self::framed(window, cx), window, cx)
    }

    fn width_for(framed: bool, window: &Window, cx: &App) -> Pixels {
        match framed {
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
        if self.header_height.is_some() && !cx.reduce_motion() {
            window.request_animation_frame();
        }
    }

    /// Fits the table to the page and measures the visible rows below the hero.
    fn follow_table(
        &self,
        place: usize,
        table: &dyn Listing,
        framed: bool,
        lead: Pixels,
        window: &Window,
        cx: &mut App,
    ) {
        table.set_width(Self::width_for(framed, window, cx), cx);
        table.claim(cx);
        let bar = self.bar.read(cx);
        bar.quantize(window);
        let scroll = bar.scroll();
        let inset = self.header_height.unwrap_or_default();
        let above = scroll
            .bounds_for_item(0)
            .zip(scroll.bounds_for_item(place))
            .map_or(Pixels::ZERO, |(first, table)| table.top() - first.top());
        let mut viewport = Viewport::measured(
            scrolled(scroll) - lead - above + inset,
            scroll.bounds().size.height - inset,
            window,
        )
        .covered(Chrome::bottom(cx));
        viewport.covered_top = inset;
        if framed {
            viewport.top = (viewport.top - TABLE_BORDER).max(Pixels::ZERO);
        }
        table.set_viewport(viewport, cx);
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

impl Styled for Page {
    fn style(&mut self) -> &mut StyleRefinement {
        self.scroller.style()
    }
}

impl InteractiveElement for Page {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.scroller.interactivity()
    }
}

impl ParentElement for Page {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.parts.extend(elements.into_iter().map(Part::Element));
    }
}

impl RenderOnce for Page {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let framed = self.frame_table || Self::framed(window, cx);
        let lead = self.lead(window);
        let header_height = self.header_height.unwrap_or_default();
        if self.header_height.is_some() || self.table.is_some() {
            self.coarsen_while_scrolling(window, cx);
        }
        let top = match &self.table {
            Some((place, table)) => {
                self.follow_table(*place, table.as_ref(), framed, lead, window, cx);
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
        let clip = (header_height > Pixels::ZERO).then(|| {
            let bar = self.bar.read(cx);
            let mut bounds = bar.scroll().bounds();
            let inset =
                (header_height - bar.presentation().y).clamp(Pixels::ZERO, bounds.size.height);
            bounds.origin.y += inset;
            bounds.size.height -= inset;
            ContentMask { bounds }
        });
        let parts = self.parts.into_iter().map(|part| {
            let child = match part {
                Part::Header(header) => return header,
                Part::Element(element) => element,
                Part::Table(draw) => draw(framed, clip.is_some(), cx),
            };
            match clip {
                Some(mask) => BelowHeader { child, mask }.into_any_element(),
                None => child,
            }
        });
        let scroller = self
            .scroller
            .bottom_inset(Chrome::track_bottom(cx))
            .top_inset(top + header_height)
            .children(parts);

        let sides = match self.snapped {
            true => Chrome::snapped_sides(self.side, window, cx),
            false => Chrome::sides(self.side, window, cx),
        };
        sides.pad(scroller)
    }
}

/// Wraps a table that fills the page, framed when `framed` is true.
fn bleed<S: TableSource>(
    table: Table<S>,
    framed: bool,
    under_hero: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .when(framed, |this| this.px(theme.metrics.inset))
        .child(match framed {
            true => table
                .when_else(
                    under_hero,
                    |table| table.rounded_b(theme.radius),
                    |table| table.rounded(theme.radius),
                )
                .border_1()
                .border_color(theme.border),
            // Unframed, the head sticks to the top of the page, so it rounds with the page.
            false => table.when(!under_hero, |table| {
                table.stuck_corners(crate::chrome::inner_corners(cx))
            }),
        })
}

/// Keeps scrolling content and its hitboxes below the sticky hero without changing layout.
struct BelowHeader {
    child: AnyElement,
    mask: ContentMask<Pixels>,
}

impl Element for BelowHeader {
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
        window.with_content_mask(Some(self.mask), |window| self.child.prepaint(window, cx));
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
        window.with_content_mask(Some(self.mask), |window| self.child.paint(window, cx));
    }
}

/// How far below the top of the page its scrollbar starts when a table fills it, which is under
/// the table's head that sticks to the top as the page scrolls.
fn below_head(window: &Window, cx: &App) -> Pixels {
    ui::snapped(cx.theme().metrics.header, window).max(Chrome::sheet_corners(cx).top_right)
}
