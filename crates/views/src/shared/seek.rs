//! The maths of a seek bar: how far through a track playback is and how its clocks read.

use std::time::Duration;

use gpui::SharedString;
use i18n::t;
use ui::clock;

/// How far a fraction has to move before a redraw shows it.
const STEP: f32 = 0.004;
/// The width of a seek bar clock in ems, for a track under and over an hour.
const CLOCK_SHORT: f32 = 3.4;
const CLOCK_LONG: f32 = 5.4;
/// The extra room, in ems, the right clock takes while it leads with a minus sign.
const CLOCK_SIGN: f32 = 0.6;

/// How far through `total` `elapsed` is, from 0 to 1.
pub(crate) fn fraction(elapsed: Duration, total: Duration) -> f32 {
    match total.is_zero() {
        true => 0.,
        false => (elapsed.as_secs_f32() / total.as_secs_f32()).clamp(0., 1.),
    }
}

/// The width of one seek bar clock in ems. It fits a clock for a track of `total`, and adds the
/// minus sign when `time_left` makes the right clock count down.
pub(crate) fn clock_ems(total: Duration, time_left: bool) -> f32 {
    let base = match total.as_secs() >= 3600 {
        true => CLOCK_LONG,
        false => CLOCK_SHORT,
    };
    match time_left {
        true => base + CLOCK_SIGN,
        false => base,
    }
}

/// The clock on the right of a seek bar. The player bar and the fullscreen player both use it,
/// so they count down the same way. With `time_left` it reads the time still to play with a
/// minus sign, and `spoken` holds what a screen reader says for it. Otherwise it reads the
/// track's length and has no spoken form.
#[derive(Default)]
pub(crate) struct EndClock {
    pub(crate) text: SharedString,
    pub(crate) spoken: Option<SharedString>,
}

/// The progress and clocks a seek bar shows, with radio time left blank.
#[derive(Default)]
pub(crate) struct SeekTime {
    pub(crate) progress: f32,
    pub(crate) elapsed: SharedString,
    pub(crate) end: EndClock,
}

impl SeekTime {
    /// Formats playback time for render, using a pending drag in place of playback progress.
    pub(crate) fn of(
        elapsed: Duration,
        total: Duration,
        pending: Option<f32>,
        live: bool,
        time_left: bool,
    ) -> Self {
        match live {
            true => Self::default(),
            false => Self {
                progress: pending.unwrap_or_else(|| fraction(elapsed, total)),
                elapsed: clock(elapsed),
                end: EndClock::of(elapsed, total, time_left),
            },
        }
    }
}

impl EndClock {
    /// The right-hand clock for a track at `elapsed` of `total`. Call it in `render`, since it
    /// resolves Fluent strings.
    pub(crate) fn of(elapsed: Duration, total: Duration, time_left: bool) -> Self {
        match time_left {
            true => {
                let left = clock(total.saturating_sub(elapsed));
                Self {
                    text: t!("player-time-left", time = &left),
                    spoken: Some(t!("player-time-left-spoken", time = &left)),
                }
            }
            false => Self {
                text: clock(total),
                spoken: None,
            },
        }
    }
}

/// Whether a fraction moved from `before` to `after` by enough to show, or came or went.
pub(crate) fn moved(before: Option<f32>, after: Option<f32>) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => (before - after).abs() > STEP,
        (before, after) => before.is_some() != after.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_width_adds_the_sign_only_when_counting_down() {
        let short = Duration::from_secs(225);
        let long = Duration::from_secs(3600);

        assert!((clock_ems(short, false) - CLOCK_SHORT).abs() < 1e-6);
        assert!((clock_ems(short, true) - (CLOCK_SHORT + CLOCK_SIGN)).abs() < 1e-6);
        assert!((clock_ems(long, false) - CLOCK_LONG).abs() < 1e-6);
        assert!((clock_ems(long, true) - (CLOCK_LONG + CLOCK_SIGN)).abs() < 1e-6);
    }

    #[test]
    fn right_clock_counts_down_the_time_still_to_play() {
        let left = clock(Duration::from_secs(160));
        let end = EndClock::of(Duration::from_secs(65), Duration::from_secs(225), true);

        assert_eq!(end.text, t!("player-time-left", time = &left));
        assert_eq!(
            end.spoken,
            Some(t!("player-time-left-spoken", time = &left))
        );
    }

    #[test]
    fn right_clock_shows_the_length_when_not_counting_down() {
        let end = EndClock::of(Duration::from_secs(65), Duration::from_secs(225), false);

        assert_eq!(end.text, clock(Duration::from_secs(225)));
        assert_eq!(end.spoken, None);
    }
}
