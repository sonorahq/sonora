//! Touchpad and touchscreen pointer input on Windows, kept out of the compatibility mouse.
//!
//! A precision touchpad's two-finger scroll and a touchscreen swipe reach Windows as pointer
//! contacts. GPUI turns a touchpad contact that Direct Manipulation claims into scroll events,
//! but it never handles the `WM_POINTER*` messages themselves, so a contact it does not claim
//! falls through to `DefWindowProc` and comes back as compatibility mouse input: the scroll
//! gesture presses the left button and drags or selects whatever is under it. This module
//! subclasses the window ahead of GPUI, registers for touch pointer input so the compatibility
//! mouse stops at the source, and swallows the pointer messages of touch and touchpad contacts.
//! The Direct Manipulation hit test still reaches GPUI untouched, so touchpad scrolls keep
//! arriving as scroll events. A touchscreen swipe, which Direct Manipulation does not claim,
//! is classified here instead: a tap clicks, a two-finger tap or a press held in place brings
//! up the context menu, and travel past a small slop turns into wheel messages to the same
//! window, which GPUI scrolls like any wheel. A slide that starts off the client area — the
//! title bar, a caption button, a resize border — is forwarded as a mouse drag instead, so
//! the frame still moves and resizes under a finger.

use std::collections::HashMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::UI::Accessibility::RegisterPointerInputTarget;
use windows::Win32::UI::Input::Pointer::{
    GetPointerInfo, GetPointerType, POINTER_FLAG_CANCELED, POINTER_INFO,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    HTCAPTION, HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTNOWHERE, POINTER_INPUT_TYPE,
    PT_TOUCH, PT_TOUCHPAD, PostMessageW, SendMessageW, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDOWN,
    WM_NCLBUTTONUP, WM_NCRBUTTONDOWN, WM_NCRBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

/// Our slot in the window's subclass chain. Any value unique to this crate does.
const SUBCLASS: usize = 0x736f_7074;
/// Pointer messages. The `windows` crate carries the wheel messages below but not these.
const WM_POINTERUPDATE: u32 = 0x0245;
const WM_POINTERDOWN: u32 = 0x0246;
const WM_POINTERUP: u32 = 0x0247;
const WM_POINTERENTER: u32 = 0x0249;
const WM_POINTERLEAVE: u32 = 0x024a;
const WM_POINTERCAPTURECHANGED: u32 = 0x024c;
/// Screen pixels of finger travel that make one wheel notch. A notch scrolls a few lines, and
/// a finger slide travels far, so this stays well above a notch's lines to keep a slide calm.
const TRAVEL_PER_NOTCH: f32 = 144.;
/// How soon after a tap a second tap counts as its double, and how far apart the two may land:
/// a finger taps less precisely than the few pixels the system's double-click tolerance
/// allows, so a double tap's click is posted twice at the second tap's point for GPUI to
/// count it as a double click there.
const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(500);
const DOUBLE_TAP_RANGE: f32 = 40.;
/// Wheel delta units per notch, as `WM_MOUSEWHEEL` carries them.
const WHEEL_DELTA: f32 = 120.;
/// Screen pixels a touch contact may wander before its gesture counts as a slide rather than a
/// tap. Travel inside it is held back from the wheel, so a tap never scrolls — a finger's taps
/// wander this far landing and lifting, and a slide loses nothing by it: the held-back travel
/// is spent as wheel the moment the slop is crossed.
const SLOP: f32 = 28.;
/// How long a touch contact held in place takes before it counts as a press for the context
/// menu, as long-press menus everywhere do.
const LONG_PRESS: Duration = Duration::from_millis(600);

/// The pointer contacts in flight over the window as far as swallowing them is concerned: which
/// kind each contact is (`true` for touch, `false` for a Direct Manipulation touchpad contact),
/// and the gesture the first touch contact to land is driving — where it started, when, how
/// many contacts have joined it, and what is left of its travel towards the next wheel notch.
#[derive(Default)]
struct Contacts {
    kinds: HashMap<u32, bool>,
    touch: HashMap<u32, Instant>,
    driver: Option<u32>,
    start: (i32, i32),
    last: (i32, i32),
    since: Option<Instant>,
    carry: (f32, f32),
    contacts: usize,
    scrolled: bool,
    right_fired: bool,
    last_tap: Option<(Instant, (i32, i32))>,
    parked: bool,
    /// Where every touch contact in flight last stood, so a remaining contact can take over
    /// the gesture when the driving one lifts.
    lasts: HashMap<u32, (i32, i32)>,
    /// Whether the system canceled part of this gesture, which no click may be judged from.
    cancelled: bool,
    /// The non-client hit under the driving contact when it landed, or a client hit for a
    /// slide: a slide off the client area drags as mouse input instead of scrolling.
    hit: i32,
    /// Whether the driving contact's slide is being forwarded as a mouse drag.
    forwarding: bool,
    /// The axis the slide locked to once it crossed the slop, `true` for horizontal. A slide
    /// travels one way; the other axis is finger jitter, and wheeling it too would scroll
    /// the page up and down under a sideways slide — a tremble instead of a scroll.
    horizontal: Option<bool>,
}

/// Registers the window for touch pointer input and puts the pointer subclass ahead of GPUI.
/// Registration is what stops Windows from minting compatibility mouse input for touch
/// contacts; touchpad contacts Direct Manipulation already registered keep flowing to it.
pub fn install(handle: *mut c_void) {
    let hwnd = HWND(handle);
    let data = Box::into_raw(Box::<Contacts>::default());
    unsafe {
        let _ = RegisterPointerInputTarget(hwnd, PT_TOUCH);
        if !SetWindowSubclass(hwnd, Some(subclass), SUBCLASS, data as usize).as_bool() {
            drop(Box::from_raw(data));
            log::warn!("pointer: cannot keep touchpad scrolls out of the mouse");
        }
    }
}

/// Swallows the pointer messages of touch and touchpad contacts so they never become a click
/// drag, and hands `DefSubclassProc` everything else, the Direct Manipulation hit test among
/// it. Runs ahead of GPUI's window procedure and never takes over its place.
unsafe extern "system" fn subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass: usize,
    data: usize,
) -> LRESULT {
    unsafe {
        let contacts = &mut *(data as *mut Contacts);
        match message {
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(subclass), SUBCLASS);
                let result = DefSubclassProc(hwnd, message, wparam, lparam);
                drop(Box::from_raw(data as *mut Contacts));
                return result;
            }
            WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {
                let id = pointer_id(wparam);
                let Some(touch) = contacts.kind(id) else {
                    return DefSubclassProc(hwnd, message, wparam, lparam);
                };
                match message {
                    WM_POINTERDOWN => contacts.press(hwnd, id, touch, point(lparam)),
                    WM_POINTERUPDATE if touch => contacts.swipe(hwnd, id, point(lparam)),
                    WM_POINTERUP => {
                        if touch && canceled(id) {
                            contacts.cancel(hwnd, id);
                        } else {
                            // The release carries the contact's final position, which may
                            // have crossed the slop since its last update: judge it first.
                            if touch && contacts.driver == Some(id) {
                                contacts.swipe(hwnd, id, point(lparam));
                            }
                            contacts.lift(hwnd, id, point(lparam));
                        }
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            // A contact Direct Manipulation has captured sends no more updates worth following,
            // and following its capture change tells us nothing either.
            WM_POINTERENTER | WM_POINTERLEAVE | WM_POINTERCAPTURECHANGED
                if contacts.kind(pointer_id(wparam)).is_some() =>
            {
                if message == WM_POINTERCAPTURECHANGED {
                    contacts.cancel(hwnd, pointer_id(wparam));
                }
                return LRESULT(0);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

impl Contacts {
    /// Whether pointer `id` is contact we swallow, `true` for touch and `false` for a touchpad,
    /// registering its kind on first sight. `None` for a mouse or pen, which keeps its messages.
    fn kind(&mut self, id: u32) -> Option<bool> {
        if let Some(touch) = self.kinds.get(&id) {
            return Some(*touch);
        }
        let mut kind = POINTER_INPUT_TYPE::default();
        if unsafe { GetPointerType(id, &mut kind) }.is_err() {
            return None;
        }
        let touch = if kind == PT_TOUCH {
            true
        } else if kind == PT_TOUCHPAD {
            false
        } else {
            return None;
        };
        self.kinds.insert(id, touch);
        Some(touch)
    }

    /// Takes a contact down. The first touch contact to land drives the gesture: where it
    /// started and when is what a tap, a held press and a slide are told apart by, and what
    /// stands under it is what a slide does there.
    fn press(&mut self, hwnd: HWND, id: u32, touch: bool, at: (i32, i32)) {
        if !touch {
            return;
        }
        self.touch.insert(id, Instant::now());
        self.lasts.insert(id, at);
        self.contacts = self.contacts.max(self.touch.len());
        if self.driver.is_none() && self.since.is_none() {
            self.driver = Some(id);
            self.start = at;
            self.last = at;
            self.since = Some(Instant::now());
            self.carry = (0., 0.);
            self.scrolled = false;
            self.right_fired = false;
            self.horizontal = None;
            self.hit = hit_at(hwnd, at);
        }
    }

    /// Lets a contact up at `at`. When the last touch contact lifts, the gesture it belonged
    /// to is judged: a tap clicks, a two-finger tap or a held press brings up the context
    /// menu, and a slide, which already scrolled or dragged as it went, does nothing. A
    /// driving contact that lifts mid-gesture hands the gesture to a remaining contact,
    /// rebased where that contact stands, so its travel is still followed.
    fn lift(&mut self, hwnd: HWND, id: u32, at: (i32, i32)) {
        let Some(touch) = self.kinds.remove(&id) else {
            return;
        };
        self.lasts.remove(&id);
        if !touch {
            return;
        }
        self.touch.remove(&id);
        if self.driver == Some(id) {
            self.driver = None;
            if self.forwarding {
                // Release where the finger actually is: a caption press completes only
                // if the finger is still on it, wherever it started.
                let hit = hit_at(hwnd, at);
                release_at(hwnd, hit, at);
                self.forwarding = false;
            } else if let Some(next) = self.touch.keys().next().copied() {
                let stood = self.lasts.get(&next).copied().unwrap_or(at);
                self.driver = Some(next);
                self.start = stood;
                self.last = stood;
                self.carry = (0., 0.);
                self.horizontal = None;
            }
        }
        if self.touch.is_empty() {
            self.finish(hwnd);
        }
    }

    /// Forgets a contact the system took away, judging nothing: a captured contact's gesture
    /// is over without a click or a scroll for it, and so is any gesture it belonged to, so
    /// the contacts it leaves behind drain without judging a click from its remains either.
    fn cancel(&mut self, hwnd: HWND, id: u32) {
        let touch = self.kinds.remove(&id).unwrap_or(false);
        self.lasts.remove(&id);
        self.touch.remove(&id);
        if touch {
            self.cancelled = true;
        }
        if self.driver == Some(id) {
            self.driver = None;
            if self.forwarding {
                // A canceled press must end without completing, on either path out of
                // GPUI: a release carrying a caption button's hit completes the native
                // press, and a release over the button fires its click handlers. So a
                // caption press is released off-window with nowhere: GPUI ends the held
                // press, and the pending click clears with nothing hovered to fire it.
                // A drag or resize has no completion to suppress and keeps its hit.
                match self.hit as u32 {
                    HTMINBUTTON | HTMAXBUTTON | HTCLOSE => {
                        // The off-window point is taken from the client corner, not
                        // fixed screen coordinates: on a monitor above-left of the
                        // primary, a fixed negative point can sit on another window (or
                        // this one's buttons after a move) and fire a click after all.
                        let mut outside = POINT { x: -100, y: -100 };
                        let _ = unsafe { ClientToScreen(hwnd, &mut outside) };
                        release_at(hwnd, HTNOWHERE as i32, (outside.x, outside.y))
                    }
                    _ => {
                        let hit = hit_at(hwnd, self.last);
                        release_at(hwnd, hit, self.last);
                    }
                }
                self.forwarding = false;
            }
        }
        if self.touch.is_empty() {
            self.reset();
        }
    }

    /// Judges the gesture the last touch contact just ended and puts the gesture state away.
    /// A tap that follows another within the double-tap window clicks once at the first tap's
    /// point, which GPUI counts as the pair's double click: a finger's taps land too widely
    /// apart for its own tolerance, and replaying a whole click would act twice instead.
    fn finish(&mut self, hwnd: HWND) {
        if self.scrolled {
            // The slide parked the hover off the window, and it stays there: restoring it
            // to the cursor now would light up whatever stands under it the moment the
            // scroll stops, while the pointer itself is still hidden. The next real mouse
            // move brings the hover back to the cursor on its own.
        } else if !self.right_fired && !self.cancelled {
            let held = self
                .since
                .is_some_and(|since| since.elapsed() >= LONG_PRESS);
            match (self.contacts, held) {
                (1, false) => {
                    let now = Instant::now();
                    let previous = self.last_tap.filter(|(then, at)| {
                        now.duration_since(*then) <= DOUBLE_TAP_WINDOW
                            && distance(*at, self.start) <= DOUBLE_TAP_RANGE
                    });
                    match previous {
                        Some((_, first)) => {
                            click(hwnd, true, first);
                            self.last_tap = None;
                        }
                        None => {
                            click(hwnd, true, self.start);
                            self.last_tap = Some((now, self.start));
                        }
                    }
                }
                _ => {
                    click(hwnd, false, self.start);
                    self.last_tap = None;
                }
            }
        }
        self.reset();
    }

    /// Parks GPUI's hover off the window for the slide, on alternating points just outside
    /// it: GPUI drops a move to the point it already believes the cursor is at, so each park
    /// steps to the other point or the wheel's hover at the finger would survive it.
    fn park(&mut self, hwnd: HWND) {
        self.parked = !self.parked;
        let at = match self.parked {
            true => (-100, -100),
            false => (-99, -100),
        };
        let _ = unsafe {
            SendMessageW(
                hwnd,
                WM_MOUSEMOVE,
                Some(WPARAM(0)),
                Some(LPARAM(packed(at) as isize)),
            )
        };
    }

    /// Puts the gesture state away for the next contact to land.
    fn reset(&mut self) {
        self.driver = None;
        self.since = None;
        self.carry = (0., 0.);
        self.contacts = 0;
        self.scrolled = false;
        self.right_fired = false;
        self.cancelled = false;
        self.forwarding = false;
        self.horizontal = None;
        self.hit = 0;
    }

    /// Follows the driving touch contact. Travel inside the slop is held back from the wheel
    /// so a tap never scrolls; past it the contact slides and the page scrolls with it. A
    /// contact held in place past the long-press time brings up the context menu there and
    /// then slides no further.
    fn swipe(&mut self, hwnd: HWND, id: u32, at: (i32, i32)) {
        self.lasts.insert(id, at);
        if self.forwarding && self.driver == Some(id) {
            move_to(hwnd, at);
            return;
        }
        if self.driver != Some(id) {
            return;
        }
        let travel = (at.0 - self.last.0, at.1 - self.last.1);
        self.last = at;
        self.carry.0 += travel.0 as f32;
        self.carry.1 += travel.1 as f32;
        if self.right_fired {
            self.carry = (0., 0.);
            return;
        }
        if self.horizontal.is_none() {
            let wandered = ((at.0 - self.start.0).pow(2) + (at.1 - self.start.1).pow(2)) as f32;
            if wandered.sqrt() >= SLOP {
                match self.hit as u32 {
                    // Over the client area a slide scrolls, on the axis it set out along.
                    // Off it — the title bar, a caption button, a resize border — the press
                    // belongs to the frame, so the slide is forwarded as the mouse drag it
                    // is instead of scrolling under it.
                    HTCLIENT | HTNOWHERE => {
                        self.scrolled = true;
                        self.horizontal =
                            Some((at.0 - self.start.0).abs() >= (at.1 - self.start.1).abs());
                    }
                    _ => {
                        self.forwarding = true;
                        // The drag is its own press and release: scrolled stops finish()
                        // from posting a second click at the start point afterwards.
                        self.scrolled = true;
                        press_at(hwnd, self.hit, self.start);
                        move_to(hwnd, at);
                        return;
                    }
                }
            } else if !self.scrolled
                && self
                    .since
                    .is_some_and(|since| since.elapsed() >= LONG_PRESS)
            {
                click(hwnd, false, at);
                self.right_fired = true;
                self.carry = (0., 0.);
                return;
            } else {
                return;
            }
        }
        let (mut units_x, mut units_y) = wheel_units(self.carry, (0., 0.));
        // Only the locked axis wheels; the other is finger jitter, held back and dropped
        // rather than spent as a tremble on the axis the slide is not travelling along.
        match self.horizontal {
            Some(true) => {
                units_y = 0;
                self.carry.1 = 0.;
            }
            Some(false) => {
                units_x = 0;
                self.carry.0 = 0.;
            }
            None => {}
        }
        self.carry.0 -= spent(units_x, true);
        self.carry.1 -= spent(units_y, false);
        if units_y != 0 {
            wheel(hwnd, WM_MOUSEWHEEL, units_y, at);
        }
        if units_x != 0 {
            wheel(hwnd, WM_MOUSEHWHEEL, units_x, at);
        }
        if units_x != 0 || units_y != 0 {
            // The wheel messages moved GPUI's hover to the sliding finger, which lights up
            // every field it passes over -- and putting it back over the cursor lights up
            // every field that scrolls under the cursor instead. Park it off the window for
            // the slide; the cursor gets it back when the finger lifts.
            self.park(hwnd);
        }
    }
}

/// The wheel units the travel since the last update makes, on each axis, horizontal units
/// already flipped for `WM_MOUSEHWHEEL`, whose sign runs opposite to a finger moving left.
/// `carry` is the travel kept back from earlier updates.
fn wheel_units(carry: (f32, f32), travel: (f32, f32)) -> (i32, i32) {
    let units =
        |kept: f32, now: f32| ((kept + now) * WHEEL_DELTA / TRAVEL_PER_NOTCH).round() as i32;
    (-units(carry.0, travel.0), units(carry.1, travel.1))
}

/// How much of `units` worth of finger travel the messages just sent spent, on one axis.
fn spent(units: i32, horizontal: bool) -> f32 {
    let units = match horizontal {
        true => -units,
        false => units,
    };
    units as f32 * TRAVEL_PER_NOTCH / WHEEL_DELTA
}

/// The non-client hit at a screen point, asked the way GPUI answers it: its window-control
/// hit test consults wherever its mouse last stood, not the point in the message, so stand
/// over the point with a mouse move first or the answer is for the cursor.
fn hit_at(hwnd: HWND, screen_at: (i32, i32)) -> i32 {
    let mut client = POINT {
        x: screen_at.0,
        y: screen_at.1,
    };
    let _ = unsafe { ScreenToClient(hwnd, &mut client) };
    let _ = unsafe {
        SendMessageW(
            hwnd,
            WM_MOUSEMOVE,
            Some(WPARAM(0)),
            Some(LPARAM(packed((client.x, client.y)) as isize)),
        )
    };
    unsafe {
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(LPARAM(packed(screen_at) as isize)),
        )
    }
    .0 as i32
}

/// Posts a click of the left (`left` true) or right button to the window at the screen point,
/// so GPUI sees the press a tap makes. Over a caption button the click is a non-client one,
/// as a real click there is, or the button never presses; elsewhere it is a client click in
/// client coordinates, as button messages carry them.
fn click(hwnd: HWND, left: bool, screen_at: (i32, i32)) {
    let hit = hit_at(hwnd, screen_at);
    let mut client = POINT {
        x: screen_at.0,
        y: screen_at.1,
    };
    let _ = unsafe { ScreenToClient(hwnd, &mut client) };
    if [HTCAPTION, HTMINBUTTON, HTMAXBUTTON, HTCLOSE].contains(&(hit as u32)) {
        let (down, up) = match left {
            true => (WM_NCLBUTTONDOWN, WM_NCLBUTTONUP),
            false => (WM_NCRBUTTONDOWN, WM_NCRBUTTONUP),
        };
        let wparam = WPARAM(hit as usize);
        let lparam = LPARAM(packed(screen_at) as isize);
        let _ = unsafe { PostMessageW(Some(hwnd), down, wparam, lparam) };
        let _ = unsafe { PostMessageW(Some(hwnd), up, wparam, lparam) };
        return;
    }
    let lparam = LPARAM(packed((client.x, client.y)) as isize);
    let (down, up) = match left {
        true => (WM_LBUTTONDOWN, WM_LBUTTONUP),
        false => (WM_RBUTTONDOWN, WM_RBUTTONUP),
    };
    let _ = unsafe { PostMessageW(Some(hwnd), down, WPARAM(0), lparam) };
    let _ = unsafe { PostMessageW(Some(hwnd), up, WPARAM(0), lparam) };
}

/// How far apart two screen points are, in pixels.
fn distance(a: (i32, i32), b: (i32, i32)) -> f32 {
    (((a.0 - b.0).pow(2) + (a.1 - b.1).pow(2)) as f32).sqrt()
}

/// Sends one wheel message carrying `units` to the window over the pointer's screen point.
/// Sent, not posted, so the hover park behind it in [`Contacts::swipe`] runs strictly after
/// it, before any paint can show the hover it moved.
fn wheel(hwnd: HWND, message: u32, units: i32, at: (i32, i32)) {
    let wparam = WPARAM(((units as u16 as u32) << 16) as usize);
    let _ = unsafe {
        SendMessageW(
            hwnd,
            message,
            Some(wparam),
            Some(LPARAM(packed(at) as isize)),
        )
    };
}

/// Whether Windows canceled pointer `id`, as opposed to lifting it: its release is no tap's
/// end and must not be judged as one.
fn canceled(id: u32) -> bool {
    let mut info = POINTER_INFO::default();
    unsafe { GetPointerInfo(id, &mut info) }.is_ok()
        && info.pointerFlags.0 & POINTER_FLAG_CANCELED.0 != 0
}

/// Posts the non-client press a forwarded slide starts with, at the hit test's point and code,
/// so the frame drags or presses exactly as it would for the mouse.
fn press_at(hwnd: HWND, hit: i32, screen_at: (i32, i32)) {
    let _ = unsafe {
        PostMessageW(
            Some(hwnd),
            WM_NCLBUTTONDOWN,
            WPARAM(hit as usize),
            LPARAM(packed(screen_at) as isize),
        )
    };
}

/// Posts the non-client release a forwarded slide ends with.
fn release_at(hwnd: HWND, hit: i32, screen_at: (i32, i32)) {
    let _ = unsafe {
        PostMessageW(
            Some(hwnd),
            WM_NCLBUTTONUP,
            WPARAM(hit as usize),
            LPARAM(packed(screen_at) as isize),
        )
    };
}

/// Posts a mouse move with the left button held to the point, in client coordinates as move
/// messages carry them, for a forwarded slide's travel.
fn move_to(hwnd: HWND, screen_at: (i32, i32)) {
    let mut at = POINT {
        x: screen_at.0,
        y: screen_at.1,
    };
    let _ = unsafe { ScreenToClient(hwnd, &mut at) };
    let _ = unsafe {
        PostMessageW(
            Some(hwnd),
            WM_MOUSEMOVE,
            WPARAM(MK_LBUTTON.0 as usize),
            LPARAM(packed((at.x, at.y)) as isize),
        )
    };
}

/// The pointer id a pointer message carries.
fn pointer_id(wparam: WPARAM) -> u32 {
    (wparam.0 & 0xffff) as u32
}

/// The screen point a pointer message carries, packed into its low words.
fn point(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xffff) as u16 as i16 as i32,
        ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32,
    )
}

/// A screen point packed the way a wheel message carries it.
fn packed(at: (i32, i32)) -> i32 {
    (((at.1 as u32 & 0xffff) << 16) | (at.0 as u32 & 0xffff)) as i32
}

#[cfg(test)]
mod tests {
    use super::{distance, packed, point, wheel_units};
    use windows::Win32::Foundation::LPARAM;

    #[test]
    fn finger_up_gives_wheel_down_units() {
        // A finger moving up and to the left scrolls down and right, as Direct Manipulation
        // reports a touchpad's travel, so the vertical units go negative and the horizontal
        // ones, which `WM_MOUSEHWHEEL` carries flipped, go positive.
        assert_eq!(wheel_units((0., 0.), (-144., -144.)), (120, -120));
        assert_eq!(wheel_units((0., 0.), (144., 144.)), (-120, 120));
    }

    #[test]
    fn a_fraction_of_a_notch_spends_nothing_yet() {
        assert_eq!(wheel_units((0., 0.), (12., -24.)), (-10, -20));
        assert_eq!(wheel_units((0., 0.), (0., -100.)), (0, -83));
    }

    #[test]
    fn tap_points_measure_the_gap_between_them() {
        assert_eq!(distance((0, 0), (3, 4)), 5.);
        assert_eq!(distance((10, 10), (10, 10)), 0.);
    }

    #[test]
    fn points_round_trip_through_their_packing() {
        for at in [(0, 0), (-5, 7), (1920, -1080)] {
            assert_eq!(point(LPARAM(packed(at) as isize)), at);
        }
    }
}
