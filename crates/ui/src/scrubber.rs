use crate::emphasis::{Emphasis, Emphasized as _};
use crate::metrics::{Text, snapped};
use crate::motion::{Springs, Sprung};
use crate::theme::ActiveTheme as _;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Background, Bounds, Corners, Div, DragMoveEvent, ElementId, Empty, Hitbox, HitboxBehavior,
    Hsla, Modifiers, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Render, SharedString, Stateful, StyleRefinement, TouchDragEvent, TouchPhase,
    Window, canvas, div, fill, linear_color_stop, linear_gradient, point, px, relative,
};

const TRACK: f32 = 0.5;
const THUMB: f32 = 1.5;
const HIT: f32 = 3.;
const BUBBLE: f32 = 7.;
/// How far the bubble stands off the track unless `lift` says otherwise.
const LIFT: Pixels = px(12.);
/// How far one screen reader step moves the slider, as a share of its length.
const STEP: f32 = 0.05;
/// How far towards its held size a swelling bar grows under a pointer that has not pressed it.
const HOVERED: f32 = 0.4;
/// How close to its place the spring of a swelling bar comes to count as landed.
const GRIP_REST: f32 = 8e-3;
/// How solid the filled part of a swelling bar is at rest. Held, it is all there.
const DIM: f32 = 0.74;
/// How much of the page's ground covers a skipped section that has already played.
const PASSED: f32 = 0.45;

type Slide = Box<dyn Fn(&f32, &mut Window, &mut App) + 'static>;
type Release = Box<dyn Fn(&MouseUpEvent, &mut Window, &mut App) + 'static>;
type Signal = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

fn track(pad: Pixels) -> Pixels {
    px((pad / px(1.) * TRACK).round())
}

fn thumb(pad: Pixels) -> Pixels {
    px((pad / px(1.) * THUMB).round())
}

fn hit(pad: Pixels) -> Pixels {
    px((pad / px(1.) * HIT).round())
}

#[derive(Clone)]
struct Grab(SharedString);

impl Render for Grab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// How large a scrubber drawn as a swelling bar stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swell {
    /// As thin as the usual track at rest, for a bar among other controls.
    Slim,
    /// Thicker at rest and held, for a seek line that stands on its own.
    Large,
}

impl Swell {
    /// How thick the bar is at rest, in pads.
    fn rest(self) -> f32 {
        match self {
            Self::Slim => TRACK,
            Self::Large => 0.75,
        }
    }

    /// How much thicker the bar is while held, in pads.
    fn growth(self) -> f32 {
        match self {
            Self::Slim => 0.625,
            Self::Large => 0.75,
        }
    }

    /// How far each end of a held bar goes out, in pads.
    fn reach(self) -> f32 {
        match self {
            Self::Slim => 0.25,
            Self::Large => 0.5,
        }
    }
}

/// How the fill of a swelling bar follows its target fraction.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Follow {
    /// Tracking external playback or volume directly.
    Idle,
    /// Gliding on a quick critically-damped spring toward the pointer that pressed it, or toward
    /// its owner's fraction once the bar is let go of.
    Gliding,
    /// Actively dragged after catching up to the pointer, following it with no lag.
    Dragging,
}

/// What a swelling bar keeps between frames: whether the pointer is over it or holds it, how
/// far it has swollen, and where its animated fill stands.
struct Grip {
    hovered: Cell<bool>,
    /// Whether the pointer holds the scrubber, in either look.
    held: Cell<bool>,
    /// Whether a touch drag claimed this scrubber, so its moves and release are followed.
    /// Kept here, not in a render closure: the press itself redraws, and a flag redrawn
    /// fresh each frame would read unclaimed by the first move.
    touch_claimed: Cell<bool>,
    /// What to call when a hold ends without a release, as last drawn.
    lost: RefCell<Option<Signal>>,
    /// Whether the pointer has moved since pressing, so catching up locks straight into dragging.
    dragged: Cell<bool>,
    /// From 0 at rest to 1 held. The spring goes a little past both.
    swollen: Cell<Sprung>,
    /// Whether the scrubber last drew as a swelling bar, whose line runs from edge to edge with no
    /// thumb to leave room for.
    thumbless: Cell<bool>,
    /// Where the fill stands visually, initialized from the first rendered fraction.
    fill: Cell<Option<Sprung>>,
    follow: Cell<Follow>,
    /// Whether the fill glides to a value set from elsewhere, see [`Scrubber::glides`].
    glides: Cell<bool>,
    /// The latest pointer target while held.
    drag_target: Cell<Option<f32>>,
    /// The subject key last rendered, so a song change or mute toggle resets the fill cleanly.
    subject: Cell<Option<u64>>,
    /// The bar length in device pixels as last drawn, for pixel-scale stopping thresholds.
    length_dp: Cell<f32>,
}

pub struct ScrubberState {
    id: SharedString,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    grip: Rc<Grip>,
}

