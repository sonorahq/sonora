use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Div, MouseUpEvent, SharedString, Window, div, relative};
use i18n::t;
use music::drm::Origin;
use music::features::{AiMarks, SkipSegments, Transcodes};
use music::{Codec, Encoding, Offer, Quality, Transcode};
use state::{CdmState, Shelf, Sleep, SoloistState};
use ui::{ActiveTheme as _, Button, Label, MenuItem, OptionCard, Picker, Scrubber, Switch, Text};

use super::Row;
use super::rows::{Announced as _, grid};
use super::{Group, SettingsView, Slot};
use crate::shared::confirm::{Confirm, Kind};

/// How many quality cards a row is laid out for, however few levels a service has.
const QUALITY_COLUMNS: usize = 4;
const STREAM_BITRATES: &str = "stream-bitrates";
/// How wide a setting's slider and the value beside it stand, in covers.
const SLIDER_WIDTH: f32 = 1.;
const SLIDER_LABEL: f32 = 0.7;
/// How finely the crossfade slider steps, in milliseconds.
const CROSSFADE_STEP: u32 = 500;
/// The shortest and longest timer the slider sets, in minutes.
const SLEEP_MIN_MINUTES: u64 = 1;
const SLEEP_MAX_MINUTES: u64 = 120;
const SLEEP_MAGNETS: [u64; 4] = [15, 30, 45, 60];
const SLEEP_MAGNET_WEIGHT: usize = 4;
/// The slot at the far right of the slider, end of track. Off is slot 0 and every minute
/// between takes one slot, or `SLEEP_MAGNET_WEIGHT` for a magnet.
const SLEEP_LAST: usize = (SLEEP_MAX_MINUTES - SLEEP_MIN_MINUTES + 1) as usize
    + SLEEP_MAGNETS.len() * (SLEEP_MAGNET_WEIGHT - 1)
    + 1;

impl SettingsView {
    pub(super) fn playback_groups(&self, cx: &App) -> Vec<Group> {
        let session = self.session.read(cx);
        let features = session.features_of(Shelf::Streaming);
        let mut playing = vec![Slot::Normalisation, Slot::Gapless, Slot::Crossfade];
        if features.has::<dyn SkipSegments>() {
            playing.push(Slot::SponsorBlock);
        }
        if features.has::<dyn AiMarks>() {
            playing.push(Slot::SkipAiMusic);
        }
        playing.extend([Slot::Sleep, Slot::StayAwake]);
        let mut groups = vec![Group::new("settings-group-playing").rows(playing)];
        // one level is nothing to choose between, so it is stated in a row rather than offered
        match session.qualities().len() {
            0 => {}
            1 => groups.push(Group::new("settings-stream-quality").rows([Slot::StreamQuality])),
            _ => groups.push(Group::new("settings-stream-quality").cards(Slot::StreamQuality)),
        }
        if features.has::<Transcodes>() {
            groups.push(
                Group::new("settings-group-streaming")
                    .rows([Slot::StreamFormat, Slot::StreamBitrate]),
            );
        }
        if self.drm.read(cx).shown(cx) {
            groups.push(Group::new("settings-group-protected").rows([Slot::Widevine]));
        }
        if self.soloist.read(cx).shown(cx) {
            groups.push(Group::new("settings-group-soloist").rows([Slot::Soloist]));
        }
        groups.extend(self.sessions_groups(cx));
        groups.extend(self.connect_groups(cx));
        groups
    }

    /// The detail of the Widevine row for its state, which a search reads.
    pub(super) fn widevine_detail(&self, cx: &App) -> SharedString {
        let (detail, _) = widevine_copy(self.drm.read(cx).state());
        i18n::lookup(detail, None)
    }

    pub(super) fn playback_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.playback.read(cx).normalisation();

