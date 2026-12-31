use std::num::NonZeroU16;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, SharedString, div};
use i18n::t;
use state::{FullscreenControlsAutohide, SideTab};
use ui::{Button, MenuItem, Picker, Switch, VisualizerStyle};

use super::{Group, Row, SettingsView, Slot};
use crate::shared::row_button::RowButton as _;

/// The views of the fullscreen player the visualizer can be drawn in, with the id each one's
/// menu item goes by and the key of its name. `None` is the cover alone.
const SCREENS: [(Option<SideTab>, &str, &str); 3] = [
    (None, "visualizer-screen-cover", "fullscreen-artwork"),
    (
        Some(SideTab::Lyrics),
        "visualizer-screen-lyrics",
        "lyrics-title",
    ),
    (
        Some(SideTab::Queue),
        "visualizer-screen-queue",
        "queue-title",
    ),
];
const AUTOHIDE: &str = "fullscreen-controls-autohide";
const IDLE: &str = "idle-fullscreen";
/// The waits the idle picker offers, in minutes, after Off.
const IDLE_MINUTES: [u16; 6] = [1, 2, 5, 10, 15, 30];
const VISUALIZER: &str = "visualizer";

impl SettingsView {
    /// The Now playing page, which stands beside its preview where the column has room: what
    /// fills the view and how the spectrum draws, then how the controls and the window behave.
    /// The preview shows every choice, so none needs a picture of its own.
    pub(super) fn now_playing_groups(&self, cx: &App) -> Vec<Group> {
        let shown = self.settings.read(cx).visualizer_style().shown();
        vec![
            Group::untitled()
                .rows([Slot::Ambient, Slot::Visualizer])
                .rows(
                    shown
                        .then_some([Slot::VisualizerScreens, Slot::VisualizerAbsolute])
                        .into_iter()
                        .flatten(),
                ),
            Group::untitled().rows([
                Slot::FullscreenControlsAutohide,
                Slot::IdleFullscreen,
                Slot::OsFullscreen,
            ]),
        ]
    }

    /// The fullscreen background sampled from the cover and its drift, as two chips. It carries
    /// the cover's hues itself, so fullscreen tints from the artwork with the adaptive theme off
    /// as well. The drift needs the field, so its chip is held while the field is off.
    pub(super) fn ambient_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.settings.read(cx);
        let ambient = settings.ambient();
        let motion = settings.ambient_motion();

        let field = Button::new("ambient")
            .icon("icons/palette.svg")
            .chip(
                t!("settings-ambient-short"),
                Some(t!("settings-ambient")),
                ambient,
                cx,
            )
            .tooltip("settings-ambient-detail")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_ambient(!ambient, cx));
            }));
        let drift = Button::new("ambient-motion")
            .icon("icons/loader-circle.svg")
            .chip(
                t!("settings-ambient-motion-short"),
                Some(t!("settings-ambient-motion")),
                motion && ambient,
                cx,
            )
            .disabled(!ambient)
            .tooltip("settings-ambient-motion-detail")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_ambient_motion(!motion, cx));
            }));

        Row::new(
            t!("settings-group-background"),
            div().flex().items_center().gap_2().children([field, drift]),
        )
        .into_any_element()
    }

    /// How the spectrum is drawn behind the fullscreen artwork, off included, as a picker,
    /// which keeps the row narrow enough to stand beside the preview in every language. The
    /// preview beside it shows the style chosen. While Soloist plays Spotify a red warning
    /// stands before the picker, saying the moment the pointer reaches it that the visualizer
    /// follows local files only, since Soloist's sound never passes through Sonora.
    pub(super) fn visualizer_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).visualizer_style();

        let picker = Picker::new(VISUALIZER, &self.popovers, chosen.label())
            .width(Picker::NARROW)
            .items(VisualizerStyle::ALL.map(|style| {
                MenuItem::new(style.id(), style.label())
                    .selected(style == chosen)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings
                            .update(cx, |settings, cx| settings.set_visualizer_style(style, cx));
                        this.popovers.close();
                        cx.notify();
                    }))
            }));

        let row = Row::picker(t!("settings-visualizer"), picker);
        match self.local_only(cx) {
            Some(note) => row.warning(note),
            None => row,
        }
        .into_any_element()
    }

    /// Which views of the fullscreen player draw the visualizer. The menu stays open so several
    /// can be flipped in a row.
    pub(super) fn visualizer_screens_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let screens = self.settings.read(cx).visualizer_screens();
        let picker = Picker::new(
            "visualizer-screens",
            &self.popovers,
            t!("settings-visualizer-screens-pick"),
        )
        .width(Picker::NARROW)
        .sticky()
        .items(SCREENS.map(|(panel, id, name)| {
            let shown = screens.contains(panel);
            MenuItem::new(id, i18n::lookup(name, None))
                .selected(shown)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.set_visualizer_screen(panel, !shown, cx);
                    });
                    cx.notify();
                }))
        }));

        Row::picker(t!("settings-visualizer-screens"), picker).into_any_element()
    }

    pub(super) fn visualizer_absolute_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).visualizer_absolute();

        Row::switch(
            t!("settings-visualizer-absolute"),
            Switch::new("visualizer-absolute", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_visualizer_absolute(!on, cx));
            })),
        )
        .into_any_element()
    }

    /// When the fullscreen controls step aside, as a picker, which keeps the row narrow enough to
    /// stand beside the preview.
    pub(super) fn fullscreen_controls_autohide_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).fullscreen_controls_autohide();

        let picker = Picker::new(AUTOHIDE, &self.popovers, i18n::lookup(chosen.key(), None))
            .width(Picker::NARROW)
            .items(FullscreenControlsAutohide::ALL.map(|choice| {
                MenuItem::new(choice.id(), i18n::lookup(choice.key(), None))
                    .selected(choice == chosen)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.update(cx, |settings, cx| {
                            settings.set_fullscreen_controls_autohide(choice, cx)
                        });
                        this.popovers.close();
                        cx.notify();
                    }))
            }));

        Row::picker(t!("settings-fullscreen-controls-autohide"), picker).into_any_element()
    }

    /// How long the window sits untouched while music plays before Now playing fills it, off
    /// included, as a picker like the one above it.
    pub(super) fn idle_fullscreen_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).idle_fullscreen();

        let choices = std::iter::once(None).chain(IDLE_MINUTES.map(NonZeroU16::new));
        let picker = Picker::new(IDLE, &self.popovers, idle_label(chosen))
            .width(Picker::NARROW)
            .items(choices.map(|minutes| {
                let id = minutes.map_or(0, |minutes| usize::from(minutes.get()));
                MenuItem::new((IDLE, id), idle_label(minutes))
                    .selected(minutes == chosen)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings
                            .update(cx, |settings, cx| settings.set_idle_fullscreen(minutes, cx));
                        this.popovers.close();
                        cx.notify();
                    }))
            }));

        Row::picker(t!("settings-idle-fullscreen"), picker)
            .detail(t!("settings-idle-fullscreen-detail"))
            .into_any_element()
    }

    pub(super) fn os_fullscreen_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).os_fullscreen();

        Row::switch(
            t!("settings-os-fullscreen"),
            Switch::new("os-fullscreen", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_os_fullscreen(!on, cx));
            })),
        )
        .into_any_element()
    }
}

fn idle_label(minutes: Option<NonZeroU16>) -> SharedString {
    match minutes {
        Some(minutes) => t!("settings-idle-fullscreen-minutes", count = minutes.get()),
        None => t!("settings-idle-fullscreen-off"),
    }
}
