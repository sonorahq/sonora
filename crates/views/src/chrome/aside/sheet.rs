//! The lyrics tab of the panel: how the sheet follows the song, answers the pointer and glides
//! between verses.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;

use gpui::accesskit::Role;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, Context, Div, Entity, Font, FontWeight,
    MouseUpEvent, Pixels, Render, ScrollHandle, SharedString, Size, SpringState, Stateful,
    StyleRefinement, Task, Window, canvas, div, ease_in_out, px,
};
use i18n::t;
use music::{LyricsAttribution, LyricsHit, LyricsLine, TrackId};
use state::{
    AppSettings, LyricLineKind, Lyrics, LyricsState, Network, Playback, PlaybackState, Queue,
    RomanizationScripts, Sonora,
};
use ui::{
    ActiveTheme as _, Button, Label, Motion, Scrollbar, Scroller, Springs, Text, ease_out_cubic,
    mix, snapped,
};

use crate::chrome::{Chrome, PlayerBar};
use crate::shared::{effects, quiet};

use super::body::{BodyPlan, BreakItem, CreditItem, Item, ScrollerLook, SheetBody, VerseItem};
use super::interlude::{Interlude, Stand};
use super::placed::Placed;
use super::rows::{RowLook, VerseRow, VerseRows};
use super::verse::{
    Drag, Haze as _, LaidRows, RowSlot, Wrapped, active_instrumental, active_lyrics_row,
    active_verse_size, adrift, anchored_lyrics_offset, background_line_singing, elapsed,
    fixed_lyrics_lane, font_key, has_right_to_left, hugs_end, instrumental_gap_before,
    karaoke_lane, karaoke_tint, lag_spring, lanes_room, letter_rise, line_has_passed,
    lyric_row_count, lyrics_frame_scale, lyrics_parts, lyrics_wrap_rows, ordered_layers,
    own_sung_end, pace_limit, plain_lyrics, primary_karaoke_visible, progress_between, ramp,
    reads_right_to_left, secondary_layer_element, secondary_lyrics_lane, selected_romanization,
    selected_translation, stepped, stepped_size, sung_line, verse_gap, verse_sizes, wordless,
};
use super::words::{WordViews, Words};
use super::{PanelFrame, PanelHeader};

pub(super) const FADE: f32 = 96.;
const REST: f32 = FADE * 0.75;
pub(super) const BLUR: f32 = 0.13;
const BACKGROUND_SINGING_BLUR: Pixels = px(0.75);
const VERSE_FADE: f32 = 1.25;
pub(super) const PAST: f32 = 0.4;
pub(super) const AHEAD: f32 = 0.6;
/// Vertical room around each phrase, relative to its resting text size.
pub(super) const VERSE_PADDING: f32 = 0.15;
/// Side room around each phrase, relative to its resting text size. It is wider than
/// `VERSE_PADDING` because the line height and the space above capitals already pad the text
/// vertically, so the two read as equal.
pub(super) const VERSE_SIDE_PADDING: f32 = 0.45;
pub(super) const PIN: f32 = 0.3;
// how far a row falls behind, in verse sizes
const LAG: f32 = 24.;
// never past this share
const LAG_SHARE: f32 = 0.28;
// movement the last row skips
const LAG_TRAIL: f32 = 0.9;
const LAG_LEAST: Pixels = px(0.05);
const LAG_STALL: f32 = 0.064;
/// How far past the top and bottom of the lyrics view, as a share of its height, settled rows
/// are still laid out. Rows further out are spacers, and the margin keeps a row at an edge from
/// flipping between the two, which shapes its text again, as the sheet scrolls.
const SPARE_MARGIN: f32 = 0.25;
// How far a verse sinks while it is held.
const PRESSED: f32 = 0.955;
/// How blurred, relative to the verse size, a line that a better sheet rewrites comes in, clearing
/// as it fades in. Lines the better sheet reads the same keep still, so one that only adds word
/// timings changes nothing but the highlight.
const RESOLVE_BLUR: f32 = 0.2;
const SETTLE: Duration = Duration::from_secs(4);
/// How long the sheet may go undrawn before the song counts as having moved on without it. A
/// sheet that comes back later than this, to a verse more than one row from the one it left,
/// is put there at once rather than scrolled across everything it missed.
const AWAY: Duration = Duration::from_secs(1);
/// How far the place a put verse belongs may drift, in pixels, before the sheet is put again.
const PUT_REST: f32 = 0.5;
/// How long before the song ends a plain sheet scrolling along with it reaches its end.
const PLAIN_TAIL: Duration = Duration::from_secs(10);
/// The longest step, in pixels, a plain sheet following the song takes at once. A longer one,
/// after a seek or a return to the song, glides there.
const PLAIN_STEP: f32 = 2.;
pub(super) const INSTRUMENTAL_BREAK: Duration = Duration::from_secs(5);
/// How far apart two takes of a song's lyrics may end an instrumental break for it to count as the
/// same break, so lyrics that arrive while it plays keep its dots on screen.
const BREAK_SAME: Duration = Duration::from_secs(1);
// karaoke sweep ceiling
const KARAOKE_HZ: u32 = 45;
const KARAOKE_FRAME: Duration = Duration::from_nanos(1_000_000_000 / KARAOKE_HZ as u64);
/// The finest step a rising word moves by, in device pixels, the eighth of a pixel its glyphs
/// are drawn at.
const RISE_STEP: f32 = 0.125;

/// A place in the sheet the pointer can be over: a verse, or the melody break
/// above it. They share a line index, so they need telling apart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Warm {
    Verse(usize),
    Break(usize),
}

/// How near the pointer a spot is, and how far it has been pressed.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Touch {
    warmth: f32,
    depth: f32,
    waking: bool,
    settling: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Sung {
    pub(super) karaoke: bool,
    pub(super) lane: Pixels,
    pub(super) scripts: Option<RomanizationScripts>,
    /// Whether each line shows its translation under it.
    pub(super) translated: bool,
    /// Top-to-bottom display order of lyric layers.
    pub(super) line_order: [LyricLineKind; 3],
    pub(super) theme: ui::Theme,
    /// The colour of the sung letters, which are drawn over the line's own letters. It fades
    /// out rather than towards the line's colour, so a finished line looks like every other.
    pub(super) karaoke_tint: gpui::Hsla,
    /// How far a fully risen letter stands above its line. It holds while the verse is sung and
    /// eases back to nothing once the verse is left behind.
    pub(super) rise: Pixels,
    /// How many `RISE_STEP` steps `rise` spans, which rising letters are rounded to.
    pub(super) rise_steps: f32,
    /// Whether long held syllables swell. It holds for a worded line with animations on, also
    /// while the line settles after it is left, so a swollen letter shrinks back on its own time.
    pub(super) swell: bool,
    /// Whether the verse is drawn off the pixel grid and unhinted even where it stands still. A
    /// worded verse with animations on always is, since its words leave the grid as they rise,
    /// and a hinted word would change its look the moment the fill reaches it.
    pub(super) off_grid: bool,
    /// Whether long held syllables glow, which only reads on light text with effects on.
    pub(super) glow: bool,
    /// The most letters a second the karaoke fill may run through, worked out from the whole song.
    pub(super) pace: f32,
    /// The size the verse is drawn at as a share of the size its rows were measured at. A verse
    /// not being led is drawn smaller than the active size its rows are measured for.
    pub(super) fit: f32,
    /// The size the verse text is drawn at. A swollen word is drawn larger than this and scaled
    /// back down.
    pub(super) size: Pixels,
    /// The size the verse rests at, which the soft edge of the fill, the room around a letter and
    /// its glow are measured by.
    pub(super) verse: Pixels,
    /// Whether the lyrics mostly read right to left, which puts the lead voice on the right.
    pub(super) mirrored: bool,
}

/// How one verse is drawn outside the sheet, for a still picture of the lyrics such as the
/// settings preview. The sizes are the sheet's own, before an active verse grows.
#[derive(Clone, Copy)]
pub(crate) struct VerseLook {
    pub(crate) active: bool,
    /// The verse's text size and its romanized lane's.
    pub(crate) size: Pixels,
    pub(crate) lane: Pixels,
    pub(crate) karaoke: bool,
    pub(crate) scripts: Option<RomanizationScripts>,
    pub(crate) translated: bool,
    pub(crate) line_order: [LyricLineKind; 3],
    /// How far out of focus the verse sits, from 0 for sharp to 1 at the sheet's edge.
    pub(crate) haze: f32,
}

/// The credit under a sheet: the source line, the address it opens when the source asks for a
/// link back, the submitter a community source names, and the writers when named. It is resolved
/// once for the answer it names and the language it was read in, since the sheet redraws every
/// frame while a song plays.
struct Credit {
    source: &'static str,
    writers: Vec<String>,
    attribution: Option<LyricsAttribution>,
    language: i18n::Language,
    from: SharedString,
    link: Option<SharedString>,
    /// The submitter line and the profile it opens.
    submitter: Option<(SharedString, SharedString)>,
    by: Option<SharedString>,
}

/// What the height of a settled lyrics row depends on besides its own words. A row off screen is
/// drawn as a spacer of the height it was last laid out at, and only while none of this has
/// changed since then.
#[derive(Clone, Copy, PartialEq)]
struct SheetLayout {
    viewport: Size<Pixels>,
    width: Pixels,
    verse: Pixels,
    lane: Pixels,
    scripts: Option<RomanizationScripts>,
    translated: bool,
    line_order: [LyricLineKind; 3],
    rem: Pixels,
    scale: f32,
    font: u64,
}