impl ScrubberState {
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            bounds: Rc::new(Cell::new(Bounds::default())),
            grip: Rc::new(Grip {
                hovered: Cell::new(false),
                held: Cell::new(false),
                touch_claimed: Cell::new(false),
                lost: RefCell::new(None),
                dragged: Cell::new(false),
                swollen: Cell::new(Sprung::at(0.)),
                thumbless: Cell::new(false),
                fill: Cell::new(None),
                follow: Cell::new(Follow::Idle),
                glides: Cell::new(false),
                drag_target: Cell::new(None),
                subject: Cell::new(None),
                length_dp: Cell::new(0.),
            }),
        }
    }

    /// How far a scrubber drawn with [`Scrubber::swells`] has swollen, from 0 at rest to 1 held and
    /// a little past both, for what grows brighter along with it. Call it while drawing, since it
    /// steps the spring and asks for the next frame while that moves. A scrubber with a thumb
    /// stays at 0.
    pub fn swollen(&self, window: &Window, cx: &App) -> f32 {
        let grip = &self.grip;
        let target = match (grip.held.get(), grip.hovered.get()) {
            _ if !grip.thumbless.get() => 0.,
            (true, _) => 1.,
            (false, true) => HOVERED,
            (false, false) => 0.,
        };
        let mut swollen = grip.swollen.get();
        let at = swollen.follow(target, Springs::grip(), GRIP_REST, window, cx);
        grip.swollen.set(swollen);
        at
    }

    /// How much of the line's length the thumb takes, half of it at either end.
    fn pin(&self, pad: Pixels) -> Pixels {
        match self.grip.thumbless.get() {
            true => Pixels::ZERO,
            false => thumb(pad),
        }
    }

    pub fn hovered(&self, position: Point<Pixels>, pad: Pixels) -> Option<f32> {
        self.bounds
            .get()
            .contains(&position)
            .then(|| self.fraction_at(position.x, pad))
    }

    /// How far the thumb of a horizontal scrubber, or the end of its fill, moves from one end to
    /// the other, as last drawn. It is zero before the first paint.
    pub fn travel(&self, pad: Pixels) -> Pixels {
        (self.bounds.get().size.width - self.pin(pad)).max(px(0.))
    }

    fn fraction_at(&self, x: Pixels, pad: Pixels) -> f32 {
        let bounds = self.bounds.get();
        let pin = self.pin(pad);
        let travel = self.travel(pad);
        if travel <= px(0.) {
            return 0.;
        }
        ((x - bounds.origin.x - pin / 2.) / travel).clamp(0., 1.)
    }

    fn climb_at(&self, y: Pixels, pad: Pixels) -> f32 {
        let bounds = self.bounds.get();
        let pin = self.pin(pad);
        let travel = bounds.size.height - pin;
        if travel <= px(0.) {
            return 0.;
        }
        1. - ((y - bounds.origin.y - pin / 2.) / travel).clamp(0., 1.)
    }
}

#[derive(IntoElement)]
pub struct Scrubber {
    base: Stateful<Div>,
    id: SharedString,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    grip: Rc<Grip>,
    /// Draws the scrubber as a bar that swells when held in place of a track with a thumb.
    swell: Option<Swell>,
    /// Identifies the track or state the scrubber shows so a change resets any glide in flight.
    subject: Option<u64>,
    glides: bool,
    leaps: bool,
    fraction: f32,
    filled: Hsla,
    empty: Hsla,
    thumb: Hsla,
    enabled: bool,
    vertical: bool,
    /// What a screen reader calls the slider.
    name: Option<SharedString>,
    /// What a screen reader reads as the position in place of the bare fraction.
    value: Option<SharedString>,
    bubble: Option<(f32, SharedString)>,
    ranges: Vec<(f32, f32, Hsla)>,
    lift: Pixels,
    /// Whether the bubble rests on the thumb or the held bar rather than standing `lift` off.
    snug: bool,
    /// How thick the track draws, as a multiple of its usual thickness.
    thickness: f32,
    /// How big the thumb draws, as a multiple of its usual size.
    thumb_scale: f32,
    /// How far the hit area of a horizontal scrubber reaches over the middle of its line, when
    /// not half its height.
    above: Option<Pixels>,
    /// Whether the owner still goes along with the pointer's hold. See [`Scrubber::holding`].
    holding: bool,
    on_grab: Option<Signal>,
    on_move: Option<Slide>,
    on_release: Option<Release>,
    on_lost: Option<Signal>,
}

impl Scrubber {
    /// How thick a bar lays out across its length, hit area included, for a view that has to say
    /// its size before it draws. `above` is what the bar is given in [`Self::reach_above`].
    pub fn breadth(above: Option<Pixels>, cx: &App) -> Pixels {
        let reach = hit(cx.theme().metrics.pad);
        above.map_or(reach, |above| above + reach / 2.)
    }

    pub fn new(state: &ScrubberState, fraction: f32) -> Self {
        Self {
            base: div().id(ElementId::Name(state.id.clone())),
            id: state.id.clone(),
            bounds: state.bounds.clone(),
            grip: state.grip.clone(),
            swell: None,
            subject: None,
            glides: false,
            leaps: false,
            fraction: fraction.clamp(0., 1.),
            filled: gpui::white(),
            empty: gpui::black(),
            thumb: gpui::white(),
            enabled: true,
            vertical: false,
            name: None,
            value: None,
            bubble: None,
            ranges: Vec::new(),
            lift: LIFT,
            snug: false,
            thickness: 1.,
            thumb_scale: 1.,
            above: None,
            holding: true,
            on_grab: None,
            on_move: None,
            on_release: None,
            on_lost: None,
        }
    }

    /// Draws the scrubber as a bar with round ends and no thumb. It swells a little under the
    /// pointer and all the way while held, its ends going out and its fill growing solid with it,
    /// and moves nothing around it. The thumb's size and colour then count for nothing.
    pub fn swells(mut self, swell: Swell) -> Self {
        self.swell = Some(swell);
        self
    }

    /// Names the subject the scrubber tracks, such as the current track. When it changes while the
    /// bar is not held, any glide ends at once instead of going on from the previous subject.
    pub fn subject(mut self, subject: u64) -> Self {
        self.subject = Some(subject);
        self
    }

    /// Glides the fill of a bar that swells to a value that changed without a press, as the wheel
    /// or a key turns the volume.
    pub fn glides(mut self) -> Self {
        self.glides = true;
        self
    }

    /// Glides the fill of a bar that swells to its new fraction from this draw on, as after a seek
    /// made somewhere other than on the bar. It ends once the fill gets there, and the bar then
    /// follows its owner directly again.
    pub fn leaps(mut self, leaps: bool) -> Self {
        self.leaps = leaps;
        self
    }

    /// Draws the track `scale` times as thick as usual. The hit area stays as tall as it was, so
    /// a track that swells under the pointer never moves the pointer off itself.
    pub fn thickness(mut self, scale: f32) -> Self {
        self.thickness = scale;
        self
    }

    /// Draws the thumb `scale` times its usual size about the same middle. The track still
    /// starts and ends where it would for a full-size thumb, so a thumb that grows or shrinks
    /// never moves the track.
    pub fn thumb_scale(mut self, scale: f32) -> Self {
        self.thumb_scale = scale.max(0.);
        self
    }

