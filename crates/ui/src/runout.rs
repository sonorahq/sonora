use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, DispatchPhase, ElementId, ElementTooltip,
    Entity, EntityId, Global, Hitbox, HitboxBehavior, MouseExitEvent, MouseMoveEvent, Pixels,
    ScrollEvent, SharedString, Size, StyleRefinement, Subscription, Task, TooltipId, WeakEntity,
    Window, div, px,
};

use crate::motion::{STEP_STALL, Sprung, paced, spring};
use crate::soft::{Lane, Laned};
use crate::tooltip::{DELAY, Perch, Tooltip};

/// How far apart the end of a line and its own beginning behind it are.
const GAP: Pixels = px(44.);
/// How long a line takes for each pixel it runs, before the listener's pace stretches it.
const PER_PIXEL: Duration = Duration::from_nanos(1_000_000_000 / 30);
/// How long the lines that run on their own rest before each run.
const REST: Duration = Duration::from_secs(3);
/// How long the pointer rests on a line before the line runs, so that a pointer on its way
/// across a list moves nothing.
const POINTED: Duration = Duration::from_millis(600);
/// How long a line takes back to its beginning once the pointer leaves it.
const BACK: Duration = Duration::from_millis(250);
/// How long lines go on running in a window that is not the active one, counted from when it lost
/// focus or the text changed.
const AWAY: Duration = Duration::from_secs(60);
/// How far a line may measure past its room and still count as fitting, since the room is rounded
/// to device pixels while the measured text is not.
const SLACK: Pixels = px(1.);
/// How long a running line may go without a frame before the others stop waiting for it, since a
/// window nobody sees may draw none.
const LOST: Duration = Duration::from_secs(1);
/// How close to its beginning, in pixels, a line going back counts as there.
const LANDED: f32 = 0.05;

/// Builds what a line shows, both the line itself and the copy that follows it, which a screen
/// reader must not hear again.
pub type Content = Rc<dyn Fn(Copy, &mut Window, &mut App) -> AnyElement>;

/// Which of the two of a running line is built.
#[derive(Clone, Copy, PartialEq)]
pub enum Copy {
    Line,
    Behind,
}

/// When a line without room for its end runs past.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Runs {
    /// Once while the pointer rests on it, for the lines of a list. It goes back to its beginning
    /// as soon as the pointer leaves, so no two lines of a list ever run.
    #[default]
    Pointed,
    /// Again and again on its own, for the few lines that stand alone. All of them start together
    /// and rest together, see [`Company`].
    Always,
}

/// A line that turned out wider than its room.
pub(crate) struct Runout {
    pub id: ElementId,
    /// What the line reads. Another text starts anew from its first letter.
    pub text: SharedString,
    pub strip: Strip,
    pub runs: Runs,
    /// Where the whole text shows in a tooltip while motion is reduced, `None` for nowhere.
    pub perch: Option<Perch>,
}

/// What runs past, and how it is laid out.
#[derive(Clone)]
pub struct Strip {
    pub content: Content,
    /// How wide the whole line is, in whole device pixels.
    pub width: Pixels,
    /// Whether the line reads from right to left, so its beginning is at the right.
    pub rtl: bool,
    /// Whether the line has to fade as one picture, see [`Lane::paint`].
    pub layered: bool,
}

/// What a line that is cut short keeps from prepaint to paint.
pub struct Cut {
    kept: Kept,
    hitbox: Option<Hitbox>,
    tooltip: Option<TooltipId>,
    /// The line drawn by its [`Reel`].
    child: Option<AnyElement>,
    /// The line at rest, for an owner that does not paint it itself, and how it is painted.
    rest: Option<(AnyElement, Lane, bool)>,
    text: SharedString,
    perch: Option<Perch>,
}

/// What a line that is cut short keeps across frames.
#[derive(Default)]
struct Keeping {
    text: SharedString,
    tooltip: ElementTooltip,
    hovered: bool,
    /// Counts down while the pointer rests on the line.
    resting: Option<Task<()>>,
    /// Whether the pointer has rested long enough for a run that has not begun.
    due: bool,
    reel: Option<Entity<Reel>>,
}

type Kept = Rc<RefCell<Keeping>>;

impl Keeping {
    /// Forgets the pointer and has a running line go back.
    fn leave(&mut self, cx: &mut App) {
        self.hovered = false;
        self.due = false;
        self.resting = None;
        if let Some(reel) = &self.reel {
            reel.update(cx, |reel, cx| reel.go_back(cx));
        }
    }
}

