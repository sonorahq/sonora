//! The lyrics tab of the panel: how the sheet follows the song, answers the pointer and glides
//! between verses.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;

use gpui::accesskit::Role;
use gpui::{
    Animation, AnimationExt as _, App, Bounds, Context, Div, Entity, FontWeight, MouseUpEvent,
    Pixels, Render, ScrollHandle, SharedString, Size, SpringState, Task, Window, canvas, div,
    ease_in_out, px, size,
};
use i18n::t;
use music::{TrackId, Voice};
use state::{
    AppSettings, Lyrics, LyricsState, Network, Playback, PlaybackState, Queue, RomanizationScripts,
    Sonora,
};
use ui::{
    ActiveTheme as _, Button, Edge, Label, Motion, Scrollbar, Scroller, Springs, Text,
    ease_out_cubic, mix, snapped,
};

use crate::chrome::{Chrome, PlayerBar};
use crate::shared::{effects, quiet};

use super::verse::{
    Drag, Wrapped, active_instrumental, active_lyrics_row, active_verse_size, adrift,
    anchored_lyrics_offset, background_line_singing, credit_lines, fixed_lyrics_lane, font_key,
    has_right_to_left, hugs_end, instrumental_gap_before, instrumental_row, karaoke_lane,
    karaoke_tint, lag_spring, lanes_room, letter_rise, line_has_passed, lyric_row_count,
    lyrics_frame_scale, lyrics_parts, lyrics_wrap_rows, own_sung_end, pace_limit,
    primary_karaoke_visible, progress_between, ramp, reads_right_to_left, romanized_lyrics_lane,
    secondary_lane_started, secondary_lyrics_lane, selected_romanization, stepped, stepped_size,
    sung_line, verse_gap, verse_sizes, viewport_along, viewport_haze, viewport_place, wordless,
};
use super::{PanelHeader, Remeasure, bottom, raise_perch};

pub(super) const FADE: f32 = 96.;
pub(super) const REST: f32 = FADE * 0.75;
pub(super) const BLUR: f32 = 0.13;
pub(super) const BACKGROUND_SINGING_BLUR: Pixels = px(0.75);
pub(super) const VEIL: f32 = 0.3;
pub(super) const HAZE: f32 = 0.45;
pub(super) const VERSE_FADE: f32 = 1.25;
pub(super) const PAST: f32 = 0.4;
pub(super) const AHEAD: f32 = 0.6;
/// How wide the soft edge of the karaoke fill is, relative to the verse size.
pub(super) const REVEAL: f32 = 1.2;
pub(super) const ACTIVE_VERSE_GROWTH: Pixels = px(2.);
pub(super) const FULLSCREEN_VERSE_GROWTH: Pixels = px(3.);
/// Space between phrases, relative to the resting verse size.
pub(super) const VERSE_GAP: f32 = 0.6;
/// Vertical room around each phrase, relative to its resting text size.
pub(super) const VERSE_PADDING: f32 = 0.15;
/// Side room around each phrase, relative to its resting text size. It is wider than
/// `VERSE_PADDING` because the line height and the space above capitals already pad the text
/// vertically, so the two read as equal.
pub(super) const VERSE_SIDE_PADDING: f32 = 0.45;
/// How much larger than the lane text unsynced lyrics are set, while staying below a synced verse.
pub(super) const PLAIN_LYRICS_GROWTH: f32 = 1.15;
// The largest window fullscreen lyrics keep their own size in. A larger one grows them by its
// share of this one, so a verse keeps its size relative to the window.
pub(super) const LYRICS_FRAME: Size<Pixels> = size(px(1152.), px(648.));
// the most a large window grows fullscreen lyrics by
pub(super) const LYRICS_FRAME_MOST: f32 = 2.;
pub(super) const PIN: f32 = 0.3;
// how far a row falls behind, in verse sizes
pub(super) const LAG: f32 = 24.;
// never past this share
pub(super) const LAG_SHARE: f32 = 0.28;
// movement the last row skips
pub(super) const LAG_TRAIL: f32 = 0.9;
// The first row's physical spring. Rows farther along the viewport keep the same damping ratio but
// use a lower natural frequency, producing the cascading iMessage-like settle.
pub(super) const LAG_STAGGER: f32 = 0.35;
pub(super) const LAG_LEAST: Pixels = px(0.05);
pub(super) const LAG_STALL: f32 = 0.064;
/// Below this a blur is not worth a layer of its own. The smallest `HAZE_STEP` falls under it,
/// since a quarter of a pixel cannot be seen and every distinct blur costs a whole layer.
pub(super) const HAZE_LEAST: Pixels = px(0.3);
/// The step a row's blur is rounded to. Neighbouring rows that land on the same step share one
/// offscreen layer in the renderer, where each distinct blur costs a layer of its own.
pub(super) const HAZE_STEP: Pixels = px(0.25);
/// How far past the top and bottom of the lyrics view, as a share of its height, settled rows
/// are still laid out. Rows further out are spacers, and the margin keeps a row at an edge from
/// flipping between the two, which shapes its text again, as the sheet scrolls.
pub(super) const SPARE_MARGIN: f32 = 0.25;
// How far a verse sinks while it is held.
pub(super) const PRESSED: f32 = 0.955;
// What a sheet settling on the best answer comes in through: it blurs and fades
// on the way, once, on a curve that is the same going in as coming out.
pub(super) const RESOLVE_BLUR: f32 = 0.2;
pub(super) const RESOLVE_FADE: f32 = 0.5;
pub(super) const SETTLE: std::time::Duration = std::time::Duration::from_secs(4);
/// How long the sheet may go undrawn before the song counts as having moved on without it. A
/// sheet that comes back later than this, to a verse more than one row from the one it left,
/// is put there at once rather than scrolled across everything it missed.
pub(super) const AWAY: std::time::Duration = std::time::Duration::from_secs(1);
/// How far the place a put verse belongs may drift, in pixels, before the sheet is put again.
pub(super) const PUT_REST: f32 = 0.5;
/// How long before the song ends a plain sheet scrolling along with it reaches its end.
pub(super) const PLAIN_TAIL: std::time::Duration = std::time::Duration::from_secs(10);
/// How far a scrolling plain sheet may move between frames, in pixels, and still count as its
/// own step rather than the reader's scroll.
pub(super) const PLAIN_REST: f32 = 0.5;
/// The longest step, in pixels, a plain sheet following the song takes at once. A longer one,
/// after a seek or a return to the song, glides there.
pub(super) const PLAIN_STEP: f32 = 2.;
pub(super) const INSTRUMENTAL_BREAK: std::time::Duration = std::time::Duration::from_secs(5);
// karaoke sweep ceiling
pub(super) const KARAOKE_HZ: u32 = 45;
pub(super) const KARAOKE_FRAME: std::time::Duration =
    std::time::Duration::from_nanos(1_000_000_000 / KARAOKE_HZ as u64);
