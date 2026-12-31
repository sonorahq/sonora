use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::actions;
use gpui::{
    App, Bounds, Context, EntityInputHandler, FocusHandle, Focusable, Global, MouseButton,
    MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollEvent, SharedString, TextAlign,
    UTF16Selection, Window, WrapAffinity, WrappedLine, point, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::glide::{Glide, ScrollPosition};

mod element;

pub use element::FieldMarks;

actions!(
    input,
    [
        Backspace,
        BackspaceWord,
        BackspaceToStart,
        Delete,
        DeleteWord,
        DeleteToEnd,
        Left,
        Right,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectWordLeft,
        SelectWordRight,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        Paste,
        Dismiss,
        Cut,
        Copy,
        Space,
        ShowCharacterPalette,
        Newline,
        Up,
        Down,
        SelectUp,
        SelectDown
    ]
);

pub const INPUT_CONTEXT: &str = "Input";
/// Added while multiline, so Enter and the vertical arrows stay in the field.
pub const MULTILINE_CONTEXT: &str = "Multiline";
/// Both contexts stacked (a multiline field's).
pub const MULTILINE_INPUT_CONTEXT: &str = "Input Multiline";

const CARET: Pixels = px(2.);
const CARET_LINES: f32 = 1.25;
/// The characters DirectWrite starts a new line at.
const LINE_BREAKS: [char; 7] = [
    '\n', '\u{b}', '\u{c}', '\r', '\u{85}', '\u{2028}', '\u{2029}',
];
/// Whether the platform has an X11 or Wayland primary selection, which GPUI exposes only on
/// Linux and FreeBSD.
const PRIMARY_SELECTION: bool = cfg!(any(target_os = "linux", target_os = "freebsd"));

/// Whether the desktop lets a middle click paste the primary selection. GNOME can switch it off,
/// and `refresh_primary_paste` keeps this in step with that switch.
static PRIMARY_PASTE: AtomicBool = AtomicBool::new(true);

type Motion = fn(&str, usize) -> usize;

/// Set while a press that `keep_focus` claimed for a field is dispatched, so the field it landed
/// outside of does not let go of the focus.
#[derive(Default)]
struct Kept(bool);

impl Global for Kept {}

/// Where the keyboard goes when a field or menu lets go of it with nothing earlier to hand it
/// back to. A window without focus sends shortcuts and the actions buttons dispatch only to its
/// root element, so an app points this at the view that handles them.
pub struct FocusFallback(Option<FocusHandle>);

impl Global for FocusFallback {}

/// Re-reads GNOME's middle-click paste switch through the settings portal and repaints every
/// window when it changed. A desktop that does not expose the switch keeps middle-click paste on.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub fn refresh_primary_paste(cx: &mut App) {
    use gpui::AppContext as _;

    cx.spawn(async move |cx| {
        let enabled = cx
            .background_spawn(async {
                let settings = ashpd::desktop::settings::Settings::new().await.ok()?;
                settings
                    .read::<bool>("org.gnome.desktop.interface", "gtk-enable-primary-paste")
                    .await
                    .ok()
            })
            .await
            .unwrap_or(true);
        if PRIMARY_PASTE.swap(enabled, Ordering::Relaxed) != enabled {
            cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
pub fn refresh_primary_paste(_cx: &mut App) {}

/// Keeps the focused field focused through the press being dispatched now. A panel that hangs
/// off a field, such as a `Dropdown` under it, calls this from a capture listener.
pub(crate) fn keep_focus(window: &mut Window, cx: &mut App) {
    cx.set_global(Kept(true));
    // The field decides in a call deferred before this one, and the hold outlives it by one more
    // deferral whichever of the two listeners ran first.
    window.defer(cx, |window, cx| {
        window.defer(cx, |_, cx| cx.set_global(Kept(false)))
    });
}

impl FocusFallback {
    /// Makes `fallback` the place `release` hands the keyboard to. `None` leaves the window
    /// without focus instead.
    pub fn set(fallback: Option<FocusHandle>, cx: &mut App) {
        if cx.try_global::<Self>().map(|kept| &kept.0) == Some(&fallback) {
            return;
        }
        cx.set_global(Self(fallback));
    }

    pub fn get(cx: &App) -> Option<FocusHandle> {
        cx.try_global::<Self>()
            .and_then(|fallback| fallback.0.clone())
    }

    /// Takes the keyboard from whatever holds it and gives it to the focus fallback at once, so
    /// an action dispatched before the next frame still finds its handler.
    pub fn release(window: &mut Window, cx: &mut App) {
        match Self::get(cx) {
            Some(fallback) => window.focus(&fallback, cx),
            None => window.blur(cx),
        }
    }
}

/// Moving focus from code that runs while a frame draws.
pub trait FocusAfterFrame {
    /// Moves focus here once the frame being drawn has finished. Code that runs while a frame
    /// draws calls this rather than `Window::focus`, because moving focus mid-frame reports two
    /// focused nodes to the accessibility tree and a debug build panics on that.
    fn focus_after_frame(&self, window: &mut Window, cx: &mut App);
}

impl FocusAfterFrame for FocusHandle {
    fn focus_after_frame(&self, window: &mut Window, cx: &mut App) {
        let focus = self.clone();
        window.defer(cx, move |window, cx| window.focus(&focus, cx));
    }
}

/// Whether a middle click in a field pastes the primary selection right now.
fn primary_paste() -> bool {
    PRIMARY_SELECTION && PRIMARY_PASTE.load(Ordering::Relaxed)
}

/// `text` on one line: every line break becomes one space, `\r\n` included. A field holds one
/// line, and GPUI on Windows draws nothing for a line with more than four line breaks.
pub fn single_line(text: &str) -> String {
    text.replace("\r\n", " ").replace(LINE_BREAKS, " ")
}

fn clamp_offset(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn clamp_range(text: &str, range: &Range<usize>) -> Range<usize> {
    let start = clamp_offset(text, range.start);
    start..clamp_offset(text, range.end).max(start)
}

/// Whether `grapheme` is a line break (kept unmasked when multiline).
fn line_break(grapheme: &str) -> bool {
    grapheme
        .chars()
        .next()
        .is_some_and(|character| LINE_BREAKS.contains(&character))
}

fn mask_len(grapheme: &str) -> usize {
    match line_break(grapheme) {
        true => grapheme.len(),
        false => MASK.len(),
    }
}

const MASK: &str = "•";

fn mask_map(content: &str) -> Vec<usize> {
    let mut map = vec![0usize; content.len() + 1];
    let mut display = 0usize;
    for (start, grapheme) in content.grapheme_indices(true) {
        map[start..start + grapheme.len()].fill(display);
        display += mask_len(grapheme);
    }
    map[content.len()] = display;
    map
}

pub(crate) fn masked_text(content: &str) -> (SharedString, Vec<usize>) {
    let mut text = String::with_capacity(content.len());
    for grapheme in content.graphemes(true) {
        match line_break(grapheme) {
            true => text.push_str(grapheme),
            false => text.push_str(MASK),
        }
    }
    (text.into(), mask_map(content))
}

fn content_at(content: &str, display: usize) -> usize {
    let map = mask_map(content);
    let at = map.partition_point(|&offset| offset < display);
    at.min(content.len())
}

/// Caret stops in visual order: a content offset, which side of it the caret sits on
/// (downstream of the following character or not), and where that side is drawn.
type CaretStops = Vec<(usize, bool, Point<Pixels>)>;

/// One paragraph, wrapped at the field's width.
struct TextLine {
    shaped: WrappedLine,
    start: usize,
    top: Pixels,
    /// The paragraph's grapheme boundaries, which include the insides of ligatures that
    /// glyph starts alone would skip as caret stops.
    bounds: Vec<usize>,
    /// A single-row bidirectional paragraph's glyphs by their logical edges, empty when
    /// the paragraph reads left to right or wraps. The placed layout gives one point per
    /// offset there, but a boundary between runs of opposite directions has two: past the
    /// glyph before it on one side of the run, before the glyph at it on the other.
    edges: Vec<GlyphEdges>,
}

/// One glyph's caret edges in reading order: where the caret sits before it and after it.
#[derive(Clone, Copy)]
struct GlyphEdges {
    index: usize,
    before: Pixels,
    after: Pixels,
}

impl TextLine {
    /// Where the caret at `bound` sits on one side in a bidirectional paragraph: downstream
    /// is past the glyph before it, upstream is before the glyph at it. `None` outside such
    /// a paragraph or inside a glyph, where the placed layout's point stands.
    fn edge_point(&self, bound: usize, downstream: bool) -> Option<Point<Pixels>> {
        if self.edges.is_empty() {
            return None;
        }
        let following = self.edges.iter().find(|edge| edge.index == bound);
        let preceding = self.edges.iter().rev().find(|edge| edge.index < bound);
        if bound != self.shaped.len() && following.is_none() {
            return None;
        }
        let x = match downstream {
            true => preceding.map_or(following?.before, |edge| edge.after),
            false => following.map_or(preceding?.after, |edge| edge.before),
        };
        Some(point(x, self.top))
    }
}

/// The logical edges of `runs` of glyphs (byte index and left edge, in shaped order) in a
/// paragraph `width` wide. Left-to-right glyphs (indices ascending) need none, as both sides
/// of a boundary share a point there; a run against the byte order is read from its other
/// edge. A run of one glyph takes its direction from its logical neighbours instead.
fn bidirectional_edges(runs: &[&[(usize, Pixels)]], width: Pixels) -> Vec<GlyphEdges> {
    if runs
        .iter()
        .all(|run| run.windows(2).all(|pair| pair[0].0 < pair[1].0))
    {
        return Vec::new();
    }
    // Each glyph with its run's direction, where a run of more than one glyph shows it.
    let glyphs: Vec<(usize, Pixels, Option<bool>)> = runs
        .iter()
        .flat_map(|run| {
            let rtl = (run.len() > 1).then(|| run.last().is_some_and(|last| last.0 < run[0].0));
            run.iter().map(move |&(index, x)| (index, x, rtl))
        })
        .collect();
    let mut visual: Vec<usize> = (0..glyphs.len()).collect();
    visual.sort_by_key(|&at| glyphs[at].1);
    let mut advance = vec![Pixels::ZERO; glyphs.len()];
    for (at, &glyph) in visual.iter().enumerate() {
        let right = visual.get(at + 1).map_or(width, |&next| glyphs[next].1);
        advance[glyph] = (right - glyphs[glyph].1).max(Pixels::ZERO);
    }
    let mut logical: Vec<usize> = (0..glyphs.len()).collect();
    logical.sort_by_key(|&at| glyphs[at].0);
    logical
        .iter()
        .enumerate()
        .map(|(at, &glyph)| {
            let (index, left, run_rtl) = glyphs[glyph];
            let right = left + advance[glyph];
            let rtl = run_rtl.unwrap_or_else(|| {
                match (
                    logical.get(at + 1),
                    at.checked_sub(1).and_then(|at| logical.get(at)),
                ) {
                    (Some(&next), _) => glyphs[next].1 < left,
                    (None, Some(&previous)) => glyphs[previous].1 > left,
                    (None, None) => false,
                }
            });
            match rtl {
                true => GlyphEdges {
                    index,
                    before: right,
                    after: left,
                },
                false => GlyphEdges {
                    index,
                    before: left,
                    after: right,
                },
            }
        })
        .collect()
}

/// Last frame's layout: paragraphs, their places, total height.
struct TextLayout {
    lines: Vec<TextLine>,
    height: Pixels,
    line_height: Pixels,
}

impl TextLayout {
    fn new(lines: Vec<WrappedLine>, line_height: Pixels, text: &str) -> Self {
        let mut built: Vec<TextLine> = Vec::with_capacity(lines.len());
        let mut top = Pixels::ZERO;
        let mut start = 0;
        for shaped in lines {
            let length = shaped.len();
            let height = line_height * shaped.row_count() as f32;
            let paragraph = text.get(start..start + length).unwrap_or_default();
            let mut bounds: Vec<usize> = paragraph
                .grapheme_indices(true)
                .map(|(index, _)| index)
                .collect();
            bounds.push(length);
            let edges = match shaped.row_count() {
                1 => {
                    let runs: Vec<Vec<(usize, Pixels)>> = shaped
                        .runs()
                        .iter()
                        .map(|run| {
                            run.glyphs
                                .iter()
                                .map(|glyph| (glyph.index, glyph.position.x))
                                .collect()
                        })
                        .collect();
                    let slices: Vec<&[(usize, Pixels)]> =
                        runs.iter().map(|run| run.as_slice()).collect();
                    bidirectional_edges(&slices, shaped.width())
                }
                _ => Vec::new(),
            };
            built.push(TextLine {
                shaped,
                start,
                top,
                bounds,
                edges,
            });
            start += length + 1;
            top += height;
        }
        Self {
            height: top,
            lines: built,
            line_height,
        }
    }

    /// Every caret stop in the layout, in visual order: each grapheme boundary at each of
    /// its sides. The two sides of a boundary between runs of opposite directions are
    /// different places, so both are stops; where they coincide only the downstream one
    /// is kept. Arrow keys walk these stops, and selection boxes cover the stretches
    /// between consecutive ones, so mixed-direction text keeps its visual order.
    fn stops(&self) -> CaretStops {
        let mut stops = Vec::new();
        for line in &self.lines {
            let mut bounds = line.bounds.clone();
            for run in line.shaped.runs() {
                for glyph in &run.glyphs {
                    bounds.push(glyph.index);
                }
            }
            bounds.sort_unstable();
            bounds.dedup();
            for bound in bounds {
                for downstream in [true, false] {
                    if let Some(at) = self.point(line.start + bound, downstream) {
                        stops.push((line.start + bound, downstream, at));
                    }
                }
            }
        }
        stops.sort_by(|a, b| {
            a.2.y
                .cmp(&b.2.y)
                .then(a.2.x.cmp(&b.2.x))
                .then(a.0.cmp(&b.0))
        });
        let mut kept: CaretStops = Vec::with_capacity(stops.len());
        for stop in stops {
            match kept.last() {
                Some(last) if last.0 == stop.0 && last.2 == stop.2 => {}
                _ => kept.push(stop),
            }
        }
        kept
    }

    fn line_at(&self, offset: usize) -> Option<usize> {
        (!self.lines.is_empty()).then(|| {
            self.lines
                .partition_point(|line| line.start <= offset)
                .saturating_sub(1)
        })
    }

    /// Position of `offset` from the text's top left. At a row boundary,
    /// `downstream` picks the next row's start over the previous row's end. Placed
    /// the way the line is painted, so right-to-left text lands where it is drawn.
    fn point(&self, offset: usize, downstream: bool) -> Option<Point<Pixels>> {
        let index = self.line_at(offset)?;
        let line = &self.lines[index];
        let local = offset.saturating_sub(line.start).min(line.shaped.len());
        if let Some(at) = line.edge_point(local, downstream) {
            return Some(at);
        }
        let affinity = match downstream {
            true => WrapAffinity::Downstream,
            false => WrapAffinity::Upstream,
        };
        let at = line
            .shaped
            .placed(self.line_height, TextAlign::Left, line.shaped.width())
            .position_for_index(local, affinity)?;
        Some(point(at.x, line.top + at.y))
    }

    /// Offset nearest `position`, plus whether it belongs to the clicked row
    /// (at a row's end it belongs upstream, elsewhere downstream).
    fn index_at(&self, position: Point<Pixels>) -> (usize, bool) {
        if self.lines.is_empty() {
            return (0, true);
        }
        let y = position
            .y
            .clamp(Pixels::ZERO, (self.height - px(1.)).max(Pixels::ZERO));
        let index = self
            .lines
            .partition_point(|line| line.top <= y)
            .saturating_sub(1);
        let line = &self.lines[index];
        let bottom = self.line_height * line.shaped.row_count() as f32;
        let local = (y - line.top).clamp(Pixels::ZERO, (bottom - px(1.)).max(Pixels::ZERO));
        let row = ((local / self.line_height) as usize).min(line.shaped.row_count() - 1);
        let at = line
            .shaped
            .placed(self.line_height, TextAlign::Left, line.shaped.width())
            .closest_index_for_position(point(position.x, local))
            .unwrap_or_else(|index| index);
        // In a bidirectional paragraph the two sides of the clicked boundary sit at
        // opposite ends of the run between them, so the side nearer the press wins.
        let downstream = match (line.edge_point(at, true), line.edge_point(at, false)) {
            (Some(after), Some(before)) => {
                (position.x - after.x).abs() <= (position.x - before.x).abs()
            }
            _ => at != row_range(&line.shaped, row).end,
        };
        (at + line.start, downstream)
    }
}

fn line_start(text: &str, cursor: usize) -> usize {
    text[..cursor.min(text.len())]
        .rfind('\n')
        .map_or(0, |index| index + 1)
}

/// The end of the line `cursor` is on, before its line break. A CRLF break ends the line
/// before its `\r`, so typing there stays inside the line rather than between the two.
fn line_end(text: &str, cursor: usize) -> usize {
    let cursor = cursor.min(text.len());
    match text[cursor..].find('\n') {
        Some(index) => {
            let end = cursor + index;
            match text[..end].ends_with('\r') {
                true => end - 1,
                false => end,
            }
        }
        None => text.len(),
    }
}

/// The byte range wrapped row `row` of `line` holds, between its wrap boundaries.
fn row_range(line: &WrappedLine, row: usize) -> Range<usize> {
    let edge = |at: usize| {
        let boundary = &line.wrap_boundaries()[at];
        line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index
    };
    let start = match row {
        0 => 0,
        _ => edge(row - 1),
    };
    let end = match line.wrap_boundaries().get(row) {
        Some(_) => edge(row),
        None => line.len(),
    };
    start..end
}

/// One-line scroll offset for the glide, negative once scrolled left as GPUI keeps it.
#[derive(Clone, Default)]
struct Horizontal {
    offset: Rc<Cell<Pixels>>,
    max: Rc<Cell<Pixels>>,
}

impl ScrollPosition for Horizontal {
    const EXACT: bool = true;

    fn offset(&self) -> Point<Pixels> {
        point(self.offset.get(), Pixels::ZERO)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.offset.set(offset.x);
    }

    fn max_offset(&self) -> Point<Pixels> {
        point(self.max.get(), Pixels::ZERO)
    }
}

fn previous_boundary(text: &str, offset: usize) -> usize {
    boundary(text, offset, false)
}

fn next_boundary(text: &str, offset: usize) -> usize {
    boundary(text, offset, true)
}

/// The grapheme boundary after (`forward`) or before `offset`, or the nearer end of `text`.
fn boundary(text: &str, offset: usize, forward: bool) -> usize {
    let offset = clamp_offset(text, offset);
    match forward {
        true => text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .find(|&index| index > offset)
            .unwrap_or(text.len()),
        false => text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .rev()
            .find(|&index| index < offset)
            .unwrap_or(0),
    }
}

fn previous_word(text: &str, offset: usize) -> usize {
    let head = text[..clamp_offset(text, offset)].trim_end();
    head.char_indices()
        .rev()
        .find(|(_, character)| character.is_whitespace())
        .map(|(index, character)| index + character.len_utf8())
        .unwrap_or(0)
}

fn next_word(text: &str, offset: usize) -> usize {
    let offset = clamp_offset(text, offset);
    let tail = &text[offset..];
    let skipped = tail.len() - tail.trim_start().len();
    let word = &tail[skipped..];
    let end = word
        .char_indices()
        .find(|(_, character)| character.is_whitespace())
        .map(|(index, _)| index)
        .unwrap_or(word.len());
    offset + skipped + end
}

/// Whether a word ends at `offset`: a letter before it, whitespace or the end after it.
fn word_ends_at(text: &str, offset: usize) -> bool {
    let offset = clamp_offset(text, offset);
    offset > 0
        && text[..offset]
            .chars()
            .next_back()
            .is_some_and(|character| !character.is_whitespace())
        && text[offset..]
            .chars()
            .next()
            .is_none_or(|character| character.is_whitespace())
}

/// Whether a word starts at `offset`: whitespace or the start before it, a letter after it.
fn word_starts_at(text: &str, offset: usize) -> bool {
    let offset = clamp_offset(text, offset);
    offset < text.len()
        && text[offset..]
            .chars()
            .next()
            .is_some_and(|character| !character.is_whitespace())
        && text[..offset]
            .chars()
            .next_back()
            .is_none_or(|character| character.is_whitespace())
}

fn word_at(text: &str, offset: usize) -> Range<usize> {
    let offset = clamp_offset(text, offset);
    let after = text[offset..].chars().next();
    let before = text[..offset].chars().next_back();
    let Some(anchor) = after
        .filter(|character| !character.is_whitespace())
        .or(before)
        .or(after)
    else {
        return offset..offset;
    };

    let space = anchor.is_whitespace();
    let start = text[..offset]
        .char_indices()
        .rev()
        .find(|(_, character)| character.is_whitespace() != space)
        .map(|(index, character)| index + character.len_utf8())
        .unwrap_or(0);
    let end = text[offset..]
        .char_indices()
        .find(|(_, character)| character.is_whitespace() != space)
        .map(|(index, _)| offset + index)
        .unwrap_or(text.len());
    start..end
}

fn offset_from_utf16(text: &str, offset: usize) -> usize {
    let mut utf8 = 0;
    let mut utf16 = 0;
    for character in text.chars() {
        if utf16 >= offset {
            break;
        }
        utf16 += character.len_utf16();
        utf8 += character.len_utf8();
    }
    utf8
}

fn offset_to_utf16(text: &str, offset: usize) -> usize {
    let mut utf16 = 0;
    let mut utf8 = 0;
    for character in text.chars() {
        if utf8 >= offset {
            break;
        }
        utf8 += character.len_utf8();
        utf16 += character.len_utf16();
    }
    utf16
}

pub struct Input {
    focus_handle: FocusHandle,
    hint: SharedString,
    /// The Fluent key of what a screen reader calls the field, when that differs from its hint.
    name: Option<SharedString>,
    icon: Option<SharedString>,
    compact: bool,
    /// Whether a compact field stands as tall as a regular button, see [`Self::beside_buttons`].
    beside_buttons: bool,
    tucked: bool,
    blurred: bool,
    /// Whether the field draws no fill or border of its own, for one that is the whole surface
    /// it sits on.
    /// How far the field has turned into glass, see [`Self::set_raised`].
    raised: f32,
    bare: bool,
    clearable: bool,
    masked: bool,
    /// Whether the text keeps to the field's end rather than its start, as a column of numbers.
    end: bool,
    /// Whether the field holds something that was turned down, which its border shows in the
    /// danger colour until it is cleared.
    invalid: bool,
    /// The Fluent key of the muted unit drawn after the text inside the field.
    suffix: Option<SharedString>,
    /// Text drawn muted at the field's end, after the text, that changes on its own.
    trailing: Option<SharedString>,
    /// The keystroke that focuses the field, drawn as keys at its end while it is empty.
    shortcut: Option<SharedString>,
    content: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    multiline: bool,
    fills: bool,
    last_layout: Option<TextLayout>,
    last_bounds: Option<Bounds<Pixels>>,
    /// The view last drawn — a single-line field's visible room and text overflow, a
    /// multiline field's caret row and viewport height — so a resize or reflow that leaves
    /// the caret still can still bring it into view.
    last_view: Option<(Pixels, Pixels)>,
    content_height: Pixels,
    /// Caret last drawn, `None` after an edit at a still caret.
    caret: Option<usize>,
    /// Boundary caret draws at the next row's start (true) or the previous row's end (false).
    caret_downstream: bool,
    /// Desired x for vertical moves, kept across short rows and cleared by other motions.
    goal_x: Option<Pixels>,
    hscroll: Horizontal,
    glide: Glide,
    selecting: bool,
    selected_word: Option<Range<usize>>,
    context_menu: Option<Point<Pixels>>,
    /// A press landed outside the field while its context menu was open, during this frame. If
    /// the menu closes on that press without an item picked, the press dismissed it and the field
    /// lets go of the focus.
    pressed_out: bool,
    /// When the focus ring last came or went, so the render can fade it between the two.
    ring: crate::motion::Movement,
    /// Whether the field is turned down and ignores editing until it is let back up.
    disabled: bool,
}

/// Assigns `value` to `slot` and redraws the field, unless the slot already holds it.
fn assign<T: PartialEq>(slot: &mut T, value: T, cx: &mut Context<Input>) {
    if *slot != value {
        *slot = value;
        cx.notify();
    }
}

impl Input {
    pub fn new(hint: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            hint: hint.into(),
            name: None,
            icon: None,
            compact: false,
            beside_buttons: false,
            tucked: false,
            blurred: false,
            raised: 0.,
            bare: false,
            clearable: false,
            masked: false,
            end: false,
            invalid: false,
            suffix: None,
            trailing: None,
            shortcut: None,
            content: SharedString::default(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            multiline: false,
            fills: false,
            last_layout: None,
            last_bounds: None,
            last_view: None,
            content_height: Pixels::ZERO,
            caret: None,
            caret_downstream: true,
            goal_x: None,
            hscroll: Horizontal::default(),
            glide: {
                let mut glide = Glide::default();
                glide.watch(cx.entity_id());
                glide
            },
            selecting: false,
            selected_word: None,
            context_menu: None,
            pressed_out: false,
            ring: crate::motion::Movement::new(false),
            disabled: false,
        }
    }

    pub fn icon(mut self, path: impl Into<SharedString>) -> Self {
        self.icon = Some(path.into());
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Makes the field compact but as tall as a regular button, for one that stands in a row of
    /// them.
    pub fn beside_buttons(mut self) -> Self {
        self.beside_buttons = true;
        self.compact()
    }

    /// Switches between the normal field height and the height of a compact control.
    pub fn set_compact(&mut self, compact: bool, cx: &mut Context<Self>) {
        assign(&mut self.compact, compact, cx);
    }

    pub fn tucked(mut self) -> Self {
        self.tucked = true;
        self
    }

    /// Marks a field that floats over content, the settings header say. It always casts a
    /// soft shadow, and draws as frosted glass rather than the flat secondary fill while
    /// `blurring` is on. The flag is usually set once at construction, so the field asks
    /// `blurring` itself at render.
    pub fn blurred(mut self) -> Self {
        self.blurred = true;
        self
    }

    /// Turns a field that lies flat on a page into glass by `raised`, from 0 to 1, as content
    /// comes to pass under it. It keeps its own fill all the while, so nothing jumps.
    pub fn set_raised(&mut self, raised: f32, cx: &mut Context<Self>) {
        assign(&mut self.raised, raised, cx);
    }

    /// Drops the field's fill and border and gives it a list row's height and a larger icon,
    /// for a field that fills the surface around it, such as the line atop the quick search.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    pub fn clearable(mut self) -> Self {
        self.clearable = true;
        self
    }

    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    /// Takes the parent-given height instead of a control height.
    pub fn fills(mut self) -> Self {
        self.fills = true;
        self
    }

    /// Names the field for screen readers with the Fluent message `key`, for a field whose hint is
    /// an example rather than what it asks for. The hint is then read as the placeholder.
    pub fn name(mut self, key: impl Into<SharedString>) -> Self {
        self.name = Some(key.into());
        self
    }

    /// Keeps the text against the field's end, so numbers in fields stacked or set side by side
    /// line up by their last digit. Text too long for the field starts at its start as usual.
    pub fn align_end(mut self) -> Self {
        self.end = true;
        self
    }

    /// Draws the Fluent message `key` muted after the text inside the field, as a unit.
    pub fn suffix(mut self, key: impl Into<SharedString>) -> Self {
        self.suffix = Some(key.into());
        self
    }

    /// Changes the Fluent key of the unit drawn after the text, redrawing only when it differs.
    pub fn set_suffix(&mut self, key: Option<SharedString>, cx: &mut Context<Self>) {
        assign(&mut self.suffix, key, cx);
    }

    /// Draws `text` muted at the field's end, after the text, in even digits: a value that
    /// changes on its own, such as the moment a comment lands at. It redraws only when it differs.
    pub fn set_trailing(&mut self, text: Option<SharedString>, cx: &mut Context<Self>) {
        assign(&mut self.trailing, text, cx);
    }

    /// Shows `keystroke`, the shortcut that focuses the field, as a row of keys at its end while
    /// the field is empty. It is spelled as key bindings are, such as `"secondary-f"`.
    pub fn shortcut(mut self, keystroke: impl Into<SharedString>) -> Self {
        self.shortcut = Some(keystroke.into());
        self
    }

    /// Changes the keystroke drawn at the field's end, for a shortcut the user rebinds. `None`
    /// draws none.
    pub fn set_shortcut(&mut self, keystroke: Option<SharedString>, cx: &mut Context<Self>) {
        assign(&mut self.shortcut, keystroke, cx);
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn set_hint(&mut self, hint: impl Into<SharedString>, cx: &mut Context<Self>) {
        assign(&mut self.hint, hint.into(), cx);
    }

    /// Marks the field as holding something that was turned down, or clears the mark.
    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        assign(&mut self.invalid, invalid, cx);
    }

    /// Draws the content as dots, or stops. Offsets stay content offsets either way, so the
    /// caret and the selection survive the flip.
    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        assign(&mut self.masked, masked, cx);
    }

    fn placeholder(&self) -> SharedString {
        match self.hint.is_empty() {
            true => SharedString::default(),
            false => i18n::lookup(&self.hint, None),
        }
    }

    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.content = text.into();
        self.caret_downstream = true;
        self.marked_range = None;
        self.caret = None;
        let caret = match self.multiline {
            true => 0,
            false => self.content.len(),
        };
        self.move_to(caret, cx);
    }

    /// Turns the field down or lets it back up. While it is down it takes no focus, edits
    /// or presses, and draws dimmed.
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        assign(&mut self.disabled, disabled, cx);
    }

    pub fn disabled(&self) -> bool {
        self.disabled
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        if !self.disabled {
            window.focus(&self.focus_handle, cx);
        }
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_text("", cx);
        self.focus(window, cx);
    }

    fn cursor(&self) -> usize {
        match self.selection_reversed {
            true => self.selected_range.start,
            false => self.selected_range.end,
        }
    }

    fn step(&mut self, motion: Motion, backward: bool, cx: &mut Context<Self>) {
        let offset = match (self.selected_range.is_empty(), backward) {
            (true, _) => motion(&self.content, self.cursor()),
            (false, true) => self.selected_range.start,
            (false, false) => self.selected_range.end,
        };
        self.move_to(offset, cx);
        self.caret_downstream = !backward;
    }

    fn extend(&mut self, motion: Motion, cx: &mut Context<Self>) {
        self.select_to(motion(&self.content, self.cursor()), cx);
    }

    fn erase(&mut self, motion: Motion, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.extend(motion, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    /// `offset` in the text the layout holds — the masked display text while masked.
    fn display_offset(&self, offset: usize) -> usize {
        match self.masked && !self.content.is_empty() {
            true => mask_map(&self.content)[offset.min(self.content.len())],
            false => offset,
        }
    }

    /// A display offset back in the content, for a masked field.
    fn content_offset(&self, display: usize) -> usize {
        match self.masked && !self.content.is_empty() {
            true => content_at(&self.content, display),
            false => clamp_offset(&self.content, display),
        }
    }

    /// The layout's caret stops and which of them the caret is on, by its display offset
    /// and the place it is drawn at.
    fn stop_index(&self, layout: &TextLayout) -> Option<(CaretStops, usize)> {
        let cursor = self.display_offset(self.cursor());
        let at = layout.point(cursor, self.caret_downstream)?;
        let stops = layout.stops();
        let index = stops
            .iter()
            .position(|(offset, _, point)| *offset == cursor && *point == at)?;
        Some((stops, index))
    }

    /// The caret stop one step visually right (`right`) or left of the caret, as a content
    /// offset and its side. `None` inside means the caret is already at that edge. With
    /// `skip_same_point` stops sharing the caret's place are passed over, so a plain arrow
    /// step always moves the caret visibly; extending a selection still lands on each.
    fn neighbour_stop(
        &self,
        layout: &TextLayout,
        right: bool,
        skip_same_point: bool,
    ) -> Option<Option<(usize, bool)>> {
        let (stops, index) = self.stop_index(layout)?;
        let here = stops[index].2;
        let found = match right {
            true => stops
                .iter()
                .skip(index + 1)
                .find(|(_, _, at)| !skip_same_point || *at != here),
            false => stops
                .iter()
                .take(index)
                .rev()
                .find(|(_, _, at)| !skip_same_point || *at != here),
        };
        Some(found.map(|(offset, downstream, _)| (self.content_offset(*offset), *downstream)))
    }

    /// Moves the caret one stop visually right (`right`) or left, across runs of either
    /// direction, so the caret always goes where the arrow points. With a selection it
    /// collapses to the selection end on that side.
    fn visual_move(&mut self, right: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.last_layout.as_ref() else {
            return;
        };
        if !self.selected_range.is_empty() {
            let starts = layout.point(self.display_offset(self.selected_range.start), false);
            let ends = layout.point(self.display_offset(self.selected_range.end), true);
            let (Some(starts), Some(ends)) = (starts, ends) else {
                return;
            };
            // The selection's visual ends, whichever logical end each is.
            let (lo, hi) = match (starts.y, starts.x) <= (ends.y, ends.x) {
                true => (
                    (self.selected_range.start, false),
                    (self.selected_range.end, true),
                ),
                false => (
                    (self.selected_range.end, true),
                    (self.selected_range.start, false),
                ),
            };
            let (offset, downstream) = match right {
                true => hi,
                false => lo,
            };
            self.move_to(offset, cx);
            self.caret_downstream = downstream;
            return;
        }
        match self.neighbour_stop(layout, right, true) {
            Some(Some((offset, downstream))) => {
                self.move_to(offset, cx);
                self.caret_downstream = downstream;
            }
            Some(None) => window.play_system_bell(),
            None => {}
        }
    }

    /// Extends the selection one stop visually right or left.
    fn visual_select(&mut self, right: bool, cx: &mut Context<Self>) {
        let Some(layout) = self.last_layout.as_ref() else {
            return;
        };
        let Some(neighbour) = self.neighbour_stop(layout, right, false) else {
            return;
        };
        let (offset, downstream) =
            neighbour.unwrap_or_else(|| (self.cursor(), self.caret_downstream));
        self.select_to(offset, cx);
        self.caret_downstream = downstream;
    }

    /// Steps by word in the pressed direction: to the next stop that ends a word visually
    /// right, or starts one visually left. Landing on stops in visual order keeps the step
    /// moving that way even at a bidirectional edge, where the logically neighbouring word
    /// boundary can sit back across the run just travelled.
    fn visual_word(&mut self, right: bool, select: bool, cx: &mut Context<Self>) {
        let Some(layout) = self.last_layout.as_ref() else {
            return;
        };
        let Some((stops, index)) = self.stop_index(layout) else {
            return;
        };
        let found =
            match right {
                true => stops.iter().skip(index + 1).find(|(offset, _, _)| {
                    word_ends_at(&self.content, self.content_offset(*offset))
                }),
                false => stops.iter().take(index).rev().find(|(offset, _, _)| {
                    word_starts_at(&self.content, self.content_offset(*offset))
                }),
            };
        match found {
            Some((offset, downstream, _)) => {
                let offset = self.content_offset(*offset);
                match select {
                    true => self.select_to(offset, cx),
                    false => self.move_to(offset, cx),
                }
                self.caret_downstream = *downstream;
            }
            None => {
                // No word boundary that way (whitespace only, or already at the end): step
                // by word in the logical direction the press is at the caret.
                let backward = match right {
                    true => self.line_rtl(),
                    false => !self.line_rtl(),
                };
                let motion: Motion = match backward {
                    true => previous_word,
                    false => next_word,
                };
                match select {
                    true => {
                        self.extend(motion, cx);
                        self.caret_downstream = !backward;
                    }
                    false => self.step(motion, backward, cx),
                }
            }
        }
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        self.visual_move(false, window, cx);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        self.visual_move(true, window, cx);
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.visual_word(false, false, cx);
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.visual_word(true, false, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.visual_select(false, cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.visual_select(true, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.visual_word(false, true, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.visual_word(true, true, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx);
    }

    /// The logical start and end of the line the caret is on.
    fn line_bounds(&self) -> (usize, usize) {
        match self.multiline {
            true => (
                line_start(&self.content, self.cursor()),
                line_end(&self.content, self.cursor()),
            ),
            false => (0, self.content.len()),
        }
    }

    /// Whether the caret's line reads right to left, by its first strong character, so
    /// Home goes to its visual start (the logical end) there.
    fn line_rtl(&self) -> bool {
        let (start, end) = self.line_bounds();
        unicode_bidi::get_base_direction(&self.content[start..end]) == unicode_bidi::Direction::Rtl
    }

    fn line_bound(&self, start: bool) -> usize {
        let (lo, hi) = self.line_bounds();
        match (start, self.line_rtl()) {
            (true, false) | (false, true) => lo,
            (true, true) | (false, false) => hi,
        }
    }

    /// Goes to the start (`start`) or end of the caret's line, extending the selection if
    /// `select`. The side the caret draws on follows the line's direction, so it lands at
    /// the visual edge it travelled to.
    fn go_to_bound(&mut self, start: bool, select: bool, cx: &mut Context<Self>) {
        let rtl = self.line_rtl();
        let offset = self.line_bound(start);
        match select {
            true => self.select_to(offset, cx),
            false => self.move_to(offset, cx),
        }
        self.caret_downstream = start ^ rtl;
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to_bound(true, false, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to_bound(false, false, cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to_bound(true, true, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.go_to_bound(false, true, cx);
    }

    fn space(&mut self, _: &Space, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, " ", window, cx);
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, "\n", window, cx);
        cx.stop_propagation();
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.move_row(-1, false, cx);
        cx.stop_propagation();
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.move_row(1, false, cx);
        cx.stop_propagation();
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_row(-1, true, cx);
        cx.stop_propagation();
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_row(1, true, cx);
        cx.stop_propagation();
    }

    /// Move one wrapped row, keeping x. Extends the selection if `select`.
    fn move_row(&mut self, step: isize, select: bool, cx: &mut Context<Self>) {
        let Some(layout) = self.last_layout.as_ref() else {
            return;
        };
        let display = self.display_offset(self.cursor());
        let Some(at) = layout.point(display, self.caret_downstream) else {
            return;
        };
        let Some(line_ix) = layout.line_at(display) else {
            return;
        };
        let goal_x = self.goal_x.unwrap_or(at.x);
        let above: usize = layout.lines[..line_ix]
            .iter()
            .map(|line| line.shaped.row_count())
            .sum();
        let here = ((at.y - layout.lines[line_ix].top) / layout.line_height) as usize;
        let rows: usize = layout
            .lines
            .iter()
            .map(|line| line.shaped.row_count())
            .sum();
        if rows == 0 {
            return;
        }
        let target = (above + here).saturating_add_signed(step).min(rows - 1);
        let mut remaining = target;
        let mut offset = 0;
        let mut caret_downstream = true;
        for line in &layout.lines {
            if remaining < line.shaped.row_count() {
                let row = row_range(&line.shaped, remaining);
                let y = layout.line_height * remaining as f32 + layout.line_height / 2.;
                let index = line
                    .shaped
                    .placed(layout.line_height, TextAlign::Left, line.shaped.width())
                    .closest_index_for_position(point(goal_x, y))
                    .unwrap_or_else(|index| index)
                    .clamp(row.start, row.end);
                caret_downstream = index < row.end || remaining == line.shaped.row_count() - 1;
                offset = line.start + index;
                break;
            }
            remaining -= line.shaped.row_count();
        }
        let offset = self.content_offset(offset);
        match select {
            true => self.select_to(offset, cx),
            false => self.move_to(offset, cx),
        }
        self.caret_downstream = caret_downstream;
        self.goal_x = Some(goal_x);
    }

    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if crate::MiddleScroll::is_active(cx) {
            self.glide.stop(&self.hscroll);
            cx.stop_propagation();
            return;
        }
        if self.multiline {
            return;
        }
        let delta = event
            .delta
            .pixel_delta(window.line_height(), window.viewport_size());
        let step = match delta.x != Pixels::ZERO {
            true => delta.x,
            false if event.modifiers.shift => delta.y,
            false => Pixels::ZERO,
        };
        let target = self.glide.goal(&self.hscroll).x;
        let goal = (target + step).clamp(-self.hscroll.max.get(), Pixels::ZERO);
        if step == Pixels::ZERO || goal == target {
            return;
        }
        self.glide.sync(&self.hscroll);
        let offset = self.hscroll.offset();
        self.hscroll.set_offset(point(
            (offset.x + step).clamp(-self.hscroll.max.get(), Pixels::ZERO),
            Pixels::ZERO,
        ));
        self.glide.nudge(&self.hscroll, window);
        cx.stop_propagation();
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = previous_boundary(&self.content, self.cursor());
            if prev == self.cursor() {
                window.play_system_bell();
                return;
            }
        }
        self.erase(previous_boundary, window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = next_boundary(&self.content, self.cursor());
            if next == self.cursor() {
                window.play_system_bell();
                return;
            }
        }
        self.erase(next_boundary, window, cx);
    }

    fn backspace_word(&mut self, _: &BackspaceWord, window: &mut Window, cx: &mut Context<Self>) {
        self.erase(previous_word, window, cx);
    }

    fn delete_word(&mut self, _: &DeleteWord, window: &mut Window, cx: &mut Context<Self>) {
        self.erase(next_word, window, cx);
    }

    /// Erases from the caret back to the start of the field (`cmd-backspace` on macOS).
    fn backspace_to_start(
        &mut self,
        _: &BackspaceToStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.erase(|_, _| 0, window, cx);
    }

    /// Erases from the caret to the end of the field (`cmd-delete` and `ctrl-k` on macOS).
    fn delete_to_end(&mut self, _: &DeleteToEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.erase(|text, _| text.len(), window, cx);
    }

    /// The selected text, or `None` when there is none. A masked field never gives its
    /// text away, so neither copying nor cutting takes anything from it.
    fn selected_text(&self) -> Option<String> {
        let range = clamp_range(&self.content, &self.selected_range);
        match (self.masked, range.is_empty()) {
            (false, false) => Some(self.content[range].to_owned()),
            _ => None,
        }
    }

    /// Copies the selected text and says whether it did.
    fn write_selection(&self, cx: &mut Context<Self>) -> bool {
        match self.selected_text() {
            Some(text) => {
                crate::ClipboardCopy::write(text, cx);
                true
            }
            None => false,
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.write_selection(cx);
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.write_selection(cx) {
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pasted) = cx
            .read_clipboard(gpui::ClipboardKind::Standard)
            .and_then(|item| item.text())
        else {
            return;
        };
        self.insert_pasted(&pasted, window, cx);
    }

    /// Inserts the primary selection where a middle click landed, as X11 and Wayland apps do.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn paste_primary(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pasted) = cx
            .read_clipboard(gpui::ClipboardKind::Primary)
            .and_then(|item| item.text())
        else {
            return;
        };
        self.selected_word = None;
        let (offset, _) = self.offset_for(position);
        self.move_to(offset, cx);
        self.insert_pasted(&pasted, window, cx);
    }

    /// Paste over the selection: multiline keeps breaks, one-line flattens them.
    fn insert_pasted(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = match self.multiline {
            true => text.replace("\r\n", "\n").replace('\r', "\n"),
            false => single_line(text),
        };
        self.replace_text_in_range(None, &text, window, cx);
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        #[cfg(target_os = "macos")]
        window.show_character_palette();
        #[cfg(not(target_os = "macos"))]
        let _ = window;
    }

    fn select_word(&mut self, offset: usize, cx: &mut Context<Self>) {
        let word = word_at(&self.content, offset);
        self.selected_word = Some(word.clone());
        self.move_to(word.start, cx);
        self.select_to(word.end, cx);
    }

    fn select_words(&mut self, anchor: Range<usize>, offset: usize, cx: &mut Context<Self>) {
        let hovered = word_at(&self.content, offset);
        self.selected_range = hovered.start.min(anchor.start)..hovered.end.max(anchor.end);
        self.selection_reversed = offset < anchor.start;
        self.goal_x = None;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        self.publish_selection(cx);
        cx.notify();
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.pressed_out = false;
        self.focus(window, cx);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if event.button == MouseButton::Middle {
            self.context_menu = None;
            self.paste_primary(event.position, window, cx);
            return;
        }
        if event.button == MouseButton::Right {
            self.context_menu = Some(event.position);
            window.prevent_default();
            cx.notify();
            return;
        }
        self.context_menu = None;
        self.selecting = true;
        let (offset, downstream) = self.offset_for(event.position);
        match (event.click_count, event.modifiers.shift) {
            (0 | 1, true) => {
                self.selected_word = None;
                self.select_to(offset, cx);
                self.caret_downstream = downstream;
            }
            (0 | 1, false) => {
                self.selected_word = None;
                self.move_to(offset, cx);
                self.caret_downstream = downstream;
            }
            (2, _) => self.select_word(offset, cx),
            _ => {
                self.selected_word = None;
                self.select_all(&SelectAll, window, cx);
            }
        }
    }

    /// Lets go of the focus when a press lands outside the field, so a click on the page around
    /// it stops the typing. The decision waits until the press has been dispatched, so whatever
    /// focusable thing it hit keeps the focus and a panel hanging off the field can hold it with
    /// `keep_focus`. With the context menu open the press may pick one of its items, so the
    /// decision waits for `context_menu_closed`. A press the menu takes without closing, as on
    /// its padding, is forgotten by the next frame, so a later Escape keeps the focus.
    fn on_mouse_down_out(
        &mut self,
        _: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.context_menu.is_some() {
            self.pressed_out = true;
            cx.on_next_frame(window, |this, _, _| this.pressed_out = false);
            return;
        }
        if !self.focus_handle.is_focused(window) {
            return;
        }
        let field = cx.entity().downgrade();
        let focus = self.focus_handle.clone();
        window.defer(cx, move |window, cx| {
            let kept = cx.try_global::<Kept>().is_some_and(|kept| kept.0);
            if kept || !focus.is_focused(window) {
                return;
            }
            FocusFallback::release(window, cx);
            field
                .update(cx, |this, cx| {
                    this.selecting = false;
                    cx.notify();
                })
                .ok();
        });
    }

    /// Closes the context menu. A pick clears the menu before this runs, so a menu still open
    /// here was dismissed, and one dismissed by a press outside takes the focus with it. Escape
    /// leaves the focus in the field.
    fn context_menu_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dismissed = self.context_menu.take().is_some();
        let pressed_out = std::mem::take(&mut self.pressed_out);
        if dismissed && pressed_out && self.focus_handle.is_focused(window) {
            self.selecting = false;
            FocusFallback::release(window, cx);
        }
        cx.notify();
    }

    /// Extends a drag selection to the text under `position`, which may lie outside the field.
    /// Past either edge it reaches into the text scrolled out of sight there, and the caret then
    /// scrolls that text into view, so every move beyond the edge reveals more of it.
    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        let (offset, downstream) = self.offset_for(position);
        match self.selected_word.clone() {
            Some(anchor) => self.select_words(anchor, offset, cx),
            None => self.select_to(offset, cx),
        }
        self.caret_downstream = downstream;
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
        self.selected_word = None;
    }

    /// Offset nearest `position`, plus its clicked-row affinity. Left of the line is its
    /// visual start (the logical end in RTL).
    fn offset_for(&self, position: Point<Pixels>) -> (usize, bool) {
        let Some((bounds, layout)) = self.last_bounds.as_ref().zip(self.last_layout.as_ref())
        else {
            return (0, true);
        };
        let (offset, downstream) =
            layout.index_at(point(position.x - bounds.left(), position.y - bounds.top()));
        (self.content_offset(offset), downstream)
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = clamp_offset(&self.content, offset);
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.goal_x = None;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.goal_x = None;
        let offset = clamp_offset(&self.content, offset);
        match self.selection_reversed {
            true => self.selected_range.start = offset,
            false => self.selected_range.end = offset,
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        self.publish_selection(cx);
        cx.notify();
    }

    /// Offers the selected text as the primary selection, so a middle click pastes it in other
    /// apps. A masked field never offers its text.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn publish_selection(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_clipboard(
                gpui::ClipboardKind::Primary,
                gpui::ClipboardItem::new_string(text),
            );
        }
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let range = clamp_range(&self.content, range);
        offset_to_utf16(&self.content, range.start)..offset_to_utf16(&self.content, range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let start = offset_from_utf16(&self.content, range.start);
        start..offset_from_utf16(&self.content, range.end).max(start)
    }

    fn edited_range(&self, range_utf16: Option<&Range<usize>>) -> Range<usize> {
        let range = range_utf16
            .map(|range| self.range_from_utf16(range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        clamp_range(&self.content, &range)
    }

    fn splice(&mut self, range: &Range<usize>, text: &str) {
        self.content =
            (self.content[..range.start].to_owned() + text + &self.content[range.end..]).into();
    }

    /// Splices `text` over the edited range for both replacements the input method asks
    /// for: plain, leaving the caret after it, or composing, where the inserted text is
    /// marked and `selected` (in the inserted text's UTF-16) is the selection inside it.
    fn replace_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        mark: bool,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let range = self.edited_range(range_utf16.as_ref());
        self.splice(&range, text);

        let caret = range.start + text.len();
        self.marked_range = match mark {
            true => (!text.is_empty()).then_some(range.start..caret),
            false => None,
        };
        let selected = match (mark, selected) {
            (true, Some(utf16)) => {
                range.start + offset_from_utf16(text, utf16.start)
                    ..range.start + offset_from_utf16(text, utf16.end)
            }
            _ => caret..caret,
        };
        self.selected_range = clamp_range(&self.content, &selected);
        self.selection_reversed = false;
        self.caret_downstream = true;
        self.goal_x = None;
        self.caret = None;
        cx.notify();
    }
}

impl Focusable for Input {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for Input {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = clamp_range(&self.content, &self.range_from_utf16(&range_utf16));
        actual.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_range(range_utf16, text, None, false, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_range(range_utf16, text, selected, true, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // an empty field has no line of its own, and an input method opening its window there
        // needs the caret all the same
        let Some(layout) = &self.last_layout else {
            let caret = self.last_bounds.unwrap_or(bounds).left();
            return Some(Bounds::from_corners(
                point(caret, bounds.top()),
                point(caret, bounds.bottom()),
            ));
        };
        let bounds = self.last_bounds?;
        let range = clamp_range(&self.content, &self.range_from_utf16(&range_utf16));
        let at = layout.point(self.display_offset(range.start), self.caret_downstream)?;
        Some(Bounds::new(
            bounds.origin + at,
            size(CARET, layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.last_bounds?;
        let layout = self.last_layout.as_ref()?;
        let (index, _) =
            layout.index_at(point(position.x - bounds.left(), position.y - bounds.top()));
        Some(offset_to_utf16(&self.content, self.content_offset(index)))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, GlobalContext as _, TestAppContext};

    use super::*;

    const MULTI: &str = "héllo wörld";

    #[test]
    fn flattens_every_line_break() {
        assert_eq!(single_line("a\r\nb\rc\nd"), "a b c d");
        assert_eq!(single_line("a\r\n\r\nb"), "a  b");
        assert_eq!(
            single_line("a\u{2028}b\u{85}c\u{b}d\u{c}e\u{2029}f"),
            "a b c d e f"
        );
    }

    #[test]
    fn clamps_past_the_end() {
        assert_eq!(clamp_offset("", 25), 0);
        assert_eq!(clamp_offset("abc", 25), 3);
        assert_eq!(clamp_offset("abc", 2), 2);
    }

    #[test]
    fn clamps_to_char_boundaries() {
        assert_eq!(clamp_offset(MULTI, 2), 1);
        assert_eq!(clamp_offset(MULTI, 3), 3);
        assert_eq!(clamp_offset("😀", 1), 0);
        assert_eq!(clamp_offset("😀", 3), 0);
        assert_eq!(clamp_offset("😀", 4), 4);
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)]
    fn clamps_ranges_in_order() {
        assert_eq!(clamp_range("abc", &(9..12)), 3..3);
        assert_eq!(clamp_range("abc", &(2..1)), 2..2);
        assert_eq!(clamp_range(MULTI, &(2..7)), 1..7);
        assert_eq!(clamp_range("", &(4..25)), 0..0);
    }

    #[test]
    fn walks_char_boundaries() {
        assert_eq!(previous_boundary("", 25), 0);
        assert_eq!(next_boundary("", 25), 0);
        assert_eq!(previous_boundary(MULTI, 3), 1);
        assert_eq!(next_boundary(MULTI, 1), 3);
        assert_eq!(next_boundary("abc", 99), 3);
        assert_eq!(previous_boundary("abc", 99), 2);
    }

    #[test]
    fn walks_words_backwards() {
        assert_eq!(previous_word("", 25), 0);
        assert_eq!(previous_word("hello world", 11), 6);
        assert_eq!(previous_word("hello world", 6), 0);
        assert_eq!(previous_word("hello world   ", 14), 6);
        assert_eq!(previous_word("  ", 2), 0);
        assert_eq!(previous_word(MULTI, 13), 7);
    }

    #[test]
    fn walks_words_forwards() {
        assert_eq!(next_word("", 25), 0);
        assert_eq!(next_word("hello world", 0), 5);
        assert_eq!(next_word("hello world", 5), 11);
        assert_eq!(next_word("hello   world", 5), 13);
        assert_eq!(next_word("hello world", 99), 11);
        assert_eq!(next_word(MULTI, 0), 6);
    }

    #[test]
    fn converts_utf16_offsets() {
        assert_eq!(offset_from_utf16("😀a", 2), 4);
        assert_eq!(offset_from_utf16("😀a", 99), 5);
        assert_eq!(offset_to_utf16("😀a", 4), 2);
        assert_eq!(offset_to_utf16("😀a", 99), 3);
        assert_eq!(offset_from_utf16("", 25), 0);
        assert_eq!(offset_to_utf16("", 25), 0);
    }

    #[gpui::test]
    fn only_a_nonempty_standard_copy_notifies_the_app(cx: &mut TestAppContext) {
        #[derive(Default)]
        struct Copies(usize);
        impl Global for Copies {}

        cx.update(|cx| {
            cx.set_global(Copies::default());
            crate::ClipboardCopy::observe(
                |cx| cx.update_global::<Copies, _>(|copies, _| copies.0 += 1),
                cx,
            );
        });
        let input = cx.new(|cx| Input::new("hint", cx));
        input.update(cx, |input, cx| {
            input.set_text("hello", cx);
            input.selected_range = 0..0;
            assert!(!input.write_selection(cx));
            assert_eq!(cx.global::<Copies>().0, 0);

            input.selected_range = 0..5;
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            {
                input.publish_selection(cx);
                assert_eq!(cx.global::<Copies>().0, 0);
            }
            assert!(input.write_selection(cx));
            assert_eq!(cx.global::<Copies>().0, 1);
            assert_eq!(
                cx.read_clipboard(gpui::ClipboardKind::Standard)
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("hello"),
            );
        });
    }

    /// A dialog that edits a sign-in fills its masked field with the stored secret.
    #[gpui::test]
    fn a_masked_field_gives_nothing_to_the_clipboard(cx: &mut TestAppContext) {
        let input = cx.new(|cx| Input::new("hint", cx).masked());
        input.update(cx, |input, cx| {
            input.set_text("secret", cx);
            input.selected_range = 0..6;
            assert!(!input.write_selection(cx));
            assert!(cx.read_clipboard(gpui::ClipboardKind::Standard).is_none());
        });
    }

    /// Windows asks where the caret is as a composition opens, before any text is there, and
    /// puts the candidate window in a corner of the screen without an answer.
    #[gpui::test]
    fn an_empty_field_knows_where_its_caret_is(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::dark()));
        let (input, mut cx) = cx.add_window_view(|_, cx| Input::new("hint", cx));
        cx.run_until_parked();

        let painted = input.read_with(&cx, |input, _| input.last_bounds.unwrap());
        let mut caret = || {
            input.update_in(&mut cx, |input, window, cx| {
                input.bounds_for_range(0..0, painted, window, cx).unwrap()
            })
        };
        let empty = caret();
        assert_eq!(empty.origin, painted.origin);
        assert_eq!(empty.size.height, painted.size.height);

        input.update_in(&mut cx, |input, window, cx| {
            input.replace_and_mark_text_in_range(None, "ni", None, window, cx);
            assert_eq!(
                input.bounds_for_range(0..0, painted, window, cx),
                Some(empty)
            );
        });
    }

    #[test]
    fn masks_keep_line_breaks() {
        let (text, map) = masked_text("é\n😀");
        assert_eq!(&*text, "•\n•");
        assert_eq!(map, vec![0, 0, 3, 4, 4, 4, 4, 7]);
    }

    #[test]
    fn walks_lines_around_the_caret() {
        assert_eq!(line_start("ab\ncd", 4), 3);
        assert_eq!(line_end("ab\ncd", 4), 5);
        assert_eq!(line_start("ab\ncd", 3), 3);
        assert_eq!(line_end("ab\ncd", 3), 5);
        assert_eq!(line_start("ab\ncd", 2), 0);
        assert_eq!(line_end("ab\ncd", 2), 2);
        assert_eq!(line_start("", 0), 0);
        assert_eq!(line_end("", 0), 0);
        assert_eq!(line_start("ab", 99), 0);
        assert_eq!(line_end("ab", 99), 2);
        assert_eq!(line_end("ab\r\ncd", 0), 2);
        assert_eq!(line_end("ab\r\ncd", 4), 6);
    }
}
