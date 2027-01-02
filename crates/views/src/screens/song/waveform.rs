//! How loud a song is along its length, drawn as bars under its hero the way SoundCloud draws
//! it, with the faces of whoever commented along it and what they said as playback passes them.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::accesskit::{Action, ActionData, Role};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, DragMoveEvent, Empty, Entity, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, SharedString, Task, Window, canvas, div,
    fill, point, px, rems, size,
};
use i18n::t;
use music::{Comment, Track};
use state::{Playback, PlaybackState, SongDetail};
use ui::{
    ActiveTheme as _, Emphasis, Emphasized as _, Glass as _, Motion, Motioned as _, Text, clock,
};

use super::play_from;
use crate::chrome::jam;
use crate::shared::animation;
use crate::shared::page::Page;

/// How wide a bar is and how far it stands from the next.
const BAR: Pixels = px(2.);
const GAP: Pixels = px(2.);
/// How tall the bars stand at the loudest, in rems.
const HEIGHT: f32 = 4.;
/// How much of that height the quietest bar keeps, so silence still shows where the song runs.
const FLOOR: f32 = 0.04;
/// How much of the height the quiet end of a song's own range keeps once its levels are spread
/// over that range, and how much of the song counts as quieter than that end.
const QUIET: f32 = 0.2;
const QUIET_SHARE: f32 = 0.1;
/// How strongly the bars show that are neither played nor under the pointer, and those the
/// pointer has passed.
const REST: f32 = 0.28;
const OVER: f32 = 0.55;
/// How large a commenter's face is under the bars, in the small text of the page.
const FACE: f32 = 1.5;
/// How far apart two faces stand at the least, as a share of a face.
const FACE_GAP: f32 = 0.25;
/// How far one press of a screen reader's step moves through the song.
const STEP: f32 = 0.05;
/// Over how many bars the played colour runs out at the playhead, so the fill flows along the
/// bars rather than switching them on one by one.
const EDGE: f32 = 3.;
/// How many steps of that flow a bar is redrawn in while the song plays.
const SHADES: f32 = 4.;
/// How many bars playback has to jump before the fill glides there rather than follows.
const JUMP: f32 = 3.;
/// How often a playing song is asked where it is, in ticks of the shared animation clock.
const BEAT: u32 = 6;
/// How many bars behind the playhead the played colour stays at its brightest, and how strong
/// it is further back, so the playhead leads a glow along the song.
const TAIL: f32 = 48.;
const WAKE: f32 = 0.7;
/// How long a bar takes to rise as a waveform first shows, and how much later the last bar
/// starts than the first.
const RISE: Duration = Duration::from_millis(450);
const STAGGER: Duration = Duration::from_millis(400);
/// How tall the bars stand while the waveform is still being read, as a share of the loudest,
/// and how strongly they show next to bars at rest. The real bars grow out of them.
const WAITING: f32 = 0.3;
const WAITING_INK: f32 = 0.5;
/// How long a comment stays up once playback has passed it, and how long it keeps its place
/// before a later one may take it.
const LINGER: Duration = Duration::from_secs(5);
const HOLD: Duration = Duration::from_secs(2);
/// How wide a comment that is up may grow and how much of that its author's name may take,
/// in rems.
const POP: f32 = 34.;
const POP_NAME: f32 = 9.;
/// How far a comment that is up stands around its face, in rems, and the border `border_1`
/// draws around that.
const POP_PAD: f32 = 0.25;
const RIM: Pixels = px(1.);

