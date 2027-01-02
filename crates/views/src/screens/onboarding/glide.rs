//! Motion of a set length, for the changes of page and for the setup coming and going.

use std::time::{Duration, Instant};

use gpui::{App, Window};

/// The longest step taken in one frame, so a stalled frame resumes the motion instead of skipping it.
const STALL: Duration = Duration::from_millis(24);

/// A level between 0 and 1 that moves evenly over a set time. Whoever draws it applies the easing.
#[derive(Clone, Copy)]
pub(super) struct Glide {
    level: f32,
    /// When it last stepped, `None` while it rests.
    beat: Option<Instant>,
}

impl Glide {
    /// A glide that rests at `level`.
    pub(super) fn at(level: f32) -> Self {
        Self { level, beat: None }
    }

    /// Where it stands now.
    pub(super) fn level(&self) -> f32 {
        self.level
    }

    /// Steps towards `target`, which takes `length` from one end to the other at the listener's
    /// pace, and answers the level. It asks for the next frame while it moves and lands at once
    /// under reduced motion.
    pub(super) fn follow(
        &mut self,
        target: f32,
        length: Duration,
        window: &Window,
        cx: &App,
    ) -> f32 {
        if cx.reduce_motion() || self.level == target {
            *self = Self::at(target);
            return target;
        }
        let now = Instant::now();
        let spent = self
            .beat
            .map_or(Duration::ZERO, |beat| now.duration_since(beat).min(STALL));
        self.beat = Some(now);
        let step = spent.as_secs_f32() / ui::motion::paced(length).as_secs_f32();
        self.level = match self.level < target {
            true => (self.level + step).min(target),
            false => (self.level - step).max(target),
        };
        window.request_animation_frame();
        self.level
    }
}

/// How far `level` is on its way from `from` to `to`, between 0 and 1.
pub(super) fn part(level: f32, from: f32, to: f32) -> f32 {
    ((level - from) / (to - from)).clamp(0., 1.)
}
