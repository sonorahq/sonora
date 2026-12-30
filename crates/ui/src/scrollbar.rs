use std::cell::Cell as Slot;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    AnyWindowHandle, App, Context, DragMoveEvent, Empty, EntityId, ListState, MouseButton,
    MouseDownEvent, Pixels, Point, Render, ScrollEvent, ScrollHandle, SpringConfig, Task,
    WeakEntity, Window, anchored, deferred, div, img, point, px,
};

use crate::glide::Glide;
use crate::motion::{Glowing as _, Sprung, paced, spring};
use crate::theme::ActiveTheme as _;
use crate::tooltip::{Perch, Tipped as _};

const BAR: Pixels = px(6.);
/// The thickness of the tick that marks the playing row.
const TICK: Pixels = px(2.);
/// How far the tick reaches past the bar on each side.
const TICK_OVERHANG: Pixels = px(2.);
/// The area around the tick that takes the pointer, since the tick alone is too thin to hit. It
/// reaches from the region's edge inward past the bar.
const TICK_HIT: Pixels = px(20.);
const TICK_HIT_WIDTH: Pixels = px(24.);
const TICK_GROUP: &str = "scrollbar-tick";
/// How many screens long a region must be before it marks the playing row, since a shorter one
/// reaches the row in a flick of the wheel.
const TICK_SCREENS: f32 = 3.;
/// How far the bar's hit area reaches past the region's side edge.
pub(crate) const REACH: Pixels = px(2.);
const THUMB_INSET: Pixels = px(4.);
const MIN_THUMB: Pixels = px(24.);
const TRACK_INSET: Pixels = px(4.);
const LINGER: Duration = Duration::from_secs(2);
/// How long the spring takes to fade the bar in as the region scrolls and out once it settles,
/// before the listener's pace stretches it.
const FADE: Duration = Duration::from_millis(250);
/// How close the fade may come to shown or hidden and still count as landed.
const FADE_REST: f32 = 0.005;
const RESTING: f32 = 0.35;
const ACTIVE: f32 = 0.55;
const MIDDLE_SCROLL_DEADZONE: Pixels = px(8.);
const MIDDLE_SCROLL_SPEED: f32 = 16.;
const MIDDLE_SCROLL_MAX_SPEED: f32 = 200000.;
/// How far inside a snap band a scroll may land and still count as at its end.
const SNAP_SLACK: Pixels = px(0.5);
/// The longest a middle-button auto-scroll takes to cross the snap band, however slowly it was
/// moving when it came in.
const SNAP_CROSSING: Duration = Duration::from_millis(250);
/// The glyph drawn where a middle-button auto-scroll was pressed, as browsers do.
const MIDDLE_SCROLL_MARKER: &str = "icons/scroll.svg";

type HoverGuard = Rc<dyn Fn(bool, AnyWindowHandle, &mut App)>;
type ScrollGuard = Rc<dyn Fn(Pixels, &mut App) -> Option<Pixels>>;

/// The scrollbar middle-button auto-scrolling drives now, one for the whole app. A window
/// closing clears it, so a latched auto-scroll in a closed window cannot swallow wheel
/// events in windows that stay open.
#[derive(Default)]
pub struct MiddleScroll {
    active: Option<WeakEntity<Scrollbar>>,
    watching_close: bool,
}

impl gpui::Global for MiddleScroll {}

#[derive(Clone)]
enum Target {
    Area(ScrollHandle),
    List(ListState),
}

impl Target {
    fn top(&self) -> Pixels {
        match self {
            Self::Area(scroll) => scroll.bounds().origin.y,
            Self::List(scroll) => scroll.viewport_bounds().origin.y,
        }
    }

    fn viewport(&self) -> Pixels {
        match self {
            Self::Area(scroll) => scroll.bounds().size.height,
            Self::List(scroll) => scroll.viewport_bounds().size.height,
        }
    }

    fn hidden(&self) -> Pixels {
        match self {
            Self::Area(scroll) => scroll.max_offset().y,
            Self::List(scroll) => scroll.max_offset_for_scrollbar().y,
        }
    }

    fn offset(&self) -> Pixels {
        match self {
            Self::Area(scroll) => scrolled(scroll),
            Self::List(scroll) => (-scroll.scroll_px_offset_for_scrollbar().y)
                .clamp(Pixels::ZERO, scroll.max_offset_for_scrollbar().y),
        }
    }

    fn set_offset(&self, offset: Pixels) {
        let point = point(Pixels::ZERO, -offset);
        match self {
            Self::Area(scroll) => scroll.set_offset(point),
            Self::List(scroll) => scroll.set_offset_from_scrollbar(point),
        }
    }

    fn drag_started(&self) {
        if let Self::List(scroll) = self {
            scroll.scrollbar_drag_started();
        }
    }

    fn drag_ended(&self) {
        if let Self::List(scroll) = self {
            scroll.scrollbar_drag_ended();
        }
    }
}

#[derive(Clone)]
struct Grab {
    owner: EntityId,
    start: Slot<Pixels>,
    offset: Slot<Pixels>,
    /// Where the drag last put the region, which tells the way it is heading.
    last: Slot<Pixels>,
}

