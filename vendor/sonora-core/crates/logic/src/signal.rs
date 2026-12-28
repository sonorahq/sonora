//! The signal path from the track to the device, and everything on it that keeps what leaves Sonora
//! from being the decoded track bit for bit.

use music::output::{DeviceInfo, Sample};
use music::{Normalisation, TrackSignal};

/// How many bits of a sample the 32-bit floats Sonora works in carry.
pub const FLOAT_BITS: u8 = 24;

/// What happens to the sound on its way out, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct SignalPath {
    /// What the engine knows about the track playing: how it is encoded, what it decodes to and
    /// how it is normalised. `None` until the engine has opened it.
    pub track: Option<TrackSignal>,
    /// The equalizer, while it is on.
    pub equalizer: Option<Equalizing>,
    /// The volume as the slider shows it, from 0 to 1.
    pub level: f32,
    /// The gain the volume applies, 1 at full volume.
    pub volume: f32,
    /// The stream Sonora plays into, which every track is resampled to, with what the sound
    /// server says of the sink it plays on. `None` while none is open.
    pub stream: Option<DeviceInfo>,
}

/// What the equalizer does while on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Equalizing {
    pub preamp_db: f64,
    /// Whether its filters leave every sample untouched at the rate that plays.
    pub passes_through: bool,
}

/// Something Sonora does that changes the samples it decoded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    /// The track carries more bits than the floats Sonora works in, so they are rounded.
    Rounded {
        from: u8,
    },
    /// The engine plays the track to the system's output by itself, as Soloist does, so what
    /// happens to the sound after it is not Sonora's to tell.
    Direct,
    /// A fixed normalisation gain, in decibels.
    Normalised(f32),
    /// Sonora's resampler, for a track at another rate than the stream.
    Resampled {
        from: u32,
        to: u32,
    },
    Equalized,
    /// The volume's gain as a factor.
    Volume(f32),
    Remixed {
        from: u16,
        to: u16,
    },
    /// The device takes fewer bits than the track carries, or integers for a track that has
    /// no bit depth of its own. `from` is the bits Sonora carries, `None` for such a track.
    Requantized {
        from: Option<u8>,
        to: u8,
    },
}

impl SignalPath {
    /// Everything that keeps what leaves Sonora from being the decoded track bit for bit, in
    /// the order it happens. Empty means bit-perfect from Sonora.
    pub fn changes(&self) -> Vec<Change> {
        if self.direct() {
            return vec![Change::Direct];
        }
        let mut changes = Vec::new();
        let bits = self
            .track
            .as_ref()
            .and_then(|track| track.encoding?.depth());
        if let Some(from) = bits.filter(|bits| *bits > FLOAT_BITS) {
            changes.push(Change::Rounded { from });
        }
        if let Some(Normalisation::Gain(db)) = self.track.as_ref().map(|track| track.normalisation)
            && db != 0.
        {
            changes.push(Change::Normalised(db));
        }
        if let Some((from, to)) = self.resampled() {
            changes.push(Change::Resampled { from, to });
        }
        if self
            .equalizer
            .is_some_and(|eq| eq.preamp_db != 0. || !eq.passes_through)
        {
            changes.push(Change::Equalized);
        }
        if self.volume != 1. {
            changes.push(Change::Volume(self.volume));
        }
        if let (Some(track), Some(stream)) = (&self.track, &self.stream) {
            if track.channels != stream.format.channels {
                changes.push(Change::Remixed {
                    from: track.channels,
                    to: stream.format.channels,
                });
            }
            if let Sample::Integer(to) = stream.format.sample
                && bits.is_none_or(|bits| bits.min(FLOAT_BITS) > to)
            {
                changes.push(Change::Requantized {
                    from: bits.map(|bits| bits.min(FLOAT_BITS)),
                    to,
                });
            }
        }
        changes
    }

    /// Whether the engine plays the track past Sonora's own sound path, straight to the system.
    /// The equalizer and the stream are left out of such a path.
    pub fn direct(&self) -> bool {
        self.track.as_ref().is_some_and(|track| track.direct)
    }

    /// The track's rate and the stream's, when Sonora resamples one to the other.
    pub fn resampled(&self) -> Option<(u32, u32)> {
        let (from, to) = (self.track.as_ref()?.rate, self.stream.as_ref()?.format.rate);
        (from != to).then_some((from, to))
    }

    /// The rate the sound server runs the sink at when it differs from the stream's, so it
    /// resamples again. `None` when it is the same or nothing says.
    pub fn server_rate(&self) -> Option<u32> {
        let stream = self.stream.as_ref()?;
        let sink = stream.sink.as_ref()?.format?;
        (sink.rate != stream.format.rate).then_some(sink.rate)
    }
}
