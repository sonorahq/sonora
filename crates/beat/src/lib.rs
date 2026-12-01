//! Measures a piece of decoded audio: its tempo, where its beats and bars fall, its key and how
//! loud it is. No provider, model or GPUI lives here, so the analysis runs in a blocking thread
//! over plain interleaved samples and its result is a small value that can be cached as JSON.
//!
//! Onsets come from the positive change in a windowed spectrum from one hop to the next. Tempo
//! is the strongest autocorrelation of that onset envelope in the range a listener would call a
//! beat, with the harmonics of each candidate added so half and double time do not win. The beat
//! phase is a fine search over one period, and the downbeat is the bar phase carrying the
//! strongest onsets. The key is a chroma histogram compared with the usual major and minor
//! profiles.

use std::f32::consts::TAU;

use rustfft::{FftPlanner, num_complex::Complex};
use serde::{Deserialize, Serialize};

/// What one track sounds like, measured once and kept for later transitions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Analysis {
    /// Beats per minute, folded into the range a dance floor would call one beat.
    pub bpm: f32,
    /// How much stronger the chosen pulse is than the average one, from 0 to 1.
    pub confidence: f32,
    /// Where the first beat falls, in seconds from the start of the track.
    pub first_beat: f32,
    /// Which beat of a bar starts it, from 0 to 3.
    pub downbeat: u8,
    /// The musical key, when the chroma is clear enough to name one.
    pub key: Option<Key>,
    /// The loudness of the excerpt, from 0 to 1.
    pub energy: f32,
    /// Where the music starts, in seconds from the start of the track, past an opening that is
    /// silence. Zero when the track opens with music, or when nothing was measured.
    #[serde(default)]
    pub intro_end: f32,
    /// Where the music stops, in seconds from the start of the track, ahead of a close that is
    /// silence. Zero when the track plays out, or when nothing was measured.
    #[serde(default)]
    pub music_end: f32,
}

/// A musical key: `tonic` is 0 for C and 11 for B.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    pub tonic: u8,
    pub minor: bool,
}

impl Key {
    /// The name of the key in English, for a log or a tooltip a caller translates.
    pub fn label(&self) -> String {
        const NAMES: [&str; 12] = [
            "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
        ];
        format!(
            "{} {}",
            NAMES[self.tonic as usize],
            match self.minor {
                true => "minor",
                false => "major",
            }
        )
    }

    /// How far `other` is from this key around the circle of fifths, from 0 to 6. A caller can
    /// treat a small distance as a smooth key change and a large one as a hard one.
    pub fn distance(&self, other: Key) -> u8 {
        const FIFTHS: [u8; 12] = [0, 7, 2, 9, 4, 11, 6, 1, 8, 3, 10, 5];
        let a = FIFTHS[self.tonic as usize];
        let b = FIFTHS[other.tonic as usize];
        let step = a.abs_diff(b);
        step.min(12 - step)
    }
}

impl Analysis {
    /// The beat at or just before `at`, in seconds.
    pub fn beat_before(&self, at: f32) -> f32 {
        if self.bpm <= 0. {
            return at;
        }
        let period = 60. / self.bpm;
        let count = ((at - self.first_beat) / period).floor();
        self.first_beat + count * period
    }

    /// The first downbeat at or after `at`, in seconds. The grid reaches back to the start of
    /// the track however far into it the beats were measured, so this finds one before the
    /// beat the analysis began at too.
    pub fn downbeat_after(&self, at: f32) -> f32 {
        if self.bpm <= 0. {
            return at;
        }
        let period = 60. / self.bpm;
        let bar = period * 4.;
        let start = self.first_beat + f32::from(self.downbeat) * period;
        let count = ((at - start) / bar).ceil();
        start + count * bar
    }