/// The waveform of the open song: its bars, which fill as it plays and play it from wherever
/// they are pressed, over the faces of the listeners who commented at those moments. As
/// playback reaches a comment, what it says comes up beside its face. It follows the position
/// on its own beat and redraws only when the fill or the comment changes, so a playing song
/// does not redraw its page on every frame, and a page that is off screen not at all.
pub(crate) struct Waveform {
    detail: Entity<SongDetail>,
    playback: Entity<Playback>,
    /// Where the bars were last painted, which tells the moment under the pointer.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// How far along the song the pointer rests, from 0 to 1.
    over: Option<f32>,
    /// What of the playing song the last render drew.
    seen: Seen,
    /// How far along the song the fill was last drawn, from 0 to 1.
    shown: Option<f32>,
    /// The fill on its way to where playback jumped.
    glide: Option<Glide>,
    /// The levels whose bars have risen, and when they started to. Holding them tells the
    /// same song loaded again from the one that never left the page.
    risen: Option<(Rc<Vec<f32>>, Instant)>,
    /// Whether the bars stood waiting for the waveform that is drawn or to come, so they grow
    /// out of where they waited rather than from nothing.
    waited: bool,
    /// How far along the song a drag over the bars has the fill, from 0 to 1, until it lets
    /// go and the song plays from there.
    held: Option<f32>,
    /// The comment that is up, and the one going away with the moment it started to.
    pop: Option<Comment>,
    leaving: Option<(Comment, Instant)>,
    /// The comment whose face the pointer rests on.
    hovered: Option<String>,
    /// The wait for the next look at a playing song.
    beat: Option<Task<()>>,
    /// Whether the bars were laid out since a redraw was last asked for, and whether one was.
    /// A page that is asked and does not draw is not on screen, and is left alone until it is.
    drawn: Rc<Cell<bool>>,
    asked: bool,
}

/// What of a playing song a render draws: the step of the fill's flow and the comment up.
#[derive(Default, PartialEq)]
struct Seen {
    shade: Option<usize>,
    pop: Option<String>,
}

/// The fill travelling to a moment playback jumped to.
#[derive(Clone, Copy)]
struct Glide {
    from: f32,
    /// Where playback was when the fill was last drawn, which tells a second jump on the way.
    aim: f32,
    started: Instant,
}

