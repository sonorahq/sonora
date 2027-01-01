use gpui::prelude::*;
use gpui::{Context, Entity, MouseButton, Window, div};
use i18n::t;
use state::{Playback, Sonora};
use ui::{ActiveTheme as _, Scrubber, ScrubberState, clock};

use super::dynamic_island::DynamicIsland;
use crate::shared::seek::{SeekLook as _, fraction};

/// The expanded island's timeline. A press anywhere in the row belongs to the slider,
/// never to the capsule's drag or collapse gesture.
pub(super) fn island_seek(
    playback: Entity<Playback>,
    window: &mut Window,
    cx: &mut Context<DynamicIsland>,
) -> impl IntoElement {
    let seek = window.use_keyed_state("island-seek-state", cx, |_, cx| {
        // Drag previews notify the scrub clock independently of playback ticks.
        let scrubs = playback.read(cx).scrubs().clone();
        cx.observe(&scrubs, |_, _, cx| cx.notify()).detach();
        ScrubberState::new("island-seek")
    });
    let theme = cx.theme();
    let height = theme.metrics.pad * 1.5;
    let player = playback.read(cx);
    let (elapsed, total) = player.shown_live_time(cx);
    let held = player.scrubbed(cx);
    let position = held.map_or(elapsed, |scrub| scrub.at);
    let timed = !total.is_zero() && !player.shown_listen_mode(cx).live();
    let enabled = timed
        && player.has_shown_track(cx)
        && Sonora::global(cx).listening.read(cx).held().is_none();
    let progress = match timed {
        true => fraction(position, total),
        false => 0.,
    };

    div()
        .w_full()
        .h(height)
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(!enabled, |this| this.cursor_default())
        .child(
            Scrubber::new(seek.read(cx), progress)
                .w_full()
                .h_full()
                .name(t!("song-position"))
                .when(timed, |this| this.value(clock(position)))
                .colors(
                    theme.progress_bar,
                    theme.muted_foreground.opacity(0.3),
                    theme.popover_foreground,
                )
                .thumb_scale(match held.is_some() {
                    true => 1.,
                    false => 0.8,
                })
                .enabled(enabled)
                .scrubs(&playback, |_, _, _| {}, cx),
        )
}
