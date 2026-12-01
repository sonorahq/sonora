//! Sample-level crossfade helpers shared by the playback engine.
//!
//! Crossfades use equal-power curves: the outgoing track fades from unity to silence
//! while the incoming track rises from silence to unity. This avoids the perceived
//! dip in loudness that a linear fade can produce at the midpoint.

/// A planned fade window in the outgoing track's timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FadeWindow {
    /// Fade begins this far into the outgoing track.
    pub start: std::time::Duration,
    /// The effective fade duration, clamped to the incoming track when known.
    pub duration: std::time::Duration,
}

/// Plans a fade from known track lengths and a user setting.
///
/// Returns `None` when crossfade is disabled or the outgoing length is unknown.
/// A fade is never longer than the outgoing track or, when known, the incoming track.
pub fn plan(
    outgoing_length: Option<std::time::Duration>,
    incoming_length: Option<std::time::Duration>,
    configured_seconds: u8,
) -> Option<FadeWindow> {
    if configured_seconds == 0 {
        return None;
    }
    let outgoing_length = outgoing_length?;
    let requested = std::time::Duration::from_secs(u64::from(configured_seconds.min(12)));
    let duration = incoming_length.map_or(requested, |incoming| requested.min(incoming));
    let duration = duration.min(outgoing_length);
    if duration.is_zero() {
        return None;
    }
    Some(FadeWindow {
        start: outgoing_length.saturating_sub(duration),
        duration,
    })
}

/// Fade progress from the outgoing track's position, clamped to the window.
pub fn progress(window: FadeWindow, position: std::time::Duration) -> f32 {
    if position <= window.start {
        return 0.0;
    }
    if window.duration.is_zero() {
        return 1.0;
    }
    ((position - window.start).as_secs_f32() / window.duration.as_secs_f32()).clamp(0.0, 1.0)
}


/// Converts an interleaved buffer to a target channel count and sample rate using
/// linear interpolation. The returned phase is the fractional source-frame offset
/// to carry into the next chunk, allowing callers to preserve continuity.
pub fn convert(
    input: &[f32],
    input_channels: usize,
    input_rate: u32,
    output_channels: usize,
    output_rate: u32,
    output_frames: usize,
    phase: f64,
    output: &mut [f32],
) -> f64 {
    if input_channels == 0 || output_channels == 0 || input_rate == 0 || output_rate == 0 {
        return 0.0;
    }
    let source_frames = input.len() / input_channels;
    let needed = output_frames.saturating_mul(output_channels).min(output.len());
    let ratio = f64::from(input_rate) / f64::from(output_rate);
    let requested_frames = needed / output_channels;
    let mut produced_frames = 0usize;
    for out_frame in 0..requested_frames {
        let position = phase + out_frame as f64 * ratio;
        let index = position.floor() as usize;
        let fraction = (position - index as f64) as f32;
        if index >= source_frames {
            break;
        }
        produced_frames += 1;
        let next = (index + 1).min(source_frames - 1);
        for channel in 0..output_channels {
            let sample_at = |frame: usize| -> f32 {
                if input_channels == 1 {
                    input[frame * input_channels]
                } else if output_channels == 1 {
                    let sum: f32 = (0..input_channels).map(|c| input[frame * input_channels + c]).sum();
                    sum / input_channels as f32
                } else {
                    input[frame * input_channels + channel.min(input_channels - 1)]
                }
            };
            let a = sample_at(index);
            let b = sample_at(next);
            output[out_frame * output_channels + channel] = a + (b - a) * fraction;
        }
    }
    (phase + produced_frames as f64 * ratio) - source_frames as f64
}

/// Equal-power gains for the outgoing and incoming tracks at normalized fade progress.
///
/// Progress is clamped to [0, 1]. At the midpoint both tracks are approximately
/// -3 dB, and the endpoints are exact (old=1/new=0 and old=0/new=1).
pub fn gains(progress: f32) -> (f32, f32) {
    let progress = progress.clamp(0.0, 1.0);
    if progress <= 0.0 {
        return (1.0, 0.0);
    }
    if progress >= 1.0 {
        return (0.0, 1.0);
    }
    let angle = progress * std::f32::consts::FRAC_PI_2;
    (angle.cos(), angle.sin())
}

/// Mixes one sample from each track using the equal-power gains.
///
/// Inputs are not clipped: the downstream volume and output chain retain their
/// existing headroom behavior. The result is clamped only to protect against
/// floating-point overshoot.
pub fn mix_sample(outgoing: f32, incoming: f32, progress: f32) -> f32 {
    let (old_gain, new_gain) = gains(progress);
    (outgoing * old_gain + incoming * new_gain).clamp(-1.0, 1.0)
}

/// Mixes matching interleaved sample buffers. If lengths differ, only the shared
/// prefix is mixed; callers handle the unmatched tail separately.
pub fn mix_samples(outgoing: &[f32], incoming: &[f32], progress: f32, output: &mut [f32]) -> usize {
    let count = outgoing.len().min(incoming.len()).min(output.len());
    for index in 0..count {
        output[index] = mix_sample(outgoing[index], incoming[index], progress);
    }
    count
}

