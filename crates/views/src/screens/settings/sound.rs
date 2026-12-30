use gpui::prelude::*;
use gpui::{AnyElement, App, Context, MouseButton, Pixels, SharedString, div, px, svg};
use i18n::t;
use music::SoundEnhancer;
use router::{Destination, navigate};
use ui::{
    ActiveTheme as _, Button, Glowing as _, Label, Picker, Scrubber, Smooth as _, Switch, Text,
};

use super::rows::Stepper;
use super::{Group, Row, SettingsView, Slot};
use crate::shared::equalizer::sound_picker;
use crate::shared::format::percent;

/// The chevron at the end of the equalizer row, as large as a button's icon.
const CHEVRON: Pixels = px(16.);
/// The key of the equalizer row's sound picker.
const SOUND: &str = "settings-equalizer-sound";

impl SettingsView {
    pub(super) fn sound_groups(&self, cx: &App) -> Vec<Group> {
        let match_rate = self.outputs.read(cx).match_rate_supported();
        let failed = self.outputs.read(cx).failure().is_some();
        // with nothing open there is no rate or buffer to show
        let output = match failed {
            true => vec![Slot::OutputDevice, Slot::OutputFailure],
            false => {
                let mut rows = vec![Slot::OutputDevice, Slot::SampleRate];
                if match_rate {
                    rows.push(Slot::MatchRate);
                }
                rows.push(Slot::Buffer);
                rows
            }
        };
        vec![
            Group::new("settings-group-output").rows(output),
            Group::new("settings-group-effects").rows([Slot::Equalizer, Slot::SoundEnhancer]),
        ]
    }

    /// The device picker, whose "System default" follows whatever the system plays on. Soloist
    /// plays on the picked device too, unless it is one played on directly, and only then a red
    /// mark by the picker says the pick reaches local files only.
    pub(super) fn output_device_row(&self, cx: &App) -> AnyElement {
        let row = Row::new(
            t!("settings-output-device"),
            self.output_picker.clone().into_any_element(),
        );
        let shared = self.outputs.read(cx).others_follow();
        match self.local_only(cx).filter(|_| !shared) {
            Some(note) => row.warning(note),
            None => row,
        }
        .into_any_element()
    }

    /// Why nothing plays: the device to play on would not open. It stands in for the rate and
    /// buffer rows.
    pub(super) fn output_failure_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let (title, detail) = self.output_failure(cx);