/// One middle-button auto-scroll: `origin` is where the button went down and
/// `current` where the pointer is now. `dragged` remembers that the pointer once
/// left the deadzone while the button was held, which is what makes the release
/// end the mode.
#[derive(Clone, Copy)]
struct MiddleGrip {
    origin: Point<Pixels>,
    current: Pixels,
    last: Instant,
    armed: bool,
    dragged: bool,
    /// The speed in pixels a second, signed down, the auto-scroll crosses the snap band at once
    /// it has come in, while it is inside.
    crossing: Option<f32>,
}

impl Render for Grab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub fn scrolled(scroll: &ScrollHandle) -> Pixels {
    (-scroll.offset().y).clamp(Pixels::ZERO, scroll.max_offset().y)
}

/// A row a scrollbar marks on its track, in the scrolled content's own coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowMarker {
    /// The middle of the row, measured from the top of the scrolled content.
    pub center: Pixels,
    /// How much of the top of the region a sticky header covers, so a row under it counts as
    /// off screen.
    pub covered_top: Pixels,
    /// How much of the bottom of the region chrome such as a see-through player bar covers.
    pub covered_bottom: Pixels,
}

pub struct Scrollbar {
    scroll: ScrollHandle,
    list: Option<ListState>,
    seen: Pixels,
    /// Whether the bar shows, from the moment the region scrolls until it has rested a while.
    awake: bool,
    /// Whether the pointer is over the strip along the region's edge. With [`Self::on_thumb`]
    /// it keeps a bar that shows from fading out, but never brings up a hidden one.
    hovered: bool,
    /// Whether the pointer is over the thumb, which stands in from that strip and so hears the
    /// pointer apart from it.
    on_thumb: bool,
    always_visible: bool,
    /// Whether the bar only shows where the region is while it scrolls and takes no pointer.
    passive: bool,
    /// The playing row a table asked to mark, if any.
    marker: Option<RowMarker>,
    track_inset: Pixels,
    /// How far the thumb stands in from the region's side edge.
    edge_inset: Pixels,
    track_top: Pixels,
    track_bottom: Pixels,
    maximum: Option<Pixels>,
    hover_guard: Option<HoverGuard>,
    scroll_guard: Option<ScrollGuard>,
    /// The one timer that fades the bar out once it has rested for `LINGER`. It stays while the
    /// bar keeps being woken and sleeps again for whatever is left of the rest.
    linger: Option<Task<()>>,
    /// When the bar was last woken, which the rest runs from.
    woken: Instant,
    /// How far the bar has faded in, springing towards shown while it is awake.
    fade: Sprung,
    glide: Glide,
    following: bool,
    nudges: u64,
    middle_scroll: Option<MiddleGrip>,
    /// The part of the offset `quantize` rounded off, which the next frame adds back so motion
    /// smaller than a device pixel per frame still adds up.
    remainder: Slot<Pixels>,
    /// The offsets the reader's scroll glides through rather than lands in. See
    /// [`Self::snap_past`].
    snap_band: Option<Range<Pixels>>,
    /// Whether the glide under way is one that carries a scroll through the snap band.
    snapping: bool,
    /// Where the region stood when the bar last checked it against the snap band, which tells
    /// the way it has moved since.
    checked: Pixels,
    /// The way an auto-scroll that ended inside the snap band was crossing it, down when true,
    /// which the region keeps to on its way out.
    heading: Option<bool>,
}

impl Scrollbar {
    pub fn new(scroll: ScrollHandle) -> Self {
        Self {
            scroll,
            list: None,
            seen: Pixels::ZERO,
            awake: false,
            hovered: false,
            on_thumb: false,
            always_visible: false,
            passive: false,
            marker: None,
            track_inset: Pixels::ZERO,
            edge_inset: THUMB_INSET,
            track_top: Pixels::ZERO,
            track_bottom: Pixels::ZERO,
            maximum: None,
            hover_guard: None,
            scroll_guard: None,
            linger: None,
            woken: Instant::now(),
            fade: Sprung::at(0.),
            glide: Glide::default(),
            following: false,
            nudges: 0,
            middle_scroll: None,
            remainder: Slot::new(Pixels::ZERO),
            snap_band: None,
            snapping: false,
            checked: Pixels::ZERO,
            heading: None,
        }
    }

    pub fn inset() -> Self {
        Self::new(ScrollHandle::new())
            .always_visible()
            .track_inset(TRACK_INSET)
    }

    pub fn list(list: ListState) -> Self {
        let mut scrollbar = Self::new(ScrollHandle::new());
        scrollbar.list = Some(list);
        scrollbar
    }

    /// Marks a table row on the track until the row itself scrolls into view.
    pub fn set_table_marker(&mut self, marker: Option<RowMarker>, cx: &mut Context<Self>) {
        if self.marker == marker {
            return;
        }
        self.marker = marker;
        cx.notify();
    }

    /// Clears the marker when a shared region stops displaying a table.
    pub fn clear_table_marker(&mut self, cx: &mut Context<Self>) {
        if self.marker.is_none() {
            return;
        }
        self.marker = None;
        cx.notify();
    }

    pub fn always_visible(mut self) -> Self {
        self.always_visible = true;
        self
    }

