use std::time::Duration;

use ui::ActiveTheme as _;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, Global, MouseUpEvent, Pixels, Point, Render, SharedString,
    TextRun, Window, canvas, div,
};
use i18n::t;
use state::{AppSettings, Playback, Sonora};
use ui::KeepLeftToRight as _;
use ui::{Label, Scrubber, ScrubberState, clock, snapped, tabular};

use crate::chrome::player_bar::LINE_DROP;
use crate::shared::seek::{SeekTime, clock_ems, fraction, moved};

/// How thick the slim seek line draws at rest and wide open, as multiples of the usual track.
const ISLAND_THIN: f32 = 0.6;
const ISLAND_THICK: f32 = 1.5;
/// How far above the bottom of the seek row the slim line's clocks stand, in pads: just over the
/// open line, whose middle is the row's.
const CLOCK_LIFT: f32 = 2.25;
/// The seek bar's track and thumb in pads, as `ui::Scrubber` draws them.
const TRACK: f32 = 0.5;
const THUMB: f32 = 1.5;
/// How many pixels the seek bar may move in a second of playback for it to step only when the
/// clocks turn over. A slower bar moves at most this far a second late, which reads the same and
/// halves the frames a playing track draws. A faster one keeps stepping on every position report.
const STEP_WITH_CLOCKS: f32 = 3.;

/// The window y of the middle of the seek line as the player bar last painted it.
#[derive(Default)]
struct SeekLine(Option<Pixels>);

impl Global for SeekLine {}

/// The player bar's elapsed clock, seek bar and remaining or total clock. Along the slim line of
/// the island and the minimal row the clocks stand above the line instead and show only while
/// it is open. It follows the position on its own and redraws only when a clock reads
/// differently or the bar would move by a device pixel. Each redraw renders the player bar and
/// its ancestors too, so position reports that change nothing draw no frame.
pub(crate) struct Timeline {
    playback: Entity<Playback>,
    settings: Entity<AppSettings>,
    seek: ScrubberState,
    /// Where a drag on the seek bar has the thumb, until it lets go and seeks there.
    pending: Option<f32>,
    /// Where the pointer rests over the seek bar, for the bubble.
    over: Option<f32>,
    /// The window's scale factor at the last render, for telling whether a report moves the bar
    /// by a device pixel.
    scale: f32,
    /// What the last render drew, so a report that changes none of it draws nothing.
    drawn: Option<Drawn>,
    /// How far the slim seek line has opened, from 0 for a thin bare line to 1 for a thick one
    /// with both clocks above it. `None` for the full seek bar, with the clocks at either end.
    spread: Option<f32>,
    /// Whether the row leaves no room over the line for the bubble's usual height, so it rests
    /// on the thumb instead.
    low: bool,
}

/// Tells that a drag on the seek bar has let go and sought, with where the pointer was.
pub(crate) struct Released(pub Point<Pixels>);

impl EventEmitter<Released> for Timeline {}

/// What a position report can change on the timeline: the seconds both clocks read, and how
/// far along the bar is in device pixels. The time left counts only while the right clock shows
/// it. A slow bar counts only whole seconds of the position, so its fill changes on the same
/// report as the elapsed clock rather than between them.
#[derive(Clone, Copy, PartialEq)]
struct Drawn {
    elapsed: u64,
    left: u64,
    total: u64,
    fill: i64,
    seekable: bool,
    time_left: bool,
}