/// A line that runs past. It draws alone, so whatever holds the line is not drawn again as it
/// moves, and it draws nothing while it rests.
struct Reel {
    strip: Strip,
    runs: Runs,
    /// The view the line stands in, which takes it back once a single run is over.
    host: EntityId,
    stage: Stage,
    /// How far the line is along the way to its next beginning.
    way: Pixels,
    /// When a run last drew a frame, or began.
    moved: Instant,
    /// Whether the line was painted when it was last drawn. It is not inside controls that hid.
    painted: Rc<Cell<bool>>,
    _watch: [Subscription; 2],
}

/// What a [`Reel`] does now.
enum Stage {
    Resting,
    /// Running, and whether a frame of the run is drawn yet.
    Running(bool),
    /// Going back to the beginning, since the pointer left or another line joined.
    Returning(Sprung),
    /// A single run is over.
    Over,
}

/// The lines that run on their own, of every window. They start at the same moment and rest until
/// the last of them is back at its beginning, so a title and the artists under it are either both
/// on the move or both still for a whole rest.
#[derive(Default)]
struct Company {
    lines: Vec<WeakEntity<Reel>>,
    /// Counts down to the next start.
    rest: Option<Task<()>>,
    /// When a window last gained or lost focus or a line last read something new.
    seen: Option<Instant>,
}

impl Global for Company {}

impl Company {
    /// Takes in a line that is new or reads something new. Everyone goes back and rests anew, so
    /// it never stands still beside a line on the move.
    fn join(line: WeakEntity<Reel>, cx: &mut App) {
        Self::tell(cx, Reel::go_back);
        let company = cx.default_global::<Self>();
        company.lines.retain(|line| line.is_upgradable());
        company.lines.push(line);
        company.rest = None;
        Self::see(cx);
    }

    fn see(cx: &mut App) {
        let now = cx.background_executor().now();
        cx.default_global::<Self>().seen = Some(now);
    }

    /// Begins the rest before the next start, unless it is on or a line other than `resting` still
    /// runs. That one calls this in turn once it is back.
    fn rest(resting: EntityId, cx: &mut App) {
        let company = cx.default_global::<Self>();
        if company.rest.is_some() {
            return;
        }
        let lines = company.lines.clone();
        let now = cx.background_executor().now();
        let runs = lines
            .iter()
            .filter(|line| line.entity_id() != resting)
            .filter_map(WeakEntity::upgrade)
            .any(|line| line.read(cx).runs(now));
        if runs {
            return;
        }
        let rest = cx.spawn(async move |cx| {
            cx.background_executor().timer(REST).await;
            cx.update(|cx| {
                cx.default_global::<Self>().rest = None;
                Self::tell(cx, |line, cx| {
                    line.begin(cx);
                    cx.notify();
                });
            });
        });
        cx.default_global::<Self>().rest = Some(rest);
    }

    /// Has every line look again whether it may rest or run, after one of them went away.
    fn look(cx: &mut App) {
        Self::tell(cx, |_, cx| cx.notify());
    }

    fn tell(cx: &mut App, what: impl Fn(&mut Reel, &mut Context<Reel>)) {
        for line in cx.default_global::<Self>().lines.clone() {
            line.update(cx, |line, cx| what(line, cx)).ok();
        }
    }
}

/// Whether a line `width` wide has no room for its end.
pub(crate) fn runs_out(width: Pixels, room: Pixels) -> bool {
    width > room + SLACK
}

/// Whether `text` reads from right to left.
pub(crate) fn reads_rtl(text: &str) -> bool {
    !text.is_ascii() && unicode_bidi::get_base_direction(text) == unicode_bidi::Direction::Rtl
}

/// `width` in as many whole device pixels as hold it.
pub(crate) fn covered(width: Pixels, window: &Window) -> Pixels {
    let scale = window.scale_factor();
    px((f32::from(width) * scale).ceil() / scale)
}

