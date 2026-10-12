//! The linear blend of two tracks that overlap.

/// Fades `outgoing` out and `incoming` in over `total` frames, of which `done` are already
/// behind. Both hold interleaved samples of `channels` channels at one rate, and the result is
/// left in `outgoing`. Where `incoming` is shorter, the rest only fades out.
pub fn mix(outgoing: &mut [f32], incoming: &[f32], channels: u16, done: u64, total: u64) {
    let channels = usize::from(channels).max(1);
    let total = total.max(1) as f32;
    for (index, sample) in outgoing.iter_mut().enumerate() {
        let frame = done + (index / channels) as u64;
        let progress = (frame as f32 / total).min(1.0);
        let other = incoming.get(index).copied().unwrap_or_default();
        *sample = *sample * (1.0 - progress) + other * progress;
    }
}
