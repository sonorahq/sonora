use std::cell::RefCell;
use std::mem;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Along as _, App, Axis, EntityId, Global, ListState, Pixels, Point, ScrollHandle, SpringConfig,
    SpringState, Window, point, px,
};

use crate::{ActiveTheme as _, snapped};

/// A scroll position that can be animated by the shared glide controller.
pub trait ScrollPosition: Clone + 'static {
    /// Whether `offset` reads back exactly what `set_offset` wrote, so that any other change
    /// was made by someone else, such as a `Hold` keeping content in place as it reflows.
    const EXACT: bool = false;

    fn offset(&self) -> Point<Pixels>;
    fn set_offset(&self, offset: Point<Pixels>);
    fn max_offset(&self) -> Point<Pixels>;
}

impl ScrollPosition for ScrollHandle {
    const EXACT: bool = true;

    fn offset(&self) -> Point<Pixels> {
        ScrollHandle::offset(self)
    }
    fn set_offset(&self, offset: Point<Pixels>) {
        ScrollHandle::set_offset(self, offset);
    }
    fn max_offset(&self) -> Point<Pixels> {
        ScrollHandle::max_offset(self)
    }
}

impl ScrollPosition for ListState {
    fn offset(&self) -> Point<Pixels> {
        self.scroll_px_offset_for_scrollbar()
    }
    fn set_offset(&self, offset: Point<Pixels>) {
        self.set_offset_from_scrollbar(offset);
    }
    fn max_offset(&self) -> Point<Pixels> {
        self.max_offset_for_scrollbar()
    }
}

/// Let precision input, including inertial events, finish before correcting its endpoint.
const QUIET: Duration = Duration::from_millis(75);

const EASE: f32 = 0.12;
const HERTZ: f32 = 180.;
const STALL: Duration = Duration::from_millis(64);
const REST: Pixels = px(0.5);
const SPRING_REST: Pixels = px(0.05);
/// How long a requested frame may take before the glide asks for another, in case the window
/// never delivered the first and the glide would otherwise wait on it forever.
const LOST: Duration = Duration::from_millis(250);

#[derive(Default)]
struct Drift {
    axis: Option<Axis>,
    /// The smallest measured row containing this frame's projected endpoint.
    row: Option<Range<Pixels>>,
    /// The wheel accumulates an unsnapped destination until input falls quiet.
    last_input: Option<Instant>,
    /// Last nonzero input in scroll-offset coordinates, including the end of a gesture.
    last_step: Point<Pixels>,
    shown: Point<Pixels>,
    target: Point<Pixels>,
    velocity: Point<f32>,
    gliding: bool,
    springing: bool,
    /// When the frame the glide waits on was requested, while one is outstanding.
    armed: Option<Instant>,
    /// Counts the frames the glide requested, so a late one that was asked for again runs once.
    ticket: u64,
    eased: Option<f32>,
    beat: Option<Instant>,
    /// The offset the glide last wrote or started from. A step or aim that finds the scroll
    /// somewhere else carries the glide along by as much, so a hold that kept content in place
    /// mid-glide is not undone.
    placed: Option<Point<Pixels>>,
}

#[derive(Clone)]
pub struct Glide {
    drift: Rc<RefCell<Drift>>,
    pace: f32,
    spring: Option<SpringConfig>,
    watched: Option<EntityId>,
}

impl Default for Glide {
    fn default() -> Self {
        Self::paced(EASE)
    }
}

impl Glide {
    pub fn paced(pace: f32) -> Self {
        Self {
            drift: Rc::default(),
            pace,
            spring: None,
            watched: None,
        }
    }

    pub fn set_pace(&mut self, pace: f32) {
        self.pace = pace;
    }

    pub fn set_spring(&mut self, spring: SpringConfig) {
        self.spring = Some(spring);
    }

    pub fn watch(&mut self, view: EntityId) {
        self.watched = Some(view);
    }

    pub fn sync(&self, scroll: &impl ScrollPosition) {
        let mut drift = self.drift.borrow_mut();
        if !drift.gliding {
            drift.shown = scroll.offset();
            drift.velocity = Point::default();
        }
    }

    /// Asks again for a frame a glide under way has waited on for longer than `LOST`. A render
    /// calls it, so a glide whose frame went missing carries on without new input.
    pub fn revive(&self, scroll: &impl ScrollPosition, window: &mut Window) {
        if self.drift.borrow().gliding {
            self.schedule_frame(scroll, window);
        }
    }

