use std::ops::Range;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, Entity, GlobalElementId,
    InspectorElementId, Interactivity, LayoutId, Pixels, StyleRefinement, Window, div, px,
};

use ui::ActiveTheme as _;
use ui::{
    Listing, Scrollbar, Scroller, Table, TableSource, TableState, Viewport, blurring, scrolled,
};

use crate::chrome::Chrome;
use crate::shared::hero::{FoldHeights, PageHero};
use crate::shared::stage::{Fold, Stage, StickyHero};

/// The width of the border around a framed table, which starts its rows this much lower than
/// the box the page measures the scroll from.
const TABLE_BORDER: Pixels = px(1.);

/// How long after the page last moved its glass still blurs the cheaper way, which outlasts
/// the gap between two frames of a slow scroll.
const SCROLL_HOLD: Duration = Duration::from_millis(120);

/// Draws the page's table once the page knows how it stands, see [`bleed`].
type DrawTable = Box<dyn FnOnce(Frame, &App) -> AnyElement>;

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
///
/// A page given a `sticky_header` pins its hero over the top of the page, where it folds into a
/// compact header as the page scrolls under it, and a table's head then sticks below that.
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
    /// The hero pinned over the top of the page.
    sticky: Option<Sticky>,
}

/// One child of a page, in order.
enum Part {
    /// The stage that keeps the pinned hero's room and lays its banner behind it.
    Stage(AnyElement),
    Element(AnyElement),
    Table(DrawTable),
}

/// How the page's table stands on the page.
#[derive(Clone, Copy)]
struct Frame {
    framed: bool,
    /// Whether a hero is pinned over the page.
    pinned: bool,
    /// How round a framed table's top corners are.
    top: Pixels,
}

/// A hero the page pins over its top, and the heights it folds between.
struct Sticky {
    hero: PageHero,
    /// How far below the page's top padding the hero's cover stands at rest.
    rise: Pixels,
    heights: FoldHeights,
}

impl Sticky {
    /// The scroll offsets across which the pinned hero folds, which a scroll glides straight
    /// through, so the hero folds or opens in one motion. Reduced motion folds it in one step and
    /// needs none.
    fn folding(&self, lead: Pixels, cx: &App) -> Option<Range<Pixels>> {
        if cx.reduce_motion() {
            return None;
        }
        let resting = self.heights.resting(lead + self.rise);
        Some(Fold::span(
            resting.start,
            resting.height,
            self.heights.compact,
        ))
    }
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
            sticky: None,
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

    /// Starts the page with `stage` and pins `hero` over it. The hero scrolls with the page until
    /// it reaches the top, then folds into a compact header by as much as the page scrolls on,
    /// and stays there with the content passing under it. The stage keeps the hero's room at
    /// rest the whole time, so the content below moves with the scroll alone.
    pub(crate) fn sticky_header(
        mut self,
        stage: Stage,
        hero: PageHero,
        window: &Window,
        cx: &App,
    ) -> Self {
        let heights = hero.fold_heights(window, cx);
        let rise = stage.rise(window, cx);
        self.parts
            .push(Part::Stage(stage.room(heights.rest).into_any_element()));
        self.sticky = Some(Sticky {
            hero,
            rise,
            heights,
        });
        self
    }