impl Runout {
    /// Places the line into `bounds`. It draws itself only while it may run, and leaves a line at
    /// rest in a list to its owner, which needs no view for it.
    pub fn prepaint(self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> Cut {
        let Self {
            id,
            text,
            strip,
            runs,
            perch,
        } = self;
        let host = window.current_view();
        let kept: Kept = window.with_global_id(id, |global_id, window| {
            window.with_element_state(global_id, |kept: Option<Kept>, _| {
                let kept = kept
                    .filter(|kept| kept.borrow().text == text)
                    .unwrap_or_else(|| {
                        Rc::new(RefCell::new(Keeping {
                            text: text.clone(),
                            ..Keeping::default()
                        }))
                    });
                (kept.clone(), kept)
            })
        });
        let still = cx.reduce_motion();
        let reel = {
            let mut kept = kept.borrow_mut();
            if still {
                kept.due = false;
            }
            // a list that scrolled by itself took the line away from under a resting pointer
            if kept.hovered && !bounds.contains(&window.mouse_position()) {
                kept.leave(cx);
            }
            let over = |reel: &Entity<Reel>| matches!(reel.read(cx).stage, Stage::Over);
            if still || kept.reel.as_ref().is_some_and(over) {
                kept.reel = None;
            }
            let starts = match runs {
                Runs::Always => !still,
                Runs::Pointed => std::mem::take(&mut kept.due),
            };
            if starts && kept.reel.is_none() {
                let strip = strip.clone();
                kept.reel = Some(cx.new(|cx| Reel::new(strip, runs, host, window, cx)));
            }
            kept.reel.clone()
        };
        let child = reel.map(|reel| {
            reel.update(cx, |reel, _| reel.strip = strip);
            let place = StyleRefinement::default()
                .w(bounds.size.width)
                .h(bounds.size.height);
            placed(reel.cached(place).stale(true).island(), bounds, window, cx)
        });
        let hears = match still {
            true => perch.is_some(),
            false => runs == Runs::Pointed,
        };
        let hitbox = hears.then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal));
        let tooltip = hitbox
            .as_ref()
            .filter(|_| still)
            .and_then(|hitbox| kept.borrow().tooltip.clone().prepaint(hitbox, window));
        Cut {
            kept,
            hitbox,
            tooltip,
            child,
            rest: None,
            text,
            perch,
        }
    }

    /// [`Self::prepaint`] for an owner whose line at rest is the element `rest` builds.
    pub fn prepaint_with(
        self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
        rest: impl FnOnce(&mut Window, &mut App) -> AnyElement,
    ) -> Cut {
        let (home, lane) = (self.strip.home(bounds), self.strip.lane(bounds));
        let layered = self.strip.layered;
        let mut cut = self.prepaint(bounds, window, cx);
        if cut.child.is_none() {
            let line = rest(window, cx);
            // The mask cuts the hitboxes too, so a link past the lane's end takes no click.
            let line = window
                .with_content_mask(Some(lane.mask()), |window| placed(line, home, window, cx));
            cut.rest = Some((line, lane, layered));
        }
        cut
    }
}

impl Strip {
    /// The lane a line at rest in `bounds` is painted in.
    pub(crate) fn lane(&self, bounds: Bounds<Pixels>) -> Lane {
        let (left, right) = self.hidden(bounds.size.width, Pixels::ZERO);
        Lane {
            bounds,
            left,
            right,
        }
    }

    /// Where the whole line stands in its room at rest, so that its beginning shows.
    pub fn home(&self, room: Bounds<Pixels>) -> Bounds<Pixels> {
        let mut home = room;
        home.size.width = self.width;
        if self.rtl {
            home.origin.x = room.right() - self.width;
        }
        home
    }

    /// How far it is to the beginning behind the line.
    fn span(&self, window: &Window) -> Pixels {
        self.width + window.pixel_snap(GAP)
    }

    /// How much is hidden past the left and the right side of `room` when the line is `lead` away
    /// from the nearest beginning.
    fn hidden(&self, room: Pixels, lead: Pixels) -> (Pixels, Pixels) {
        let end = (self.width - room).max(Pixels::ZERO) + lead;
        match self.rtl {
            true => (end, lead),
            false => (lead, end),
        }
    }

    /// The line `way` along to its next beginning, filling the room it is put in.
    fn at(&self, way: Pixels, window: &mut Window, cx: &mut App) -> Laned {
        let span = self.span(window);
        let lead = way.min(span - way).max(Pixels::ZERO);
        let line = (self.content)(Copy::Line, window, cx);
        let copy = (self.content)(Copy::Behind, window, cx);
        // Both stand in one box from the first frame, so the copy starts on the pixel grid with
        // the line and lands where the line rests when the run wraps.
        let strip = div()
            .absolute()
            .top_0()
            .h_full()
            .w(self.width)
            .map(|this| match self.rtl {
                true => this.right(-way),
                false => this.left(-way),
            })
            .child(line)
            .child(
                div()
                    .id("behind")
                    .absolute()
                    .top_0()
                    .w(self.width)
                    .left(match self.rtl {
                        true => -span,
                        false => span,
                    })
                    .child(copy),
            );
        let room = div().relative().size_full().child(strip);
        let strip = self.clone();
        Laned::new(room, self.layered, move |room| strip.hidden(room, lead))
    }
}

