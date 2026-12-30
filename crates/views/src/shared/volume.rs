use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, MouseUpEvent, Pixels, ScrollEvent, Window, deferred, div, px, relative,
};
use i18n::t;
use state::Playback;
use ui::{
    ActiveTheme as _, Button, GLASS_FILL, Glass as _, Loudness, Notches as _, Rising as _,
    Scrubber, ScrubberState, Smooth as _, Speaker, Swell,
};

use crate::shared::format::percent;
use crate::shared::seek::SeekLook as _;

/// How far one wheel notch or arrow press turns the volume.
const NOTCH: f32 = state::VOLUME_STEP;
/// How tall the slider stands once it has risen.
const VOLUME_RISE: f32 = 132.;
/// How far around the risen panel the pointer may stray before it closes.
const ZONE: f32 = 14.;
/// The space between the button and the panel over it.
const GAP: f32 = 2.;

/// How far over its button the risen slider reaches, for a view that draws the button in a layer
/// of its own and has to leave the slider room in it.
pub(crate) fn volume_reach(cx: &App) -> Pixels {
    px(VOLUME_RISE + GAP * 2.) + cx.theme().metrics.pad * 2.
}

/// What a view keeps for a volume button whose slider rises over it while the pointer is on
/// the button, the slider or the space between them.
pub(crate) struct RisingVolume {
    over_button: bool,
    over_zone: bool,
    over_panel: bool,
    /// Whether the slider is being dragged, which keeps it up wherever the pointer goes.
    pub(crate) held: bool,
    slider: ScrubberState,
}

impl RisingVolume {
    pub(crate) fn new(id: &'static str) -> Self {
        Self {
            over_button: false,
            over_zone: false,
            over_panel: false,
            held: false,
            slider: ScrubberState::new(id),
        }
    }

    /// Whether the slider is up.
    pub(crate) fn open(&self) -> bool {
        self.parked() || self.held
    }

    /// Whether the pointer rests on any part of the control.
    pub(crate) fn parked(&self) -> bool {
        self.over_button || self.over_zone || self.over_panel
    }

    /// Forgets where the pointer was, for a view that is shown again and hears hover afresh.
    pub(crate) fn unpark(&mut self) {
        self.over_button = false;
        self.over_zone = false;
        self.over_panel = false;
    }
}

/// A view that draws a [`rising_volume`].
pub(crate) trait VolumeHost: Sized + 'static {
    fn volume(&mut self) -> &mut RisingVolume;
    fn playback(&self) -> &Entity<Playback>;
    /// Called when a volume drag ends, for a host that paused something while it was held.
    fn released(&mut self, _cx: &mut Context<Self>) {}
}

/// Turns the volume by one notch for each notch of the wheel, and by a touchpad as far as it would
/// scroll a page, up with the fingers moving up however the platform scrolls pages. One event
/// turns it a notch at most, however many lines the platform makes of a notch. Keeps the wheel
/// from the page.
pub(crate) fn turn_volume<V: VolumeHost>(
    host: &mut V,
    event: &ScrollEvent,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    // Windows scales a notch by the lines its settings scroll, or by a whole page, and macOS
    // speeds a spun wheel up, so one event never turns more than one notch.
    let notches = event.notches(ui::notch_travel(window)).clamp(-1., 1.);
    if notches == 0. {
        return;
    }
    cx.stop_propagation();
    // Where gpui coasts a flick itself, the volume stops where the fingers lift.
    window.stop_scroll_coast();

    let level = (host.playback().read(cx).shown_volume(cx) + notches * NOTCH).clamp(0., 1.);
    host.playback()
        .update(cx, |playback, cx| playback.set_volume(level, cx));
}

/// The mute button with a horizontal slider `width` wide beside it, for a place with room for
/// one. `slider` is the host's own, and the drag shares `RisingVolume::held` with the slider that
/// rises.
pub(crate) fn volume_slider<V: VolumeHost>(
    slider: &ScrubberState,
    width: Pixels,
    playback: &Entity<Playback>,
    cx: &mut Context<V>,
) -> gpui::Stateful<gpui::Div> {
    let theme = *cx.theme();
    let level = playback.read(cx).shown_volume(cx);
    let muted = playback.read(cx).muted(cx);

    div()
        .id("player-volume")
        .role(Role::Group)
        .aria_label(t!("equalizer-status-volume"))
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .on_scroll(cx.listener(turn_volume))
        .child(
            mute_button(loudness(level, muted), cx)
                .tooltip_above(match muted {
                    true => "player-unmute",
                    false => "player-mute",
                })
                .tint(theme.muted_foreground),
        )
        .child(
            div()
                .w(width)
                .flex_none()
                .child(volume_scrubber(slider, level, cx)),
        )
}

