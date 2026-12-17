use std::num::NonZero;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use rodio::source::SeekError;
use rodio::{ChannelCount, SampleRate, Source};

use crate::enhancer::{EnhancerStage, SoundEnhancer};
use crate::equalizer::{Equalizer, FilterStage};
use crate::spectrum::{Analyzer, Probe, Spectrum, Tap};

pub const RAMP: Duration = Duration::from_millis(25);
/// How long the outputs keep feeding the meter after it was last read, in audio. A screen reads
/// it many times a second, so this only bounds how long a meter nobody reads still costs.
pub(crate) const METER_HOLD: Duration = Duration::from_secs(2);
/// The loudest sample an integer device takes: the largest `f32` below one, since one itself
/// overflows a 24-bit sample and wraps to the far end of the scale.
const FULL_SCALE: f32 = 1. - f32::EPSILON / 2.;
#[derive(Clone)]
pub struct Volume(Arc<AtomicU32>);

impl Volume {
    pub fn new(gain: f32) -> Self {
        Self(Arc::new(AtomicU32::new(gain.to_bits())))
    }

    pub fn set(&self, gain: f32) {
        self.0.store(gain.to_bits(), Ordering::Relaxed);
    }

    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// The shared peak level after volume and before clamping. Each read enables recording for
/// `METER_HOLD` of audio.
#[derive(Clone, Debug, Default)]
pub struct Meter(Arc<MeterState>);

#[derive(Debug, Default)]
struct MeterState {
    /// The loudest sample's bits, as `record` keeps them.
    peak: AtomicU32,
    /// How many times the meter was read, which every output watches to know it is wanted.
    reads: AtomicU32,
}

impl Meter {
    /// The loudest absolute sample recorded since the last call, as a linear amplitude, and a
    /// fresh start for the next one. The outputs record for `METER_HOLD` of audio after each
    /// call, so after a longer gap it holds only the start of it.
    pub fn take(&self) -> f32 {
        self.0.reads.fetch_add(1, Ordering::Relaxed);
        f32::from_bits(self.0.peak.swap(0, Ordering::Relaxed))
    }

    /// How many times the meter was read so far, which moves on with every read.
    fn reads(&self) -> u32 {
        self.0.reads.load(Ordering::Relaxed)
    }

    /// Keeps the largest finite amplitude. Non-negative floats and their bit patterns sort
    /// in the same order.
    fn record(&self, sample: f32) {
        let bits = sample.abs().to_bits();
        // A plain load first, since a new loudest sample is rare once the meter has warmed up.
        if sample.is_finite() && bits > self.0.peak.load(Ordering::Relaxed) {
            self.0.peak.fetch_max(bits, Ordering::Relaxed);
        }
    }
}

/// The rate, channel count and cue generation each chunk publishes as it yields its first sample.
/// Zero tells the chain to pass through queue silence without processing it.
#[derive(Clone, Default)]
pub(crate) struct PublishedFormat(Arc<AtomicU64>);

impl PublishedFormat {
    pub(crate) fn publish(&self, rate: SampleRate, channels: ChannelCount, born: u32) {
        let word =
            u64::from(born as u16) << 48 | u64::from(rate.get()) << 16 | u64::from(channels.get());
        self.0.store(word, Ordering::Relaxed);
    }

    /// Marks the queue empty on the audio thread. The chain passes silence through until
    /// another chunk publishes its format.
    pub(crate) fn clear(&self) {
        self.0.store(0, Ordering::Relaxed);
    }
}

/// Which channel of its frame each sample a chain stage pulls belongs to, counted from the
/// format the playing chunk published. A change of format starts a new frame, and so does the
/// first chunk after the queue ran dry.
pub(crate) struct Frames {
    format: PublishedFormat,
    /// The word last read, so a change is noticed on the sample that brings it.
    seen: u64,
    /// The format and cue generation the stages last took up. A queue that runs dry and comes
    /// back in both keeps their state, so an underrun adds no click to its gap.
    taken: u64,
    channel: u16,
}

/// Where the sample just pulled sits in its frame.
pub(crate) struct Place {
    pub channel: u16,
    /// Whether this sample brought a format or cue generation other than the one last taken up,
    /// which the stage takes up before using it.
    pub changed: bool,
}

impl Frames {
    pub(crate) fn new(format: PublishedFormat) -> Self {
        Self {
            format,
            seen: 0,
            taken: 0,
            channel: 0,
        }
    }

