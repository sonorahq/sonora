//! PCM WAV framing for the server's capture output: a 48 kHz stereo 16-bit stream with a
//! linear byte-to-time relationship, so an HTTP range maps straight onto a playback position and
//! an `open(at)` seek on the engine.
//!
//! A frame is 4 bytes (two 16-bit channels), so 192,000 bytes stand for one second. A track of
//! known length is advertised with exactly that many data bytes: when the decoder yields fewer
//! samples than the metadata promised, the stream pads with silence, and when it yields more the
//! excess is dropped, because a `Content-Length` that disagrees with the body breaks HTTP.

use std::time::Duration;

/// Samples per second the capture output always publishes.
pub const RATE: u32 = 48_000;
/// Channels in every captured frame.
pub const CHANNELS: u16 = 2;
/// Bytes in one frame: two channels of 16-bit little-endian samples.
pub const FRAME_BYTES: u64 = 4;
/// The fixed RIFF header in front of the data chunk.
pub const HEADER_LEN: u64 = 44;
/// The most a 32-bit RIFF size field can name, about 6.2 hours at this rate.
pub const MAX_DATA_BYTES: u64 = u32::MAX as u64 - HEADER_LEN;

/// The data bytes that represent `duration` of audio, rounded to whole frames.
pub fn data_len(duration: Duration) -> u64 {
    let frames = (duration.as_secs_f64() * f64::from(RATE)).round() as u64;
    (frames * FRAME_BYTES).min(MAX_DATA_BYTES)
}

/// The 44-byte RIFF/WAVE header announcing `data_len` bytes of 48 kHz stereo PCM16.
pub fn header(data_len: u64) -> [u8; 44] {
    let data_len = data_len.min(MAX_DATA_BYTES);
    let riff_len = u32::try_from(data_len + 36).unwrap_or(u32::MAX);
    let data_len = data_len as u32;
    let mut header = [0u8; 44];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&riff_len.to_le_bytes());
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    header[22..24].copy_from_slice(&CHANNELS.to_le_bytes());
    header[24..28].copy_from_slice(&RATE.to_le_bytes());
    header[28..32].copy_from_slice(&(RATE * u32::from(CHANNELS) * 2).to_le_bytes());
    header[32..34].copy_from_slice(&(CHANNELS * 2).to_le_bytes());
    header[34..36].copy_from_slice(&16u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_len.to_le_bytes());
    header
}

/// Encodes interleaved f32 samples (clipped to full scale) as little-endian 16-bit PCM appended
/// to `out`, returning how many samples were written.
pub fn encode(samples: &[f32], out: &mut Vec<u8>) -> usize {
    out.reserve(samples.len() * 2);
    for sample in samples {
        let scaled = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&scaled.to_le_bytes());
    }
    samples.len()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{FRAME_BYTES, RATE, data_len, encode, header};

    #[test]
    fn header_names_a_wave_file() {
        let header = header(1_920);
        assert_eq!(&header[0..4], b"RIFF");
        assert_eq!(&header[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes([header[22], header[23]]), 2);
        assert_eq!(u16::from_le_bytes([header[34], header[35]]), 16);
        assert_eq!(&header[36..40], b"data");
        assert_eq!(
            u32::from_le_bytes(header[40..44].try_into().unwrap()),
            1_920
        );
        assert_eq!(
            u32::from_le_bytes(header[4..8].try_into().unwrap()),
            1_920 + 36
        );
    }

    #[test]
    fn pcm_encodes_clipped_little_endian() {
        let mut out = Vec::new();
        encode(&[0.0, 1.0, -1.0, 2.0], &mut out);
        assert_eq!(out, [0x00, 0x00, 0xFF, 0x7F, 0x01, 0x80, 0xFF, 0x7F]);
    }

    #[test]
    fn data_length_follows_the_clock() {
        assert_eq!(
            data_len(Duration::from_secs(1)),
            u64::from(RATE) * FRAME_BYTES
        );
        assert_eq!(data_len(Duration::ZERO), 0);
    }
}