impl Timeline {
    pub fn new(playback: Entity<Playback>, cx: &mut Context<Self>) -> Self {
        let settings = Sonora::global(cx).settings.clone();
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&playback, |this, _, cx| this.follow(cx))
            .detach();
        cx.observe(&settings, |this, _, cx| this.follow(cx))
            .detach();
        let sponsorblock = Sonora::global(cx).sponsorblock.clone();
        cx.observe(&sponsorblock, |_, _, cx| cx.notify()).detach();
        // a Session holding playback for a song this service lacks takes the seek bar with it
        let listening = Sonora::global(cx).listening.clone();
        cx.observe(&listening, |_, _, cx| cx.notify()).detach();
        Self {
            playback,
            settings,
            seek: ScrubberState::new("seek"),
            pending: None,
            over: None,
            scale: 1.,
            drawn: None,
            spread: None,
            low: false,
        }
    }

    /// Draws the slim seek line opened as far as `spread` says, or the full seek bar for `None`.
    /// `low` rests the bubble on the thumb, for a row with no room over the line. It redraws
    /// only when either changes.
    pub fn spread(&mut self, spread: Option<f32>, low: bool, cx: &mut Context<Self>) {
        if self.spread != spread || self.low != low {
            self.spread = spread;
            self.low = low;
            cx.notify();
        }
    }

    /// Forgets where the pointer rested over the seek bar once it has left the player bar, so the
    /// bubble does not outlive it, even when the island slides out from under a still pointer and
    /// hands on no last move. A drag keeps its own place in `pending`.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if self.over.take().is_some() {
            cx.notify();
        }
    }

    /// Whether the pointer rests over the seek bar, as of the last move the player bar handed on.
    pub fn over_seek(&self) -> bool {
        self.over.is_some()
    }

    /// Whether `position` lies on the seek bar.
    pub fn on_seek(&self, position: Point<Pixels>, cx: &App) -> bool {
        self.seek
            .hovered(position, cx.theme().metrics.pad)
            .is_some()
    }

    /// Whether a drag on the seek bar is going on.
    pub fn dragging(&self) -> bool {
        self.pending.is_some()
    }

    /// How wide a slot under each clock of the full seek bar is, from the bar's edge to twice the
    /// middle of the clock's text, so a button centred in it stands under that clock. The elapsed
    /// clock's slot comes first and the end clock's second.
    pub(crate) fn slots(&self, window: &Window, cx: &App) -> (Pixels, Pixels) {
        let size = cx.theme().text(ui::Text::Tiny);
        let playback = self.playback.read(cx);
        let streaming = playback.shown_listen_mode(cx).live();
        let (elapsed, total) = playback.shown_time(cx);
        let time_left = self.settings.read(cx).player_bar_time_left();
        let time = SeekTime::of(elapsed, total, self.pending, streaming, time_left);
        let label = size * clock_ems(total, time_left);
        let slot = |text: SharedString| {
            snapped((label - clock_width(text, size, window) / 2.) * 2., window)
        };
        (slot(time.elapsed), slot(time.end.text))
    }

    /// Follows the pointer over the player bar, which shows the bubble while it is over the
    /// seek bar. The bar hands every move on, so leaving the seek bar for the rest of the bar
    /// hides it.
    pub fn hover(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        // a station has no time to point at, so its line answers no pointer
        let live = self.playback.read(cx).shown_listen_mode(cx).live();
        let over = match live {
            true => None,
            false => self.seek.hovered(position, cx.theme().metrics.pad),
        };
        if moved(self.over, over) {
            self.over = over;
            cx.notify();
        }
    }

    /// Redraws when what the timeline shows has changed since the last render.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.drawn != Some(self.shown(cx)) {
            cx.notify();
        }
    }

    /// What the timeline would draw now.
    fn shown(&self, cx: &App) -> Drawn {
        let playback = self.playback.read(cx);
        let (elapsed, total) = playback.shown_time(cx);
        let travel = f32::from(self.seek.travel(cx.theme().metrics.pad));
        let slow = travel <= STEP_WITH_CLOCKS * total.as_secs_f32();
        let paced = match slow {
            true => Duration::from_secs(elapsed.as_secs()),
            false => elapsed,
        };
        let at = self.pending.unwrap_or_else(|| fraction(paced, total));
        let time_left = self.settings.read(cx).player_bar_time_left();
        Drawn {
            elapsed: elapsed.as_secs(),
            left: match time_left {
                true => total.saturating_sub(elapsed).as_secs(),
                false => 0,
            },
            total: total.as_secs(),
            fill: (at * travel * self.scale).round() as i64,
            seekable: playback.has_shown_track(cx) && !playback.shown_listen_mode(cx).live(),
            time_left,
        }
    }

    /// Seeks to where the drag let go and takes the hover from the release point, since no move
    /// reached the timeline during the drag and the last one may lie far from it.
    fn commit_seek(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(fraction) = self.pending.take() else {
            return;
        };
        self.over = self.seek.hovered(at, cx.theme().metrics.pad);
        self.playback
            .update(cx, |playback, cx| playback.seek_fraction(fraction, cx));
        cx.emit(Released(at));
    }
}

impl Timeline {
    /// The window y of the middle of the seek line as it last painted, for an overlay that lines
    /// its own controls up with it. None until the player bar has painted once.
    pub(crate) fn line(cx: &App) -> Option<Pixels> {
        cx.try_global::<SeekLine>().and_then(|line| line.0)
    }
}

