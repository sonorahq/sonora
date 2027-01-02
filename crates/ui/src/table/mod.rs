mod layout;

use std::cell::Cell as StdCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AbsoluteLength, AnyElement, App, Bounds, ClickEvent, Context, Corners, Div, DragMoveEvent,
    Empty, Entity, EventEmitter, FocusHandle, Focusable, Global, Hsla, Interactivity, Modifiers,
    MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollHandle, SharedString, Stateful,
    StyleRefinement, TextAlign, WeakEntity, Window, actions, canvas, div, fill, point, px, rems,
    svg,
};

use i18n::t;

use crate::artwork::PREFETCH_REACH;
use crate::clipped_text::ClippedText;
use crate::drag::{Edge, drop_gap, drop_marker, picked_gap_sits};
use crate::emphasis::{Emphasis, Emphasized as _};
use crate::fed::Fed as _;
use crate::filters::FilterChange;
use crate::input::SelectAll;
use crate::layout::Steady;
use crate::menu::{Menu, MenuItem};
use crate::metrics::{Metrics, Text, snapped, text_width};
use crate::motion::{Glow, Glowing as _, glow_fill};
use crate::pin::{DraggedPin, Pin, Spot};
use crate::popup::Popup;
use crate::scrollbar::Scrollbar;
use crate::scroller::MiddleScrolling as _;
use crate::shade::{Shade, Shaded};
use crate::skeleton::Skeleton;
use crate::smooth::Smooth as _;
use crate::theme::{ActiveTheme as _, Theme};
use crate::tooltip::{Perch, Tipped as _};
use crate::unseen::{Reach, Unseen};
use crate::{Filter, SortAxis};

pub use layout::{ColumnSpec, Layout, PADDING as CELL_PADDING, Sort, Sorting, Width, rank};
use layout::{OVERHANG, PADDING, Resolved, SORT_ROOM, reordered, resolve, shifted, stretch};

actions!(
    table,
    [
        SelectNext,
        SelectPrevious,
        PageDown,
        PageUp,
        SelectFirst,
        SelectLast,
        SelectAllRows,
        Deselect,
        Activate,
        Remove,
        MoveRowUp,
        MoveRowDown
    ]
);

pub const TABLE_CONTEXT: &str = "Table";

/// The hover group of a column head, which shows the sort arrow of an unsorted column.
const HEAD_GROUP: &str = "table-head";
const SORT_ARROW: Pixels = px(12.);
const MIN_CELL: Pixels = px(24.);
const GRIP: Pixels = px(9.);
/// Rows kept ready past the visible ones: two below, and one above so a row emerging
/// from behind the head is already drawn rather than popping in as the head lifts.
const OVERSCAN: usize = 2;
const OVERSCAN_ABOVE: usize = 1;
/// How many rows that left the screen keep their view, so a row scrolled back draws from the
/// layout gpui kept for its view instead of laying itself out anew.
const KEPT_ROWS: usize = 64;
/// How tall a skeleton bar stands against a single-line row.
const SKELETON_BAR: f32 = 0.3;
/// How much of its text line a skeleton bar fills when the cell stacks two lines.
const SKELETON_LINE: f32 = 0.8;
/// How far the bar for the folded line under a title reaches against the title's bar.
const SKELETON_UNDER: f32 = 0.6;
/// How far a skeleton bar reaches across its cell, stepped by row and column so the column
/// edges do not line up into a grid.
const SKELETON_REACH: [f32; 5] = [0.6, 0.85, 0.45, 0.7, 0.55];
/// The widest a skeleton bar's cell counts as, in body text ems, so a bar in a wide column stays
/// about as long as the text that will replace it.
const SKELETON_TEXT: f32 = 16.;

pub const ROW_GROUP: &str = "table-row";
/// The line height, in ems, of a title and of the folded line under it, tighter than body text
/// so the two read as one entry.
pub const STACKED_LEADING: f32 = 1.1;
/// How wide a digit of a row number is in ems of the small text it is set in.
const DIGIT: f32 = 0.64;
/// The fewest digits a column of numbers leaves room for, so every list under a hundred rows
/// starts its covers and titles at the same place.
const DIGITS_LEAST: u32 = 2;
/// The room between the longest number and whatever follows it.
const NUMBER_GAP: Pixels = px(14.);
/// The rule under a row, which its own height includes.
const ROW_RULE: Pixels = px(1.);
/// The share of its slot a section heading leaves empty above itself, so it sits against the
/// rows it heads rather than reading as one more row.
const HEADING_LIFT: f32 = 0.35;
/// The list a row dragged within its own table names, so a drop on another row can tell it
/// from a pin dragged in from elsewhere.
const ROWS: &str = "table-rows";

/// Whether a table's rows can be dragged into a new order. Only a table in the source's own
/// order offers it, since a move counts places in that order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowMoves {
    /// The rows keep their order, and a drop on one does nothing.
    Off,
    /// The order is the listener's but cannot be changed here, so a drop on another row
    /// emits [`TableEvent::MoveRefused`] for the view to explain why.
    Refused,
    /// A row dropped between two others emits [`TableEvent::Moved`], and a picked selection
    /// dropped between them emits [`TableEvent::MovedMany`].
    On,
}

/// Which rows of a table's source play now, asked once a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playing {
    /// At most this one row plays.
    One(Option<usize>),
    /// Any row may play, so the table asks each one through [`TableSource::playing`].
    Each,
}

impl Playing {
    /// Whether `row` of `source` plays.
    fn has<S: TableSource>(self, row: usize, source: &S, cx: &App) -> bool {
        match self {
            Playing::One(playing) => playing == Some(row),
            Playing::Each => source.playing(row, cx),
        }
    }
}

pub struct Cell<F> {
    pub field: F,
    pub width: Pixels,
    /// The height a drawn row's cells fill, without the rule under the row.
    pub height: Pixels,
    pub align: TextAlign,
    pub display: usize,
    pub row: usize,
    /// The folded column this cell draws on a second line under its own value.
    pub carries: Option<F>,
    /// Whether the row shows a tooltip of its own, which the cell's clipped text leaves alone.
    pub tipped: bool,
    /// Whether section headings stand over the rows, so a cell can leave out what its heading
    /// already says.
    pub sectioned: bool,
    /// The row's place among the shown rows the source numbers, from zero. It equals `display`
    /// unless rows the source leaves unnumbered, such as folders, come before it.
    pub place: usize,
}

impl<F> Cell<F> {
    pub fn frame(&self) -> Div {
        self.box_of(div())
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_align(self.align)
            .line_height(self.height)
    }

    pub fn middle(&self) -> Div {
        self.box_of(div()).flex().items_center()
    }

    /// The same cell without its field, for an element that picks its frame only as it renders.
    pub fn bare(&self) -> Cell<()> {
        Cell {
            field: (),
            width: self.width,
            height: self.height,
            align: self.align,
            display: self.display,
            row: self.row,
            carries: self.carries.as_ref().map(|_| ()),
            tipped: self.tipped,
            sectioned: self.sectioned,
            place: self.place,
        }
    }

    fn box_of(&self, base: Div) -> Div {
        base.w(self.width + PADDING * 2.)
            .flex_none()
            .h_full()
            .px(PADDING)
    }
}

/// The room a table holds while its source loads with nothing to show yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    /// The source knows how many rows are coming.
    Rows(usize),
    /// The count is unknown, so the skeletons fill the viewport.
    Screen,
}

pub trait TableSource: 'static {
    type Field: Copy + PartialEq + 'static;

    fn columns(&self) -> &'static [ColumnSpec<Self::Field>];
    fn rows(&self, cx: &App) -> usize;

    /// Hears which fields the table shows each time it lays its columns out, a folded one
    /// included, so a cell can draw a value whose own column is out.
    fn laid_out(&mut self, _visible: &[Self::Field]) {}

    /// Whether any of `rows`, the source rows the table shows, has something to draw for `field`.
    /// The table leaves out a column none of them fills. `rows` is empty while the table has no
    /// rows to show, and the source then names the columns its skeleton keeps.
    fn populated(&self, _field: Self::Field, _rows: &[usize], _cx: &App) -> bool {
        true
    }

    /// Whether the rows can be sorted by a field, given whether the rows shown fill it. By
    /// default a field sorts when it has something to show. A source that can order rows by
    /// something it does not show says so here, and the field is offered in the Sort menu with
    /// no column.
    fn sorts_by(&self, _field: Self::Field, populated: bool, _cx: &App) -> bool {
        populated
    }

    /// Whether sorting by a field has a direction. A field that shuffles the rows says no, and the
    /// Sort menu draws no arrow for it and a click only turns it on or off.
    fn directed(&self, _field: Self::Field) -> bool {
        true
    }

    fn cell(&self, cell: Cell<Self::Field>, cx: &mut App) -> AnyElement;

    fn picking(&self) -> bool {
        false
    }

    fn context_menu(&self, _rows: &[usize], _visible: &[Self::Field], _cx: &App) -> Option<Menu> {
        None
    }

    fn context_menu_will_open(&self, _rows: &[usize], _cx: &App) {}

    /// A key naming the item on `row` across a rebuild, such as a track id. With one, an open
    /// context menu survives a rebuild that still holds every item it was opened on.
    fn row_key(&self, _row: usize, _cx: &App) -> Option<SharedString> {
        None
    }

    fn pin(&self, _row: usize, _cx: &App) -> Option<Pin> {
        None
    }

    /// Whether the rows can be dragged into a new order. A row only drags when it has a pin.
    fn row_moves(&self, _cx: &App) -> RowMoves {
        RowMoves::Off
    }

    /// Text shown over the whole row the moment the pointer reaches it, following the pointer
    /// for as long as it stays.
    fn tip(&self, _row: usize, _cx: &App) -> Option<SharedString> {
        None
    }

    /// What a screen reader calls the row, such as a track's title and artist. The cells draw
    /// text no reader can reach, so a source that leaves this `None` has rows announced as
    /// nothing but their place in the list.
    fn name(&self, _row: usize, _cx: &App) -> Option<SharedString> {
        None
    }

    fn group(&self, _field: Self::Field, _row: usize, _cx: &App) -> Option<SharedString> {
        None
    }

    /// The section source `row` belongs to, such as the disc an album track sits on. A table
    /// shown in the source's own order draws a heading over the first row of every run of rows
    /// with one section.
    fn section(&self, _row: usize, _cx: &App) -> Option<u32> {
        None
    }

    /// The text of the heading over `section`, read every frame the heading is in view.
    fn heading(&self, _section: u32, _cx: &App) -> SharedString {
        SharedString::default()
    }

    /// The icon drawn in the first column of the heading over `section`.
    fn heading_icon(&self, _section: u32, _cx: &App) -> Option<&'static str> {
        None
    }

    fn compare(&self, _field: Self::Field, a: usize, b: usize, _cx: &App) -> Ordering {
        a.cmp(&b)
    }

    /// Puts `rows` in `direction` order by `field`, keeping rows that tie in the order given.
    /// The default compares pairs through `compare`. A source whose comparison reads entities
    /// overrides this to read what it needs once per sort.
    fn sort(&self, field: Self::Field, direction: Sort, rows: &mut [usize], cx: &App) {
        match direction {
            Sort::Ascending => rows.sort_by(|&a, &b| self.compare(field, a, b, cx)),
            Sort::Descending => rows.sort_by(|&a, &b| self.compare(field, b, a, cx)),
        }
    }

    /// Whether `row` shows at all, before any search or filter. A row that belongs elsewhere,
    /// as a playlist listed inside its folder, answers `false`.
    fn listed(&self, _row: usize, _cx: &App) -> bool {
        true
    }

    /// Whether `row` comes before every row that does not, whichever way the table is sorted,
    /// as a folder leads the playlists beside it.
    fn leads(&self, _row: usize, _cx: &App) -> bool {
        false
    }

    /// Whether `row` takes a number in the index column. A row that does not, as a folder
    /// among playlists, leaves the count to the rows after it.
    fn numbered(&self, _row: usize, _cx: &App) -> bool {
        true
    }

    fn matches(&self, _row: usize, _query: &str, _cx: &App) -> bool {
        true
    }

    /// The axes the filter menu draws. They describe the whole list rather than the rows in
    /// view, so a choice that narrows the table to nothing still leaves every axis standing.
    fn filter_axes(&self, _cx: &App) -> Vec<Filter> {
        vec![]
    }

    /// Returns `true` if the change was applied or `false` if it's not handled by this source
    fn filter(&mut self, _change: FilterChange, _cx: &App) -> bool {
        false
    }

    fn filtered(&self, _cx: &App) -> bool {
        false
    }

    fn playing(&self, _row: usize, _cx: &App) -> bool {
        false
    }

    /// Which rows play now. The table asks once a frame, so a source that finds its playing
    /// row at once answers here rather than have the table ask every row through `playing`.
    fn playing_rows(&self, _cx: &App) -> Playing {
        Playing::Each
    }

    fn is_loading(&self, _cx: &App) -> bool {
        false
    }

    /// Whether every row stands as tall as a stacked one at these `metrics`, even when no column
    /// folded under the title, so a row that names more under its title fits like its neighbours.
    fn tall(&self, _metrics: &Metrics) -> bool {
        false
    }

    /// The skeleton rows to draw while the source has no rows yet, so the page keeps the
    /// height it is about to have. A loading source fills the viewport by default, and `None`
    /// leaves the table empty while it waits.
    fn pending(&self, cx: &App) -> Option<Pending> {
        self.is_loading(cx).then_some(Pending::Screen)
    }
}

fn frame(width: Pixels, align: TextAlign) -> Div {
    div()
        .w(width)
        .flex_none()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_align(align)
}

/// Keeps a sortable head's label clear of its arrow. The label still lines up with the cells
/// below, and a centred label moves left by `shift` only when it is too wide for the arrow to fit
/// beside it.
fn reserve(frame: Div, align: TextAlign, sortable: bool, shift: Pixels) -> Div {
    match (sortable, align) {
        (false, _) => frame,
        (true, TextAlign::Center) => frame.ml(-shift),
        (true, TextAlign::Right) => frame.pl(SORT_ROOM),
        (true, _) => frame.pr(SORT_ROOM),
    }
}

/// How far a centred label `head` wide moves left so its arrow still fits inside the column.
/// It never moves past the column's left edge.
fn centred_shift(width: Pixels, inner: Pixels, head: Pixels) -> Pixels {
    let gap = SORT_ROOM - SORT_ARROW;
    let reach = PADDING + inner / 2. + head.min(inner) / 2. + gap + SORT_ARROW;
    (reach - width).clamp(Pixels::ZERO, PADDING)
}

/// Where a head's sort arrow starts, from the column's left edge. It sits at the far end of a
/// left-aligned label, before a right-aligned one and after a centred one, so it never moves
/// the label.
fn arrow_at(align: TextAlign, width: Pixels, inner: Pixels, room: Pixels, head: Pixels) -> Pixels {
    let gap = SORT_ROOM - SORT_ARROW;
    let end = PADDING + inner;
    match align {
        TextAlign::Right => end - head.min(inner - room) - gap - SORT_ARROW,
        TextAlign::Center => {
            let shift = centred_shift(width, inner, head);
            (PADDING + inner / 2. - shift + head.min(inner) / 2. + gap).min(width - SORT_ARROW)
        }
        _ => end - SORT_ARROW,
    }
}

/// A heading over the first displayed row of a section. It takes a row's height, so the
/// table lays rows and headings out as one run of equal slots.
struct Heading {
    /// The displayed row the heading stands over.
    display: usize,
    /// The slot the heading takes, which is its row's place plus the headings above it.
    slot: usize,
    section: u32,
}

/// What one slot of the table holds.
enum Slot {
    /// The heading at this index of the delegate's headings.
    Heading(usize),
    Row(usize),
}

pub struct TableDelegate<S: TableSource> {
    source: S,
    columns: Vec<Resolved<S::Field>>,
    width: Steady,
    layout: Layout,
    heads: Vec<Pixels>,
    measured: Option<(i18n::Language, Pixels, SharedString)>,
    /// Whether the columns were laid out for rows with room for a second line, so a change of
    /// row height lays them out again.
    stacks: bool,
    selected: Option<usize>,
    anchor: Option<usize>,
    marked: HashSet<usize>,
    sort: Option<(S::Field, Sort)>,
    query: String,
    /// Set when a search was cleared, so the next render scrolls whatever row is selected by
    /// then back into view. A new search before that render drops it.
    /// How the picked row comes into view with the next frame.
    pending_reveal: Option<Reveal>,
    /// The source rows in display order with the filters and the limit applied but not the
    /// search. `order` is these rows while nothing is searched.
    kept: Vec<usize>,
    order: Vec<usize>,
    /// Whether the rows shown fill each of the source's columns, asked again whenever the rows
    /// change rather than on every layout.
    filled: Vec<bool>,
    /// The displayed places of the rows the source leaves unnumbered, in order.
    unnumbered: Vec<usize>,
    /// The headings drawn between the rows, in display order. Only the source's own order has
    /// any, since sorting scatters a section across the table.
    headings: Vec<Heading>,
    /// The most rows the table shows, counted after sorting so a shorter list is the head of
    /// the longer one in the same order.
    limit: Option<usize>,
    revision: u64,
    locked: Option<&'static [&'static str]>,
    /// Whether the names of the columns stand over the rows.
    headed: bool,
}