    #[cfg(test)]
    pub(crate) fn landing_goal(&self, scroll: &impl ScrollPosition, cx: &App) -> Point<Pixels> {
        self.drift.borrow().destination(scroll, 1., cx)
    }

    /// Start a fresh measurement. Nested rows can refine the direct child's bounds
    /// during prepaint, without retaining a copy of the layout between frames.
    pub(crate) fn measure(&self, scroll: &ScrollHandle, axis: Option<Axis>) {
        let mut drift = self.drift.borrow_mut();
        drift.axis = axis;
        drift.row = None;
        let (Some(axis), Some(_)) = (axis, drift.last_input) else {
            return;
        };
        let Some(first) = scroll.bounds_for_item(0) else {
            return;
        };
        let origin = match axis {
            Axis::Horizontal => first.left(),
            Axis::Vertical => scroll.bounds().top(),
        };
        let count = scroll.children_count();
        drop(drift);
        self.rows(count, |i| {
            let item = scroll.bounds_for_item(i.min(count - 1)).unwrap();
            match i == count {
                true => item.bottom_right().along(axis) - origin,
                false => item.origin.along(axis) - origin,
            }
        });
    }

    /// `edge(count)` is the trailing edge of the final row.
    pub(crate) fn rows(&self, count: usize, edge: impl Fn(usize) -> Pixels) {
        let mut drift = self.drift.borrow_mut();
        let (Some(axis), Some(_)) = (drift.axis, drift.last_input) else {
            return;
        };
        let at = -drift.target.along(axis);
        if let Some(row) = row_at(at, count, edge)
            && drift
                .row
                .as_ref()
                .is_none_or(|old| row.end - row.start <= old.end - old.start)
        {
            drift.row = Some(row);
        }
    }

    pub(crate) fn dragged(&self, step: Pixels) {
        if step != Pixels::ZERO {
            self.drift.borrow_mut().last_step.y = step;
        }
    }

    /// Table rounding changes the baseline for the next gesture, never the wheel target.
    pub(crate) fn quantized(&self, adjustment: Pixels) {
        let mut drift = self.drift.borrow_mut();
        if drift.last_input.is_some()
            && let Some(placed) = &mut drift.placed
        {
            placed.y += adjustment;
        }
    }

    pub fn nudge(&self, scroll: &impl ScrollPosition, window: &mut Window) {
        self.input(scroll, false, window);
    }

    /// A wheel adds distance to the unfinished glide. Precise input has already
    /// placed the content, so only the correction at the end needs animating.
    pub(crate) fn input(&self, scroll: &impl ScrollPosition, precise: bool, window: &mut Window) {
        {
            let mut drift = self.drift.borrow_mut();
            let landed = scroll.offset();
            let baseline = match drift.last_input {
                Some(_) => drift.placed.unwrap_or(drift.shown),
                None => drift.shown,
            };
            let step = landed - baseline;
            if precise {
                drift.shown = landed;
                drift.target = landed;
            } else {
                let from = match drift.gliding {
                    true => drift.target,
                    false => drift.shown,
                };
                drift.target = held(from + step, scroll);
                scroll.set_offset(drift.shown);
            }
            drift.last_input = drift.axis.map(|_| Instant::now());
            if step != Point::default() {
                drift.last_step = step;
            }
            drift.gliding = !precise || drift.axis.is_some();
            drift.springing = false;
            drift.velocity = Point::default();
            drift.eased = None;
            drift.placed = Some(drift.shown);
        }
        self.revive(scroll, window);
    }

    pub fn aim<S: ScrollPosition>(&self, scroll: &S, to: Point<Pixels>, window: &mut Window) {
        {
            let mut drift = self.drift.borrow_mut();
            match drift.gliding {
                true => drift.carry(scroll),
                false => {
                    drift.shown = scroll.offset();
                    drift.placed = Some(drift.shown);
                }
            }
            drift.last_input = None;
            drift.target = held(to, scroll);
            drift.gliding = true;
            let springing = self.spring.is_some();
            if drift.springing != springing {
                drift.velocity = Point::default();
            }
            drift.springing = springing;
            drift.eased = Some(self.pace);
        }
        self.schedule_frame(scroll, window);
    }

    pub fn jump(&self, scroll: &impl ScrollPosition, to: Point<Pixels>) {
        let landed = {
            let mut drift = self.drift.borrow_mut();
            drift.last_input = None;
            drift.target = held(to, scroll);
            drift.shown = drift.target;
            drift.gliding = false;
            drift.springing = false;
            drift.velocity = Point::default();
            drift.beat = None;
            drift.eased = None;
            drift.shown
        };
        scroll.set_offset(landed);
    }