impl Cut {
    /// Paints the line, with `rest` drawing it at rest where the owner does that, and follows the
    /// pointer over it.
    pub fn paint(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        rest: impl FnOnce(&mut Window, &mut App),
    ) {
        match (&mut self.child, &mut self.rest) {
            (Some(child), _) => child.paint(window, cx),
            (None, Some((line, lane, layered))) => {
                lane.paint(*layered, window, |window| line.paint(window, cx));
            }
            (None, None) => rest(window, cx),
        }
        let Some(hitbox) = self.hitbox.take() else {
            return;
        };
        match cx.reduce_motion() {
            true => self.tell(&hitbox, window, cx),
            false => self.follow(hitbox, window),
        }
    }

    /// Shows the whole text in a tooltip.
    fn tell(&self, hitbox: &Hitbox, window: &mut Window, cx: &mut App) {
        let Some(perch) = self.perch else {
            return;
        };
        let text = self.text.clone();
        let tooltip = self.kept.borrow().tooltip.clone();
        tooltip.paint(
            self.tooltip,
            hitbox,
            Some(DELAY),
            move |host, _, cx| {
                let text = text.clone();
                cx.new(|_| Tooltip::beside(text, perch, host)).into()
            },
            window,
            cx,
        );
    }

    /// Has the line run once the pointer has rested on it, and go back once the pointer leaves or
    /// anything is scrolled, which moves the list under a pointer that rests.
    fn follow(&self, hitbox: Hitbox, window: &mut Window) {
        let kept = self.kept.clone();
        let host = window.current_view();
        window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let hovered = hitbox.is_hovered(window);
            let mut keeping = kept.borrow_mut();
            if keeping.hovered == hovered {
                return;
            }
            if !hovered {
                keeping.leave(cx);
                return;
            }
            keeping.hovered = true;
            let kept = Rc::downgrade(&kept);
            keeping.resting = Some(cx.spawn(async move |cx| {
                cx.background_executor().timer(POINTED).await;
                let Some(kept) = kept.upgrade() else {
                    return;
                };
                kept.borrow_mut().due = true;
                cx.update(|cx| cx.notify(host));
            }));
        });
        let kept = self.kept.clone();
        window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && kept.borrow().hovered {
                kept.borrow_mut().leave(cx);
            }
        });
        let kept = self.kept.clone();
        window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && kept.borrow().hovered {
                kept.borrow_mut().leave(cx);
            }
        });
    }
}

impl Reel {
    fn new(
        strip: Strip,
        runs: Runs,
        host: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if runs == Runs::Always {
            Company::join(cx.weak_entity(), cx);
            cx.on_release(|_, cx| Company::look(cx)).detach();
        }
        let watch = [
            cx.observe_window_activation(window, |_, _, cx| {
                Company::see(cx);
                cx.notify();
            }),
            cx.observe_window_visibility(window, |_, _, _, cx| cx.notify()),
        ];
        Self {
            strip,
            runs,
            host,
            stage: match runs {
                Runs::Pointed => Stage::Running(false),
                Runs::Always => Stage::Resting,
            },
            way: Pixels::ZERO,
            moved: cx.background_executor().now(),
            painted: Rc::new(Cell::new(true)),
            _watch: watch,
        }
    }

    fn begin(&mut self, cx: &Context<Self>) {
        self.stage = Stage::Running(false);
        self.moved = cx.background_executor().now();
    }

    /// Whether the line is on the move and still draws frames.
    fn runs(&self, now: Instant) -> bool {
        matches!(self.stage, Stage::Running(_) | Stage::Returning(_)) && now - self.moved < LOST
    }