    /// Lets the hit area of a horizontal scrubber reach only `above` over the middle of its line,
    /// for a line that stands close under something else the pointer aims at. It reaches as far
    /// below as before.
    pub fn reach_above(mut self, above: Pixels) -> Self {
        self.above = Some(above);
        self
    }

    pub fn bubble(mut self, fraction: f32, text: impl Into<SharedString>) -> Self {
        self.bubble = Some((fraction.clamp(0., 1.), text.into()));
        self
    }

    pub fn lift(mut self, lift: Pixels) -> Self {
        self.lift = lift;
        self
    }

    /// Rests the bubble on the top of the thumb, or of the bar as thick as it gets, as low as it
    /// goes without covering it, for a row with no room for `lift` over the line.
    pub fn snug(mut self) -> Self {
        self.snug = true;
        self
    }

    pub fn colors(mut self, filled: Hsla, empty: Hsla, thumb: Hsla) -> Self {
        self.filled = filled;
        self.empty = empty;
        self.thumb = thumb;
        self
    }

    /// Marks fractional ranges without changing pointer or drag behavior. Passed sections use
    /// a blend toward the theme background so they stay visible over the filled track.
    pub fn ranges(mut self, ranges: impl IntoIterator<Item = (f32, f32)>, color: Hsla) -> Self {
        self.ranges = ranges
            .into_iter()
            .filter_map(|(start, end)| {
                if !start.is_finite() || !end.is_finite() {
                    return None;
                }
                let (start, end) = (start.clamp(0., 1.), end.clamp(0., 1.));
                (end > start).then_some((start, end, color))
            })
            .collect();
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// Names the slider for screen readers after what it sets, such as the volume.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The position as a screen reader should read it, such as the elapsed time or a percentage,
    /// in place of the bare fraction between 0 and 1.
    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = Some(value.into());
        self
    }

    /// Says whether the owner still goes along with the pointer holding the scrubber. Once it does
    /// not, as when the song under a seek bar has changed, the scrubber lets go by itself, glides
    /// to its owner's fraction and hears the pointer again only after another press.
    pub fn holding(mut self, holding: bool) -> Self {
        self.holding = holding;
        self
    }

    /// Hears the pointer take hold of the scrubber, before the first [`Self::on_move`].
    pub fn on_grab(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_grab = Some(Rc::new(handler));
        self
    }

    /// Hears a hold end that nobody released: the window lost its focus, the button came up where
    /// the window could not hear it, the owner stopped [`Self::holding`] or the scrubber was disabled. Without it such an owner goes on
    /// waiting for a release.
    pub fn on_lost(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_lost = Some(Rc::new(handler));
        self
    }

    pub fn on_move(mut self, handler: impl Fn(&f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_move = Some(Box::new(handler));
        self
    }

    /// Hears the pointer let go of the scrubber it held, wherever that happens.
    pub fn on_release(
        mut self,
        handler: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_release = Some(Box::new(handler));
        self
    }
}

impl Styled for Scrubber {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Scrubber {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pad = cx.theme().metrics.pad;
        let view = window.current_view();
        let reach = hit(pad);
        let breadth = Self::breadth(self.above, cx);
        let bubble_width = px((pad / px(1.) * BUBBLE).round());
        let popover = cx.theme().popover;
        let popover_border = cx.theme().border;
        let popover_text = cx.theme().popover_foreground;
        let text_size = cx.theme().text(Text::Tiny);

        let Self {
            mut base,
            id,
            bounds,
            grip,
            swell,
            subject,
            glides,
            leaps,
            fraction,
            filled,
            empty,
            thumb,
            enabled,
            vertical,
            name,
            value,
            bubble,
            ranges,
            lift,
            snug,
            thickness,
            thumb_scale,
            above,
            holding,
            on_grab,
            on_move,
            on_release,
            on_lost,
        } = self;
        grip.thumbless.set(swell.is_some());
        grip.lost.replace(on_lost);
        if !enabled || swell.is_none() {
            grip.hovered.set(false);
        }
        let taken = !holding && grip.release();
        if taken {
            // it glides over to whatever took the hold away rather than starting out there
            grip.subject.set(subject);
        }
        if taken || (!enabled && grip.release()) {
            let lost = grip.lost.borrow().clone();
            window.defer(cx, move |window, cx| {
                if let Some(lost) = lost {
                    lost(window, cx);
                }
            });
        }
        // Give the hold up if the window loses focus mid-drag, since the release may never be heard.
        let focus_grip = grip.clone();
        let _focus_watch = window.use_keyed_state(
            (ElementId::Name(id.clone()), "scrubber-focus"),
            cx,
            |window, cx| {
                let grip = focus_grip.clone();
                let _sub = cx.observe_window_activation(
                    window,
                    move |_: &mut Option<gpui::Subscription>, window, cx| {
                        if !window.is_window_active() {
                            grip.hovered.set(false);
                            if grip.lose(window, cx) {
                                App::notify(cx, view);
                            }
                        }
                    },
                );
                Some(_sub)
            },
        );
        let overrides = std::mem::take(base.style());

        let state = Rc::new(ScrubberState {
            id: id.clone(),
            bounds: bounds.clone(),
            grip: grip.clone(),
        });
        let pin = state.pin(pad);
        let rest_line = match swell {
            Some(swell) => snapped(pad * swell.rest(), window),
            None => track(pad) * thickness,
        };
        let dot = pin * thumb_scale;
        let knob = move |node: Div| node.size(dot).rounded_full().bg(thumb);
        let side = swell.map(|swell| Stops::new(pad * swell.growth() / 2., window));
        // The bubble keeps clear of a held bar from the start, so it stands still as one swells.
        let growth = side.map_or(Pixels::ZERO, |side| side.held * 2.);
        let lift = match (snug, lift >= Pixels::ZERO) {
            (true, _) => (rest_line + dot.max(rest_line + growth)) / 2.,
            (false, true) => lift + growth / 2.,
            (false, false) => lift - growth / 2.,
        };
        let scale = window.scale_factor();
        let length = match vertical {
            true => bounds.get().size.height,
            false => bounds.get().size.width,
        };
        let length_dp = length.as_f32() * scale;
        grip.length_dp.set(length_dp);