/// The lyrics tab of the side panel: the sheet of the song playing, which follows the song, glides
/// between verses and answers the pointer. The fullscreen player shows one of its own.
pub(crate) struct LyricsSheet {
    playback: Entity<Playback>,
    lyrics: Entity<Lyrics>,
    settings: Entity<AppSettings>,
    verse_bar: Entity<Scrollbar>,
    followed: Option<usize>,
    nudges: u64,
    pinned: bool,
    nudged: Option<Instant>,
    verse_of: Option<TrackId>,
    verse_take: Take,
    placing: bool,
    /// The verse the sheet was last put on without a glide, and the offset it was put at. While
    /// that verse is still the one followed, the sheet is put again whenever layout moves the
    /// place it belongs, since the rows only reach their final sizes a few frames after the
    /// sheet first shows.
    put: Option<(usize, Pixels)>,
    /// When the verses were last followed, which tells a sheet that was off screen for a while.
    drawn: Instant,
    /// Whether a plain sheet scrolling with the song has been laid out since it last started
    /// following, since its reach is only known once it has.
    plain_laid: bool,
    pub(super) panel: PanelFrame,
    aiming: bool,
    rested: Option<Pixels>,
    since: Instant,
    over: Option<Warm>,
    hovered: Option<Warm>,
    fading: Option<Warm>,
    linger: Option<Task<()>>,
    previous_active_line: Option<usize>,
    departing_line: Option<usize>,
    departed: Instant,
    arrived: Instant,
    arrival: u64,
    departure: u64,
    /// The width, text size and font the verses were last wrapped at.
    wrapped_at: Option<(Pixels, Pixels, Font)>,
    lyrics_wraps: HashMap<usize, Wrapped>,
    /// The fastest the karaoke fill may run through the shown lyrics, kept with the line count and
    /// last line start of the sheet it was worked out for.
    pace: Option<((usize, Duration), f32)>,
    lane_rooms: HashMap<usize, Pixels>,
    seen: Pixels,
    /// Whether the rows took new heights last frame, when the hold moved the scroll to keep the
    /// sheet in place. The rows do not lag behind that move, since the sheet did not slide.
    reflowed: bool,
    /// Whether the last frame drew the translations, which change how tall the rows are.
    showed_translations: bool,
    /// The lyric line order last drawn, which changes which text is wrapped at the primary size.
    showed_line_order: [LyricLineKind; 3],
    flying: bool,
    flew: bool,
    slid: Instant,
    drifts: HashMap<usize, SpringState>,
    pinning: Option<usize>,
    held: Option<Warm>,
    rising: Option<Warm>,
    sank: Instant,
    sinking: Option<Task<()>>,
    swept_frame: Instant,
    sweeping: Option<Task<()>>,
    showed: bool,
    /// The sheet's lines with only their letters kept, to tell which lines a better sheet rewrites.
    readings: Vec<String>,
    /// The lines the last better sheet rewrote, which fade in from `resolved`.
    rewritten: HashSet<usize>,
    /// Set as a better sheet comes in, so the line being sung carries on rather than growing again.
    adopting: bool,
    credit: Option<Credit>,
    /// Set once the sheet has been laid out, and taken by the next render, so rows are only stood
    /// in for while the bounds the scroll handle holds are the last frame's.
    laid: Rc<Cell<bool>>,
    sheet_layout: Option<SheetLayout>,
    /// Whether the sheet put up last has not been laid out yet, so the bounds the scroll handle
    /// holds are still the previous sheet's. Its rows read as not laid out until it has been,
    /// which hazes them in full.
    unlaid: bool,
    /// Which rows this frame drew with nothing about them in motion, by row.
    settled: Vec<bool>,
    /// The same for the frame before, which the scroll handle's bounds describe.
    was_settled: Vec<bool>,
    /// The views the words of the karaoke rows are drawn through.
    word_views: WordViews,
    /// The views the settled rows are drawn through.
    verse_rows: VerseRows,
    /// Where each row stood among the scroller's children last frame, which the bounds the
    /// scroll handle holds are read through.
    row_slots: Vec<RowSlot>,
    /// The view the scroller of a synced sheet is drawn through, which replays while only the
    /// sung rows move.
    body_view: Entity<SheetBody>,
    /// What the scroller of a synced sheet holds this frame, `None` for any other sheet.
    body: Option<BodyPlan>,
    /// The views the sung rows are drawn through, which redraw alone inside the body, by line.
    live_rows: HashMap<usize, Entity<VerseRow>>,
    /// When the sheet last came in on a better answer, which the lines it rewrote fade in from.
    resolved: Instant,
    /// The instrumental break playing on the sheet, by when it ends, and when the sheet first drew
    /// it playing. A break come to by a seek starts its dots from there.
    break_seen: Option<(Duration, Instant)>,
    /// The break playing on the sheet as the last frame drew it.
    break_stand: Option<Stand>,
    /// A break the song left before its end, as a seek away from it does, and when it did. The
    /// sheet draws it on while its dots leave and its room closes.
    break_cut: Option<(Stand, Instant)>,
    /// The row of a break left early and how much room it still has to give up as it closes, as
    /// the last frame drew it, so a line followed is aimed at where it stands once it has.
    break_closing: Option<(usize, Pixels)>,
    /// Whether the sheet was pinned when a view outside it last drew its follow button, `None`
    /// until one has. The sheet draws alone while it follows the song, so it tells that view
    /// with [`PerchMoved`] when the button comes or goes.
    perch_drawn: Cell<Option<bool>>,
}

/// Says that the follow button a view outside the sheet draws for it has come or gone.
pub(crate) struct PerchMoved;

impl gpui::EventEmitter<PerchMoved> for LyricsSheet {}

impl Credit {
    /// The credit of `hit`. A source that asks to be credited is named as that service, linked to
    /// the sheet's own page when the hit names one, and with its submitter.
    fn new(hit: &LyricsHit, language: i18n::Language) -> Self {
        let (source, writers, attribution) = (hit.source, &hit.writers, &hit.attribution);
        let credit = lyrics::credit(source);
        let from = match (source == lyrics::LOCAL, credit) {
            (true, _) => t!("lyrics-source-local"),
            (false, Some(credit)) => t!("lyrics-source", source = credit.name),
            (false, None) => t!("lyrics-source", source = source),
        };
        let by = (!writers.is_empty()).then(|| {
            let writers = writers.join(", ");
            t!("lyrics-writers", writers = writers.as_str())
        });
        let link = match attribution {
            Some(attribution) => Some(SharedString::from(attribution.page.clone())),
            None => credit.map(|credit| SharedString::from(credit.url)),
        };
        let submitter = attribution
            .as_ref()
            .and_then(|attribution| attribution.submitter.as_ref())
            .map(|submitter| {
                (
                    t!("lyrics-submitter", name = submitter.name.as_str()),
                    SharedString::from(submitter.page.clone()),
                )
            });
        Self {
            source,
            writers: writers.to_vec(),
            attribution: attribution.clone(),
            language,
            from,
            link,
            submitter,
            by,
        }
    }
}