impl<S: TableSource> TableDelegate<S> {
    pub fn new(source: S, width: Pixels, cx: &App) -> Self {
        let heads = vec![Pixels::ZERO; source.columns().len()];
        let filled = vec![true; heads.len()];
        let blank = vec![false; heads.len()];
        let columns = resolve(
            source.columns(),
            width,
            cx.theme().metrics,
            &Layout::default(),
            &heads,
            &blank,
        );
        let mut delegate = Self {
            source,
            columns,
            width: Steady::new(width),
            layout: Layout::default(),
            heads,
            measured: None,
            stacks: cx.theme().metrics.stacks,
            selected: None,
            anchor: None,
            marked: HashSet::new(),
            sort: None,
            query: String::new(),
            pending_reveal: None,
            kept: Vec::new(),
            order: Vec::new(),
            filled,
            unnumbered: Vec::new(),
            headings: Vec::new(),
            limit: None,
            revision: 0,
            locked: None,
            headed: true,
        };
        delegate.reorder(cx);
        delegate
    }

    fn measure(&mut self, window: &Window, cx: &App) {
        let stacks = cx.theme().metrics.stacks;
        if self.stacks != stacks {
            self.stacks = stacks;
            self.relayout(cx);
        }
        let stamp = (
            i18n::language(),
            window.rem_size(),
            window.text_style().font_family,
        );
        if self.measured.as_ref() == Some(&stamp) {
            return;
        }
        self.measured = Some(stamp);

        let heads: Vec<Pixels> = self
            .source
            .columns()
            .iter()
            .map(|spec| match spec.icon {
                Some(_) => cx.theme().text(Text::Body),
                None => text_width(spec.label(), window),
            })
            .collect();
        if heads == self.heads {
            return;
        }

        self.heads = heads;
        self.relayout(cx);
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    pub fn source_mut(&mut self) -> &mut S {
        &mut self.source
    }

    /// Lets the listener hide and show columns from a right-click on the head. The `locked` keys
    /// never appear in that menu. A change emits `TableEvent::LayoutChanged` for the owner to save.
    pub fn with_column_menu(mut self, locked: &'static [&'static str]) -> Self {
        self.locked = Some(locked);
        self
    }

    /// Leaves out the names of the columns, for a list too short to sort. The rows start at the
    /// table's top, and nothing in the table sorts, moves or resizes its columns.
    pub fn without_head(mut self) -> Self {
        self.headed = false;
        self
    }

    /// How tall the names of the columns stand over the rows, zero without them.
    fn head_height(&self, window: &Window, cx: &App) -> Pixels {
        match self.headed {
            true => snapped(cx.theme().metrics.header, window),
            false => Pixels::ZERO,
        }
    }

    pub fn with_sort(mut self, field: S::Field, direction: Sort, cx: &App) -> Self {
        self.sort = Some((field, direction));
        self.reorder(cx);
        self
    }

    /// Lays the columns out for `width`. A change under half a pixel is rounding noise and
    /// leaves them alone, and the answer says whether they were laid out again.
    pub fn set_width(&mut self, width: Pixels, cx: &App) -> bool {
        if !self.width.follow(width) {
            return false;
        }
        self.relayout(cx);
        true
    }

    fn rebuild(&mut self, cx: &App) {
        self.reorder(cx);
        self.relayout(cx);
    }

    pub fn row(&self, display: usize) -> usize {
        self.order.get(display).copied().unwrap_or(display)
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Returns marked rows in display order, followed by any hidden marks. Returns the caret's
    /// row if there are no marks.
    pub fn picked(&self) -> Vec<usize> {
        if self.marked.is_empty() {
            return self.selected.into_iter().collect();
        }
        let mut rows: Vec<usize> = self
            .order
            .iter()
            .copied()
            .filter(|row| self.marked.contains(row))
            .collect();
        if rows.len() < self.marked.len() {
            let shown: HashSet<usize> = rows.iter().copied().collect();
            let mut unshown: Vec<usize> = self
                .marked
                .iter()
                .copied()
                .filter(|row| !shown.contains(row))
                .collect();
            unshown.sort_unstable();
            rows.extend(unshown);
        }
        rows
    }

    /// Picks source row `row` alone, as a click on it would.
    pub fn select(&mut self, row: usize) {
        self.pick(row, false, false);
    }

    /// Picks source row `row` alone and brings it into view with the next frame, in the middle of
    /// what is seen unless it stands in view already.
    pub fn point_out(&mut self, row: usize) {
        self.select(row);
        self.pending_reveal = Some(Reveal::Middle);
    }

    /// Picks the shown rows from source row `first` to source row `last`, as a click on the
    /// first and a shift click on the last would.
    pub fn select_span(&mut self, first: usize, last: usize) {
        self.pick(first, false, false);
        if last != first {
            self.pick(last, true, false);
        }
    }

    /// Marks every row the table shows, leaving out what a search, filter or limit holds back.
    /// The caret lands on the last of them and the anchor on the first, so a shift-walk carries
    /// on from the end. Answers whether anything was marked, which a source that takes one row
    /// at a time, or one with no rows, refuses.
    pub fn pick_every(&mut self) -> bool {
        if !self.source.picking() {
            return false;
        }
        let (Some(&first), Some(&last)) = (self.order.first(), self.order.last()) else {
            return false;
        };

        self.marked = self.order.iter().copied().collect();
        self.anchor = Some(first);
        self.selected = Some(last);
        true
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.anchor = None;
        self.marked.clear();
    }

    fn pick(&mut self, row: usize, extend: bool, toggle: bool) {
        if !self.source.picking() {
            self.marked.clear();
            self.marked.insert(row);
            self.selected = Some(row);
            self.anchor = Some(row);
            return;
        }
        if toggle {
            if self.marked.contains(&row) {
                self.marked.remove(&row);
                if self.selected == Some(row) {
                    self.selected = self.marked.iter().copied().next();
                }
                if self.anchor == Some(row) {
                    self.anchor = self.selected;
                }
            } else {
                self.marked.insert(row);
                self.selected = Some(row);
                self.anchor = Some(row);
            }
            return;
        }
        if extend && self.anchor.is_some() {
            self.selected = Some(row);
            self.marked = self.span_rows();
            return;
        }
        self.marked.clear();
        self.marked.insert(row);
        self.selected = Some(row);
        self.anchor = Some(row);
    }

    fn holds(&self, row: usize) -> bool {
        self.marked.contains(&row) || self.selected == Some(row)
    }

    fn span_rows(&self) -> HashSet<usize> {
        match self.picked_span() {
            Some((lo, hi)) => self.order[lo..=hi].iter().copied().collect(),
            None => self.selected.into_iter().collect(),
        }
    }

    fn picked_span(&self) -> Option<(usize, usize)> {
        let caret = self.display_of(self.selected?)?;
        let origin = self
            .anchor
            .and_then(|row| self.display_of(row))
            .unwrap_or(caret);
        Some(match origin <= caret {
            true => (origin, caret),
            false => (caret, origin),
        })
    }

    fn display_of(&self, row: usize) -> Option<usize> {
        self.order.iter().position(|&candidate| candidate == row)
    }

    pub fn group(&self, display: usize, cx: &App) -> Option<SharedString> {
        let (field, _) = self.sort?;
        self.source.group(field, self.row(display), cx)
    }

    /// How many slots the rows and the headings between them take together.
    fn slots(&self) -> usize {
        self.order.len() + self.headings.len()
    }

    /// The slot displayed row `display` sits in, below every heading over it or an earlier row.
    fn slot_of(&self, display: usize) -> usize {
        display
            + self
                .headings
                .partition_point(|heading| heading.display <= display)
    }

    /// The displayed row at or right after `slot`, so a run of slots maps onto the rows in it.
    fn display_at(&self, slot: usize) -> usize {
        slot - self.headings.partition_point(|heading| heading.slot < slot)
    }

    fn at_slot(&self, slot: usize) -> Slot {
        let above = self
            .headings
            .partition_point(|heading| heading.slot <= slot);
        match above.checked_sub(1) {
            Some(ix) if self.headings[ix].slot == slot => Slot::Heading(ix),
            _ => Slot::Row(slot - above),
        }
    }

    pub fn row_count(&self) -> usize {
        self.order.len()
    }

    /// The fields the rows show, a folded one included, since it still draws under the title.
    fn visible(&self) -> Vec<S::Field> {
        self.columns
            .iter()
            .flat_map(|column| {
                [
                    Some(column.spec.field),
                    column.carries.map(|spec| spec.field),
                ]
            })
            .flatten()
            .collect()
    }

    /// Whether the rows have room for a second line, as they do once a column folded under the
    /// title or the source asks for it.
    fn tall(&self, metrics: &Metrics) -> bool {
        self.stacked() || self.source.tall(metrics)
    }

    fn row_height(&self, metrics: Metrics) -> Pixels {
        match self.tall(&metrics) {
            true => metrics.table_stack,
            false => metrics.table_row,
        }
    }

    fn relayout(&mut self, cx: &App) {
        let blank: Vec<bool> = self.filled.iter().map(|filled| !filled).collect();
        let specs = self.source.columns();
        let metrics = cx.theme().metrics;
        // The numbers take the room their digits need, and the rest of the table what is left.
        let numbers = specs.iter().zip(&blank).find(|(spec, blank)| {
            spec.numbers() && !**blank && !self.layout.hides(spec, metrics.stacks)
        });
        let digits = numbers.map_or(Pixels::ZERO, |(spec, _)| {
            self.digits_width(cx) + NUMBER_GAP - spec.natural(metrics)
        });
        let mut columns = resolve(
            specs,
            self.width.get() - digits,
            metrics,
            &self.layout,
            &self.heads,
            &blank,
        );
        if let Some(numbers) = columns.iter_mut().find(|column| column.spec.numbers()) {
            numbers.width += digits;
        }
        self.columns = columns;
        let visible = self.visible();
        self.source.laid_out(&visible);
    }

    /// How many digits the column of numbers leaves room for. A search does not count, so the
    /// columns stand still while it is typed.
    fn digits(&self) -> u32 {
        (self.kept.len().max(1).ilog10() + 1).max(DIGITS_LEAST)
    }

    /// How wide the longest row number is, so the numbers of a short list do not float far from
    /// their rows.
    fn digits_width(&self, cx: &App) -> Pixels {
        (cx.theme().text(Text::Small) * DIGIT * self.digits() as f32).ceil()
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn set_layout(&mut self, layout: Layout, cx: &App) {
        self.layout = layout;
        self.relayout(cx);
    }

    pub fn sorting(&self) -> Option<Sorting> {
        let (field, order) = self.sort?;
        let column = self
            .source
            .columns()
            .iter()
            .find(|spec| spec.field == field)?;

        Some(Sorting {
            column: column.key.to_owned(),
            order,
        })
    }

    pub fn set_sorting(&mut self, sorting: Option<Sorting>, cx: &App) {
        self.sort = sorting.and_then(|sorting| {
            let column = self
                .source
                .columns()
                .iter()
                .filter(|spec| spec.sortable)
                .find(|spec| spec.key == sorting.column)?;
            Some((column.field, sorting.order))
        });
        self.reorder(cx);
    }

    /// Caps the rows at `limit` after sorting and filtering, or shows them all for `None`.
    pub fn set_limit(&mut self, limit: Option<usize>, cx: &App) {
        if self.limit == limit {
            return;
        }
        self.limit = limit;
        self.reorder(cx);
    }

    /// The columns the listener can show or hide. A column the source has nothing for is left
    /// out, since showing it would draw nothing.
    pub fn toggles(&self, cx: &App) -> Vec<Toggle> {
        self.source
            .columns()
            .iter()
            .enumerate()
            .filter(|(ix, _)| self.fills(*ix))
            .map(|(_, spec)| Toggle {
                key: spec.key,
                label: match spec.width {
                    Width::Thumb => t!("column-cover"),
                    _ => spec.label(),
                },
                visible: !self.layout.hides(spec, cx.theme().metrics.stacks),
            })
            .collect()
    }

    /// The toggles the head's column menu offers, which is none unless the owner opted in
    /// with `with_column_menu`.
    fn choices(&self, cx: &App) -> Vec<Toggle> {
        let Some(locked) = self.locked else {
            return Vec::new();
        };
        self.toggles(cx)
            .into_iter()
            .filter(|toggle| !locked.contains(&toggle.key))
            .collect()
    }

    /// Steps a column through its first order, the reverse, then unsorted. A column with no
    /// direction skips the reverse.
    pub fn cycle(&mut self, column: &str, cx: &App) {
        let spec = self.source.columns().iter().find(|spec| spec.key == column);
        let first = spec.map_or(Sort::Ascending, |spec| spec.first);
        let directed = spec.is_none_or(|spec| self.source.directed(spec.field));
        let next = match self.sorting() {
            Some(current) if current.column == column => match current.order == first && directed {
                true => Some(first.reversed()),
                false => None,
            },
            _ => Some(first),
        };
        self.set_sorting(
            next.map(|order| Sorting {
                column: column.to_owned(),
                order,
            }),
            cx,
        );
    }

    /// The columns the rows can be sorted by. A column the source cannot sort by is left out,
    /// and one it sorts by without showing is offered all the same.
    pub fn sortables(&self, cx: &App) -> Vec<SortAxis> {
        let active = self.sorting();
        self.source
            .columns()
            .iter()
            .enumerate()
            .filter(|(ix, spec)| {
                spec.sortable && self.source.sorts_by(spec.field, self.fills(*ix), cx)
            })
            .map(|(_, spec)| SortAxis {
                key: spec.key,
                label: spec.label(),
                order: active
                    .as_ref()
                    .filter(|it| it.column == spec.key)
                    .map(|it| it.order),
                directed: self.source.directed(spec.field),
            })
            .collect()
    }

    pub fn set_query(&mut self, query: &str, cx: &App) {
        let searching = !self.query.is_empty();
        self.query = query.trim().to_lowercase();
        self.search(cx);
        match self.query.is_empty() {
            true if searching => self.pending_reveal = Some(Reveal::Nearest),
            true => {}
            false => self.pending_reveal = None,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// The source rows in display order with the filters applied but not the search. A search
    /// only finds rows, so whatever acts on the whole list, as a play does, reads these.
    pub fn kept(&self) -> &[usize] {
        &self.kept
    }

    /// Changes whenever rows are rebuilt, filtered or sorted, including updates to their data.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Where displayed row `display` falls among the numbered rows shown.
    fn place(&self, display: usize) -> usize {
        display
            - self
                .unnumbered
                .partition_point(|&skipped| skipped < display)
    }

    /// Lays the rows out again after a change to the source, its filters, the sort or the
    /// limit.
    fn reorder(&mut self, cx: &App) {
        let every = !self.source.filtered(cx);
        let mut kept: Vec<usize> = (0..self.source.rows(cx))
            .filter(|row| {
                self.source.listed(*row, cx) && (every || self.source.matches(*row, "", cx))
            })
            .collect();

        if let Some((field, direction)) = self.sort {
            self.source.sort(field, direction, &mut kept, cx);
        }
        kept.sort_by_key(|row| !self.source.leads(*row, cx));
        if let Some(limit) = self.limit {
            kept.truncate(limit);
        }
        let digits = self.digits();
        self.kept = kept;
        if self.digits() != digits {
            self.relayout(cx);
        }
        self.search(cx);
    }

    /// Lays the rows out again after a change to the search alone. The rows shown are the kept
    /// rows that match it, so every one of them is in the queue a play starts.
    fn search(&mut self, cx: &App) {
        let order: Vec<usize> = match self.query.is_empty() {
            true => self.kept.clone(),
            false => self
                .kept
                .iter()
                .copied()
                .filter(|&row| self.source.matches(row, &self.query, cx))
                .collect(),
        };

        self.unnumbered = order
            .iter()
            .enumerate()
            .filter(|(_, row)| !self.source.numbered(**row, cx))
            .map(|(display, _)| display)
            .collect();
        self.order = order;
        self.headings = match self.sort {
            Some(_) => Vec::new(),
            None => headings(&self.source, &self.order, cx),
        };
        self.revision = self.revision.wrapping_add(1);
        self.prune_selection();
        if self.refill(cx) {
            self.relayout(cx);
        }
    }

    /// Asks the source which columns the rows shown fill, and answers whether that changed. A
    /// search that finds nothing keeps the columns of the rows it searched.
    fn refill(&mut self, cx: &App) -> bool {
        let rows = match self.order.is_empty() {
            true => &self.kept,
            false => &self.order,
        };
        let filled: Vec<bool> = self
            .source
            .columns()
            .iter()
            .map(|spec| self.source.populated(spec.field, rows, cx))
            .collect();
        if filled == self.filled {
            return false;
        }
        self.filled = filled;
        true
    }

    /// Whether the rows shown fill the source's column at `ix`.
    fn fills(&self, ix: usize) -> bool {
        self.filled.get(ix).copied().unwrap_or(true)
    }

    /// Keeps marks on rows the table shows and moves the caret if its mark is dropped.
    fn prune_selection(&mut self) {
        if !self.marked.is_empty() {
            let shown: HashSet<usize> = self.order.iter().copied().collect();
            self.marked.retain(|row| shown.contains(row));
        }
        if self.selected.is_some_and(|row| !self.marked.contains(&row)) {
            self.selected = self.marked.iter().copied().next();
        }
        if self.anchor.is_some_and(|row| !self.marked.contains(&row)) {
            self.anchor = self.selected;
        }
    }

    /// Whether a column folded under the title, which makes every row two lines tall.
    fn stacked(&self) -> bool {
        self.columns.iter().any(|column| column.carries.is_some())
    }

    fn inner_width(&self, col_ix: usize) -> Pixels {
        let column = &self.columns[col_ix];
        let least = match column.spec.numbers() {
            true => Pixels::ZERO,
            false => MIN_CELL,
        };
        (column.width - PADDING * 2.).max(least)
    }

    /// Where the rules between the rows start: under the text of the first column that can move,
    /// past the numbers.
    fn rule_start(&self) -> Pixels {
        let lead = self
            .columns
            .iter()
            .take_while(|column| column.spec.anchored)
            .count();
        self.offset(lead) + PADDING
    }

    fn offset(&self, col_ix: usize) -> Pixels {
        self.columns
            .iter()
            .take(col_ix)
            .map(|column| column.width)
            .fold(Pixels::ZERO, |total, width| total + width)
    }

    fn direction(&self, field: S::Field) -> Option<Sort> {
        self.sort
            .filter(|(sorted, _)| *sorted == field)
            .map(|(_, direction)| direction)
    }
}

pub enum TableEvent {
    DoubleClicked(usize),
    Activated(usize),
    Removed,
    LayoutChanged,
    SortChanged,
    /// The source row `from` was dropped so it lands at `to`, counted after the move.
    Moved {
        from: usize,
        to: usize,
    },
    /// The picked source rows were dropped together into `gap`, the place before source row
    /// `gap` counted before the move, with the row count as the end. They keep their order
    /// among themselves.
    MovedMany {
        rows: Vec<usize>,
        gap: usize,
    },
    /// A row was dropped on another while [`RowMoves::Refused`].
    MoveRefused,
}

pub struct Toggle {
    pub key: &'static str,
    pub label: SharedString,
    pub visible: bool,
}

/// Where a row that is out of view comes to stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reveal {
    /// At the edge it is nearest to, so the region moves as little as that takes.
    Nearest,
    /// In the middle, or as near to it as the ends of the table let it.
    Middle,
}

#[derive(Clone, Copy, Default)]
pub struct Viewport {
    pub top: Pixels,
    pub height: Pixels,
    /// Sticky chrome already excluded from height, in the scrollbar's coordinates.
    pub covered_top: Pixels,
    /// The band at the bottom of the viewport that chrome such as a see-through player bar
    /// covers. Rows under it are still drawn but a keyboard step scrolls them out from under it.
    pub covered: Pixels,
    /// The band at the top of the viewport that the page above the table, such as an album
    /// hero, still takes while the table has yet to reach the top edge. The rows are seen
    /// through that much less of the viewport, so a keyboard step counts it out.
    pub lead: Pixels,
    /// Whether the page has yet to lay the table out, so nothing tells how much stands above it. A
    /// row waits for that before it is scrolled to.
    pub unplaced: bool,
}

impl Viewport {
    pub fn measured(top: Pixels, height: Pixels, window: &Window) -> Self {
        Self {
            top: top.max(Pixels::ZERO),
            height: match height > Pixels::ZERO {
                true => height,
                false => window.viewport_size().height,
            },
            covered_top: Pixels::ZERO,
            covered: Pixels::ZERO,
            // A top above the table's own is how far the page above it still reaches down.
            lead: (-top).max(Pixels::ZERO),
            unplaced: false,
        }
    }

    /// Marks the bottom `covered` pixels as hidden under overlapping chrome.
    pub fn covered(self, covered: Pixels) -> Self {
        Self {
            covered: covered.max(Pixels::ZERO),
            ..self
        }
    }

    /// How many rows to draw from the first one on, enough to fill what shows of the viewport and
    /// what sticky chrome covers of it.
    fn rows(&self, row: Pixels) -> usize {
        ((self.height + self.covered_top) / row).ceil().max(0.) as usize + OVERSCAN + OVERSCAN_ABOVE
    }

    /// The first row to draw: the one under the top edge of the viewport and `OVERSCAN_ABOVE`
    /// more before it. The bands of the head and of what is pinned above it count as in view,
    /// since the rows blur behind them.
    fn first(&self, head: Pixels, row: Pixels) -> usize {
        let under_edge = ((self.top - self.covered_top - head) / row).floor().max(0.) as usize;
        under_edge.saturating_sub(OVERSCAN_ABOVE)
    }
}

#[derive(Clone)]
struct ColumnResize {
    column: usize,
    origin: StdCell<Pixels>,
}

#[derive(Clone)]
struct ColumnMove {
    column: usize,
    origin: StdCell<Pixels>,
}

struct Sizing {
    column: usize,
    widths: Vec<Pixels>,
}

/// What the page around a table pins over its rows, and how its head stands under that. The page
/// works it out each frame, see [`Table::overhead`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overhead {
    /// What keeps the content passing under the page's header and the table's head out of
    /// their text.
    pub shade: Shade,
    /// Whether the table lays the shade over its rows and all the page drew before them. Once
    /// the end of the table nears the head the page lays it over what comes after.
    pub lays: bool,
    /// How visible the head is, which fades out as the last row passes under it.
    pub head: f32,
    /// How round the top corners of the page are.
    pub corners: Corners<Pixels>,
    /// The fraction of a pixel a scroll under way still has to draw. The rows move by it and
    /// what is pinned over them does not, so the table draws it for its rows itself.
    pub drift: Point<Pixels>,
    /// Whether the head stands pinned over the rows. Otherwise it moves with them.
    pub docked: bool,
}

impl Default for Overhead {
    fn default() -> Self {
        Self {
            shade: Shade::default(),
            lays: false,
            head: 1.,
            corners: Corners::default(),
            drift: Point::default(),
            docked: false,
        }
    }
}

/// The context menu a table has open: the rows it was opened on, where, and the keys of those
/// rows when the source names them.
#[derive(Clone)]
struct OpenMenu {
    rows: Vec<usize>,
    at: Point<Pixels>,
    keys: Option<Vec<SharedString>>,
}

impl OpenMenu {
    fn new<S: TableSource>(rows: Vec<usize>, at: Point<Pixels>, source: &S, cx: &App) -> Self {
        let keys = rows.iter().map(|row| source.row_key(*row, cx)).collect();
        Self { rows, at, keys }
    }

    /// The same menu over the rows that now hold its items, or `None` once one of them is gone
    /// or the source names no rows.
    fn kept<S: TableSource>(self, source: &S, cx: &App) -> Option<Self> {
        let keys = self.keys?;
        let wanted: HashSet<&SharedString> = keys.iter().collect();
        let mut found: HashMap<SharedString, usize> = HashMap::with_capacity(keys.len());
        for row in 0..source.rows(cx) {
            if let Some(key) = source.row_key(row, cx).filter(|key| wanted.contains(key)) {
                found.entry(key).or_insert(row);
            }
        }
        let rows = keys
            .iter()
            .map(|key| found.get(key).copied())
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            rows,
            at: self.at,
            keys: Some(keys),
        })
    }
}

