use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui::{App, Timer, Window};

const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 120);
static EPOCH: OnceLock<Instant> = OnceLock::new();

/// Runs `then` at the start of the next frame that what moves with the song is drawn on, which
/// draws the calling view too. Call it while that view renders.
pub(crate) fn on_song_frame(window: &Window, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    // layout glides between pixels only in a frame asked for as one of an animation
    window.request_animation_frame();
    window.on_next_frame(then);
}

/// Waits for a shared 120 Hz tick so slower animations can share its redraws.
/// `frames` must be positive and selects every nth tick.
pub(crate) fn next(frames: u32, cx: &App) -> Timer {
    let interval = FRAME * frames;
    let elapsed = EPOCH.get_or_init(Instant::now).elapsed().as_nanos();
    let remaining = interval.as_nanos() - elapsed % interval.as_nanos();
    cx.background_executor()
        .timer(Duration::from_nanos(remaining as u64))
}