        let swollen = swell.zip(side).map(|(swell, side)| {
            grip.glides.set(glides);
            if leaps && grip.follow.get() == Follow::Idle {
                grip.follow.set(Follow::Gliding);
            }
            let shown = grip.displayed(fraction, subject, length_dp, window, cx);
            Bar {
                vertical,
                rest: rest_line,
                thickness,
                side,
                reach: Stops::new(pad * swell.reach(), window),
                scale,
                swollen: state.swollen(window, cx),
                fraction: shown,
                filled,
                empty,
                ranges: ranges.clone(),
                ground: cx.theme().background,
            }
            .paint()
        });
        let on_move = on_move.map(Rc::new);
        let on_release = on_release.map(Rc::new);

        let at = move |state: &ScrubberState, position: Point<Pixels>| match vertical {
            true => state.climb_at(position.y, pad),
            false => state.fraction_at(position.x, pad),
        };

        let down = {
            let state = state.clone();
            let (on_grab, on_move) = (on_grab.clone(), on_move.clone());
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                let target = at(&state, event.position);
                state.grip.press(target, cx);
                cx.notify(view);
                if let Some(handler) = on_grab.as_ref() {
                    handler(window, cx);
                }
                if let Some(handler) = on_move.as_ref() {
                    handler(&target, window, cx);
                }
            }
        };

        let touch_state = state.clone();
        let dragged = {
            let on_move = on_move.clone();
            let mine = id.clone();
            move |event: &DragMoveEvent<Grab>, window: &mut Window, cx: &mut App| {
                if event.drag(cx).0 != mine || !state.grip.held.get() {
                    return;
                }
                let target = at(&state, event.event.position);
                state.grip.drag(target, cx);
                if let Some(handler) = on_move.as_ref() {
                    handler(&target, window, cx);
                }
            }
        };

        // A screen reader steps the slider the way a short drag would, moving it and letting go,
        // so an owner that only commits on release still hears the step.
        let steps = on_move.is_some();
        let stepped = {
            let (on_grab, on_move) = (on_grab.clone(), on_move.clone());
            let on_release = on_release.clone();
            move |by: f32, window: &mut Window, cx: &mut App| {
                let Some(handler) = on_move.as_ref() else {
                    return;
                };
                if let Some(grab) = on_grab.as_ref() {
                    grab(window, cx);
                }
                handler(&(fraction + by).clamp(0., 1.), window, cx);
                if let Some(release) = on_release.as_ref() {
                    release(&MouseUpEvent::default(), window, cx);
                }
            }
        };

        let letting_go = grip.clone();
        let release_bounds = bounds.clone();
        let released = move |event: &MouseUpEvent, window: &mut Window, cx: &mut App| {
            if !letting_go.release() {
                return;
            }
            let inside = release_bounds.get().contains(&event.position);
            letting_go.hovered.set(inside && swell.is_some());
            cx.notify(view);
            if let Some(handler) = on_release.as_ref() {
                handler(event, window, cx);
            }
        };