impl Waveform {
    pub(crate) fn new(
        detail: Entity<SongDetail>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&playback, |this, _, cx| this.follow(cx))
            .detach();
        Self {
            detail,
            playback,
            bounds: Rc::default(),
            over: None,
            seen: Seen::default(),
            shown: None,
            glide: None,
            risen: None,
            waited: false,
            held: None,
            pop: None,
            leaving: None,
            hovered: None,
            beat: None,
            drawn: Rc::default(),
            asked: false,
        }
    }

    /// Redraws when playback has moved the fill a step on or reached another comment, and
    /// keeps looking while the song plays.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.seen(cx) != self.seen {
            if self.asked && !self.drawn.get() {
                self.beat = None;
                return;
            }
            self.asked = true;
            self.drawn.set(false);
            cx.notify();
        }
        self.keep_time(cx);
    }

    /// Looks at a playing song a few times a second, since its position reports come too
    /// rarely for a fill that flows. Nothing waits while the song rests or motion is reduced.
    fn keep_time(&mut self, cx: &mut Context<Self>) {
        let playing = *self.playback.read(cx).state() == PlaybackState::Playing;
        if !playing || self.position(cx).is_none() || !ui::motion::animates(cx) {
            self.beat = None;
            return;
        }
        if self.beat.is_some() {
            return;
        }
        let tick = animation::next(BEAT, cx);
        self.beat = Some(cx.spawn(async move |this, cx| {
            tick.await;
            this.update(cx, |this, cx| {
                this.beat = None;
                this.follow(cx);
            })
            .ok();
        }));
    }

    /// Where playback is in the open song and how long the song is, while it is the song
    /// playing and its waveform is there to draw.
    fn position(&self, cx: &App) -> Option<(Duration, Duration)> {
        let playback = self.playback.read(cx);
        let detail = self.detail.read(cx);
        let track = detail.track()?;
        detail.waveform()?;
        let playing = playback.track()?;
        if playing.id != track.id || track.duration.is_zero() {
            return None;
        }
        Some((playback.live_position(), track.duration))
    }

    /// How far through the open song playback is, from 0 to 1, while it is the song playing.
    fn played(&self, cx: &App) -> Option<f32> {
        self.position(cx)
            .map(|(position, length)| position.div_duration_f32(length))
    }

    /// What of the playing song a render would draw now, over the bars last painted.
    fn seen(&self, cx: &App) -> Seen {
        let Some((position, length)) = self.position(cx) else {
            return Seen::default();
        };
        let steps = match ui::motion::animates(cx) {
            true => SHADES,
            false => 1.,
        };
        let bars = bars(self.bounds.get().size.width) as f32;
        let pinned = self.detail.read(cx).pinned();
        Seen {
            shade: Some((position.div_duration_f32(length) * bars * steps) as usize),
            pop: popped(pinned, position, length).map(|comment| comment.id.clone()),
        }
    }

    /// How far along the song the fill draws now that playback is at `played`: there, or on
    /// the way there for a moment after playback jumped, asking for frames while it travels.
    fn fill(
        &mut self,
        played: Option<f32>,
        bars: usize,
        window: &mut Window,
        cx: &App,
    ) -> Option<f32> {
        let Some(played) = played else {
            (self.shown, self.glide) = (None, None);
            return None;
        };
        let last = self.shown.unwrap_or_default();
        let jumped = |from: f32| (played - from).abs() * bars as f32 > JUMP;
        let aim = self.glide.map_or(last, |glide| glide.aim);
        self.glide = match (jumped(aim) && ui::motion::animates(cx), self.glide) {
            (true, _) => Some(Glide {
                from: last,
                aim: played,
                started: Instant::now(),
            }),
            (false, glide) => glide.map(|glide| Glide {
                aim: played,
                ..glide
            }),
        };
        let travelled = self.glide.map(|glide| {
            let span = Motion::Slow.span().as_secs_f32().max(f32::EPSILON);
            (glide, glide.started.elapsed().as_secs_f32() / span)
        });
        let shown = match travelled {
            Some((glide, gone)) if gone < 1. => {
                window.request_animation_frame();
                glide.from + (played - glide.from) * ui::ease_out_cubic(gone)
            }
            _ => {
                self.glide = None;
                played
            }
        };
        self.shown = Some(shown);
        Some(shown)
    }

    /// How long the bars of `levels` have been rising, while they still are. The bars rise
    /// each time a waveform arrives, for another song or for the same one loaded again, and
    /// not when the page comes back to the one it kept. Whatever was drawn of the waveform
    /// before is forgotten then.
    fn rising(&mut self, levels: &Rc<Vec<f32>>, window: &mut Window, cx: &App) -> Option<Duration> {
        if self
            .risen
            .as_ref()
            .is_none_or(|(risen, _)| !Rc::ptr_eq(risen, levels))
        {
            self.risen = Some((levels.clone(), Instant::now()));
            (self.over, self.shown, self.glide, self.held) = (None, None, None, None);
            (self.pop, self.leaving, self.hovered) = (None, None, None);
        }
        let elapsed = self.risen.as_ref()?.1.elapsed();
        if !ui::motion::animates(cx) || elapsed >= ui::paced(RISE + STAGGER) {
            return None;
        }
        window.request_animation_frame();
        Some(elapsed)
    }

    /// The comments to draw beside their faces: the one that is up, which is the one under the
    /// pointer or else the one playback is passing, and the one it replaced as it fades.
    fn pops(
        &mut self,
        pinned: &[Comment],
        track: &Track,
        width: Pixels,
        face: Pixels,
        window: &mut Window,
        cx: &App,
    ) -> Vec<AnyElement> {
        // a song with no length has no moment to stand a comment at
        if track.duration.is_zero() {
            return Vec::new();
        }
        let hovered = self.hovered.as_deref();
        let up = match hovered {
            Some(id) => pinned.iter().find(|comment| comment.id == id),
            None => self
                .position(cx)
                .and_then(|(position, length)| popped(pinned, position, length)),
        };
        if up.map(|comment| &comment.id) != self.pop.as_ref().map(|comment| &comment.id) {
            let gone = self.pop.take().filter(|_| ui::motion::animates(cx));
            self.leaving = gone.map(|comment| (comment, Instant::now()));
            self.pop = up.cloned();
        }
        let fade = Motion::Base.span().as_secs_f32().max(f32::EPSILON);
        let faded = self
            .leaving
            .as_ref()
            .map(|(_, since)| since.elapsed().as_secs_f32() / fade);
        if faded.is_some_and(|faded| faded >= 1.) {
            self.leaving = None;
        }
        let place = |comment: &Comment| {
            let at = comment.at.unwrap_or_default();
            Pop::new(comment, left(at, track.duration, width, face), width, face)
        };
        let mut pops = Vec::new();
        if let (Some((comment, _)), Some(faded)) = (&self.leaving, faded) {
            window.request_animation_frame();
            pops.push(place(comment).leaving(faded).into_any_element());
        }
        if let Some(comment) = &self.pop {
            pops.push(place(comment).into_any_element());
        }
        pops
    }

    /// Takes the fill to `position`, where a press or a drag over the bars has the pointer.
    fn hold(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let share = self.share(position);
        if self.held != Some(share) {
            (self.held, self.over) = (Some(share), Some(share));
            cx.notify();
        }
    }

    /// Plays the open song from `position`, where a press or a drag that held the fill let go.
    /// A drag that ends on its first move never told where it went, so the release does.
    fn let_go(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.held.take().is_none() {
            return;
        }
        self.play(self.share(position), cx);
        cx.notify();
    }

    /// Plays the open song from `share` of its length.
    fn play(&self, share: f32, cx: &mut Context<Self>) {
        let Some(track) = self.detail.read(cx).track().cloned() else {
            return;
        };
        let at = track.duration.mul_f32(share.clamp(0., 1.));
        play_from(&self.playback, &track, at, cx);
    }

    /// How far along the bars `position` is, from 0 to 1.
    fn share(&self, position: Point<Pixels>) -> f32 {
        let bounds = self.bounds.get();
        match bounds.size.width > Pixels::ZERO {
            true => ((position.x - bounds.left()) / bounds.size.width).clamp(0., 1.),
            false => 0.,
        }
    }

    /// The faces of the listeners who commented along `track`, each under its moment on bars
    /// `width` wide. Where comments crowd, the first of them shows. A face brings its comment
    /// up while the pointer rests on it, and plays the song from its moment when pressed, where
    /// the song can be played.
    fn faces(
        &self,
        pinned: &[Comment],
        track: &Track,
        width: Pixels,
        face: Pixels,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let apart = face * (1. + FACE_GAP);
        let mut last: Option<Pixels> = None;
        let mut faces = Vec::new();
        if track.duration.is_zero() {
            return faces;
        }
        for comment in pinned {
            let Some(at) = comment.at.filter(|at| *at <= track.duration) else {
                continue;
            };
            let left = left(at, track.duration, width, face);
            if last.is_some_and(|last| left - last < apart) {
                continue;
            }
            last = Some(left);
            let time = clock(at);
            let name = comment.author.name.as_str();
            let (playback, song) = (self.playback.clone(), track.clone());
            let id = comment.id.clone();
            faces.push(
                div()
                    .id(SharedString::from(format!("song-waveform-{}", comment.id)))
                    .role(Role::Button)
                    .aria_label(t!(
                        "comments-row-at",
                        name = name,
                        time = time.as_ref(),
                        text = comment.body.as_str()
                    ))
                    .absolute()
                    .top_0()
                    .left(left)
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        match *hovered {
                            true => this.hovered = Some(id.clone()),
                            false if this.hovered.as_ref() == Some(&id) => this.hovered = None,
                            false => return,
                        }
                        cx.notify();
                    }))
                    .when(track.playable, |this| {
                        this.cursor_pointer()
                            .on_click(move |_, _, cx| play_from(&playback, &song, at, cx))
                    })
                    .child(jam::adder_face(&comment.author, face))
                    .into_any_element(),
            );
        }
        faces
    }
}

