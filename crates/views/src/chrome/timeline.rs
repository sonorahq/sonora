use std::time::Duration;

use ui::ActiveTheme as _;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, Global, Pixels, Point, Render, SharedString,
    StyleRefinement, Task, TextRun, TextStyle, ViewElement, Window, canvas, div,
};
use i18n::t;
use state::{AppSettings, Playback, PlaybackState, SeekBarStyle, Sonora};
use ui::{
    Emphasis, Emphasized as _, Label, Scrubber, ScrubberState, Swell, clock, snapped, tabular,
};

use crate::chrome::player_bar::LINE_DROP;
use crate::shared::seek::{
    SeekLook as _, SeekTime, Stand, clock_ems, fraction, moved, scrubbed, seek_style, track_subject,
};

/// How thick the slim seek line draws at rest and wide open, as multiples of the usual track.
const ISLAND_THIN: f32 = 0.6;
const ISLAND_THICK: f32 = 1.5;
/// How bright the clocks over the slim line are, as a share of the foreground, until the line is
/// held.
const CLOCK_INK: f32 = 0.7;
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
/// Target sub-pixel step size in device pixels for gliding playback progress on the fluid bar.
const GLIDE_STEP_DP: f32 = 0.15;
/// Shortest and longest intervals between fluid playback redraws.
const GLIDE_MIN: Duration = Duration::from_micros(16_667);
const GLIDE_MAX: Duration = Duration::from_millis(250);

/// The window y of the middle of the seek line as the player bar last painted it.
#[derive(Default)]
struct SeekLine(Option<Pixels>);

impl Global for SeekLine {}

/// Which shell hosts a [`Timeline`], setting its element ids and whether it publishes [`SeekLine`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum RoleKind {
    PlayerBar,
    Fullscreen,
}

/// A seek row with its elapsed clock, scrubber and remaining or total clock. In the player bar it
/// also supports the slim island seek line with clocks above it. It follows the position on its
/// own and redraws only when a clock reads differently or the bar would move by a device pixel,
/// so its host view stays out of playback ticks.
pub(crate) struct Timeline {
    role: RoleKind,
    playback: Entity<Playback>,
    settings: Entity<AppSettings>,
    seek: ScrubberState,
    swell: Swell,
    /// Whether the host shell is on show, so a hidden fullscreen timeline skips ticks and glide
    /// timers until it opens.
    shown: bool,
    /// Where the pointer rests over the seek bar, for the bubble.
    over: Option<f32>,
    /// The window's scale factor at the last render, for telling whether a report moves the bar
    /// by a device pixel.
    scale: f32,
    /// What the last render drew, so a report that changes none of it draws nothing.
    drawn: Option<Drawn>,
    /// Where the song stood at the last render, so a seek from anywhere else glides the bar.
    stood: Option<Stand>,
    /// How far the slim seek line has opened, from 0 for a thin bare line to 1 for a thick one
    /// with both clocks above it. `None` for the full seek bar, with the clocks at either end.
    spread: Option<f32>,
    /// Whether the row leaves no room over the line for the bubble's usual height, so it rests
    /// on the thumb, or on the swollen bar, instead.
    low: bool,
    /// Timer that redraws only this timeline between 1-second ticks while the fluid bar plays.
    glide: Option<Task<()>>,
}

/// Tells that a hold on the seek bar has ended, with where the pointer was.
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
    /// How far through the song the bar is held, whose every move is drawn.
    held: Option<f32>,
    fill: i64,
    playing: bool,
    seekable: bool,
    time_left: bool,
    style: SeekBarStyle,
}

impl Timeline {
    pub fn new(playback: Entity<Playback>, cx: &mut Context<Self>) -> Self {
        Self::build(RoleKind::PlayerBar, "seek", Swell::Slim, true, playback, cx)
    }

    /// Creates a seek row for the fullscreen player. Starts hidden until `set_shown(true)` opens
    /// it, so it does not tick or glide while the workspace is on show.
    pub fn fullscreen(playback: Entity<Playback>, cx: &mut Context<Self>) -> Self {
        Self::build(
            RoleKind::Fullscreen,
            "fullscreen-seek",
            Swell::Large,
            false,
            playback,
            cx,
        )
    }