impl LyricsSheet {
    pub(super) fn new(
        queue: &Entity<Queue>,
        playback: Entity<Playback>,
        panel: PanelFrame,
        cx: &mut Context<Self>,
    ) -> Self {
        // a song change can reach the sheet through the queue before the playback says so
        cx.observe(queue, |this, _, cx| this.panel.redraw(cx))
            .detach();
        cx.observe(&playback, |this, _, cx| this.panel.redraw(cx))
            .detach();
        // the sheet follows the position as it moves
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.panel.redraw(cx))
            .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |this, _, cx| this.panel.redraw(cx))
            .detach();
        let lyrics = Sonora::global(cx).lyrics.clone();
        cx.observe(&lyrics, |this, _, cx| this.panel.redraw(cx))
            .detach();
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |this, _, cx| this.panel.redraw(cx))
            .detach();
        let me = cx.entity_id();
        let sheet = cx.entity().downgrade();
        let body_view = cx.new(|_| SheetBody { sheet });
        let verse_bar = cx.new(|_| {
            Scrollbar::new(ScrollHandle::new())
                .spring(Springs::LYRICS_SCROLL)
                .watching(me)
        });

        Self {
            playback,
            lyrics,
            settings,
            verse_bar,
            followed: None,
            nudges: 0,
            pinned: true,
            nudged: None,
            verse_of: None,
            verse_take: (0, 0),
            placing: false,
            put: None,
            drawn: Instant::now(),
            plain_laid: false,
            panel,
            aiming: false,
            rested: None,
            since: Instant::now(),
            over: None,
            hovered: None,
            fading: None,
            linger: None,
            previous_active_line: None,
            departing_line: None,
            departed: Instant::now(),
            arrived: Instant::now(),
            arrival: 0,
            departure: 0,
            wrapped_at: None,
            lyrics_wraps: HashMap::new(),
            pace: None,
            lane_rooms: HashMap::new(),
            seen: px(0.),
            reflowed: false,
            showed_translations: false,
            showed_line_order: LyricLineKind::DEFAULT_ORDER,
            flying: false,
            flew: true,
            slid: Instant::now(),
            drifts: HashMap::new(),
            pinning: None,
            held: None,
            rising: None,
            sank: Instant::now(),
            sinking: None,
            swept_frame: Instant::now(),
            sweeping: None,
            showed: false,
            readings: Vec::new(),
            rewritten: HashSet::new(),
            adopting: false,
            credit: None,
            laid: Rc::new(Cell::new(false)),
            sheet_layout: None,
            unlaid: false,
            settled: Vec::new(),
            was_settled: Vec::new(),
            word_views: WordViews::default(),
            verse_rows: VerseRows::default(),
            row_slots: Vec::new(),
            perch_drawn: Cell::new(None),
            body_view,
            body: None,
            live_rows: HashMap::new(),
            resolved: Instant::now(),
            break_seen: None,
            break_stand: None,
            break_cut: None,
            break_closing: None,
        }
    }

    /// Lets go of the verse the reader held and follows the song again, as a sheet that has just
    /// come into view does.
    pub(super) fn refollow(&mut self, cx: &mut Context<Self>) {
        self.forget_verse();
        self.anchor_verse();
        cx.notify();
    }

    pub(super) fn scrollbar_active(&self, cx: &App) -> bool {
        self.verse_bar.read(cx).hovered()
    }

    /// The part of the sheet's `view` above the player bar, which is where the sung line is
    /// pinned, so a translucent bar the sheet runs under does not lower the verses. It goes by
    /// where the bar stands rather than by `Chrome::bottom`, since `view` is last frame's layout
    /// and the two would disagree for a frame after the bar turns translucent.
    fn shown(&self, mut view: Bounds<Pixels>, window: &Window, cx: &App) -> Bounds<Pixels> {
        if !self.panel.titled {
            return view;
        }
        let foot = window.viewport_size().height - PlayerBar::height(window, cx);
        view.size.height = (view.bottom().min(foot) - view.top()).max(Pixels::ZERO);
        view
    }

    /// The button that brings a sheet the reader scrolled away back to the sung line.
    pub(super) fn follow(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.panel.titled {
            self.perch_drawn.set(Some(self.pinned));
        }
        (!self.pinned).then(|| {
            let button = Button::new("resume-pin")
                .secondary()
                .icon("icons/undo-2.svg")
                .tooltip("lyrics-follow")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.anchor_verse();
                    cx.notify();
                }));
            self.panel.raise_perch(ui::perched(button, cx), cx)
        })
    }

    fn touch(&self, spot: Warm, sharpen: f32, sink: f32) -> Touch {
        let waking = self.hovered == Some(spot);
        let settling = self.fading == Some(spot);
        Touch {
            warmth: match (waking, settling) {
                (true, _) => 1.,
                (_, true) => 1. - sharpen,
                _ => 0.,
            },
            depth: match (self.held == Some(spot), self.rising == Some(spot)) {
                (true, _) => sink,
                (_, true) => 1. - sink,
                _ => 0.,
            },
            waking,
            settling,
        }
    }

    /// Whether the pointer has anything to do with a spot, over it, warming it, holding it or letting
    /// it go. Such a row keeps its listeners, so it hears the pointer leave.
    fn handled(&self, spot: Warm) -> bool {
        [self.over, self.hovered, self.fading, self.held, self.rising].contains(&Some(spot))
    }

    /// A row of the sheet for `spot`, which the pointer warms and presses and which seeks to `at`
    /// when clicked, holding the sheet on `row`.
    fn spot(spot: Warm, row: usize, at: Duration, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(match spot {
                Warm::Verse(index) => ("verse", index),
                Warm::Break(index) => ("instrumental", index),
            })
            .role(Role::Button)
            .w_full()
            .flex()
            .cursor_pointer()
            .on_hover(
                cx.listener(move |this, over: &bool, _, cx| this.set_hovered(spot, *over, cx)),
            )
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.press_verse(spot, true, cx)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.seek_verse(row, at, cx)))
    }

    fn press_verse(&mut self, spot: Warm, down: bool, cx: &mut Context<Self>) {
        match down {
            true => {
                if self.held == Some(spot) {
                    return;
                }
                self.held = Some(spot);
                self.rising = None;
                self.sinking = None;
                self.sank = Instant::now();
            }
            false => {
                if self.held != Some(spot) {
                    return;
                }
                self.held = None;
                self.rising = Some(spot);
                self.sank = Instant::now();
                self.sinking = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Motion::Quick.span()).await;
                    this.update(cx, |this, cx| {
                        if this.rising != Some(spot) {
                            return;
                        }
                        this.rising = None;
                        cx.notify();
                    })
                    .ok();
                }));
            }
        }
        cx.notify();
    }

    /// Lets go of whichever verse or break is held. Any left release in the window does it, so
    /// the sheet listens once for every row rather than each row listening for its own.
    fn release_verse(&mut self, cx: &mut Context<Self>) {
        if let Some(spot) = self.held {
            self.press_verse(spot, false, cx);
        }
    }

    /// Asks for the next frame of something that moves on its own, the karaoke sweep or a plain
    /// sheet scrolling with the song.
    fn keep_moving(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.sweeping.is_some() {
            return;
        }
        let saved = match window.is_window_active() {
            true => None,
            false => self.settings.read(cx).battery_saver(),
        };
        // Rising letters and a plain sheet move a pixel or two over a second, which only reads as
        // smooth on every frame the display draws. A timer of its own beats against the display and stutters.
        if saved.is_none() && ui::motion::animates(cx) {
            window.request_animation_frame();
            return;
        }
        let interval = KARAOKE_FRAME.max(saved.unwrap_or_default());
        let wait = interval.saturating_sub(self.swept_frame.elapsed());
        self.sweeping = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.swept_frame = Instant::now();
                this.sweeping = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn forget_verse(&mut self) {
        self.flying = false;
        self.put = None;
        self.pinning = None;
        self.previous_active_line = None;
        self.departing_line = None;
        self.break_seen = None;
        self.break_stand = None;
        self.break_cut = None;
        self.break_closing = None;
        self.adopting = false;
        self.placing = true;
        self.unlaid = true;
        self.laid.set(false);
        self.drifts.clear();
        self.forget_measurements();
    }

    fn forget_measurements(&mut self) {
        self.lyrics_wraps.clear();
        self.verse_rows.clear();
        self.lane_rooms.clear();
        self.sheet_layout = None;
        self.settled.clear();
        self.was_settled.clear();
    }

    /// The fastest the karaoke fill may run through `lines`, in letters a second, worked out once
    /// for each sheet.
    fn song_pace(&mut self, lines: &[LyricsLine]) -> f32 {
        let key = (
            lines.len(),
            lines.last().map(|line| line.start).unwrap_or_default(),
        );
        if let Some((known, pace)) = self.pace
            && known == key
        {
            return pace;
        }
        let pace = pace_limit(lines);
        self.pace = Some((key, pace));
        pace
    }

    // only automatic scrolls
    fn lagged(
        &mut self,
        scroll: &ScrollHandle,
        presentation: Pixels,
        verse: Pixels,
        nudges: u64,
    ) -> Drag {
        let now = Instant::now();
        let beat = now.duration_since(self.slid).as_secs_f32().min(LAG_STALL);
        self.slid = now;

        // follow the seen position
        let offset = scroll.offset().y + presentation;
        let step = match std::mem::take(&mut self.reflowed) {
            true => px(0.),
            false => offset - self.seen,
        };
        self.seen = offset;
        if nudges != self.nudges {
            self.flying = false;
        }

        Drag {
            step: match self.flying {
                true => step,
                false => px(0.),
            },
            beat,
            downward: self.flew,
            most: (verse * LAG).min(scroll.bounds().size.height * LAG_SHARE),
        }
    }

    /// Steps the spring that makes a row lag behind the sheet, keeping its velocity so a retarget
    /// does not restart it. Answers how far the row is drawn from its place, or `None` at rest.
    fn dragged(&mut self, row: usize, along: f32, drag: Drag) -> Option<Pixels> {
        let held = self.drifts.get(&row).copied();
        if held.is_none() && drag.step == px(0.) {
            return None;
        }
        let mut state = held.unwrap_or_default();
        state.position = (px(state.position) - drag.step * (LAG_TRAIL * along))
            .clamp(-drag.most, drag.most)
            .as_f32();
        let spring = lag_spring(along);
        state = spring.step(state, 0., drag.beat);
        if spring.is_settled(state, 0., LAG_LEAST.as_f32()) {
            self.drifts.remove(&row);
            return None;
        }
        self.drifts.insert(row, state);
        Some(px(state.position))
    }

    /// Lights the spot under the pointer at once, and lets the one the pointer left fade out.
    fn set_hovered(&mut self, spot: Warm, over: bool, cx: &mut Context<Self>) {
        if !over {
            if self.over == Some(spot) {
                self.over = None;
            }
            if self.hovered == Some(spot) {
                self.hovered = None;
                self.settle(spot, cx);
            }
            return;
        }

        self.over = Some(spot);
        if self.hovered == Some(spot) {
            return;
        }
        if self.fading == Some(spot) {
            self.fading = None;
        }
        // The spot the pointer came from may hear it leave only after this one hears it
        // arrive, so its fade starts here.
        if let Some(left) = self.hovered.replace(spot) {
            self.settle(left, cx);
        }
        cx.notify();
    }

    /// Starts the fade of a spot the pointer has left, and forgets the spot once it is over.
    fn settle(&mut self, spot: Warm, cx: &mut Context<Self>) {
        self.fading = Some(spot);
        self.since = Instant::now();
        self.linger = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ui::dim_span()).await;
            this.update(cx, |this, cx| {
                if this.fading != Some(spot) {
                    return;
                }
                this.fading = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn verses(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let playback = self.playback.read(cx);
        let (position, singing) = match playback.steered(cx) {
            Some(remote) => (remote.state.live_position(), remote.state.playing),
            None => (
                playback.live_position(),
                matches!(playback.state(), PlaybackState::Playing),
            ),
        };
        let lyrics = self.lyrics.read(cx);
        let state = lyrics.state().clone();
        let shown = lyrics.current().is_some();
        let mirrored = lyrics
            .current()
            .is_some_and(|hit| reads_right_to_left(&hit.lyrics));
        let lines = match (&state, lyrics.current().map(|hit| &hit.lyrics)) {
            (LyricsState::Ready, Some(music::Lyrics::Synced { lines })) => Some(lines.clone()),
            _ => None,
        };
        if let Some(hit) = lyrics.current() {
            let language = i18n::language();
            let fresh = self.credit.as_ref().is_some_and(|credit| {
                credit.source == hit.source
                    && credit.writers == hit.writers
                    && credit.attribution == hit.attribution
                    && credit.language == language
            });
            if !fresh {
                self.credit = Some(Credit::new(hit, language));
            }
        }
        let following =
            (self.verse_of.as_ref() != lyrics.following()).then(|| lyrics.following().cloned());
        let take = (lyrics.revision(), lyrics.decoration());
        // Rows are cached by their look, which has no room for text. Either counter moving makes
        // the sum move, as neither goes back, so a row drawn from older lyrics never replays.
        let look_take = take.0.wrapping_add(take.1);
        let settings = self.settings.read(cx);
        let karaoke_effects = settings.karaoke_lyrics() && effects();
        let romanization_scripts = settings
            .romanized_lyrics()
            .then(|| settings.romanization_scripts());
        let translated = settings.translated_lyrics();
        let line_order = settings.lyrics_line_order();
        let retoggled = std::mem::replace(&mut self.showed_translations, translated) != translated
            || std::mem::replace(&mut self.showed_line_order, line_order) != line_order;
        let mut retranslated = false;
        let scale = match self.panel.titled {
            true => settings.panel_lyrics_scale(),
            false => {
                settings.fullscreen_lyrics_scale() * lyrics_frame_scale(window.viewport_size())
            }
        };
        let (verse, lane_size) = verse_sizes(self.panel.titled, scale, &theme);
        let pace = match &lines {
            Some(lines) => self.song_pace(lines),
            None => f32::INFINITY,
        };
        let line_height = active_verse_size(verse) * ui::LEADING;
        let phrase_gap = verse_gap(verse);
        let sung = Sung {
            karaoke: karaoke_effects,
            lane: lane_size,
            scripts: romanization_scripts,
            translated,
            line_order,
            theme,
            karaoke_tint: theme.foreground,
            rise: px(0.),
            rise_steps: 1.,
            swell: false,
            off_grid: false,
            glow: effects() && theme.foreground.l > 0.5,
            pace,
            fit: 1.,
            size: active_verse_size(verse),
            verse,
            mirrored,
        };

        if let Some(following) = following {
            self.verse_of = following;
            self.verse_take = take;
            self.readings = readings(lines.as_deref());
            self.rewritten.clear();
            self.forget_verse();
            self.anchor_verse();
            let scroll = self.verse_bar.read(cx).scroll().clone();
            scroll.set_offset(gpui::point(scroll.offset().x, px(0.)));
            self.verse_bar
                .update(cx, |bar, _| bar.remember_offset(scroll.offset().y));
        } else if reanchors(self.verse_take, take) {
            self.verse_take = take;
            let readings = readings(lines.as_deref());
            // Nothing was on screen before, so there is no change to play: the
            // sheet is simply put up.
            self.rewritten = match self.showed {
                true => rewritten(&self.readings, &readings),
                false => HashSet::new(),
            };
            // Synced lyrics on screen keep their rows where they stood, so the lines the new ones
            // read the same stay as sharp as they were rather than hazing as not laid out.
            let kept = self.showed && !self.readings.is_empty();
            self.readings = readings;
            self.resolved = Instant::now();
            // New lyrics for the same song keep a break that plays on through them, and see out
            // one the song just left, now before whichever of their lines starts as it ended.
            let (seen, unlaid) = (self.break_seen, self.unlaid);
            let cut = self.break_cut.take().and_then(|(mut stand, at)| {
                let lines = lines.as_deref().unwrap_or_default();
                stand.line = (0..lines.len()).find(|&index| {
                    lines[index].start.abs_diff(stand.span.end) <= BREAK_SAME
                        && instrumental_gap_before(lines, index) >= INSTRUMENTAL_BREAK
                })?;
                Some((stand, at))
            });
            self.forget_verse();
            self.break_seen = seen;
            self.break_cut = cut;
            if kept {
                self.unlaid = unlaid;
            }
            self.adopting = self.showed;
            self.anchor_verse();
        } else if self.verse_take != take || retoggled {
            // A translation changes how tall the rows are and nothing else, so the sheet is
            // measured again where it stands, as a new width does.
            self.verse_take = take;
            self.forget_measurements();
            self.reflowed = true;
            retranslated = true;
            if self.pinned {
                self.aiming = true;
            }
            window.request_animation_frame();
        }
        self.showed = shown;

        let empty = |key: &'static str| {
            Label::new(i18n::lookup(key, None))
                .vacant()
                .spoken(key)
                .flex_1()
                .into_any_element()
        };

        // aim before reading
        if let Some(lines) = &lines {
            let live = active_lyrics_row(lines, position);
            let focus = match self.pinning {
                Some(row) if Some(row) != live => Some(row),
                _ => {
                    self.pinning = None;
                    live
                }
            };
            self.pin_verse(focus, window, cx);
        }
        let plain = state == LyricsState::Ready
            && matches!(
                self.lyrics.read(cx).current().map(|hit| &hit.lyrics),
                Some(music::Lyrics::Plain { .. })
            );
        match plain && self.settings.read(cx).scroll_plain_lyrics() {
            true => self.scroll_plain(position, singing, window, cx),
            false if lines.is_none() => {
                self.anchor_verse();
                self.nudges = self.verse_bar.read(cx).nudges();
            }
            false => {}
        }

        let verse_pad = verse * VERSE_SIDE_PADDING;
        let sheet_padding = theme.metrics.pad * 0.75;
        let wrap_size = active_verse_size(verse);
        let bar = self.verse_bar.read(cx);
        let (scroll, nudges, presentation) =
            (bar.scroll().clone(), bar.nudges(), bar.presentation().y);
        let animations = ui::motion::animates(cx);
        if !animations {
            self.drifts.clear();
        }
        let drag = match (lines.is_some(), animations) {
            (true, true) => self.lagged(&scroll, presentation, verse, nudges),
            _ => Drag::default(),
        };
        let row_width = scroll.bounds().size.width - sheet_padding * 2.;
        // Both voices and wrapped phrases share the same inset from either panel edge.
        let wrap_width = (row_width - verse_pad * 2.).max(Pixels::ZERO);
        let wrap_font = window.text_style().font();
        let rewrapped = self.wrapped_at.as_ref().is_none_or(|(width, size, font)| {
            (*width, *size) != (wrap_width, wrap_size) || *font != wrap_font
        });
        if rewrapped {
            self.wrapped_at = Some((wrap_width, wrap_size, wrap_font));
            self.forget_measurements();
            self.reflowed = true;
            // The hold keeps the followed line where it stood while the rows take their new
            // heights, so the sheet only aims again, for when the end of the sheet moved it.
            if self.pinned {
                self.aiming = true;
            }
            window.request_animation_frame();
        }

        let layout = SheetLayout {
            viewport: window.viewport_size(),
            width: scroll.bounds().size.width,
            verse,
            lane: lane_size,
            scripts: romanization_scripts,
            translated,
            line_order,
            rem: window.rem_size(),
            scale: window.scale_factor(),
            font: font_key(self.settings.read(cx).font()),
        };
        let laid = self.laid.replace(false);
        let measured = laid && self.sheet_layout == Some(layout);
        self.unlaid &= !laid;
        let slots = std::mem::take(&mut self.row_slots);
        let laid_rows = LaidRows::new(&scroll, self.unlaid, &slots);
        // a lane under a backing vocal grows or shrinks with the romanization and translation
        let relaned = self.sheet_layout.is_some_and(|then| {
            (then.scripts, then.translated) != (layout.scripts, layout.translated)
        });
        if relaned {
            self.lane_rooms.clear();
        }
        self.sheet_layout = Some(layout);
        std::mem::swap(&mut self.settled, &mut self.was_settled);
        self.settled.clear();

        let mut drifting = false;
        // The rows of a synced sheet, which its body builds.
        let mut items: Vec<Item> = Vec::new();
        let mut body = match (&lines, &state) {
            (Some(lines), _) => {
                let active_line = sung_line(lines, position);
                if singing
                    && karaoke_effects
                    && lines.iter().enumerate().any(|(index, line)| {
                        line.worded()
                            && primary_karaoke_visible(line, Some(index) == active_line, position)
                    })
                {
                    self.keep_moving(window, cx);
                }
                if std::mem::take(&mut self.adopting) {
                    self.previous_active_line = active_line;
                }
                if self.previous_active_line != active_line {
                    if self.previous_active_line.is_some() {
                        self.departing_line = self.previous_active_line;
                        self.departure = self.departure.wrapping_add(1);
                        self.departed = Instant::now();
                    }
                    if active_line.is_some() {
                        self.arrival = self.arrival.wrapping_add(1);
                        self.arrived = Instant::now();
                    }
                    self.previous_active_line = active_line;
                }
                if self.departing_line.is_some() && self.departed.elapsed() >= Motion::Base.span() {
                    self.departing_line = None;
                }
                let instrumental_line = active_instrumental(lines, position);
                let break_end = instrumental_line.map(|line| lines[line].start);
                let same_break =
                    |end: Duration| break_end.is_some_and(|now| now.abs_diff(end) <= BREAK_SAME);
                // A break that stops playing takes its room with it and moves the lines after it,
                // so a line aimed at while it still stood, as a click is before its seek lands,
                // is aimed at again.
                if self.pinned && self.break_seen.is_some_and(|(end, _)| !same_break(end)) {
                    self.aiming = true;
                    window.request_animation_frame();
                }
                // A break the song leaves before its end, as a seek away from it does, sees its
                // dots out rather than dropping them.
                if let Some(stand) = self.break_stand.take()
                    && animations
                    && instrumental_line != Some(stand.line)
                    && stand.left_early(position, singing)
                    && !stand.cut(Duration::ZERO).over()
                {
                    self.break_cut = Some((stand, Instant::now()));
                }
                // with motion turned down the dots of a break left early are simply gone
                if !animations {
                    self.break_cut = None;
                }
                self.break_closing = None;
                self.break_seen = match (break_end, self.break_seen) {
                    (Some(now), Some((end, at))) if same_break(end) => Some((now, at)),
                    (Some(now), _) => Some((now, Instant::now())),
                    (None, _) => None,
                };
                let hazing = effects() && self.settings.read(cx).blur_lyrics() && self.pinned;
                let blur = verse * BLUR;
                let sharpen = ease_in_out(elapsed(self.since, ui::dim_span(), window));
                // with motion turned down a press is simply on or off
                let sink = match animations {
                    true => ease_in_out(elapsed(self.sank, Motion::Quick.span(), window)),
                    false => 1.,
                };
                // rows are kept and hazed down to the sheet's own foot, under a translucent bar too,
                // while the sung line is pinned within the part above it
                let full = scroll.bounds().size.height;
                let view = self.shown(scroll.bounds(), window, cx);
                if hazing && laid_rows.row(0).is_none() {
                    self.panel.remeasure.wanted.set(true);
                }
                let resolve = match animations && !self.rewritten.is_empty() {
                    true => ramp(self.resolved, window),
                    false => 1.,
                };
                if resolve >= 1. {
                    self.rewritten.clear();
                }

                for (index, line) in lines.iter().enumerate() {
                    let gap = instrumental_gap_before(lines, index);
                    let instrumental_start = line.start.saturating_sub(gap);
                    // whatever the pointer rests on comes back into focus
                    let clearing = |touch: Touch, depth: f32| match (touch.waking, touch.settling) {
                        (true, _) => 0.,
                        (false, true) => depth * sharpen,
                        (false, false) => depth,
                    };
                    if gap >= INSTRUMENTAL_BREAK {
                        let notes_touch = self.touch(Warm::Break(index), sharpen, sink);
                        let notes_row = items.len();
                        self.settled.push(false);
                        let seen = self
                            .break_seen
                            .filter(|_| instrumental_line == Some(index))
                            .map(|(_, at)| at.elapsed());
                        let span = instrumental_start..line.start;
                        let interlude = match seen {
                            Some(seen) => {
                                let shown = seen.min(position.saturating_sub(instrumental_start));
                                self.break_stand = Some(Stand {
                                    line: index,
                                    span: span.clone(),
                                    position,
                                    shown,
                                    drawn: Instant::now(),
                                });
                                // the dots fill with the song as a sung word does, at its pace
                                if singing {
                                    self.keep_moving(window, cx);
                                } else if animations && seen < Interlude::ENTRANCE {
                                    window.request_animation_frame();
                                }
                                Some(Interlude {
                                    span,
                                    position,
                                    shown,
                                    moving: animations,
                                    cut: None,
                                })
                            }
                            None => {
                                let cut = (self.break_cut.as_ref())
                                    .filter(|(stand, _)| stand.line == index)
                                    .map(|(stand, at)| stand.cut(at.elapsed()));
                                match cut {
                                    Some(cut) if cut.over() => {
                                        self.break_cut = None;
                                        None
                                    }
                                    Some(cut) => {
                                        window.request_animation_frame();
                                        Some(cut)
                                    }
                                    None => None,
                                }
                            }
                        };
                        match interlude {
                            // A break takes no room until it plays, so the sheet reads as the
                            // lyrics alone.
                            None => {
                                self.drifts.remove(&notes_row);
                                // the row is gone, so it never hears the pointer leave
                                if self.over == Some(Warm::Break(index)) {
                                    self.over = None;
                                }
                                if self.hovered == Some(Warm::Break(index)) {
                                    self.hovered = None;
                                }
                                items.push(Item::Folded);
                            }
                            Some(interlude) => {
                                let open = interlude.open();
                                let notes_along = laid_rows.along(notes_row, view, drag.downward);
                                let notes_drift = self.dragged(notes_row, notes_along, drag);
                                drifting |= notes_drift.is_some();
                                let notes_translation =
                                    presentation + notes_drift.unwrap_or_default();
                                // What the row and the gap under it take from the sheet.
                                let whole = line_height + verse * VERSE_PADDING * 2. + phrase_gap;
                                if interlude.cut.is_some() {
                                    self.break_closing = Some((notes_row, whole * open));
                                }
                                items.push(Item::Break(BreakItem {
                                    index,
                                    row: notes_row,
                                    at: instrumental_start,
                                    room: (whole - phrase_gap) * open,
                                    shut: phrase_gap * (1. - open),
                                    mirrored: sung.mirrored,
                                    glow: sung.glow,
                                    interlude,
                                    touch: notes_touch,
                                    translation: notes_translation,
                                }));
                            }
                        }
                    }

                    let row = items.len();
                    let along = laid_rows.along(row, view, drag.downward);
                    let drift = self.dragged(row, along, drag);
                    drifting |= drift.is_some();
                    let translation = presentation + drift.unwrap_or_default();
                    let active = Some(index) == active_line;
                    let departing = Some(index) == self.departing_line;
                    let karaoke = karaoke_effects
                        && line.worded()
                        && primary_karaoke_visible(line, active, position);
                    let layers = ordered_layers(
                        &line.text,
                        line.words.as_deref(),
                        &line.romanized,
                        &line.translated,
                        romanization_scripts,
                        translated,
                        line_order,
                    );
                    let top = &layers[0];
                    let top_worded = top.words.as_ref().is_some_and(|words| !words.is_empty());
                    let primary_karaoke = karaoke && top_worded;
                    let any_layer_karaoke = karaoke
                        && layers.iter().any(|layer| {
                            layer.words.as_ref().is_some_and(|words| !words.is_empty())
                        });
                    if let std::collections::hash_map::Entry::Vacant(slot) =
                        self.lyrics_wraps.entry(index)
                    {
                        let parts = lyrics_parts(&top.text, top.words.as_deref());
                        if let Some(wrapped) =
                            lyrics_wrap_rows(&parts, wrap_size, wrap_width, window)
                        {
                            slot.insert(wrapped);
                        }
                    }
                    // A settled row far off screen is only a spacer of the height it had last frame,
                    // which is the height it would have now.
                    let settled =
                        !active && !departing && !karaoke && !self.handled(Warm::Verse(index));
                    let spared = (measured && settled && self.was_settled.get(row) == Some(&true))
                        .then(|| laid_rows.place(row, view, translation))
                        .flatten()
                        .filter(|place| {
                            place.top + place.height < -full * SPARE_MARGIN
                                || place.top > full * (1. + SPARE_MARGIN)
                        });
                    self.settled.push(settled);
                    if let Some(place) = spared {
                        items.push(Item::Spare(place.height));
                        continue;
                    }
                    let verse_touch = self.touch(Warm::Verse(index), sharpen, sink);
                    let line_has_ended = active_line.is_some_and(|active| index < active)
                        || line_has_passed(line, position);
                    let worded = karaoke_effects && line.worded() && top_worded;
                    let shade = |singing: bool| match (singing, line_has_ended) {
                        (true, _) if worded => quiet(&theme),
                        (true, _) => theme.foreground,
                        (false, true) => quiet(&theme).opacity(PAST),
                        (false, false) => quiet(&theme).opacity(AHEAD),
                    };
                    let tint = shade(Some(index) == active_line);

                    let dimming = (animations && departing).then_some(self.departure);
                    let growing =
                        animations && active && self.arrived.elapsed() < Motion::Base.span();
                    let shrinking = dimming.is_some();
                    let active_size = active_verse_size(verse);
                    // A verse growing into the lead or shrinking out of it is drawn as text at
                    // each size in between rather than scaled as a layer, which would soften it
                    // and then snap sharp once the layer is gone. Both ways land on the exact
                    // size the verse rests at.
                    let size = match (growing, shrinking && !active) {
                        (true, _) => {
                            verse + stepped_size((active_size - verse) * ramp(self.arrived, window))
                        }
                        (_, true) => {
                            verse
                                + stepped_size(
                                    (active_size - verse) * (1. - ramp(self.departed, window)),
                                )
                        }
                        _ if active => active_size,
                        _ => verse,
                    };
                    // A risen letter keeps its height until the verse is left behind or its last
                    // word has rung out, whichever comes later, and then settles with the line.
                    let rung_out = own_sung_end(line).map_or(1., |end| {
                        progress_between(end, end + Motion::Control.span(), position)
                    });
                    let leaving = match shrinking {
                        true => 1. - ramp(self.departed, window),
                        false => 0.,
                    };
                    let settle = match active {
                        true => 1.,
                        false => (1. - ease_out_cubic(rung_out)).max(leaving),
                    };
                    let sung_through = own_sung_end(line).is_some_and(|end| position >= end);
                    let rise = match animations && worded && (primary_karaoke || sung_through) {
                        true => letter_rise(verse, window.scale_factor()) * settle,
                        false => px(0.),
                    };
                    let paint = match (growing, shrinking) {
                        (true, _) => mix(shade(false), tint, ramp(self.arrived, window)),
                        (_, true) => mix(shade(true), tint, ramp(self.departed, window)),
                        _ => tint,
                    };
                    let sung = Sung {
                        karaoke_tint: karaoke_tint(line, active, position, &theme),
                        rise,
                        swell: animations && worded,
                        off_grid: animations && worded,
                        fit: size / active_size,
                        size,
                        rise_steps: (rise.as_f32() * window.scale_factor() / RISE_STEP)
                            .ceil()
                            .max(1.),
                        ..sung
                    };

                    let fade = match (line.secondary.is_empty(), active, departing) {
                        (true, _, _) => None,
                        (_, true, _) => Some(("lane-in", self.arrival, growing)),
                        (_, _, true) => Some(("lane-out", self.departure, animations)),
                        _ => None,
                    };
                    let softness = match hazing && Some(index) != active_line {
                        true => clearing(
                            verse_touch,
                            laid_rows.softness(row, view, blur, translation),
                        ),
                        false => 0.,
                    };
                    let row_blur = match background_line_singing(line, active, position) {
                        true => BACKGROUND_SINGING_BLUR,
                        false => blur,
                    };
                    let traded = index
                        .checked_sub(1)
                        .is_some_and(|previous| lines[previous].voice != line.voice);
                    // A line a better sheet rewrote fades in out of a blur, which clears as it does.
                    let shown = match self.rewritten.contains(&index) {
                        true => resolve,
                        false => 1.,
                    };
                    let look = RowLook {
                        index,
                        row,
                        take: look_take,
                        active,
                        growing,
                        shrinking,
                        dimming,
                        line_has_ended,
                        primary_karaoke,
                        size,
                        tint,
                        paint,
                        sung,
                        touch: verse_touch,
                        fade,
                        softness,
                        row_blur,
                        shown,
                        position: (any_layer_karaoke || fade.is_some()).then_some(position),
                        verse,
                        lane_size,
                        line_height,
                        wrap_width,
                        verse_pad,
                        scripts: romanization_scripts,
                    };
                    // A settled row that stood still last frame replays what it drew then, at
                    // the height it was laid out at.
                    let still = settled
                        && measured
                        && !traded
                        && translation == px(0.)
                        && self.was_settled.get(row) == Some(&true)
                        && look.position.is_none()
                        && verse_touch == Touch::default();
                    let height = still
                        .then(|| laid_rows.row(row))
                        .flatten()
                        .map(|bounds| bounds.size.height);
                    // A sung row standing still, laid out last frame at the size it has now, with
                    // the same lanes and with nothing of it animating then, redraws alone as the
                    // song moves while the body around it replays.
                    let laid_alike = self.body.as_ref().is_some_and(|body| {
                        matches!(
                            body.rows.get(row),
                            Some(Item::Verse(was))
                                if was.look.index == index
                                    && was.look.size == look.size
                                    && !was.look.growing
                                    && !was.look.shrinking
                                    && was.look.fade.is_none_or(|(_, _, animated)| !animated)
                                    && was.look.fade.is_some() == look.fade.is_some()
                        )
                    });
                    let live_height = (look.position.is_some()
                        && measured
                        && laid_alike
                        && !traded
                        && translation == px(0.)
                        && !look.growing
                        && !look.shrinking
                        && look.fade.is_none_or(|(_, _, animated)| !animated)
                        && verse_touch == Touch::default())
                    .then(|| laid_rows.row(row))
                    .flatten()
                    .map(|bounds| bounds.size.height);
                    items.push(Item::Verse(Box::new(VerseItem {
                        look,
                        translation,
                        traded,
                        height: live_height.or(height),
                        live: live_height.is_some(),
                    })));
                }

                Placed::new(phrase_gap, window)
            }
            (None, LyricsState::Ready) => {
                match self.lyrics.read(cx).current().map(|hit| &hit.lyrics) {
                    Some(music::Lyrics::Plain {
                        text,
                        romanized,
                        translated: translation,
                    }) => {
                        let romanized = selected_romanization(romanized, romanization_scripts);
                        let translation = selected_translation(translation, translated);
                        let plain =
                            plain_lyrics(text, romanized, translation, wrap_width, &sung, window);
                        Placed::alone(plain.px(verse_pad).into_any_element(), window)
                    }
                    _ => Placed::alone(wordless("lyrics-missing", "icons/mic-off.svg"), window),
                }
            }
            (None, LyricsState::Idle) => Placed::alone(empty("lyrics-idle"), window),
            (None, LyricsState::Loading) => Placed::alone(empty("lyrics-loading"), window),
            (None, LyricsState::Instrumental) => Placed::alone(
                wordless("lyrics-instrumental", "icons/audio-lines.svg"),
                window,
            ),
            (None, LyricsState::Missing) => {
                Placed::alone(wordless("lyrics-missing", "icons/mic-off.svg"), window)
            }
            (None, LyricsState::Failed(reason)) => {
                match Network::lost(cx) || music::trouble::offline(reason) {
                    true => {
                        Placed::alone(wordless("trouble-offline", "icons/wifi-off.svg"), window)
                    }
                    false => Placed::alone(empty("lyrics-failed"), window),
                }
            }
        };

        if state == LyricsState::Ready
            && shown
            && let Some(Credit {
                from,
                link,
                submitter,
                by,
                ..
            }) = &self.credit
        {
            let (from, link, submitter, by) =
                (from.clone(), link.clone(), submitter.clone(), by.clone());
            let credit = match lines.is_some() {
                true => items.len(),
                false => body.row(),
            };
            let along = laid_rows.along(credit, scroll.bounds(), drag.downward);
            let drift = self.dragged(credit, along, drag);
            drifting |= drift.is_some();
            let translation = match lines.is_some() {
                true => presentation + drift.unwrap_or_default(),
                false => px(0.),
            };
            let item = CreditItem {
                from,
                link,
                submitter,
                by,
                translation,
            };
            match lines.is_some() {
                true => items.push(Item::Credit(item)),
                false => body.push(Self::credit_note(&item, verse_pad, &theme, window)),
            }
        }
        if drifting {
            window.request_animation_frame();
        }
        self.word_views.finish();

        let (over, under) = match &lines {
            Some(lines) => self.verse_slack(lyric_row_count(lines), &slots, window, cx),
            None => (px(REST), px(REST)),
        };
        // A sheet following the sung line holds that line in place when it reflows, in the same
        // frame, and a sheet the listener scrolled holds its top.
        let kept = self.followed.filter(|_| self.pinned && lines.is_some());
        let look = ScrollerLook {
            synced: lines.is_some(),
            shown,
            over,
            under,
            kept,
            hold: !self.pinned || kept.is_some(),
            rewrapped: rewrapped || retranslated,
            bottom_inset: self.panel.bottom(cx),
            bar_clearance: self.panel.bar_clearance,
            gap: phrase_gap,
            padding: sheet_padding,
            verse,
        };
        if lines.is_some() {
            // The body builds the rows, and puts in the slots it built them in.
            self.row_slots = slots;
            let bar = self.verse_bar.read(cx);
            let moving = drifting || rewrapped || self.aiming || bar.gliding();
            let scroll = (scroll.offset(), scroll.max_offset().y, bar.presentation());
            return self.plan_body(items, look, scroll, moving, window, cx);
        }
        self.body = None;
        self.live_rows.clear();
        self.verse_rows.finish();
        let body = body.finish();
        self.row_slots = body.slots;
        self.scroller(body.children, body.keys, look, cx)
    }

    /// Settles what the body of a synced sheet holds this frame and answers the body. It replays
    /// when nothing but its sung rows changed since it last drew, and those redraw alone.
    fn plan_body(
        &mut self,
        rows: Vec<Item>,
        scroller: ScrollerLook,
        scroll: (gpui::Point<Pixels>, Pixels, gpui::Point<Pixels>),
        moving: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let plan = BodyPlan {
            rows,
            scroller,
            scroll,
            moving,
        };
        let mut stale = self.body.as_ref().is_none_or(|was| !was.alike(&plan));
        let sheet = cx.entity().downgrade();
        let mut live = HashMap::new();
        for item in &plan.rows {
            let Item::Verse(verse) = item else {
                continue;
            };
            if !verse.live {
                continue;
            }
            let index = verse.look.index;
            let view = self
                .live_rows
                .remove(&index)
                .unwrap_or_else(|| cx.new(|_| VerseRow::new(sheet.clone(), &verse.look)));
            let changed = view.update(cx, |row, _| row.set_look(&verse.look));
            if changed && !stale && !window.redraw_island_now(view.entity_id()) {
                stale = true;
            }
            live.insert(index, view);
        }
        self.live_rows = live;
        self.body = Some(plan);
        self.body_view
            .clone()
            .cached(StyleRefinement::default().relative().size_full().min_h_0())
            .stale(stale)
            .into_any_element()
    }

    /// Builds the scroller of a synced sheet from what the sheet settled for it this frame.
    pub(super) fn build_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(plan) = self.body.clone() else {
            return gpui::Empty.into_any_element();
        };
        let theme = *cx.theme();
        let sheet = cx.entity().downgrade();
        let look = plan.scroller;
        let verse_pad = look.verse * VERSE_SIDE_PADDING;
        let mut placed = Placed::new(look.gap, window);
        for item in &plan.rows {
            match item {
                Item::Spare(height) => placed.spare(*height),
                // The empty row keeps every line after it on its row number, and gives back the
                // gap the column leaves before it.
                Item::Folded => placed.push(div().flex_none().w_full().h(px(0.)).mb(-look.gap)),
                Item::Break(notes) => {
                    let notes = self.break_row(notes, look.verse, verse_pad, &theme, window, cx);
                    placed.push(notes);
                }
                Item::Verse(row) => {
                    let replayed = match (row.live, row.height) {
                        (true, Some(height)) => self.live_rows.get(&row.look.index).map(|view| {
                            let fresh = view.read(cx).fresh();
                            view.clone()
                                .cached(StyleRefinement::default().flex_none().w_full().h(height))
                                .island()
                                .stale(fresh)
                                .into_any_element()
                        }),
                        (false, Some(height)) => {
                            self.verse_rows.place(&row.look, height, sheet.clone(), cx)
                        }
                        _ => None,
                    };
                    let element = match replayed {
                        Some(element) => element,
                        None => {
                            let verse_line = self
                                .verse_line(&row.look, window, cx)
                                .when(row.traded, |this| this.mt(look.gap * 0.5));
                            adrift(verse_line, row.translation, row.traded, window)
                        }
                    };
                    placed.push(element);
                }
                Item::Credit(credit) => {
                    placed.push(Self::credit_note(credit, verse_pad, &theme, window))
                }
            }
        }
        self.verse_rows.finish();
        let body = placed.finish();
        self.row_slots = body.slots;
        self.scroller(body.children, body.keys, look, cx)
    }

    /// The dots of the melody break `notes` describes, under a verse of size `verse`.
    fn break_row(
        &self,
        notes: &BreakItem,
        verse: Pixels,
        verse_pad: Pixels,
        theme: &ui::Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Like a verse, the hover tint sits on the dots so it ends where they do.
        let glyphs = notes
            .interlude
            .dots(verse, notes.room, notes.mirrored, notes.glow, window, theme)
            .px(verse_pad)
            .rounded(theme.radius)
            .when(notes.touch.warmth > 0., |this| {
                this.bg(theme.table_hover.opacity(notes.touch.warmth))
            });
        let element = Self::spot(Warm::Break(notes.index), notes.row, notes.at, cx)
            .aria_label(t!("lyrics-instrumental-break"))
            .aria_selected(notes.interlude.cut.is_none())
            .when(notes.mirrored, |this| this.justify_end())
            .child(glyphs)
            .when(notes.touch.depth > 0., |this| {
                this.layer_scale(1. - (1. - PRESSED) * notes.touch.depth)
            });
        // The gap below the row closes with it, here on the scroller's own child where the column
        // lays it out.
        div()
            .flex_none()
            .w_full()
            .mb(-notes.shut)
            .child(adrift(element, notes.translation, false, window))
            .into_any_element()
    }

    /// The credit under the lines of a sheet.
    fn credit_note(
        credit: &CreditItem,
        verse_pad: Pixels,
        theme: &ui::Theme,
        window: &Window,
    ) -> AnyElement {
        let CreditItem {
            from,
            link,
            submitter,
            by,
            ..
        } = credit.clone();
        let note = div()
            .w_full()
            .px(verse_pad)
            .pt_2()
            .flex()
            .flex_col()
            .text_size(theme.text(Text::Small))
            .text_color(quiet(theme))
            .child(match link {
                Some(url) => credit_link("lyrics-credit-link", from, url),
                None => Label::new(from)
                    .spoken("lyrics-credit-source")
                    .into_any_element(),
            })
            .children(
                submitter.map(|(name, url)| credit_link("lyrics-credit-submitter", name, url)),
            )
            .children(by.map(|by| Label::new(by).spoken("lyrics-credit-writers")));
        adrift(note, credit.translation, false, window)
    }

    /// The scroller of a sheet around `children`, set up as `look` says.
    fn scroller(
        &self,
        children: Vec<AnyElement>,
        keys: Vec<usize>,
        look: ScrollerLook,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ScrollerLook {
            synced,
            shown,
            over,
            under,
            kept,
            hold,
            rewrapped,
            bottom_inset,
            bar_clearance,
            gap,
            padding,
            verse,
        } = look;
        let sheet = Scroller::new("lyrics", &self.verse_bar)
            .hold_while(hold)
            .keep(kept)
            .keys(keys)
            .reflowed(rewrapped)
            .bottom_inset(bottom_inset)
            .bar_bottom(bar_clearance)
            .when(synced, Scroller::manual_presentation)
            .when(synced, |this| {
                this.capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if event.button == gpui::MouseButton::Left {
                        this.release_verse(cx);
                    }
                }))
                .on_mouse_up_out(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.release_verse(cx)),
                )
            })
            .flex()
            .flex_col()
            .items_center()
            .when(shown, |this| this.items_start())
            .gap(gap)
            .flex_1()
            .min_h_0()
            .px(padding)
            .pt(over)
            .pb(under)
            .when(effects(), |this| {
                let fade = verse * VERSE_FADE;
                this.fade_edges(fade, fade)
            })
            .children(children);

        sheet.into_any_element()
    }

    /// The row of the synced line `look` describes, drawn inline or by its [`VerseRow`]. It
    /// reads the line from the lyrics on show, which a look only ever describes for the sheet
    /// it was made for.
    pub(super) fn verse_line(
        &mut self,
        look: &RowLook,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let RowLook {
            index,
            row,
            active,
            growing,
            shrinking,
            dimming,
            line_has_ended,
            primary_karaoke,
            size,
            tint,
            paint,
            sung,
            touch,
            fade,
            softness,
            row_blur,
            shown,
            position,
            verse,
            lane_size,
            line_height,
            wrap_width,
            verse_pad,
            scripts,
            ..
        } = *look;
        let lines = match self.lyrics.read(cx).current().map(|hit| &hit.lyrics) {
            Some(music::Lyrics::Synced { lines }) if index < lines.len() => lines.clone(),
            _ => return div().id(("verse", index)),
        };
        let line = &lines[index];
        let theme = sung.theme;
        let position = position.unwrap_or_default();
        let layers = ordered_layers(
            &line.text,
            line.words.as_deref(),
            &line.romanized,
            &line.translated,
            scripts,
            sung.translated,
            sung.line_order,
        );
        let top = &layers[0];
        let wrapped = self.lyrics_wraps.get(&index);
        let primary = match (primary_karaoke, top.words.as_deref(), wrapped) {
            (true, Some(words), Some(plan)) => karaoke_lane(
                plan,
                line.start,
                words,
                position,
                line.voice,
                &sung,
                Some(&mut Words {
                    views: &mut self.word_views,
                    verse: index,
                    cx,
                }),
            )
            .into_any_element(),
            (_, _, Some(plan)) => {
                fixed_lyrics_lane(&plan.text, line.voice, &sung).into_any_element()
            }
            _ => div()
                .child(SharedString::from(top.text.clone()))
                .into_any_element(),
        };
        // gpui wraps a lane by assuming each glyph sits right of the one before it, which
        // right-to-left text breaks, so such a lane is measured here
        let lanes = fade.map(|(tag, take, animated)| {
            let room = *self.lane_rooms.entry(index).or_insert_with(|| {
                lanes_room(
                    &line.secondary,
                    scripts,
                    sung.translated,
                    lane_size,
                    line_height,
                    wrap_width,
                    window,
                )
            });
            let arriving = tag == "lane-in";
            let group = div()
                .flex()
                .flex_col()
                .gap_1()
                .children(line.secondary.iter().map(|lane| {
                    let plan = has_right_to_left(&lane.text)
                        .then(|| {
                            let parts = lyrics_parts(&lane.text, lane.words.as_deref());
                            lyrics_wrap_rows(&parts, lane_size, wrap_width, window)
                        })
                        .flatten();
                    let sung_by_end = line.sung_end().is_some_and(|end| end >= lane.start);
                    secondary_lyrics_lane(
                        lane,
                        plan.as_ref(),
                        line_has_ended,
                        position,
                        dimming.filter(|_| sung_by_end),
                        line.voice,
                        &sung,
                    )
                }));
            match animated {
                true => group
                    .overflow_hidden()
                    .with_animation(
                        (tag, take as usize),
                        Animation::new(Motion::Base.span()).with_easing(ease_in_out),
                        move |this, t| {
                            let shown = match arriving {
                                true => t,
                                false => 1. - t,
                            };
                            this.opacity(shown).max_h(room * shown)
                        },
                    )
                    .into_any_element(),
                false => group.into_any_element(),
            }
        });
        let secondary_karaoke =
            sung.karaoke && line.worded() && primary_karaoke_visible(line, active, position);
        // secondary layers and backing vocals under the top line are read after it
        let lanes_spoken = layers[1..]
            .iter()
            .map(|layer| layer.text.as_str())
            .chain(line.secondary.iter().map(|lane| lane.text.as_str()))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        // The hover tint sits on the content rather than the row, so a one-row verse ends it
        // where the words do. A wrapped verse spans the row instead of ending at its longest row.
        let spans_row = wrapped.is_some_and(|plan| plan.text.len() > 1);
        let content = div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .px(verse_pad)
            .when(spans_row, |this| this.w_full())
            .py(verse * VERSE_PADDING)
            .rounded(theme.radius)
            .when(touch.warmth > 0., |this| {
                this.bg(theme.table_hover.opacity(touch.warmth))
            })
            .when(hugs_end(line.voice, sung.mirrored), |this| {
                this.items_end().text_right()
            })
            .child(primary)
            .children(layers[1..].iter().map(|layer| {
                secondary_layer_element(
                    layer,
                    line.start,
                    secondary_karaoke,
                    position,
                    line.voice,
                    &sung,
                )
            }))
            .children(lanes)
            .when(touch.depth > 0., |this| {
                this.layer_scale(1. - (1. - PRESSED) * touch.depth)
            })
            .when(shown < 1., |this| this.opacity(shown));

        Self::spot(Warm::Verse(index), row, line.start, cx)
            .aria_label(SharedString::from(top.text.clone()))
            .when(!lanes_spoken.is_empty(), |this| {
                this.aria_description(SharedString::from(lanes_spoken))
            })
            .when(active, |this| this.aria_selected(true))
            .aria_position_in_set(index + 1)
            .aria_size_of_set(lines.len())
            .when(hugs_end(line.voice, sung.mirrored), |this| {
                this.justify_end()
            })
            .text_size(verse)
            .line_height(line_height)
            .text_color(tint)
            .font_weight(FontWeight::SEMIBOLD)
            .child(content)
            .haze(
                softness,
                stepped(row_blur * softness + verse * RESOLVE_BLUR * (1. - shown)),
            )
            .when(growing || shrinking || active, |this| {
                this.text_size(size).text_color(paint)
            })
    }

    /// An empty element that marks the sheet as laid out once the frame it renders in has been.
    fn witness(&self) -> impl IntoElement {
        let laid = self.laid.clone();
        canvas(move |_, _, _| laid.set(true), |_, _, _, _| {})
            .absolute()
            .size_0()
    }

    /// The room above the first row and below the last, which lets the sung line stand at the
    /// pin from either end of a sheet of `count` rows laid out last frame in `slots`.
    fn verse_slack(
        &self,
        count: usize,
        slots: &[RowSlot],
        window: &Window,
        cx: &App,
    ) -> (Pixels, Pixels) {
        let scroll = self.verse_bar.read(cx).scroll().clone();
        let view = self.shown(scroll.bounds(), window, cx).size.height;
        if view <= px(0.) {
            self.panel.remeasure.wanted.set(true);
            return (px(REST), px(REST));
        }
        let tail = count
            .checked_sub(1)
            .and_then(|last| LaidRows::new(&scroll, false, slots).row(last))
            .map_or(px(0.), |item| item.size.height);

        (
            snapped((view * PIN).max(px(REST)), window),
            snapped((view * (1. - PIN) - tail).max(px(REST)), window),
        )
    }

    fn anchor_verse(&mut self) {
        self.pinned = true;
        self.aiming = false;
        self.rested = None;
        self.followed = None;
        self.nudged = None;
        self.plain_laid = false;
    }

    /// Scrolls a plain sheet along with the song, so its end comes into view `PLAIN_TAIL` before
    /// the song ends. A reader who scrolls it stops it where they left it until the follow button
    /// brings it back.
    fn scroll_plain(
        &mut self,
        position: Duration,
        singing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (_, total) = self.playback.read(cx).shown_time(cx);
        let bar = self.verse_bar.read(cx);
        let (nudges, gliding, scroll) = (bar.nudges(), bar.gliding(), bar.scroll().clone());
        let at = -(scroll.offset().y + bar.presentation().y);
        let stirred = std::mem::replace(&mut self.nudges, nudges) != nudges;
        if stirred {
            self.pinned = false;
        }
        if !self.pinned {
            return;
        }
        // A new sheet is laid out only after this frame, so its reach is read again on the next.
        if !std::mem::replace(&mut self.plain_laid, true) {
            window.request_animation_frame();
        }
        let reach = scroll.max_offset().y;
        if reach <= Pixels::ZERO || total.is_zero() {
            return;
        }
        let span = total.saturating_sub(PLAIN_TAIL);
        let along = match span.is_zero() {
            true => 1.,
            false => (position.as_secs_f32() / span.as_secs_f32()).min(1.),
        };
        if singing && along < 1. {
            self.keep_moving(window, cx);
        }
        let goal = (reach * along).clamp(Pixels::ZERO, reach);
        let gap = f32::from(goal - at).abs();
        // A glide under way keeps chasing the moving goal rather than being cut short by a step.
        let glide = (gliding || gap > PLAIN_STEP)
            && px(gap) < scroll.bounds().size.height
            && !cx.reduce_motion();
        self.verse_bar.update(cx, |bar, _| match glide {
            true => bar.aim(-goal, window),
            false if gap > 0. => bar.place_fine(-goal, window),
            false => {}
        });
    }

    /// Seeks to a verse and holds the panel on `row`, since until the clock reports the new
    /// position the old verse is still the one sung and the panel would fly off to it.
    fn seek_verse(&mut self, row: usize, position: Duration, cx: &mut Context<Self>) {
        self.pinning = Some(row);
        self.anchor_verse();
        self.playback
            .update(cx, |playback, cx| playback.seek(position, cx));
        cx.notify();
    }

    fn pin_verse(&mut self, sung: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let scroll = self.verse_bar.read(cx).scroll().clone();
        let resting = scroll.offset().y;
        let nudges = self.verse_bar.read(cx).nudges();
        // A sheet that was off screen while the song went on, behind the fullscreen player or
        // a closed sidebar, comes back to a verse far from the one it left. It is put there
        // rather than scrolled across everything in between.
        let away = self.drawn.elapsed() >= AWAY;
        self.drawn = Instant::now();
        let far =
            matches!((self.followed, sung), (Some(left), Some(now)) if left.abs_diff(now) > 1);
        if away && far {
            self.flying = false;
            self.drifts.clear();
            self.placing = true;
        }
        if self.nudges != nudges {
            self.nudges = nudges;
            self.pinned = false;
            self.flying = false;
            self.put = None;
            self.drifts.clear();
            self.nudged = Some(Instant::now());
        }
        if !self.pinned {
            self.followed = sung;
            // Keep the reader in charge for as long as they keep moving: the timer counts from the
            // last scroll, not from the first one.
            if self.rested != Some(resting) {
                self.rested = Some(resting);
                self.nudged = Some(Instant::now());
            }
            if self.nudged.is_some_and(|at| at.elapsed() >= SETTLE) {
                self.anchor_verse();
            } else {
                return;
            }
        }
        if sung.is_none() {
            return;
        }
        // The rows a verse sits among change on the very frame it starts being sung, and their
        // bounds only settle once that frame has been laid out. Aim on the next one.
        if self.followed != sung {
            self.followed = sung;
            self.aiming = true;
            window.request_animation_frame();
            return;
        }
        let laid = LaidRows::new(&scroll, false, &self.row_slots);
        let Some((row, item)) = sung.and_then(|index| Some((index, laid.row(index)?))) else {
            return;
        };
        let view = self.shown(scroll.bounds(), window, cx);
        // A break left early gives up its room as it closes, moving the lines after it, so the
        // verse is aimed at where it stands once the break has shut.
        let (closing, above) = self
            .break_closing
            .map_or((px(0.), px(0.)), |(at, closing)| {
                (
                    closing,
                    match at < row {
                        true => closing,
                        false => px(0.),
                    },
                )
            });
        // Preserve the fractional target. Spring scrolls are presented by the compositor, so the
        // text never has to walk the raster grid while the layer is settling.
        let goal = anchored_lyrics_offset(
            view.origin.y,
            item.origin.y - above,
            view.size.height,
            (scroll.max_offset().y - closing).max(px(0.)),
        );
        if !self.aiming {
            // The verse was put before its rows had their final sizes, so the place it belongs
            // has moved under it. Put it again, without dragging the rows along.
            let moved = self
                .put
                .is_some_and(|(put, at)| put == row && f32::from(goal - at).abs() > PUT_REST);
            if moved {
                self.flying = false;
                self.put = Some((row, goal));
                self.verse_bar.update(cx, |bar, _| bar.place(goal));
            }
            return;
        }
        self.aiming = false;
        self.flying = true;
        self.flew = goal <= scroll.offset().y;
        match std::mem::take(&mut self.placing) || cx.reduce_motion() {
            true => {
                self.put = Some((row, goal));
                self.verse_bar.update(cx, |bar, _| bar.place(goal));
            }
            false => {
                self.put = None;
                self.verse_bar.update(cx, |bar, _| bar.aim(goal, window));
            }
        }
    }
}