    /// Stops a glide under way where the scroll stands now, for input that places the view
    /// itself. Returns whether there was one to stop.
    pub fn stop(&self, scroll: &impl ScrollPosition) -> bool {
        let mut drift = self.drift.borrow_mut();
        drift.last_input = None;
        if !drift.gliding {
            return false;
        }
        drift.shown = scroll.offset();
        drift.target = drift.shown;
        drift.velocity = Point::default();
        drift.gliding = false;
        drift.springing = false;
        drift.beat = None;
        drift.eased = None;
        true
    }

    /// Whether a glide is still under way. It stays true until the spring or ease has landed
    /// on its target, the creep through the last fraction of a pixel included.
    pub fn gliding(&self) -> bool {
        self.drift.borrow().gliding
    }

    pub fn goal(&self, scroll: &impl ScrollPosition) -> Point<Pixels> {
        let drift = self.drift.borrow();

        match drift.gliding {
            true => drift.target,
            false => scroll.offset(),
        }
    }

    pub fn presentation(&self, scroll: &impl ScrollPosition) -> Point<Pixels> {
        let drift = self.drift.borrow();

        match drift.gliding && drift.springing {
            true => drift.shown - scroll.offset(),
            false => Point::default(),
        }
    }

    fn schedule_frame(&self, scroll: &impl ScrollPosition, window: &mut Window) {
        let ticket = {
            let mut drift = self.drift.borrow_mut();
            let now = Instant::now();
            if drift
                .armed
                .is_some_and(|asked| now.duration_since(asked) < LOST)
            {
                return;
            }
            drift.armed = Some(now);
            drift.ticket = drift.ticket.wrapping_add(1);
            drift.ticket
        };

        let glide = self.clone();
        let scroll = scroll.clone();
        window.on_next_frame(move |window, cx| glide.step(ticket, &scroll, window, cx));
    }

    fn step<S: ScrollPosition>(&self, ticket: u64, scroll: &S, window: &mut Window, cx: &mut App) {
        let landed = {
            let mut drift = self.drift.borrow_mut();
            if drift.ticket != ticket {
                return;
            }
            drift.armed = None;
            if !drift.gliding {
                return;
            }
            if drift.shown == drift.target
                && drift.last_input.is_some_and(|last| last.elapsed() < QUIET)
            {
                drop(drift);
                self.schedule_frame(scroll, window);
                return;
            }
            drift.carry(scroll);

            let now = Instant::now();
            let elapsed = drift
                .beat
                .replace(now)
                .map(|beat| now.duration_since(beat).min(STALL))
                .unwrap_or_else(|| Duration::from_secs_f32(1. / HERTZ));
            let springing = drift.springing;
            let pull = drift
                .last_input
                .map_or(0., |last| attraction(now.duration_since(last)));
            let target = match springing {
                true => landing(drift.target, scroll, window),
                false => drift.destination(scroll, pull, cx),
            };
            let settled = if springing {
                let spring = self.spring.expect("a springing glide has a spring");
                let x = spring.step(
                    SpringState {
                        position: drift.shown.x.as_f32(),
                        velocity: drift.velocity.x,
                    },
                    target.x.as_f32(),
                    elapsed.as_secs_f32(),
                );
                let y = spring.step(
                    SpringState {
                        position: drift.shown.y.as_f32(),
                        velocity: drift.velocity.y,
                    },
                    target.y.as_f32(),
                    elapsed.as_secs_f32(),
                );
                drift.shown = point(px(x.position), px(y.position));
                drift.velocity = point(x.velocity, y.velocity);
                spring.is_settled(x, target.x.as_f32(), SPRING_REST.as_f32())
                    && spring.is_settled(y, target.y.as_f32(), SPRING_REST.as_f32())
            } else {
                let pace = drift.eased.unwrap_or(EASE);
                let ease = 1. - (1. - pace).powf(elapsed.as_secs_f32() * HERTZ);
                let step = target - drift.shown;
                drift.shown += point(step.x * ease, step.y * ease);
                (drift.last_input.is_none() || pull == 1.)
                    && step.x.abs() < REST
                    && step.y.abs() < REST
            };
            match settled {
                true => {
                    drift.last_input = None;
                    drift.shown = target;
                    drift.gliding = false;
                    drift.springing = false;
                    drift.velocity = Point::default();
                    drift.beat = None;
                    drift.eased = None;
                    target
                }
                // layout walks the pixel grid
                false => match springing {
                    true => grid(held(drift.shown, scroll), window),
                    false => held(drift.shown, scroll),
                },
            }
        };

        scroll.set_offset(landed);
        self.drift.borrow_mut().placed = Some(landed);
        match self.watched {
            Some(view) => {
                mark_scrolling(cx);
                cx.notify(view);
            }
            None => window.refresh(),
        }
        // A glide that has landed asks for no frame, since the next would find nothing to do.
        if self.drift.borrow().gliding {
            self.schedule_frame(scroll, window);
        }
    }
}

