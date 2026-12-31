use std::ops::Range;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ElementId, Entity, Interactivity, Pixels, StyleRefinement, Window, div, px,
};

use ui::ActiveTheme as _;
use ui::{
    CELL_PADDING, Listing, Overhead, Scrollbar, Scroller, Shade, Shaded, TableSource, TableState,
    Viewport, scrolled,
};

use crate::chrome::{Chrome, inner_corners};
use crate::shared::hero::{FoldHeights, PageHero};
use crate::shared::pinned::{Pinned, Pose};
use crate::shared::stage::{Fold, Passing, Stage, Stand};

/// How long after the page last moved its glass still blurs the cheaper way, which outlasts
/// the gap between two frames of a slow scroll.
const SCROLL_HOLD: Duration = Duration::from_millis(120);

/// How far a table has to pass under the hero before its head counts as pinned there, which is
/// past what rounding alone can move it.
const STILL: Pixels = px(0.01);

/// Draws the page's table once the page knows what it pins over it.
type DrawTable = Box<dyn FnOnce(Overhead) -> AnyElement>;

/// A screen's scrolling page. It stands centred in the page margin with `side` padding inside
/// that, leaves room for the player bar under its last child and starts its scrollbar below the
/// sheet's rounded corner. The page sets its own side padding, so a caller styles only its top
/// and bottom.
///
/// A page given a `table` fills its width with that table and keeps it in step: it claims the
/// table as the listing on show, fits its columns to the page and tells it which rows the scroll
/// shows. What the table's outer columns hold lines up with the rest of the page's content. Its
/// head sticks to the top of the page, where the scrollbar starts below it.
///
/// A page given a `sticky_header` pins its hero over the top of the page, where it folds into a
/// compact header as the page scrolls under it, and a table's head then sticks below that. One
/// shade under both keeps what passes there out of their text, see [`Passing`].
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
    /// The hero pinned over the top of the page.
    sticky: Option<Sticky>,
    /// The head pinned over the top of a page without a hero, and how tall it stands.
    head: Option<(Pixels, AnyElement)>,
}

/// One child of a page, in order.
enum Part {
    /// The stage that keeps the pinned hero's room and lays its banner behind it.
    Stage(AnyElement),
    Element(AnyElement),
    Table(DrawTable),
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
            sticky: None,
            head: None,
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

    /// Pins `head` over the top of the page, `height` tall at every scroll, for a page with a
    /// name and tools but no hero. The page keeps no padding of its own above it.
    pub(crate) fn pinned_head(mut self, height: Pixels, head: impl IntoElement) -> Self {
        self.parts
            .push(Part::Element(div().h(height).into_any_element()));
        self.head = Some((height, head.into_any_element()));
        self
    }

    /// Places the table that fills the page here among its children and keeps it in step with
    /// the page. A page keeps one table, so a second call takes over from the first.
    pub(crate) fn table<S: TableSource>(mut self, state: &Entity<TableState<S>>) -> Self {
        let table = ui::table(state);
        self.table = Some((self.parts.len(), state.boxed()));
        self.parts.push(Part::Table(Box::new(move |overhead| {
            table.overhead(overhead).into_any_element()
        })));
        self
    }

    /// The width of what stands `metrics.inset` in from either side of the page, as a page's hero
    /// and its card grids do.
    pub(crate) fn inset_width(window: &Window, cx: &App) -> Pixels {
        Self::content_width(window, cx.theme().metrics.inset * 2., cx)
    }

    /// The width of a table that fills the page. It is wider than `inset_width` by the padding of
    /// its outer cells, so what they hold lines up with the page's other content.
    pub(crate) fn table_width(window: &Window, cx: &App) -> Pixels {
        Self::content_width(window, Self::gutter(cx) * 2., cx)
    }