impl Render for Waveform {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let detail = self.detail.read(cx);
        let (Some(levels), Some(track)) = (detail.waveform().cloned(), detail.track().cloned())
        else {
            self.waited = detail.waveform_loading();
            return match self.waited {
                true => waiting(theme.text(Text::Small) * FACE, cx),
                false => Empty.into_any_element(),
            };
        };
        let pinned = detail.pinned().clone();
        let played = self.played(cx);
        self.seen = self.seen(cx);
        self.keep_time(cx);
        let position = track.duration.mul_f32(played.unwrap_or_default());
        let width = Page::content_width(window, theme.metrics.inset * 2., cx);
        let face = theme.text(Text::Small) * FACE;
        let rising = self.rising(&levels, window, cx);
        let seekable = track.playable && !track.duration.is_zero();
        let over = self.over;
        let waited = self.waited;
        // a drag holds the fill under the pointer, and playback takes it back from there
        let shown = match self.held {
            Some(held) => {
                (self.shown, self.glide) = (Some(held), None);
                Some(held)
            }
            None => self.fill(played, bars(width), window, cx),
        };
        let faces = self.faces(&pinned, &track, width, face, cx);
        let pops = self.pops(&pinned, &track, width, face, window, cx);

        let range = range(&levels);
        let (bounds, drawn) = (self.bounds.clone(), self.drawn.clone());
        let (filled, passed, rest) = (
            theme.progress_bar,
            theme.foreground.opacity(OVER),
            theme.foreground.opacity(REST),
        );
        let drawn = canvas(
            move |painted, _, _| {
                bounds.set(painted);
                drawn.set(true);
            },
            move |painted, _, window, _| {
                let count = bars(painted.size.width);
                let left = ui::snapped(painted.left(), window);
                let head = shown.map(|shown| shown * count as f32);
                for bar in 0..count {
                    let share = (bar as f32 + 0.5) / count as f32;
                    let grown = rising.map_or(1., |elapsed| risen(share, elapsed));
                    let level = spread(level(&levels, bar, count), range);
                    // bars that waited for the waveform grow from where they stood, and the
                    // others from nothing
                    let (from, ink) = match waited {
                        true => (WAITING, WAITING_INK + (1. - WAITING_INK) * grown),
                        false => (0., 1.),
                    };
                    let level = (from + (level - from) * grown).max(FLOOR);
                    let height = painted.size.height * level;
                    let base = match over {
                        Some(over) if share <= over => passed,
                        _ => rest.opacity(ink),
                    };
                    let color = match head.map(|head| (lit(bar, head), glow(bar, head))) {
                        Some((lit, glow)) if lit >= 1. => filled.opacity(glow),
                        Some((lit, glow)) if lit > 0. => ui::mix(base, filled.opacity(glow), lit),
                        _ => base,
                    };
                    let origin = point(
                        left + (BAR + GAP) * bar as f32,
                        painted.top() + (painted.size.height - height) / 2.,
                    );
                    window.paint_quad(
                        fill(Bounds::new(origin, size(BAR, height)), color).corner_radii(BAR / 2.),
                    );
                }
            },
        )
        .size_full();

