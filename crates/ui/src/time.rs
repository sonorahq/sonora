use std::sync::LazyLock;
use std::time::Duration;

use gpui::{FontFeatureTag, FontFeatures, SharedString};
use i18n::t;

/// Built once and shared, since every clock and number column on screen asks for it each frame.
static TABULAR: LazyLock<FontFeatures> =
    LazyLock::new(|| FontFeatures::new([(FontFeatureTag::expect_valid(*b"tnum"), 1)]));

pub fn clock(value: Duration) -> SharedString {
    let total = value.as_secs();
    let hours = total / 3600;
    let minutes = total % 3600 / 60;
    let seconds = total % 60;
    match hours {
        0 => SharedString::from(format!("{minutes}:{seconds:02}")),
        _ => SharedString::from(format!("{hours}:{minutes:02}:{seconds:02}")),
    }
}

/// A total running time in words, such as "46m 15s", or "1h 2m" once it passes an hour. It
/// is for the length of a whole collection, where a clock reading would look like a track.
pub fn runtime(value: Duration) -> SharedString {
    let total = value.as_secs();
    let hours = total / 3600;
    let minutes = total % 3600 / 60;
    let seconds = total % 60;
    match (hours, minutes) {
        (0, 0) => t!("runtime-seconds", seconds = seconds),
        (0, _) => t!("runtime-minutes", minutes = minutes, seconds = seconds),
        _ => t!("runtime-hours", hours = hours, minutes = minutes),
    }
}

/// How long songs of these lengths run together. A sum past what a `Duration` holds stops there, where
/// `sum` would panic, since a file can claim any length.
pub fn total(lengths: impl Iterator<Item = Duration>) -> Duration {
    lengths.fold(Duration::ZERO, Duration::saturating_add)
}

/// Font features that give every digit the same width, so a column of clock
/// values lines up like monospace text while staying in the UI font.
pub fn tabular() -> FontFeatures {
    TABULAR.clone()
}