    /// Makes the bar a mark of where the region is scrolled to, drawn only while it moves. It
    /// never appears under the pointer and cannot be dragged or clicked, so it claims no strip
    /// along the region's edge. The wheel and the middle button scroll the region as before.
    pub fn passive(mut self) -> Self {
        self.passive = true;
        self
    }

    /// Switches the bar between [`Self::passive`] and one that can be hovered, dragged and
    /// clicked, for a region that only sometimes has room for it.
    pub fn set_passive(&mut self, passive: bool, cx: &mut Context<Self>) {
        if self.passive != passive {
            self.passive = passive;
            self.hovered = false;
            self.on_thumb = false;
            self.pointed(cx);
            cx.notify();
        }
    }

    pub fn paced(mut self, pace: f32) -> Self {
        self.glide.set_pace(pace);
        self
    }

    pub fn spring(mut self, spring: SpringConfig) -> Self {
        self.glide.set_spring(spring);
        self
    }

    pub fn watching(mut self, view: EntityId) -> Self {
        self.glide.watch(view);
        self
    }

    pub fn track_inset(mut self, inset: Pixels) -> Self {
        self.track_inset = inset;
        self
    }

    /// Stands the thumb `inset` in from the region's side edge instead of the usual distance,
    /// for a region whose own padding already keeps it clear of the content.
    pub fn edge_inset(mut self, inset: Pixels) -> Self {
        self.edge_inset = inset;
        self
    }

    /// Pins the track's top below a floating header, so the bar never slides under
    /// a blur. Unlike the inset this only moves the top, never the bottom.
    pub fn track_top(mut self, top: Pixels) -> Self {
        self.track_top = top.max(Pixels::ZERO);
        self
    }

    /// The [`Self::track_top`] counterpart for a bar that already exists. Notifies only
    /// when the offset actually moved.
    pub fn set_track_top(&mut self, top: Pixels, cx: &mut Context<Self>) -> bool {
        let top = top.max(Pixels::ZERO);
        if self.track_top == top {
            return false;
        }
        self.track_top = top;
        cx.notify();
        true
    }

    pub fn remember_offset(&mut self, offset: Pixels) {
        self.seen = offset;
    }

    /// Keeps the entire track above an overlaid bottom control without reducing the region's
    /// scroll viewport. Notifies only when the clearance changes.
    pub fn set_track_bottom(&mut self, bottom: Pixels, cx: &mut Context<Self>) -> bool {
        let bottom = bottom.max(Pixels::ZERO);
        if self.track_bottom == bottom {
            return false;
        }
        self.track_bottom = bottom;
        cx.notify();
        true
    }

    pub fn nudges(&self) -> u64 {
        self.nudges
    }

    /// Whether the pointer is parked on the bar while it shows. Fullscreen reads this to keep
    /// its chrome awake while the reader holds the scrollbar.
    pub fn hovered(&self) -> bool {
        (self.hovered || self.on_thumb) && self.showing()
    }

    /// Records that the reader moved the view themselves. A precise scroll needs
    /// no smoothing, but it is still theirs, and anything following the view has
    /// to know to stop.
    pub fn stirred(&mut self) {
        self.taken_over();
        if let Some(list) = &self.list {
            self.glide.jump(list, list.scroll_px_offset_for_scrollbar());
            self.following = false;
        } else if self.glide.stop(&self.scroll) {
            self.following = false;
        }
        self.nudges = self.nudges.wrapping_add(1);
    }

    /// Lets go of whatever carried the region through the snap band, since another scroll took
    /// it over.
    fn taken_over(&mut self) {
        self.snapping = false;
        if let Some(middle) = self.middle_scroll.as_mut() {
            middle.crossing = None;
        }
    }

    pub fn nudge(&mut self, window: &mut Window) {
        self.taken_over();
        self.following = false;
        self.nudges = self.nudges.wrapping_add(1);
        match &self.list {
            Some(list) => self.glide.nudge(list, window),
            None => self.glide.nudge(&self.scroll, window),
        }
    }

    pub fn aim(&mut self, to: Pixels, window: &mut Window) {
        self.taken_over();
        let across = self.scroll.offset().x;
        match &self.list {
            Some(list) => self.glide.aim(list, point(Pixels::ZERO, to), window),
            None => self.glide.aim(&self.scroll, point(across, to), window),
        }
        self.following = true;
    }

    pub fn place(&mut self, at: Pixels) {
        self.taken_over();
        let across = self.scroll.offset().x;
        match &self.list {
            Some(list) => self.glide.jump(list, point(Pixels::ZERO, at)),
            None => self.glide.jump(&self.scroll, point(across, at)),
        }
        self.seen = match &self.list {
            Some(list) => list.scroll_px_offset_for_scrollbar().y,
            None => self.scroll.offset().y,
        };
        self.following = true;
    }

    /// Puts the region at `at` like [`Self::place`], keeping the fraction of a pixel that layout
    /// cannot show in [`Self::presentation`], for a region that creeps less than a pixel a frame.
    pub fn place_fine(&mut self, at: Pixels, window: &Window) {
        self.taken_over();
        let across = self.scroll.offset().x;
        match &self.list {
            Some(list) => self.glide.jump_fine(list, point(Pixels::ZERO, at), window),
            None => self
                .glide
                .jump_fine(&self.scroll, point(across, at), window),
        }
        self.seen = match &self.list {
            Some(list) => list.scroll_px_offset_for_scrollbar().y,
            None => self.scroll.offset().y,
        };
        self.following = true;
    }