pub(super) const LANDING: f32 = 0.2;
/// How many frames in a row the panel asks for to measure a list its last frame left without
/// bounds, so one laid out with no room never draws every frame waiting for some.
/// How far a sung letter of a karaoke verse stands above its line, relative to the verse size.
pub(super) const LETTER_RISE: f32 = 0.07;
/// The shortest time, in seconds, a word takes to rise. A word starts its rise the moment the
/// sweep reaches it, and a syllable held longer than this stretches its rise to match.
pub(super) const RISE_LEAST: f32 = 1.1;
/// The finest step a rising word moves by, in device pixels, the eighth of a pixel its glyphs
/// are drawn at.
pub(super) const RISE_STEP: f32 = 0.125;
/// A syllable held this long, in seconds, starts to glow, and one held `GLOW_LONG` glows fully.
/// The strength grows evenly in between.
pub(super) const GLOW_SHORT: f32 = 0.6;
pub(super) const GLOW_LONG: f32 = 1.2;
/// How strong the glow of a syllable held `GLOW_LONG` is.
pub(super) const GLOW: f32 = 0.25;
/// How soft that glow is, relative to the verse size.
pub(super) const GLOW_BLUR: f32 = 0.14;
/// The softest the glow gets however small the verse is, so the side panel's smaller text still
/// shows a halo past the edges of its letters.
pub(super) const GLOW_BLUR_LEAST: Pixels = px(4.);
/// A syllable held this long, in seconds, brightens over the first half of its hold up to
/// `GLOW_MOST`.
pub(super) const GLOW_LONGEST: f32 = 2.2;
pub(super) const GLOW_MOST: f32 = 0.35;
/// How see-through a glowing letter turns at `GLOW_MOST`, so its glow shows through it the way
/// it does in Apple Music while its outline stays sharp.
pub(super) const GLOW_SEE: f32 = 0.12;
/// The finest step, in pixels, the font size of a swollen letter or of a verse growing into the
/// lead moves by. Each step is drawn as text of its own, so a coarser step keeps fewer glyphs in
/// the atlas.
pub(super) const SIZE_STEP: f32 = 0.125;
/// How long, in seconds, a glow takes to fade out once its syllable ends. A short syllable takes
/// at most a third of its length.
pub(super) const GLOW_FADE: f32 = 0.4;
/// A syllable held this long, in seconds, starts to swell, and one held `SWELL_LONG` swells
/// fully. Shorter syllables keep their size.
pub(super) const SWELL_SHORT: f32 = 1.5;
pub(super) const SWELL_LONG: f32 = 2.5;
/// How much larger a fully swollen letter grows.
pub(super) const SWELL: f32 = 0.1;
/// How far, relative to the verse size, a swollen word inside its row may reach past either of
/// its ends, so a long word grows less and never closes the space to its neighbours.
pub(super) const SWELL_ROOM: f32 = 0.1;
/// How far below the middle of its line a letter's baseline sits, relative to the verse size. A
/// swollen letter grows up from its baseline.
pub(super) const BASELINE: f32 = 0.35;
/// How long, in seconds, a swollen letter takes to settle back once its syllable ends.
pub(super) const SWELL_SETTLE: f32 = 0.7;
/// How much of its syllable a swollen letter takes to grow.
pub(super) const SWELL_GROW: f32 = 0.5;
/// How far into its syllable the last letter starts to grow, after the first. The letters'
/// growth overlaps so much that neighbours only ever differ a little in size.
pub(super) const SWELL_SPREAD: f32 = 0.35;
/// How long, in seconds, the last letter of a swollen syllable waits after the first before it
/// settles back.
pub(super) const SWELL_WAVE: f32 = 0.15;
/// How much faster than its song's usual pace the karaoke fill may run. A word timed faster
/// than this, often by a slip in the timings, is spread into the words after it instead of
/// flashing past.
pub(super) const PACE_HEADROOM: f32 = 2.;
/// The pace limit never drops below this many letters a second, so a slow ballad still fills a
/// quick word at a natural speed.
pub(super) const PACE_LEAST: f32 = 10.;
/// The furthest the fill may fall behind the singing while it keeps to the pace limit. A word
/// that would need more runs faster instead.
pub(super) const PACE_LAG: std::time::Duration = std::time::Duration::from_millis(400);
/// How far past the ends of a karaoke row its outer slices reach, relative to the verse size, so
/// a glyph hanging over the start or end of the row is never clipped.
pub(super) const SLICE_BLEED: f32 = 0.5;
// what a lane row actually takes, plus the gaps between lanes
pub(super) const LANE_GAP_REM: f32 = 0.25;
pub(super) const LANE_SLACK: f32 = 0.25;

/// A place in the sheet the pointer can be over: a verse, or the melody break
/// above it. They share a line index, so they need telling apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Warm {
    Verse(usize),
    Break(usize),
}