impl Render for Timeline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scale = window.scale_factor();
        self.drawn = Some(self.shown(cx));
        let theme = *cx.theme();
        let muted = theme.muted_foreground;
        let empty = muted.opacity(0.3);
        // The slim line's clocks take the room of what stands over it, so they read a step larger
        // and a little brighter than the tiny muted ones beside a full seek bar.
        let (clock_text, ink) = match self.spread {
            Some(_) => (theme.text(ui::Text::Small), theme.foreground.opacity(0.7)),
            None => (theme.text(ui::Text::Tiny), muted),
        };

        let playback = self.playback.read(cx);
        let streaming = playback.shown_listen_mode(cx).live();
        // a Session holding playback for a song this service lacks seeks nowhere either
        let held = Sonora::global(cx).listening.read(cx).held().is_some();
        let seekable = playback.has_shown_track(cx) && !streaming && !held;
        let (elapsed, total) = playback.shown_time(cx);
        let time_left = self.settings.read(cx).player_bar_time_left();
        let time = SeekTime::of(elapsed, total, self.pending, streaming, time_left);
        let clock_width = clock_text * clock_ems(total, time_left);

        // A drag outranks the last hover, since hover is suspended during a drag and would leave
        // the bubble behind once the pointer slips off the bar or out of the window.
        let bubble = self
            .pending
            .or(self.over)
            .filter(|_| !streaming)
            .map(|at| (at, clock(total.mul_f32(at))));

        let clock_label = |id: &'static str, text: SharedString, align_end: bool| {
            Label::new(text)
                .spoken(id)
                .w(clock_width)
                .flex_none()
                .whitespace_nowrap()
                .text_size(clock_text)
                .font_features(tabular())
                .text_color(ink)
                .when_else(align_end, |this| this.text_right(), |this| this.text_left())
        };

        // The remaining or total clock, whichever the settings ask for. A radio station has
        // neither, so it stays blank.
        let closing = |align_end: bool| match time_left {
            _ if streaming => clock_label("player-duration", SharedString::default(), align_end),
            true => clock_label("player-time-left", time.end.text.clone(), align_end)
                .when_some(time.end.spoken.clone(), |this, spoken| this.said(spoken)),
            false => clock_label("player-duration", clock(total), align_end),
        };
        // The slim line rests thin and bare, and swells with its clocks as it opens. Its
        // thumb is part of the line rather than a dot of its own: at rest it is as thick as the
        // line and its colour, and it grows and lightens to a full thumb as the line opens. The
        // line and thumb follow the spring past either end, while colours stay within it.
        let (thickness, pin, dot) = match self.spread {
            Some(spread) => {
                let thickness = ISLAND_THIN + (ISLAND_THICK - ISLAND_THIN) * spread;
                let flush = thickness * TRACK / THUMB;
                (
                    thickness,
                    ui::mix(theme.progress_bar, theme.foreground, spread.clamp(0., 1.)),
                    flush + (1. - flush) * spread,
                )
            }
            None => (1., theme.foreground, 1.),
        };
        // In a low row the bubble's bottom meets the thumb's top, as low as it goes without
        // covering it, which keeps it clear of the row's top edge.
        let lift = self
            .low
            .then(|| theme.metrics.pad * (TRACK * thickness + THUMB * dot) / 2.);
        // The slim line stands just under the title and artist, so its hit area reaches no
        // higher than the gap between them.
        let above = self.spread.map(|_| theme.metrics.pad * LINE_DROP);

        div()
            .id("player-seek")
            .role(Role::Group)
            .aria_label(t!("song-position"))
            // a timeline reads left to right in every language
            .keep_left_to_right()
            .relative()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            // The clocks stand above the line at its two ends and show as it opens. They stay in
            // the tree while it is shut, clear, so a screen reader still has the time left. They
            // come before the seek bar so its bubble paints over them.
            .when_some(self.spread, |this, spread| {
                let spread = spread.clamp(0., 1.);
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(theme.metrics.pad * CLOCK_LIFT)
                        .flex()
                        .justify_between()
                        .child(
                            clock_label("player-elapsed", time.elapsed.clone(), false)
                                .opacity(spread),
                        )
                        .child(closing(true).opacity(spread)),
                )
            })
            .when(self.spread.is_none(), |this| {
                this.child(clock_label("player-elapsed", time.elapsed.clone(), true))
            })
            .child(
                div().flex_1().min_w_0().child(
                    Scrubber::new(&self.seek, time.progress)
                        .name(t!("song-position"))
                        .value(clock(elapsed))
                        .thickness(thickness)
                        .thumb_scale(dot)
                        .colors(theme.progress_bar, empty, pin)
                        .ranges(
                            Sonora::global(cx).sponsorblock.read(cx).ranges(cx),
                            theme.foreground.opacity(0.4),
                        )
                        .enabled(seekable)
                        .when_some(bubble, |this, (at, text)| this.bubble(at, text))
                        .when_some(lift, |this, lift| this.lift(lift))
                        .when_some(above, |this, above| this.reach_above(above))
                        .on_move(cx.listener(|this, fraction: &f32, _, cx| {
                            this.pending = Some(*fraction);
                            cx.notify();
                        }))
                        .on_release(cx.listener(|this, event: &MouseUpEvent, _, cx| {
                            this.commit_seek(event.position, cx)
                        })),
                ),
            )
            .when(self.spread.is_none(), |this| this.child(closing(false)))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let line = match above {
                            Some(above) => bounds.origin.y + above,
                            None => bounds.center().y,
                        };
                        cx.default_global::<SeekLine>().0 = Some(line);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }
}

/// How wide `text` sets at `size` in the tabular figures the clocks use.
fn clock_width(text: SharedString, size: Pixels, window: &Window) -> Pixels {
    let mut font = window.text_style().font();
    font.features = tabular();
    let run = TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, size, &[run], None)
        .width
}