    /// Pulls the next sample from `input` and places it in its frame. The place is `None` while
    /// no chunk has a format published, and the stage passes those samples through untouched.
    pub(crate) fn pull(
        &mut self,
        input: &mut impl Iterator<Item = f32>,
    ) -> Option<(f32, Option<Place>)> {
        let sample = input.next()?;
        // The chunk publishes during the pull, so the word is read after it.
        let word = self.format.0.load(Ordering::Relaxed);
        if word != self.seen {
            self.seen = word;
            self.channel = 0;
        }
        let channels = self.channels();
        if channels == 0 {
            return Some((sample, None));
        }
        let changed = word != self.taken;
        self.taken = word;

        let channel = self.channel;
        self.channel += 1;
        if self.channel >= channels {
            self.channel = 0;
        }
        Some((sample, Some(Place { channel, changed })))
    }

    pub(crate) fn rate(&self) -> u32 {
        (self.seen >> 16) as u32
    }

    pub(crate) fn channels(&self) -> u16 {
        self.seen as u16
    }
}

/// What sits between the queue and the device: the analyzer listening ahead of the equalizer,
/// then the equalizer and the volume ramp, with the spectrum tap and the meter listening at the
/// end. Every engine builds one and hands it to the output.
pub struct Chain {
    pub volume: Volume,
    /// Hears the music ahead of the equalizer for the equalizer screen, shared like `meter`.
    pub analyzer: Analyzer,
    pub equalizer: Equalizer,
    pub enhancer: SoundEnhancer,
    pub spectrum: Spectrum,
    pub meter: Meter,
}

impl Chain {
    /// `source` run through the equalizer and then the volume ramp, with the spectrum tap at the
    /// end, ready for the mixer. Every chunk queued on `source` publishes into `format`, and
    /// `clamped` holds it within full scale, for a device whose integer samples would wrap.
    /// `rate` is what the device runs at, which every chunk is resampled to before it is queued.
    pub(crate) fn apply<S: Source>(
        &self,
        source: S,
        format: PublishedFormat,
        rate: u32,
        clamped: bool,
    ) -> Chained<S> {
        Chained::new(source, self, format, SampleRate::new(rate), clamped)
    }
}

/// A player's queue run through its `Chain`: the probe hears it, the equalizer filters it and
/// the volume ramps it, then the tap and the meter hear it, and an integer device gets it held
/// within full scale. One frame count places every sample for all of them.
pub(crate) struct Chained<I> {
    input: I,
    frames: Frames,
    probe: Probe,
    equalizer: FilterStage,
    enhancer: SoundEnhancer,
    stage: EnhancerStage,
    pending: Option<Pending>,
    volume: Volume,
    tap: Tap,
    /// Whether the tap hears the samples from before the gain. It is read once per frame so
    /// every channel of a frame agrees.
    unscaled: bool,
    meter: Meter,
    /// Whether the frame under way feeds the meter, decided at its first sample.
    metering: bool,
    /// The meter's read count as last seen, and how many frames it is fed for since.
    meter_reads: u32,
    meter_left: u32,
    /// How many frames `METER_HOLD` lasts at the format playing.
    meter_hold: u32,
    /// Whether the output is held within full scale, for a device whose integer samples would
    /// wrap. The tap and the meter hear the sample before the clamp, so they still see the over.
    clamped: bool,
    /// The device's rate, reported while no chunk has played yet. rodio's empty queue reports a
    /// 48 kHz default, and the mixer then resamples the silence of a player that never plays,
    /// such as the idle local engine's, which takes a third of a core on a 44.1 kHz device.
    idle_rate: Option<SampleRate>,