pub struct TableState<S: TableSource> {
    delegate: TableDelegate<S>,
    viewport: Viewport,
    overhead: Overhead,
    focus: FocusHandle,
    scroll: Option<ScrollHandle>,
    /// The scrolling region the table sits in, which a page key glides instead of cutting to.
    bar: Option<Entity<Scrollbar>>,
    context_menu: Option<OpenMenu>,
    moving: Option<(usize, usize)>,
    /// The head the left button went down on. Only a release on that same head sorts, so a
    /// press elsewhere on the page that ends over the head leaves the order alone.
    pressed: Option<usize>,
    sizing: Option<Sizing>,
    column_menu: Option<Point<Pixels>>,
    /// The gap a dragged row would land in, counted in displayed rows.
    drop_gap: Option<usize>,
    /// A row of a wider selection pressed down, which picks it alone only once the press ends
    /// in a click, so a drag from it carries the whole selection.
    held_pick: Option<usize>,
    /// The source rows a selection drag carries, beside the pins it was handed, captured when
    /// it starts so a selection a key changes while the drag runs cannot make the drop move rows
    /// the drag does not hold. The pins tell this drag from a later one this table did not start.
    drag_rows: Option<(Rc<[Pin]>, Vec<usize>)>,
    /// The row views drawn lately, by source row, with the turn each was last drawn on. Rows
    /// off screen stay until more than [`KEPT_ROWS`] of them gather.
    drawn_rows: HashMap<usize, (Entity<TableRow<S>>, u64)>,
    /// Counts the renders, so a row view knows whether the table drew it since the last one.
    turn: u64,
    /// Counts the table's notifies. Whatever its cells show and its rows cannot see notifies
    /// the table, so a row drawn under another generation is built again.
    generation: u64,
    /// The thumbnails of the rows past the edge, laid out so their covers load.
    unseen: Entity<Unseen>,
    /// Draws the table again for the hover light on its rows. See [`Pulse`].
    pulse: Entity<Pulse>,
    /// The head, which replays while only the scroll moved. See [`TableHead`].
    head: Entity<TableHead<S>>,
    /// The rows, which replay moved while the scroll shows the same ones. See [`TableRows`].
    body: Entity<TableRows<S>>,
}

/// An empty view a table draws among its rows. Notifying it draws the table again, as the hover
/// light on its rows needs, without notifying the table, which would build every row again.
struct Pulse;

impl Render for Pulse {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The head of a table drawn as a cached view of its own. While the head sticks to the top of
/// the viewport a scroll leaves it where it stands, so it replays instead of building every
/// column again.
struct TableHead<S: TableSource> {
    table: WeakEntity<TableState<S>>,
    look: HeadLook,
}

/// What the head shows that the page decides while it draws. See [`RowsLook`].
#[derive(Clone, Default, PartialEq)]
struct HeadLook {
    head: Pixels,
    /// Each column's width and the width of its contents.
    widths: Vec<(Pixels, Pixels)>,
    /// The measured width of each column's title.
    titles: Vec<Pixels>,
}

/// Keeps `look` and answers whether it differs from the one kept before.
fn renew<L: PartialEq>(kept: &mut L, look: L) -> bool {
    let changed = *kept != look;
    *kept = look;
    changed
}

impl<S: TableSource> Render for TableHead<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(table) = self.table.upgrade() else {
            return Empty.into_any_element();
        };
        let head = self.look.head;
        table
            .update(cx, |table, cx| table.header(head, window, cx))
            .into_any_element()
    }
}

/// One row of a table drawn as a cached view of its own, so a scroll moves the rows it drew
/// before instead of building them again. It builds its row from its table, which has it render
/// whenever what the row shows changed. The table paints what the row stands on, see [`Grounds`],
/// so a fading light builds no row.
pub struct TableRow<S: TableSource> {
    table: WeakEntity<TableState<S>>,
    look: RowLook,
    /// The hover light of the row, which the row hears and the table paints.
    glow: Entity<Glow>,
}

/// Everything a row shows that can change while its data stays, compared by its table each
/// frame to tell a row that only moved from one that has to be built again.
#[derive(Clone, PartialEq)]
struct RowLook {
    display: usize,
    row: usize,
    row_height: Pixels,
    count: usize,
    selected: bool,
    caret: bool,
    playing: bool,
    marker: Option<Edge>,
    moves: RowMoves,
    revision: u64,
    generation: u64,
    /// The inner width of each column, shared by every row of a frame.
    widths: Rc<[Pixels]>,
}

/// The rows of a table drawn as one cached view, which a scroll that brings no row in or out
/// replays moved as a whole. What they stand on is painted apart from them, see [`Grounds`].
struct TableRows<S: TableSource> {
    table: WeakEntity<TableState<S>>,
    look: RowsLook,
}

/// What the rows show that the page or the source decides while it draws. Anything else the table
/// shows has to change through a method that notifies it, which builds every row again.
#[derive(Clone, Default, PartialEq)]
struct RowsLook {
    /// The slots drawn.
    slots: Range<usize>,
    head: Pixels,
    row_height: Pixels,
    /// The inner width of each column.
    widths: Rc<[Pixels]>,
    /// The slots whose row plays, among those drawn and the ones right beside them.
    plays: Vec<usize>,
}

impl RowsLook {
    fn plays(&self, slot: usize) -> bool {
        self.plays.contains(&slot)
    }
}

impl<S: TableSource> Render for TableRows<S> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look.clone();
        let rows = self
            .table
            .update(cx, |table, cx| table.rows(&look, cx))
            .unwrap_or_default();
        div().size_full().children(rows)
    }
}

/// What the rows of a table stand on: their fills, the lights the pointer leaves on them and the
/// rules between them. The table paints it under the rows every frame, so a light fades without
/// building a row again.
struct Grounds {
    /// Where each rule at rest starts, measured from the top of the table to its foot.
    rules: Vec<Pixels>,
    /// Where the rules start, measured from the table's left.
    start: Pixels,
    /// The rows with a fill or a light on them or on the row below.
    lit: Vec<AnyElement>,
    /// Whether a light is still fading.
    fading: bool,
}

/// The fill of a row in its rounded shape. The shape covers the rules either side of the row and
/// reaches out to the edges of the page.
struct RowFill {
    color: Hsla,
    /// Whether the rows above and below are selected with this one, so their fills run together
    /// into one shape.
    joined: (bool, bool),
    /// Whether the row above has a fill of its own, which this one then stops at.
    capped: bool,
}

impl RowFill {
    fn draw(&self, theme: &Theme) -> Div {
        let (above, below) = self.joined;
        div()
            .absolute()
            .top(match above || self.capped {
                true => Pixels::ZERO,
                false => -ROW_RULE,
            })
            .left(-OVERHANG)
            .right(-OVERHANG)
            .bottom_0()
            .bg(self.color)
            .when(!above, |this| this.smooth_t(theme.radius))
            .when(!below, |this| this.smooth_b(theme.radius))
    }
}

impl<S: TableSource> Render for TableRow<S> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(table) = self.table.upgrade() else {
            return Empty.into_any_element();
        };
        let look = self.look.clone();
        let glow = self.glow.clone();
        table.update(cx, |table, cx| table.row(&look, glow, cx))
    }
}

impl<S: TableSource> EventEmitter<TableEvent> for TableState<S> {}

impl<S: TableSource> Focusable for TableState<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<S: TableSource> TableState<S> {
    pub fn new(delegate: TableDelegate<S>, cx: &mut Context<Self>) -> Self {
        cx.observe_self(|this, _| this.generation += 1).detach();
        let table = cx.entity().downgrade();
        Self {
            delegate,
            viewport: Viewport::default(),
            overhead: Overhead::default(),
            focus: cx.focus_handle(),
            scroll: None,
            bar: None,
            context_menu: None,
            moving: None,
            pressed: None,
            sizing: None,
            column_menu: None,
            drop_gap: None,
            held_pick: None,
            drag_rows: None,
            drawn_rows: HashMap::new(),
            turn: 0,
            generation: 0,
            unseen: cx.new(|_| Unseen::new()),
            pulse: cx.new(|_| Pulse),
            head: cx.new(|_| TableHead {
                table: table.clone(),
                look: HeadLook::default(),
            }),
            body: cx.new(|_| TableRows {
                table,
                look: RowsLook::default(),
            }),
        }
    }

    /// What a drag between rows does now. A sorted, searched or filtered table shows rows out
    /// of the source's order, so it moves nothing.
    fn row_moves(&self, cx: &App) -> RowMoves {
        let delegate = &self.delegate;
        let natural =
            delegate.sort.is_none() && delegate.query.is_empty() && !delegate.source.filtered(cx);
        match natural {
            true => delegate.source.row_moves(cx),
            false => RowMoves::Off,
        }
    }

    /// Hands a drag from source row `row` the selection it carries: every picked row with a pin
    /// when the press left a wider selection alone, and only the row otherwise. The rows are
    /// kept too, so the drop moves what the drag holds even if the selection changes meanwhile.
    fn begin_drag(&mut self, row: usize, dragged: &DraggedPin, cx: &App) {
        let rows = match self.held_pick.take() == Some(row) {
            true => self.delegate.picked(),
            false => vec![row],
        };
        let pins: Rc<[Pin]> = rows
            .iter()
            .filter_map(|&row| self.delegate.source.pin(row, cx))
            .collect();
        dragged.carry(pins.clone());
        self.drag_rows = Some((pins, rows));
    }

    /// The rows `dragged` carries when it is a selection drag this table started.
    fn carried_rows(&self, dragged: &DraggedPin) -> Option<&[usize]> {
        let (pins, rows) = self.drag_rows.as_ref()?;
        (dragged.is_group() && Rc::ptr_eq(pins, &dragged.pins())).then_some(rows.as_slice())
    }

