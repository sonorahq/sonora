//! The rules of playback that hold whatever engine plays: the clock between two reports, the
//! volume's taper and mute, how far a key seeks and how long to wait out a throttled provider.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use futures::stream::{self, StreamExt as _};
use music::{MusicApi, Track};

/// How many dropped songs are read at once.
const SONG_READS: usize = 8;
const CLOCK_SETTLE: Duration = Duration::from_secs(1);
/// How far a position report may be from the clock and still be eased in. A report further off
/// means the clock was wrong rather than drifting, as when an engine started somewhere other
/// than where it said, so the clock jumps to it.
const CLOCK_JUMP: Duration = Duration::from_secs(2);
/// The wait before a track the provider turned down for now is asked for again. Each refusal in
/// a row doubles it, up to `THROTTLE_CAP`.
const THROTTLE_WAIT: Duration = Duration::from_secs(2);
const THROTTLE_CAP: Duration = Duration::from_secs(30);
/// How far one volume notch moves the level, as a share of full volume. The volume wheel and the
/// volume keys both take it, so the two agree.
pub const VOLUME_STEP: f32 = 0.05;
/// How far the seek keys move through the track.
const SEEK_STEP: Duration = Duration::from_secs(5);
const TAPER_DB: f32 = 50.;
/// A level this low counts as muted, matching the player's volume button.
pub const MUTE_THRESHOLD: f32 = 0.001;
/// The level a mute button restores when the volume was already zero.
const DEFAULT_UNMUTE_VOLUME: f32 = 0.7;

/// The position shown between the engine's reports. It runs on wall time from `reset` and is
/// nudged toward each report by `correct`, spread over a moment so the progress bar and the
/// lyrics glide instead of stepping. Parked, it holds `base`.
pub struct LiveClock {
    base: Duration,
    since: Option<Instant>,
    /// Seconds still to fold in from the last report, negative when the clock was ahead.
    correction: f64,
    /// Seconds over which the correction is folded in.
    settle: f64,
}

impl Default for LiveClock {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveClock {
    pub fn new() -> Self {
        Self {
            base: Duration::ZERO,
            since: None,
            correction: 0.,
            settle: CLOCK_SETTLE.as_secs_f64(),
        }
    }

    /// Puts the clock at `at`, running from now or parked there.
    pub fn reset(&mut self, at: Duration, running: bool) {
        self.base = at;
        self.since = running.then(Instant::now);
        self.correction = 0.;
        self.settle = CLOCK_SETTLE.as_secs_f64();
    }

    /// Folds a reported position in without a jump, unless it is more than `CLOCK_JUMP` off.
    pub fn correct(&mut self, toward: Duration) {
        self.correct_at(toward, Instant::now());
    }

    fn correct_at(&mut self, toward: Duration, now: Instant) {
        let shown = self.at(now);
        self.since = Some(now);
        let gap = signed_gap(toward, shown);
        // Eased in, a gap of a minute would hold the clock nearly still for that minute.
        if gap.abs() > CLOCK_JUMP.as_secs_f64() {
            self.base = toward;
            self.correction = 0.;
            self.settle = CLOCK_SETTLE.as_secs_f64();
            return;
        }
        self.base = shown;
        self.correction = gap;
        // A negative correction is spread over longer than the discrepancy itself, which keeps
        // the clock moving forward while it converges instead of ever snapping back.
        self.settle = CLOCK_SETTLE.as_secs_f64() + self.correction.abs();
    }

    /// The position to show now.
    pub fn now(&self) -> Duration {
        self.at(Instant::now())
    }