    current: f32,
    target: f32,
    step: f32,
    frames_left: u32,
    ramp_frames: u32,
}

/// Stereo widening needs both samples before it can return the left one. A skip between
/// pulls can instead bring the first sample of the next track, which still needs processing.
enum Pending {
    Right(f32),
    Next(f32, Option<Place>),
}

impl<I: Source> Chained<I> {
    fn new(
        input: I,
        chain: &Chain,
        format: PublishedFormat,
        idle_rate: Option<SampleRate>,
        clamped: bool,
    ) -> Self {
        let gain = chain.volume.get();
        Self {
            input,
            frames: Frames::new(format),
            probe: chain.analyzer.probe(),
            equalizer: FilterStage::new(chain.equalizer.clone()),
            enhancer: chain.enhancer.clone(),
            stage: EnhancerStage::default(),
            pending: None,
            volume: chain.volume.clone(),
            tap: chain.spectrum.attach(),
            unscaled: false,
            meter: chain.meter.clone(),
            metering: false,
            meter_reads: chain.meter.reads(),
            meter_left: 0,
            meter_hold: 0,
            clamped,
            idle_rate,
            current: gain,
            target: gain,
            step: 0.0,
            frames_left: 0,
            ramp_frames: 1,
        }
    }

    /// Takes up a new format. Every stage learns it, and the ramp keeps its length in time.
    fn resync(&mut self) {
        let rate = self.frames.rate();
        let channels = self.frames.channels();
        self.equalizer.set_format(rate, channels);
        self.stage = EnhancerStage::default();
        self.probe.format(rate, channels);
        self.tap.format(rate, channels);
        self.ramp_frames = (RAMP.as_secs_f64() * rate as f64).round().max(1.0) as u32;
        self.frames_left = self.frames_left.min(self.ramp_frames);
        self.meter_hold = (METER_HOLD.as_secs_f64() * rate as f64) as u32;
        self.meter_left = self.meter_left.min(self.meter_hold);
    }

    /// Whether the frame starting now feeds the meter: for `METER_HOLD` after any read of it.
    fn metered(&mut self) -> bool {
        let reads = self.meter.reads();
        if reads != self.meter_reads {
            self.meter_reads = reads;
            self.meter_left = self.meter_hold;
        }
        let metered = self.meter_left > 0;
        self.meter_left = self.meter_left.saturating_sub(1);
        metered
    }

    /// Applies the frame's volume and reports the processed sample before any integer clamp.
    fn finish(&mut self, channel: u16, sample: f32) -> f32 {
        let output = sample * self.current;
        let heard = match self.unscaled {
            true => sample,
            false => output,
        };
        self.tap.push(channel, heard);
        if self.metering {
            self.meter.record(output);
        }
        match self.clamped {
            true => output.clamp(-1., FULL_SCALE),
            false => output,
        }
    }
}

impl<I: Source> Iterator for Chained<I> {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let (sample, place) = match self.pending.take() {
            Some(Pending::Right(right)) => return Some(self.finish(1, right)),
            Some(Pending::Next(sample, place)) => (sample, place),
            None => self.frames.pull(&mut self.input)?,
        };
        let Some(place) = place else {
            return Some(sample);
        };

        if place.changed {
            self.resync();
        }
        self.probe.hear(place.channel, sample);
        if place.channel == 0 {
            self.equalizer.begin();
            self.unscaled = self.tap.begin();
            self.metering = self.metered();
            let requested = self.volume.get().max(0.0);

            if requested.to_bits() != self.target.to_bits() {
                self.target = requested;
                self.frames_left = self.ramp_frames;
                self.step = (self.target - self.current) / self.ramp_frames as f32;
            }

            if self.frames_left > 0 {
                self.current += self.step;
                self.frames_left -= 1;

                if self.frames_left == 0 {
                    self.current = self.target;
                }
            }
        }