    /// Picks source row `row` as a mouse press with `modifiers` does.
    fn press(
        &mut self,
        row: usize,
        display: usize,
        modifiers: Modifiers,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        self.delegate.pick(
            row,
            modifiers.shift,
            modifiers.secondary(cx) && !modifiers.shift,
        );
        if clicks >= 2 {
            cx.emit(TableEvent::DoubleClicked(display));
        }
        cx.notify();
    }

    /// Marks the gap a row dragged over displayed row `target` would land in, leaving out the
    /// two gaps beside the dragged row, or one a picked run already sits in.
    fn hover_gap(
        &mut self,
        event: &DragMoveEvent<DraggedPin>,
        target: usize,
        cx: &mut Context<Self>,
    ) {
        // Rows touch, so only the one under the pointer answers.
        if !event.bounds.contains(&event.event.position) {
            return;
        }
        let dragged = event.drag(cx);
        let Some(held) = dragged.spot(ROWS) else {
            return;
        };
        let picked = self.carried_rows(dragged).unwrap_or_default();
        let gap = drop_gap(event.bounds, event.event.position, target).filter(|gap| {
            match picked.is_empty() {
                // a picked run that sits apart still moves at the gaps between its rows
                true => *gap != held.index && *gap != held.index + 1,
                false => !picked_gap_sits(picked, *gap),
            }
        });
        if self.drop_gap != gap {
            self.drop_gap = gap;
            cx.notify();
        }
    }

    /// Answers a pin dropped on displayed row `target`. Only a row of this table counts, known
    /// by the pin it carries still being the one its row gives, and a group only moves the rows
    /// the drag captured when it started.
    fn land(&mut self, dragged: &DraggedPin, target: usize, cx: &mut Context<Self>) {
        let gap = self.drop_gap.take();
        let rows = self
            .carried_rows(dragged)
            .map(<[usize]>::to_vec)
            .unwrap_or_default();
        self.drag_rows = None;
        cx.notify();
        let Some(held) = dragged.spot(ROWS) else {
            return;
        };
        let ours = self
            .delegate
            .source
            .pin(held.index, cx)
            .is_some_and(|pin| pin.same(&dragged.pin));
        if !ours {
            return;
        }
        match (self.row_moves(cx), gap) {
            (RowMoves::On, Some(gap)) if dragged.is_group() => {
                // the selection or the rows may have moved under the drag, so a snapshot whose
                // rows no longer give the pins it carries moves nothing
                let carries = dragged.pins();
                let sound = rows.len() > 1
                    && rows.len() == carries.len()
                    && rows.iter().zip(carries.iter()).all(|(&row, pin)| {
                        self.delegate
                            .source
                            .pin(row, cx)
                            .is_some_and(|held| held.same(pin))
                    });
                if sound {
                    cx.emit(TableEvent::MovedMany { rows, gap });
                }
            }
            (RowMoves::On, Some(gap)) => {
                let from = held.index;
                let to = match gap > from {
                    true => gap - 1,
                    false => gap,
                };
                if to != from && to < self.delegate.row_count() {
                    cx.emit(TableEvent::Moved { from, to });
                }
            }
            (RowMoves::Refused, _) if target != held.index => cx.emit(TableEvent::MoveRefused),
            _ => {}
        }
    }

    /// Hands the table the scrolling region it sits in, so a keyboard walk brings the row it
    /// reaches into view and a page key glides there.
    pub fn follow(mut self, bar: &Entity<Scrollbar>, cx: &App) -> Self {
        self.scroll = Some(bar.read(cx).scroll().clone());
        self.bar = Some(bar.clone());
        self
    }

    pub fn set_viewport(&mut self, viewport: Viewport) {
        self.viewport = viewport;
    }