        Row::switch(
            t!("settings-normalisation"),
            Switch::new("normalisation", on).on_click(cx.listener(move |this, _, _, cx| {
                this.playback
                    .update(cx, |playback, cx| playback.set_normalisation(!on, cx));
            })),
        )
        .into_any_element()
    }

    pub(super) fn gapless_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.playback.read(cx).gapless();

        Row::switch(
            t!("settings-gapless"),
            Switch::new("gapless", on).on_click(cx.listener(move |this, _, _, cx| {
                this.playback
                    .update(cx, |playback, cx| playback.set_gapless(!on, cx));
            })),
        )
        .into_any_element()
    }

    /// How long one track takes to fade into the next, as a slider with the length before it.
    /// Off at the left keeps the gapless join. The label follows a drag at once, and the length
    /// is taken when the drag lets go.
    pub(super) fn crossfade_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let high = state::MAX_CROSSFADE_MS;
        // Spotify plays through Soloist, whose own player does the fading, so the slider is
        // out of use while it plays.
        let unavailable = self.soloist_plays(cx);
        let current = self.pending_crossfade.unwrap_or_else(|| {
            self.playback
                .read(cx)
                .crossfade()
                .as_millis()
                .min(u128::from(high)) as u32
        });

        let control = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Label::new(crossfade_label(current))
                    .spoken("settings-crossfade-value")
                    .flex_none()
                    .w(theme.metrics.cover * SLIDER_LABEL)
                    .whitespace_nowrap()
                    .text_right()
                    .text_color(match current {
                        0 => theme.muted_foreground,
                        _ => theme.foreground,
                    }),
            )
            .child(
                div()
                    .id("settings-crossfade-slider")
                    .role(Role::Group)
                    .aria_label(t!("settings-crossfade"))
                    .w(theme.metrics.cover * SLIDER_WIDTH)
                    .child(
                        Scrubber::new(&self.crossfade, current as f32 / high as f32)
                            .name(t!("settings-crossfade"))
                            .value(crossfade_label(current))
                            .enabled(!unavailable)
                            .colors(
                                theme.progress_bar,
                                theme.muted_foreground.opacity(0.3),
                                theme.foreground,
                            )
                            .on_move(cx.listener(move |this, fraction: &f32, _, cx| {
                                this.pending_crossfade = Some(snap_crossfade(*fraction, high));
                                cx.notify();
                            }))
                            .on_release(cx.listener(|this, _: &MouseUpEvent, _, cx| {
                                let Some(milliseconds) = this.pending_crossfade.take() else {
                                    return;
                                };
                                this.playback.update(cx, |playback, cx| {
                                    playback.set_crossfade(
                                        Duration::from_millis(u64::from(milliseconds)),
                                        cx,
                                    );
                                });
                            })),
                    ),
            );

        Row::new(t!("settings-crossfade"), control)
            .taken_by_soloist(unavailable)
            .into_any_element()
    }

    pub(super) fn sponsorblock_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).sponsorblock();
        Row::switch(
            t!("settings-sponsorblock"),
            Switch::new("sponsorblock", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_sponsorblock(!on, cx));
            })),
        )
        .into_any_element()
    }

    pub(super) fn skip_ai_music_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).skip_ai_music();
        Row::switch(
            t!("settings-skip-ai-music"),
            Switch::new("skip-ai-music", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_skip_ai_music(!on, cx));
            })),
        )
        .into_any_element()
    }

    /// The switch that keeps played tracks on disk. Soloist streams every track and keeps its
    /// own cache, so the switch is out of use while it plays.
    pub(super) fn keep_tracks_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.playback.read(cx).keep_tracks();
        let unavailable = self.soloist_plays(cx);

        Row::switch(
            t!("settings-keep-tracks"),
            Switch::new("keep-tracks", on)
                .disabled(unavailable)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.playback
                        .update(cx, |playback, cx| playback.set_keep_tracks(!on, cx));
                })),
        )
        .taken_by_soloist(unavailable)
        .into_any_element()
    }

    /// How many gigabytes the cache of played tracks may take, as a slider with the size before
    /// it. The label follows a drag at once, and the limit changes when the drag lets go.
    pub(super) fn cache_size_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let (low, high) = state::CACHE_GB_RANGE;
        let current = self
            .pending_cache
            .unwrap_or_else(|| self.playback.read(cx).cache_gb());
        let fraction = (current.saturating_sub(low)) as f32 / (high - low) as f32;

        let control = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Label::new(t!("unit-gb", value = current))
                    .spoken("settings-cache-size-value")
                    .flex_none()
                    .w(theme.metrics.cover * SLIDER_LABEL)
                    .whitespace_nowrap()
                    .text_right(),
            )
            .child(
                div()
                    .id("settings-cache-slider")
                    .role(Role::Group)
                    .aria_label(t!("settings-cache-size"))
                    .w(theme.metrics.cover * SLIDER_WIDTH)
                    .child(
                        Scrubber::new(&self.cache, fraction)
                            .name(t!("settings-cache-size"))
                            .value(t!("unit-gb", value = current))
                            .colors(
                                theme.progress_bar,
                                theme.muted_foreground.opacity(0.3),
                                theme.foreground,
                            )
                            .on_move(cx.listener(move |this, fraction: &f32, _, cx| {
                                let span = (high - low) as f32;
                                this.pending_cache =
                                    Some(low + (fraction.clamp(0., 1.) * span).round() as u32);
                                cx.notify();
                            }))
                            .on_release(cx.listener(|this, _: &MouseUpEvent, _, cx| {
                                let Some(gb) = this.pending_cache.take() else {
                                    return;
                                };
                                this.playback
                                    .update(cx, |playback, cx| playback.set_cache_gb(gb, cx));
                            })),
                    ),
            );

        Row::new(t!("settings-cache-size"), control).into_any_element()
    }

    /// The stream level of a service that streams every track at one level, stated rather than
    /// offered since there is nothing to choose between.
    pub(super) fn stream_quality_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let offers = self.session.read(cx).qualities();
        let current = self.playback.read(cx).quality().within(offers);
        let encoding = offers
            .iter()
            .find(|offer| offer.quality == current)
            .map(encoding_label)
            .unwrap_or_default();

        Row::new(
            i18n::lookup(quality_key(current), None),
            Label::new(encoding)
                .spoken("settings-stream-quality-encoding")
                .text_color(theme.muted_foreground)
                .text_size(theme.text(Text::Label)),
        )
        .into_any_element()
    }

    /// One card per level the signed-in service streams at, lowest first, each saying what it
    /// streams as. A saved level the service lacks shows as the one it plays instead.
    pub(super) fn quality_cards(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let offers = self.session.read(cx).qualities();
        let current = self.playback.read(cx).quality().within(offers);
        let mut ladder = offers.to_vec();
        ladder.sort_by_key(|offer| offer.quality);
        let steps = ladder.len();

        // a short ladder keeps the width of a longer one rather than stretching across
        grid(steps.max(QUALITY_COLUMNS) as u16, window, cx)
            .children(ladder.into_iter().enumerate().map(|(rank, offer)| {
                let quality = offer.quality;
                OptionCard::new(quality.id())
                    .choice(
                        i18n::lookup(quality_key(quality), None),
                        quality == current,
                        rank,
                        steps,
                    )
                    .aria_description(encoding_label(&offer))
                    .thumb(signal(rank, steps, cx))
                    .label(i18n::lookup(quality_key(quality), None))
                    .detail(encoding_label(&offer))
                    .selected(quality == current)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.playback
                            .update(cx, |playback, cx| playback.set_quality(quality, cx));
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    pub(super) fn stream_format_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let transcode = self.playback.read(cx).transcode();

        let formats = ui::TabBar::segmented(
            "stream-formats",
            std::iter::once(None)
                .chain(Codec::ALL.map(Some))
                .map(|codec| (codec, i18n::lookup(codec_key(codec), None))),
            transcode.codec,
            cx.listener(move |this, codec: &Option<Codec>, _, cx| {
                let codec = *codec;
                this.playback.update(cx, |playback, cx| {
                    playback.set_transcode(Transcode { codec, ..transcode }, cx)
                });
                cx.notify();
            }),
        )
        .flex_none();

        Row::tabs(t!("settings-stream-format"), formats).into_any_element()
    }

    pub(super) fn stream_bitrate_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let transcode = self.playback.read(cx).transcode();

        let picker = Picker::new(
            STREAM_BITRATES,
            &self.popovers,
            bitrate_label(transcode.bitrate),
        )
        .width(Picker::REGULAR)
        .items(
            std::iter::once(None)
                .chain(Transcode::BITRATES.map(Some))
                .map(|bitrate| {
                    let id = bitrate.map_or_else(|| "unlimited".into(), |kbps| kbps.to_string());
                    MenuItem::new(SharedString::from(id), bitrate_label(bitrate))
                        .selected(bitrate == transcode.bitrate)
                        .detail(
                            div()
                                .text_color(theme.muted_foreground)
                                .text_size(theme.text(Text::Small))
                                .child(bitrate_detail(bitrate)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.playback.update(cx, |playback, cx| {
                                playback.set_transcode(
                                    Transcode {
                                        bitrate,
                                        ..transcode
                                    },
                                    cx,
                                )
                            });
                            cx.notify();
                        }))
                }),
        );

        Row::picker(t!("settings-stream-bitrate"), picker).into_any_element()
    }

    pub(super) fn stay_awake_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).stay_awake();

        Row::switch(
            t!("settings-stay-awake"),
            Switch::new("stay-awake", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_stay_awake(!on, cx));
            })),
        )
        .into_any_element()
    }

    /// The sleep timer as a slider in its row with the time it is set to before it: off at the
    /// left, end of track at the right, minutes in between with the quarter hours widened. The
    /// label follows a drag at once, and the timer is armed when the drag lets go.
    pub(super) fn sleep_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let current = self
            .pending_sleep
            .unwrap_or_else(|| self.playback.read(cx).sleep());

        let control = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Label::new(sleep_label(current))
                    .spoken("settings-sleep-value")
                    .flex_none()
                    .w(theme.metrics.cover * SLIDER_LABEL)
                    .whitespace_nowrap()
                    .text_right()
                    .text_color(match current {
                        Some(_) => theme.foreground,
                        None => theme.muted_foreground,
                    }),
            )
            .child(
                div()
                    .id("settings-sleep-slider")
                    .role(Role::Group)
                    .aria_label(t!("settings-sleep"))
                    .w(theme.metrics.cover * SLIDER_WIDTH)
                    .child(
                        Scrubber::new(&self.sleep, sleep_slot(current) as f32 / SLEEP_LAST as f32)
                            .name(t!("settings-sleep"))
                            .value(sleep_label(current))
                            .colors(
                                theme.progress_bar,
                                theme.muted_foreground.opacity(0.3),
                                theme.foreground,
                            )
                            .on_move(cx.listener(|this, fraction: &f32, _, cx| {
                                this.pending_sleep = Some(sleep_at_fraction(*fraction));
                                cx.notify();
                            }))
                            .on_release(cx.listener(|this, _: &MouseUpEvent, _, cx| {
                                let Some(sleep) = this.pending_sleep.take() else {
                                    return;
                                };
                                this.playback
                                    .update(cx, |playback, cx| playback.set_sleep(sleep, cx));
                            })),
                    ),
            );

        Row::new(t!("settings-sleep"), control).into_any_element()
    }

    /// The Widevine module row, which only appears while the current provider is one whose
    /// tracks need the module and this build has a host for one. Sonora uses a browser's copy
    /// when one is here and otherwise offers Google's download, so the row says where that
    /// stands. The download is offered by hand whenever Google's copy is not the one in use,
    /// because a browser's copy can be one this host cannot open. While the download is on
    /// offer the explanation wraps below the row, the one description the settings keep, since
    /// pressing Download is the consent to fetching Google's module.
    pub(super) fn widevine_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let state = self.drm.read(cx).state().clone();
        let (detail, note) = widevine_copy(&state);
        let offerable = matches!(
            state,
            CdmState::Declined | CdmState::Missing | CdmState::Ready(Origin::Installed)
        );
        let removable = matches!(state, CdmState::Ready(Origin::Fetched));
        let detail = i18n::lookup(detail, None);

        let action = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .text_color(theme.muted_foreground)
            .text_size(theme.text(Text::Label))
            .child(Label::new(i18n::lookup(note, None)).spoken("settings-widevine-note"))
            .when(offerable, |row| {
                row.child(
                    Button::new("fetch-widevine")
                        .label(t!("settings-widevine-fetch"))
                        .small()
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.drm.update(cx, |drm, cx| drm.download(cx));
                        })),
                )
            })
            .when(removable, |row| {
                row.child(
                    Button::new("uninstall-widevine")
                        .label(t!("settings-widevine-uninstall"))
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            let drm = this.drm.clone();
                            Confirm::ask(
                                Kind::Widevine,
                                move |cx| drm.update(cx, |drm, cx| drm.uninstall(cx)),
                                cx,
                            );
                        })),
                )
            });

        let row = super::Row::new(t!("settings-widevine"), action.into_any_element());
        match offerable {
            true => row.detail(detail),
            false => row,
        }
        .into_any_element()
    }
}