    /// The position to show at `now`.
    pub fn at(&self, now: Instant) -> Duration {
        let Some(since) = self.since else {
            return self.base;
        };
        let elapsed = now.saturating_duration_since(since).as_secs_f64();
        let blend = (elapsed / self.settle).clamp(0., 1.);
        shifted(self.base, elapsed + self.correction * blend)
    }
}

/// Seconds from `from` to `to`, negative when `to` is earlier.
pub fn signed_gap(to: Duration, from: Duration) -> f64 {
    match to >= from {
        true => (to - from).as_secs_f64(),
        false => -(from - to).as_secs_f64(),
    }
}

/// `base` moved by `seconds`, never below zero.
fn shifted(base: Duration, seconds: f64) -> Duration {
    match seconds >= 0. {
        true => base.saturating_add(Duration::from_secs_f64(seconds)),
        false => base.saturating_sub(Duration::from_secs_f64(-seconds)),
    }
}

/// The linear gain for a volume level, on a decibel taper that spans `TAPER_DB` and is silent
/// at zero.
pub fn gain(level: f32) -> f32 {
    match level.clamp(0., 1.) {
        level if level <= 0. => 0.,
        level => 10f32.powf(TAPER_DB * (level - 1.) / 20.),
    }
}

/// Remembers the level silenced by a temporary mute, without saving it as a volume preference.
#[derive(Default)]
pub struct MuteMemory {
    restore: Option<f32>,
    target: Option<String>,
}

impl MuteMemory {
    /// Returns a temporary volume change for a mute request, preserving the first level silenced.
    pub fn change(&mut self, muted: bool, level: f32, target: Option<String>) -> Option<f32> {
        if self.restore.is_some() && self.target != target {
            self.forget();
        }
        if muted {
            return match level > MUTE_THRESHOLD {
                true => {
                    self.restore = Some(level);
                    self.target = target;
                    Some(0.)
                }
                false => None,
            };
        }
        match level > MUTE_THRESHOLD {
            true => {
                self.forget();
                None
            }
            false => {
                let restore = self.restore.take().unwrap_or(DEFAULT_UNMUTE_VOLUME);
                self.target = None;
                Some(restore)
            }
        }
    }

    /// Forgets the saved level when a volume change comes from another control.
    pub fn volume_changed(&mut self) {
        self.forget();
    }

    /// Forgets a mute restore level when its device reports a non-silent volume.
    pub fn reported_volume(&mut self, device: &str, level: f32) {
        if self.restore.is_some()
            && self.target.as_deref() == Some(device)
            && level > MUTE_THRESHOLD
        {
            self.forget();
        }
    }

    pub fn forget(&mut self) {
        self.restore = None;
        self.target = None;
    }
}

/// A one-shot request to pause after wall-clock time or when the current track ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sleep {
    After(Duration),
    EndOfTrack,
}

/// How long to wait before the retry that follows the `throttles`th refusal in a row.
pub fn throttle_wait(throttles: u8) -> Duration {
    let doublings = u32::from(throttles.saturating_sub(1)).min(8);
    THROTTLE_WAIT
        .saturating_mul(1 << doublings)
        .min(THROTTLE_CAP)
}

/// The level `steps` notches of `VOLUME_STEP` from `level`, kept between silence and full volume.
pub fn volume_after(level: f32, steps: i8) -> f32 {
    (level + f32::from(steps) * VOLUME_STEP).clamp(0., 1.)
}

/// The position `SEEK_STEP` from `at` in the given direction, kept between the start of the track
/// and its end.
pub fn seek_target(at: Duration, total: Duration, forward: bool) -> Duration {
    match forward {
        true => at.saturating_add(SEEK_STEP).min(total),
        false => at.saturating_sub(SEEK_STEP),
    }
}