    /// Whether a glide, the reader's wheel or an aim, is still moving the region.
    pub fn gliding(&self) -> bool {
        self.glide.gliding()
    }

    pub fn goal(&self) -> Pixels {
        match &self.list {
            Some(list) => self.glide.goal(list).y,
            None => self.glide.goal(&self.scroll).y,
        }
    }

    pub fn presentation(&self) -> gpui::Point<Pixels> {
        match &self.list {
            Some(list) => self.glide.presentation(list),
            None => self.glide.presentation(&self.scroll),
        }
    }

    pub fn sync(&self) {
        match &self.list {
            Some(list) => self.glide.sync(list),
            None => self.glide.sync(&self.scroll),
        }
    }

    /// Picks a glide back up whose frame request went missing. See [`Glide::revive`].
    pub fn revive(&self, window: &mut Window) {
        match &self.list {
            Some(list) => self.glide.revive(list, window),
            None => self.glide.revive(&self.scroll, window),
        }
    }

    /// Rounds the region's offset to whole device pixels, so a header pinned against it holds
    /// still. What the rounding takes off is added back on the next call, otherwise a touchpad
    /// moving less than half a pixel per frame would stall and a fling would stop short of the top.
    /// Both stay inside the scroll range, since gpui clamps a rounded offset past the far end
    /// back to its fractional end and the remainder has to follow what is actually applied.
    pub fn quantize(&self, window: &Window) {
        let offset = self.scroll.offset();
        let max = self.scroll.max_offset().y;
        // Before the first layout there is no range yet, so only the top is a bound.
        let bounded = |y: Pixels| match max > Pixels::ZERO {
            true => y.clamp(-max, Pixels::ZERO),
            false => y.min(Pixels::ZERO),
        };
        let wanted = bounded(offset.y + self.remainder.get());
        let placed = bounded(crate::metrics::snapped(wanted, window));
        self.remainder.set(wanted - placed);
        if placed != offset.y {
            self.scroll.set_offset(point(offset.x, placed));
        }
    }

    /// Keeps the region from standing inside the offsets of `band`. A scroll that would land
    /// inside it, by whatever input, glides on through to the end it was heading for, in the same
    /// motion. A region that cannot scroll as far as the band's end may rest at its foot.
    pub fn snap_past(&mut self, band: Option<Range<Pixels>>) {
        self.snap_band = band;
    }

    /// Takes a wheel or touchpad scroll the region has already moved by: a wheel's step glides
    /// and a touchpad's lands as it is. When it would land inside the snap band, the region glides
    /// on to the band's end in the scroll's direction instead. A touchpad scroll during that glide
    /// is carried along by it rather than stopping it.
    pub fn heard(&mut self, event: &ScrollEvent, window: &mut Window) {
        let delta = event
            .delta
            .pixel_delta(window.line_height(), window.viewport_size())
            .y;
        let carried = event.delta.precise() && self.snapping && self.glide.gliding();
        let landing = match event.delta.precise() {
            true => {
                if !carried {
                    self.stirred();
                }
                self.offset()
            }
            false => {
                self.nudge(window);
                -self.goal()
            }
        };
        if delta == Pixels::ZERO {
            return;
        }
        // Fingers that leave the band take the scroll back from the glide.
        if !self.snap_through(landing, delta < Pixels::ZERO, window) && carried {
            self.stirred();
        }
    }

    /// Glides on to the end of the snap band the way `down` points when the reader's scroll would
    /// land at `to` inside it. Returns whether it did, in which case `to` is never applied.
    fn snap_through(&mut self, to: Pixels, down: bool, window: &mut Window) -> bool {
        let Some(band) = self.snap_band.clone() else {
            return false;
        };
        // A region too short to scroll through the whole band rests at its foot.
        let band = band.start..band.end.min(self.hidden());
        let Some(goal) = snapped_past(to, band, down, window.scale_factor()) else {
            return false;
        };
        self.aim(-goal, window);
        self.snapping = true;
        // The glide is the reader's own scroll carried on, so the bar shows for it as for any.
        self.following = false;
        true
    }

    /// Carries a region that came to stand inside the snap band by any way at all, a
    /// middle-button auto-scroll, a jump or a resize among them, on to the end it was moving
    /// toward, or to the nearer end when it did not move. A glide under way lands first, and a
    /// middle-button auto-scroll crosses the band at its own speed.
    fn keep_out_of_band(&mut self, window: &mut Window) {
        let offset = self.offset();
        let was = std::mem::replace(&mut self.checked, offset);
        let heading = self.heading.take();
        let Some(band) = self.snap_band.clone() else {
            return;
        };
        let band = band.start..band.end.min(self.hidden());
        if self.glide.gliding() || self.middle_scroll.is_some_and(|m| m.crossing.is_some()) {
            return;
        }
        let down = match (heading, offset == was) {
            (Some(down), _) => down,
            (None, true) => offset - band.start > band.end - offset,
            (None, false) => offset > was,
        };
        self.snap_through(offset, down, window);
    }

    /// How far down the region is scrolled, whichever kind of scrolling it does.
    pub fn offset(&self) -> Pixels {
        self.target().offset()
    }

