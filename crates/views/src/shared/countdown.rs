use std::time::Duration;

use gpui::{Context, SharedString, Task};
use i18n::t;
use jiff::Timestamp;

/// Gives the visible page a localized countdown and a redraw at the next second boundary.
pub(crate) fn label<T: 'static>(
    release_at: Option<i64>,
    tick: &mut Option<Task<()>>,
    cx: &Context<T>,
) -> Option<SharedString> {
    let Some((now, left)) = release_at.and_then(|target| {
        let now = Timestamp::now();
        let left = target.saturating_sub(now.as_second());
        (left > 0).then_some((now, left))
    }) else {
        *tick = None;
        return None;
    };

    if tick.as_ref().is_none_or(Task::is_ready) {
        let wait = Duration::from_secs(1) - Duration::from_nanos(now.subsec_nanosecond() as u64);
        *tick = Some(cx.spawn(async move |entity, cx| {
            cx.background_executor().timer(wait).await;
            entity.update(cx, |_, cx| cx.notify()).ok();
        }));
    }

    Some(t!(
        "release-countdown-left",
        days = left / 86_400,
        hours = left / 3_600 % 24,
        minutes = left / 60 % 60,
        seconds = left % 60,
    ))
}