    /// Places the table that fills the page here among its children and keeps it in step with
    /// the page. A page keeps one table, so a second call takes over from the first.
    pub(crate) fn table<S: TableSource>(mut self, state: &Entity<TableState<S>>) -> Self {
        let table = ui::table(state);
        self.table = Some((self.parts.len(), state.boxed()));
        self.parts.push(Part::Table(Box::new(move |frame, cx| {
            bleed(table, frame, cx).into_any_element()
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
    }

    /// Where the pinned hero stands at the scroll shown now, which a glide under way still
    /// carries toward where the scroll has landed, and the room it keeps above its cover.
    fn fold(&self, sticky: &Sticky, lead: Pixels, cx: &App) -> (Fold, Pixels) {
        let bar = self.bar.read(cx);
        let scroll = bar.offset() - bar.presentation().y;
        let resting = sticky.heights.resting(lead + sticky.rise);
        let fold = Fold::at(
            scroll,
            resting.start,
            resting.height,
            sticky.heights.compact,
            cx.reduce_motion(),
        );
        (fold, resting.above)
    }

    /// The room the page keeps under its last child so that a page which scrolls into the
    /// hero's fold can scroll all the way through it, and the hero never has to rest half folded
    /// at the foot of a short page. It is measured against the scroll range of the frame before.
    fn fold_room(&self, folding: &Range<Pixels>, window: &mut Window, cx: &mut App) -> Pixels {
        let room = window.use_keyed_state((self.id.clone(), "fold-room"), cx, |_, _| Pixels::ZERO);
        let held = *room.read(cx);
        let reach = self.bar.read(cx).hidden() - held;
        let scale = window.scale_factor();
        let pixel = px(1. / scale);
        // Layout and the scroll range round the spacer by a fraction of a device pixel, so a
        // room that stands keeps within a device pixel of what it measures, or it would flicker.
        let slack = match held > Pixels::ZERO {
            true => pixel,
            false => Pixels::ZERO,
        };
        let wanted = match reach + slack > folding.start {
            true => px(((folding.end - reach).max(Pixels::ZERO).as_f32() * scale).ceil() / scale),
            false => Pixels::ZERO,
        };
        let wanted = match wanted < held && held - wanted <= pixel {
            true => held,
            false => wanted,
        };
        if wanted != held {
            room.update(cx, |room, _| *room = wanted);
            window.request_animation_frame();
        }
        wanted
    }

    /// Fits the table to the page and tells it which of its rows show below the `covered` top
    /// of the viewport, which a pinned hero takes. Answers how far below that the table's top
    /// stands, which goes negative once the table passes under the hero.
    fn follow_table(
        &self,
        place: usize,
        table: &dyn Listing,
        lead: Pixels,
        covered: Pixels,
        window: &Window,
        cx: &mut App,
    ) -> Pixels {
        let framed = self.frame_table || Self::framed(window, cx);
        table.set_width(Self::width_for(framed, window, cx), cx);
        table.claim(cx);
        let scroll = self.bar.read(cx).scroll();
        let above = scroll
            .bounds_for_item(0)
            .zip(scroll.bounds_for_item(place))
            .map_or(Pixels::ZERO, |(first, table)| table.top() - first.top());
        let passed = scrolled(scroll) - lead - above + covered;
        let mut viewport = Viewport::measured(passed, scroll.bounds().size.height, window)
            .covered(Chrome::bottom(cx));
        // Measured whole first, since a hero taller than a short window leaves the rows less
        // than nothing, which is no reason to take the window for not laid out yet. The height
        // stays below zero then: the table finds the window's bottom edge from it.
        viewport.height -= covered;
        viewport.covered_top = covered;
        if framed {
            viewport.top = (viewport.top - TABLE_BORDER).max(Pixels::ZERO);
        }
        table.set_viewport(viewport, cx);
        -passed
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
        let sticky = self.sticky.take();
        if sticky.is_some() || self.table.is_some() {
            self.coarsen_while_scrolling(window, cx);
        }
        // The table's rows land on whole pixels, and the hero has to follow the scroll they
        // land at.
        if self.table.is_some() {
            self.bar.read(cx).quantize(window);
        }
        let fold = sticky.as_ref().map(|sticky| self.fold(sticky, lead, cx));
        let folding = sticky.as_ref().and_then(|sticky| sticky.folding(lead, cx));
        let room = folding
            .as_ref()
            .map_or(Pixels::ZERO, |folding| self.fold_room(folding, window, cx));
        if room > Pixels::ZERO {
            self.parts
                .push(Part::Element(div().h(room).into_any_element()));
        }
        // A glide springs the page between frames of its own, and the hero follows each.
        if fold.is_some() && self.bar.read(cx).presentation().y != Pixels::ZERO {
            window.request_animation_frame();
        }
        let covered = fold.map_or(Pixels::ZERO, |(fold, _)| fold.covered);
        let mut gap = Pixels::MAX;
        let head = match &self.table {
            Some((place, table)) => {
                gap = self.follow_table(*place, table.as_ref(), lead, covered, window, cx);
                // The table is measured where last frame laid it out, so when a child that comes
                // or goes above it moves it to another place, the next frame measures it again.
                let laid = window.use_keyed_state((self.id.clone(), "table"), cx, |_, _| *place);
                if *laid.read(cx) != *place {
                    laid.update(cx, |laid, _| *laid = *place);
                    window.request_animation_frame();
                }
                Some(below_head(window, cx))
            }
            None => None,
        };
        // Under a pinned hero the scrollbar starts below the compact header, and below the
        // table's head that sticks under it, the same at every step of the fold.
        let top = match (&sticky, head) {
            (Some(sticky), head) => sticky.heights.compact + head.unwrap_or_default(),
            (None, Some(head)) => head,
            (None, None) => Chrome::sheet_corners(cx).top_right,
        };
        // Frosted or opaque, the header hides what passes under it. A see-through window
        // without blurs would let it show, so the content is cut off below the header there.
        // A see-through window also shows it past the curve of the sheet's top corners, whose
        // cut paints the chrome's see-through colour over it, so with blurs the content still
        // stops short of the band the corners round across, which the header covers anyway.
        let cut = fold.filter(|_| cx.theme().transparent).map(|(fold, _)| {
            let corners = Chrome::sheet_corners(cx);
            let band = corners.top_left.max(corners.top_right);
            let edge = match blurring(cx) {
                true => band,
                false => fold.covered.max(band),
            };
            // The glide moves the content's drawing, its mask included, by its presentation,
            // so the cut is set that much the other way to stand at `edge` on screen.
            edge - self.bar.read(cx).presentation().y
        });
        let centred = Self::framed(window, cx);
        let radius = cx.theme().radius;
        // On a centred page the header's ground meets the framed table edge to edge, so the
        // table's top squares off as that ground fades in and as the table comes up to it.
        let rounding = match fold.filter(|_| centred) {
            Some((fold, _)) => {
                let near = gap.clamp(Pixels::ZERO, radius);
                near.max(radius * (1. - fold.frost()))
            }
            None => radius,
        };
        let frame = Frame {
            framed,
            pinned: sticky.is_some(),
            top: rounding,
        };
        let parts = self.parts.into_iter().map(|part| {
            let child = match part {
                Part::Stage(stage) => return stage,
                Part::Element(element) => element,
                Part::Table(draw) => draw(frame, cx),
            };
            match cut {
                Some(cut) => BelowHeader { child, cut }.into_any_element(),
                None => child,
            }
        });
        let sides = match self.snapped {
            true => Chrome::snapped_sides(self.side, window, cx),
            false => Chrome::sides(self.side, window, cx),
        };
        let hero = sticky.zip(fold).map(|(sticky, (fold, above))| {
            // The folded hero stands as far from the table's border as from the header's top.
            let room = sticky.heights.pad + TABLE_BORDER;
            StickyHero::new(sticky.hero, fold, above, &self.bar, sides)
                .when(centred, |hero| hero.centred(room))
        });
        let scroller = self
            .scroller
            .bottom_inset(Chrome::track_bottom(cx))
            .top_inset(top)
            .children(parts)
            .when_some(folding, Scroller::snap_past)
            .when_some(hero, Scroller::overlay);

        sides.pad(scroller)
    }
}

/// Wraps a table that fills the page, framed as `frame` says. Under a pinned hero an unframed
/// head sticks below the hero rather than to the page's rounded top.
fn bleed<S: TableSource>(table: Table<S>, frame: Frame, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .when(frame.framed, |this| this.px(theme.metrics.inset))
        .child(match frame.framed {
            true => table
                .rounded(theme.radius)
                .rounded_t(frame.top)
                .border_1()
                .border_color(theme.border),
            // Unframed, the head sticks to the top of the page, so it rounds with the page.
            false => table.when(!frame.pinned, |table| {
                table.stuck_corners(crate::chrome::inner_corners(cx))
            }),
        })
}

/// Keeps scrolling content and its hitboxes below a pinned hero without changing layout, for a
/// see-through window, whose header without blurs or whose rounded top corners would otherwise
/// let it show through.
struct BelowHeader {
    child: AnyElement,
    /// How far below the top of the scroller's own clip the content starts to show.
    cut: Pixels,
}

impl BelowHeader {
    /// The scroller's clip with `cut` taken off its top. It is read from the frame being drawn,
    /// since the scroll handle only learns the scroller's bounds as it is laid out.
    fn mask(&self, window: &Window) -> ContentMask<Pixels> {
        let mut bounds = window.content_mask().bounds;
        let cut = self.cut.clamp(Pixels::ZERO, bounds.size.height);
        bounds.origin.y += cut;
        bounds.size.height -= cut;
        ContentMask { bounds }
    }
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
        let mask = self.mask(window);
        window.with_content_mask(Some(mask), |window| self.child.prepaint(window, cx));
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
        let mask = self.mask(window);
        window.with_content_mask(Some(mask), |window| self.child.paint(window, cx));
    }
}

/// How far below the top of the page its scrollbar starts when a table fills it, which is under
/// the table's head that sticks to the top as the page scrolls.
fn below_head(window: &Window, cx: &App) -> Pixels {
    ui::snapped(cx.theme().metrics.header, window).max(Chrome::sheet_corners(cx).top_right)
}