        let equalized = self.equalizer.process(usize::from(place.channel), sample);
        if place.channel != 0
            || !self
                .stage
                .begin(&self.enhancer, self.frames.rate(), self.frames.channels())
        {
            return Some(self.finish(place.channel, equalized));
        }
        if self.frames.channels() == 2
            && let Some((sample, next)) = self.frames.pull(&mut self.input)
        {
            if matches!(next, Some(Place { channel: 1, .. })) {
                self.probe.hear(1, sample);
                let right = self.equalizer.process(1, sample);
                let [left, right] = self.stage.stereo(equalized, right);
                self.pending = Some(Pending::Right(right));
                return Some(self.finish(0, left));
            }
            self.pending = Some(Pending::Next(sample, next));
        }
        let mono = self.stage.mono(equalized);
        Some(self.finish(0, mono))
    }
}

impl<I: Source> Source for Chained<I> {
    fn current_span_len(&self) -> Option<usize> {
        self.input
            .current_span_len()
            .map(|len| len.saturating_add(usize::from(self.pending.is_some())))
    }

    fn channels(&self) -> NonZero<u16> {
        self.input.channels()
    }

    fn sample_rate(&self) -> NonZero<u32> {
        match self.idle_rate {
            Some(rate) if self.frames.rate() == 0 => rate,
            _ => self.input.sample_rate(),
        }
    }

    fn total_duration(&self) -> Option<Duration> {
        self.input.total_duration()
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        self.input.try_seek(position)?;
        self.equalizer.reset();
        self.stage = EnhancerStage::default();
        self.pending = None;
        Ok(())
    }
}

pub struct Trimmed<I> {
    input: I,
    head: u64,
    body: Option<u64>,
    emitted: u64,
    primed: bool,
    rate: u64,
    channels: u64,
}

impl<I: Source> Trimmed<I> {
    pub fn new(input: I, skip: Duration, take: Option<Duration>) -> Self {
        let rate = input.sample_rate().get() as u64;
        let channels = input.channels().get() as u64;

        Self {
            head: whole_frames(skip, rate, channels),
            body: take.map(|take| whole_frames(take, rate, channels)),
            emitted: 0,
            primed: false,
            rate,
            channels,
            input,
        }
    }

    fn offset(&self) -> Duration {
        self.playing_time(self.head)
    }

    /// How long `samples` play for.
    fn playing_time(&self, samples: u64) -> Duration {
        Duration::from_secs_f64(samples as f64 / (self.rate * self.channels) as f64)
    }
}

impl<I: Source> Iterator for Trimmed<I> {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if !self.primed {
            self.primed = true;
            for _ in 0..self.head {
                self.input.next()?;
            }
        }
        if self.body.is_some_and(|body| self.emitted >= body) {
            return None;
        }

        let sample = self.input.next()?;
        self.emitted += 1;
        Some(sample)
    }
}

impl<I: Source> Source for Trimmed<I> {
    fn current_span_len(&self) -> Option<usize> {
        self.input.current_span_len()
    }

    fn channels(&self) -> NonZero<u16> {
        self.input.channels()
    }

    fn sample_rate(&self) -> NonZero<u32> {
        self.input.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        match self.body {
            Some(body) => Some(self.playing_time(body)),
            None => self
                .input
                .total_duration()
                .map(|whole| whole.saturating_sub(self.offset())),
        }
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        self.input.try_seek(position + self.offset())?;
        self.primed = true;
        self.emitted = whole_frames(position, self.rate, self.channels);
        Ok(())
    }
}