    fn select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        self.step(1, window, cx);
    }

    fn select_previous(&mut self, _: &SelectPrevious, window: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, window, cx);
    }

    fn page_down(&mut self, _: &PageDown, window: &mut Window, cx: &mut Context<Self>) {
        self.page(1, window, cx);
    }

    fn page_up(&mut self, _: &PageUp, window: &mut Window, cx: &mut Context<Self>) {
        self.page(-1, window, cx);
    }

    fn select_first(&mut self, _: &SelectFirst, window: &mut Window, cx: &mut Context<Self>) {
        self.end(false, window, cx);
    }

    fn select_last(&mut self, _: &SelectLast, window: &mut Window, cx: &mut Context<Self>) {
        self.end(true, window, cx);
    }

    fn select_all_rows(&mut self, _: &SelectAllRows, _: &mut Window, cx: &mut Context<Self>) {
        if self.delegate.pick_every() {
            cx.notify();
        }
    }

    /// Answers the platform's own select-all, which the Edit menu sends to whatever holds the
    /// focus. Only the table itself standing focused counts: a text field of its own answers
    /// first and the action carries on up to here, where its rows are not what was meant.
    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.is_focused(window) && self.delegate.pick_every() {
            cx.notify();
        }
    }

    fn deselect(&mut self, _: &Deselect, _: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.delegate.selected.is_none() && self.delegate.marked.is_empty() {
            return;
        }
        self.delegate.clear_selection();
        cx.notify();
    }

    fn activate(&mut self, _: &Activate, _: &mut Window, cx: &mut Context<Self>) {
        self.fire_activate(cx);
    }

    fn remove(&mut self, _: &Remove, _: &mut Window, cx: &mut Context<Self>) {
        self.fire_remove(cx);
    }

    fn move_row_up(&mut self, _: &MoveRowUp, window: &mut Window, cx: &mut Context<Self>) {
        self.shift_row(-1, window, cx);
    }

    fn move_row_down(&mut self, _: &MoveRowDown, window: &mut Window, cx: &mut Context<Self>) {
        self.shift_row(1, window, cx);
    }

    /// Moves the one picked row a place up or down, the way a drag would, for the keyboard and
    /// the context menu. Only the view knows whether the move started, so it moves the pick.
    fn shift_row(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let moves = self.row_moves(cx);
        if moves == RowMoves::Off || self.delegate.picked().len() != 1 {
            return;
        }
        let Some(from) = self.delegate.selected else {
            return;
        };
        if moves == RowMoves::Refused {
            cx.emit(TableEvent::MoveRefused);
            return;
        }
        let Some(to) = from
            .checked_add_signed(delta)
            .filter(|to| *to < self.delegate.row_count())
        else {
            return;
        };
        cx.emit(TableEvent::Moved { from, to });
        self.reveal(to, Reveal::Nearest, false, window, cx);
    }

    fn fire_activate(&mut self, cx: &mut Context<Self>) {
        if self.delegate.picked().len() != 1 {
            return;
        }
        let Some(row) = self.delegate.selected else {
            return;
        };
        let Some(display) = self.delegate.display_of(row) else {
            return;
        };
        cx.emit(TableEvent::Activated(display));
    }

    fn fire_remove(&mut self, cx: &mut Context<Self>) {
        if self.delegate.picked().is_empty() {
            return;
        }
        cx.emit(TableEvent::Removed);
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.delegate.row_count();
        if count == 0 {
            return;
        }

        let display = match self.caret(Pixels::ZERO, window, cx) {
            Some(current) => current.saturating_add_signed(delta).min(count - 1),
            None if delta < 0 => count - 1,
            None => 0,
        };

        self.walk(display, false, window, cx);
    }

    /// Walks the pick a screenful of rows at a time, for the page keys. The rows glide past
    /// rather than being cut to, since the whole view changes at once.
    fn page(&mut self, pages: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.delegate.row_count();
        if count == 0 {
            return;
        }

        let ahead = self.ahead(true, cx);
        let reach = pages.saturating_mul(self.page_rows(ahead, window, cx) as isize);
        // Nothing picked and nothing playing: the page starts at the edge of what the reader is
        // looking at, so the first press walks a screen from there rather than landing on a
        // row they can already see.
        let from = self
            .caret(ahead, window, cx)
            .or_else(|| self.edge(pages, ahead, window, cx));
        let display = match from {
            Some(current) => current.saturating_add_signed(reach).min(count - 1),
            None if pages < 0 => count - 1,
            None => 0,
        };

        self.walk(display, true, window, cx);
    }

    /// Walks the pick to one end of the list, for the home and end keys. The trip glides, long
    /// as it may be, so the rows the list holds are still read on the way past.
    fn end(&mut self, last: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.delegate.row_count();
        if count == 0 {
            return;
        }

        let display = match last {
            true => count - 1,
            false => 0,
        };

        self.walk(display, true, window, cx);
    }

    /// The displayed row a keyboard walk starts from: the one picked, or, while nothing is
    /// picked, the row that is playing, since that row already stands marked and a walk from
    /// anywhere else reads as a jump. Only a playing row in view counts, both because a walk
    /// from one the reader cannot see is a jump of its own, and because asking every row of a
    /// long list what it plays costs as much as drawing one.
    fn caret(&self, ahead: Pixels, window: &Window, cx: &App) -> Option<usize> {
        if let Some(display) = self
            .delegate
            .selected
            .and_then(|row| self.delegate.display_of(row))
        {
            return Some(display);
        }

        self.in_view(ahead, window, cx)?
            .find_map(|slot| match self.delegate.at_slot(slot) {
                Slot::Row(display) => self
                    .delegate
                    .source
                    .playing(self.delegate.row(display), cx)
                    .then_some(display),
                Slot::Heading(_) => None,
            })
    }

    /// How many rows a page key walks: the rows seen through the viewport, less one kept as the
    /// landmark the reader carries over, and never fewer than one.
    fn page_rows(&self, ahead: Pixels, window: &Window, cx: &App) -> usize {
        let metrics = cx.theme().metrics;
        let row = snapped(self.delegate.row_height(metrics), window);
        let seen = self.seen(self.delegate.head_height(window, cx), ahead);
        let band = seen.end - seen.start;

        ((band / row).floor() as usize).saturating_sub(1).max(1)
    }

    /// The displayed row at the near edge of what is on screen: the first row fully in view
    /// walking down, the last one walking up, and none while no row is in view at all.
    fn edge(&self, pages: isize, ahead: Pixels, window: &Window, cx: &App) -> Option<usize> {
        let mut slots = self.in_view(ahead, window, cx)?;
        let found = |slot| match self.delegate.at_slot(slot) {
            Slot::Row(display) => Some(display),
            Slot::Heading(_) => None,
        };

        match pages < 0 {
            true => slots.rev().find_map(found),
            false => slots.find_map(found),
        }
    }

    /// The slots standing in view: the first row fully under the head through the last one fully
    /// clear of the covered band, headings among them, and none while no row is in view at all.
    fn in_view(&self, ahead: Pixels, window: &Window, cx: &App) -> Option<RangeInclusive<usize>> {
        let metrics = cx.theme().metrics;
        let row = snapped(self.delegate.row_height(metrics), window);
        let head = self.delegate.head_height(window, cx);
        let seen = self.seen(head, ahead);
        if seen.end <= seen.start {
            return None;
        }

        let first = ((seen.start - head) / row).ceil().max(0.) as usize;
        let last = (((seen.end - head) / row).floor() as usize)
            .min(self.delegate.slots())
            .checked_sub(1)?;

        (first <= last).then_some(first..=last)
    }

    /// The stretch of the table's own content the rows are seen through: from under the head
    /// down to the chrome the viewport's bottom is covered by. `ahead` carries the viewport
    /// along by as far as a glide under way still has to travel, which the measurement it was
    /// taken from has yet to follow.
    fn seen(&self, head: Pixels, ahead: Pixels) -> Range<Pixels> {
        // Only one of the two can stand: the table has either reached the top edge, leaving
        // `top` of its rows above it, or the page above it still takes `lead` of the viewport.
        let reach = self.viewport.top - self.viewport.lead + ahead;
        let under_head = reach.max(Pixels::ZERO) + head;

        under_head..(reach + self.viewport.height - self.viewport.covered)
    }

    /// How far a glide under way still has to travel. A walk that will glide counts from where
    /// the scroll is headed rather than where it stands, so a page key pressed again mid-flight
    /// carries on from the page it was already going to.
    fn ahead(&self, glided: bool, cx: &App) -> Pixels {
        let Some((bar, scroll)) = self
            .bar
            .as_ref()
            .zip(self.scroll.as_ref())
            .filter(|_| glided)
        else {
            return Pixels::ZERO;
        };

        scroll.offset().y - bar.read(cx).goal()
    }

    /// Picks displayed row `display` and brings it into view, as a keyboard walk does. `shift`
    /// held extends the pick, the way a shift-click would.
    fn walk(&mut self, display: usize, glided: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.delegate
            .pick(self.delegate.row(display), window.modifiers().shift, false);
        self.reveal(display, Reveal::Nearest, glided, window, cx);
        cx.notify();
    }

    /// Brings displayed row `display` into view to stand at `place`. A row in view stays where it is.
    fn reveal(
        &self,
        display: usize,
        place: Reveal,
        glided: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(scroll) = &self.scroll else {
            return;
        };

        let metrics = cx.theme().metrics;
        let row = snapped(self.delegate.row_height(metrics), window);
        let head = self.delegate.head_height(window, cx);
        let top = head + row * self.delegate.slot_of(display) as f32;
        let ahead = self.ahead(glided, cx);
        let seen = self.seen(head, ahead);

        let nearest = if top < seen.start {
            top - seen.start
        } else if top + row > seen.end {
            top + row - seen.end
        } else {
            return;
        };
        let delta = match place {
            Reveal::Nearest => nearest,
            Reveal::Middle => {
                let end = self.height(head, row, self.delegate.slots()) - seen.end;
                let middle = top + row / 2. - (seen.start + seen.end) / 2.;
                middle.min(end.max(nearest)).max(head - seen.start)
            }
        };

        let offset = scroll.offset();
        // Where the scroll is headed, which is where it stands unless a glide is under way.
        let at = offset.y - ahead;
        match self.bar.as_ref().filter(|_| glided) {
            Some(bar) => bar.update(cx, |bar, _| bar.aim(at - delta, window)),
            None => scroll.set_offset(point(offset.x, at - delta)),
        }
    }

    /// Scrolls the picked row into view once after a search was cleared or the row was pointed out. The owner
    /// measured the viewport and the scrollbar synced its glide before this render, so both
    /// follow the jump by hand or the rows draw from the old spot and the next wheel tick
    /// snaps back to it.
    fn reveal_picked(&mut self, window: &mut Window, cx: &mut App) {
        let Some(scroll) = self.scroll.clone() else {
            return;
        };
        let Some(place) = self.delegate.pending_reveal else {
            return;
        };
        if self.viewport.unplaced {
            return window.request_animation_frame();
        }
        // The page above the table may have been measured as it stood for other rows, so the next
        // frame looks once more whether the row is in view.
        self.delegate.pending_reveal = (place == Reveal::Middle).then_some(Reveal::Nearest);
        if self.delegate.pending_reveal.is_some() {
            window.request_animation_frame();
        }
        let Some(display) = self
            .delegate
            .selected
            .and_then(|row| self.delegate.display_of(row))
        else {
            return;
        };
        let before = scroll.offset().y;
        self.reveal(display, place, false, window, cx);
        let reach = self.viewport.top - self.viewport.lead + before - scroll.offset().y;
        self.viewport.top = reach.max(Pixels::ZERO);
        self.viewport.lead = (-reach).max(Pixels::ZERO);
        if let Some(bar) = &self.bar {
            bar.read(cx).sync();
        }
        // The page around the table placed its own chrome, a pinned header among it, from the
        // scroll before the jump, so it draws again from where the jump landed.
        if scroll.offset().y != before {
            window.request_animation_frame();
        }
    }

    fn height(&self, head: Pixels, row: Pixels, count: usize) -> Pixels {
        head + row * count as f32
    }

    /// How many skeleton rows stand in for a source still loading its first rows, and zero
    /// once it has rows or asks for none.
    fn placeholders(&self, row: Pixels, cx: &App) -> usize {
        if self.delegate.row_count() > 0 {
            return 0;
        }
        match self.delegate.source.pending(cx) {
            None => 0,
            Some(Pending::Rows(count)) => count,
            Some(Pending::Screen) => (self.viewport.height / row).ceil().max(0.) as usize,
        }
    }

    /// The skeleton rows in the virtualised window, one bar per column, laid out like the
    /// rows that will replace them.
    fn skeletons(
        &self,
        head: Pixels,
        row_height: Pixels,
        count: usize,
        cx: &App,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let first = self.viewport.first(head, row_height);
        let last = (first + self.viewport.rows(row_height)).min(count);
        let bar = theme.metrics.table_row * SKELETON_BAR;
        let text = theme.text(Text::Body) * SKELETON_TEXT;
        let rule = self.delegate.rule_start();

        (first..last)
            .map(|display| {
                div()
                    .id(("skeleton", display))
                    .absolute()
                    .top(head + row_height * display as f32)
                    .left_0()
                    .w_full()
                    .h(row_height)
                    .flex()
                    .items_center()
                    .child(rule_at(rule, theme))
                    .children(
                        self.delegate
                            .columns
                            .iter()
                            .enumerate()
                            .map(|(ix, column)| {
                                let inner = self.delegate.inner_width(ix);
                                let reach = inner.min(text)
                                    * SKELETON_REACH[(display + ix) % SKELETON_REACH.len()];
                                let skeleton = match (column.spec.width, column.carries) {
                                    (Width::Thumb, _) => Skeleton::new()
                                        .size(theme.metrics.table_thumb)
                                        .into_any_element(),
                                    (_, Some(_)) => stacked_skeleton(reach, cx),
                                    _ => Skeleton::new().w(reach).h(bar).into_any_element(),
                                };
                                div()
                                    .w(inner + PADDING * 2.)
                                    .flex_none()
                                    .h_full()
                                    .px(PADDING)
                                    .flex()
                                    .items_center()
                                    .map(|this| match column.spec.align {
                                        TextAlign::Right => this.justify_end(),
                                        TextAlign::Center => this.justify_center(),
                                        _ => this,
                                    })
                                    .child(skeleton)
                            }),
                    )
                    .into_any_element()
            })
            .collect()
    }

    pub fn delegate(&self) -> &TableDelegate<S> {
        &self.delegate
    }

    pub fn delegate_mut(&mut self) -> &mut TableDelegate<S> {
        &mut self.delegate
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// Reads the rows again after the source changed. An open context menu follows its items
    /// to their new rows, and closes when the source names no rows or one of the items left.
    pub fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.delegate.rebuild(cx);
        self.context_menu = self
            .context_menu
            .take()
            .and_then(|open| open.kept(&self.delegate.source, cx));
        cx.notify();
    }

    fn toggle_sort(&mut self, col_ix: usize, cx: &mut Context<Self>) {
        let Some(column) = self.delegate.columns.get(col_ix) else {
            return;
        };
        if !column.spec.sortable {
            return;
        }

        let key = column.spec.key;
        self.delegate.cycle(key, cx);
        cx.emit(TableEvent::SortChanged);
        cx.notify();
    }

    fn resize(&mut self, resize: &ColumnResize, to: Pixels, cx: &mut Context<Self>) {
        let start = match &self.sizing {
            Some(sizing) if sizing.column == resize.column => sizing.widths.clone(),
            _ => {
                let widths: Vec<Pixels> = self.delegate.columns.iter().map(|it| it.width).collect();
                self.sizing = Some(Sizing {
                    column: resize.column,
                    widths: widths.clone(),
                });
                widths
            }
        };
        if start.len() != self.delegate.columns.len() {
            return;
        }

        let anchor: Vec<Resolved<S::Field>> = self
            .delegate
            .columns
            .iter()
            .zip(&start)
            .map(|(column, width)| Resolved {
                spec: column.spec,
                width: *width,
                floor: column.floor,
                carries: column.carries,
            })
            .collect();
        let Some(widths) = stretch(&anchor, resize.column, to - resize.origin.get()) else {
            return;
        };

        let mut layout = self.delegate.layout.clone();
        layout.widths.extend(widths);
        self.delegate.set_layout(layout, cx);
        cx.emit(TableEvent::LayoutChanged);
        cx.notify();
    }

    fn move_column(&mut self, moved: &ColumnMove, to: Pixels, cx: &mut Context<Self>) {
        let target = shifted(
            &self.delegate.columns,
            moved.column,
            to - moved.origin.get(),
        );
        if self.moving == Some((moved.column, target)) {
            return;
        }
        self.moving = Some((moved.column, target));
        cx.notify();
    }

    fn toggle_column(&mut self, key: &str, cx: &mut Context<Self>) {
        let columns = self.delegate.source.columns();
        let Some(spec) = columns.iter().find(|spec| spec.key == key) else {
            return;
        };
        let mut layout = self.delegate.layout.clone();
        layout.toggle(spec, cx.theme().metrics.stacks);
        self.delegate.set_layout(layout, cx);
        cx.emit(TableEvent::LayoutChanged);
        cx.notify();
    }

    fn column_menu(&self, at: Point<Pixels>, cx: &mut Context<Self>) -> Popup {
        let items: Vec<MenuItem> = self
            .delegate
            .choices(cx)
            .into_iter()
            .map(|toggle| {
                let key = toggle.key;
                MenuItem::new(key, toggle.label)
                    .selected(toggle.visible)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_column(key, cx)))
            })
            .collect();

        Popup::new(at, Menu::new("table-columns").items(items))
            .sticky()
            .on_close(cx.listener(|this, _, _, cx| {
                this.column_menu = None;
                cx.notify();
            }))
    }

    fn finish_column_drag(&mut self, cx: &mut Context<Self>) {
        self.sizing = None;
        self.pressed = None;
        let Some((from, to)) = self.moving.take() else {
            return;
        };
        if from == to {
            cx.notify();
            return;
        }

        let mut layout = self.delegate.layout.clone();
        layout.order = reordered(&self.delegate.columns, from, to);
        self.delegate.set_layout(layout, cx);
        cx.emit(TableEvent::LayoutChanged);
        cx.notify();
    }

    /// The column names. They stand on the page itself, and what passes under them is kept out
    /// of them by the shade under the head.
    fn header(&self, head: Pixels, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = *cx.theme();
        let table = cx.entity().downgrade();
        let last = self.delegate.columns.len().saturating_sub(1);
        let heads: Vec<_> = self
            .delegate
            .columns
            .iter()
            .enumerate()
            .map(|(ix, column)| {
                let sortable = column.spec.sortable;
                let room = match sortable {
                    true => SORT_ROOM,
                    false => Pixels::ZERO,
                };
                let head = self
                    .delegate
                    .source
                    .columns()
                    .iter()
                    .position(|spec| std::ptr::eq(spec, column.spec))
                    .and_then(|at| self.delegate.heads.get(at).copied())
                    .unwrap_or_default();
                // The name of the numbers and its arrow reach past their narrow column.
                let numbers = column.spec.numbers();
                let inner = match numbers {
                    true => head.ceil() + room,
                    false => self.delegate.inner_width(ix),
                };
                (
                    ix,
                    column.width,
                    inner,
                    arrow_at(column.spec.align, column.width, inner, room, head),
                    centred_shift(column.width, inner, head),
                    column.spec.align,
                    column.spec.label(),
                    column.spec.icon,
                    sortable,
                    self.delegate.direction(column.spec.field),
                    !column.spec.anchored,
                    !numbers,
                )
            })
            .collect();
        let marker = self.moving.and_then(|(from, to)| {
            let column = self.delegate.columns.get(to)?;
            (from != to).then(|| match to > from {
                true => self.delegate.offset(to) + column.width,
                false => self.delegate.offset(to),
            })
        });
        let handles: Vec<(usize, Pixels)> = self
            .delegate
            .columns
            .iter()
            .enumerate()
            .take(last)
            .filter(|(_, column)| !column.spec.anchored)
            .map(|(ix, _)| (ix, self.delegate.offset(ix + 1)))
            .collect();

        div()
            .relative()
            .flex()
            .flex_none()
            .w_full()
            .h(head)
            .text_color(theme.table_head_foreground)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if this.delegate.choices(cx).is_empty() {
                        return;
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    this.context_menu = None;
                    this.column_menu = Some(event.position);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.finish_column_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.finish_column_drag(cx)),
            )
            .children(heads.into_iter().map(
                |(
                    ix,
                    width,
                    inner,
                    arrow,
                    shift,
                    align,
                    header,
                    icon,
                    sortable,
                    direction,
                    movable,
                    clips,
                )| {
                    let dragged = self.moving.is_some_and(|(from, _)| from == ix);
                    div()
                        .id(("head", ix))
                        .group(HEAD_GROUP)
                        .role(gpui::accesskit::Role::ColumnHeader)
                        .aria_label(header.clone())
                        .when_some(direction, |this, direction| {
                            this.aria_description(match direction {
                                Sort::Ascending => t!("table-sorted-ascending"),
                                Sort::Descending => t!("table-sorted-descending"),
                            })
                        })
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .w(width)
                        .h_full()
                        .px(PADDING)
                        .when(clips, |this| this.overflow_hidden())
                        .when(dragged, |this| {
                            this.bg(theme.table_active).smooth(theme.radius)
                        })
                        .when(sortable, |this| {
                            this.cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _: &MouseDownEvent, _, _| {
                                        this.pressed = Some(ix);
                                    }),
                                )
                                .glow_text(
                                    theme.table_head_foreground,
                                    theme.foreground,
                                    window,
                                    cx,
                                )
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                                        if this.pressed.take() != Some(ix)
                                            || this.moving.is_some()
                                            || this.sizing.is_some()
                                        {
                                            return;
                                        }
                                        this.toggle_sort(ix, cx);
                                    }),
                                )
                                // the header sorts on mouse up rather than on click, so it
                                // offers screen readers no click action unless it adds one
                                .on_a11y_action(gpui::accesskit::Action::Click, {
                                    let table = table.clone();
                                    move |_, _, cx| {
                                        table.update(cx, |this, cx| this.toggle_sort(ix, cx)).ok();
                                    }
                                })
                        })
                        .when(movable, |this| {
                            this.on_drag_move(cx.listener(
                                move |this, event: &DragMoveEvent<ColumnMove>, _, cx| {
                                    let moved = event.drag(cx).clone();
                                    if moved.column != ix {
                                        return;
                                    }
                                    this.move_column(&moved, event.event.position.x, cx);
                                },
                            ))
                            .on_drag(
                                ColumnMove {
                                    column: ix,
                                    origin: StdCell::new(Pixels::ZERO),
                                },
                                |moved, _, window, cx| {
                                    moved.origin.set(window.mouse_position().x);
                                    cx.new(|_| Empty)
                                },
                            )
                        })
                        .child(match icon {
                            Some(icon) => frame(inner, align)
                                .map(|this| reserve(this, align, sortable, shift))
                                .flex()
                                .map(|this| match align {
                                    TextAlign::Right => this.justify_end(),
                                    TextAlign::Center => this.justify_center(),
                                    _ => this,
                                })
                                .child(
                                    svg()
                                        .path(icons::path(icon))
                                        .size(theme.text(Text::Body))
                                        .flex_none()
                                        .text_color(theme.table_head_foreground),
                                ),
                            None => frame(inner, align)
                                .map(|this| reserve(this, align, sortable, shift))
                                .child(header),
                        })
                        .when(sortable, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(arrow)
                                    .flex()
                                    .items_center()
                                    .child(
                                        svg()
                                            .path(icons::path(sort_icon(direction)))
                                            .size(SORT_ARROW)
                                            .flex_none()
                                            .text_color(match direction {
                                                Some(_) => theme.foreground,
                                                None => theme.table_head_foreground,
                                            })
                                            .when(direction.is_none(), |this| {
                                                this.invisible().group_hover(HEAD_GROUP, |style| {
                                                    style.visible()
                                                })
                                            }),
                                    ),
                            )
                        })
                },
            ))
            .children(
                handles
                    .into_iter()
                    .map(|(ix, edge)| resize_handle(ix, edge, cx)),
            )
            .when_some(marker, |this, marker| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(marker - px(1.))
                        .w(px(2.))
                        .bg(theme.foreground),
                )
            })
    }

    /// The head through its [`TableHead`]. It scrolls with the page until it pins to the top, and
    /// replays moved there.
    fn head_view(&self, head: Pixels, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let look = HeadLook {
            head,
            widths: (0..self.delegate.columns.len())
                .map(|ix| {
                    (
                        self.delegate.columns[ix].width,
                        self.delegate.inner_width(ix),
                    )
                })
                .collect(),
            titles: self.delegate.heads.clone(),
        };
        let changed = self.head.update(cx, |view, _| renew(&mut view.look, look));
        self.head
            .clone()
            .fed(StyleRefinement::default().w_full().h(head), changed, window)
            .movable()
            .into_any_element()
    }

    /// The slots drawn, which hold the rows and headings on screen.
    fn shown(&self, head: Pixels, row_height: Pixels) -> Range<usize> {
        let first = self.viewport.first(head, row_height);
        let last = (first + self.viewport.rows(row_height)).min(self.delegate.slots());
        first..last.max(first)
    }

    /// What the rows on screen look like now.
    fn rows_look(&self, head: Pixels, row_height: Pixels, playing: Playing, cx: &App) -> RowsLook {
        let slots = self.shown(head, row_height);
        RowsLook {
            plays: (slots.start.saturating_sub(1)..slots.end + 1)
                .filter(|&slot| {
                    self.row_at(slot)
                        .is_some_and(|row| playing.has(row, &self.delegate.source, cx))
                })
                .collect(),
            slots,
            head,
            row_height,
            widths: (0..self.delegate.columns.len())
                .map(|ix| self.delegate.inner_width(ix))
                .collect(),
        }
    }

    /// The source row in `slot`, or `None` for a heading and past the last row.
    fn row_at(&self, slot: usize) -> Option<usize> {
        if slot >= self.delegate.slots() {
            return None;
        }
        match self.delegate.at_slot(slot) {
            Slot::Row(display) => Some(self.delegate.row(display)),
            Slot::Heading(_) => None,
        }
    }

    /// The rows `look` describes, through their [`TableRows`].
    fn body(&self, look: RowsLook, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let changed = self.body.update(cx, |view, _| renew(&mut view.look, look));
        self.body
            .clone()
            .fed(
                StyleRefinement::default().absolute().inset_0(),
                changed,
                window,
            )
            .movable()
            .into_any_element()
    }

    /// What the rows of `look` stand on this frame.
    fn grounds(&self, look: &RowsLook, cx: &mut App) -> Grounds {
        let theme = *cx.theme();
        let start = self.delegate.rule_start();
        let mut grounds = Grounds {
            rules: Vec::new(),
            start,
            lit: Vec::new(),
            fading: false,
        };
        // A row the table did not draw last frame starts with its light off.
        let light = |row: usize, cx: &App| {
            self.drawn_rows
                .get(&row)
                .filter(|(_, drawn)| *drawn + 1 == self.turn)
                .map(|(view, _)| view.read(cx).glow.clone())
                .filter(|glow| !glow.read(cx).dark())
        };
        let picked =
            |row: Option<usize>| row.is_some_and(|row| self.delegate.marked.contains(&row));
        for slot in look.slots.clone() {
            let Some(row) = self.row_at(slot) else {
                continue;
            };
            // A heading between two rows keeps their fills apart, and a row's fill hides the
            // rules it meets.
            let above = slot.checked_sub(1).and_then(|slot| self.row_at(slot));
            let below = self.row_at(slot + 1);
            let selected = picked(Some(row));
            let filled = selected || look.plays(slot);
            let ruled = below.is_some() && !filled && !picked(below) && !look.plays(slot + 1);
            let own = light(row, cx).filter(|_| !selected);
            let next = below.filter(|_| ruled).and_then(|row| light(row, cx));

            let mut level = |glow: &Entity<Glow>, cx: &mut App| {
                let (level, fades) = glow.update(cx, |glow, cx| glow.fading_level(false, cx));
                grounds.fading |= fades;
                level
            };
            let own = own.map(|glow| level(&glow, cx));
            let next = next.map(|glow| level(&glow, cx));
            let foot = look.head + look.row_height * (slot + 1) as f32;
            if !filled && own.is_none() && next.is_none() {
                if ruled {
                    grounds.rules.push(foot);
                }
                continue;
            }

            let rest = match (selected, filled) {
                (true, _) => Some(theme.table_active),
                (false, true) => Some(theme.muted),
                (false, false) => None,
            };
            let color = glow_fill(rest, theme.table_hover, own.unwrap_or(0.)).or(rest);
            let fill = color.map(|color| RowFill {
                color,
                joined: (selected && picked(above), selected && picked(below)),
                capped: picked(above) || (slot > 0 && look.plays(slot - 1)),
            });
            // A light over the row or the one below covers the rule between them, which comes
            // back as the light goes.
            let covered = own.unwrap_or(0.).max(next.unwrap_or(0.));
            let rule = ruled
                .then(|| rule_at(start, &theme).bg(theme.table_row_border.opacity(1. - covered)));
            // gpui tells elements without an id apart by their order, and a ground that comes or
            // goes would pass its layout on to whatever the table draws after it.
            grounds.lit.push(
                div()
                    .id(("ground", row))
                    .absolute()
                    .top(foot - look.row_height)
                    .left_0()
                    .w_full()
                    .h(look.row_height)
                    .children(fill.map(|fill| fill.draw(&theme)))
                    .children(rule)
                    .into_any_element(),
            );
        }
        grounds
    }

    /// The rows and headings `look` shows, each row through a [`TableRow`] that replays moved
    /// while its own look holds and renders when it changed.
    fn rows(&mut self, look: &RowsLook, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let RowsLook {
            head, row_height, ..
        } = *look;
        let count = self.delegate.order.len();
        // Focus stays on the table while the arrow keys walk its rows, so the row they reached
        // claims the focus a screen reader reports.
        let caret = self.delegate.selected;
        let moves = self.row_moves(cx);
        let gap = self
            .drop_gap
            .filter(|_| moves == RowMoves::On && cx.has_active_drag());
        let revision = self.delegate.revision();
        let generation = self.generation;
        let turn = self.turn;
        let table = cx.entity().downgrade();

        let rows: Vec<AnyElement> = look
            .slots
            .clone()
            .map(|slot| {
                let display = match self.delegate.at_slot(slot) {
                    Slot::Row(display) => display,
                    Slot::Heading(ix) => return self.heading(ix, slot, head, row_height, cx),
                };
                let row = self.delegate.row(display);
                let tail = display + 1 == count;
                let row_look = RowLook {
                    display,
                    row,
                    row_height,
                    count,
                    selected: self.delegate.marked.contains(&row),
                    caret: caret == Some(row),
                    playing: look.plays(slot),
                    marker: match gap {
                        Some(gap) if gap == display => Some(Edge::Above),
                        Some(gap) if gap == display + 1 && tail => Some(Edge::Below),
                        _ => None,
                    },
                    moves,
                    revision,
                    generation,
                    widths: look.widths.clone(),
                };
                let place = StyleRefinement::default()
                    .absolute()
                    .top(head + row_height * slot as f32)
                    .left_0()
                    .w_full()
                    .h(row_height);
                let (view, changed) = match self.drawn_rows.get_mut(&row) {
                    Some((view, drawn)) if *drawn != turn => {
                        // A row back on screen kept nothing but its view, so it renders as a
                        // new one does, with its light off.
                        let back = *drawn + 1 != turn;
                        *drawn = turn;
                        let changed = view.read(cx).look != row_look;
                        if changed || back {
                            view.update(cx, |view, cx| {
                                view.look = row_look;
                                if back {
                                    view.glow = cx.new(|_| Glow::default());
                                }
                            });
                        }
                        (view.clone(), changed && !back)
                    }
                    _ => {
                        let view = cx.new(|cx| TableRow {
                            table: table.clone(),
                            look: row_look,
                            glow: cx.new(|_| Glow::default()),
                        });
                        self.drawn_rows.insert(row, (view.clone(), turn));
                        (view, false)
                    }
                };
                view.compared(place, changed).movable().into_any_element()
            })
            .collect();
        self.sweep_rows(turn);
        self.turn += 1;
        rows
    }

    /// Drops the views of the rows that left the screen longest ago once more than
    /// [`KEPT_ROWS`] of them gathered, keeping the latest half of that many.
    fn sweep_rows(&mut self, turn: u64) {
        let mut gone: Vec<u64> = self
            .drawn_rows
            .values()
            .map(|(_, drawn)| *drawn)
            .filter(|drawn| *drawn != turn)
            .collect();
        if gone.len() <= KEPT_ROWS {
            return;
        }
        let dropped = gone.len() - KEPT_ROWS / 2;
        let (_, &mut newest_dropped, _) = gone.select_nth_unstable(dropped - 1);
        self.drawn_rows
            .retain(|_, (_, drawn)| *drawn == turn || *drawn > newest_dropped);
    }

    /// The row `look` describes, filling the row view that draws it. The table paints what
    /// the row stands on, see [`Grounds`], and the row hears the pointer for the light there
    /// through `glow`.
    fn row(&self, look: &RowLook, glow: Entity<Glow>, cx: &mut Context<Self>) -> AnyElement {
        let RowLook {
            display,
            row,
            row_height,
            count,
            selected,
            caret,
            marker,
            moves,
            ..
        } = look.clone();
        let sectioned = !self.delegate.headings.is_empty();
        // A row keeps its last pixel for the rule, so its cells centre their text on what is left
        // above it.
        let inner = row_height - ROW_RULE;
        let theme = cx.theme();
        let tall = self.delegate.tall(&theme.metrics);
        let side = theme.text(Text::Label);
        let tip = self.delegate.source.tip(row, cx);
        let pin = self.delegate.source.pin(row, cx);
        let draggable = pin.is_some();
        let cells: Vec<AnyElement> = (0..self.delegate.columns.len())
            .map(|ix| {
                let column = &self.delegate.columns[ix];
                let cell = Cell {
                    field: column.spec.field,
                    width: self.delegate.inner_width(ix),
                    height: inner,
                    align: column.spec.align,
                    display,
                    row,
                    carries: column.carries.map(|spec| spec.field),
                    tipped: tip.is_some(),
                    sectioned,
                    place: self.delegate.place(display),
                };
                self.delegate.source.cell(cell, cx)
            })
            .collect();

        div()
            .id(("row", row))
            .role(gpui::accesskit::Role::Row)
            .when_some(self.delegate.source.name(row, cx), |this, name| {
                this.aria_label(name)
            })
            .when(caret, |this| this.aria_active_descendant())
            .aria_selected(selected)
            .aria_row_index(display)
            .aria_position_in_set(display + 1)
            // The cells beside a title of two lines step down a size, so the title leads the row.
            .when(tall, |this| this.text_size(side))
            .aria_size_of_set(count)
            .group(ROW_GROUP)
            .size_full()
            .flex()
            .items_center()
            // The ground under the row draws its rule, so the row keeps the rule's room.
            .pb(ROW_RULE)
            .when(!selected, |this| {
                let pulse = self.pulse.clone();
                this.glow_for(glow, move |_, _, cx| {
                    pulse.update(cx, |_, cx| cx.notify());
                })
            })
            .when_some(pin, |this, pin| {
                // Rows only move in the source's order, where a displayed row is its source
                // row.
                let spot = (moves != RowMoves::Off).then(|| Spot::new(ROWS, row));
                let table = cx.weak_entity();
                this.on_drag(
                    DraggedPin::new(pin, spot),
                    move |dragged, position, _, cx| {
                        table
                            .update(cx, |table, cx| table.begin_drag(row, dragged, cx))
                            .ok();
                        cx.new(|_| dragged.clone().at(position))
                    },
                )
                .when(spot.is_some(), |this| {
                    this.on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                            this.hover_gap(event, display, cx)
                        },
                    ))
                    .on_drop(cx.listener(
                        move |this, dragged: &DraggedPin, _, cx| this.land(dragged, display, cx),
                    ))
                })
            })
            .when_some(tip, |this, text| this.tip_label(text, Perch::Follow))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus.clone(), cx);
                    let wider = this.delegate.marked.len() > 1 && this.delegate.holds(row);
                    this.held_pick = (draggable && wider).then_some(row);
                    if this.held_pick.is_none() {
                        this.press(row, display, event.modifiers, event.click_count, cx);
                    }
                }),
            )
            .when(draggable, |this| {
                this.on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    if let ClickEvent::Mouse(event) = event
                        && this.held_pick.take() == Some(row)
                    {
                        let down = &event.down;
                        this.press(row, display, down.modifiers, down.click_count, cx);
                    }
                }))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if !this.delegate.holds(row) {
                        this.delegate.pick(row, false, false);
                    }
                    let rows = this.delegate.picked();
                    let visible = this.delegate.visible();
                    if this
                        .delegate
                        .source
                        .context_menu(&rows, &visible, cx)
                        .is_some()
                    {
                        this.delegate.source.context_menu_will_open(&rows, cx);
                        window.focus(&this.focus.clone(), cx);
                        window.prevent_default();
                        cx.stop_propagation();
                        this.column_menu = None;
                        this.context_menu = Some(OpenMenu::new(
                            rows,
                            event.position,
                            &this.delegate.source,
                            cx,
                        ));
                        cx.notify();
                    }
                }),
            )
            .children(cells)
            .children(marker.map(|edge| drop_marker(edge, cx)))
            .into_any_element()
    }

    /// The heading at index `ix` of the delegate's headings, laid in `slot` like a row and
    /// announced to screen readers as a heading. When the first column is an anchored one such
    /// as the row number, the source's heading icon sits in it and the text lines up with the
    /// next column. Otherwise the icon leads the text.
    fn heading(
        &self,
        ix: usize,
        slot: usize,
        head: Pixels,
        row_height: Pixels,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let section = self.delegate.headings[ix].section;
        let label = self.delegate.source.heading(section, cx);
        let glyph = self.delegate.source.heading_icon(section, cx).map(|icon| {
            svg()
                .path(icons::path(icon))
                .flex_none()
                .size(theme.text(Text::Body))
                .text_color(theme.muted_foreground)
        });
        let lead = self
            .delegate
            .columns
            .first()
            .filter(|column| column.spec.anchored && self.delegate.columns.len() > 1)
            .map(|column| (column.width, column.spec.align));
        let (lead_glyph, inline_glyph) = match lead {
            Some(_) => (glyph, None),
            None => (None, glyph),
        };
        div()
            .id(("heading", ix))
            .role(gpui::accesskit::Role::Heading)
            .aria_label(label.clone())
            .absolute()
            .top(head + row_height * slot as f32)
            .left_0()
            .w_full()
            .h(row_height)
            .flex()
            .items_center()
            .pt(row_height * HEADING_LIFT)
            .text_size(theme.text(Text::Body))
            .emphasis(Emphasis::Title)
            .text_color(theme.muted_foreground)
            .when_some(lead, |this, (width, align)| {
                this.child(
                    div()
                        .w(width)
                        .flex_none()
                        .px(PADDING)
                        .flex()
                        .map(|this| match align {
                            TextAlign::Right => this.justify_end(),
                            TextAlign::Center => this.justify_center(),
                            _ => this,
                        })
                        .children(lead_glyph),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .px(PADDING)
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(inline_glyph)
                    .child(div().min_w_0().child(ClippedText::new("label", label))),
            )
            .into_any_element()
    }

    /// The thumbnails of the rows within `PREFETCH_REACH` of the drawn ones, laid out unseen so
    /// their covers are loading before they scroll in.
    fn unseen(
        &self,
        shown: Range<usize>,
        row_height: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drawn = self.delegate.display_at(shown.start)..self.delegate.display_at(shown.end);
        let reach = (self.viewport.height * PREFETCH_REACH / row_height)
            .ceil()
            .max(0.) as usize;
        let last = (drawn.end + reach).min(self.delegate.order.len());
        let near = drawn.start.saturating_sub(reach)..last;
        let table = cx.entity().downgrade();
        Unseen::element(
            &self.unseen,
            Reach {
                at_once: near.clone(),
                near,
                drawn,
            },
            !window.only_scrolled(),
            Rc::new(move |display, _, cx| {
                table
                    .update(cx, |table, cx| table.thumbnails(display, row_height, cx))
                    .unwrap_or_else(|_| Empty.into_any_element())
            }),
            cx,
        )
    }

    /// The thumbnail cells of the row at `display` alone.
    fn thumbnails(&self, display: usize, row_height: Pixels, cx: &mut App) -> AnyElement {
        let cells = self
            .delegate
            .columns
            .iter()
            .enumerate()
            .filter(|(_, column)| matches!(column.spec.width, Width::Thumb))
            .map(|(ix, column)| {
                let cell = Cell {
                    field: column.spec.field,
                    width: self.delegate.inner_width(ix),
                    height: row_height,
                    align: column.spec.align,
                    display,
                    row: self.delegate.row(display),
                    carries: None,
                    tipped: false,
                    sectioned: false,
                    place: self.delegate.place(display),
                };
                self.delegate.source.cell(cell, cx)
            });
        div().children(cells).into_any_element()
    }
}

fn resize_handle<S: TableSource>(
    ix: usize,
    edge: Pixels,
    cx: &mut Context<TableState<S>>,
) -> Stateful<Div> {
    div()
        .id(("grip", ix))
        .block_mouse_except_scroll()
        .absolute()
        .top_0()
        .bottom_0()
        .left(edge - GRIP / 2.)
        .w(GRIP)
        .cursor_col_resize()
        .on_drag_move(cx.listener(
            move |this, event: &DragMoveEvent<ColumnResize>, _, cx: &mut Context<TableState<S>>| {
                let resize = event.drag(cx).clone();
                if resize.column != ix {
                    return;
                }
                this.resize(&resize, event.event.position.x, cx);
            },
        ))
        .on_drag(
            ColumnResize {
                column: ix,
                origin: StdCell::new(Pixels::ZERO),
            },
            |resize, _, window, cx| {
                resize.origin.set(window.mouse_position().x);
                cx.new(|_| Empty)
            },
        )
}

/// The rule along the foot of a row, from `start` to where the text of the last column ends.
fn rule_at(start: Pixels, theme: &Theme) -> Div {
    div()
        .absolute()
        .bottom_0()
        .left(start)
        .right(PADDING)
        .h(ROW_RULE)
        .bg(theme.table_row_border)
}

/// The rules ending at each of `feet` down the table, painted as one element. They land where a
/// [`rule_at`] the foot of each row would.
fn rules(feet: Vec<Pixels>, start: Pixels, cx: &App) -> AnyElement {
    let color = cx.theme().table_row_border;
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let (left, right) = (bounds.left() + start, bounds.right() - PADDING);
            for foot in feet {
                let foot = bounds.top() + foot;
                let rule = Bounds::from_corners(point(left, foot - ROW_RULE), point(right, foot));
                window.paint_quad(fill(rule, color));
            }
        },
    )
    .absolute()
    .top_0()
    .bottom_0()
    .left_0()
    .right_0()
    .into_any_element()
}

