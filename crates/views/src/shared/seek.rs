//! What every seek bar shares: how it looks, how far through a track playback is and how its
//! clocks read.

use std::hash::{DefaultHasher, Hash, Hasher as _};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, Entity, MouseUpEvent, Pixels, Point, SharedString, Window};
use i18n::t;
use state::{Playback, SeekBarStyle, Sonora};
use ui::{Scrubber, Swell, clock};

/// How far a fraction has to move before a redraw shows it.
const STEP: f32 = 0.004;
/// How far a song may stand from where it should have played to before that counts as a seek.
const LEAP: Duration = Duration::from_millis(1500);
/// The width of a seek bar clock in ems, for a track under and over an hour.
const CLOCK_SHORT: f32 = 3.4;
const CLOCK_LONG: f32 = 5.4;
/// The extra room, in ems, the right clock takes while it leads with a minus sign.
const CLOCK_SIGN: f32 = 0.6;

/// The look the listener chose for the seek line and the volume slider.
pub(crate) trait SeekLook {
    /// Draws the scrubber as the setting asks, as a bar that swells as large as `swell` or as the
    /// classic track with its thumb.
    fn look(self, swell: Swell, cx: &App) -> Self;

    /// Has the bar hold the place of the song `playback` shows, which every seek bar and the
    /// lyrics then stand at. Letting go seeks there, and a hold that is lost gives the song's own
    /// place back. `ended` hears of either, with where the pointer was.
    fn scrubs(
        self,
        playback: &Entity<Playback>,
        ended: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Self;
}

impl SeekLook for Scrubber {
    fn look(self, swell: Swell, cx: &App) -> Self {
        match seek_style(cx) {
            SeekBarStyle::Fluid => self.swells(swell),
            SeekBarStyle::Classic => self,
        }
    }

    fn scrubs(
        self,
        playback: &Entity<Playback>,
        ended: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Self {
        let ended = Rc::new(ended);
        self.holding(playback.read(cx).scrubbed(cx).is_some())
            .on_grab({
                let playback = playback.clone();
                move |_, cx| playback.update(cx, |playback, cx| playback.grab_scrub(cx))
            })
            .on_move({
                let playback = playback.clone();
                move |fraction, _, cx| {
                    playback.update(cx, |playback, cx| playback.scrub(*fraction, cx))
                }
            })
            .on_release({
                let (playback, ended) = (playback.clone(), ended.clone());
                move |event: &MouseUpEvent, window, cx| {
                    playback.update(cx, |playback, cx| playback.release_scrub(cx));
                    ended(event.position, window, cx);
                }
            })
            .on_lost({
                let playback = playback.clone();
                move |window, cx| {
                    playback.update(cx, |playback, cx| playback.cancel_scrub(cx));
                    ended(window.mouse_position(), window, cx);
                }
            })
    }
}

/// How far through the shown song its seek bar is held, `None` while nobody holds it.
pub(crate) fn scrubbed(playback: &Playback, cx: &App) -> Option<f32> {
    let scrub = playback.scrubbed(cx)?;
    Some(fraction(scrub.at, playback.shown_time(cx).1))
}

/// The style the settings hold for the seek line and the volume slider.
pub(crate) fn seek_style(cx: &App) -> SeekBarStyle {
    Sonora::global(cx).settings.read(cx).seek_bar_style()
}

/// Identifies the shown track and its length so a scrubber resets its fill animation when the
/// song changes instead of gliding across from the previous track's position.
pub(crate) fn track_subject(playback: &Playback, cx: &App) -> u64 {
    let mut hasher = DefaultHasher::new();
    let (_, total) = playback.shown_time(cx);
    total.hash(&mut hasher);
    if let Some(track) = playback.shown_track(cx) {
        track.id.hash(&mut hasher);
        track.name.hash(&mut hasher);
    }
    hasher.finish()
}

/// How far through `total` `elapsed` is, from 0 to 1.
pub(crate) fn fraction(elapsed: Duration, total: Duration) -> f32 {
    match total.is_zero() {
        true => 0.,
        false => (elapsed.as_secs_f32() / total.as_secs_f32()).clamp(0., 1.),
    }
}

/// Where a seek bar last drew its song, to tell a seek made elsewhere from the song playing on.
#[derive(Clone, Copy)]
pub(crate) struct Stand {
    subject: u64,
    at: Duration,
    playing: bool,
    drawn: Instant,
}

impl Stand {
    /// The song `subject` names, drawn now at `at`.
    pub(crate) fn new(subject: u64, at: Duration, playing: bool) -> Self {
        Self {
            subject,
            at,
            playing,
            drawn: Instant::now(),
        }
    }

    /// Whether the same song of length `total` got to `next` by a seek rather than by playing. A
    /// song that played out and started over did not seek.
    pub(crate) fn leapt(&self, next: &Self, total: Duration) -> bool {
        if self.subject != next.subject {
            return false;
        }
        let played = match self.playing {
            true => next.drawn.saturating_duration_since(self.drawn),
            false => Duration::ZERO,
        };
        let expected = (self.at + played).min(total);
        let over = self.playing && expected + LEAP >= total && next.at <= LEAP;
        !over && expected.abs_diff(next.at) > LEAP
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

/// The right seek clock, with a spoken countdown when showing time left.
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
    /// Formats playback time for render, with the bar and the clocks at `held`, the share of the
    /// song a held seek bar stands at, while there is one.
    pub(crate) fn of(
        elapsed: Duration,
        total: Duration,
        held: Option<f32>,
        live: bool,
        time_left: bool,
    ) -> Self {
        match live {
            true => Self::default(),
            false => {
                let shown = held.map_or(elapsed, |at| total.mul_f32(at.clamp(0., 1.)));
                Self {
                    progress: held.unwrap_or_else(|| fraction(elapsed, total)),
                    elapsed: clock(shown),
                    end: EndClock::of(shown, total, time_left),
                }
            }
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
    fn only_a_seek_leaps() {
        let secs = Duration::from_secs;
        let total = secs(200);
        let start = Instant::now();
        let stand = |subject, at, playing, after| Stand {
            subject,
            at: secs(at),
            playing,
            drawn: start + secs(after),
        };
        let playing = stand(1, 40, true, 0);

        assert!(!playing.leapt(&stand(1, 41, true, 1), total));
        assert!(!playing.leapt(&stand(1, 70, true, 30), total), "drawn late");
        assert!(playing.leapt(&stand(1, 120, true, 1), total));
        assert!(playing.leapt(&stand(1, 5, true, 1), total));
        assert!(
            !playing.leapt(&stand(2, 120, true, 1), total),
            "another song"
        );

        let paused = stand(1, 40, false, 0);
        assert!(!paused.leapt(&stand(1, 40, false, 30), total));
        assert!(paused.leapt(&stand(1, 90, false, 1), total));

        let ending = stand(1, 199, true, 0);
        assert!(!ending.leapt(&stand(1, 0, true, 1), total), "on repeat");
    }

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
