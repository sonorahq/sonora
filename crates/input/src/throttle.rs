//! Shortcuts that open or close a screen, panel or window state act at most once per
//! [`QUIET`], so a double tap or a held key does not open and close it again halfway through its
//! animation.

use std::any::TypeId;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Action, App, Global, Window};

use crate::{
    ToggleFullscreen, ToggleLyrics, TogglePowerbar, ToggleQueue, ToggleSidebar,
    ToggleWindowFullscreen,
};

/// How long after a toggle acts every further press of the same toggle is ignored.
const QUIET: Duration = Duration::from_millis(300);

/// When each toggle last acted.
#[derive(Default)]
struct Presses(HashMap<TypeId, Instant>);

impl Global for Presses {}

impl Presses {
    /// Answers whether a press of `action` at `now` goes through. Only a press that goes through
    /// starts the quiet time, so a held key acts once every [`QUIET`] rather than once.
    fn press(&mut self, action: TypeId, now: Instant) -> bool {
        let passes = self
            .0
            .get(&action)
            .is_none_or(|last| now.saturating_duration_since(*last) >= QUIET);
        if passes {
            self.0.insert(action, now);
        }
        passes
    }
}

/// Throttles the toggle shortcuts for everything under an element, which is the window's root.
pub trait Throttle: InteractiveElement + Sized {
    /// Drops a press of fullscreen, lyrics, queue, sidebar, powerbar or window fullscreen that comes
    /// within
    /// [`QUIET`] of the last one that acted, from a key or from a button. It listens in
    /// the capture phase, so it sees each press before any view that handles it.
    fn throttle_toggles(self) -> Self {
        self.capture_action(gate::<ToggleFullscreen>)
            .capture_action(gate::<ToggleLyrics>)
            .capture_action(gate::<ToggleQueue>)
            .capture_action(gate::<ToggleSidebar>)
            .capture_action(gate::<TogglePowerbar>)
            .capture_action(gate::<ToggleWindowFullscreen>)
    }
}

impl<E: InteractiveElement> Throttle for E {}

/// Stops a press of `A` that comes too soon after the last one.
fn gate<A: Action>(_: &A, _: &mut Window, cx: &mut App) {
    if !cx
        .default_global::<Presses>()
        .press(TypeId::of::<A>(), Instant::now())
    {
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_key_acts_once_per_quiet_time() {
        let mut presses = Presses::default();
        let toggle = TypeId::of::<ToggleFullscreen>();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);

        // A held key repeats every 33 ms or so, and the presses it drops never push the next
        // one back.
        let acted: Vec<u64> = (0..20)
            .map(|n| n * 33)
            .filter(|&ms| presses.press(toggle, at(ms)))
            .collect();
        assert_eq!(acted, [0, 330]);
        // Another toggle keeps its own clock.
        assert!(presses.press(TypeId::of::<ToggleLyrics>(), at(33)));
    }
}
