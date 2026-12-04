//! The crossfade between two tracks: a voice that plays one track at a format chosen for it,
//! and the transition that mixes the outgoing one into the incoming one.
//!
//! A voice plays a decoder at a rate and channel count of its own, resampling with `ardftsrc`
//! only when the track's own differs. A normal load asks for the track's format, so it costs
//! nothing; the track that follows a crossfade asks for the one before it, so the two can be
//! summed sample by sample.
//!
//! The transition fades the highs with an equal-power curve, swaps the bass, and hands the mid
//! band over from one track to the other without overlap: the mid band is where voices sit, so
//! the outgoing voice leaves before the incoming one arrives instead of the two singing at once.
//! The bands are split with a Linkwitz-Riley crossover, whose halves plus what lies between them
//! add back to the signal that entered it, so the split itself colours nothing.

use std::f32::consts::FRAC_PI_2;
use std::f64::consts::PI;
use std::time::Duration;

use ardftsrc::{PRESET_GOOD, RealtimeResampler};
use rodio::source::SeekError;

use crate::decode::Decoded;

/// Where the bass swap turns, in hertz. Low enough to leave voices and most instruments in the
/// mid band, high enough that the kick and the bass line are what moves.
const BASS_HZ: f32 = 120.;

/// Where the mid band gives way to the high one, in hertz. Above it sit the sibilance and the
/// air of a voice; below it, its body, so both bands have to be told apart to leave a voice alone.
const TOP_HZ: f32 = 3200.;

/// The share of the fade over which the outgoing bass leaves, and the share at which the
/// incoming one starts arriving. The gap between them is the swap.
const BASS_OUT: f32 = 0.45;
const BASS_IN: f32 = 0.55;

/// The share of the fade over which the outgoing mid band leaves, and the share at which the
/// incoming one is fully in. Between them the two hands over, so the two voices are never at
/// full level together and the listener hears one give way to the other rather than a dip.
const MID_OUT: f32 = 0.35;
const MID_IN: f32 = 0.65;

/// The shortest fade worth starting, in seconds. A track whose length leaves less than this is
/// joined the way it always was rather than mixed over its last breath.
pub const MIN_FADE: f64 = 1.0;

/// How many source chunks a voice may pull to fill one packet before it gives up and writes
/// silence. Priming a resampler takes a few chunks; a stream starved for more than this is not
/// going to catch up within the packet anyway.
const PULLS: usize = 16;

/// One decoder played at a format of its own, with the gain of its track's normalisation.
pub struct Voice {
    source: Decoded,
    resampler: Option<Resample>,
    gain: f32,
    /// The rate and channels the voice hands samples out at.
    rate: u32,
    channels: u16,
    /// The rate and channels the track was made at.
    in_rate: u32,
    in_channels: u16,
    /// How much the tempo is stretched: 1.0 is the track's own, anything else is beat-matching.
    speed: f32,
}

/// The resampler a voice runs when its track's format differs from the one it plays at.
struct Resample {
    inner: RealtimeResampler<f64>,
    /// Whether the source has run out and the resampler has been told to drain.
    ended: bool,
}

impl Voice {
    /// Plays `source` at `rate` hertz in `channels` channels, resampling it when it was made at
    /// another format. `speed` stretches or compresses the tempo: 1.0 leaves it as it is, and any
    /// other value makes the track play faster or slower so two tracks can be beat-matched. `None`
    /// when the format is one no resampler can be built for.
    pub fn new(source: Decoded, gain: f32, rate: u32, channels: u16, speed: f32) -> Option<Self> {
        let in_rate = source.sample_rate();
        let in_channels = source.channels();
        if in_rate == 0 || in_channels == 0 || rate == 0 || channels == 0 {
            return None;
        }
        let speed = if speed.is_finite() && speed > 0. {
            speed
        } else {
            1.
        };
        let resampler = match (
            in_rate == rate && (speed - 1.).abs() < f32::EPSILON,
            in_channels == channels,
        ) {
            (true, true) => None,
            _ => {
                let config = PRESET_GOOD
                    .with_input_rate((in_rate as f32 * speed) as usize)
                    .with_output_rate(rate as usize)
                    .with_channels(channels as usize);
                Some(Resample {
                    inner: RealtimeResampler::new(config).ok()?,
                    ended: false,
                })
            }
        };
        Some(Self {
            source,
            resampler,
            gain,
            rate,
            channels,
            in_rate,
            in_channels,
            speed,
        })
    }

    /// The rate the voice hands samples out at.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// The channels the voice hands samples out in.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// The rate the track was made at, which is what its signal path reports.
    pub fn source_rate(&self) -> u32 {
        self.in_rate
    }

    /// The gain the voice scales every sample by, which is its track's normalisation.
    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Moves the voice to another normalisation gain, which lands on the next sample it hands
    /// out rather than restarting the track.
    pub fn set_gain(&mut self, gain: f32) {
        self.gain = gain;
    }