        let stepped = |by: f32| {
            let me = cx.weak_entity();
            move |_: Option<&ActionData>, _: &mut Window, cx: &mut gpui::App| {
                me.update(cx, |this, cx| {
                    let from = this.played(cx).unwrap_or_default();
                    this.play(from + by, cx);
                })
                .ok();
            }
        };

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("song-waveform")
                    .w_full()
                    .h(rems(HEIGHT))
                    // a song that cannot play, or whose length nobody knows, only shows its bars
                    .when(seekable, |this| {
                        this.role(Role::Slider)
                            .aria_label(t!("song-waveform"))
                            .aria_value(clock(position))
                            .aria_numeric_value(f64::from(played.unwrap_or_default()))
                            .aria_min_numeric_value(0.)
                            .aria_max_numeric_value(1.)
                            .aria_numeric_value_step(f64::from(STEP))
                            .on_a11y_action(Action::Increment, stepped(STEP))
                            .on_a11y_action(Action::Decrement, stepped(-STEP))
                            .cursor_pointer()
                            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                let over = Some(this.share(event.position));
                                if this.over != over {
                                    this.over = over;
                                    cx.notify();
                                }
                            }))
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if !hovered && this.over.take().is_some() {
                                    cx.notify();
                                }
                            }))
                            // a press takes the fill, a drag carries it along and letting go plays the
                            // song from there, as the player's own seek bar does
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                    this.hold(event.position, cx);
                                }),
                            )
                            .on_drag(Grab, |grab, _, _, cx| cx.new(|_| grab.clone()))
                            .on_drag_move(cx.listener(
                                |this, event: &DragMoveEvent<Grab>, _, cx| {
                                    if this.held.is_some() {
                                        this.hold(event.event.position, cx);
                                    }
                                },
                            ))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                                    this.let_go(event.position, cx)
                                }),
                            )
                            .on_mouse_up_out(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                                    this.let_go(event.position, cx)
                                }),
                            )
                    })
                    .child(drawn),
            )
            .when(!faces.is_empty(), |this| {
                this.child(
                    div()
                        .relative()
                        .w_full()
                        .h(face)
                        .children(faces)
                        .children(pops),
                )
            })
            .into_any_element()
    }
}