impl SettingsView {
    /// The Soloist row, which only appears while the current provider can play through
    /// Soloist on this computer. Not set up, it offers the setup. Set up, it names the build and
    /// carries the switch that turns Soloist on and off without undoing the setup. Remove is
    /// offered whenever the program is on disk, a setup left halfway included. The explanation
    /// waits behind the row's info mark either way, since it is where the listener learns what
    /// Soloist changes before they turn it on and after.
    pub(super) fn soloist_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let state = self.soloist.read(cx).state().clone();
        let removable = self.soloist.read(cx).installed()
            && matches!(state, SoloistState::Off | SoloistState::Ready(_));
        let note = match &state {
            SoloistState::Looking => t!("settings-looking"),
            SoloistState::Off => t!("settings-soloist-off"),
            SoloistState::Setup(_) => t!("settings-soloist-setting-up"),
            SoloistState::Ready(build) => {
                t!("settings-soloist-ready", version = build.version.as_str())
            }
        };
        let on = self.soloist.read(cx).in_use();
        let detail = match on {
            true => t!("settings-soloist-on-detail"),
            false => t!("settings-soloist-detail"),
        };

        let action = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .text_color(theme.muted_foreground)
            .text_size(theme.text(Text::Label))
            .child(Label::new(note).spoken("settings-soloist-note"))
            .when(state == SoloistState::Off, |row| {
                row.child(
                    Button::new("setup-soloist")
                        .label(t!("settings-soloist-setup"))
                        .small()
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.soloist.update(cx, |soloist, cx| soloist.begin(cx));
                        })),
                )
            })
            .when(removable, |row| {
                row.child(
                    Button::new("remove-soloist")
                        .label(t!("settings-soloist-remove"))
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            let soloist = this.soloist.clone();
                            Confirm::ask(
                                Kind::Soloist,
                                move |cx| soloist.update(cx, |soloist, cx| soloist.remove(cx)),
                                cx,
                            );
                        })),
                )
            })
            .when(matches!(state, SoloistState::Ready(_)), |row| {
                row.child(
                    Switch::new("use-soloist", on)
                        .name(t!("settings-soloist"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.soloist
                                .update(cx, |soloist, cx| soloist.set_used(!on, cx));
                        })),
                )
            });

        super::Row::new(t!("settings-soloist"), action.into_any_element())
            .detail(detail)
            .into_any_element()
    }
}