    /// How well `other` fits this track as the next one: tempo closeness first, then a compatible
    /// key. Zero is a poor fit and one is a seamless one.
    pub fn affinity(&self, other: &Analysis) -> f32 {
        if self.bpm <= 0. || other.bpm <= 0. {
            return 0.;
        }
        let ratio = self.bpm / other.bpm;
        let tempo = (1. - (ratio.max(1. / ratio) - 1.).min(1.)).max(0.);
        let key = match (self.key, other.key) {
            (Some(a), Some(b)) => {
                let steps = a.distance(b);
                let mode = match a.minor == b.minor {
                    true => 1.,
                    false => 0.7,
                };
                1. - f32::from(steps) / 6. * (1. - mode * 0.3)
            }
            _ => 0.5,
        };
        tempo * 0.75 + key * 0.25
    }
}

/// The window a spectrum is taken over. About 46 ms at 44.1 kHz: short enough to follow a drum,
/// long enough to resolve the bass.
const WINDOW: usize = 2048;
/// How far one spectrum moves on. About 12 ms, giving tempo resolution below one BPM.
const HOP: usize = 512;
/// The slowest and fastest pulse considered before folding the answer into one octave.
const BPM_LOW: f32 = 60.;
const BPM_HIGH: f32 = 200.;
/// How many seconds of the track are heard. A couple of minutes is enough for a stable answer,
/// and keeps the work bounded on a long file.
/// How much of the track is heard. Half a minute is enough for a stable tempo and key, and keeps
/// the work bounded on a long file and on the first load of a track.
const EXCERPT: f32 = 60.;
/// How far into the track the excerpt starts, past the intro.
const SKIP: f32 = 5.;
/// The Krumhansl-Schmuckler profiles, one pitch class apart, major then minor.
const MAJOR: [f32; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
const MINOR: [f32; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];
/// How long a level is averaged over when looking for where a track opens or closes in silence.
/// Long enough that one breath between words does not count as an opening or a close.
const EDGE: f32 = 1.;
/// A level below this share of the loudest one in the same pass counts as silence.
const EDGE_LEVEL: f32 = 0.05;
/// A level this low says nothing about a track: it is the noise floor, not a quiet song.
const EDGE_FLOOR: f32 = 0.01;

/// Measures `samples`, interleaved at `rate`, or returns `None` when there is too little audio
/// or the rate is not one a tempo can be read from. Everything it says about time is counted
/// from the start of the track: the tempo and the key come from [`SKIP`] seconds on, and where
/// the music opens from the very beginning, so an opening shorter than the skip is still seen.
pub fn analyze(samples: &[f32], rate: u32, channels: u16) -> Option<Analysis> {
    if rate < 8000 || channels == 0 {
        return None;
    }
    let channels = usize::from(channels);
    let from = (rate as f32 * SKIP) as usize * channels;
    let to = samples
        .len()
        .min((rate as f32 * (SKIP + EXCERPT)) as usize * channels);
    let audio = samples.get(from..to)?;
    let mono = mixdown(audio, channels)?;
    if mono.len() < WINDOW * 8 {
        return None;
    }

    let (onsets, chroma, levels) = features(&mono, rate);
    let count = onsets.len();
    let hop_seconds = HOP as f32 / rate as f32;
    let lag_low = ((60. / BPM_HIGH) / hop_seconds).ceil() as usize;
    let lag_high = ((60. / BPM_LOW) / hop_seconds).floor() as usize;
    if lag_low < 2 || lag_high <= lag_low || lag_high >= count / 2 {
        return None;
    }
    let (period, confidence) = tempo(&onsets, lag_low, lag_high, hop_seconds);
    // An excerpt with no pulse in it publishes no grid: every correlation came back zero, so
    // the confidence says there is none and the tempo would be the fold of silence. The
    // opening and the close come from the levels alone and stand either way, since a timed
    // fade needs them without beats.
    let bpm = match confidence > 0. {
        true => 60. / period,
        false => 0.,
    };

    let period_frames = period / hop_seconds;
    let (first_beat, beat_power) = phase(&onsets, period_frames);
    let downbeat = bar(&beat_power);
    let key = key(&chroma);
    let energy = (levels.iter().map(|level| level * level).sum::<f32>()
        / levels.len().max(1) as f32)
        .sqrt()
        .clamp(0., 1.);
    // An opening of silence has no beat to join onto, so where the music starts is worth
    // keeping next to the grid itself. It is read from the head of the track rather than from
    // the excerpt, which begins past an opening of up to [`SKIP`] seconds.
    let head = window_levels(&samples[..to], channels);
    let intro_end = opened(&head, hop_seconds).unwrap_or(0.);

    Some(Analysis {
        bpm,
        confidence,
        first_beat: SKIP + first_beat as f32 * hop_seconds,
        downbeat,
        key,
        energy,
        intro_end,
        music_end: 0.,
    })
}

/// Where the music in `samples` stops, in seconds from the start of `samples`, when the audio it
/// holds runs out into silence. `None` when it plays to the end of its breath or says nothing,
/// which is what a caller that measured no tail takes for "it plays out".
pub fn music_end(samples: &[f32], rate: u32, channels: u16) -> Option<f32> {
    if rate < 8000 || channels == 0 {
        return None;
    }
    let channels = usize::from(channels);
    if samples.len() / channels < WINDOW * 8 {
        return None;
    }
    // The levels of the channels as they were made, not of a mono sum of them: two channels
    // carrying opposite signals are both audible, and a mixdown of them reads as silence.
    let levels = window_levels(samples, channels);
    closed(&levels, HOP as f32 / rate as f32)
}

/// The mono mix of interleaved `samples`, or `None` when there is too little audio to read.
fn mixdown(samples: &[f32], channels: usize) -> Option<Vec<f32>> {
    (channels > 0).then(|| {
        samples
            .chunks_exact(channels)
            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
            .collect()
    })
}

/// The level of each window of interleaved `samples`, in the order the windows come: what the
/// open and the close of a track are read from, without the spectra [`features`] takes beside
/// them. It is the root mean square across every channel of the window, so channels that would
/// cancel in a mono sum still read as the sound they are.
fn window_levels(samples: &[f32], channels: usize) -> Vec<f32> {
    if channels == 0 {
        return Vec::new();
    }
    let count = samples.len().saturating_sub(WINDOW * channels) / (HOP * channels);
    (0..count)
        .map(|step| {
            let start = step * HOP * channels;
            let mut square = 0f64;
            for frame in samples[start..].chunks_exact(channels).take(WINDOW) {
                for &sample in frame {
                    square += f64::from(sample) * f64::from(sample);
                }
            }
            (square / (WINDOW * channels) as f64).sqrt() as f32
        })
        .collect()
}

/// The onset envelope, a chroma histogram and the level of each window, in the order the windows
/// come.
fn features(mono: &[f32], rate: u32) -> (Vec<f32>, [f32; 12], Vec<f32>) {
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(WINDOW);
    let window: Vec<f32> = (0..WINDOW)
        .map(|i| 0.5 - 0.5 * ((TAU * i as f32 / WINDOW as f32).cos()))
        .collect();
    let mut buffer = vec![Complex::new(0., 0.); WINDOW];
    let mut previous = vec![0f32; WINDOW / 2 + 1];
    let count = (mono.len() - WINDOW) / HOP;
    let mut onsets = Vec::with_capacity(count);
    let mut chroma = [0f32; 12];
    let mut levels = Vec::with_capacity(count);

    for step in 0..count {
        let start = step * HOP;
        let mut square = 0f64;
        for bin in 0..WINDOW {
            let sample = mono[start + bin];
            buffer[bin] = Complex::new(sample * window[bin], 0.);
            square += f64::from(sample) * f64::from(sample);
        }
        fft.process(&mut buffer);
        levels.push((square / WINDOW as f64).sqrt() as f32);

        let mut flux = 0f32;
        for bin in 1..WINDOW / 2 {
            let power = buffer[bin].re * buffer[bin].re + buffer[bin].im * buffer[bin].im;
            flux += (power - previous[bin]).max(0.);
            previous[bin] = power;

            let frequency = bin as f32 * rate as f32 / WINDOW as f32;
            if (55.0..=2000.0).contains(&frequency) {
                let pitch = (69. + 12. * (frequency / 440.).log2()).round() as i32;
                chroma[pitch.rem_euclid(12) as usize] += power;
            }
        }
        onsets.push(flux);
    }

    // Remove the steady part of the envelope, so a sustained pad does not read as a pulse.
    let mean = onsets.iter().sum::<f32>() / count.max(1) as f32;
    for onset in &mut onsets {
        *onset = (*onset - mean).max(0.);
    }

    (onsets, chroma, levels)
}

/// Where the audio in `levels` opens: the first moment it is not silence any more, in seconds
/// from the start of the pass, once the sound has held for a whole window rather than arriving
/// as one click. `None` when it opens with music, or the pass says nothing.
fn opened(levels: &[f32], hop_seconds: f32) -> Option<f32> {
    let span = span(hop_seconds);
    let threshold = threshold(levels)?;
    if levels.first()? >= &threshold {
        return None;
    }
    let at = (0..levels.len().saturating_sub(span)).find(|at| {
        levels[*at..*at + span]
            .iter()
            .all(|level| *level >= threshold)
    })?;
    Some(at as f32 * hop_seconds)
}

/// Where the audio in `levels` closes: the start of the silence that runs to the end of the
/// pass, in seconds from the start of it. `None` when it plays out, when the whole pass is
/// silent, or when the pass says nothing.
fn closed(levels: &[f32], hop_seconds: f32) -> Option<f32> {
    let span = span(hop_seconds);
    let threshold = threshold(levels)?;
    let quiet = levels
        .iter()
        .rev()
        .take_while(|level| **level < threshold)
        .count();
    // A breath short of a window is inside the music, not after it.
    (quiet >= span).then_some((levels.len() - quiet) as f32 * hop_seconds)
}

/// The level below which a pass counts as silent: a share of its loudest window, but never
/// below the noise floor, which would otherwise pass for the sound of a quiet track. A pass
/// whose loudest window is at the floor itself says nothing about the track at all.
fn threshold(levels: &[f32]) -> Option<f32> {
    let peak = levels.iter().copied().fold(0f32, f32::max);
    (peak >= EDGE_FLOOR).then_some((peak * EDGE_LEVEL).max(EDGE_FLOOR))
}

/// How long a level has to hold to count as the sound of a track, in windows.
fn span(hop_seconds: f32) -> usize {
    ((EDGE / hop_seconds.max(f32::EPSILON)).round() as usize).max(1)
}

/// The length of one beat, in seconds, and how sharply it stands out from the background.
fn tempo(onsets: &[f32], low: usize, high: usize, hop_seconds: f32) -> (f32, f32) {
    let count = onsets.len();
    let mut correlation = vec![0f32; high + 1];
    for lag in low..=high {
        let sum: f32 = (0..count - lag).map(|i| onsets[i] * onsets[i + lag]).sum();
        correlation[lag] = sum / (count - lag) as f32;
    }
    let average = correlation[low..=high].iter().sum::<f32>() / (high - low + 1) as f32;

    let mut best = low;
    let mut best_score = f32::NEG_INFINITY;
    for lag in low..=high {
        let mut score = correlation[lag];
        for (multiple, weight) in [(2, 0.5f32), (3, 0.25f32)] {
            if let Some(harmonic) = correlation.get(lag * multiple) {
                score += weight * harmonic;
            }
        }
        if score > best_score {
            (best, best_score) = (lag, score);
        }
    }

    // Interpolate the peak, so a beat does not jump by a whole hop as the window moves.
    let shift = match (
        correlation.get(best.wrapping_sub(1)),
        correlation.get(best + 1),
    ) {
        (Some(left), Some(right)) => {
            let denominator = *left - 2. * correlation[best] + *right;
            match denominator.abs() > f32::EPSILON {
                true => (0.5 * (*left - *right) / denominator).clamp(-0.5, 0.5),
                false => 0.,
            }
        }
        _ => 0.,
    };
    let mut period = (best as f32 + shift) * hop_seconds;
    // A pulse near a minute is half time and one near three a minute is double: fold both into
    // the range a listener would tap along to.
    while 60. / period < 70. {
        period /= 2.;
    }
    while 60. / period > 180. {
        period *= 2.;
    }
    let confidence = ((best_score / average.max(f32::EPSILON)) - 1.).clamp(0., 1.);
    (period, confidence)
}

/// The beat offset within one period and the strength of each beat after it.
fn phase(onsets: &[f32], period: f32) -> (usize, Vec<f32>) {
    let steps = (period * 4.).ceil() as usize;
    let mut best = 0;
    let mut best_score = f32::NEG_INFINITY;
    for step in 0..steps {
        let offset = step as f32 / 4.;
        let mut score = 0f32;
        let mut at = offset;
        while at < onsets.len() as f32 {
            let index = at as usize;
            let sample = match onsets.get(index + 1) {
                Some(next) => {
                    onsets[index] * (1. - (at - index as f32)) + next * (at - index as f32)
                }
                None => onsets[index],
            };
            score += sample * sample;
            at += period;
        }
        if score > best_score {
            (best, best_score) = (step, score);
        }
    }
    let first = best / 4;
    let mut power = Vec::new();
    let mut at = first as f32;
    while at < onsets.len() as f32 {
        let index = at as usize;
        power.push(onsets.get(index).copied().unwrap_or_default());
        at += period;
    }
    (first, power)
}

/// Which beat of a bar carries the most weight.
fn bar(power: &[f32]) -> u8 {
    let mut strongest = 0;
    let mut best = f32::NEG_INFINITY;
    for candidate in 0..4u8 {
        let score: f32 = power
            .iter()
            .enumerate()
            .filter(|(beat, _)| *beat % 4 == usize::from(candidate))
            .map(|(_, strength)| strength)
            .sum();
        if score > best {
            (strongest, best) = (candidate, score);
        }
    }
    strongest
}

/// Nearest major or minor key for the chroma histogram, or `None` when no key stands out.
fn key(chroma: &[f32; 12]) -> Option<Key> {
    let total: f32 = chroma.iter().sum();
    if total <= f32::EPSILON {
        return None;
    }
    let histogram: Vec<f32> = chroma.iter().map(|value| value / total).collect();
    let mean = 1. / 12.;
    let norm: f32 = histogram
        .iter()
        .map(|value| (value - mean) * (value - mean))
        .sum();
    if norm < f32::EPSILON {
        return None;
    }

    let mut best: Option<(Key, f32)> = None;
    for minor in [false, true] {
        let profile = match minor {
            true => MINOR,
            false => MAJOR,
        };
        for tonic in 0..12u8 {
            let rotated: Vec<f32> = (0..12)
                .map(|step| profile[(step + 12 - usize::from(tonic)) % 12])
                .collect();
            let profile_mean = profile.iter().sum::<f32>() / 12.;
            let profile_norm: f32 = profile
                .iter()
                .map(|value| (value - profile_mean) * (value - profile_mean))
                .sum();
            let covariance: f32 = histogram
                .iter()
                .zip(&rotated)
                .map(|(value, weight)| (value - mean) * (weight - profile_mean))
                .sum();
            let score = covariance / (norm * profile_norm).sqrt();
            if best.is_none_or(|(_, held)| score > held) {
                best = Some((Key { tonic, minor }, score));
            }
        }
    }
    best.and_then(|(key, score)| (score > 0.2).then_some(key))
}