    /// Turns a run round to the first letter.
    fn go_back(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stage, Stage::Running(_)) {
            self.stage = Stage::Returning(Sprung::at(f32::from(self.way)));
            cx.notify();
        }
    }

    /// Whether a run may begin. One that begins by itself does not in a window nobody sees or that
    /// has been left alone for long.
    fn watched(&self, window: &Window, now: Instant, cx: &App) -> bool {
        if self.runs == Runs::Pointed {
            return true;
        }
        let seen = cx.try_global::<Company>().and_then(|company| company.seen);
        let lately = seen.is_none_or(|seen| now - seen < AWAY);
        window.is_visible() && (window.is_window_active() || lately)
    }

    /// Moves the line on to where it stands this frame.
    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let span = self.strip.span(window);
        let painted = self.painted.replace(false);
        let watched = painted && self.watched(window, now, cx);
        let over = match &mut self.stage {
            Stage::Over => return,
            Stage::Resting => {
                if watched {
                    Company::rest(cx.entity_id(), cx);
                }
                return;
            }
            Stage::Running(false) if !watched => true,
            Stage::Running(true) if !painted => true,
            Stage::Running(drawn) => {
                let passed = match drawn {
                    true => (now - self.moved).min(STEP_STALL),
                    false => Duration::ZERO,
                };
                *drawn = true;
                self.moved = now;
                self.way += px(passed.as_secs_f32() / paced(PER_PIXEL).as_secs_f32());
                self.way >= span
            }
            Stage::Returning(back) => {
                let config = spring(paced(BACK).as_secs_f32(), 0.);
                self.way = px(back.follow(0., config, LANDED, window, cx));
                back.resting()
            }
        };
        if !over {
            window.request_animation_frame();
            return;
        }
        self.way = Pixels::ZERO;
        match self.runs {
            Runs::Always => {
                self.stage = Stage::Resting;
                // the rest begins with this frame, or with the last line to come back
                if watched {
                    Company::rest(cx.entity_id(), cx);
                }
            }
            Runs::Pointed => {
                self.stage = Stage::Over;
                let host = self.host;
                window.on_next_frame(move |_, cx| cx.notify(host));
            }
        }
    }
}

impl Render for Reel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step(window, cx);
        let line = self.strip.clone().at(self.way, window, cx);
        line.tells(self.painted.clone())
    }
}