    /// The channels the track was made in.
    pub fn source_channels(&self) -> u16 {
        self.in_channels
    }

    /// Pulls up to `frames` frames into `samples`, each scaled by the track's gain and by
    /// `envelope`. Fewer frames come back only when the track ended; `None` means it has nothing
    /// left at all. A resampled voice pads with silence while it primes or starves.
    pub fn take(
        &mut self,
        frames: usize,
        envelope: f32,
        mut samples: Vec<f32>,
    ) -> Option<Vec<f32>> {
        // The buffer goes round between packets, so it has to start empty: the decoder appends
        // to what it is given, and what the last packet left would be handed out again.
        samples.clear();
        let Some(resampler) = &mut self.resampler else {
            let wanted = frames * usize::from(self.in_channels);
            let samples = self.source.take(wanted, self.gain * envelope, samples);
            return (!samples.is_empty()).then_some(samples);
        };

        // The resampler holds frames between calls, so it is fed the track's own gain alone: an
        // envelope written into it would outlive the call that asked for it and silence a later
        // packet that asked to be heard. The envelope lands on what it hands out below instead.
        // It hands back what it was written in, which is the track's own channel count, while
        // the voice plays at the count of the format it was opened for.
        let wanted = frames * usize::from(self.in_channels);
        let mut pulls = 0;
        while !resampler.ended && resampler.inner.num_samples_ready() < wanted && pulls < PULLS {
            pulls += 1;
            let chunk = frames.max(2048) * usize::from(self.in_channels);
            samples.clear();
            let source = self
                .source
                .take(chunk, self.gain, std::mem::take(&mut samples));
            if source.is_empty() {
                resampler.ended = true;
                if let Err(error) = resampler.inner.finalize() {
                    log::warn!("mix: cannot end a resampled voice: {error}");
                }
                break;
            }
            let written = resampler.inner.write_span(
                (self.in_rate as f32 * self.speed) as usize,
                self.in_channels as usize,
                source.iter().map(|&sample| f64::from(sample)),
            );
            samples = source;
            if let Err(error) = written {
                log::warn!("mix: cannot resample a voice: {error}");
                resampler.ended = true;
                break;
            }
        }

        samples.clear();
        match resampler.inner.read_span(frames) {
            Some(span) => {
                samples.extend(span.map(|sample| sample as f32));
                remix(
                    &mut samples,
                    usize::from(self.in_channels),
                    usize::from(self.channels),
                );
                // What the resampler buffered belongs to no call in particular, so the envelope
                // of this one is applied here, on the frames it hands out. A unity envelope
                // multiplies every sample by one and changes nothing.
                for sample in &mut samples {
                    *sample *= envelope;
                }
                Some(samples)
            }
            None if resampler.ended => None,
            None => {
                // Starved rather than ended: what is ready stays buffered for the next packet.
                samples.resize(frames * usize::from(self.channels), 0.0);
                Some(samples)
            }
        }
    }

    /// Moves the track to `position`, dropping whatever the resampler held, since it belongs to
    /// the audio before the move.
    pub fn seek(&mut self, position: Duration) -> Result<(), SeekError> {
        self.source.try_seek(position)?;
        if let Some(resampler) = &mut self.resampler {
            resampler.inner.reset();
            resampler.ended = false;
        }
        Ok(())
    }
}

/// The fade from one track into the next, in frames at the rate they are mixed at.
pub struct Crossfade {
    channels: usize,
    total: u64,
    done: u64,
    low_out: Vec<Biquad>,
    high_out: Vec<Biquad>,
    low_in: Vec<Biquad>,
    high_in: Vec<Biquad>,
}

impl Crossfade {
    /// A fade of `frames` frames at `rate` hertz in `channels` channels.
    pub fn new(rate: u32, channels: usize, frames: u64) -> Self {
        let split = |low: bool| {
            (0..channels)
                .map(|_| match low {
                    true => Biquad::low_pass(rate as f32, BASS_HZ),
                    false => Biquad::high_pass(rate as f32, TOP_HZ),
                })
                .collect()
        };
        Self {
            channels,
            total: frames.max(1),
            done: 0,
            low_out: split(true),
            high_out: split(false),
            low_in: split(true),
            high_in: split(false),
        }
    }