/// How near the pointer a spot is, and how far it has been pressed.
#[derive(Clone, Copy, Default)]
pub(super) struct Touch {
    pub(super) warmth: f32,
    pub(super) depth: f32,
    pub(super) waking: bool,
    pub(super) settling: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Sung {
    pub(super) karaoke: bool,
    pub(super) lane: Pixels,
    pub(super) scripts: Option<RomanizationScripts>,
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
    /// How far out of focus the verse sits, from 0 for sharp to 1 at the sheet's edge.
    pub(crate) haze: f32,
}

#[derive(Clone, Copy)]
pub(super) struct RowLook {
    pub(super) playing: bool,
    pub(super) drop_line: Option<Edge>,
    /// Whether the row is a song someone queued by hand, which names who did when it is known.
    pub(super) queued: bool,
    /// Whether the row is on another device, where local queue editing is disabled.
    pub(super) remote: bool,
    /// Whether the provider mixed the song in as a recommendation.
    pub(super) recommended: bool,
}

/// The credit under a sheet, resolved once for the answer it names and the language it was read
/// in, since the sheet redraws every frame while a song plays.
pub(super) struct Credit {
    pub(super) source: &'static str,
    pub(super) writers: Vec<String>,
    pub(super) language: i18n::Language,
    pub(super) lines: CreditLines,
}

/// The lines of a sheet's credit: its source, the address that line opens when the source asks
/// for a link back, and its writers when named.
#[derive(Clone)]
pub(super) struct CreditLines {
    pub(super) from: SharedString,
    pub(super) link: Option<&'static str>,
    pub(super) by: Option<SharedString>,
}

/// What the height of a settled lyrics row depends on besides its own words. A row off screen is
/// drawn as a spacer of the height it was last laid out at, and only while none of this has
/// changed since then.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct SheetLayout {
    pub(super) viewport: Size<Pixels>,
    pub(super) width: Pixels,
    pub(super) verse: Pixels,
    pub(super) lane: Pixels,
    pub(super) scripts: Option<RomanizationScripts>,
    pub(super) rem: Pixels,
    pub(super) scale: f32,
    pub(super) font: u64,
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
    nudged: Option<std::time::Instant>,
    verse_of: Option<TrackId>,
    verse_take: u64,
    placing: bool,
    /// The verse the sheet was last put on without a glide, and the offset it was put at. While
    /// that verse is still the one followed, the sheet is put again whenever layout moves the
    /// place it belongs, since the rows only reach their final sizes a few frames after the
    /// sheet first shows.
    put: Option<(usize, Pixels)>,
    /// When the verses were last followed, which tells a sheet that was off screen for a while.
    drawn: std::time::Instant,
    /// How far the reader scrolled a plain sheet away from where the song puts it, which it
    /// keeps while it goes on scrolling at the song's pace.
    plain_shift: Pixels,
    /// Where a plain sheet scrolling with the song stood last frame, so a move between frames
    /// tells the reader's scroll apart from the sheet's own.
    plain_at: Option<Pixels>,
    /// Whether the sheet stands in the workspace with its title, rather than in the fullscreen
    /// player.
    titled: bool,
    /// How far above the panel's bottom its scrollbar ends, clear of the fullscreen corner.
    bar_clearance: Pixels,
    aiming: bool,
    rested: Option<Pixels>,
    since: std::time::Instant,
    over: Option<Warm>,
    hovered: Option<Warm>,
    fading: Option<Warm>,
    linger: Option<Task<()>>,
    previous_active_line: Option<usize>,
    departing_line: Option<usize>,
    departed: std::time::Instant,
    arrived: std::time::Instant,
    arrival: u64,
    departure: u64,
    lyrics_wrap_width: Option<Pixels>,
    lyrics_wrap_size: Option<Pixels>,
    lyrics_wraps: HashMap<usize, Wrapped>,
    /// The fastest the karaoke fill may run through the shown lyrics, kept with the line count and
    /// last line start of the sheet it was worked out for.
    pace: Option<(usize, std::time::Duration, f32)>,
    lane_rooms: HashMap<usize, Pixels>,
    seen: Pixels,
    /// Whether the rows took new heights last frame, when the hold moved the scroll to keep the
    /// sheet in place. The rows do not lag behind that move, since the sheet did not slide.
    reflowed: bool,
    flying: bool,
    flew: bool,
    slid: std::time::Instant,
    drifts: HashMap<usize, SpringState>,
    pinning: Option<usize>,
    held: Option<Warm>,
    rising: Option<Warm>,
    sank: std::time::Instant,
    sinking: Option<Task<()>>,
    swept_frame: std::time::Instant,
    sweeping: Option<Task<()>>,
    showed: bool,
    resolving: bool,
    credit: Option<Credit>,
    /// Set once the sheet has been laid out, and taken by the next render, so rows are only stood
    /// in for while the bounds the scroll handle holds are the last frame's.
    laid: Rc<Cell<bool>>,
    /// What the render could not measure, which the layout of its frame asks another frame for.
    remeasure: Rc<Remeasure>,
    /// Whether the sheet is drawn anywhere. A hidden one leaves the position, playback and the
    /// lyrics alone, and draws once as it shows again to catch up with them.
    visible: bool,
    sheet_layout: Option<SheetLayout>,
    /// Whether the sheet put up last has not been laid out yet, so the bounds the scroll handle
    /// holds are still the previous sheet's. Its rows are hazed in full until it has been.
    unlaid: bool,
    /// Which rows this frame drew with nothing about them in motion, by row.
    settled: Vec<bool>,
    /// The same for the frame before, which the scroll handle's bounds describe.
    was_settled: Vec<bool>,
}