        // A touch drag drives the bar the way a mouse drag does, claiming the touch at its
        // start so the recognizer hands the slide here instead of panning the page (and
        // turning volume by scroll steps) under it. The listener is a window listener and
        // hears every touch in the window, so only a touch that starts on the bar is
        // claimed, and only a claimed touch is followed to its release.
        let touch = {
            let state = touch_state;
            let on_move = on_move.clone();
            let down = down.clone();
            let released = released.clone();
            let bounds = bounds.clone();
            Rc::new(
                move |event: &TouchDragEvent, window: &mut Window, cx: &mut App| match event.phase {
                    TouchPhase::Started => {
                        if bounds.get().contains(&event.position) {
                            state.grip.touch_claimed.set(true);
                            window.prevent_default();
                            down(
                                &MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: event.position,
                                    modifiers: Modifiers::default(),
                                    click_count: 1,
                                    first_mouse: false,
                                },
                                window,
                                cx,
                            );
                        }
                    }
                    TouchPhase::Moved => {
                        if state.grip.touch_claimed.get() && state.grip.held.get() {
                            let target = at(&state, event.position);
                            state.grip.drag(target, cx);
                            if let Some(handler) = on_move.as_ref() {
                                handler(&target, window, cx);
                            }
                        }
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        if state.grip.touch_claimed.replace(false) {
                            released(
                                &MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: event.position,
                                    modifiers: Modifiers::default(),
                                    click_count: 1,
                                },
                                window,
                                cx,
                            );
                        }
                    }
                },
            )
        };

        let inset = match enabled {
            true => pin / 2.,
            false => Pixels::ZERO,
        };
        let classic = swell.is_none();
        // A swelling bar starts on a whole device pixel so its resting edges are crisp.
        let middle = snapped((reach - rest_line) / 2., window);
        let above_top = above.map(|above| match classic {
            true => above - rest_line / 2.,
            false => snapped(above - rest_line / 2., window),
        });

        let ranges: Vec<_> = ranges
            .into_iter()
            .filter(|_| classic)
            .flat_map(|(start, end, color)| {
                [
                    (
                        start,
                        end.min(fraction),
                        filled.blend(cx.theme().background.opacity(0.45)),
                    ),
                    (start.max(fraction), end, color),
                ]
            })
            .filter(|(start, end, _)| end > start)
            .collect();

        let bar = match vertical {
            true => div()
                .relative()
                .h_full()
                .w(rest_line)
                .when(classic, |this| this.rounded_full().bg(empty))
                .children(swollen)
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(inset)
                        .bottom(inset)
                        .when(classic, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom(Pixels::ZERO - inset)
                                    .top(relative(1. - fraction))
                                    .rounded_full()
                                    .bg(filled),
                            )
                        })
                        .children(ranges.into_iter().map(|(start, end, color)| {
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom(relative(start))
                                .h(relative(end - start))
                                .rounded_full()
                                .bg(color)
                        }))
                        .when(enabled && classic, |this| {
                            this.child(knob(
                                div()
                                    .absolute()
                                    .left((rest_line - dot) / 2.)
                                    .bottom(relative(fraction))
                                    .mb(Pixels::ZERO - dot / 2.),
                            ))
                        })
                        .when_some(bubble, |this, (at, text)| {
                            this.child(
                                div()
                                    .absolute()
                                    .map(|this| {
                                        if lift >= Pixels::ZERO {
                                            this.right(rest_line + lift)
                                        } else {
                                            this.left(rest_line - lift)
                                        }
                                    })
                                    .bottom(relative(at))
                                    .mb(Pixels::ZERO - pin / 2.)
                                    .h(pin)
                                    .flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .px_1p5()
                                            .rounded_md()
                                            .squircle()
                                            .bg(popover)
                                            .border_1()
                                            .border_color(popover_border)
                                            .text_color(popover_text)
                                            .text_size(text_size)
                                            .emphasis(Emphasis::Tag)
                                            .whitespace_nowrap()
                                            .child(text),
                                    ),
                            )
                        }),
                ),
            false => div()
                .relative()
                .w_full()
                .h(rest_line)
                .when_some(above_top, |this, top| this.mt(top))
                .when(classic, |this| this.rounded_full().bg(empty))
                .children(swollen)
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(inset)
                        .right(inset)
                        .when(classic, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(Pixels::ZERO - inset)
                                    .right(relative(1. - fraction))
                                    .rounded_full()
                                    .bg(filled),
                            )
                        })
                        .children(ranges.into_iter().map(|(start, end, color)| {
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(relative(start))
                                .w(relative(end - start))
                                .rounded_full()
                                .bg(color)
                        }))
                        .when(enabled && classic, |this| {
                            this.child(knob(
                                div()
                                    .absolute()
                                    .top((rest_line - dot) / 2.)
                                    .left(relative(fraction))
                                    .ml(Pixels::ZERO - dot / 2.),
                            ))
                        })
                        .when_some(bubble, |this, (at, text)| {
                            this.child(
                                div()
                                    .absolute()
                                    .map(|this| {
                                        if lift >= Pixels::ZERO {
                                            this.bottom(lift)
                                        } else {
                                            this.top(Pixels::ZERO - lift)
                                        }
                                    })
                                    .left(relative(at))
                                    .ml(Pixels::ZERO - bubble_width / 2.)
                                    .w(bubble_width)
                                    .flex()
                                    .justify_center()
                                    .child(
                                        div()
                                            .px_1p5()
                                            .rounded_md()
                                            .squircle()
                                            .bg(popover)
                                            .border_1()
                                            .border_color(popover_border)
                                            .text_color(popover_text)
                                            .text_size(text_size)
                                            .emphasis(Emphasis::Tag)
                                            .child(text),
                                    ),
                            )
                        }),
                ),
        };

        let mut scrubber = base
            .role(gpui::accesskit::Role::Slider)
            .aria_numeric_value(f64::from(fraction))
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(1.)
            .aria_orientation(match vertical {
                true => gpui::accesskit::Orientation::Vertical,
                false => gpui::accesskit::Orientation::Horizontal,
            })
            .when_some(name, |this, name| this.aria_label(name))
            .when_some(value, |this, value| this.aria_value(value))
            .when(enabled && steps, |this| {
                let up = stepped.clone();
                this.aria_numeric_value_step(f64::from(STEP))
                    .on_a11y_action(gpui::accesskit::Action::Increment, move |_, window, cx| {
                        up(STEP, window, cx)
                    })
                    .on_a11y_action(gpui::accesskit::Action::Decrement, move |_, window, cx| {
                        stepped(-STEP, window, cx)
                    })
            })
            .relative()
            .flex()
            .when_else(
                vertical,
                |this| {
                    this.h_full().w(reach).when_else(
                        classic,
                        |this| this.justify_center(),
                        |this| this.pl(middle),
                    )
                },
                |this| match above {
                    Some(_) => this.items_start().w_full().h(breadth),
                    None if classic => this.items_center().w_full().h(reach),
                    None => this.items_start().w_full().h(reach).pt(middle),
                },
            )
            .child(
                canvas(
                    move |b, window, _| {
                        bounds.set(b);
                        enabled.then(|| window.insert_hitbox(b, HitboxBehavior::Normal))
                    },
                    move |_, hitbox, window, _| {
                        if let Some(hitbox) = hitbox {
                            grip.watch(hitbox, window);
                            let touch = touch.clone();
                            window.on_mouse_event(
                                move |event: &TouchDragEvent, phase, window, cx| {
                                    if phase.bubble() {
                                        touch(event, window, cx);
                                    }
                                },
                            );
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .when(enabled, |this| {
                this.cursor_pointer()
                    .on_mouse_down(MouseButton::Left, down)
                    .on_drag(Grab(id.clone()), |grab, _, _, cx| cx.new(|_| grab.clone()))
                    .on_drag_move(dragged)
                    .on_mouse_up(MouseButton::Left, released.clone())
                    .on_mouse_up_out(MouseButton::Left, released)
            })
            .child(bar);
        scrubber.style().refine(&overrides);
        scrubber
    }
}

impl Grip {
    /// Starts a press at `target`, gliding the fill from wherever it stands with its current
    /// velocity, or locking straight into dragging when pressed on top of the current fill.
    fn press(&self, target: f32, cx: &App) {
        self.held.set(true);
        self.dragged.set(false);
        self.drag_target.set(Some(target));
        let mut spring = self.fill.get().unwrap_or_else(|| Sprung::at(target));
        let catch_up = catch_up_epsilon(self.length_dp.get());
        if cx.reduce_motion() || (target - spring.position()).abs() <= catch_up {
            spring.jump(target);
            self.fill.set(Some(spring));
            self.follow.set(Follow::Dragging);
            return;
        }
        let (omega, _) = Springs::scrubber().canonical();
        cap_toward_target(&mut spring, target, omega);
        self.fill.set(Some(spring));
        self.follow.set(Follow::Gliding);
    }

    /// Updates the pointer target while dragging. Once the gliding fill meets or crosses the
    /// pointer, it locks into 1:1 tracking with no lag.
    fn drag(&self, target: f32, cx: &App) {
        self.dragged.set(true);
        let previous = self.drag_target.replace(Some(target));
        let mut spring = self.fill.get().unwrap_or_else(|| Sprung::at(target));
        if cx.reduce_motion() || self.follow.get() == Follow::Dragging {
            spring.jump(target);
            self.fill.set(Some(spring));
            self.follow.set(Follow::Dragging);
            return;
        }
        let pos = spring.position();
        let catch_up = catch_up_epsilon(self.length_dp.get());
        let crossed = previous.is_some_and(|was| (was - pos) * (target - pos) <= 0.);
        if crossed || (target - pos).abs() <= catch_up {
            spring.jump(target);
            self.fill.set(Some(spring));
            self.follow.set(Follow::Dragging);
            return;
        }
        let (omega, _) = Springs::scrubber().canonical();
        cap_toward_target(&mut spring, target, omega);
        self.fill.set(Some(spring));
    }

    /// Lets go of the scrubber, whose fill then glides to wherever its owner has it. Returns
    /// whether it was held.
    fn release(&self) -> bool {
        self.touch_claimed.set(false);
        self.dragged.set(false);
        self.drag_target.set(None);
        let held = self.held.replace(false);
        if held {
            self.follow.set(Follow::Gliding);
        }
        held
    }

    /// Ends a hold nobody released and tells the owner. Returns whether there was one.
    fn lose(&self, window: &mut Window, cx: &mut App) -> bool {
        let held = self.release();
        let lost = self.lost.borrow().clone();
        if held && let Some(lost) = lost {
            lost(window, cx);
        }
        held
    }

    /// Steps the animated fill for one frame and returns the fraction to draw.
    fn displayed(
        &self,
        fraction: f32,
        subject: Option<u64>,
        length_dp: f32,
        window: &Window,
        cx: &App,
    ) -> f32 {
        let previous_subject = self.subject.replace(subject);
        if previous_subject.is_some() && previous_subject != subject && !self.held.get() {
            self.follow.set(Follow::Idle);
            self.fill.set(Some(Sprung::at(fraction)));
            return fraction;
        }

        let Some(mut spring) = self.fill.get() else {
            self.fill.set(Some(Sprung::at(fraction)));
            return fraction;
        };

        match self.follow.get() {
            Follow::Idle if !self.glides.get() || spring.position() == fraction => {
                self.fill.set(Some(Sprung::at(fraction)));
                fraction
            }
            Follow::Dragging => {
                let target = self.drag_target.get().unwrap_or(fraction);
                self.fill.set(Some(Sprung::at(target)));
                target
            }
            Follow::Idle | Follow::Gliding => {
                let target = match self.held.get() {
                    true => self.drag_target.get().unwrap_or(fraction),
                    false => fraction,
                };
                let config = Springs::scrubber();
                let (omega, _) = config.canonical();
                cap_toward_target(&mut spring, target, omega);
                let rest = (0.25 / length_dp.max(1.)).clamp(1e-4, 2e-3);
                let at = spring
                    .follow(target, config, rest, window, cx)
                    .clamp(0., 1.);
                self.fill.set(Some(spring));

                if spring.resting() {
                    self.follow.set(match self.held.get() {
                        true => Follow::Dragging,
                        false => Follow::Idle,
                    });
                } else if self.held.get()
                    && self.dragged.get()
                    && (at - target).abs() <= catch_up_epsilon(length_dp)
                {
                    spring.jump(target);
                    self.fill.set(Some(spring));
                    self.follow.set(Follow::Dragging);
                    return target;
                }
                at
            }
        }
    }

    /// Follows the pointer onto the bar and off it for this frame, and draws the view again when
    /// either happens. It listens on the window, since an element's own hover holds still during a
    /// drag and would leave the bar swollen, or not, wherever the pointer lets go. A pointer that
    /// drags something else over the bar does not count, and a button released outside the window
    /// ends the hold on the next move. A scrubber with a thumb listens for that alone.
    fn watch(self: &Rc<Self>, hitbox: Hitbox, window: &mut Window) {
        let view = window.current_view();
        let grip = self.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            let released = grip.held.get() && event.pressed_button != Some(MouseButton::Left);
            if released {
                grip.lose(window, cx);
                cx.notify(view);
            }
            if !grip.thumbless.get() {
                return;
            }
            let free = event.pressed_button.is_none() || grip.held.get();
            let hovered = free && hitbox.is_hovered(window);
            if grip.hovered.replace(hovered) != hovered {
                cx.notify(view);
            }
        });
        let grip = self.clone();
        window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
            if phase.bubble() && grip.hovered.replace(false) {
                cx.notify(view);
            }
        });
    }
}