    /// How far down the region can scroll at most, whichever kind of scrolling it does.
    pub fn hidden(&self) -> Pixels {
        self.target().hidden()
    }

    /// The height of the part on screen.
    pub fn viewport(&self) -> Pixels {
        self.target().viewport()
    }

    pub fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    /// Starts middle-button auto-scrolling at the pointer's current vertical position.
    pub fn middle_scroll_start(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> bool {
        let target = self.target();
        if target.hidden() <= Pixels::ZERO {
            return false;
        }
        self.stirred();
        self.middle_scroll = Some(MiddleGrip {
            origin: position,
            current: position.y,
            last: Instant::now(),
            armed: false,
            dragged: false,
            crossing: None,
        });
        self.schedule_middle_scroll(window, cx);
        true
    }

    /// Updates the pointer position while middle-button auto-scrolling is active.
    pub fn middle_scroll_move(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &Context<Self>,
    ) {
        let Some(middle) = self.middle_scroll.as_mut() else {
            return;
        };
        middle.current = position.y;
        if (middle.current - middle.origin.y).abs() > MIDDLE_SCROLL_DEADZONE {
            middle.dragged = true;
        }
        self.schedule_middle_scroll(window, cx);
    }

    /// Ends middle-button auto-scrolling. One that ends while crossing the snap band leaves the
    /// region to glide on out of it the same way.
    pub fn middle_scroll_cancel(&mut self, cx: &mut Context<Self>) {
        let Some(middle) = self.middle_scroll.take() else {
            return;
        };
        if let Some(crossing) = middle.crossing {
            self.heading = Some(crossing > 0.);
            cx.notify();
        }
    }

    /// Answers a middle-button release at `position` the way a browser does. A press
    /// that was held and dragged ends with the release, while a plain click leaves the
    /// mode on until the next press. The release position counts as a drag too, since
    /// a pointer that left the window sends no moves. Returns whether the mode ended.
    pub fn middle_scroll_release(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(middle) = self.middle_scroll else {
            return false;
        };
        let dragged =
            middle.dragged || (position.y - middle.origin.y).abs() > MIDDLE_SCROLL_DEADZONE;
        if !dragged {
            return false;
        }
        self.middle_scroll_cancel(cx);
        true
    }

    fn schedule_middle_scroll(&mut self, window: &mut Window, cx: &Context<Self>) {
        let Some(middle) = self.middle_scroll.as_mut() else {
            return;
        };
        if middle.armed {
            return;
        }
        middle.armed = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.middle_scroll_frame(window, cx);
        });
    }

    fn middle_scroll_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut middle) = self.middle_scroll else {
            return;
        };
        middle.armed = false;

        let now = Instant::now();
        let elapsed = now.duration_since(middle.last).as_secs_f32().clamp(0., 0.1);
        middle.last = now;
        // A glide carrying the region through the snap band runs its course first.
        if self.snapping && self.glide.gliding() {
            middle.crossing = None;
            self.middle_scroll = Some(middle);
            self.schedule_middle_scroll(window, cx);
            return;
        }

        let distance = middle.current - middle.origin.y;
        let direction = distance.signum();
        let distance = distance.abs() - MIDDLE_SCROLL_DEADZONE;
        let speed = match distance > Pixels::ZERO {
            true => {
                direction
                    * (distance.as_f32() * MIDDLE_SCROLL_SPEED * 2.).min(MIDDLE_SCROLL_MAX_SPEED)
            }
            false => 0.,
        };
        let target = self.target();
        let hidden = self.maximum.unwrap_or_else(|| target.hidden());
        let band = self
            .snap_band
            .clone()
            .map(|band| band.start..band.end.min(hidden));
        // Inside the snap band the scroll keeps the way and at least the speed it came in with.
        let velocity = match middle.crossing.filter(|_| band.is_some()) {
            Some(crossing)
                if speed.signum() != crossing.signum() || speed.abs() < crossing.abs() =>
            {
                crossing
            }
            _ => speed,
        };
        if velocity == 0. {
            self.middle_scroll = Some(middle);
            return;
        }

        let mut offset = (target.offset() + px(velocity * elapsed)).clamp(Pixels::ZERO, hidden);
        // The crossing carries the region only to the band's end, and the pointer's own speed
        // takes it on from there.
        if let Some(band) = band.as_ref().filter(|_| velocity != speed) {
            let scale = window.scale_factor();
            offset = match velocity > 0. {
                true => offset.min(px((band.end.as_f32() * scale).ceil() / scale)),
                false => offset.max(px((band.start.as_f32() * scale).floor() / scale)),
            };
        }
        middle.crossing = band
            // The whole band counts here, not just past the slack, so the crossing holds from
            // the first frame inside it even when quantizing moves the offset a fraction on.
            .filter(|band| offset > band.start && offset < band.end)
            .map(|band| {
                let least = (band.end - band.start).as_f32() / SNAP_CROSSING.as_secs_f32();
                middle
                    .crossing
                    .unwrap_or_else(|| velocity.signum() * velocity.abs().max(least))
            });
        let moving = offset != target.offset();
        if moving {
            target.set_offset(offset);
            self.moved(offset, cx);
        }
        self.middle_scroll = Some(middle);
        if moving || elapsed <= 0. || middle.crossing.is_some() {
            self.schedule_middle_scroll(window, cx);
        }
    }

    pub fn on_scroll(
        mut self,
        guard: impl Fn(Pixels, &mut App) -> Option<Pixels> + 'static,
    ) -> Self {
        self.scroll_guard = Some(Rc::new(guard));
        self
    }

    pub fn set_max_offset(&mut self, maximum: Option<Pixels>, cx: &mut Context<Self>) -> bool {
        let maximum = maximum.map(|maximum| maximum.max(Pixels::ZERO));
        if self.maximum == maximum {
            return false;
        }
        self.maximum = maximum;
        cx.notify();
        true
    }

    fn target(&self) -> Target {
        self.list.as_ref().map_or_else(
            || Target::Area(self.scroll.clone()),
            |list| Target::List(list.clone()),
        )
    }

    pub(crate) fn set_hover_guard(
        &mut self,
        guard: impl Fn(bool, AnyWindowHandle, &mut App) + 'static,
    ) {
        self.hover_guard = Some(Rc::new(guard));
    }

    /// Shows the bar and lets it fade out once it has rested for `LINGER`. A bar under the
    /// pointer stays, and the pointer leaving it starts the rest over.
    fn wake(&mut self, cx: &mut Context<Self>) {
        self.rouse(cx);
        cx.notify();
    }

    /// Shows the bar and resets the fade deadline on the shared timer. Returns whether the bar
    /// was hidden or fading, so the caller can request a redraw.
    fn rouse(&mut self, cx: &mut Context<Self>) -> bool {
        self.woken = Instant::now();
        if self.linger.is_none() {
            self.linger = Some(cx.spawn(async move |this, cx| {
                let mut wait = LINGER;
                loop {
                    cx.background_executor().timer(wait).await;
                    let left = this.update(cx, |this, cx| {
                        let left = LINGER.saturating_sub(this.woken.elapsed());
                        if left.is_zero() {
                            this.linger = None;
                            if !this.hovered() {
                                this.awake = false;
                                cx.notify();
                            }
                        }
                        left
                    });
                    match left {
                        Ok(left) if !left.is_zero() => wait = left,
                        _ => return,
                    }
                }
            }));
        }
        !std::mem::replace(&mut self.awake, true)
    }

    /// Answers the pointer coming onto the bar or leaving it. It holds a bar that shows, even one
    /// already fading out, and leaving starts its rest over, but it never brings up a hidden one.
    fn pointed(&mut self, cx: &mut Context<Self>) {
        if self.showing() {
            self.wake(cx);
        }
    }

    /// Whether the bar can be seen, counting one that is still fading out.
    fn showing(&self) -> bool {
        self.always_visible || self.awake || self.fade.position() > 0.
    }

    fn moved(&mut self, offset: Pixels, cx: &mut Context<Self>) {
        self.snapping = false;
        if let Some(list) = &self.list {
            self.glide.jump(list, list.scroll_px_offset_for_scrollbar());
            self.following = false;
        } else if self.glide.stop(&self.scroll) {
            self.following = false;
        }
        self.nudges = self.nudges.wrapping_add(1);
        if let Some(maximum) = self
            .scroll_guard
            .as_ref()
            .and_then(|guard| guard(offset, cx))
        {
            self.maximum = Some(maximum.max(Pixels::ZERO));
        }
        self.wake(cx);
    }
}