/// What the Widevine row says: the detail key for its state, and the note beside it.
/// Shared by the row and its search entry.
pub(super) fn widevine_copy(state: &CdmState) -> (&'static str, &'static str) {
    match state {
        CdmState::Looking => ("settings-widevine-detail", "settings-looking"),
        CdmState::Ready(Origin::Configured) => {
            ("settings-widevine-detail", "settings-widevine-configured")
        }
        CdmState::Ready(Origin::Installed) => {
            ("settings-widevine-detail", "settings-widevine-installed")
        }
        CdmState::Ready(Origin::Fetched) => {
            ("settings-widevine-detail", "settings-widevine-fetched")
        }
        CdmState::Wanted | CdmState::Offered(_) => {
            ("settings-widevine-none", "settings-widevine-asking")
        }
        CdmState::Offering => ("settings-widevine-none", "settings-downloading"),
        CdmState::Installing => ("settings-widevine-none", "settings-installing"),
        CdmState::Declined | CdmState::Missing => {
            ("settings-widevine-none", "settings-widevine-missing")
        }
    }
}

fn sleep_slot(sleep: Option<Sleep>) -> usize {
    match sleep {
        None => 0,
        Some(Sleep::EndOfTrack) => SLEEP_LAST,
        Some(Sleep::After(after)) => minute_slot(after.as_secs() / 60),
    }
}