/// How close the fill comes to the pointer while dragging before locking onto it 1:1.
fn catch_up_epsilon(length_dp: f32) -> f32 {
    (1.5 / length_dp.max(1.)).clamp(1e-3, 1.5e-2)
}

/// Caps velocity moving toward `target` at the critical non-overshooting speed `omega * delta`,
/// keeping velocity moving away untouched so rapid reversals still turn smoothly.
fn cap_toward_target(spring: &mut Sprung, target: f32, omega: f32) {
    let delta = target - spring.position();
    let velocity = spring.velocity();
    if (delta > 0. && velocity > delta * omega) || (delta < 0. && velocity < delta * omega) {
        spring.set_velocity(delta * omega);
    }
}

/// How far an edge of a swelling bar stands from its place at rest, under the pointer and held.
/// Both lie on the pixel grid, so a bar that has come to rest stands exactly where its spring left
/// it.
#[derive(Clone, Copy)]
struct Stops {
    hovered: Pixels,
    held: Pixels,
}

impl Stops {
    fn new(held: Pixels, window: &Window) -> Self {
        Self {
            hovered: snapped(held * HOVERED, window),
            held: snapped(held, window),
        }
    }

    /// Where the edge stands once the bar has swollen by `swollen`.
    fn at(self, swollen: f32) -> Pixels {
        match swollen <= HOVERED {
            true => self.hovered * (swollen / HOVERED),
            false => {
                let along = (swollen - HOVERED) / (1. - HOVERED);
                self.hovered + (self.held - self.hovered) * along
            }
        }
    }
}