impl LyricsSheet {
    pub(super) fn new(
        queue: &Entity<Queue>,
        playback: Entity<Playback>,
        visible: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        // a song change can reach the sheet through the queue before the playback says so
        cx.observe(queue, |this, _, cx| this.redraw(cx)).detach();
        cx.observe(&playback, |this, _, cx| this.redraw(cx))
            .detach();
        // the sheet follows the position as it moves
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.redraw(cx)).detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |this, _, cx| this.redraw(cx)).detach();
        let lyrics = Sonora::global(cx).lyrics.clone();
        cx.observe(&lyrics, |this, _, cx| this.redraw(cx)).detach();
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |this, _, cx| this.redraw(cx))
            .detach();
        let me = cx.entity_id();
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
            verse_take: 0,
            placing: false,
            put: None,
            drawn: std::time::Instant::now(),
            plain_shift: Pixels::ZERO,
            plain_at: None,
            titled: true,
            bar_clearance: Pixels::ZERO,
            aiming: false,
            rested: None,
            since: std::time::Instant::now(),
            over: None,
            hovered: None,
            fading: None,
            linger: None,
            previous_active_line: None,
            departing_line: None,
            departed: std::time::Instant::now(),
            arrived: std::time::Instant::now(),
            arrival: 0,
            departure: 0,
            lyrics_wrap_width: None,
            lyrics_wrap_size: None,
            lyrics_wraps: HashMap::new(),
            pace: None,
            lane_rooms: HashMap::new(),
            seen: px(0.),
            reflowed: false,
            flying: false,
            flew: true,
            slid: std::time::Instant::now(),
            drifts: HashMap::new(),
            pinning: None,
            held: None,
            rising: None,
            sank: std::time::Instant::now(),
            sinking: None,
            swept_frame: std::time::Instant::now(),
            sweeping: None,
            showed: false,
            resolving: false,
            credit: None,
            laid: Rc::new(Cell::new(false)),
            remeasure: Rc::default(),
            visible,
            sheet_layout: None,
            unlaid: false,
            settled: Vec::new(),
            was_settled: Vec::new(),
        }
    }

    pub(super) fn strip(&mut self) {
        self.titled = false;
    }

    /// Says whether the sheet is drawn anywhere, drawing it as it shows again.
    pub(super) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.remeasure.asked.set(0);
            cx.notify();
        }
    }

    /// Draws the sheet again for something it shows, but only while it is drawn anywhere.
    fn redraw(&mut self, cx: &mut Context<Self>) {
        if self.visible {
            cx.notify();
        }
    }

    pub(super) fn set_bar_clearance(&mut self, clearance: Pixels, cx: &mut Context<Self>) {
        if self.bar_clearance != clearance {
            self.bar_clearance = clearance;
            cx.notify();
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

    /// The floating follow button of a fullscreen sheet, which leaves it out of its own render.
    pub(super) fn perches(&self, cx: &mut Context<Self>) -> Vec<Div> {
        self.follow(cx).into_iter().collect()
    }

    /// The part of the sheet's `view` above the player bar, which is where the sung line is
    /// pinned, so a translucent bar the sheet runs under does not lower the verses. It goes by
    /// where the bar stands rather than by `Chrome::bottom`, since `view` is last frame's layout
    /// and the two would disagree for a frame after the bar turns translucent.
    fn shown(&self, mut view: Bounds<Pixels>, window: &Window, cx: &App) -> Bounds<Pixels> {
        if !self.titled {
            return view;
        }
        let foot = window.viewport_size().height - PlayerBar::height(window, cx);
        view.size.height = (view.bottom().min(foot) - view.top()).max(Pixels::ZERO);
        view
    }

    pub(super) fn follow(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.pinned {
            return None;
        }

        Some(raise_perch(
            self.titled,
            ui::perched(
                Button::new("resume-pin")
                    .secondary()
                    .icon("icons/undo-2.svg")
                    .tooltip("lyrics-follow")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.anchor_verse();
                        cx.notify();
                    })),
                cx,
            ),
            cx,
        ))
    }

    /// How far a verse has sunk under the pointer, or risen back after being let
    /// go of.
    pub(super) fn sink_progress(&self, window: &mut Window) -> f32 {
        let span = Motion::Quick.span().as_secs_f32().max(f32::EPSILON);
        let progress = (self.sank.elapsed().as_secs_f32() / span).clamp(0., 1.);
        if progress < 1. {
            window.request_animation_frame();
        }
        ease_in_out(progress)
    }

    pub(super) fn touch(&self, spot: Warm, sharpen: f32, sink: f32) -> Touch {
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
    pub(super) fn handled(&self, spot: Warm) -> bool {
        [self.over, self.hovered, self.fading, self.held, self.rising].contains(&Some(spot))
    }

    pub(super) fn press_verse(&mut self, spot: Warm, down: bool, cx: &mut Context<Self>) {
        match down {
            true => {
                if self.held == Some(spot) {
                    return;
                }
                self.held = Some(spot);
                self.rising = None;
                self.sinking = None;
                self.sank = std::time::Instant::now();
            }
            false => {
                if self.held != Some(spot) {
                    return;
                }
                self.held = None;
                self.rising = Some(spot);
                self.sank = std::time::Instant::now();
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
    pub(super) fn release_verse(&mut self, cx: &mut Context<Self>) {
        if let Some(spot) = self.held {
            self.press_verse(spot, false, cx);
        }
    }

    /// Asks for the next frame of something that moves on its own, the karaoke sweep or a plain
    /// sheet scrolling with the song.
    pub(super) fn keep_moving(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.sweeping.is_some() {
            return;
        }
        let saved = match window.is_window_active() {
            true => None,
            false => self.settings.read(cx).saver().interval(),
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
                this.swept_frame = std::time::Instant::now();
                this.sweeping = None;
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn sharpen_progress(&self, window: &mut Window) -> f32 {
        let span = ui::dim_span().as_secs_f32().max(f32::EPSILON);
        let progress = (self.since.elapsed().as_secs_f32() / span).clamp(0., 1.);
        if progress < 1. {
            window.request_animation_frame();
        }
        ease_in_out(progress)
    }

    pub(super) fn forget_verse(&mut self) {
        self.flying = false;
        self.put = None;
        self.pinning = None;
        self.previous_active_line = None;
        self.departing_line = None;
        self.placing = true;
        self.unlaid = true;
        self.laid.set(false);
        self.drifts.clear();
        self.forget_measurements();
    }

    pub(super) fn forget_measurements(&mut self) {
        self.lyrics_wraps.clear();
        self.lane_rooms.clear();
        self.sheet_layout = None;
        self.settled.clear();
        self.was_settled.clear();
    }

    /// The fastest the karaoke fill may run through `lines`, in letters a second, worked out once
    /// for each sheet.
    pub(super) fn song_pace(&mut self, lines: &[music::LyricsLine]) -> f32 {
        let key = (
            lines.len(),
            lines.last().map(|line| line.start).unwrap_or_default(),
        );
        if let Some((count, last, pace)) = self.pace
            && (count, last) == key
        {
            return pace;
        }
        let pace = pace_limit(lines);
        self.pace = Some((key.0, key.1, pace));
        pace
    }

    // the panel took the wheel
    pub(super) fn flown(&mut self, goal: Pixels, from: Pixels) {
        self.flying = true;
        self.flew = goal <= from;
    }

    // only automatic scrolls
    pub(super) fn lagged(
        &mut self,
        scroll: &ScrollHandle,
        presentation: Pixels,
        verse: Pixels,
        nudges: u64,
    ) -> Drag {
        let now = std::time::Instant::now();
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

    /// Steps the physical spring that makes a row lag behind the sheet, fed the inverse scroll
    /// delta and keeping its velocity so a retarget does not restart it. Returns how far the row
    /// is drawn from its place while it still moves, and `None` once it rests, so the caller asks
    /// for one more frame per render however many rows are moving.
    pub(super) fn dragged(&mut self, row: usize, along: f32, drag: Drag) -> Option<Pixels> {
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
    pub(super) fn set_hovered(&mut self, spot: Warm, over: bool, cx: &mut Context<Self>) {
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
    pub(super) fn settle(&mut self, spot: Warm, cx: &mut Context<Self>) {
        self.fading = Some(spot);
        self.since = std::time::Instant::now();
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

    pub(super) fn verses(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
                    && credit.language == language
            });
            if !fresh {
                self.credit = Some(Credit {
                    source: hit.source,
                    writers: hit.writers.clone(),
                    language,
                    lines: credit_lines(hit.source, &hit.writers),
                });
            }
        }
        let following =
            (self.verse_of.as_ref() != lyrics.following()).then(|| lyrics.following().cloned());
        let take = lyrics.revision();
        let (karaoke_lyrics, romanization_scripts) = {
            let settings = self.settings.read(cx);
            (
                settings.karaoke_lyrics(),
                settings
                    .romanized_lyrics()
                    .then(|| settings.romanization_scripts()),
            )
        };
        let karaoke_effects = karaoke_lyrics && effects();
        let frame_scale = match self.titled {
            true => 1.,
            false => lyrics_frame_scale(window.viewport_size()),
        };
        let scale = match self.titled {
            true => self.settings.read(cx).panel_lyrics_scale(),
            false => self.settings.read(cx).fullscreen_lyrics_scale(),
        } * frame_scale;
        let (verse, lane_size) = verse_sizes(self.titled, scale, &theme);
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
            mirrored,
        };

        if let Some(following) = following {
            self.verse_of = following;
            self.verse_take = take;
            self.forget_verse();
            self.anchor_verse();
            let scroll = self.verse_bar.read(cx).scroll().clone();
            scroll.set_offset(gpui::point(scroll.offset().x, px(0.)));
            self.verse_bar
                .update(cx, |bar, _| bar.remember_offset(scroll.offset().y));
        } else if self.verse_take != take {
            self.verse_take = take;
            // Nothing was on screen before, so there is no change to play: the
            // sheet is simply put up.
            self.resolving = self.showed;
            self.forget_verse();
            self.anchor_verse();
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
        let scroll = self.verse_bar.read(cx).scroll().clone();
        let (nudges, presentation) = {
            let bar = self.verse_bar.read(cx);
            (bar.nudges(), bar.presentation().y)
        };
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
        let rewrapped =
            self.lyrics_wrap_width != Some(wrap_width) || self.lyrics_wrap_size != Some(wrap_size);
        if rewrapped {
            self.lyrics_wrap_width = Some(wrap_width);
            self.lyrics_wrap_size = Some(wrap_size);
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
            rem: window.rem_size(),
            scale: window.scale_factor(),
            font: font_key(self.settings.read(cx).font()),
        };
        let laid = self.laid.replace(false);
        let measured = laid && self.sheet_layout == Some(layout);
        self.unlaid &= !laid;
        let unlaid = self.unlaid;
        if unlaid {
            window.request_animation_frame();
        }
        self.sheet_layout = Some(layout);
        std::mem::swap(&mut self.settled, &mut self.was_settled);
        self.settled.clear();

        let mut drifting = false;
        let mut body: Vec<gpui::AnyElement> = match (&lines, &state) {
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
                if self.previous_active_line != active_line {
                    if self.previous_active_line.is_some() {
                        self.departing_line = self.previous_active_line;
                        self.departure = self.departure.wrapping_add(1);
                        self.departed = std::time::Instant::now();
                    }
                    if active_line.is_some() {
                        self.arrival = self.arrival.wrapping_add(1);
                        self.arrived = std::time::Instant::now();
                    }
                    self.previous_active_line = active_line;
                }
                if self.departing_line.is_some() && self.departed.elapsed() >= Motion::Base.span() {
                    self.departing_line = None;
                }
                let instrumental_line = active_instrumental(lines, position);
                let hazing = effects() && self.settings.read(cx).blur_lyrics() && self.pinned;
                let blur = verse * BLUR;
                let sharpen = self.sharpen_progress(window);
                // with motion turned down a press is simply on or off
                let sink = match animations {
                    true => self.sink_progress(window),
                    false => 1.,
                };
                // rows are kept and hazed down to the sheet's own foot, under a translucent bar too,
                // while the sung line is pinned within the part above it
                let full = scroll.bounds().size.height;
                let view = self.shown(scroll.bounds(), window, cx);
                if hazing && scroll.bounds_for_item(0).is_none() {
                    self.remeasure.wanted.set(true);
                }
                let mut rendered = Vec::with_capacity(lyric_row_count(lines) + 1);

                for (index, line) in lines.iter().enumerate() {
                    let seek = line.start;
                    let gap = instrumental_gap_before(lines, index);
                    let instrumental_start = line.start.saturating_sub(gap);
                    let has_instrumental = gap >= INSTRUMENTAL_BREAK;
                    let instrumental_progress = if has_instrumental {
                        progress_between(instrumental_start, line.start, position)
                    } else {
                        0.
                    };
                    let instrumental_has_passed = position >= line.start;

                    let verse_touch = self.touch(Warm::Verse(index), sharpen, sink);
                    let notes_touch = self.touch(Warm::Break(index), sharpen, sink);
                    let warmth = verse_touch.warmth;
                    let depth = verse_touch.depth;
                    // whatever the pointer rests on comes back into focus
                    let clearing = |touch: Touch, depth: f32| match (touch.waking, touch.settling) {
                        (true, _) => 0.,
                        (false, true) => depth * sharpen,
                        (false, false) => depth,
                    };
                    let haze = |depth: f32| clearing(verse_touch, depth);
                    if has_instrumental {
                        let notes_row = rendered.len();
                        self.settled.push(false);
                        if singing && instrumental_line == Some(index) {
                            window.request_animation_frame();
                        }
                        let notes_along = viewport_along(&scroll, notes_row, view, drag.downward);
                        let notes_drift = self.dragged(notes_row, notes_along, drag);
                        drifting |= notes_drift.is_some();
                        let notes_translation = presentation + notes_drift.unwrap_or_default();
                        let softness = match (hazing && instrumental_line != Some(index), unlaid) {
                            (true, true) => clearing(notes_touch, 1.),
                            (true, false) => clearing(
                                notes_touch,
                                viewport_haze(&scroll, notes_row, view, blur, notes_translation),
                            ),
                            (false, _) => 0.,
                        };
                        // Like a verse, the hover tint sits on the notes so it ends where they do.
                        let glyphs = instrumental_row(
                            instrumental_progress,
                            instrumental_has_passed,
                            verse,
                            &theme,
                        )
                        .px(verse_pad)
                        .rounded(theme.radius)
                        .when(notes_touch.warmth > 0., |this| {
                            this.bg(theme.table_hover.opacity(notes_touch.warmth))
                        });
                        let notes = div()
                            .id(("instrumental", index))
                            .role(Role::Button)
                            .aria_label(t!("lyrics-instrumental-break"))
                            .when(instrumental_line == Some(index), |this| {
                                this.aria_selected(true)
                            })
                            .w_full()
                            .flex()
                            .cursor_pointer()
                            .child(glyphs)
                            .when(notes_touch.depth > 0., |this| {
                                this.layer_scale(1. - (1. - PRESSED) * notes_touch.depth)
                            })
                            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                                this.set_hovered(Warm::Break(index), *over, cx)
                            }))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.press_verse(Warm::Break(index), true, cx)
                                }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.seek_verse(notes_row, instrumental_start, cx);
                            }))
                            .when(softness > 0., |this| this.opacity(1. - VEIL * softness))
                            .map(|this| match stepped(blur * softness) {
                                soft if soft > HAZE_LEAST => this.blur(soft),
                                _ => this,
                            });
                        rendered.push(adrift(notes, notes_translation, false, window));
                    }

                    let row = rendered.len();
                    let along = viewport_along(&scroll, row, view, drag.downward);
                    let drift = self.dragged(row, along, drag);
                    drifting |= drift.is_some();
                    let translation = presentation + drift.unwrap_or_default();
                    let active = Some(index) == active_line;
                    let departing = Some(index) == self.departing_line;
                    let karaoke = karaoke_effects
                        && line.worded()
                        && primary_karaoke_visible(line, active, position);
                    let primary_karaoke = karaoke && line.words.is_some();
                    if let std::collections::hash_map::Entry::Vacant(slot) =
                        self.lyrics_wraps.entry(index)
                    {
                        let parts = lyrics_parts(&line.text, line.words.as_deref());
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
                        .then(|| viewport_place(&scroll, row, view, translation))
                        .flatten()
                        .filter(|place| {
                            place.top + place.height < -full * SPARE_MARGIN
                                || place.top > full * (1. + SPARE_MARGIN)
                        });
                    self.settled.push(settled);
                    if let Some(place) = spared {
                        rendered.push(
                            div()
                                .flex_none()
                                .w_full()
                                .h(place.height)
                                .into_any_element(),
                        );
                        continue;
                    }
                    let wrapped = self.lyrics_wraps.get(&index);
                    let line_has_ended = active_line.is_some_and(|active| index < active)
                        || line_has_passed(line, position);
                    let worded = karaoke_effects && line.worded() && line.words.is_some();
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

                    let primary = match (primary_karaoke, line.words.as_ref(), wrapped) {
                        (true, Some(words), Some(plan)) => karaoke_lane(
                            plan, line.start, words, position, verse, line.voice, &sung,
                        )
                        .into_any_element(),
                        (_, _, Some(plan)) => {
                            fixed_lyrics_lane(&plan.text, line.voice, &sung).into_any_element()
                        }
                        _ => div()
                            .child(SharedString::from(line.text.clone()))
                            .into_any_element(),
                    };
                    let fade = match (line.secondary.is_empty(), active, departing) {
                        (true, _, _) => None,
                        (_, true, _) => Some(("lane-in", self.arrival, growing)),
                        (_, _, true) => Some(("lane-out", self.departure, animations)),
                        _ => None,
                    };
                    let room = fade.map(|_| match self.lane_rooms.get(&index) {
                        Some(room) => *room,
                        None => {
                            let room = lanes_room(
                                &line.secondary,
                                romanization_scripts,
                                lane_size,
                                line_height,
                                wrap_width,
                                window,
                            );
                            self.lane_rooms.insert(index, room);
                            room
                        }
                    });
                    // gpui wraps a lane by assuming each glyph sits right of the one before
                    // it, which right-to-left text breaks, so such a lane is measured here
                    let lane_plans = match fade.is_some() {
                        true => line
                            .secondary
                            .iter()
                            .map(|lane| {
                                has_right_to_left(&lane.text)
                                    .then(|| {
                                        let parts = lyrics_parts(&lane.text, lane.words.as_deref());
                                        lyrics_wrap_rows(&parts, lane_size, wrap_width, window)
                                    })
                                    .flatten()
                            })
                            .collect::<Vec<_>>(),
                        false => Vec::new(),
                    };
                    let lanes = fade.zip(room).map(|((tag, take, animated), room)| {
                        let arriving = tag == "lane-in";
                        let group = div().flex().flex_col().gap_1().children(
                            line.secondary.iter().zip(&lane_plans).map(|(lane, plan)| {
                                let sung_by_end = line
                                    .sung_end()
                                    .is_some_and(|end| secondary_lane_started(lane, end));
                                secondary_lyrics_lane(
                                    lane,
                                    plan.as_ref(),
                                    line_has_ended,
                                    position,
                                    dimming.filter(|_| sung_by_end),
                                    line.voice,
                                    &sung,
                                )
                            }),
                        );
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
                    // The hover tint sits on the content rather than the row, so a one-row verse
                    // ends it where the words do. A wrapped verse spans the row instead of
                    // ending at its longest row.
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
                        .when(warmth > 0., |this| {
                            this.bg(theme.table_hover.opacity(warmth))
                        })
                        .when(hugs_end(line.voice, sung.mirrored), |this| {
                            this.items_end().text_right()
                        })
                        .child(primary)
                        .when_some(
                            selected_romanization(&line.romanized, romanization_scripts),
                            |this, text| this.child(romanized_lyrics_lane(text, lane_size, &theme)),
                        )
                        .children(lanes)
                        .when(depth > 0., |this| {
                            this.layer_scale(1. - (1. - PRESSED) * depth)
                        });

                    let softness = match (hazing && Some(index) != active_line, unlaid) {
                        (true, true) => haze(1.),
                        (true, false) => haze(viewport_haze(&scroll, row, view, blur, translation)),
                        (false, _) => 0.,
                    };
                    let row_blur = match background_line_singing(line, active, position) {
                        true => BACKGROUND_SINGING_BLUR,
                        false => blur,
                    };
                    let traded = index
                        .checked_sub(1)
                        .is_some_and(|previous| lines[previous].voice != line.voice);
                    // the romanization and the backing vocals under a line are read after it
                    let lanes_spoken = selected_romanization(&line.romanized, romanization_scripts)
                        .into_iter()
                        .chain(line.secondary.iter().map(|lane| lane.text.clone()))
                        .filter(|text| !text.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let verse_line = div()
                        .id(("verse", index))
                        .role(Role::Button)
                        .aria_label(SharedString::from(line.text.clone()))
                        .when(!lanes_spoken.is_empty(), |this| {
                            this.aria_description(SharedString::from(lanes_spoken))
                        })
                        .when(active, |this| this.aria_selected(true))
                        .aria_position_in_set(index + 1)
                        .aria_size_of_set(lines.len())
                        .w_full()
                        .flex()
                        .when(hugs_end(line.voice, sung.mirrored), |this| {
                            this.justify_end()
                        })
                        .when(traded, |this| this.mt(phrase_gap * 0.5))
                        .cursor_pointer()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.press_verse(Warm::Verse(index), true, cx)
                            }),
                        )
                        .text_size(verse)
                        .line_height(line_height)
                        .text_color(tint)
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                            this.set_hovered(Warm::Verse(index), *over, cx)
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.seek_verse(row, seek, cx);
                        }))
                        .child(content);

                    let verse_line = verse_line
                        .when(softness > 0., |this| this.opacity(1. - VEIL * softness))
                        .map(|this| match stepped(row_blur * softness) {
                            soft if soft > HAZE_LEAST => this.blur(soft),
                            _ => this,
                        });
                    let verse_line = match growing || shrinking || active {
                        true => verse_line.text_size(size).text_color(paint),
                        false => verse_line,
                    };
                    rendered.push(adrift(verse_line, translation, traded, window));
                }

                rendered
            }
            (None, LyricsState::Ready) => {
                match self.lyrics.read(cx).current().map(|hit| &hit.lyrics) {
                    Some(music::Lyrics::Plain { text, romanized }) => {
                        let romanized = selected_romanization(romanized, romanization_scripts);
                        let romanized_lines = romanized
                            .as_deref()
                            .map_or_else(Vec::new, |text| text.lines().collect::<Vec<_>>());
                        let plain_size = (lane_size * PLAIN_LYRICS_GROWTH).round();
                        // gpui wraps text by assuming each glyph sits right of the one before it,
                        // which right-to-left text breaks, so such lyrics are wrapped here
                        let rows = has_right_to_left(text).then(|| {
                            text.lines()
                                .map(|line| {
                                    lyrics_wrap_rows(
                                        &lyrics_parts(line, None),
                                        plain_size,
                                        wrap_width,
                                        window,
                                    )
                                    .filter(|plan| !plan.text.is_empty())
                                    .map_or_else(
                                        || vec![SharedString::from(line.to_owned())],
                                        |plan| plan.text,
                                    )
                                })
                                .collect::<Vec<_>>()
                        });
                        vec![
                            div()
                                .id("plain-lyrics")
                                .role(Role::Paragraph)
                                .aria_label(SharedString::from(text.clone()))
                                .w_full()
                                .px(verse_pad)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .text_size(plain_size)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .when(sung.mirrored, |this| this.text_right())
                                .map(|this| match (&rows, romanized.is_some()) {
                                    (None, false) => this.child(SharedString::from(text.clone())),
                                    _ => this.children(text.lines().enumerate().map(
                                        |(index, line)| {
                                            let spoken = match &rows {
                                                Some(rows) => fixed_lyrics_lane(
                                                    &rows[index],
                                                    Voice::Lead,
                                                    &sung,
                                                ),
                                                None => {
                                                    div().child(SharedString::from(line.to_owned()))
                                                }
                                            };
                                            div().flex().flex_col().child(spoken).when_some(
                                                romanized_lines
                                                    .get(index)
                                                    .filter(|line| !line.is_empty()),
                                                |this, line| {
                                                    this.child(
                                                        romanized_lyrics_lane(
                                                            (*line).to_owned(),
                                                            lane_size,
                                                            &theme,
                                                        )
                                                        .font_weight(FontWeight::NORMAL),
                                                    )
                                                },
                                            )
                                        },
                                    )),
                                })
                                .into_any_element(),
                        ]
                    }
                    _ => vec![wordless("lyrics-missing", "icons/mic-off.svg")],
                }
            }
            (None, LyricsState::Idle) => vec![empty("lyrics-idle")],
            (None, LyricsState::Loading) => vec![empty("lyrics-loading")],
            (None, LyricsState::Instrumental) => {
                vec![wordless("lyrics-instrumental", "icons/audio-lines.svg")]
            }
            (None, LyricsState::Missing) => {
                vec![wordless("lyrics-missing", "icons/mic-off.svg")]
            }
            (None, LyricsState::Failed(reason)) => {
                match Network::lost(cx) || music::trouble::offline(reason) {
                    true => vec![wordless("trouble-offline", "icons/wifi-off.svg")],
                    false => vec![empty("lyrics-failed")],
                }
            }
        };

        if state == LyricsState::Ready
            && shown
            && let Some(CreditLines { from, link, by }) =
                self.credit.as_ref().map(|credit| credit.lines.clone())
        {
            let credit = body.len();
            let along = viewport_along(&scroll, credit, scroll.bounds(), drag.downward);
            let drift = self.dragged(credit, along, drag);
            drifting |= drift.is_some();
            let translation = match lines.is_some() {
                true => presentation + drift.unwrap_or_default(),
                false => px(0.),
            };
            let note = div()
                .w_full()
                .px(verse_pad)
                .pt_2()
                .flex()
                .flex_col()
                .text_size(theme.text(Text::Small))
                .text_color(quiet(&theme))
                .child(match link {
                    Some(url) => div()
                        .id("lyrics-credit-link")
                        .role(Role::Link)
                        .aria_label(from.clone())
                        .self_start()
                        .cursor_pointer()
                        .hover(|style| style.underline())
                        .on_click(move |_, _, cx| cx.open_url(url))
                        .child(from)
                        .into_any_element(),
                    None => Label::new(from)
                        .spoken("lyrics-credit-source")
                        .into_any_element(),
                })
                .children(by.map(|by| Label::new(by).spoken("lyrics-credit-writers")));
            body.push(adrift(note, translation, false, window));
        }
        if drifting {
            window.request_animation_frame();
        }

        let (over, under) = match &lines {
            Some(lines) => self.verse_slack(lyric_row_count(lines), window, cx),
            None => (px(REST), px(REST)),
        };
        // A sheet following the sung line holds that line in place when it reflows, in the same
        // frame, and a sheet the listener scrolled holds its top.
        let kept = self.followed.filter(|_| self.pinned && lines.is_some());

        let sheet = Scroller::new("lyrics", &self.verse_bar)
            .hold_while(!self.pinned || kept.is_some())
            .keep(kept)
            .reflowed(rewrapped)
            .bottom_inset(bottom(self.titled, cx))
            .bar_bottom(self.bar_clearance)
            .when(lines.is_some(), Scroller::manual_presentation)
            .when(lines.is_some(), |this| {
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
            .gap(phrase_gap)
            .flex_1()
            .min_h_0()
            .px(sheet_padding)
            .pt(over)
            .pb(under)
            .when(effects(), |this| {
                let fade = verse * VERSE_FADE;
                this.fade_edges(fade, fade)
            })
            .children(body);

        // A sheet only ever replaces another once, when every source has
        // answered, and that is the one change worth showing.
        match self.resolving && ui::motion::animates(cx) {
            true => sheet
                .with_animation(
                    ("verse-sheet", self.verse_take as usize),
                    Animation::new(Motion::Base.span()).with_easing(ui::ease_in_out_cubic),
                    move |this, t| {
                        this.blur(verse * RESOLVE_BLUR * (1. - t))
                            .opacity(1. - RESOLVE_FADE * (1. - t))
                    },
                )
                .into_any_element(),
            false => sheet.into_any_element(),
        }
    }

    /// An empty element that marks the sheet as laid out once the frame it renders in has been.
    pub(super) fn witness(&self) -> impl IntoElement {
        let laid = self.laid.clone();
        canvas(move |_, _, _| laid.set(true), |_, _, _, _| {})
            .absolute()
            .size_0()
    }

    pub(super) fn verse_slack(&self, count: usize, window: &Window, cx: &App) -> (Pixels, Pixels) {
        let scroll = self.verse_bar.read(cx).scroll().clone();
        let view = self.shown(scroll.bounds(), window, cx).size.height;
        if view <= px(0.) {
            self.remeasure.wanted.set(true);
            return (px(REST), px(REST));
        }
        let tail = count
            .checked_sub(1)
            .and_then(|last| scroll.bounds_for_item(last))
            .map_or(px(0.), |item| item.size.height);

        (
            snapped((view * PIN).max(px(REST)), window),
            snapped((view * (1. - PIN) - tail).max(px(REST)), window),
        )
    }

    pub(super) fn anchor_verse(&mut self) {
        self.pinned = true;
        self.aiming = false;
        self.rested = None;
        self.followed = None;
        self.nudged = None;
        self.plain_shift = Pixels::ZERO;
        self.plain_at = None;
    }

    /// Scrolls a plain sheet along with the song, so its end comes into view `PLAIN_TAIL` before
    /// the song ends. A reader who scrolls it moves it off that place, and it goes on at the same
    /// pace from where they left it until the follow button brings it back.
    pub(super) fn scroll_plain(
        &mut self,
        position: std::time::Duration,
        singing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (_, total) = self.playback.read(cx).shown_time(cx);
        let (nudges, gliding, scroll) = {
            let bar = self.verse_bar.read(cx);
            (bar.nudges(), bar.gliding(), bar.scroll().clone())
        };
        // A new sheet is laid out only after this frame, so its reach is read again on the next.
        if self.plain_at.is_none() {
            window.request_animation_frame();
        }
        let reach = scroll.max_offset().y;
        if reach <= Pixels::ZERO || total.is_zero() {
            self.nudges = nudges;
            self.plain_at = Some(Pixels::ZERO);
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
        let at = -scroll.offset().y;
        let due = reach * along;
        let stirred = self.nudges != nudges;
        self.nudges = nudges;
        // A wheel glide goes on moving the sheet for a while after the last nudge.
        let moved = !self.pinned
            && (gliding
                || self
                    .plain_at
                    .is_some_and(|was| f32::from(at - was).abs() > PLAIN_REST));
        if stirred || moved {
            self.pinned = false;
            self.plain_shift = at - due;
            self.plain_at = Some(at);
            return;
        }
        let goal = snapped((due + self.plain_shift).clamp(Pixels::ZERO, reach), window);
        let gap = f32::from(goal - at).abs();
        let glide = self.pinned
            && gap > PLAIN_STEP
            && px(gap) < scroll.bounds().size.height
            && !cx.reduce_motion();
        self.verse_bar.update(cx, |bar, _| match glide {
            true => bar.aim(-goal, window),
            false if gap > 0. => bar.place(-goal),
            false => {}
        });
        self.plain_at = Some(goal);
    }

    /// Seeks to a verse and holds the panel on the row it was asked for. The
    /// clock takes a moment to report the new position, and until it does the
    /// verse being sung is still the old one, which is where the panel would
    /// otherwise fly off to.
    pub(super) fn seek_verse(
        &mut self,
        row: usize,
        position: std::time::Duration,
        cx: &mut Context<Self>,
    ) {
        self.pinning = Some(row);
        self.seek_lyrics(position, cx);
    }

    pub(super) fn seek_lyrics(&mut self, position: std::time::Duration, cx: &mut Context<Self>) {
        self.anchor_verse();
        self.playback
            .update(cx, |playback, cx| playback.seek(position, cx));
        cx.notify();
    }

    pub(super) fn pin_verse(
        &mut self,
        sung: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scroll = self.verse_bar.read(cx).scroll().clone();
        let resting = scroll.offset().y;
        let nudges = self.verse_bar.read(cx).nudges();
        // A sheet that was off screen while the song went on, behind the fullscreen player or
        // a closed sidebar, comes back to a verse far from the one it left. It is put there
        // rather than scrolled across everything in between.
        let away = self.drawn.elapsed() >= AWAY;
        self.drawn = std::time::Instant::now();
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
            self.nudged = Some(std::time::Instant::now());
        }
        if !self.pinned {
            self.followed = sung;
            // Keep the reader in charge for as long as they keep moving: the timer counts from the
            // last scroll, not from the first one.
            if self.rested != Some(resting) {
                self.rested = Some(resting);
                self.nudged = Some(std::time::Instant::now());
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
        let Some((row, item)) =
            sung.and_then(|index| Some((index, scroll.bounds_for_item(index)?)))
        else {
            return;
        };
        let view = self.shown(scroll.bounds(), window, cx);
        // Preserve the fractional target. Spring scrolls are presented by the compositor, so the
        // text never has to walk the raster grid while the layer is settling.
        let goal = anchored_lyrics_offset(
            view.origin.y,
            item.origin.y,
            view.size.height,
            scroll.max_offset().y,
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
        self.flown(goal, scroll.offset().y);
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
        self.remeasure.wanted.set(false);
        let sheet = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .when(self.titled, |this| {
                this.child(PanelHeader::new(t!("lyrics-title"), true))
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(self.verses(window, cx))
                    .child(self.witness())
                    .when(self.titled, |this| this.children(self.follow(cx))),
            );
        sheet.child(self.remeasure.finish())
    }
}