/// Reads songs, each through the client of its own shelf, a few at a time and in their order. A
/// song that cannot be read is left out, and the read fails only when none could be.
pub async fn read_songs(songs: Vec<(Arc<dyn MusicApi>, String)>) -> Result<Vec<Track>> {
    let reads: Vec<_> = songs
        .into_iter()
        .map(|(client, id)| async move { client.track(&id).await })
        .collect();
    let read: Vec<Result<Track>> = stream::iter(reads).buffered(SONG_READS).collect().await;
    let mut tracks = Vec::new();
    let mut failure = None;
    for song in read {
        match song {
            Ok(track) => tracks.push(track),
            Err(error) => {
                log::warn!("playback: cannot read a dropped song: {error:#}");
                failure = Some(error);
            }
        }
    }
    match (tracks.is_empty(), failure) {
        (true, Some(error)) => Err(error),
        _ => Ok(tracks),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{
        DEFAULT_UNMUTE_VOLUME, LiveClock, MuteMemory, VOLUME_STEP, gain, seek_target, volume_after,
    };

    #[test]
    fn never_amplifies_past_unity() {
        assert_eq!(gain(1.), 1.);
        for step in 0..=100 {
            assert!(gain(step as f32 / 100.) <= 1.);
        }
    }

    #[test]
    fn silences_a_closed_slider() {
        assert_eq!(gain(0.), 0.);
        assert_eq!(gain(-1.), 0.);
        assert_eq!(gain(2.), 1.);
    }

    #[test]
    fn rises_with_the_slider() {
        let mut last = gain(0.);
        for step in 1..=100 {
            let next = gain(step as f32 / 100.);
            assert!(next > last, "gain fell at {step}");
            last = next;
        }
    }

    #[test]
    fn halves_the_slider_to_the_taper_midpoint() {
        let expected = 10f32.powf(-super::TAPER_DB / 40.);
        assert!((gain(0.5) - expected).abs() < 1e-6);
    }

    #[test]
    fn mute_restores_the_last_volume_and_repeated_switches_are_safe() {
        let mut mute = MuteMemory::default();
        assert_eq!(mute.change(true, 0.62, None), Some(0.));
        assert_eq!(mute.change(true, 0., None), None);
        assert_eq!(mute.change(false, 0., None), Some(0.62));
        assert_eq!(mute.change(false, 0.62, None), None);
    }

    #[test]
    fn a_volume_change_while_muted_discards_the_stale_restore_level() {
        let mut mute = MuteMemory::default();
        assert_eq!(mute.change(true, 0.4, None), Some(0.));
        mute.volume_changed();
        assert_eq!(mute.change(false, 0.25, None), None);
    }

    #[test]
    fn mute_handles_zero_volume_without_inventing_a_restore_level() {
        let mut mute = MuteMemory::default();
        assert_eq!(mute.change(true, 0., None), None);
        assert_eq!(mute.change(false, 0., None), Some(DEFAULT_UNMUTE_VOLUME));
    }

    #[test]
    fn mute_does_not_restore_a_different_remote_device() {
        let mut mute = MuteMemory::default();
        assert_eq!(mute.change(true, 0.55, Some("device-a".into())), Some(0.));
        assert_eq!(
            mute.change(false, 0., Some("device-b".into())),
            Some(DEFAULT_UNMUTE_VOLUME)
        );
    }

    #[test]
    fn live_clock_does_not_jump_when_corrected() {
        let began = Instant::now();
        let mut clock = LiveClock {
            base: Duration::from_secs(10),
            since: Some(began),
            correction: 0.,
            settle: 1.,
        };
        let corrected = began + Duration::from_millis(500);
        let before = clock.at(corrected);

        clock.correct_at(Duration::from_secs(10), corrected);

        assert_eq!(clock.at(corrected), before);
    }

    #[test]
    fn live_clock_slews_backward_corrections_without_reversing() {
        let began = Instant::now();
        let corrected = began + Duration::from_secs(1);
        let mut clock = LiveClock {
            base: Duration::from_secs(10),
            since: Some(began),
            correction: 0.,
            settle: 1.,
        };
        clock.correct_at(Duration::from_secs(9), corrected);

        let samples = (0..=30).map(|step| clock.at(corrected + Duration::from_millis(step * 100)));
        let mut previous = Duration::ZERO;
        for sample in samples {
            assert!(sample >= previous);
            previous = sample;
        }
    }

    #[test]
    fn volume_keys_move_by_the_wheel_step() {
        assert!((volume_after(0.5, 1) - (0.5 + VOLUME_STEP)).abs() < 1e-6);
        assert!((volume_after(0.5, -1) - (0.5 - VOLUME_STEP)).abs() < 1e-6);
        assert!((volume_after(0.5, 1) - 0.55).abs() < 1e-6);
    }

    #[test]
    fn volume_keys_stop_at_silence_and_full_volume() {
        assert_eq!(volume_after(0.98, 1), 1.);
        assert_eq!(volume_after(0.02, -1), 0.);
        assert_eq!(volume_after(1., 1), 1.);
    }

    #[test]
    fn seek_keys_move_five_seconds_each_way() {
        let total = Duration::from_secs(100);
        assert_eq!(
            seek_target(Duration::from_secs(10), total, true),
            Duration::from_secs(15)
        );
        assert_eq!(
            seek_target(Duration::from_secs(10), total, false),
            Duration::from_secs(5)
        );
    }

    #[test]
    fn seek_keys_stop_at_the_start_and_end_of_the_track() {
        let total = Duration::from_secs(100);
        assert_eq!(
            seek_target(Duration::from_secs(2), total, false),
            Duration::ZERO
        );
        assert_eq!(seek_target(Duration::from_secs(98), total, true), total);
    }
}