fn sleep_at_fraction(fraction: f32) -> Option<Sleep> {
    let slot = (fraction.clamp(0., 1.) * SLEEP_LAST as f32).round() as usize;
    match slot {
        0 => None,
        SLEEP_LAST => Some(Sleep::EndOfTrack),
        slot => Some(Sleep::After(Duration::from_secs(slot_minute(slot) * 60))),
    }
}

fn minute_slot(minutes: u64) -> usize {
    let minutes = minutes.clamp(SLEEP_MIN_MINUTES, SLEEP_MAX_MINUTES);
    let earlier_magnets = SLEEP_MAGNETS
        .iter()
        .filter(|magnet| **magnet < minutes)
        .count();
    let width = match SLEEP_MAGNETS.contains(&minutes) {
        true => SLEEP_MAGNET_WEIGHT,
        false => 1,
    };
    (minutes - SLEEP_MIN_MINUTES + 1) as usize
        + earlier_magnets * (SLEEP_MAGNET_WEIGHT - 1)
        + (width - 1) / 2
}

fn slot_minute(slot: usize) -> u64 {
    let mut first = 1;
    for minute in SLEEP_MIN_MINUTES..=SLEEP_MAX_MINUTES {
        let width = match SLEEP_MAGNETS.contains(&minute) {
            true => SLEEP_MAGNET_WEIGHT,
            false => 1,
        };
        if slot < first + width {
            return minute;
        }
        first += width;
    }
    SLEEP_MAX_MINUTES
}