/// What a drag over the bars carries: nothing to see, only the hold on the fill.
#[derive(Clone)]
struct Grab;

impl Render for Grab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The waveform while it is still being read: an even band of faint bars where the real ones
/// grow from once they arrive, over the room of the row of faces `face` tall. The page under
/// it keeps its place when the waveform comes in, and closes up by that row for a song nobody
/// commented along.
fn waiting(face: Pixels, cx: &App) -> AnyElement {
    let ink = cx.theme().foreground.opacity(REST).opacity(WAITING_INK);
    let band = canvas(
        |_, _, _| {},
        move |painted, _, window, _| {
            let left = ui::snapped(painted.left(), window);
            let height = painted.size.height * WAITING;
            for bar in 0..bars(painted.size.width) {
                let origin = point(
                    left + (BAR + GAP) * bar as f32,
                    painted.top() + (painted.size.height - height) / 2.,
                );
                window.paint_quad(
                    fill(Bounds::new(origin, size(BAR, height)), ink).corner_radii(BAR / 2.),
                );
            }
        },
    )
    .size_full();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().w_full().h(rems(HEIGHT)).child(band))
        .child(div().h(face))
        .into_any_element()
}

/// A comment up beside its face on the row under the bars: the face, who wrote it and the
/// start of what it says on one line. It opens out of the face towards the wider side of the
/// row and draws over the faces beside it. The pointer passes through it to those faces, and
/// screen readers hear the comment from its face.
#[derive(IntoElement)]
struct Pop {
    comment: Comment,
    /// Where its face stands on the row, how wide the row is and how large a face.
    left: Pixels,
    row: Pixels,
    face: Pixels,
    /// How far gone it is, from 0 to 1, once another comment or none has taken its place.
    leaving: Option<f32>,
}

impl Pop {
    fn new(comment: &Comment, left: Pixels, row: Pixels, face: Pixels) -> Self {
        Self {
            comment: comment.clone(),
            left,
            row,
            face,
            leaving: None,
        }
    }

    /// Draws it fading away, `gone` of the way out.
    fn leaving(mut self, gone: f32) -> Self {
        self.leaving = Some(gone.clamp(0., 1.));
        self
    }
}

