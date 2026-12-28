//! Holds the output under full scale on the audio thread, so a boosted curve stays as loud as the
//! music around it and its peaks are turned down instead of clipped. The signal is delayed by a
//! short lookahead, and the gain starts falling that long before a peak arrives, so no sample
//! leaves above the ceiling and the gain never jumps. Nothing here allocates, locks or blocks.

use std::collections::VecDeque;
use std::time::Duration;

use super::MAX_CHANNELS;

/// The loudest sample the limiter lets through, about -0.1 dBFS.
const CEILING: f32 = 0.988;
/// How far ahead the limiter sees, which is also how long the gain takes to fall to a peak.
const LOOKAHEAD: Duration = Duration::from_millis(5);
/// How long the gain takes to come most of the way back up once a peak has passed.
const RELEASE: Duration = Duration::from_millis(80);
/// How long switching the limiter on or off crossfades between the delayed signal and the dry one.
const FADE: Duration = Duration::from_millis(10);
/// The most frames of lookahead kept, enough for 5 ms at 384 kHz. A higher rate looks ahead
/// for less time, which stays exact and only makes the gain fall faster.
const MAX_LOOKAHEAD: usize = 1920;

/// A lookahead peak limiter over interleaved frames, one gain for every channel so the stereo
/// image stays put. It is fed a frame's channels in order and gives back each sample from
/// `LOOKAHEAD` ago, turned down as far as the loudest channel of any frame within it needs.
pub(crate) struct Limiter {
    /// Whether the limiter was last asked to run.
    on: bool,
    /// Whether the delay line runs, which it does while on and while fading out.
    running: bool,
    channels: usize,
    /// The lookahead in frames, at least one.
    window: usize,
    release: f32,
    /// How far the mix moves each frame while fading.
    fade_step: f32,
    /// The delayed frames, `window` of them, each `MAX_CHANNELS` wide.
    delay: Box<[f32]>,
    /// The frame being fed, until its last channel arrives.
    incoming: [f32; MAX_CHANNELS],
    /// The gains each frame of the window needs, as a monotonic queue of frame number and gain,
    /// so its front is the smallest gain within the lookahead.
    wanted: VecDeque<(u64, f32)>,
    /// The released gain of each frame of the window, which the gain applied is the mean of.
    released: Box<[f32]>,
    sum: f64,
    /// The released gain as it last moved, which falls at once and rises by `release`.
    envelope: f32,
    /// The gain applied to the frame going out.
    gain: f32,
    /// How many frames have been fed since the last reset, and where the next one is stored.
    frame: u64,
    slot: usize,
    /// How much of the output comes from the limited, delayed path rather than the dry one.
    mix: f32,
}

impl Limiter {
    /// An idle limiter. Its buffers are made here, off the audio thread, at their largest.
    pub(crate) fn new() -> Self {
        Self {
            on: false,
            running: false,
            channels: 0,
            window: 1,
            release: 0.,
            fade_step: 1.,
            delay: vec![0.; MAX_LOOKAHEAD * MAX_CHANNELS].into_boxed_slice(),
            incoming: [0.; MAX_CHANNELS],
            wanted: VecDeque::with_capacity(MAX_LOOKAHEAD + 1),
            released: vec![1.; MAX_LOOKAHEAD].into_boxed_slice(),
            sum: 0.,
            envelope: 1.,
            gain: 1.,
            frame: 0,
            slot: 0,
            mix: 0.,
        }
    }

    /// Takes up a new rate and channel count, and forgets what the delay held, since it belongs
    /// to another format or another place in the music. A stream with more channels than there
    /// is room for passes through.
    pub(crate) fn set_format(&mut self, rate: u32, channels: u16) {
        let rate = f64::from(rate);
        self.channels = match usize::from(channels) {
            0..=MAX_CHANNELS => usize::from(channels),
            _ => 0,
        };
        self.window = ((LOOKAHEAD.as_secs_f64() * rate).round() as usize).clamp(1, MAX_LOOKAHEAD);
        self.release = (-1. / (RELEASE.as_secs_f64() * rate)).exp() as f32;
        self.fade_step = (1. / (FADE.as_secs_f64() * rate)).min(1.) as f32;
        self.reset();
    }

    /// Asks the limiter to run or not, at the start of a frame. Turning on starts the delay and
    /// fades over to it once it is full, and turning off fades back to the dry signal first.
    pub(crate) fn set(&mut self, on: bool) {
        self.on = on && self.channels > 0;
        if self.on && !self.running {
            self.running = true;
            self.reset();
        }
    }

    /// Feeds `sample`, channel `channel` of the frame under way, and returns what goes out in
    /// its place. Channels must arrive in order, each frame complete.
    pub(crate) fn process(&mut self, channel: usize, sample: f32) -> f32 {
        if !self.running || channel >= self.channels {
            return sample;
        }
        let delayed = self.delay[self.slot * MAX_CHANNELS + channel] * self.gain;
        self.incoming[channel] = sample;
        let out = match self.mix {
            0. => sample,
            1. => delayed,
            mix => sample + (delayed - sample) * mix,
        };
        if channel + 1 == self.channels {
            self.complete();
        }
        out
    }