/// A loading stand-in for a title with a folded line under it: two bars in lines as tall as the
/// real ones, so the bars sit where the text will land.
fn stacked_skeleton(reach: Pixels, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let under = theme.text(Text::Small) * STACKED_LEADING;
    let line = |height: AbsoluteLength, bar: AbsoluteLength, width: Pixels| {
        div()
            .h(height)
            .flex()
            .items_center()
            .child(Skeleton::new().w(width).h(bar))
    };
    div()
        .flex()
        .flex_col()
        .justify_center()
        .gap_1p5()
        .child(line(
            rems(STACKED_LEADING).into(),
            rems(STACKED_LEADING * SKELETON_LINE).into(),
            reach,
        ))
        .child(line(
            under.into(),
            (under * SKELETON_LINE).into(),
            reach * SKELETON_UNDER,
        ))
        .into_any_element()
}

fn sort_icon(direction: Option<Sort>) -> &'static str {
    match direction {
        Some(Sort::Ascending) => "icons/chevron-up.svg",
        Some(Sort::Descending) => "icons/chevron-down.svg",
        None => "icons/chevrons-up-down.svg",
    }
}

/// The headings of rows shown in `order`: one over every row whose section differs from the
/// row above it, and none over a row outside any section.
fn headings<S: TableSource>(source: &S, order: &[usize], cx: &App) -> Vec<Heading> {
    let mut headings = Vec::new();
    let mut last = None;
    for (display, &row) in order.iter().enumerate() {
        let section = source.section(row, cx);
        if let Some(section) = section.filter(|_| section != last) {
            headings.push(Heading {
                display,
                slot: display + headings.len(),
                section,
            });
        }
        last = section;
    }
    headings
}