impl RenderOnce for Pop {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let rem = window.rem_size();
        let around = rems(POP_PAD).to_pixels(rem) + RIM;
        let forward = self.left + self.face / 2. <= self.row / 2.;
        let room = match forward {
            true => self.row - self.left,
            false => self.left + self.face,
        };
        let (closed, open) = (
            self.face + around * 2.,
            (room + around).min(rems(POP).to_pixels(rem)),
        );
        let portrait = div()
            .flex_none()
            .child(jam::adder_face(&self.comment.author, self.face));
        let said = div()
            .flex()
            .gap_1p5()
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .max_w(rems(POP_NAME))
                    .emphasis(Emphasis::Title)
                    .child(ui::ClippedText::new(
                        "author",
                        self.comment.author.name.clone(),
                    )),
            )
            .child(div().min_w_0().child(ui::ClippedText::new(
                "body",
                self.comment.body.replace(['\n', '\r'], " "),
            )));
        let line = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .max_w(open - around * 2.)
            .map(|line| match forward {
                true => line.pr_2().child(portrait).child(said),
                false => line.pl_2().child(said).child(portrait),
            });
        let pill = div()
            .popover_surface(cx)
            .absolute()
            .top(-around)
            .map(|pill| match forward {
                true => pill.left(self.left - around),
                false => pill
                    .right(self.row - self.left - self.face - around)
                    .justify_end(),
            })
            .flex()
            .p(rems(POP_PAD))
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .overflow_hidden()
            .text_size(theme.text(Text::Small))
            .child(line);
        match (self.leaving, ui::motion::animates(cx)) {
            (Some(gone), _) => pill.max_w(open).opacity(1. - gone).into_any_element(),
            (None, false) => pill.max_w(open).into_any_element(),
            (None, true) => pill
                .motion(
                    SharedString::from(format!("song-waveform-pop-{}", self.comment.id)),
                    Motion::Slow,
                    move |pill, shown| pill.max_w(closed + (open - closed) * shown).opacity(shown),
                )
                .into_any_element(),
        }
    }
}

/// Where the face of a comment left at `at` of a song `length` long stands on a row `width`
/// wide: centred under its moment, and inside the row at either end.
fn left(at: Duration, length: Duration, width: Pixels, face: Pixels) -> Pixels {
    (width * at.div_duration_f32(length) - face / 2.)
        .clamp(Pixels::ZERO, (width - face).max(Pixels::ZERO))
}

/// The comment playback at `position` of a song `length` long is passing, of those `pinned`
/// in the order of their moments: the latest it has reached, for as long as `LINGER` after.
/// Where comments crowd, one keeps its place for `HOLD` before a later one takes it, so they
/// can be read rather than flicker by.
fn popped(pinned: &[Comment], position: Duration, length: Duration) -> Option<&Comment> {
    // the comment that is up with the moment it came up, and the latest one waiting its turn
    let mut up: Option<(&Comment, Duration)> = None;
    let mut waiting: Option<&Comment> = None;
    for comment in pinned {
        let Some(at) = comment.at.filter(|at| *at <= length) else {
            continue;
        };
        if at > position {
            break;
        }
        // the one that waited took its turn before this moment came
        if let Some((_, since)) = up
            && since + HOLD < at
            && let Some(next) = waiting.take()
        {
            up = Some((next, since + HOLD));
        }
        match up {
            Some((_, since)) if at < since + HOLD => waiting = Some(comment),
            _ => (up, waiting) = (Some((comment, at)), None),
        }
    }
    if let Some((_, since)) = up
        && since + HOLD <= position
        && let Some(next) = waiting
    {
        up = Some((next, since + HOLD));
    }
    up.map(|(comment, _)| comment).filter(|comment| {
        comment
            .at
            .is_some_and(|at| position.saturating_sub(at) < LINGER)
    })
}

/// How much of the played colour bar `bar` takes with the playhead `head` bars along, from 0
/// to 1: the colour runs out over `EDGE` bars around the playhead.
fn lit(bar: usize, head: f32) -> f32 {
    ((head - bar as f32 - 0.5) / EDGE + 0.5).clamp(0., 1.)
}

/// How strong the played colour is on bar `bar` with the playhead `head` bars along: full at
/// the playhead, easing down to `WAKE` over the `TAIL` bars behind it.
fn glow(bar: usize, head: f32) -> f32 {
    let behind = ((head - bar as f32) / TAIL).clamp(0., 1.);
    1. - (1. - WAKE) * ui::ease_out_cubic(behind)
}

/// How much of its height the bar at `share` of the way along has risen to, `elapsed` after
/// the waveform showed. The bars rise one after another from the start of the song.
fn risen(share: f32, elapsed: Duration) -> f32 {
    let waited = ui::paced(STAGGER).mul_f32(share.clamp(0., 1.));
    let rise = ui::paced(RISE).as_secs_f32().max(f32::EPSILON);
    ui::ease_out_cubic(elapsed.saturating_sub(waited).as_secs_f32() / rise)
}

