//! Which line of a lyrics sheet has the lead, and the lines still growing into it or shrinking out
//! of it. A dragged seek bar passes the lead on faster than a line can take it up, so any number of
//! them move at once, each from wherever it stood.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{Window, ease_in_out};
use ui::Motion;

use super::verse::{elapsed, ramp};

/// The line in the lead and the lines on their way.
#[derive(Default)]
pub(super) struct Leads {
    active: Option<usize>,
    turns: HashMap<usize, Turn>,
}

/// How far a line has the lead, from 0 for one like any other to 1 for the one being sung.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Lead {
    /// How far its text has grown and lit.
    pub(super) share: f32,
    /// How far the voices behind it show, which come and go at a pace of their own.
    pub(super) lanes: f32,
    pub(super) moving: bool,
}

/// A line that took the lead or lost it at `at`, and how far it had it by then.
#[derive(Clone, Copy)]
struct Turn {
    share: f32,
    lanes: f32,
    at: Instant,
}

impl Leads {
    /// Puts `active` in the lead at once, with nothing on its way.
    pub(super) fn settle(&mut self, active: Option<usize>) {
        self.active = active;
        self.turns.clear();
    }

    /// Hands the lead on to `active`. The line that had it shrinks back from as far as it had come,
    /// and lines that have arrived are dropped.
    pub(super) fn follow(&mut self, active: Option<usize>) {
        self.turns
            .retain(|_, turn| turn.at.elapsed() < Motion::Base.span());
        if self.active == active {
            return;
        }
        let now = Instant::now();
        for line in [self.active, active].into_iter().flatten() {
            let Lead { share, lanes, .. } = self.at(line, now);
            let turn = Turn {
                share,
                lanes,
                at: now,
            };
            self.turns.insert(line, turn);
        }
        self.active = active;
    }

    /// How far `line` has the lead right now, asking for frames while that changes.
    pub(super) fn of(&self, line: usize, window: &mut Window) -> Lead {
        let Some(turn) = self.turns.get(&line) else {
            return self.rest(line);
        };
        let (share, lanes) = (
            ramp(turn.at, window),
            ease_in_out(elapsed(turn.at, Motion::Base.span(), window)),
        );
        self.along(line, turn, share, lanes)
    }

    /// [`Self::of`] at `now`, for a line about to turn.
    fn at(&self, line: usize, now: Instant) -> Lead {
        let Some(turn) = self.turns.get(&line) else {
            return self.rest(line);
        };
        let passed = now.saturating_duration_since(turn.at).as_secs_f32();
        let along = (passed / Motion::Base.span().as_secs_f32()).clamp(0., 1.);
        self.along(line, turn, ui::ease_out_expo(along), ease_in_out(along))
    }

    fn along(&self, line: usize, turn: &Turn, share: f32, lanes: f32) -> Lead {
        let goal = self.rest(line).share;
        Lead {
            share: turn.share + (goal - turn.share) * share,
            lanes: turn.lanes + (goal - turn.lanes) * lanes,
            moving: share < 1. || lanes < 1.,
        }
    }

    fn rest(&self, line: usize) -> Lead {
        let goal = f32::from(self.active == Some(line));
        Lead {
            share: goal,
            lanes: goal,
            moving: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_passed_over_shrinks_from_as_far_as_it_had_grown() {
        let mut leads = Leads::default();
        leads.settle(Some(0));
        leads.follow(Some(1));
        leads.follow(Some(2));

        let now = Instant::now();
        assert!(leads.at(0, now).share > 0.5, "the settled lead lets go");
        assert!(leads.at(1, now).share < 0.5, "it never got far");
        assert!(leads.at(2, now).share < 0.5);
        assert_eq!(leads.at(3, now).share, 0.);

        let later = now + Motion::Base.span();
        assert_eq!(leads.at(1, later).share, 0.);
        assert_eq!(leads.at(2, later).share, 1.);
    }
}