impl Drift {
    /// Pull only the animated endpoint toward a row. Further wheel deltas still accumulate
    /// against the original distance, even if they arrive while the glide is settling.
    fn destination(&self, scroll: &impl ScrollPosition, pull: f32, cx: &App) -> Point<Pixels> {
        let goal = held(self.target, scroll);
        let (Some(axis), Some(row)) = (self.axis, &self.row) else {
            return goal;
        };
        let limit = scroll.max_offset().along(axis);
        let direction = -self.last_step.along(axis);
        goal.apply_along(axis, |offset| {
            let edge = snap_edge(-offset, row, limit, cx.theme().metrics.list_row, direction);
            offset - (edge + offset) * pull
        })
    }

    /// Carries the glide along by as far as something else moved the scroll since the glide last
    /// wrote it, and takes the scroll where it is now as the glide's own.
    fn carry<S: ScrollPosition>(&mut self, scroll: &S) {
        if !S::EXACT {
            return;
        }
        let Some(placed) = self.placed else {
            return;
        };
        let now = scroll.offset();
        let moved = now - placed;
        self.shown += moved;
        self.target += moved;
        self.placed = Some(now);
    }
}

/// Set while the notifies of a scroll are being delivered.
#[derive(Default)]
struct Scrolling(bool);

impl Global for Scrolling {}

/// Tells observers that the notifies about to be delivered are the work of a scroll. The mark
/// lasts until the effects queued so far have been delivered, so a later change of the view is
/// never taken for scrolling.
pub(crate) fn mark_scrolling(cx: &mut App) {
    let marked = &mut cx.default_global::<Scrolling>().0;
    if mem::replace(marked, true) {
        return;
    }
    cx.defer(|cx| cx.defer(|cx| cx.global_mut::<Scrolling>().0 = false));
}

/// Whether the notify an observer is handling was caused by a scroll. An observer of a scrolled
/// view that only cares about the view's own state can leave such a notify alone.
pub fn scrolling(cx: &App) -> bool {
    cx.try_global::<Scrolling>()
        .is_some_and(|scrolling| scrolling.0)
}

fn grid(at: Point<Pixels>, window: &Window) -> Point<Pixels> {
    point(snapped(at.x, window), snapped(at.y, window))
}

/// Where a spring heading for `at` comes to rest: the nearest whole device pixel the scroll can
/// reach. The offset a spring leaves behind is drawn rounded, so a rest between pixels would jump
/// to one on the frame the spring lets go.
fn landing(at: Point<Pixels>, scroll: &impl ScrollPosition, window: &Window) -> Point<Pixels> {
    let (at, reach, scale) = (held(at, scroll), scroll.max_offset(), window.scale_factor());
    point(
        pixel_within(at.x, reach.x, scale),
        pixel_within(at.y, reach.y, scale),
    )
}

/// The whole device pixel nearest an offset that already lies between `-reach` and zero, rounded
/// inward when the nearest one lies past `-reach`.
fn pixel_within(offset: Pixels, reach: Pixels, scale: f32) -> Pixels {
    let device = offset.as_f32() * scale;
    let nearest = device.round();
    let pixel = match nearest < -reach.max(Pixels::ZERO).as_f32() * scale {
        true => device.ceil(),
        false => nearest,
    };
    px(pixel / scale)
}