    /// How far in from the page's sides a table stands.
    fn gutter(cx: &App) -> Pixels {
        cx.theme().metrics.inset - CELL_PADDING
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
    /// of the viewport, which a pinned hero takes. Answers how it stands below that.
    fn follow_table(
        &self,
        place: usize,
        table: &dyn Listing,
        lead: Pixels,
        covered: Pixels,
        window: &Window,
        cx: &mut App,
    ) -> Stand {
        table.set_width(Self::table_width(window, cx), cx);
        table.claim(cx);
        let scroll = self.bar.read(cx).scroll();
        let laid = scroll.bounds_for_item(place);
        let above = scroll
            .bounds_for_item(0)
            .zip(laid)
            .map_or(Pixels::ZERO, |(first, table)| table.top() - first.top());
        // Before its first layout the table counts as endless, so nothing fades for its end.
        let height = laid.map_or(Pixels::MAX, |table| table.size.height);
        let passed = scrolled(scroll) - lead - above + covered;
        let mut viewport = Viewport::measured(passed, scroll.bounds().size.height, window)
            .covered(Chrome::foot_room(Pixels::ZERO, cx));
        // Measured whole first, since a hero taller than a short window leaves the rows less
        // than nothing, which is no reason to take the window for not laid out yet. The height
        // stays below zero then: the table finds the window's bottom edge from it.
        viewport.height -= covered;
        viewport.covered_top = covered;
        table.set_viewport(viewport, cx);
        Stand {
            gap: -passed,
            head: table.head_height(window, cx),
            height,
        }
    }

    /// The padding the caller gave the top of the page, on the device pixel it is laid out on,
    /// which is where the first child starts.
    fn lead(&mut self, window: &Window) -> Pixels {
        let lead = self
            .scroller
            .style()
            .padding
            .top
            .unwrap_or_default()
            .to_pixels(Pixels::ZERO.into(), window.rem_size());
        window.pixel_snap(lead)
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
        let lead = self.lead(window);
        let sticky = self.sticky.take();
        let pinned = self.head.take();
        if sticky.is_some() || pinned.is_some() || self.table.is_some() {
            self.coarsen_while_scrolling(window, cx);
        }
        // The table's rows land on whole pixels, and the hero has to follow the scroll they
        // land at.
        if self.table.is_some() {
            self.bar.read(cx).quantize(window);
        }
        let fold = match (&sticky, &pinned) {
            (Some(sticky), _) => Some(self.fold(sticky, lead, cx)),
            (None, Some((height, _))) => {
                let bar = self.bar.read(cx);
                let scroll = bar.offset() - bar.presentation().y;
                let fold = Fold::at(scroll, Pixels::ZERO, *height, *height, false);
                Some((fold, Pixels::ZERO))
            }
            (None, None) => None,
        };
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
            let view = window.current_view();
            window.on_next_frame(move |window, cx| window.notify_scrolled(view, cx));
        }
        let covered = fold.map_or(Pixels::ZERO, |(fold, _)| fold.covered);
        let stand = match &self.table {
            Some((place, table)) => {
                let stand = self.follow_table(*place, table.as_ref(), lead, covered, window, cx);
                // The table is measured where last frame laid it out, so when a child that comes
                // or goes above it moves it to another place, the next frame measures it again.
                let laid = window.use_keyed_state((self.id.clone(), "table"), cx, |_, _| *place);
                if *laid.read(cx) != *place {
                    laid.update(cx, |laid, _| *laid = *place);
                    window.request_animation_frame();
                }
                Some(stand)
            }
            None => None,
        };
        let head = stand.map_or(Pixels::ZERO, |stand| stand.head);
        // Under a pinned hero the scrollbar starts below the compact header, and below the
        // table's head that sticks under it, the same at every step of the fold.
        let top = match (&sticky, &pinned) {
            (Some(sticky), _) => sticky.heights.compact + head,
            (None, Some((height, _))) => *height + head,
            (None, None) => head.max(Chrome::sheet_corners(cx).top_right),
        };
        let sides = match self.snapped {
            true => Chrome::snapped_sides(self.side, window, cx),
            false => Chrome::sides(self.side, window, cx),
        };
        // A glide moves the page by fractions of a pixel, which are drawn rather than laid out. The
        // parts of a page with a table draw them one by one, so the table's head can stand still
        // under the hero while the rows glide on.
        let drift = self.bar.read(cx).presentation();
        let stand = stand.map(|stand| Stand {
            gap: stand.gap + drift.y,
            ..stand
        });
        let tabled = stand.is_some();
        let passing = Passing::at(
            covered,
            fold.map_or(Pixels::ZERO, |(fold, _)| fold.passed),
            stand,
        );
        let corners = inner_corners(cx);
        let gutter = Self::gutter(cx);
        // A see-through page has no colour to cover its content with, so all of it but the banner
        // is cut off above the shade's depth instead.
        let cuts = Shade::cuts(cx);
        let mut shade = passing.shade;
        if cuts && !tabled {
            // Here the whole page moves by the drift, its masks included, so the cut is set that
            // much the other way to stand still on screen.
            shade.depth -= drift.y;
        }
        let overhead = Overhead {
            shade,
            lays: passing.tabled,
            head: passing.head,
            corners,
            drift,
            docked: stand.is_some_and(|stand| stand.gap < -STILL),
        };
        let gliding = |element: AnyElement| match tabled {
            true => div()
                .layer_translate(drift)
                .child(element)
                .into_any_element(),
            false => element,
        };
        let parts = self.parts.into_iter().map(|part| match part {
            // The banner reaches up over the page's top padding and out to its sides, and what is
            // drawn past the bounds of a gliding part is cut off, so the stage glides in a box
            // that holds both.
            Part::Stage(stage) => div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .mt(-lead)
                        .ml(-sides.left)
                        .mr(-sides.right)
                        .child(gliding(
                            sides.pad(div().pt(lead)).child(stage).into_any_element(),
                        )),
                )
                .into_any_element(),
            Part::Table(draw) => div().px(gutter).child(draw(overhead)).into_any_element(),
            Part::Element(element) => match cuts && fold.is_some() {
                true => Shaded::new(gliding(element), shade).into_any_element(),
                false => gliding(element),
            },
        });
        let veil = fold
            .filter(|_| !passing.tabled)
            .and_then(|_| passing.shade.veil(corners, cx));
        let hero = match (sticky, pinned, fold) {
            (Some(sticky), _, Some((fold, above))) => {
                let pose = Pose {
                    top: fold.top,
                    height: fold.height,
                    progress: fold.progress,
                    above,
                    sides,
                };
                Some((
                    sticky.hero.folded(fold.progress, above).into_any_element(),
                    pose,
                ))
            }
            (None, Some((height, head)), _) => {
                let pose = Pose {
                    top: Pixels::ZERO,
                    height,
                    progress: 0.,
                    above: Pixels::ZERO,
                    sides,
                };
                Some((head, pose))
            }
            _ => None,
        }
        .map(|(content, pose)| {
            let pinned = Pinned::new(self.id.clone(), content, pose, &self.bar);
            div().size_full().children(veil).child(pinned)
        });
        let scroller = self
            .scroller
            .bottom_inset(Chrome::track_bottom(cx))
            .foot_room(Chrome::foot_room(Pixels::ZERO, cx))
            .top_inset(top)
            .children(parts)
            .when(tabled, Scroller::manual_presentation)
            .when_some(folding, Scroller::snap_past)
            .when_some(hero, Scroller::overlay);

        sides.pad(scroller)
    }
}