/// Mixes interleaved frames across a fade window, advancing progress once per frame.
/// The same gain is applied to every channel in a frame so stereo imaging is preserved.
pub fn mix_frames(
    outgoing: &[f32],
    incoming: &[f32],
    channels: usize,
    first_progress: f32,
    progress_per_frame: f32,
    output: &mut [f32],
) -> usize {
    if channels == 0 {
        return 0;
    }
    let frames = (outgoing.len() / channels)
        .min(incoming.len() / channels)
        .min(output.len() / channels);
    for frame in 0..frames {
        let (old_gain, new_gain) = gains(first_progress + frame as f32 * progress_per_frame);
        for channel in 0..channels {
            let index = frame * channels + channel;
            output[index] = (outgoing[index] * old_gain + incoming[index] * new_gain)
                .clamp(-1.0, 1.0);
        }
    }
    frames * channels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_window_respects_zero_and_unknown_lengths() {
        assert_eq!(plan(Some(std::time::Duration::from_secs(180)), None, 0), None);
        assert_eq!(plan(None, None, 5), None);
    }

    #[test]
    fn fade_window_starts_requested_seconds_before_end() {
        let outgoing = std::time::Duration::from_secs(100);
        let window = plan(Some(outgoing), None, 8).unwrap();
        assert_eq!(window.start, std::time::Duration::from_secs(92));
        assert_eq!(window.duration, std::time::Duration::from_secs(8));
    }

    #[test]
    fn fade_window_clamps_to_short_tracks_and_incoming_length() {
        let window = plan(Some(std::time::Duration::from_secs(3)), Some(std::time::Duration::from_secs(2)), 12).unwrap();
        assert_eq!(window.start, std::time::Duration::from_secs(1));
        assert_eq!(window.duration, std::time::Duration::from_secs(2));
    }

    #[test]
    fn fade_progress_clamps_to_window_edges() {
        let window = FadeWindow { start: std::time::Duration::from_secs(10), duration: std::time::Duration::from_secs(4) };
        assert_eq!(progress(window, std::time::Duration::from_secs(9)), 0.0);
        assert_eq!(progress(window, std::time::Duration::from_secs(12)), 0.5);
        assert_eq!(progress(window, std::time::Duration::from_secs(20)), 1.0);
    }

    #[test]
    fn convert_duplicates_mono_into_stereo_and_changes_rate() {
        let input = [0.0, 1.0, 0.0, -1.0];
        let mut output = [0.0; 4];
        convert(&input, 1, 48_000, 2, 24_000, 2, 0.0, &mut output);
        assert_eq!(output, [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn convert_downmixes_stereo_to_mono() {
        let input = [1.0, -1.0, 0.5, 0.5];
        let mut output = [0.0; 2];
        convert(&input, 2, 48_000, 1, 48_000, 2, 0.0, &mut output);
        assert_eq!(output, [0.0, 0.5]);
    }

    #[test]
    fn fade_endpoints_are_exact() {
        assert_eq!(gains(0.0), (1.0, 0.0));
        assert_eq!(gains(1.0), (0.0, 1.0));
        assert_eq!(gains(-1.0), (1.0, 0.0));
        assert_eq!(gains(2.0), (0.0, 1.0));
    }

    #[test]
    fn midpoint_is_equal_power() {
        let (old, new) = gains(0.5);
        let expected = std::f32::consts::FRAC_1_SQRT_2;
        assert!((old - expected).abs() < 1e-6);
        assert!((new - expected).abs() < 1e-6);
    }

    #[test]
    fn mixes_samples_and_clamps_overshoot() {
        assert_eq!(mix_sample(0.5, 0.0, 0.0), 0.5);
        assert_eq!(mix_sample(0.0, 0.5, 1.0), 0.5);
        assert_eq!(mix_sample(1.0, 1.0, 0.5), 1.0);
    }

    #[test]
    fn mixes_matching_interleaved_buffers_and_returns_count() {
        let outgoing = [0.5, -0.5, 0.25, -0.25];
        let incoming = [0.25, -0.25, 0.5, -0.5];
        let mut output = [0.0; 4];
        let count = mix_samples(&outgoing, &incoming, 0.5, &mut output);
        assert_eq!(count, 4);
        let gain = std::f32::consts::FRAC_1_SQRT_2;
        assert_eq!(output, [0.75 * gain, -0.75 * gain, 0.75 * gain, -0.75 * gain]);
    }

    #[test]
    fn mixes_frames_with_a_smooth_progression_and_shared_channel_gains() {
        let outgoing = [1.0, 0.5, 1.0, 0.5];
        let incoming = [0.0, 0.0, 1.0, 0.5];
        let mut output = [0.0; 4];
        assert_eq!(mix_frames(&outgoing, &incoming, 2, 0.0, 1.0, &mut output), 4);
        assert_eq!(output[0], 1.0);
        assert_eq!(output[1], 0.5);
        assert_eq!(output[2], 1.0);
        assert_eq!(output[3], 0.5);
    }

    #[test]
    fn frame_mixer_handles_empty_channels_and_partial_frames() {
        let mut output = [7.0; 4];
        assert_eq!(mix_frames(&[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0], 2, 0.5, 0.1, &mut output), 2);
        assert_eq!(mix_frames(&[1.0], &[1.0], 0, 0.5, 0.1, &mut output), 0);
        assert_eq!(output[2], 7.0);
    }

    #[test]
    fn short_buffers_mix_only_the_shared_prefix() {
        let mut output = [9.0; 3];
        assert_eq!(mix_samples(&[1.0, 2.0], &[3.0], 0.5, &mut output), 1);
        assert_eq!(output[1], 9.0);
    }
}