impl Render for LyricsSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.panel.remeasure.wanted.set(false);
        let verses = self.verses(window, cx).into_any_element();
        if self
            .perch_drawn
            .get()
            .is_some_and(|pinned| pinned != self.pinned)
        {
            self.perch_drawn.set(None);
            cx.emit(PerchMoved);
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .when(self.panel.titled, |this| {
                this.child(PanelHeader::new("lyrics-title"))
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(verses)
                    .child(self.witness())
                    .when(self.panel.titled, |this| this.children(self.follow(cx))),
            )
            .child(self.panel.remeasure.finish())
    }
}

/// A line of the credit that opens `url` when clicked.
fn credit_link(id: &'static str, text: SharedString, url: SharedString) -> AnyElement {
    div()
        .id(id)
        .role(Role::Link)
        .aria_label(text.clone())
        .self_start()
        .cursor_pointer()
        .hover(|style| style.underline())
        .on_click(move |_, _, cx| cx.open_url(&url))
        .child(text)
        .into_any_element()
}

/// The revision and the decoration of the lyrics a sheet was put up from.
type Take = (u64, u64);

/// Whether the lyrics moved on to other lines, which anchor the sheet again, and not only gained
/// text on the lines they had, as a translation does, which leaves the reader's scroll alone.
fn reanchors((seen, _): Take, (now, _): Take) -> bool {
    seen != now
}