/// The swelling bar of a scrubber as it stands in one frame, painted directly in one custom
/// canvas with exact fractional coordinates so edges never snap to whole pixels while swelling.
struct Bar {
    vertical: bool,
    rest: Pixels,
    thickness: f32,
    /// How much each long side of it moves away from the middle.
    side: Stops,
    /// How far each end of it goes out.
    reach: Stops,
    scale: f32,
    /// See [`ScrubberState::swollen`].
    swollen: f32,
    fraction: f32,
    filled: Hsla,
    empty: Hsla,
    ranges: Vec<(f32, f32, Hsla)>,
    /// The page's background, which dims what was skipped.
    ground: Hsla,
}

impl Bar {
    fn paint(self) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let out = self.reach.at(self.swollen);
                let rest = self.rest * self.thickness;
                let side = self.side.at(self.swollen).max(-rest / 2.);
                let thick = (rest + side * 2.).max(Pixels::ZERO);
                let fill_color = self
                    .filled
                    .opacity(DIM + (1. - DIM) * self.swollen.clamp(0., 1.));
                let ground = self.ground.opacity(PASSED);

                let (bar_bounds, long) = match self.vertical {
                    true => {
                        let mid_x = bounds.left() + bounds.size.width / 2.;
                        let top = bounds.top() - out;
                        let bottom = bounds.bottom() + out;
                        let rect = Bounds::from_corners(
                            point(mid_x - thick / 2., top),
                            point(mid_x + thick / 2., bottom),
                        );
                        (rect, (bottom - top).max(Pixels::ZERO))
                    }
                    false => {
                        let mid_y = bounds.top() + bounds.size.height / 2.;
                        let left = bounds.left() - out;
                        let right = bounds.right() + out;
                        let rect = Bounds::from_corners(
                            point(left, mid_y - thick / 2.),
                            point(right, mid_y + thick / 2.),
                        );
                        (rect, (right - left).max(Pixels::ZERO))
                    }
                };
                let radius = (thick / 2.).max(Pixels::ZERO);