/// The crossfade length a drag at `fraction` of the slider points at, rounded to half a second
/// so the label reads a round number, and off only at the very left.
fn snap_crossfade(fraction: f32, high: u32) -> u32 {
    let milliseconds = (fraction.clamp(0., 1.) * high as f32).round() as u32;
    let stepped = (milliseconds + CROSSFADE_STEP / 2) / CROSSFADE_STEP * CROSSFADE_STEP;
    stepped.min(high)
}

fn crossfade_label(milliseconds: u32) -> SharedString {
    match milliseconds {
        0 => t!("settings-crossfade-off"),
        length => t!(
            "settings-crossfade-value",
            seconds = f64::from(length) / 1000.
        ),
    }
}

fn sleep_label(sleep: Option<Sleep>) -> SharedString {
    match sleep {
        Some(Sleep::EndOfTrack) => t!("settings-sleep-end-of-track"),
        Some(Sleep::After(after)) => t!("settings-sleep-minutes", count = after.as_secs() / 60),
        None => t!("settings-sleep-off"),
    }
}

/// The Fluent key naming a stream format, where `None` keeps the format the server sends.
pub(super) fn quality_key(quality: Quality) -> &'static str {
    match quality {
        Quality::HiRes => "settings-stream-quality-hi-res",
        Quality::Lossless => "settings-stream-quality-lossless",
        Quality::High => "settings-stream-quality-high",
        Quality::Normal => "settings-stream-quality-normal",
        Quality::Low => "settings-stream-quality-low",
    }
}