    /// Mixes `frames` frames of `outgoing` into `incoming` and writes them to `out`, which is
    /// `frames` frames wide. A slice that ends early is heard as silence from there on.
    pub fn mix(&mut self, out: &mut [f32], outgoing: &[f32], incoming: &[f32], frames: usize) {
        let channels = self.channels;
        let total = self.total as f32;
        for frame in 0..frames {
            let t = ((self.done + frame as u64) as f32 / total).clamp(0.0, 1.0);
            let high_out = (t * FRAC_PI_2).cos();
            let high_in = (t * FRAC_PI_2).sin();
            let low_out = ((t / BASS_OUT).min(1.0) * FRAC_PI_2).cos();
            let low_in = (((t - BASS_IN) / (1.0 - BASS_IN)).clamp(0.0, 1.0) * FRAC_PI_2).sin();
            // The mid band leaves at a steady pace and the one that follows arrives in step
            // behind it, so the two add to what one band alone would have been.
            let hand = ((t - MID_OUT) / (MID_IN - MID_OUT)).clamp(0.0, 1.0);
            let (mid_out, mid_in) = (1.0 - hand, hand);
            for channel in 0..channels {
                let index = frame * channels + channel;
                let outgoing = outgoing.get(index).copied().unwrap_or(0.0);
                let incoming = incoming.get(index).copied().unwrap_or(0.0);
                let out_low = self.low_out[channel].process(outgoing);
                let out_high = self.high_out[channel].process(outgoing);
                let out_mid = outgoing - out_low - out_high;
                let in_low = self.low_in[channel].process(incoming);
                let in_high = self.high_in[channel].process(incoming);
                let in_mid = incoming - in_low - in_high;
                if let Some(sample) = out.get_mut(index) {
                    *sample = out_high * high_out
                        + out_mid * mid_out
                        + out_low * low_out
                        + in_high * high_in
                        + in_mid * mid_in
                        + in_low * low_in;
                }
            }
        }
        self.done += frames as u64;
    }

    /// Whether the fade has been mixed to its end.
    pub fn finished(&self) -> bool {
        self.done >= self.total
    }
}

/// A second-order section in transposed direct form II, one per channel.
#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    /// A Linkwitz-Riley low pass: a second-order section at half the resonance, so the low and
    /// high halves of one crossover sum back to the signal that entered it.
    fn low_pass(rate: f32, frequency: f32) -> Self {
        Self::design(rate, frequency, true)
    }

    fn high_pass(rate: f32, frequency: f32) -> Self {
        Self::design(rate, frequency, false)
    }

    fn design(rate: f32, frequency: f32, low: bool) -> Self {
        let frequency = frequency.min(rate * 0.45).max(1.0);
        let w0 = 2.0 * PI * f64::from(frequency) / f64::from(rate);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * 0.5);
        let a0 = 1.0 + alpha;
        let (b0, b1, b2) = match low {
            true => ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0),
            false => ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0),
        };
        Self {
            b0: (b0 / a0) as f32,
            b1: (b1 / a0) as f32,
            b2: (b2 / a0) as f32,
            a1: (-2.0 * cos / a0) as f32,
            a2: ((1.0 - alpha) / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn process(&mut self, sample: f32) -> f32 {
        let out = self.b0 * sample + self.z1;
        self.z1 = self.b1 * sample - self.a1 * out + self.z2;
        self.z2 = self.b2 * sample - self.a2 * out;
        out
    }
}

/// Rewrites interleaved `samples` from `from` channels a frame to `to`, in place, so a voice
/// that plays at one format can hand out what another one was made in. One channel is copied
/// into every channel of the frame and every channel of a frame heard as one is averaged into
/// it; any other pair keeps the channels that map one to one, sharing the source out over the
/// ones they become when there are fewer of them, and leaves the rest of the frame silent.
fn remix(samples: &mut Vec<f32>, from: usize, to: usize) {
    if from == 0 || to == 0 || from == to {
        return;
    }
    let frames = samples.len() / from;
    // A frame's own samples are read before any of them is written over, and the pass runs
    // the way that keeps them ahead of what the frames around it have become.
    let mut frame = vec![0f32; from];
    if to > from {
        samples.resize(frames * to, 0.0);
    }
    let mut copy = |index: usize, frame: &mut [f32]| {
        frame.copy_from_slice(&samples[index * from..(index + 1) * from]);
        for channel in 0..to {
            samples[index * to + channel] = match (from, to) {
                (1, _) => frame[0],
                (_, 1) => frame.iter().sum::<f32>() / from as f32,
                // Fewer channels than the frame holds: each one shares the source channels
                // that fall in its slice of the frame, so nothing the track plays is dropped.
                _ if to < from => {
                    let low = channel * from / to;
                    let high = ((channel + 1) * from / to).max(low + 1).min(from);
                    frame[low..high].iter().sum::<f32>() / (high - low) as f32
                }
                // More channels than the frame holds: what it has fills the frame one to one
                // and the rest of it stays silent.
                _ if channel < from => frame[channel],
                _ => 0.0,
            };
        }
    };
    match to > from {
        // The frame's own samples sit where the ones before it have already moved to, so the
        // pass runs back to front.
        true => {
            for index in (0..frames).rev() {
                copy(index, &mut frame);
            }
        }
        false => {
            for index in 0..frames {
                copy(index, &mut frame);
            }
        }
    }
    if to < from {
        samples.truncate(frames * to);
    }
}
