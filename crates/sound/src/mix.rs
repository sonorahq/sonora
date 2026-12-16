//! Sample-level helpers for one track running into the next. Nothing here knows a track or a
//! decoder: the engine hands over interleaved samples and the gain curve to apply to them.

use ardftsrc::RealtimeResampler;

/// Brings one track's interleaved samples to another track's channel count and rate, kept across
/// chunks so a resampled overlap runs as one stream with no seam at each chunk.
pub struct Converter {
    from_channels: u16,
    to_channels: u16,
    /// The rate written into `resampler`, which converts it to the target rate.
    from_rate: u32,
    /// `None` when both rates match and only the channel layout changes.
    resampler: Option<RealtimeResampler>,
    /// Converted samples not handed out yet. A resampler holds some back, so a chunk at another
    /// rate can come out shorter than it went in; keeping the rest makes the next one whole.
    pending: Vec<f32>,
}

impl Converter {
    /// Converts `channels` at `rate` into `target_channels` at `target_rate`, or returns `None`
    /// for a channel layout this cannot map.
    pub fn new(channels: u16, rate: u32, target_channels: u16, target_rate: u32) -> Option<Self> {
        let mappable =
            channels == target_channels || matches!((channels, target_channels), (1, 2) | (2, 1));
        if !mappable {
            return None;
        }
        let resampler = match rate == target_rate {
            true => None,
            false => {
                let config = ardftsrc::PRESET_GOOD
                    .with_input_rate(rate as usize)
                    .with_output_rate(target_rate as usize)
                    .with_channels(usize::from(target_channels).max(1));
                Some(RealtimeResampler::new(config).ok()?)
            }
        };
        Some(Self {
            from_channels: channels,
            to_channels: target_channels,
            from_rate: rate,
            resampler,
            pending: Vec::new(),
        })
    }

    /// Converts one chunk and hands out up to `wanted` samples, taking them from what earlier
    /// chunks left over first. A resampler holds some back, so fewer can come out than were
    /// asked for; [`finish`](Self::finish) lets the rest out.
    pub fn convert(&mut self, samples: &[f32], wanted: usize) -> Vec<f32> {
        let mapped = spread(samples, self.from_channels, self.to_channels);
        match &mut self.resampler {
            Some(resampler) => {
                let channels = usize::from(self.to_channels).max(1);
                let written = resampler.write_span(
                    self.from_rate as usize,
                    channels,
                    mapped.iter().map(|&sample| f64::from(sample)),
                );
                if let Err(error) = written {
                    log::error!("mix: cannot resample an overlap: {error}");
                    resampler.reset();
                } else {
                    while let Some(span) = resampler.read_span(1024) {
                        self.pending.extend(span.map(|sample| sample as f32));
                    }
                }
            }
            None => self.pending.extend(mapped),
        }
        let taken = wanted.min(self.pending.len());
        self.pending.drain(..taken).collect()
    }

    /// Lets out what the resampler still holds, for the last chunk of the overlap.
    pub fn finish(&mut self) -> Vec<f32> {
        if let Some(resampler) = &mut self.resampler {
            if let Err(error) = resampler.finalize() {
                log::error!("mix: cannot flush an overlap: {error}");
                resampler.reset();
            }
            while let Some(span) = resampler.read_span(1024) {
                self.pending.extend(span.map(|sample| sample as f32));
            }
        }
        std::mem::take(&mut self.pending)
    }
}

/// `samples` at `channels` laid out at `wanted`, which is the same count, mono widened to
/// stereo, or stereo averaged down to mono.
fn spread(samples: &[f32], channels: u16, wanted: u16) -> Vec<f32> {
    match (channels, wanted) {
        (from, to) if from == to => samples.to_vec(),
        (1, 2) => samples
            .iter()
            .flat_map(|sample| [*sample, *sample])
            .collect(),
        (2, 1) => samples
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| (pair[0] + pair[1]) * 0.5)
            .collect(),
        _ => Vec::new(),
    }
}

/// Mixes `outgoing` under `incoming`, both interleaved, as frame `done` of the `frames` the
/// overlap lasts. The outgoing sound takes an equal-power fade-out and the incoming sound the
/// matching fade-in, so the pair holds its level through the whole overlap. Either side may run
/// out early and counts as silence from there: the gain keeps moving either way.
pub fn overlap(
    incoming: &mut [f32],
    outgoing: &[f32],
    done: usize,
    frames: usize,
    channels: usize,
) {
    let channels = channels.max(1);
    for (index, into) in incoming.iter_mut().enumerate() {
        let frame = done + index / channels;
        let time = (frame.min(frames) as f32 / frames.max(1) as f32) * std::f32::consts::FRAC_PI_2;
        let from = outgoing.get(index).copied().unwrap_or(0.);
        *into = *into * time.sin() + from * time.cos();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_overlap_hands_the_level_from_one_track_to_the_other() {
        // the outgoing track alone at the start
        let mut incoming = vec![0., 0.];
        overlap(&mut incoming, &[1., 1.], 0, 4, 2);
        assert!((incoming[0] - 1.).abs() < 0.001);

        // equal power at the middle: the incoming track is at sqrt(2)/2
        let mut incoming = vec![1., 1.];
        overlap(&mut incoming, &[0., 0.], 2, 4, 2);
        assert!((incoming[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.001);

        // the incoming track alone at the end
        let mut incoming = vec![1., 1.];
        overlap(&mut incoming, &[0., 0.], 4, 4, 2);
        assert!((incoming[0] - 1.).abs() < 0.001);
    }

    #[test]
    fn an_overlap_that_runs_out_on_one_side_keeps_moving_the_gain() {
        let mut incoming = vec![1.; 8];
        overlap(&mut incoming, &[], 0, 4, 2);
        assert!(incoming[0] < 0.001);
        assert!(incoming[7] > 0.9, "the incoming track keeps fading in");
    }

    #[test]
    fn converting_keeps_the_channel_layout() {
        let mut same = Converter::new(2, 44_100, 2, 44_100).expect("stereo to stereo");
        assert_eq!(same.convert(&[1., 2.], 2), vec![1., 2.]);

        let mut down = Converter::new(2, 44_100, 1, 44_100).expect("stereo to mono");
        assert_eq!(down.convert(&[1., 2.], 1), vec![1.5]);

        let mut up = Converter::new(1, 44_100, 2, 44_100).expect("mono to stereo");
        assert_eq!(up.convert(&[1., 2.], 4), vec![1., 1., 2., 2.]);

        assert!(Converter::new(2, 44_100, 3, 44_100).is_none());
    }

    #[test]
    fn a_converted_overlap_keeps_its_length() {
        let mono = vec![0.; 44_100];
        let mut converter = Converter::new(1, 44_100, 1, 48_000).expect("the rate converts");
        let mut converted = converter.convert(&mono, 48_000);
        converted.extend(converter.finish());
        assert!((converted.len() as f64 - 48_000.).abs() < 1000.);
    }
}