/// Where a scroll landing at `offset` has to glide on to so it rests outside `band`, if
/// anywhere: the band's lower end when `down`, else its upper end, each on the whole device pixel
/// just past it so whatever follows the band stands fully at that end.
fn snapped_past(offset: Pixels, band: Range<Pixels>, down: bool, scale: f32) -> Option<Pixels> {
    if !within(offset, &band) {
        return None;
    }
    let goal = match down {
        true => (band.end.as_f32() * scale).ceil(),
        false => (band.start.as_f32() * scale).floor(),
    };
    Some(px(goal / scale).max(Pixels::ZERO))
}

/// Whether a region at `offset` stands inside `band` rather than at or past one of its ends.
fn within(offset: Pixels, band: &Range<Pixels>) -> bool {
    offset > band.start + SNAP_SLACK && offset < band.end - SNAP_SLACK
}

impl MiddleScroll {
    /// Makes `scrollbar` the only active middle-button auto-scroll target.
    pub fn activate(scrollbar: &gpui::Entity<Scrollbar>, cx: &mut App) {
        let previous = cx.default_global::<MiddleScroll>().active.take();
        if let Some(previous) = previous.filter(|previous| previous != scrollbar) {
            previous
                .update(cx, |scrollbar, cx| scrollbar.middle_scroll_cancel(cx))
                .ok();
        }
        cx.default_global::<MiddleScroll>().active = Some(scrollbar.downgrade());
        if !cx.default_global::<MiddleScroll>().watching_close {
            cx.default_global::<MiddleScroll>().watching_close = true;
            cx.on_window_closed(|cx, _| {
                cx.default_global::<MiddleScroll>().active = None;
            })
            .detach();
        }
    }

    /// Whether a middle-button auto-scroll is in action anywhere now.
    pub fn is_active(cx: &mut App) -> bool {
        cx.default_global::<MiddleScroll>().active.is_some()
    }