/// How many bars fit across `width`.
fn bars(width: Pixels) -> usize {
    ((width + GAP) / (BAR + GAP)).max(0.) as usize
}

/// How loud the song is across bar `bar` of `count`: the loudest of the `levels` that fall on
/// it, so a short peak is not lost between two bars.
fn level(levels: &[f32], bar: usize, count: usize) -> f32 {
    let from = bar * levels.len() / count.max(1);
    let to = ((bar + 1) * levels.len() / count.max(1)).max(from + 1);
    levels
        .get(from..to.min(levels.len()))
        .unwrap_or_default()
        .iter()
        .copied()
        .fold(0., f32::max)
}

/// The range a song's levels are spread over: from the level its quietest tenth stays under
/// up to its loudest. A mastered song sits near full loudness all along, so drawn as it is
/// its waveform is one slab. Spread over its own range it shows where the song rises and
/// falls.
fn range(levels: &[f32]) -> (f32, f32) {
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    let low = sorted
        .get((sorted.len() as f32 * QUIET_SHARE) as usize)
        .copied()
        .unwrap_or_default();
    (low, sorted.last().copied().unwrap_or_default())
}

/// How tall `level` draws within a song whose levels span `low` to `high`, as a share of the
/// full height: the range itself fills what is above `QUIET`, and anything quieter shrinks
/// from there towards nothing, so silence still reads as silence.
fn spread(level: f32, (low, high): (f32, f32)) -> f32 {
    if high <= low {
        return level;
    }
    match level < low {
        true => QUIET * level / low,
        false => QUIET + (1. - QUIET) * (level - low) / (high - low),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loud_song_is_spread_over_its_own_range() {
        let range = (0.8, 1.);
        assert_eq!(spread(1., range), 1.);
        assert_eq!(spread(0.8, range), QUIET);
        assert!((spread(0.4, range) - QUIET / 2.).abs() < f32::EPSILON);
        assert_eq!(spread(0., range), 0.);
        // a song of one level has no range to spread over
        assert_eq!(spread(0.5, (0.5, 0.5)), 0.5);
    }

    #[test]
    fn a_comment_is_up_while_playback_passes_it() {
        let comment = |id: &str, at: u64| Comment {
            id: id.into(),
            at: Some(Duration::from_secs(at)),
            ..Default::default()
        };
        let pinned = [
            comment("a", 10),
            comment("b", 11),
            comment("c", 13),
            comment("late", 90),
        ];
        let length = Duration::from_secs(60);
        let up = |at: u64| {
            popped(&pinned, Duration::from_secs(at), length).map(|comment| comment.id.as_str())
        };
        assert_eq!(up(9), None);
        assert_eq!(up(10), Some("a"));
        // one a second later waits for the first to be read, then takes its turn
        assert_eq!(up(11), Some("a"));
        assert_eq!(up(12), Some("b"));
        assert_eq!(up(13), Some("b"));
        assert_eq!(up(14), Some("c"));
        assert_eq!(up(17), Some("c"));
        assert_eq!(up(18), None);
        // a comment past the end of the song never comes up
        assert_eq!(popped(&pinned, Duration::from_secs(91), length), None);
    }

    #[test]
    fn the_played_colour_runs_out_around_the_playhead() {
        assert_eq!(lit(10, 20.), 1.);
        assert_eq!(lit(30, 20.), 0.);
        // the bar the playhead is halfway through is halfway lit
        assert!((lit(20, 20.5) - 0.5).abs() < f32::EPSILON);
        assert!(lit(19, 20.5) > lit(20, 20.5) && lit(20, 20.5) > lit(21, 20.5));
    }

    #[test]
    fn a_bar_takes_the_loudest_level_under_it() {
        let levels = [0.1, 0.9, 0.2, 0.3, 0.5, 0.4];
        let drawn: Vec<f32> = (0..3).map(|bar| level(&levels, bar, 3)).collect();
        assert_eq!(drawn, [0.9, 0.3, 0.5]);
        // more bars than levels repeat a level rather than draw nothing
        assert_eq!(level(&levels, 5, 12), 0.2);
    }
}