    fn build(
        role: RoleKind,
        id: &'static str,
        swell: Swell,
        shown: bool,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = Sonora::global(cx).settings.clone();
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.follow(cx)).detach();
        let scrubs = playback.read(cx).scrubs().clone();
        cx.observe(&scrubs, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&playback, |this, _, cx| this.follow(cx))
            .detach();
        cx.observe(&settings, |this, _, cx| this.follow(cx))
            .detach();
        let sponsorblock = Sonora::global(cx).sponsorblock.clone();
        cx.observe(&sponsorblock, |this, _, cx| {
            if this.shown {
                cx.notify();
            }
        })
        .detach();
        // a Session holding playback for a song this service lacks takes the seek bar with it
        let listening = Sonora::global(cx).listening.clone();
        cx.observe(&listening, |this, _, cx| {
            if this.shown {
                cx.notify();
            }
        })
        .detach();
        Self {
            role,
            playback,
            settings,
            seek: ScrubberState::new(id),
            swell,
            shown,
            over: None,
            scale: 1.,
            drawn: None,
            stood: None,
            spread: None,
            low: false,
            glide: None,
        }
    }

    /// Tells the timeline whether its host shell is on show. A hidden one drops its glide timer
    /// and ignores position ticks until it opens again.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if !shown {
            self.glide = None;
            self.over = None;
            self.stood = None;
        } else {
            cx.notify();
        }
    }

    /// Sets how large the swelling seek bar grows when hovered or held, redrawing only on change.
    pub fn swell(&mut self, swell: Swell, cx: &mut Context<Self>) {
        if self.swell != swell {
            self.swell = swell;
            cx.notify();
        }
    }

    /// Sets how far the slim line has opened and whether the bubble rests on the thumb, redrawing
    /// only on change.
    fn set_spread(&mut self, spread: Option<f32>, low: bool, cx: &mut Context<Self>) {
        if self.spread != spread || self.low != low {
            self.spread = spread;
            self.low = low;
            cx.notify();
        }
    }

    /// Forgets where the pointer rested over the seek bar once it has left the player bar, so the
    /// bubble does not outlive it, even when the island slides out from under a still pointer and
    /// hands on no last move. A held bar keeps its place in `Playback`.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if self.over.take().is_some() {
            cx.notify();
        }
    }

    /// The seek row of the player bar: the slim line opened as far as `spread` says, or the full
    /// seek bar for `None`. `low` rests the bubble on the thumb, for a row with no room over the
    /// line. It draws alone when the position moves, and along with the bar whenever that draws.
    pub fn in_bar(
        timeline: &Entity<Self>,
        spread: Option<f32>,
        low: bool,
        window: &Window,
        cx: &mut App,
    ) -> ViewElement<Entity<Self>> {
        timeline.update(cx, |timeline, cx| timeline.set_spread(spread, low, cx));
        // a view that draws alone needs its size told, so this is the one its contents have
        let row = timeline.read(cx);
        let bar = Scrubber::breadth(row.above(cx), cx);
        let height = match spread {
            Some(_) => bar,
            None => {
                let clocks = TextStyle {
                    font_size: cx.theme().text(ui::Text::Tiny).into(),
                    ..window.text_style()
                };
                bar.max(clocks.line_height_in_pixels(window.rem_size()))
            }
        };
        timeline
            .clone()
            .cached(StyleRefinement::default().w_full().h(height))
            .stale(true)
            .island()
    }

    /// How far over the middle of the line its hit area reaches. The slim line stands just under
    /// the title and artist, so it goes no higher than the gap between them.
    fn above(&self, cx: &App) -> Option<Pixels> {
        self.spread.map(|_| cx.theme().metrics.pad * LINE_DROP)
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

    /// Whether the seek bar is held.
    pub fn dragging(&self, cx: &App) -> bool {
        self.playback.read(cx).scrubbed(cx).is_some()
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
        let held = scrubbed(playback, cx);
        let time = SeekTime::of(elapsed, total, held, streaming, time_left);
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

    /// Schedules a lightweight timer to redraw only this timeline once the fluid fill advances
    /// by `GLIDE_STEP_DP` device pixels, or cancels it when paused, dragging or in classic style.
    fn pace_glide(&mut self, cx: &mut Context<Self>) {
        if !self.shown {
            self.glide = None;
            return;
        }
        let playback = self.playback.read(cx);
        let playing = *playback.state() == PlaybackState::Playing && playback.steered(cx).is_none();
        let fluid = seek_style(cx) == SeekBarStyle::Fluid;
        let streaming = playback.shown_listen_mode(cx).live();
        let (_, total) = playback.shown_time(cx);
        let travel_dp = f32::from(self.seek.travel(cx.theme().metrics.pad)) * self.scale;
        if !playing
            || !fluid
            || streaming
            || self.dragging(cx)
            || cx.reduce_motion()
            || total.is_zero()
            || travel_dp <= 0.
        {
            self.glide = None;
            return;
        }
        let px_per_sec = travel_dp / total.as_secs_f32();
        if px_per_sec <= 0. {
            self.glide = None;
            return;
        }
        let wait = Duration::from_secs_f32(
            (GLIDE_STEP_DP / px_per_sec).clamp(GLIDE_MIN.as_secs_f32(), GLIDE_MAX.as_secs_f32()),
        );
        self.glide = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    }

    /// Redraws when what the timeline shows has changed since the last render.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.shown {
            return;
        }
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
        let held = scrubbed(playback, cx);
        let at = held.unwrap_or_else(|| fraction(paced, total));
        let time_left = self.settings.read(cx).player_bar_time_left();
        Drawn {
            elapsed: elapsed.as_secs(),
            left: match time_left {
                true => total.saturating_sub(elapsed).as_secs(),
                false => 0,
            },
            total: total.as_secs(),
            held,
            fill: (at * travel * self.scale).round() as i64,
            playing: *playback.state() == PlaybackState::Playing && playback.steered(cx).is_none(),
            seekable: playback.has_shown_track(cx) && !playback.shown_listen_mode(cx).live(),
            time_left,
            style: seek_style(cx),
        }
    }

    /// Takes the hover from where the pointer was as a hold on the bar ended, since no move
    /// reached the timeline during the drag and the last one may lie far from it.
    fn let_go(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.over = self.seek.hovered(at, cx.theme().metrics.pad);
        cx.emit(Released(at));
        cx.notify();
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
            Some(_) => (
                theme.text(ui::Text::Small),
                theme.foreground.opacity(CLOCK_INK),
            ),
            None => (theme.text(ui::Text::Tiny), muted),
        };
        let ink = ui::mix(ink, theme.foreground, self.seek.swollen(window, cx));

        let playback = self.playback.read(cx);
        let streaming = playback.shown_listen_mode(cx).live();
        // a Session holding playback for a song this service lacks seeks nowhere either
        let withheld = Sonora::global(cx).listening.read(cx).held().is_some();
        let seekable = playback.has_shown_track(cx) && !streaming && !withheld;
        let held = scrubbed(playback, cx);
        let subject = track_subject(playback, cx);
        let (elapsed, total) = playback.shown_time(cx);
        let (live_elapsed, _) = playback.shown_live_time(cx);
        let time_left = self.settings.read(cx).player_bar_time_left();
        let mut time = SeekTime::of(elapsed, total, held, streaming, time_left);
        let fluid_playing = seek_style(cx) == SeekBarStyle::Fluid
            && *playback.state() == PlaybackState::Playing
            && playback.steered(cx).is_none()
            && held.is_none()
            && !streaming
            && !cx.reduce_motion();
        if fluid_playing {
            time.progress = fraction(live_elapsed, total);
        }
        let playing = playback.shown_place(cx).flows;
        let stand = Stand::new(subject, live_elapsed, playing);
        let leapt = self
            .stood
            .replace(stand)
            .is_some_and(|stood| stood.leapt(&stand, total));
        self.pace_glide(cx);
        let clock_width = clock_text * clock_ems(total, time_left);

        // A drag outranks the last hover, since hover is suspended during a drag and would leave
        // the bubble behind once the pointer slips off the bar or out of the window.
        let bubble = held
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
                .emphasis(Emphasis::Tag)
                .font_features(tabular())
                .text_color(ink)
                .when_else(align_end, |this| this.text_right(), |this| this.text_left())
        };

        let (group_id, elapsed_id) = match self.role {
            RoleKind::PlayerBar => ("player-seek", "player-elapsed"),
            RoleKind::Fullscreen => ("fullscreen-seek", "fullscreen-elapsed"),
        };

        // The remaining or total clock, whichever the settings ask for. A radio station has
        // neither, so it stays blank.
        let closing = |align_end: bool| match (self.role, time_left) {
            (RoleKind::Fullscreen, _) => {
                clock_label("fullscreen-total", time.end.text.clone(), align_end)
                    .when_some(time.end.spoken.clone(), |this, spoken| this.said(spoken))
            }
            (RoleKind::PlayerBar, _) if streaming => {
                clock_label("player-duration", SharedString::default(), align_end)
            }
            (RoleKind::PlayerBar, true) => {
                clock_label("player-time-left", time.end.text.clone(), align_end)
                    .when_some(time.end.spoken.clone(), |this, spoken| this.said(spoken))
            }
            (RoleKind::PlayerBar, false) => clock_label("player-duration", clock(total), align_end),
        };
        let classic = seek_style(cx) == SeekBarStyle::Classic;
        // The slim line rests thin and bare, and swells with its clocks as it opens. A line that
        // swells by itself only comes up to its usual thickness and does the rest under the
        // pointer. A classic line's thumb is part of the line rather than a dot of its own: at rest it is as thick as the
        // line and its colour, and it grows and lightens to a full thumb as the line opens. The
        // line and thumb follow the spring past either end, while colours stay within it.
        let (thickness, pin, dot) = match self.spread {
            Some(spread) if !classic => (
                ISLAND_THIN + (1. - ISLAND_THIN) * spread,
                theme.foreground,
                1.,
            ),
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
        let above = self.above(cx);

        div()
            .id(group_id)
            .role(Role::Group)
            .aria_label(t!("song-position"))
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
                        .child(clock_label(elapsed_id, time.elapsed.clone(), false).opacity(spread))
                        .child(closing(true).opacity(spread)),
                )
            })
            .when(self.spread.is_none(), |this| {
                this.child(clock_label(elapsed_id, time.elapsed.clone(), true))
            })
            .child(
                div().flex_1().min_w_0().child(
                    Scrubber::new(&self.seek, time.progress)
                        .subject(subject)
                        .leaps(leapt)
                        .name(t!("song-position"))
                        .value(time.elapsed.clone())
                        .look(self.swell, cx)
                        .thickness(thickness)
                        .thumb_scale(dot)
                        .colors(theme.progress_bar, empty, pin)
                        .ranges(
                            Sonora::global(cx).sponsorblock.read(cx).ranges(cx),
                            theme.foreground.opacity(0.4),
                        )
                        .enabled(seekable)
                        .when_some(bubble, |this, (at, text)| this.bubble(at, text))
                        .when(self.low, Scrubber::snug)
                        .when_some(above, |this, above| this.reach_above(above))
                        .scrubs(
                            &self.playback,
                            {
                                let timeline = cx.entity().downgrade();
                                move |at, _, cx| {
                                    timeline.update(cx, |this, cx| this.let_go(at, cx)).ok();
                                }
                            },
                            cx,
                        ),
                ),
            )
            .when(self.spread.is_none(), |this| this.child(closing(false)))
            .when(self.role == RoleKind::PlayerBar, |this| {
                this.child(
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
            })
    }
}

/// How wide `text` sets at `size` in the tabular figures the clocks use.
fn clock_width(text: SharedString, size: Pixels, window: &Window) -> Pixels {
    let mut font = window.text_style().font();
    font.features = tabular();
    font.weight = Emphasis::Tag.weight();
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