/// Lays `line` out in `bounds` and prepaints it there.
fn placed(
    line: impl IntoElement,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let mut line = line.into_any_element();
    line.layout_as_root(Size::<AvailableSpace>::from(bounds.size), window, cx);
    line.prepaint_at(bounds.origin, window, cx);
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, WindowVisibility};

    const WIDTH: Pixels = px(256.);

    fn reel(runs: Runs, cx: &mut TestAppContext) -> (Entity<Reel>, VisualTestContext) {
        cx.add_window_view(move |window, cx| {
            let host = cx.entity_id();
            Reel::new(strip(), runs, host, window, cx)
        })
    }

    fn strip() -> Strip {
        Strip {
            content: Rc::new(|_, _, _| div().into_any_element()),
            width: WIDTH,
            rtl: false,
            layered: false,
        }
    }

    /// Lets `span` pass, drawing the frames asked for at 60 a second, and answers how many were.
    fn pass(span: Duration, cx: &mut VisualTestContext) -> usize {
        let frame = Duration::from_micros(16_667);
        let count = (span.as_secs_f32() / frame.as_secs_f32()).round() as usize;
        (0..count)
            .filter(|_| {
                cx.executor().advance_clock(frame);
                cx.run_until_parked();
                cx.run_frame()
            })
            .count()
    }

    fn way(reel: &Entity<Reel>, cx: &mut VisualTestContext) -> f32 {
        cx.read(|cx| f32::from(reel.read(cx).way))
    }

    #[gpui::test]
    fn a_line_rests_and_runs_past_again_and_again(cx: &mut TestAppContext) {
        let (reel, ref mut cx) = reel(Runs::Always, cx);
        cx.run_until_parked();
        pass(Duration::from_millis(200), cx);
        assert_eq!(pass(REST - Duration::from_millis(400), cx), 0);
        assert_eq!(way(&reel, cx), 0.);

        pass(Duration::from_millis(1200), cx);
        assert!((way(&reel, cx) - 30.).abs() < 2., "{}", way(&reel, cx));

        let rest = (f32::from(WIDTH + GAP) - 30.) / 30.;
        pass(Duration::from_secs_f32(rest + 0.5), cx);
        assert_eq!(way(&reel, cx), 0., "the copy stands where the line rests");
        pass(REST, cx);
        assert!(way(&reel, cx) > 0., "and it runs again");
    }

    #[gpui::test]
    fn a_hidden_window_starts_no_run(cx: &mut TestAppContext) {
        let (reel, ref mut cx) = reel(Runs::Always, cx);
        cx.run_until_parked();
        cx.simulate_visibility_change(WindowVisibility::Hidden);
        pass(REST * 3, cx);
        assert_eq!(way(&reel, cx), 0.);
        cx.simulate_visibility_change(WindowVisibility::Visible);
        pass(REST + Duration::from_millis(500), cx);
        assert!(way(&reel, cx) > 0.);
    }

    /// Controls that hide once they fall asleep, with a line in them.
    struct Controls {
        line: Entity<Reel>,
        asleep: bool,
    }

    impl Render for Controls {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .when(self.asleep, |this| this.invisible())
                .child(self.line.clone())
        }
    }

    #[gpui::test]
    fn a_line_in_controls_that_hid_asks_for_no_frames(cx: &mut TestAppContext) {
        let (controls, ref mut cx) = cx.add_window_view(|window, cx| {
            let host = cx.entity_id();
            Controls {
                line: cx.new(|cx| Reel::new(strip(), Runs::Always, host, window, cx)),
                asleep: false,
            }
        });
        cx.run_until_parked();
        let line = cx.read(|cx| controls.read(cx).line.clone());
        pass(REST + Duration::from_secs(1), cx);
        assert!(way(&line, cx) > 0.);
        let sleep = |asleep: bool, cx: &mut VisualTestContext| {
            controls.update(cx, |controls, cx| {
                controls.asleep = asleep;
                cx.notify();
            });
            pass(Duration::from_secs(1), cx);
        };
        sleep(true, cx);
        assert_eq!(way(&line, cx), 0.);
        assert_eq!(pass(REST * 3, cx), 0);

        sleep(false, cx);
        // the controls draw more than one frame as they come back
        sleep(false, cx);
        pass(REST, cx);
        assert!(way(&line, cx) > 0.);
    }

    #[gpui::test]
    fn a_line_the_pointer_left_goes_back_to_its_first_letter(cx: &mut TestAppContext) {
        let (reel, ref mut cx) = reel(Runs::Pointed, cx);
        cx.run_until_parked();
        pass(Duration::from_secs(8), cx);
        let left = way(&reel, cx);
        assert!(left > f32::from(WIDTH + GAP) / 2.);
        reel.update(cx, |reel, cx| reel.go_back(cx));
        cx.run_until_parked();
        assert!(cx.read(|cx| matches!(reel.read(cx).stage, Stage::Returning(_))));
    }

    /// Two lines that stand alone in one window, one twice as long as the other.
    struct Pair([Entity<Reel>; 2]);

    impl Render for Pair {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().children(self.0.clone())
        }
    }

    #[gpui::test]
    fn lines_that_run_on_their_own_start_and_rest_together(cx: &mut TestAppContext) {
        let (pair, ref mut cx) = cx.add_window_view(|window, cx| {
            let host = cx.entity_id();
            let mut line = |width| {
                let strip = Strip { width, ..strip() };
                cx.new(|cx| Reel::new(strip, Runs::Always, host, window, cx))
            };
            Pair([line(WIDTH), line(WIDTH * 2.)])
        });
        cx.run_until_parked();
        let lines = cx.read(|cx| pair.read(cx).0.clone());
        let span = |line: usize| {
            Duration::from_secs_f32(match line {
                0 => f32::from(WIDTH + GAP) / 30.,
                _ => f32::from(WIDTH * 2. + GAP) / 30.,
            })
        };
        pass(REST + Duration::from_secs(1), cx);
        assert!(lines.iter().all(|line| way(line, cx) > 20.));

        pass(span(0), cx);
        assert_eq!(way(&lines[0], cx), 0., "the short line waits");
        assert!(way(&lines[1], cx) > 0.);
        pass(span(1) - span(0), cx);
        assert!(lines.iter().all(|line| way(line, cx) == 0.));
        assert_eq!(pass(REST - Duration::from_millis(1500), cx), 0);
        pass(Duration::from_millis(1500), cx);
        assert!(lines.iter().all(|line| way(line, cx) > 0.));

        pair.update_in(cx, |_, window, cx| {
            let host = cx.entity_id();
            cx.new(|cx| Reel::new(strip(), Runs::Always, host, window, cx))
        });
        let back =
            |line: &Entity<Reel>| cx.read(|cx| matches!(line.read(cx).stage, Stage::Returning(_)));
        assert!(
            lines.iter().all(back),
            "a third line has the others wait for it"
        );
    }

    #[test]
    fn only_text_that_begins_in_an_rtl_script_runs_the_other_way() {
        assert!(!reads_rtl("Song"));
        assert!(!reads_rtl("Björk, فيروز"));
        assert!(reads_rtl("فيروز"));
        assert!(reads_rtl("«שיר» Song"));
        assert!(!reads_rtl("🎉 1999"));
    }
}