        Row::new(
            title,
            div()
                .id("settings-output-failure")
                .role(gpui::accesskit::Role::Label)
                .aria_value(detail.clone())
                .child(ui::ClippedText::new("text", detail))
                .max_w(theme.metrics.cover * 2.)
                .min_w_0()
                .text_size(theme.text(Text::Label))
                .text_color(theme.muted_foreground),
        )
        .into_any_element()
    }

    /// The failure row's title and detail.
    pub(super) fn output_failure(&self, cx: &App) -> (SharedString, SharedString) {
        let outputs = self.outputs.read(cx);
        let error = outputs
            .failure()
            .map(|failure| failure.error.clone())
            .unwrap_or_default();
        (
            t!("settings-output-failed"),
            t!("settings-output-failed-detail", error = error),
        )
    }

    /// The rate the device runs at. Where Sonora can open the device at other rates it steps
    /// through them, otherwise it offers a way into the system's own settings where there is one.
    /// The row keeps its shape while the stream reopens, showing the rate it reopens at.
    pub(super) fn sample_rate_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let outputs = self.outputs.read(cx);
        let device = outputs.current();
        // while the rate follows each track there is none to pick
        let following = outputs.following(cx);
        let current = match following {
            true => device.map(|device| device.format.rate),
            false => outputs.rate(cx),
        };
        let rates = device
            .map(|device| device.rates.clone())
            .unwrap_or_default();
        // while another device is being tried, the open stream is not the one that will play
        let locked = outputs.switching();
        let settings_uri = match rates.len() > 1 || following {
            true => None,
            false => {
                music::output::system_audio_settings_uri(device.map(|device| device.id.as_str()))
            }
        };
        let khz = |rate: u32| t!("unit-khz", value = f64::from(rate) / 1_000.);
        let rate = current
            .map(khz)
            .unwrap_or_else(|| t!("settings-output-idle"));
        let rate = Label::new(rate)
            .steady(rates.iter().copied().map(khz))
            .spoken("sample-rate-value");
        let rate = match current.filter(|_| rates.len() > 1 && !following) {
            Some(current) => {
                let (lower, higher) = steps(current, &rates, locked);
                Stepper::new(
                    rate,
                    [
                        ("sample-rate-lower", t!("settings-sample-rate-lower"), lower),
                        (
                            "sample-rate-higher",
                            t!("settings-sample-rate-higher"),
                            higher,
                        ),
                    ],
                )
                .on_step(cx.listener(|this, rate: &u32, _, cx| {
                    this.outputs
                        .update(cx, |outputs, cx| outputs.set_rate(*rate, cx));
                }))
                .into_any_element()
            }
            None => rate.into_any_element(),
        };

        Row::new(
            t!("settings-sample-rate"),
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(rate)
                .when_some(settings_uri, |row, uri| {
                    row.child(
                        Button::new("sample-rate-change")
                            .label(t!("settings-sample-rate-change"))
                            .small()
                            .secondary()
                            .icon("icons/link.svg")
                            .on_click(move |_, _, cx| cx.open_url(&uri)),
                    )
                }),
        )
        .into_any_element()
    }

    /// The switch that has the output run at the sample rate of each track. A shared output on
    /// macOS and Windows cannot, since its rate is every other app's too, and the row says so until
    /// a direct one is chosen. On a sound server the detail says the server may still convert.
    pub(super) fn match_rate_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let outputs = self.outputs.read(cx);
        let on = outputs.match_rate(cx);
        let available = outputs.match_rate_available();
        let locked = outputs.switching();
        let detail = match (available, outputs.direct_chosen()) {
            (true, true) => t!("settings-match-rate-detail"),
            (true, false) => t!("settings-match-rate-server-detail"),
            (false, _) => t!("settings-match-rate-direct-only"),
        };

        Row::switch(
            t!("settings-match-rate"),
            Switch::new("match-rate", on)
                .disabled(!available || locked)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.outputs
                        .update(cx, |outputs, cx| outputs.set_match_rate(!on, cx));
                })),
        )
        .detail(detail)
        .disabled(!available)
        .into_any_element()
    }

    /// The buffer Sonora asks the device for, in frames, with the buffers the device allows to
    /// step through. The row keeps its shape while the stream reopens, showing the buffer it
    /// reopens with.
    pub(super) fn buffer_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let outputs = self.outputs.read(cx);
        let current = outputs.buffer(cx);
        let buffers = outputs
            .current()
            .map(|device| device.buffers.clone())
            .unwrap_or_default();
        let locked = outputs.switching();
        let buffer = current
            .map(|frames| SharedString::from(frames.to_string()))
            .unwrap_or_else(|| t!("settings-output-idle"));
        let buffer = Label::new(buffer)
            .steady(
                buffers
                    .iter()
                    .map(|frames| SharedString::from(frames.to_string())),
            )
            .spoken("buffer-value");
        let buffer = match current.filter(|_| buffers.len() > 1) {
            Some(current) => {
                let (lower, higher) = steps(current, &buffers, locked);
                Stepper::new(
                    buffer,
                    [
                        ("buffer-lower", t!("settings-buffer-smaller"), lower),
                        ("buffer-higher", t!("settings-buffer-larger"), higher),
                    ],
                )
                .on_step(cx.listener(|this, frames: &u32, _, cx| {
                    this.outputs
                        .update(cx, |outputs, cx| outputs.set_buffer(*frames, cx));
                }))
                .into_any_element()
            }
            None => buffer.into_any_element(),
        };

        Row::new(
            t!("settings-buffer"),
            div().flex().items_center().gap_2().child(buffer),
        )
        .into_any_element()
    }

    /// The slider keeps its position when the switch turns off the effect.
    pub(super) fn sound_enhancer_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let playback = self.playback.read(cx);
        let on = playback.sound_enhancer();
        let fraction = f32::from(playback.sound_enhancer_amount()) / f32::from(u8::MAX);
        let title = t!("settings-sound-enhancer");
        let filled = match on {
            true => theme.progress_bar,
            false => theme.muted_foreground,
        };
        let slider = Scrubber::new(&self.enhancer, fraction)
            .w(theme.metrics.cover)
            .ticks(SoundEnhancer::STEPS.len())
            .name(t!("settings-sound-enhancer-amount"))
            .value(percent(fraction))
            .enabled(on)
            .colors(filled, theme.muted, theme.foreground)
            .on_move(cx.listener(|this, fraction: &f32, _, cx| {
                let index = (*fraction * (SoundEnhancer::STEPS.len() - 1) as f32).round() as usize;
                this.playback.update(cx, |playback, cx| {
                    playback.set_sound_enhancer_amount(SoundEnhancer::STEPS[index], cx)
                });
            }));
        let switch = Switch::new("sound-enhancer", on)
            .name(title.clone())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.playback
                    .update(cx, |playback, cx| playback.set_sound_enhancer(!on, cx));
            }));
        let control = div()
            .flex()
            .items_center()
            .gap_2()
            .text_size(theme.text(Text::Small))
            .text_color(theme.muted_foreground)
            .child(t!("settings-sound-enhancer-low"))
            .child(slider)
            .child(t!("settings-sound-enhancer-high"))
            .child(switch);
        let row = Row::new(title, control).detail(t!("settings-sound-enhancer-detail"));
        match self.local_only(cx) {
            Some(note) => row.warning(note),
            None => row,
        }
        .into_any_element()
    }

    /// The way into the equalizer: its name, a picker of every sound it can play, its switch and
    /// a chevron. The row opens the equalizer page, while the picker and the switch work in place.
    /// While Soloist plays Spotify a line under the name says the equalizer reaches local files
    /// only.
    pub(super) fn equalizer_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let on = self.equalizer.read(cx).enabled();
        let note = self.local_only(cx);
        let sound = sound_picker(SOUND, &self.popovers, &self.equalizer, &self.settings, cx)
            .width(Picker::REGULAR)
            .name(t!("equalizer-sound"));

        div()
            .id("open-equalizer")
            .role(gpui::accesskit::Role::Button)
            .aria_label(t!("settings-equalizer"))
            .flex()
            .items_center()
            .gap_3()
            .min_h(theme.metrics.list_row)
            .mx_neg_3()
            .px_3()
            .smooth(theme.radius)
            .cursor_pointer()
            .on_click(|_, _, cx| navigate(Destination::Equalizer, cx))
            .when_some(note.clone(), |row, note| row.aria_description(note))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::ClippedText::new("title", t!("settings-equalizer"))),
            )
            .children(note.map(|note| ui::Hint::new("settings-equalizer-soloist", note).warning()))
            .child(
                div()
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(sound),
            )
            .child(
                div()
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Switch::new("equalizer", on)
                            .name(t!("settings-equalizer"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.equalizer
                                    .update(cx, |equalizer, cx| equalizer.set_enabled(!on, cx));
                            })),
                    ),
            )
            .child(
                svg()
                    .path(icons::path("icons/chevron-right.svg"))
                    .size(CHEVRON)
                    .flex_none()
                    .text_color(theme.muted_foreground),
            )
            .glowed(theme.secondary_hover)
            .into_any_element()
    }
}

/// The next lower and the next higher of `options` than `current`, which the minus and plus
/// beside an output setting's value step to. Neither steps anywhere while `locked`.
fn steps(current: u32, options: &[u32], locked: bool) -> (Option<u32>, Option<u32>) {
    let lower = options
        .iter()
        .rev()
        .find(|&&option| option < current)
        .copied();
    let higher = options.iter().find(|&&option| option > current).copied();
    match locked {
        true => (None, None),
        false => (lower, higher),
    }
}