impl<S: TableSource> Render for TableState<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.delegate.measure(window, cx);
        self.reveal_picked(window, cx);

        let metrics = cx.theme().metrics;
        let row = snapped(self.delegate.row_height(metrics), window);
        let head = self.delegate.head_height(window, cx);
        let placeholders = self.placeholders(row, cx);
        let height = self.height(head, row, self.delegate.slots().max(placeholders));
        let pinned = snapped(self.viewport.top.clamp(Pixels::ZERO, height - head), window);
        let column_menu = self.column_menu.map(|at| self.column_menu(at, cx));
        let playing = self.delegate.source.playing_rows(cx);
        let playing_slot = match playing {
            Playing::One(row) => row.and_then(|row| self.delegate.display_of(row)),
            Playing::Each => self
                .delegate
                .order
                .iter()
                .position(|row| self.delegate.source.playing(*row, cx)),
        }
        .map(|display| self.delegate.slot_of(display));
        let context_menu = self.context_menu.clone().and_then(|open| {
            let visible = self.delegate.visible();
            self.delegate
                .source
                .context_menu(&open.rows, &visible, cx)
                .map(|menu| {
                    Popup::new(open.at, menu).on_close(cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                    }))
                })
        });

        let overhead = self.overhead;
        let body = match placeholders {
            0 => {
                let look = self.rows_look(head, row, playing, cx);
                let grounds = self.grounds(&look, cx);
                if grounds.fading {
                    let pulse = self.pulse.clone();
                    window.on_next_frame(move |_, cx| pulse.update(cx, |_, cx| cx.notify()));
                }
                let rules = rules(grounds.rules, grounds.start, cx);
                let mut body = vec![rules];
                body.extend(grounds.lit);
                body.push(self.body(look, window, cx));
                body
            }
            count => self.skeletons(head, row, count, cx),
        };
        // What is drawn past the bounds of a gliding box is cut off, so it is as wide as the grounds
        // of the rows, with the rows themselves back in the table's own width.
        let rows = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(-OVERHANG)
            .right(-OVERHANG)
            .layer_translate(overhead.drift)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(OVERHANG)
                    .right(OVERHANG)
                    .children(body),
            );
        let shade = overhead
            .lays
            .then(|| overhead.shade.veil(overhead.corners, cx))
            .flatten();

        div()
            .when_some(self.bar.clone(), |this, bar| {
                let scroll = bar.read(cx).scroll().clone();
                let covered_top = head + self.viewport.covered_top;
                let covered_bottom = self.viewport.covered;
                this.on_children_prepainted(move |bounds, _, cx| {
                    let marker = playing_slot.and_then(|slot| {
                        bounds.first().map(|bounds| {
                            let top = bounds.top() - scroll.bounds().top() - scroll.offset().y;
                            crate::RowMarker {
                                center: top + head + row * (slot as f32 + 0.5),
                                covered_top,
                                covered_bottom,
                            }
                        })
                    });
                    bar.update(cx, |bar, cx| bar.set_table_marker(marker, cx));
                })
            })
            // The table has to be a node for the row the arrow keys reached to claim focus.
            .id("table")
            .role(gpui::accesskit::Role::Table)
            .aria_row_count(self.delegate.row_count())
            .aria_column_count(self.delegate.columns.len())
            .key_context(TABLE_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .on_action(cx.listener(Self::select_all_rows))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::deselect))
            .on_action(cx.listener(Self::activate))
            .on_action(cx.listener(Self::remove))
            .on_action(cx.listener(Self::move_row_up))
            .on_action(cx.listener(Self::move_row_down))
            // A row dragged out of the table no longer has a gap to land in.
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                    let inside = event.bounds.contains(&event.event.position);
                    let dragged = event.drag(cx);
                    if this.carried_rows(dragged).is_some() {
                        dragged.mark_moving(inside && this.row_moves(cx) == RowMoves::On);
                    }
                    if this.drop_gap.is_some() && !inside {
                        this.drop_gap = None;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                if this.context_menu.is_some() {
                    return;
                }
                if this.delegate.selected.is_none() && this.delegate.marked.is_empty() {
                    return;
                }
                // A click into the page filter, or on its clear button, keeps what the search
                // found picked, so clearing the search can scroll back to it.
                if !this.delegate.query.is_empty() {
                    return;
                }
                this.delegate.clear_selection();
                cx.notify();
            }))
            .relative()
            .w_full()
            .h(height)
            // The rows pass under the head and all the page pins above it. The shade between them
            // keeps the rows out of the text there, or on a see-through page cuts them off.
            .child(match Shade::cuts(cx) {
                true => Shaded::new(rows, overhead.shade).into_any_element(),
                false => rows.into_any_element(),
            })
            .when_some(shade, |this, shade| this.child(shade))
            // The head blocks the pointer from the scroller behind it, so it starts the
            // scroller's middle-button auto-scroll itself.
            .when(self.delegate.headed && overhead.head > 0., |this| {
                this.child(
                    div()
                        .block_mouse_except_scroll()
                        .when_some(self.bar.clone(), |this, bar| this.middle_scroll(&bar))
                        .absolute()
                        .top(pinned)
                        .left_0()
                        .w_full()
                        .when(!overhead.docked, |this| {
                            this.layer_translate(overhead.drift)
                        })
                        .when(overhead.head < 1., |this| this.opacity(overhead.head))
                        .child(self.head_view(head, window, cx)),
                )
            })
            .when_some(context_menu, |this, menu| this.child(menu))
            .when_some(column_menu, |this, menu| this.child(menu))
            .children(
                (placeholders == 0).then(|| self.unseen(self.shown(head, row), row, window, cx)),
            )
            .child(self.pulse.clone())
    }
}

#[derive(IntoElement)]
pub struct Table<S: TableSource> {
    base: Div,
    state: Entity<TableState<S>>,
    overhead: Overhead,
}

impl<S: TableSource> Table<S> {
    /// Tells the table what its page pins over it this frame.
    pub fn overhead(mut self, overhead: Overhead) -> Self {
        self.overhead = overhead;
        self
    }
}

impl<S: TableSource> Styled for Table<S> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl<S: TableSource> InteractiveElement for Table<S> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl<S: TableSource> RenderOnce for Table<S> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let overhead = self.overhead;
        self.state.update(cx, |state, _| state.overhead = overhead);

        self.base.child(self.state)
    }
}

pub fn table<S: TableSource>(state: &Entity<TableState<S>>) -> Table<S> {
    Table {
        base: div(),
        state: state.clone(),
        overhead: Overhead::default(),
    }
}

#[derive(Default)]
struct Shown(Option<Box<dyn Listing>>);

impl Global for Shown {}

pub fn show_listing(table: Box<dyn Listing>, cx: &mut App) {
    cx.default_global::<Shown>().0 = Some(table);
}

pub fn clear_listing(cx: &mut App) {
    if cx.has_global::<Shown>() {
        cx.global_mut::<Shown>().0 = None;
    }
}

pub fn shown_listing(cx: &App) -> Option<Box<dyn Listing>> {
    Some(cx.try_global::<Shown>()?.0.as_ref()?.boxed())
}

pub trait Listing {
    fn layout(&self, cx: &App) -> Layout;
    fn set_layout(&self, layout: Layout, cx: &mut App);
    fn sorting(&self, cx: &App) -> Option<Sorting>;
    fn set_sorting(&self, sorting: Option<Sorting>, cx: &mut App);
    fn sortables(&self, cx: &App) -> Vec<SortAxis>;
    fn cycle_sort(&self, column: &str, cx: &mut App);
    fn row_count(&self, cx: &App) -> usize;
    /// How tall the names of the columns stand over the rows, zero for a table without them.
    fn head_height(&self, window: &Window, cx: &App) -> Pixels;
    fn filters(&self, cx: &App) -> Vec<Filter>;
    fn filter(&self, change: FilterChange, cx: &mut App);
    fn filtering(&self, cx: &App) -> bool;
    fn narrowed(&self, cx: &App) -> bool;
    fn toggles(&self, cx: &App) -> Vec<Toggle>;
    /// Fits the columns to `width`. A change under half a pixel does nothing, so a page may
    /// call it every frame.
    fn set_width(&self, width: Pixels, cx: &mut App);
    fn set_query(&self, query: &str, cx: &mut App);
    fn set_viewport(&self, viewport: Viewport, cx: &mut App);
    fn rebuild(&self, cx: &mut App);
    fn refresh(&self, cx: &mut App);
    fn element(&self) -> AnyElement;
    fn boxed(&self) -> Box<dyn Listing>;
    fn claim(&self, cx: &mut App) {
        show_listing(self.boxed(), cx);
    }
    /// Hands the rows the keyboard focus, so they answer the keys themselves from here on. A
    /// walk does not take it on its own: a filter field walks the list while the query is still
    /// being typed, and the field has to keep it.
    fn focus(&self, window: &mut Window, cx: &mut App);
    fn select_next(&self, window: &mut Window, cx: &mut App);
    fn select_previous(&self, window: &mut Window, cx: &mut App);
    fn page_down(&self, window: &mut Window, cx: &mut App);
    fn page_up(&self, window: &mut Window, cx: &mut App);
    fn select_first(&self, window: &mut Window, cx: &mut App);
    fn select_last(&self, window: &mut Window, cx: &mut App);
    fn select_all(&self, window: &mut Window, cx: &mut App);
    fn deselect(&self, cx: &mut App);
    fn activate(&self, cx: &mut App);
    fn remove(&self, cx: &mut App);
}

impl<S: TableSource> Listing for Entity<TableState<S>> {
    fn layout(&self, cx: &App) -> Layout {
        self.read(cx).delegate().layout().clone()
    }

    fn set_layout(&self, layout: Layout, cx: &mut App) {
        self.update(cx, |table, cx| {
            table.delegate_mut().set_layout(layout, cx);
            table.refresh(cx);
        });
    }

    fn sorting(&self, cx: &App) -> Option<Sorting> {
        self.read(cx).delegate().sorting()
    }

    fn set_sorting(&self, sorting: Option<Sorting>, cx: &mut App) {
        self.update(cx, |table, cx| {
            table.delegate_mut().set_sorting(sorting, cx);
            table.refresh(cx);
        });
    }

    fn sortables(&self, cx: &App) -> Vec<SortAxis> {
        self.read(cx).delegate().sortables(cx)
    }

    fn cycle_sort(&self, column: &str, cx: &mut App) {
        let column = column.to_owned();
        self.update(cx, |table, cx| {
            table.delegate_mut().cycle(&column, cx);
            table.refresh(cx);
            cx.emit(TableEvent::SortChanged);
        });
    }

    fn toggles(&self, cx: &App) -> Vec<Toggle> {
        self.read(cx).delegate().toggles(cx)
    }

    fn row_count(&self, cx: &App) -> usize {
        self.read(cx).delegate().row_count()
    }

    fn head_height(&self, window: &Window, cx: &App) -> Pixels {
        self.read(cx).delegate().head_height(window, cx)
    }

    fn filters(&self, cx: &App) -> Vec<Filter> {
        self.read(cx).delegate().source().filter_axes(cx)
    }

    fn filter(&self, change: FilterChange, cx: &mut App) {
        self.update(cx, |table, cx| {
            if table.delegate_mut().source_mut().filter(change, cx) {
                table.delegate_mut().reorder(cx);
                table.refresh(cx);
            }
        });
    }

    fn filtering(&self, cx: &App) -> bool {
        let delegate = self.read(cx).delegate();
        !delegate.query().is_empty() || delegate.source().filtered(cx)
    }

    fn narrowed(&self, cx: &App) -> bool {
        self.read(cx).delegate().source().filtered(cx)
    }

    fn set_width(&self, width: Pixels, cx: &mut App) {
        self.update(cx, |table, cx| {
            if table.delegate_mut().set_width(width, cx) {
                table.refresh(cx);
            }
        });
    }

    fn set_query(&self, query: &str, cx: &mut App) {
        self.update(cx, |table, cx| {
            table.delegate_mut().set_query(query, cx);
            table.refresh(cx);
        });
    }

    fn set_viewport(&self, viewport: Viewport, cx: &mut App) {
        self.update(cx, |table, _| table.set_viewport(viewport));
    }

    fn rebuild(&self, cx: &mut App) {
        self.update(cx, |table, cx| table.rebuild(cx));
    }

    fn refresh(&self, cx: &mut App) {
        self.update(cx, |table, cx| table.refresh(cx));
    }

    fn element(&self) -> AnyElement {
        table(self).into_any_element()
    }