/// What a level streams as, such as "FLAC, up to 24-bit 192 kHz" or "AAC, 320 kbps".
pub(super) fn encoding_label(offer: &Offer) -> SharedString {
    let lossy = |codec: &str, kbps: u32| match offer.up_to {
        true => t!(
            "settings-stream-quality-lossy-up-to",
            codec = codec.to_owned(),
            kbps = i64::from(kbps)
        ),
        false => t!(
            "settings-stream-quality-lossy",
            codec = codec.to_owned(),
            kbps = i64::from(kbps)
        ),
    };
    match offer.encoding {
        Encoding::Flac { depth, rate } => {
            // 44100 reads as 44.1 and 192000 as 192
            let khz = match rate % 1000 {
                0 => (rate / 1000).to_string(),
                _ => format!("{:.1}", f64::from(rate) / 1000.0),
            };
            match offer.up_to {
                true => t!(
                    "settings-stream-quality-flac-up-to",
                    depth = i64::from(depth),
                    rate = khz
                ),
                false => t!(
                    "settings-stream-quality-flac",
                    depth = i64::from(depth),
                    rate = khz
                ),
            }
        }
        Encoding::Aac { kbps } => lossy("AAC", kbps),
        Encoding::Vorbis { kbps } => lossy("Ogg Vorbis", kbps),
        Encoding::Mp3 { kbps } => lossy("MP3", kbps),
        Encoding::Opus { kbps } => lossy("Opus", kbps),
        // No service offers these. They name a local file's encoding in the signal path.
        Encoding::Alac { .. } => t!("signal-path-codec-alac"),
        Encoding::Pcm { .. } => t!("signal-path-codec-pcm"),
        Encoding::Other => t!("signal-path-codec-other"),
    }
}

pub(super) fn codec_key(codec: Option<Codec>) -> &'static str {
    match codec {
        None => "settings-stream-format-original",
        Some(Codec::Mp3) => "settings-stream-format-mp3",
        Some(Codec::Opus) => "settings-stream-format-opus",
        Some(Codec::Aac) => "settings-stream-format-aac",
    }
}

pub(super) fn bitrate_label(bitrate: Option<u32>) -> SharedString {
    match bitrate {
        Some(kbps) => t!("unit-kbps", value = i64::from(kbps)),
        None => t!("settings-stream-bitrate-unlimited"),
    }
}

/// About how much data an hour at a bitrate ceiling takes, said under it in the picker.
pub(super) fn bitrate_detail(bitrate: Option<u32>) -> SharedString {
    match bitrate {
        // kilobits a second over an hour, in megabytes
        Some(kbps) => t!(
            "settings-stream-bitrate-hourly",
            megabytes = i64::from(kbps * 3600 / 8 / 1000)
        ),
        None => t!("settings-stream-bitrate-unlimited-detail"),
    }
}

/// A rising row of `steps` bars with the first `rank + 1` lit, the way a quality card shows how
/// far up the ladder its level stands.
fn signal(rank: usize, steps: usize, cx: &App) -> Div {
    let theme = cx.theme();

    div()
        .size_full()
        .flex()
        .items_end()
        .justify_center()
        .gap(theme.metrics.pad / 2.)
        .pb(theme.metrics.pad * 1.5)
        .children((0..steps).map(|step| {
            div()
                .w(theme.metrics.pad)
                .h(relative(0.2 + 0.5 * (step + 1) as f32 / steps as f32))
                .rounded(theme.metrics.pad / 4.)
                .bg(match step <= rank {
                    true => theme.foreground,
                    false => theme.muted,
                })
        }))
}