/// Each line of a sheet as it [reads](reading).
fn readings(lines: Option<&[LyricsLine]>) -> Vec<String> {
    (lines.unwrap_or_default().iter())
        .map(|line| reading(&line.text))
        .collect()
}

/// A line as it reads, lowercased, its words kept apart by single spaces and only their letters
/// and digits kept, so two sources that write a line with other capitals or punctuation count as
/// reading it the same, while "a part" and "apart" do not.
fn reading(text: &str) -> String {
    text.split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The lines of `new` that do not read as a line of `old` standing in the same order, found by
/// the longest run of lines the two share in order. A line rewritten to read as another line of
/// the song, as a repeated chorus line does, still counts as rewritten.
fn rewritten(old: &[String], new: &[String]) -> HashSet<usize> {
    // shared[i][j] is how many lines `old[i..]` and `new[j..]` share in order
    let mut shared = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            shared[i][j] = match old[i] == new[j] {
                true => shared[i + 1][j + 1] + 1,
                false => shared[i + 1][j].max(shared[i][j + 1]),
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut changed = HashSet::new();
    while j < new.len() {
        if i < old.len() && old[i] == new[j] {
            i += 1;
            j += 1;
        } else if i < old.len() && shared[i + 1][j] > shared[i][j + 1] {
            i += 1;
        } else {
            changed.insert(j);
            j += 1;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| reading(line)).collect()
    }

    #[test]
    fn a_translation_alone_does_not_anchor_the_sheet_again() {
        assert!(!reanchors((3, 0), (3, 1)));
        assert!(!reanchors((3, 2), (3, 2)));
    }

    #[test]
    fn other_lines_anchor_the_sheet_again_even_with_a_translation_in_the_same_frame() {
        assert!(reanchors((3, 0), (4, 0)));
        assert!(reanchors((3, 0), (4, 1)));
    }

    #[test]
    fn reading_keeps_words_apart() {
        assert_eq!(reading("A PART!"), reading("a, part"));
        assert_ne!(
            reading("We are a part of it"),
            reading("We are apart of it")
        );
    }

    #[test]
    fn rewritten_line_reading_as_another_still_fades() {
        let changed = rewritten(
            &sheet(&["misheard", "chorus"]),
            &sheet(&["chorus", "chorus"]),
        );
        assert_eq!(changed, HashSet::from([0]));
        let changed = rewritten(
            &sheet(&["chorus", "misheard"]),
            &sheet(&["chorus", "chorus"]),
        );
        assert_eq!(changed, HashSet::from([1]));
    }

    #[test]
    fn rewritten_follows_inserted_and_dropped_lines() {
        let old = sheet(&["one", "two", "three", "four"]);
        let new = sheet(&["one", "added", "two", "four"]);
        assert_eq!(rewritten(&old, &new), HashSet::from([1]));
    }
}