/// Leave the initial glide alone, then ease in the correction over the tail.
fn attraction(quiet: Duration) -> f32 {
    let t = (quiet.as_secs_f32() / QUIET.as_secs_f32() - 0.5).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Find the row under a projected landing without materializing its siblings.
fn row_at(at: Pixels, count: usize, edge: impl Fn(usize) -> Pixels) -> Option<Range<Pixels>> {
    if count == 0 || at < edge(0) || at >= edge(count) {
        return None;
    }
    let (mut lo, mut hi) = (0, count);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if edge(mid) <= at {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(edge(lo)..edge(hi))
}

/// Leave the first quarter of a typical row free and never pull against the gesture.
fn snap_edge(
    at: Pixels,
    bounds: &Range<Pixels>,
    limit: Pixels,
    row: Pixels,
    direction: Pixels,
) -> Pixels {
    if at <= bounds.start || at >= bounds.end || direction == Pixels::ZERO {
        return at;
    }
    let width = bounds.end - bounds.start;
    let radius = match width <= row * 1.5 {
        true => (width * 0.75).min(row),
        false => row * 0.75,
    };
    let edge = match direction > Pixels::ZERO {
        true => bounds.end.min(limit),
        false => bounds.start.max(Pixels::ZERO),
    };
    match at > Pixels::ZERO && at < limit && (edge - at).abs() <= radius {
        true => edge,
        false => at,
    }
}

fn held(at: Point<Pixels>, scroll: &impl ScrollPosition) -> Point<Pixels> {
    let reach = scroll.max_offset();

    point(
        at.x.clamp(-reach.x.max(Pixels::ZERO), Pixels::ZERO),
        at.y.clamp(-reach.y.max(Pixels::ZERO), Pixels::ZERO),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    async fn table_rounding_does_not_reverse_a_slow_gesture(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, _| {
            let scroll = ScrollHandle::new();
            let mut bar = crate::Scrollbar::new(scroll.clone());
            bar.glide().measure(&scroll, Some(Axis::Vertical));
            scroll.set_offset(point(Pixels::ZERO, px(-10.375)));
            bar.input(true, window);
            bar.quantize(window);
            scroll.set_offset(scroll.offset() - point(Pixels::ZERO, px(0.125)));
            bar.input(true, window);
            assert_eq!(bar.glide().drift.borrow().last_step.y, px(-0.125));
        });
    }

    #[test]
    fn row_lookup_respects_gaps_and_ignores_the_header_and_footer() {
        let edges = [20., 70., 150., 180.].map(px);
        let row = |at| row_at(px(at), 3, |i| edges[i]);
        assert_eq!(row(19.), None);
        assert_eq!(row(145.), Some(px(70.)..px(150.)));
        assert_eq!(row(150.), Some(px(150.)..px(180.)));
        assert_eq!(row(180.), None);
    }

    #[test]
    fn attraction_only_changes_the_tail_of_a_glide() {
        assert_eq!(attraction(Duration::ZERO), 0.);
        assert_eq!(attraction(QUIET / 2), 0.);
        assert!((attraction(QUIET) - 0.5).abs() < 0.001);
        assert_eq!(attraction(QUIET * 2), 1.);
    }

    #[test]
    fn passing_an_edge_releases_it_in_both_directions() {
        let snap = |at, step| snap_edge(px(at), &(px(100.)..px(200.)), px(600.), px(52.), px(step));
        assert_eq!(snap(105., 1.), px(105.));
        assert_eq!(snap(105., -1.), px(100.));
        assert_eq!(snap(195., -1.), px(195.));
        assert_eq!(snap(195., 1.), px(200.));
        assert_eq!(snap(165., 1.), px(200.));
        assert_eq!(snap(135., -1.), px(100.));
        assert_eq!(snap(155., 1.), px(155.));
    }

    #[test]
    fn a_typical_row_captures_beyond_the_midpoint_without_skipping_the_start() {
        let snap = |at| snap_edge(px(at), &(px(0.)..px(52.)), px(500.), px(52.), px(1.));
        assert_eq!(snap(12.), px(12.));
        assert_eq!(snap(13.), px(52.));
        assert_eq!(snap(32.), px(52.));
    }

    #[test]
    fn tall_sections_allow_free_scrolling_and_the_last_partial_row_is_reachable() {
        assert_eq!(
            snap_edge(px(400.), &(px(0.)..px(900.)), px(1000.), px(52.), px(1.)),
            px(400.)
        );
        assert_eq!(
            snap_edge(px(82.), &(px(50.)..px(100.)), px(85.), px(52.), px(1.)),
            px(85.)
        );
    }

    #[test]
    fn a_spring_rests_on_the_nearest_device_pixel_it_can_reach() {
        // -70.8 lies on -88.5 device pixels at a scale of 1.25
        assert_eq!(pixel_within(px(-70.8), px(500.), 1.25), px(-71.2));
        assert_eq!(pixel_within(px(-70.4), px(500.), 1.25), px(-70.4));
        assert_eq!(pixel_within(px(-10.6), px(10.6), 1.), px(-10.));
        assert_eq!(pixel_within(px(0.), px(0.), 2.), px(0.));
    }
}