                window.with_pixel_snapping(false, |window| {
                    window.paint_quad(fill(bar_bounds, self.empty).corner_radii(radius));
                    if self.fraction > 0. {
                        window.paint_quad(
                            fill(
                                bar_bounds,
                                cut(
                                    fill_color,
                                    self.fraction,
                                    long.as_f32() * self.scale,
                                    self.vertical,
                                ),
                            )
                            .corner_radii(radius),
                        );
                    }
                    for (start, end, color) in self.ranges.iter().flat_map(|(start, end, color)| {
                        let turn = self.fraction.clamp(*start, *end);
                        [(*start, turn, ground), (turn, *end, *color)]
                    }) {
                        if end <= start {
                            continue;
                        }
                        let round =
                            |from_end: f32| (thick / 2. - long * from_end).max(Pixels::ZERO);
                        let (near, far) = (round(start), round(1. - end));
                        let (rect, corners) = match self.vertical {
                            true => {
                                let bottom = bar_bounds.bottom() - long * start;
                                let top = bar_bounds.bottom() - long * end;
                                (
                                    Bounds::from_corners(
                                        point(bar_bounds.left(), top),
                                        point(bar_bounds.right(), bottom),
                                    ),
                                    Corners {
                                        top_left: far,
                                        top_right: far,
                                        bottom_right: near,
                                        bottom_left: near,
                                    },
                                )
                            }
                            false => {
                                let left = bar_bounds.left() + long * start;
                                let right = bar_bounds.left() + long * end;
                                (
                                    Bounds::from_corners(
                                        point(left, bar_bounds.top()),
                                        point(right, bar_bounds.bottom()),
                                    ),
                                    Corners {
                                        top_left: near,
                                        top_right: far,
                                        bottom_right: far,
                                        bottom_left: near,
                                    },
                                )
                            }
                        };
                        window.paint_quad(fill(rect, color).corner_radii(corners));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

/// Fills the first `fraction` of a shape `length` device pixels long with `color` and leaves the
/// rest clear. The colour ends across one device pixel, so the edge moves by fractions of one and
/// the shape's own round ends stay as they are.
fn cut(color: Hsla, fraction: f32, length: f32, vertical: bool) -> Background {
    if fraction >= 1. {
        return color.into();
    }
    let half = 0.5 / length.max(1.);
    let angle = match vertical {
        true => 0.,
        false => 90.,
    };
    linear_gradient(
        angle,
        linear_color_stop(color, fraction - half),
        linear_color_stop(color.opacity(0.), fraction + half),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use gpui::prelude::*;
    use gpui::{
        Bounds, Context, Modifiers, MouseButton, TestAppContext, VisualTestContext, Window, div,
        point, px, size,
    };

    use super::{Scrubber, ScrubberState, Swell, cap_toward_target, hit, thumb, track};
    use crate::motion::{Springs, Sprung};
    use crate::theme::Theme;

    const PAD: gpui::Pixels = px(8.);
    const ORIGIN: f32 = 20.;
    const WIDTH: f32 = 300.;

    fn measured() -> ScrubberState {
        let state = ScrubberState::new("test");
        state.bounds.set(Bounds {
            origin: point(px(ORIGIN), px(0.)),
            size: size(px(WIDTH), hit(PAD)),
        });
        state
    }

    #[test]
    fn the_thumb_lands_under_the_pointer() {
        let state = measured();
        let pin = thumb(PAD);
        let travel = px(WIDTH) - pin;

        for step in 0..=100 {
            let fraction = step as f32 / 100.;
            let center = px(ORIGIN) + pin / 2. + travel * fraction;
            let read = state.fraction_at(center, PAD);
            assert!((read - fraction).abs() < 1e-4, "{fraction} read as {read}");
        }
    }

    #[test]
    fn the_ends_clamp() {
        let state = measured();

        assert_eq!(state.fraction_at(px(0.), PAD), 0.);
        assert_eq!(state.fraction_at(px(ORIGIN), PAD), 0.);
        assert_eq!(state.fraction_at(px(ORIGIN + WIDTH), PAD), 1.);
        assert_eq!(state.fraction_at(px(9999.), PAD), 1.);
    }

    #[test]
    fn a_bar_without_a_thumb_is_read_from_edge_to_edge() {
        let state = measured();
        state.grip.thumbless.set(true);

        assert_eq!(state.travel(PAD), px(WIDTH));
        for step in 0..=100 {
            let fraction = step as f32 / 100.;
            let read = state.fraction_at(px(ORIGIN + WIDTH * fraction), PAD);
            assert!((read - fraction).abs() < 1e-4, "{fraction} read as {read}");
        }
    }

    #[test]
    fn an_unmeasured_track_reads_zero() {
        let state = ScrubberState::new("test");

        assert_eq!(state.fraction_at(px(50.), PAD), 0.);
    }

    #[test]
    fn the_bubble_shows_exactly_where_the_grab_lands() {
        let state = measured();
        let reach = hit(PAD);
        let x = px(ORIGIN + WIDTH / 2.);

        assert!(reach > track(PAD) * 4.);
        assert!(state.hovered(point(x, px(0.)), PAD).is_some());
        assert!(state.hovered(point(x, reach - px(1.)), PAD).is_some());
        assert!(state.hovered(point(x, px(-1.)), PAD).is_none());
        assert!(state.hovered(point(x, reach), PAD).is_none());
    }

    #[test]
    fn retargeting_a_fast_glide_never_overshoots_the_pointer() {
        let config = Springs::scrubber();
        let (omega, _) = config.canonical();
        let mut spring = Sprung::at(0.2);
        spring.set_velocity(12.);
        let target = 0.25;
        cap_toward_target(&mut spring, target, omega);

        let mut state = gpui::SpringState {
            position: spring.position(),
            velocity: spring.velocity(),
        };
        for _ in 0..120 {
            state = config.step(state, target, 1. / 180.);
            assert!(
                state.position <= target + 1e-5,
                "overshot {target}: {}",
                state.position
            );
        }
        assert!((state.position - target).abs() < 1e-3);
    }

    #[test]
    fn reversing_a_glide_keeps_its_velocity_and_turns_smoothly() {
        let config = Springs::scrubber();
        let (omega, _) = config.canonical();
        let mut spring = Sprung::at(0.5);
        spring.set_velocity(6.);
        cap_toward_target(&mut spring, 0.3, omega);
        assert_eq!(spring.velocity(), 6.);

        let mut state = gpui::SpringState {
            position: spring.position(),
            velocity: spring.velocity(),
        };
        for _ in 0..180 {
            state = config.step(state, 0.3, 1. / 180.);
            assert!(
                state.position >= 0.3 - 1e-5,
                "overshot 0.3: {}",
                state.position
            );
        }
        assert!((state.position - 0.3).abs() < 1e-3);
    }

    /// A seek line as wide as its window whose owner writes down what it hears.
    struct Line {
        state: ScrubberState,
        swells: bool,
        holding: Rc<Cell<bool>>,
        heard: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for Line {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let hear = |what: &'static str| {
                let heard = self.heard.clone();
                move || heard.borrow_mut().push(what)
            };
            let (grab, moved) = (hear("grab"), hear("move"));
            let (release, lost) = (hear("release"), hear("lost"));
            div().size_full().child(
                Scrubber::new(&self.state, 0.)
                    .when(self.swells, |this| this.swells(Swell::Slim))
                    .holding(self.holding.get())
                    .on_grab(move |_, _| grab())
                    .on_move(move |_, _, _| moved())
                    .on_release(move |_, _, _| release())
                    .on_lost(move |_, _| lost()),
            )
        }
    }

    /// Presses the line, does `then` and drags on before the button comes up. Answers what the
    /// owner heard.
    fn drag(
        swells: bool,
        cx: &mut TestAppContext,
        then: impl FnOnce(&Cell<bool>, &mut VisualTestContext),
    ) -> Vec<&'static str> {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let holding = Rc::new(Cell::new(true));
        let heard = Rc::new(RefCell::new(Vec::new()));
        let (line, ref mut cx) = cx.add_window_view({
            let (holding, heard) = (holding.clone(), heard.clone());
            move |_, _| Line {
                state: ScrubberState::new("line"),
                swells,
                holding,
                heard,
            }
        });
        let redraw = |cx: &mut VisualTestContext| {
            line.update(cx, |_, cx| cx.notify());
            cx.run_until_parked_with_frame();
        };
        cx.update(|window, _| window.activate_window());
        redraw(cx);
        let (left, none) = (MouseButton::Left, Modifiers::none());
        let at = |x: f32| point(px(x), px(6.));
        cx.simulate_mouse_down(at(100.), left, none);
        cx.simulate_mouse_move(at(150.), left, none);
        then(&holding, cx);
        redraw(cx);
        cx.simulate_mouse_move(at(200.), left, none);
        cx.simulate_mouse_up(at(200.), left, none);
        heard.take()
    }

    #[gpui::test]
    fn an_owner_hears_one_end_of_every_hold(cx: &mut TestAppContext) {
        for swells in [true, false] {
            let heard = drag(swells, cx, |_, _| {});
            assert_eq!(heard.first(), Some(&"grab"));
            assert_eq!(heard.last(), Some(&"release"));
            assert_eq!(heard.iter().filter(|what| **what == "release").count(), 1);
            assert!(!heard.contains(&"lost"));

            let heard = drag(swells, cx, |_, cx| cx.deactivate_window());
            assert_eq!(heard.last(), Some(&"lost"), "it moved or released after");

            let heard = drag(swells, cx, |holding, _| holding.set(false));
            assert_eq!(heard.last(), Some(&"lost"), "its owner gave the hold up");
            assert_eq!(heard.iter().filter(|what| **what == "lost").count(), 1);
            assert!(!heard.contains(&"release"));
        }
    }
}
