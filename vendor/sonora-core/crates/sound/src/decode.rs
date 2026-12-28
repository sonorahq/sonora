//! The decoders the engine's audio thread pulls samples from.
//!
//! Generic code is compiled in the crate that names its types, at that crate's optimisation
//! level. Providers live in crates built without the sound path's optimisations, so a decoder over
//! a provider's own reader type would decode every sample in an unoptimised loop. [`Media`] puts
//! any reader behind one type instead, and [`Decoded`] holds the decoder over it, so the decoder
//! and the loop that drains it are compiled here, whoever opened them.

use std::io::{self, IoSliceMut, Read, Seek, SeekFrom};
use std::ops::RangeInclusive;
use std::time::Duration;

use rodio::Source;
use rodio::decoder::DecoderBuilder;
use rodio::source::SeekError;
use symphonia::core::codecs::audio::AudioCodecParameters;
use symphonia::core::codecs::audio::well_known::{
    CODEC_ID_AAC, CODEC_ID_ALAC, CODEC_ID_FLAC, CODEC_ID_MP3, CODEC_ID_OPUS, CODEC_ID_PCM_MULAW,
    CODEC_ID_PCM_S32LE, CODEC_ID_VORBIS,
};

use crate::aac::Aac;
use crate::audio::Trimmed;
use crate::opus::Opus;

/// The sample rates that play. The resampler takes memory by the ratio between a track's rate and the
/// device's, and a header can claim one sample a second.
const RATES: RangeInclusive<u32> = 2_000..=768_000;

/// The most channels that play, more than any surround layout has.
const MOST_CHANNELS: u16 = 32;

/// A provider's reader, put behind one type so the decoder over it is the same type for every
/// provider. Every read and seek goes straight through to the reader.
pub struct Media(Box<dyn Readable>);

/// What a decoder reads from.
trait Readable: Read + Seek + Send + Sync {}

impl<T: Read + Seek + Send + Sync> Readable for T {}

impl Media {
    pub fn new(reader: impl Read + Seek + Send + Sync + 'static) -> Self {
        Self(Box::new(reader))
    }
}

impl Read for Media {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }

    fn read_vectored(&mut self, bufs: &mut [IoSliceMut<'_>]) -> io::Result<usize> {
        self.0.read_vectored(bufs)
    }

    fn read_to_end(&mut self, buf: &mut Vec<u8>) -> io::Result<usize> {
        self.0.read_to_end(buf)
    }

    fn read_to_string(&mut self, buf: &mut String) -> io::Result<usize> {
        self.0.read_to_string(buf)
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.0.read_exact(buf)
    }
}

impl Seek for Media {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        self.0.stream_position()
    }

    fn seek_relative(&mut self, offset: i64) -> io::Result<()> {
        self.0.seek_relative(offset)
    }
}

/// A rodio decoder builder with Sonora's own AAC and Opus decoders in place of the ones rodio
/// brings. Every track a provider decodes is opened through it.
pub fn builder() -> DecoderBuilder<Media> {
    rodio::Decoder::builder()
        .with_symphonia_decoder::<Aac>()
        .with_symphonia_decoder::<Opus>()
}

/// The codec a stream is in, with the bits per sample of a lossless one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Flac { depth: u8 },
    Alac { depth: u8 },
    Pcm { depth: u8 },
    Aac,
    Vorbis,
    Mp3,
    Opus,
}

impl Codec {
    /// The codec a decoder was opened for. `None` for one not listed here, and for a lossless
    /// stream that does not say its bit depth.
    fn of(params: &AudioCodecParameters) -> Option<Self> {
        let depth = || u8::try_from(params.bits_per_coded_sample.or(params.bits_per_sample)?).ok();
        Some(match params.codec {
            CODEC_ID_FLAC => Self::Flac { depth: depth()? },
            // only the cookie an ALAC stream opens with names its depth, in its sixth byte
            CODEC_ID_ALAC => Self::Alac {
                depth: *params.extra_data.as_deref()?.get(5)?,
            },
            CODEC_ID_AAC => Self::Aac,
            CODEC_ID_VORBIS => Self::Vorbis,
            CODEC_ID_MP3 => Self::Mp3,
            CODEC_ID_OPUS => Self::Opus,
            codec if (CODEC_ID_PCM_S32LE..=CODEC_ID_PCM_MULAW).contains(&codec) => {
                Self::Pcm { depth: depth()? }
            }
            _ => return None,
        })
    }
}

/// A track's decoder as the engine plays it: every sample the decoder yields, or the part of
/// them an MP4 edit list says should be heard.
pub struct Decoded {
    inner: Inner,
    codec: Option<Codec>,
}