    /// Stops the active middle-button auto-scroll, if any.
    pub fn cancel(cx: &mut App) -> bool {
        let Some(active) = cx.default_global::<MiddleScroll>().active.take() else {
            return false;
        };
        active
            .update(cx, |scrollbar, cx| scrollbar.middle_scroll_cancel(cx))
            .ok();
        true
    }

    /// Hands a middle-button release at `position` to the active auto-scroll, if any.
    /// Returns whether the release ended it, which only a held-and-dragged press does.
    pub fn release(position: Point<Pixels>, cx: &mut App) -> bool {
        let Some(active) = cx.default_global::<MiddleScroll>().active.clone() else {
            return false;
        };
        let ended = active
            .update(cx, |scrollbar, cx| {
                scrollbar.middle_scroll_release(position, cx)
            })
            .unwrap_or(true);
        if ended {
            cx.default_global::<MiddleScroll>().active = None;
        }
        ended
    }

    /// Updates the active middle-button auto-scroll target from a window-level mouse move.
    pub fn follow(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let Some(active) = cx.default_global::<MiddleScroll>().active.clone() else {
            return;
        };
        active
            .update(cx, |scrollbar, cx| {
                scrollbar.middle_scroll_move(position, window, cx);
            })
            .ok();
    }
}

impl Render for Scrollbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.revive(window);
        self.keep_out_of_band(window);
        let target = self.target();
        let viewport = target.viewport();
        let hidden = self.maximum.unwrap_or_else(|| target.hidden());
        let offset = target.offset().min(hidden);

        // This frame already draws the bar where the region scrolled to, so it only has to be
        // drawn again when it was hidden and starts to fade in.
        if offset != self.seen {
            self.seen = offset;
            if !self.following && self.rouse(cx) {
                cx.notify();
            }
        }
        // A followed glide lets go only once it has landed and its landing has been seen above,
        // so neither the creep toward the goal nor the final step reads as the reader scrolling.
        if self.following && !self.glide.gliding() {
            self.following = false;
        }

        if viewport <= Pixels::ZERO || hidden <= Pixels::ZERO {
            return div().into_any_element();
        }

        let theme = *cx.theme();
        let content = viewport + hidden;
        let progress = (offset / hidden).clamp(0., 1.);
        let track = (viewport - self.track_inset * 2. - self.track_top - self.track_bottom)
            .max(Pixels::ZERO);
        let thumb = (track * (viewport / content)).max(MIN_THUMB).min(track);
        let travel = track - thumb;
        let shown = match self.always_visible {
            true => 1.,
            false => {
                let target = f32::from(u8::from(self.awake));
                let config = spring(paced(FADE).as_secs_f32(), 0.);
                self.fade.follow(target, config, FADE_REST, window, cx)
            }
        };
        let resting = RESTING * shown;

        // The tick sits where the thumb's middle would be with the row centred, so scrolling to
        // the row brings the thumb onto it even when the thumb is held at its minimum length.
        // It goes away while the row is on screen clear of whatever covers the region's edges,
        // and a short region never shows it.
        let current = self
            .marker
            .filter(|_| content >= viewport * TICK_SCREENS)
            .filter(|marker| {
                marker.center < offset + marker.covered_top
                    || marker.center > offset + viewport - marker.covered_bottom
            })
            .map(|marker| {
                let centred = ((marker.center - viewport / 2.) / hidden).clamp(0., 1.);
                let top = (travel * centred + thumb / 2. - TICK_HIT / 2.)
                    .clamp(Pixels::ZERO, (track - TICK_HIT).max(Pixels::ZERO));
                (marker.center, top)
            });
        let jump = target.clone();
        let drag = target.clone();
        let started = target.clone();
        let owner = cx.entity_id();
        let bar = cx.weak_entity();
        let tick_bar = bar.clone();
        let hover_guard = self.hover_guard.clone();
        let anchor = self.middle_scroll.map(|middle| middle.origin);
        let marker = theme.metrics.control;
        let mark = anchor.map(|anchor| {
            deferred(
                anchored()
                    .position(anchor)
                    .offset(point(-marker / 2., -marker / 2.))
                    .child(
                        div()
                            .size(marker)
                            .child(img(icons::path(MIDDLE_SCROLL_MARKER)).size_full()),
                    ),
            )
        });

        if self.passive {
            return div()
                .absolute()
                .top(self.track_inset + self.track_top)
                .right(self.edge_inset)
                .w(BAR)
                .h(track)
                .child(
                    div()
                        .absolute()
                        .top(travel * progress)
                        .w(BAR)
                        .h(thumb)
                        .rounded_full()
                        .bg(theme.muted_foreground.opacity(resting)),
                )
                .children(mark)
                .into_any_element();
        }

        div()
            // The entity id keeps every bar distinct, since ids alone would
            // collide the moment two bars share a parent.
            .id(("scrollbar", cx.entity_id()))
            .role(gpui::accesskit::Role::ScrollBar)
            .aria_orientation(gpui::accesskit::Orientation::Vertical)
            .aria_numeric_value(f64::from(progress))
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(1.)
            .occlude()
            .absolute()
            .top(self.track_inset + self.track_top)
            .right(-REACH)
            .w(BAR + REACH)
            .h(track)
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                this.hovered = *hovered;
                this.pointed(cx);
                if let Some(guard) = hover_guard.as_ref() {
                    guard(*hovered, window.window_handle(), cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let local = event.position.y
                        - jump.top()
                        - this.track_inset
                        - this.track_top
                        - thumb / 2.;
                    let fraction = (local / travel).clamp(0., 1.);
                    let offset = hidden * fraction;
                    this.stirred();
                    if this.snap_through(offset, offset > this.offset(), window) {
                        return;
                    }
                    jump.set_offset(offset);
                    this.moved(offset, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .id(("scrollbar-thumb", cx.entity_id()))
                    .absolute()
                    .top(travel * progress)
                    .right(self.edge_inset + REACH)
                    .w(BAR)
                    .h(thumb)
                    .rounded_full()
                    .bg(theme.muted_foreground.opacity(resting))
                    .when(shown > 0., |thumb| thumb.cursor_pointer())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.stirred();
                            started.drag_started();
                            this.wake(cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener({
                            let released = target.clone();
                            move |_, _, _, _| released.drag_ended()
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(move |_, _, _, _| target.drag_ended()),
                    )
                    .on_drag(
                        Grab {
                            owner,
                            start: Slot::new(Pixels::ZERO),
                            offset: Slot::new(offset),
                            last: Slot::new(offset),
                        },
                        |grab, _, window, cx| {
                            grab.start.set(window.mouse_position().y);
                            cx.new(|_| grab.clone())
                        },
                    )
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<Grab>, window, cx| {
                            let (start, base) = {
                                let grab = event.drag(cx);
                                if grab.owner != owner {
                                    return;
                                }
                                (grab.start.get(), grab.offset.get())
                            };
                            let moved = event.event.position.y - start;
                            let scrolled = base + moved * (hidden / travel);
                            let clamped = scrolled.clamp(Pixels::ZERO, hidden);
                            let was = event.drag(cx).last.replace(clamped);
                            if clamped == was || this.snap_through(clamped, clamped > was, window) {
                                return;
                            }
                            drag.set_offset(clamped);
                            this.moved(clamped, cx);
                        },
                    ))
                    .glowed(theme.muted_foreground.opacity(ACTIVE * shown))
                    .on_hover(move |hovered, _, cx| {
                        bar.update(cx, |this, cx| {
                            this.on_thumb = *hovered;
                            this.pointed(cx);
                        })
                        .ok();
                    }),
            )
            .when_some(current, |this, (position, top)| {
                let jump_to_marker =
                    move |bar: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        bar.stirred();
                        bar.aim(
                            -(position - viewport / 2.).clamp(Pixels::ZERO, hidden),
                            window,
                        );
                        cx.notify();
                    };
                this.child(
                    div()
                        .id("scrollbar-current-row")
                        .absolute()
                        .top(top)
                        .right(REACH)
                        .w(TICK_HIT_WIDTH)
                        .h(TICK_HIT)
                        .flex()
                        .items_center()
                        .justify_end()
                        .pr((self.edge_inset - TICK_OVERHANG).max(Pixels::ZERO))
                        .group(TICK_GROUP)
                        .child(
                            div()
                                .w(BAR + TICK_OVERHANG * 2.)
                                .h(TICK)
                                .rounded(TICK / 2.)
                                .bg(theme.primary)
                                .group_hover(TICK_GROUP, move |style| {
                                    style.bg(theme.primary_hover)
                                }),
                        )
                        .cursor_pointer()
                        .role(gpui::accesskit::Role::Button)
                        .aria_label(i18n::lookup("queue-now-playing", None))
                        .tip("queue-now-playing", Perch::Below)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                                jump_to_marker(this, window, cx);
                            }),
                        )
                        .on_a11y_action(gpui::accesskit::Action::Click, {
                            let bar = tick_bar.clone();
                            move |_, window, cx| {
                                bar.update(cx, |this, cx| jump_to_marker(this, window, cx))
                                    .ok();
                            }
                        }),
                )
            })
            .children(mark)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_landing_inside_the_band_glides_on_the_way_it_was_going() {
        let band = px(100.)..px(160.);
        assert_eq!(
            snapped_past(px(110.), band.clone(), true, 1.),
            Some(px(160.))
        );
        assert_eq!(snapped_past(px(150.), band, false, 1.), Some(px(100.)));
        // The ends land on whole device pixels past the band, at a scale of 1.25 here.
        assert_eq!(
            snapped_past(px(130.), px(100.3)..px(160.3), true, 1.25),
            Some(px(160.8))
        );
        assert_eq!(
            snapped_past(px(130.), px(100.3)..px(160.3), false, 1.25),
            Some(px(100.))
        );
    }

    #[test]
    fn a_landing_at_or_outside_the_band_stays() {
        let band = px(100.)..px(160.);
        assert_eq!(snapped_past(px(40.), band.clone(), true, 1.), None);
        assert_eq!(snapped_past(px(100.2), band.clone(), true, 1.), None);
        assert_eq!(snapped_past(px(159.8), band.clone(), false, 1.), None);
        assert_eq!(snapped_past(px(400.), band, false, 1.), None);
    }
}