    /// Takes in the frame just fed: the gain it needs joins the window, the gain for the frame
    /// that goes out next is worked out, and the mix steps toward where it is headed.
    fn complete(&mut self) {
        let frames = &self.incoming[..self.channels];
        let peak = frames
            .iter()
            .fold(0f32, |peak, sample| peak.max(sample.abs()));
        let needed = match peak > CEILING && peak.is_finite() {
            true => CEILING / peak,
            false => 1.,
        };

        while self.wanted.back().is_some_and(|&(_, gain)| gain >= needed) {
            self.wanted.pop_back();
        }
        self.wanted.push_back((self.frame, needed));
        let oldest = self.frame.saturating_sub(self.window as u64 - 1);
        while self
            .wanted
            .front()
            .is_some_and(|&(frame, _)| frame < oldest)
        {
            self.wanted.pop_front();
        }
        let held = self.wanted.front().map_or(1., |&(_, gain)| gain);

        self.envelope = match held < self.envelope {
            true => held,
            false => held + (self.envelope - held) * self.release,
        };
        self.sum += f64::from(self.envelope - self.released[self.slot]);
        self.released[self.slot] = self.envelope;

        let start = self.slot * MAX_CHANNELS;
        self.delay[start..start + self.channels].copy_from_slice(frames);
        self.frame += 1;
        self.slot += 1;
        if self.slot == self.window {
            self.slot = 0;
            // A running sum drifts, so it is counted afresh once per window.
            self.sum = self.released[..self.window]
                .iter()
                .map(|&g| f64::from(g))
                .sum();
        }
        // The mean covers the frame that goes out next and every frame after it in the delay,
        // and each of those gains is at most what that frame needs, so neither is ever over.
        self.gain = (self.sum / self.window as f64).min(1.) as f32;

        let filled = self.frame >= self.window as u64;
        self.mix = match (self.on, filled) {
            (true, true) => (self.mix + self.fade_step).min(1.),
            (true, false) => self.mix,
            (false, _) => (self.mix - self.fade_step).max(0.),
        };
        if !self.on && self.mix == 0. {
            self.running = false;
        }
    }

    /// Empties the delay and lets the gain rest at unity. Output already fully limited stays so,
    /// starting from silence while the delay refills.
    fn reset(&mut self) {
        self.delay.fill(0.);
        self.released[..self.window].fill(1.);
        self.sum = self.window as f64;
        self.wanted.clear();
        self.envelope = 1.;
        self.gain = 1.;
        self.frame = 0;
        self.slot = 0;
        if !self.on {
            self.mix = 0.;
            self.running = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `frames` of `channels` through a limiter that is on, and returns what came out.
    fn run(limiter: &mut Limiter, channels: usize, frames: &[f32]) -> Vec<f32> {
        frames
            .chunks(channels)
            .flat_map(|frame| {
                limiter.set(true);
                frame
                    .iter()
                    .enumerate()
                    .map(|(channel, &sample)| limiter.process(channel, sample))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn sine(rate: f64, hz: f64, amplitude: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|n| {
                let s = (amplitude * (std::f64::consts::TAU * hz * n as f64 / rate).sin()) as f32;
                [s, s * 0.5]
            })
            .collect()
    }

    #[test]
    fn no_sample_leaves_above_the_ceiling() {
        let mut limiter = Limiter::new();
        limiter.set_format(48_000, 2);
        // A loud tone with a sudden jump in level, the case a limiter without lookahead clips.
        let mut input = sine(48_000., 100., 0.5, 4_800);
        input.extend(sine(48_000., 100., 4.0, 9_600));
        let out = run(&mut limiter, 2, &input);
        let loudest = out.iter().fold(0f32, |peak, s| peak.max(s.abs()));
        // The gain is worked out in f64 and applied in f32, which may round up by an ulp.
        assert!(loudest <= CEILING * (1. + 1e-6), "{loudest}");
        // The second channel is turned down by the same gain as the first.
        let tail = &out[out.len() - 2..];
        assert!((tail[1] - tail[0] * 0.5).abs() < 1e-6);
    }

    #[test]
    fn quiet_music_passes_unchanged_after_the_delay() {
        let mut limiter = Limiter::new();
        limiter.set_format(48_000, 2);
        let input = sine(48_000., 440., 0.9, 2_000);
        let out = run(&mut limiter, 2, &input);
        let delay = limiter.window * 2;
        // The fade in waits for the delay to fill, so the first window is still dry.
        assert_eq!(out[..delay], input[..delay]);
        let faded = delay + ((1. / limiter.fade_step) as usize + 2) * 2;
        for (out, dry) in out[faded..].iter().zip(&input[faded - delay..]) {
            assert_eq!(out, dry);
        }
    }

    #[test]
    fn turning_off_fades_back_to_the_dry_signal() {
        let mut limiter = Limiter::new();
        limiter.set_format(48_000, 1);
        let loud: Vec<f32> = (0..2_000)
            .map(|n| if n % 2 == 0 { 2. } else { -2. })
            .collect();
        run(&mut limiter, 1, &loud);
        for &sample in &loud {
            limiter.set(false);
            limiter.process(0, sample);
        }
        assert!(!limiter.running);
        assert_eq!(limiter.process(0, 2.), 2.);
    }
}
