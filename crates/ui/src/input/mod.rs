use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::actions;
use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable, Global,
    MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollEvent, SharedString,
    UTF16Selection, Window, WrappedLine, point, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::glide::{Glide, ScrollPosition};

mod element;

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

const MASK: &str = "•";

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

/// One wrapped row: the bytes it holds and the left edge of its glyphs on the line, which is
/// where painting starts the row whether it reads left to right or right to left.
struct Row {
    start: usize,
    end: usize,
    left: Pixels,
}

/// One paragraph, wrapped at the field's width.
struct TextLine {
    shaped: WrappedLine,
    start: usize,
    top: Pixels,
    rows: Vec<Row>,
}

/// Last frame's layout: paragraphs, their places, total height.
struct TextLayout {
    lines: Vec<TextLine>,
    height: Pixels,
    line_height: Pixels,
}

impl TextLayout {
    fn new(lines: Vec<WrappedLine>, line_height: Pixels) -> Self {
        let mut built: Vec<TextLine> = Vec::with_capacity(lines.len());
        let mut top = Pixels::ZERO;
        let mut start = 0;
        for shaped in lines {
            let rows = rows_of(&shaped);
            let length = shaped.len();
            let height = line_height * rows.len() as f32;
            built.push(TextLine {
                shaped,
                start,
                top,
                rows,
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

    fn line_at(&self, offset: usize) -> Option<usize> {
        (!self.lines.is_empty()).then(|| {
            self.lines
                .partition_point(|line| line.start <= offset)
                .saturating_sub(1)
        })
    }

    /// Position of `offset` from the text's top left. At a row boundary,
    /// `downstream` picks the next row's start over the previous row's end.
    fn point(&self, offset: usize, downstream: bool) -> Option<Point<Pixels>> {
        let (index, row, x) = self.row_of(offset, downstream)?;
        let line = &self.lines[index];
        Some(point(x, line.top + self.line_height * row as f32))
    }

    fn row_of(&self, offset: usize, downstream: bool) -> Option<(usize, usize, Pixels)> {
        let index = self.line_at(offset)?;
        let line = &self.lines[index];
        let local = offset.saturating_sub(line.start).min(line.shaped.len());
        let row = line
            .rows
            .iter()
            .position(|row| match downstream {
                true => local < row.end,
                false => local <= row.end,
            })
            .unwrap_or(line.rows.len() - 1);
        let shaped = &line.shaped;
        let x = shaped.unwrapped_layout.x_for_index(local) - line.rows[row].left;
        Some((index, row, x))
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
        let bottom = self.line_height * line.rows.len() as f32;
        let local = (y - line.top).clamp(Pixels::ZERO, (bottom - px(1.)).max(Pixels::ZERO));
        let row = ((local / self.line_height) as usize).min(line.rows.len() - 1);
        let indices = &line.rows[row];
        let at = line
            .shaped
            .unwrapped_layout
            .closest_index_for_x(position.x + indices.left)
            .clamp(indices.start, indices.end);
        (at + line.start, at != indices.end)
    }
}

fn line_start(text: &str, cursor: usize) -> usize {
    text[..cursor.min(text.len())]
        .rfind('\n')
        .map_or(0, |index| index + 1)
}

fn line_end(text: &str, cursor: usize) -> usize {
    let cursor = cursor.min(text.len());
    text[cursor..]
        .find('\n')
        .map_or(text.len(), |index| cursor + index)
}

fn rows_of(line: &WrappedLine) -> Vec<Row> {
    let mut starts = vec![0];
    for boundary in line.wrap_boundaries() {
        let run = &line.runs()[boundary.run_ix];
        starts.push(run.glyphs[boundary.glyph_ix].index);
    }
    let mut lefts = vec![None; starts.len()];
    for glyph in line.runs().iter().flat_map(|run| run.glyphs.iter()) {
        let row = starts
            .partition_point(|&start| start <= glyph.index)
            .saturating_sub(1);
        let x = glyph.position.x;
        lefts[row] = Some(lefts[row].map_or(x, |held: Pixels| held.min(x)));
    }
    let origin = lefts
        .iter()
        .flatten()
        .copied()
        .min()
        .unwrap_or(Pixels::ZERO);
    starts
        .iter()
        .copied()
        .zip(starts.iter().copied().skip(1).chain([line.len()]))
        .zip(lefts)
        .map(|((start, end), left)| Row {
            start,
            end,
            left: left.unwrap_or(origin) - origin,
        })
        .collect()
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
    let offset = clamp_offset(text, offset);
    text.grapheme_indices(true)
        .map(|(index, _)| index)
        .rev()
        .find(|&index| index < offset)
        .unwrap_or(0)
}

fn next_boundary(text: &str, offset: usize) -> usize {
    let offset = clamp_offset(text, offset);
    text.grapheme_indices(true)
        .map(|(index, _)| index)
        .find(|&index| index > offset)
        .unwrap_or(text.len())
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
    tucked: bool,
    blurred: bool,
    /// Whether the field draws no fill or border of its own, for one that is the whole surface
    /// it sits on.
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
    disabled: bool,
}

impl Input {
    pub fn new(hint: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            hint: hint.into(),
            name: None,
            icon: None,
            compact: false,
            tucked: false,
            blurred: false,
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
    pub fn fill(mut self) -> Self {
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
        if self.suffix != key {
            self.suffix = key;
            cx.notify();
        }
    }

    /// Draws `text` muted at the field's end, after the text, in even digits: a value that
    /// changes on its own, such as the moment a comment lands at. It redraws only when it differs.
    pub fn set_trailing(&mut self, text: Option<SharedString>, cx: &mut Context<Self>) {
        if self.trailing != text {
            self.trailing = text;
            cx.notify();
        }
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
        if self.shortcut != keystroke {
            self.shortcut = keystroke;
            cx.notify();
        }
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn set_hint(&mut self, hint: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.hint = hint.into();
        cx.notify();
    }

    /// Marks the field as holding something that was turned down, or clears the mark.
    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        if self.invalid != invalid {
            self.invalid = invalid;
            cx.notify();
        }
    }

    /// Draws the content as dots, or stops. Offsets stay content offsets either way, so the
    /// caret and the selection survive the flip.
    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.masked = masked;
        cx.notify();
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

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            cx.notify();
        }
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

    /// Whether the text reads right to left, going by its first letter that has a direction. The
    /// arrow keys then move the other way through it, so the caret still goes where they point.
    fn right_to_left(&self) -> bool {
        unicode_bidi::get_base_direction(&*self.content) == unicode_bidi::Direction::Rtl
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        match self.right_to_left() {
            true => self.forward(window, cx),
            false => self.back(window, cx),
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        match self.right_to_left() {
            true => self.back(window, cx),
            false => self.forward(window, cx),
        }
    }

    /// Moves the caret one character towards the start of the text.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = previous_boundary(&self.content, self.cursor());
            if prev == self.cursor() {
                window.play_system_bell();
                return;
            }
            self.move_to(prev, cx);
        } else {
            self.move_to(self.selected_range.start, cx);
        }
        self.caret_downstream = false;
    }

    /// Moves the caret one character towards the end of the text.
    fn forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = next_boundary(&self.content, self.cursor());
            if next == self.cursor() {
                window.play_system_bell();
                return;
            }
            self.move_to(next, cx);
        } else {
            self.move_to(self.selected_range.end, cx);
        }
        self.caret_downstream = true;
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        match self.right_to_left() {
            true => self.step(next_word, false, cx),
            false => self.step(previous_word, true, cx),
        }
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        match self.right_to_left() {
            true => self.step(previous_word, true, cx),
            false => self.step(next_word, false, cx),
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.extend_dir(true, false, cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.extend_dir(false, false, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.extend_dir(true, true, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.extend_dir(false, true, cx);
    }

    /// Extends the selection visually left or right, by grapheme or by word.
    fn extend_dir(&mut self, left: bool, word: bool, cx: &mut Context<Self>) {
        let backward = left ^ self.right_to_left();
        let motion: Motion = match (word, backward) {
            (false, true) => previous_boundary,
            (false, false) => next_boundary,
            (true, true) => previous_word,
            (true, false) => next_word,
        };
        self.extend(motion, cx);
        self.caret_downstream = !backward;
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx);
    }

    fn line_bound(&self, start: bool) -> usize {
        match (self.multiline, start) {
            (true, true) => line_start(&self.content, self.cursor()),
            (true, false) => line_end(&self.content, self.cursor()),
            (false, true) => 0,
            (false, false) => self.content.len(),
        }
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_bound(true), cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_bound(false), cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.line_bound(true), cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.line_bound(false), cx);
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
        let masked = self.masked && !self.content.is_empty();
        let cursor = self.cursor();
        let display = match masked {
            true => mask_map(&self.content)[cursor],
            false => cursor,
        };
        let Some((line, row, x)) = layout.row_of(display, self.caret_downstream) else {
            return;
        };
        let goal_x = self.goal_x.unwrap_or(x);
        let above: usize = layout.lines[..line]
            .iter()
            .map(|line| line.rows.len())
            .sum();
        let rows: usize = layout.lines.iter().map(|line| line.rows.len()).sum();
        if rows == 0 {
            return;
        }
        let target = (above + row).saturating_add_signed(step).min(rows - 1);
        let mut remaining = target;
        let mut offset = 0;
        let mut caret_downstream = true;
        for line in &layout.lines {
            if remaining < line.rows.len() {
                let row = &line.rows[remaining];
                let index = line
                    .shaped
                    .unwrapped_layout
                    .closest_index_for_x(goal_x + row.left)
                    .clamp(row.start, row.end);
                caret_downstream = index < row.end || remaining == line.rows.len() - 1;
                offset = line.start + index;
                break;
            }
            remaining -= line.rows.len();
        }
        let offset = match masked {
            true => content_at(&self.content, offset),
            false => offset,
        };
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
        let delta = event.delta.pixel_delta(window.line_height());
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

    fn write_selection(&self, cx: &mut Context<Self>) -> bool {
        let range = clamp_range(&self.content, &self.selected_range);
        if range.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.content[range].to_owned()));
        true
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
        let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) else {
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
        let Some(pasted) = cx.read_from_primary().and_then(|item| item.text()) else {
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
        window.show_character_palette();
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
        let offset = match self.masked && !self.content.is_empty() {
            true => content_at(&self.content, offset),
            false => clamp_offset(&self.content, offset),
        };
        (offset, downstream)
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
        let range = clamp_range(&self.content, &self.selected_range);
        if self.masked || range.is_empty() {
            return;
        }
        cx.write_to_primary(ClipboardItem::new_string(self.content[range].to_owned()));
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
        if self.disabled {
            return;
        }
        let range = self.edited_range(range_utf16.as_ref());
        self.splice(&range, text);

        let caret = range.start + text.len();
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.caret_downstream = true;
        self.goal_x = None;
        self.marked_range.take();
        self.caret = None;
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let range = self.edited_range(range_utf16.as_ref());
        self.splice(&range, text);

        let caret = range.start + text.len();
        self.marked_range = (!text.is_empty()).then_some(range.start..caret);
        let selected = selected
            .map(|utf16| {
                range.start + offset_from_utf16(text, utf16.start)
                    ..range.start + offset_from_utf16(text, utf16.end)
            })
            .unwrap_or(caret..caret);
        self.selected_range = clamp_range(&self.content, &selected);
        self.selection_reversed = false;
        self.caret_downstream = true;
        self.goal_x = None;
        self.caret = None;
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let bounds = self.last_bounds?;
        let layout = self.last_layout.as_ref()?;
        let range = clamp_range(&self.content, &self.range_from_utf16(&range_utf16));
        let at = |offset: usize| match self.masked && !self.content.is_empty() {
            true => mask_map(&self.content)[offset],
            false => offset,
        };
        let at = layout.point(at(range.start), self.caret_downstream)?;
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
        let index = match self.masked && !self.content.is_empty() {
            true => content_at(&self.content, index),
            false => clamp_offset(&self.content, index),
        };
        Some(offset_to_utf16(&self.content, index))
    }
}

#[cfg(test)]
mod tests {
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
    }
}