enum Inner {
    Whole(rodio::Decoder<'static, Media>),
    Trimmed(Trimmed<rodio::Decoder<'static, Media>>),
}

impl Decoded {
    /// Every sample `decoder` yields.
    pub fn new(decoder: rodio::Decoder<'static, Media>) -> Self {
        Self {
            codec: decoder.codec_params().and_then(Codec::of),
            inner: Inner::Whole(decoder),
        }
    }

    /// The samples of `decoder` from `skip` on, and only the `take` that follow when it is
    /// given, as [`Trimmed`] cuts them.
    pub fn trimmed(
        decoder: rodio::Decoder<'static, Media>,
        skip: Duration,
        take: Option<Duration>,
    ) -> Self {
        Self {
            codec: decoder.codec_params().and_then(Codec::of),
            inner: Inner::Trimmed(Trimmed::new(decoder, skip, take)),
        }
    }

    /// The codec the stream itself turned out to be in, when it is one Sonora names.
    pub fn codec(&self) -> Option<Codec> {
        self.codec
    }

    pub fn channels(&self) -> u16 {
        match &self.inner {
            Inner::Whole(decoder) => decoder.channels().get(),
            Inner::Trimmed(trimmed) => trimmed.channels().get(),
        }
    }

    pub fn sample_rate(&self) -> u32 {
        match &self.inner {
            Inner::Whole(decoder) => decoder.sample_rate().get(),
            Inner::Trimmed(trimmed) => trimmed.sample_rate().get(),
        }
    }

    /// Whether the format the file claims is one that can be played at all.
    pub fn is_playable(&self) -> bool {
        RATES.contains(&self.sample_rate()) && self.channels() <= MOST_CHANNELS
    }

    pub fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        match &mut self.inner {
            Inner::Whole(decoder) => decoder.try_seek(position),
            Inner::Trimmed(trimmed) => trimmed.try_seek(position),
        }
    }

    /// Pulls up to `wanted` samples onto the end of `samples`, each multiplied by `gain`, and
    /// hands the buffer back. Fewer than `wanted` means the track ended.
    pub fn take(&mut self, wanted: usize, gain: f32, samples: Vec<f32>) -> Vec<f32> {
        match &mut self.inner {
            Inner::Whole(decoder) => fill(decoder, wanted, gain, samples),
            Inner::Trimmed(trimmed) => fill(trimmed, wanted, gain, samples),
        }
    }
}

/// [`Decoded::take`] for one kind of source.
fn fill(source: &mut impl Source, wanted: usize, gain: f32, mut samples: Vec<f32>) -> Vec<f32> {
    for sample in source.by_ref().take(wanted) {
        samples.push(sample * gain);
    }
    samples
}

#[cfg(test)]
mod tests {
    use symphonia::core::codecs::audio::well_known::CODEC_ID_PCM_S24LE;

    use super::*;

    #[test]
    fn a_lossless_codec_comes_with_its_bit_depth() {
        let mut alac = AudioCodecParameters::new();
        alac.for_codec(CODEC_ID_ALAC);
        assert_eq!(Codec::of(&alac), None, "no cookie");
        let cookie = [0, 0, 16, 0, 0, 24, 40, 10, 14, 2, 0, 255];
        alac.with_extra_data(Box::new(cookie));
        assert_eq!(Codec::of(&alac), Some(Codec::Alac { depth: 24 }));

        let mut pcm = AudioCodecParameters::new();
        pcm.for_codec(CODEC_ID_PCM_S24LE).with_bits_per_sample(24);
        assert_eq!(Codec::of(&pcm), Some(Codec::Pcm { depth: 24 }));
    }

    /// A header that claims one sample a second made the resampler ask for gigabytes, which ends the
    /// app.
    #[test]
    fn a_file_that_claims_an_absurd_rate_is_not_playable() {
        let playable = |rate: u32| {
            let samples = [0u8; 4_000];
            let mut file = Vec::new();
            file.extend_from_slice(b"RIFF");
            file.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
            file.extend_from_slice(b"WAVEfmt ");
            file.extend_from_slice(&16u32.to_le_bytes());
            file.extend_from_slice(&1u16.to_le_bytes());
            file.extend_from_slice(&1u16.to_le_bytes());
            file.extend_from_slice(&rate.to_le_bytes());
            file.extend_from_slice(&rate.saturating_mul(2).to_le_bytes());
            file.extend_from_slice(&2u16.to_le_bytes());
            file.extend_from_slice(&16u16.to_le_bytes());
            file.extend_from_slice(b"data");
            file.extend_from_slice(&(samples.len() as u32).to_le_bytes());
            file.extend_from_slice(&samples);
            let decoder = builder()
                .with_data(Media::new(io::Cursor::new(file)))
                .build()
                .expect("a wav file");
            Decoded::new(decoder).is_playable()
        };
        assert!(playable(8_000) && playable(44_100) && playable(192_000));
        assert!(!playable(1) && !playable(268_435_399));
    }
}