    fn boxed(&self) -> Box<dyn Listing> {
        Box::new(self.clone())
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |table, cx| window.focus(&table.focus.clone(), cx));
    }

    fn select_next(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |table, cx| table.step(1, window, cx));
    }

    fn select_previous(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |table, cx| table.step(-1, window, cx));
    }

    fn page_down(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |table, cx| table.page(1, window, cx));
    }

    fn page_up(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |table, cx| table.page(-1, window, cx));
    }

    fn select_first(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |table, cx| table.end(false, window, cx));
    }

    fn select_last(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |table, cx| table.end(true, window, cx));
    }

    fn select_all(&self, _: &mut Window, cx: &mut App) {
        self.update(cx, |table, cx| {
            if table.delegate.pick_every() {
                cx.notify();
            }
        });
    }

    fn deselect(&self, cx: &mut App) {
        self.update(cx, |table, cx| {
            table.delegate.clear_selection();
            table.context_menu = None;
            cx.notify();
        });
    }

    fn activate(&self, cx: &mut App) {
        self.update(cx, |table, cx| table.fire_activate(cx));
    }

    fn remove(&self, cx: &mut App) {
        self.update(cx, |table, cx| table.fire_remove(cx));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{ScrollHandle, TestAppContext, VisualTestContext};

    use crate::pin::PinKind;

    use super::*;
    use crate::theme::Theme;

    #[derive(Clone, Copy, PartialEq)]
    enum Song {
        Cover,
        Title,
    }

    /// A bare list of movable rows, each a song pin named by its index, where any search keeps
    /// only the odd ones.
    struct Rows;

    static COLUMNS: &[ColumnSpec<Song>] = &[
        ColumnSpec::artwork(Song::Cover),
        ColumnSpec {
            key: "title",
            ..ColumnSpec::filling(Song::Title)
        },
    ];

    impl TableSource for Rows {
        type Field = Song;

        fn columns(&self) -> &'static [ColumnSpec<Self::Field>] {
            COLUMNS
        }

        fn rows(&self, _cx: &App) -> usize {
            1000
        }

        fn cell(&self, _cell: Cell<Self::Field>, _cx: &mut App) -> AnyElement {
            div().into_any_element()
        }

        fn matches(&self, row: usize, query: &str, _cx: &App) -> bool {
            query.is_empty() || row % 2 == 1
        }

        fn picking(&self) -> bool {
            true
        }

        fn pin(&self, row: usize, _cx: &App) -> Option<Pin> {
            Some(Pin::new(PinKind::Song, row.to_string(), row.to_string()))
        }

        fn row_moves(&self, _cx: &App) -> RowMoves {
            RowMoves::On
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Part {
        Number,
        Title,
        Note,
    }

    /// Rows where only the even ones carry a note and any search keeps only the odd ones.
    struct Notes;

    static NOTED: &[ColumnSpec<Part>] = &[
        ColumnSpec::numbering(Part::Number, px(36.)),
        ColumnSpec {
            key: "title",
            ..ColumnSpec::filling(Part::Title)
        },
        ColumnSpec {
            key: "note",
            ..ColumnSpec::filling(Part::Note)
        },
    ];

    impl TableSource for Notes {
        type Field = Part;

        fn columns(&self) -> &'static [ColumnSpec<Self::Field>] {
            NOTED
        }

        fn rows(&self, _cx: &App) -> usize {
            100
        }

        fn cell(&self, _cell: Cell<Self::Field>, _cx: &mut App) -> AnyElement {
            div().into_any_element()
        }

        fn matches(&self, row: usize, query: &str, _cx: &App) -> bool {
            query.is_empty() || row % 2 == 1
        }

        fn populated(&self, field: Part, rows: &[usize], _cx: &App) -> bool {
            field != Part::Note || rows.iter().any(|row| row % 2 == 0)
        }
    }

    /// A table of 1000 rows seen through 400px from its top, following a scroll handle the test
    /// reads back, with the row and head heights it draws at.
    fn table(
        cx: &mut TestAppContext,
    ) -> (
        Entity<TableState<Rows>>,
        ScrollHandle,
        VisualTestContext,
        Pixels,
        Pixels,
    ) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let scroll = ScrollHandle::new();
        let followed = scroll.clone();
        let (view, mut cx) = cx.add_window_view(move |_, cx| {
            let bar = cx.new(|_| Scrollbar::new(followed));
            let mut table =
                TableState::new(TableDelegate::new(Rows, px(800.), cx), cx).follow(&bar, cx);
            table.set_viewport(seen_from(px(0.)));
            table
        });
        let (row, head) = view.update_in(&mut cx, |table, window, cx| {
            let metrics = cx.theme().metrics;
            (
                snapped(table.delegate.row_height(metrics), window),
                snapped(metrics.header, window),
            )
        });
        (view, scroll, cx, row, head)
    }

    /// Searches, picks source row `pick` and clears the search, all before the next render.
    fn search_pick_clear(view: &Entity<TableState<Rows>>, pick: usize, cx: &mut VisualTestContext) {
        view.update(cx, |table, cx| {
            table.delegate.set_query("odd", cx);
            table.delegate.pick(pick, false, false);
            table.delegate.set_query("", cx);
            cx.notify();
        });
    }

    #[gpui::test]
    async fn only_a_new_search_drops_a_pending_reveal(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            let mut table = TableDelegate::new(Rows, px(800.), cx);
            table.set_query("", cx);
            assert_eq!(table.pending_reveal, None);
            table.set_query("odd", cx);
            table.set_query("", cx);
            table.set_query("", cx);
            assert_eq!(table.pending_reveal, Some(Reveal::Nearest));
            table.set_query("ev", cx);
            assert_eq!(table.pending_reveal, None);
        });
    }

    #[gpui::test]
    async fn a_search_narrows_the_shown_rows_but_not_the_kept_ones(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            let mut table = TableDelegate::new(Rows, px(800.), cx);
            table.set_query("odd", cx);
            assert_eq!(table.row_count(), 500);
            assert_eq!(table.kept().len(), 1000);
            assert_eq!(table.kept()[..3], [0, 1, 2]);
        });
    }

    #[gpui::test]
    async fn artwork_has_a_name_in_the_menu_but_not_the_header(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            let mut table = TableDelegate::new(Rows, px(800.), cx).with_column_menu(&["title"]);
            let choices = table.choices(cx);
            let [cover] = choices.as_slice() else {
                panic!("only the cover should be offered");
            };
            assert_eq!(cover.label.as_ref(), "Cover");
            assert!(cover.visible);
            assert!(table.columns[0].spec.label().is_empty());

            let mut layout = table.layout().clone();
            layout.toggle(table.columns[0].spec, true);
            table.set_layout(layout, cx);
            assert!(!table.choices(cx)[0].visible);
            assert_eq!(table.columns.len(), 1);
            assert_eq!(table.columns[0].spec.key, "title");
        });
    }

    #[gpui::test]
    async fn a_column_only_searched_out_rows_fill_leaves(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            let mut table = TableDelegate::new(Notes, px(800.), cx);
            let keys = |table: &TableDelegate<Notes>| {
                table
                    .columns
                    .iter()
                    .map(|column| column.spec.key)
                    .collect::<Vec<_>>()
            };
            assert_eq!(keys(&table), ["index", "title", "note"]);
            table.set_query("odd", cx);
            assert_eq!(keys(&table), ["index", "title"]);
            table.set_query("", cx);
            assert_eq!(keys(&table), ["index", "title", "note"]);
        });
    }

    #[gpui::test]
    async fn the_numbers_widen_only_for_a_list_of_a_hundred(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            let mut table = TableDelegate::new(Notes, px(800.), cx);
            let mut starts = |rows: usize| {
                table.set_limit(Some(rows), cx);
                table.offset(1)
            };
            assert_eq!(starts(0), starts(99));
            assert_eq!(starts(5), starts(99));
            assert!(starts(100) > starts(99));
        });
    }

    #[gpui::test]
    async fn a_cleared_search_scrolls_down_to_a_hidden_selection(cx: &mut TestAppContext) {
        let (view, scroll, ref mut cx, row, head) = table(cx);
        let hero = px(200.);
        view.update(cx, |table, _| {
            table.set_viewport(Viewport {
                lead: hero,
                ..seen_from(px(0.))
            })
        });
        search_pick_clear(&view, 999, cx);
        cx.run_until_parked_with_frame();

        let shown = -scroll.offset().y - hero;
        let top = head + row * 999.;
        assert!(
            shown + head <= top && top + row <= shown + px(400.),
            "row 999 at {top:?} is outside {shown:?}..{:?}",
            shown + px(400.)
        );
        let viewport = view.read_with(cx, |table, _| table.viewport);
        assert_eq!((viewport.top, viewport.lead), (shown, px(0.)));
    }

    #[gpui::test]
    async fn a_row_pointed_out_waits_for_the_page_to_place_the_table(cx: &mut TestAppContext) {
        let (view, scroll, ref mut cx, row, head) = table(cx);
        let point_out = |unplaced, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |table, cx| {
                table.set_viewport(Viewport {
                    unplaced,
                    ..seen_from(px(0.))
                });
                table.delegate_mut().point_out(500);
                cx.notify();
            });
            cx.run_until_parked_with_frame();
        };
        point_out(true, cx);
        assert_eq!(scroll.offset().y, px(0.));

        point_out(false, cx);
        let shown = -scroll.offset().y;
        let middle = head + row * 500. + row / 2.;
        assert_eq!(middle, shown + (head + px(400.)) / 2.);
    }

    #[gpui::test]
    async fn a_cleared_search_scrolls_up_once(cx: &mut TestAppContext) {
        let (view, scroll, ref mut cx, row, _) = table(cx);
        scroll.set_offset(point(px(0.), -row * 20.));
        view.update(cx, |table, _| table.set_viewport(seen_from(row * 20.)));
        search_pick_clear(&view, 1, cx);
        cx.run_until_parked_with_frame();
        assert_eq!(scroll.offset().y, -row);

        scroll.set_offset(point(px(0.), px(0.)));
        view.update(cx, |table, cx| {
            table.set_viewport(seen_from(px(0.)));
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        assert_eq!(scroll.offset().y, px(0.));
    }

    #[gpui::test]
    async fn a_cleared_search_leaves_a_visible_selection_alone(cx: &mut TestAppContext) {
        let (view, scroll, ref mut cx, _, _) = table(cx);
        search_pick_clear(&view, 1, cx);
        cx.run_until_parked_with_frame();
        assert_eq!(scroll.offset().y, px(0.));
    }

    #[gpui::test]
    async fn a_pick_after_the_clear_moves_the_reveal(cx: &mut TestAppContext) {
        let (view, scroll, ref mut cx, row, head) = table(cx);
        view.update(cx, |table, cx| {
            table.delegate.set_query("odd", cx);
            table.delegate.pick(999, false, false);
            table.delegate.set_query("", cx);
            table.delegate.pick(500, false, false);
            cx.notify();
        });
        cx.run_until_parked_with_frame();

        let shown = -scroll.offset().y;
        let top = head + row * 500.;
        assert!(
            shown + head <= top && top + row <= shown + px(400.),
            "row 500 at {top:?} is outside {shown:?}..{:?}",
            shown + px(400.)
        );
    }

    /// A table of `Rows` with a drop target over its right side that keeps what lands on it.
    struct DropProbe {
        table: Entity<TableState<Rows>>,
        dropped: Rc<RefCell<Option<DraggedPin>>>,
    }

    impl Render for DropProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let dropped = self.dropped.clone();
            div()
                .relative()
                .size_full()
                .child(self.table.clone())
                .child(
                    div()
                        .id("drop-probe")
                        .absolute()
                        .top_0()
                        .left(px(100.))
                        .size(px(50.))
                        .on_drop(move |pin: &DraggedPin, _, _| {
                            *dropped.borrow_mut() = Some(pin.clone())
                        }),
                )
        }
    }

    #[gpui::test]
    async fn a_press_on_a_selection_drags_all_of_it(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let dropped = Rc::new(RefCell::new(None));
        let kept = dropped.clone();
        let (probe, ref mut cx) = cx.add_window_view(move |_, cx| DropProbe {
            table: cx.new(|cx| {
                let mut table = TableState::new(TableDelegate::new(Rows, px(800.), cx), cx);
                table.set_viewport(seen_from(px(0.)));
                table
            }),
            dropped: kept,
        });
        let view = probe.read_with(cx, |probe, _| probe.table.clone());
        let (row, head) = view.update_in(cx, |table, window, cx| {
            let metrics = cx.theme().metrics;
            (
                snapped(table.delegate.row_height(metrics), window),
                snapped(metrics.header, window),
            )
        });
        let first = point(px(20.), head + row / 2.);
        let second = point(first.x, first.y + row);
        let target = point(px(125.), px(20.));
        let (plain, left) = (Modifiers::default(), MouseButton::Left);
        let picked =
            |cx: &mut VisualTestContext| view.read_with(cx, |table, _| table.delegate.picked());
        let drag = |from, cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(from, None, plain);
            cx.simulate_mouse_down(from, left, plain);
            cx.simulate_mouse_move(target, left, plain);
            cx.simulate_mouse_up(target, left, plain);
            let dropped = dropped
                .borrow_mut()
                .take()
                .expect("the probe takes the drop");
            let ids = dropped
                .pins()
                .iter()
                .map(|pin| pin.id.clone())
                .collect::<Vec<_>>();
            (ids, dropped.spot(ROWS).map(|spot| spot.index))
        };
        view.update(cx, |table, cx| {
            table.delegate.pick(0, false, false);
            table.delegate.pick(2, false, true);
            cx.notify();
        });

        assert_eq!(
            drag(first, cx),
            (vec!["0".into(), "2".into()], Some(0)),
            "a selection drags from the row it was pressed on"
        );
        assert_eq!(picked(cx), [0, 2], "a drag leaves the selection alone");

        cx.simulate_click(first, plain);
        assert_eq!(picked(cx), [0], "a click narrows the selection to its row");

        assert_eq!(drag(second, cx), (vec!["1".into()], Some(1)));
        assert_eq!(picked(cx), [1]);
    }

    /// Dropping a picked selection between rows asks the view to move all of it.
    #[gpui::test]
    async fn a_selection_dropped_between_rows_asks_to_move_all_of_it(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let (view, ref mut cx) = cx.add_window_view(|_, cx| {
            let mut table = TableState::new(TableDelegate::new(Rows, px(800.), cx), cx);
            table.set_viewport(seen_from(px(0.)));
            table
        });
        let moved = Rc::new(RefCell::new(Vec::new()));
        let kept = moved.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &TableEvent, _| {
                if let TableEvent::MovedMany { rows, gap } = event {
                    kept.borrow_mut().push((rows.clone(), *gap));
                }
            })
        });
        let (row, head) = view.update_in(cx, |table, window, cx| {
            let metrics = cx.theme().metrics;
            (
                snapped(table.delegate.row_height(metrics), window),
                snapped(metrics.header, window),
            )
        });
        let first = point(px(20.), head + row / 2.);
        // the top quarter of the fifth row is the gap before it
        let target = point(px(20.), head + row * 4. + row / 4.);
        let (plain, left) = (Modifiers::default(), MouseButton::Left);
        view.update(cx, |table, cx| {
            table.delegate.pick(0, false, false);
            table.delegate.pick(2, false, true);
            cx.notify();
        });

        cx.simulate_mouse_move(first, None, plain);
        cx.simulate_mouse_down(first, left, plain);
        cx.simulate_mouse_move(target, left, plain);
        cx.simulate_mouse_move(target, left, plain);
        assert_eq!(
            view.read_with(cx, |table, _| table.drop_gap),
            Some(4),
            "the gap before the fifth row is marked"
        );
        cx.simulate_mouse_up(target, left, plain);

        assert_eq!(*moved.borrow(), vec![(vec![0, 2], 4)]);
    }

    /// How often each row built its cells, by row.
    type Built = Rc<RefCell<HashMap<usize, usize>>>;

    /// A hundred rows that count how often they are built.
    struct Counted(Built);

    impl TableSource for Counted {
        type Field = Song;

        fn columns(&self) -> &'static [ColumnSpec<Self::Field>] {
            &COLUMNS[1..]
        }

        fn rows(&self, _cx: &App) -> usize {
            100
        }

        fn cell(&self, cell: Cell<Self::Field>, _cx: &mut App) -> AnyElement {
            *self.0.borrow_mut().entry(cell.row).or_default() += 1;
            div().into_any_element()
        }
    }

    /// A page that glides its table up by `scrolled` and draws on every frame, as the page of a
    /// screen does.
    struct Gliding {
        table: Entity<TableState<Counted>>,
        scrolled: Pixels,
    }

    impl Render for Gliding {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            window.request_animation_frame();
            let scrolled = self.scrolled;
            self.table
                .update(cx, |table, _| table.set_viewport(seen_from(scrolled)));
            div().size_full().overflow_hidden().child(
                div()
                    .absolute()
                    .top(-scrolled)
                    .w(px(800.))
                    .child(self.table.clone()),
            )
        }
    }

    /// The pointer lights the rows that pass under it, which must not have the others built.
    #[gpui::test]
    async fn a_glide_under_the_pointer_builds_no_other_row_again(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let built = Built::default();
        let counted = Counted(built.clone());
        let (page, ref mut cx) = cx.add_window_view(move |_, cx| Gliding {
            table: cx.new(|cx| TableState::new(TableDelegate::new(counted, px(800.), cx), cx)),
            scrolled: px(0.),
        });
        // A pixel is no whole number of device pixels here, so gpui takes a box that turns up a
        // pixel off from another for one an animation moves.
        cx.simulate_scale_factor_change(1.25);
        cx.run_until_parked_with_frame();
        let table = page.read_with(cx, |page, _| page.table.clone());
        let (row, head) = table.update_in(cx, |table, window, cx| {
            let metrics = cx.theme().metrics;
            (
                snapped(table.delegate.row_height(metrics), window),
                snapped(metrics.header, window),
            )
        });
        let pointer = point(px(20.), head + row / 2.);
        cx.simulate_mouse_move(pointer, None, Modifiers::default());
        cx.run_until_parked_with_frame();
        built.borrow_mut().clear();

        let (steps, step) = (90, px(1.6));
        for ix in 0..steps {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(8));
            page.update(cx, |page, cx| {
                page.scrolled += step;
                cx.notify();
            });
            cx.run_until_parked_with_frame();
            // Rows hear where the pointer is only from an event, as a scroll sends one.
            let nudged = pointer + point(px((ix % 2) as f32), px(0.));
            cx.simulate_mouse_move(nudged, None, Modifiers::default());
        }

        let passed = (step * steps as f32 / row).ceil() as usize + 1;
        let built = built.borrow();
        let lit = (0..passed).filter(|row| built.contains_key(row)).count();
        assert!(lit > 1, "the pointer lit {lit} rows: {built:?}");
        for row in passed + 1..passed + 4 {
            let times = built.get(&row).copied().unwrap_or(0);
            assert!(times <= 1, "row {row} was built {times} times: {built:?}");
        }
    }

    /// Picked rows that sit apart still move at a gap between them, where dropping the run pulls
    /// those rows out of each other's company.
    #[gpui::test]
    async fn a_selection_apart_moves_at_a_gap_between_its_rows(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let (view, ref mut cx) = cx.add_window_view(|_, cx| {
            let mut table = TableState::new(TableDelegate::new(Rows, px(800.), cx), cx);
            table.set_viewport(seen_from(px(0.)));
            table
        });
        let moved = Rc::new(RefCell::new(Vec::new()));
        let kept = moved.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &TableEvent, _| {
                if let TableEvent::MovedMany { rows, gap } = event {
                    kept.borrow_mut().push((rows.clone(), *gap));
                }
            })
        });
        let (row, head) = view.update_in(cx, |table, window, cx| {
            let metrics = cx.theme().metrics;
            (
                snapped(table.delegate.row_height(metrics), window),
                snapped(metrics.header, window),
            )
        });
        let first = point(px(20.), head + row / 2.);
        // the top quarter of the second row is the gap between the two picked rows
        let between = point(px(20.), head + row + row / 4.);
        let (plain, left) = (Modifiers::default(), MouseButton::Left);
        view.update(cx, |table, cx| {
            table.delegate.pick(0, false, false);
            table.delegate.pick(2, false, true);
            cx.notify();
        });

        cx.simulate_mouse_move(first, None, plain);
        cx.simulate_mouse_down(first, left, plain);
        cx.simulate_mouse_move(between, left, plain);
        cx.simulate_mouse_move(between, left, plain);
        assert_eq!(
            view.read_with(cx, |table, _| table.drop_gap),
            Some(1),
            "the gap between the two picked rows is marked"
        );
        cx.simulate_mouse_up(between, left, plain);

        assert_eq!(*moved.borrow(), vec![(vec![0, 2], 1)]);
    }

    /// A selection a key changes while the drag runs still moves the rows the drag captured, not
    /// the rows picked by then.
    #[gpui::test]
    async fn a_selection_changed_mid_drag_moves_the_rows_the_drag_captured(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let (view, ref mut cx) = cx.add_window_view(|_, cx| {
            let mut table = TableState::new(TableDelegate::new(Rows, px(800.), cx), cx);
            table.set_viewport(seen_from(px(0.)));
            table
        });
        let moved = Rc::new(RefCell::new(Vec::new()));
        let kept = moved.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &TableEvent, _| {
                if let TableEvent::MovedMany { rows, gap } = event {
                    kept.borrow_mut().push((rows.clone(), *gap));
                }
            })
        });
        let (row, head) = view.update_in(cx, |table, window, cx| {
            let metrics = cx.theme().metrics;
            (
                snapped(table.delegate.row_height(metrics), window),
                snapped(metrics.header, window),
            )
        });
        let first = point(px(20.), head + row / 2.);
        let gap_two = point(px(20.), head + row * 2. + row / 4.);
        let target = point(px(20.), head + row * 4. + row / 4.);
        let (plain, left) = (Modifiers::default(), MouseButton::Left);
        view.update(cx, |table, cx| {
            table.delegate.pick(0, false, false);
            table.delegate.pick(2, false, true);
            cx.notify();
        });

        cx.simulate_mouse_move(first, None, plain);
        cx.simulate_mouse_down(first, left, plain);
        // the first move starts the drag, which captures the picked rows
        cx.simulate_mouse_move(gap_two, left, plain);
        cx.simulate_mouse_move(gap_two, left, plain);
        // a keyboard pick while the pointer is down picks other rows
        view.update(cx, |table, cx| {
            table.delegate.pick(3, false, false);
            cx.notify();
        });
        cx.simulate_mouse_move(target, left, plain);
        cx.simulate_mouse_move(target, left, plain);
        assert_eq!(
            view.read_with(cx, |table, _| table.drop_gap),
            Some(4),
            "the drop keeps marking a gap the captured run can reach"
        );
        cx.simulate_mouse_up(target, left, plain);

        assert_eq!(
            *moved.borrow(),
            vec![(vec![0, 2], 4)],
            "the rows the drag captured move, not the rows picked since"
        );
    }

    #[gpui::test]
    async fn a_table_without_its_numbers_still_fits_its_width(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            let mut table = TableDelegate::new(Notes, px(800.), cx);
            let wide = |table: &TableDelegate<Notes>| {
                table
                    .columns
                    .iter()
                    .fold(px(0.), |sum, column| sum + column.width)
            };
            let numbered = wide(&table);
            assert_eq!(table.columns.len(), 3);

            let mut layout = Layout::default();
            layout.toggle(&NOTED[0], cx.theme().metrics.stacks);
            table.set_layout(layout, cx);
            assert_eq!(table.columns.len(), 2);
            assert!((wide(&table) - numbered).abs() < px(1.));
        });
    }

    fn seen_from(top: Pixels) -> Viewport {
        Viewport {
            top,
            height: px(400.),
            ..Viewport::default()
        }
    }
}