/// The mute button with a vertical slider that rises over it on hover, for a place with no room
/// for a slider beside the button. `volume` and `playback` are the host's own. A `frosted` button and
/// panel float over artwork and blur what is under them.
pub(crate) fn rising_volume<V: VolumeHost>(
    volume: &RisingVolume,
    playback: &Entity<Playback>,
    frosted: bool,
    cx: &mut Context<V>,
) -> gpui::Div {
    let theme = *cx.theme();
    let hazy = frosted && ui::blurring(cx);
    let zone = px(ZONE);
    let level = playback.read(cx).shown_volume(cx);
    let muted = playback.read(cx).muted(cx);
    let open = volume.open();
    let span = theme.metrics.control_small + zone * 2.;

    div()
        .relative()
        .flex()
        .flex_none()
        .on_scroll(cx.listener(turn_volume))
        .child(
            div()
                .id("volume-hover")
                .on_hover(cx.listener(|this: &mut V, hovering: &bool, _, cx| {
                    this.volume().over_button = *hovering;
                    cx.notify();
                }))
                .child(
                    mute_button(loudness(level, muted), cx)
                        .when(frosted, Button::frosted)
                        // No tooltip: it would sit over the slider rising from the same spot,
                        // so the button carries its name for screen readers alone.
                        .name(match muted {
                            true => t!("player-unmute"),
                            false => t!("player-mute"),
                        })
                        .tint(match open {
                            true => theme.foreground,
                            false => theme.muted_foreground,
                        }),
                ),
        )
        .when(open, |this| {
            // The panel rises the way a menu does. A paint filter drops any backdrop
            // inside it, so the frost is a sibling underneath that fades in on the same
            // curve rather than arriving only once the rise is over.
            let panel = div()
                .id("volume-panel")
                .role(Role::Group)
                .aria_label(t!("equalizer-status-volume"))
                .occlude()
                .flex()
                .justify_center()
                .p_1()
                .py_2()
                .smooth(theme.radius)
                .border_1()
                .border_color(theme.border)
                .map(|this| match hazy {
                    true => this.bg(theme.popover.opacity(GLASS_FILL)),
                    false => this.bg(theme.popover),
                })
                .on_scroll(cx.listener(turn_volume))
                .on_hover(cx.listener(|this: &mut V, hovering: &bool, _, cx| {
                    this.volume().over_panel = *hovering;
                    cx.notify();
                }))
                .child(
                    div()
                        .h(px(VOLUME_RISE))
                        .flex()
                        .child(volume_scrubber(&volume.slider, level, cx).vertical()),
                );

            this.child(deferred(
                div()
                    .id("volume-zone")
                    .absolute()
                    .bottom_0()
                    .left(relative(0.5))
                    .ml(Pixels::ZERO - span / 2.)
                    .w(span)
                    .pt(zone)
                    .pb(theme.metrics.control_small + px(GAP) * 2.)
                    .flex()
                    .justify_center()
                    .on_scroll(cx.listener(turn_volume))
                    .on_hover(cx.listener(|this: &mut V, hovering: &bool, _, cx| {
                        this.volume().over_zone = *hovering;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .relative()
                            .when(hazy, |this| this.frost_under(theme.radius, "volume-frost"))
                            .child(panel.rising("volume-rise")),
                    ),
            ))
        })
}

fn mute_button<V: VolumeHost>(loudness: Loudness, cx: &mut Context<V>) -> Button {
    Button::new("volume")
        .ghost()
        .small()
        .barred()
        .leading(Speaker::new("speaker", loudness))
        .on_click(cx.listener(|this: &mut V, _, _, cx| {
            this.playback()
                .update(cx, |playback, cx| playback.toggle_muted(cx));
        }))
}

fn volume_scrubber<V: VolumeHost>(
    slider: &ScrubberState,
    level: f32,
    cx: &mut Context<V>,
) -> Scrubber {
    let theme = *cx.theme();
    let empty = theme.muted_foreground.opacity(0.3);
    Scrubber::new(slider, level)
        .glides()
        .name(t!("equalizer-status-volume"))
        .value(percent(level))
        .colors(theme.progress_bar, empty, theme.foreground)
        .look(Swell::Slim, cx)
        .on_move(cx.listener(|this: &mut V, fraction: &f32, _, cx| {
            let level = *fraction;
            this.volume().held = true;
            this.playback()
                .update(cx, |playback, cx| playback.slide_volume(level, cx));
            cx.notify();
        }))
        .on_release(cx.listener(|this: &mut V, _: &MouseUpEvent, _, cx| end_slide(this, cx)))
        .on_lost({
            let host = cx.weak_entity();
            move |_, cx| {
                host.update(cx, |this, cx| end_slide(this, cx)).ok();
            }
        })
}

/// Lets go of the slider and keeps the volume it was left at.
fn end_slide<V: VolumeHost>(host: &mut V, cx: &mut Context<V>) {
    host.volume().held = false;
    host.playback()
        .update(cx, |playback, cx| playback.end_volume_slide(cx));
    host.released(cx);
    cx.notify();
}

/// How the speaker shows a volume `level` from 0 to 1. It goes by the whole percent the slider
/// reads out, so the icon changes exactly at 25% and 50%.
fn loudness(level: f32, muted: bool) -> Loudness {
    match (level * 100.).round() {
        _ if muted => Loudness::Muted,
        percent if percent < 25. => Loudness::Low,
        percent if percent < 50. => Loudness::Medium,
        _ => Loudness::High,
    }
}

#[cfg(test)]
mod tests {
    use ui::Loudness;

    use super::loudness;

    #[test]
    fn the_speaker_gains_waves_as_the_volume_rises() {
        let shown = [0.01, 0.24, 0.25, 0.49, 0.499, 0.5, 1.].map(|level| loudness(level, false));
        assert_eq!(
            shown,
            [
                Loudness::Low,
                Loudness::Low,
                Loudness::Medium,
                Loudness::Medium,
                Loudness::High,
                Loudness::High,
                Loudness::High,
            ]
        );
        assert_eq!(loudness(0., true), Loudness::Muted);
    }
}