/// The samples `span` covers at `rate` frames a second, rounded to whole frames, so a cut never
/// lands between the channels of one frame and swaps them for the rest of the track.
fn whole_frames(span: Duration, rate: u64, channels: u64) -> u64 {
    (span.as_secs_f64() * rate as f64).round() as u64 * channels
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::equalizer::{Curve, EqualizerWriter};
    use rodio::buffer::SamplesBuffer;

    fn chain() -> Chain {
        Chain {
            volume: Volume::new(1.),
            analyzer: Analyzer::default(),
            equalizer: EqualizerWriter::new(false, Curve::bands(&[])).reader(),
            enhancer: SoundEnhancer::default(),
            spectrum: Spectrum::new(),
            meter: Meter::default(),
        }
    }

    fn play(chain: &Chain, rate: u32, channels: u16, data: Vec<f32>) -> impl Source {
        let format = PublishedFormat::default();
        let rate = SampleRate::new(rate).unwrap();
        let channels = ChannelCount::new(channels).unwrap();
        format.publish(rate, channels, 1);
        chain.apply(
            SamplesBuffer::new(channels, rate, data),
            format,
            rate.get(),
            false,
        )
    }

    /// Music 1.7.2's output for a left impulse, silence and deterministic noise at every
    /// slider tick. The digest covers all 860,160 little-endian float samples in playback order.
    #[test]
    fn every_enhancer_tick_matches_the_reference() {
        use ring::digest::{Context, SHA256};

        let chain = chain();
        let mut digest = Context::new(&SHA256);
        for rate in [
            8000, 11025, 16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000, 176400, 192000,
            352800, 384000,
        ] {
            for channels in 1..=2 {
                let mut seed = 879431_u32;
                let samples: Vec<_> = (0..4096 * channels)
                    .map(|index| {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        match index {
                            0 => 1.,
                            i if i < 512 * channels => 0.,
                            _ => seed as i32 as f32 / 8589934592.,
                        }
                    })
                    .collect();
                for amount in SoundEnhancer::STEPS {
                    chain.enhancer.set(true, amount);
                    for sample in play(&chain, rate, channels, samples.clone()) {
                        digest.update(&sample.to_le_bytes());
                    }
                }
            }
        }
        assert_eq!(
            digest.finish().as_ref(),
            &[
                0xca, 0xf4, 0x25, 0xd1, 0x9a, 0xb0, 0x75, 0xae, 0x24, 0x33, 0x42, 0xfd, 0xce, 0x37,
                0x28, 0x56, 0x44, 0xe1, 0x56, 0x4a, 0xd5, 0xf9, 0xa6, 0x80, 0x79, 0xe0, 0x3c, 0x49,
                0xf6, 0x3f, 0x1f, 0xb4,
            ]
        );
    }

    #[test]
    fn switching_off_between_channels_finishes_the_pair_and_clears_the_tail() {
        let chain = chain();
        chain.enhancer.set(true, 255);
        let mut output = play(&chain, 44_100, 2, vec![1., 0., 0.25, -0.5, 0., 0.]);
        assert_eq!(output.next(), Some(2.4268599));
        chain.enhancer.set(false, 255);
        assert_eq!(output.next(), Some(-1.0052326));
        assert_eq!(output.next(), Some(0.25));
        assert_eq!(output.next(), Some(-0.5));
        chain.enhancer.set(true, 255);
        assert_eq!(output.collect::<Vec<_>>(), [0., 0.]);
    }

    #[test]
    fn enhancer_filters_mono_and_leaves_surround_untouched() {
        let chain = chain();
        chain.enhancer.set(true, 127);
        let samples = [1., 0., 0., 0., 0., 0.];
        let mono = play(&chain, 96_000, 1, samples.to_vec());
        let stereo = play(
            &chain,
            96_000,
            2,
            samples.iter().flat_map(|s| [*s; 2]).collect(),
        );
        let mono: Vec<_> = mono.collect();
        assert_ne!(mono, samples);
        assert_eq!(
            stereo.collect::<Vec<_>>(),
            mono.iter().flat_map(|s| [*s; 2]).collect::<Vec<_>>()
        );
        assert_eq!(
            play(&chain, 96_000, 6, samples.to_vec()).collect::<Vec<_>>(),
            samples
        );
    }
}
