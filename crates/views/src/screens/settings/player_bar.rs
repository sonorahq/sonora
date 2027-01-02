use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Div, Window, div, relative};
use i18n::t;
use state::{PlayerBarIsland, PlayerBarLayout, SeekBarStyle};
use ui::{ActiveTheme as _, OptionCard, Switch};

use super::rows::{Announced as _, grid};
use super::{Group, Row, SettingsView, Slot};
use crate::shared::layout_card::LayoutCard;

/// How much of its card a miniature seek line spans, and how far along it the song is.
const SEEK_SPAN: f32 = 0.55;
const SEEK_AT: f32 = 0.4;
/// How thick a miniature seek line draws in each style and how large the classic thumb is, in
/// pads. The bar shows as it stands under a pointer that holds it.
const SEEK_BAR: f32 = 1.125;
const SEEK_TRACK: f32 = 0.5;
const SEEK_THUMB: f32 = 1.5;

impl SettingsView {
    /// The Player bar page: the layout cards under the page's own title, then when the bar
    /// floats as an island and where and the bar's material, and after them the look of the seek
    /// line with its clock.
    pub(super) fn player_bar_groups(&self) -> Vec<Group> {
        vec![
            Group::untitled().cards(Slot::PlayerBarLayout).rows([
                Slot::PlayerBarIsland,
                Slot::PlayerBarIslandPage,
                Slot::PlayerBarTransparent,
            ]),
            Group::new("settings-seek-bar-style")
                .cards(Slot::SeekBarStyle)
                .rows([Slot::PlayerBarTimeLeft]),
        ]
    }

    /// When the bar floats as an island, as one segmented control.
    pub(super) fn player_bar_island_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).player_bar_island();
        let choices = ui::TabBar::segmented(
            "player-bar-island",
            PlayerBarIsland::ALL.map(|island| (island, i18n::lookup(island.key(), None))),
            chosen,
            cx.listener(|this, island: &PlayerBarIsland, _, cx| {
                let island = *island;
                this.settings.update(cx, |settings, cx| {
                    settings.set_player_bar_island(island, cx)
                });
            }),
        )
        .flex_none();
        Row::new(
            t!("settings-player-bar-island"),
            choices
                .name(t!("settings-player-bar-island"))
                .into_any_element(),
        )
        .detail(t!("settings-player-bar-island-detail"))
        .into_any_element()
    }

    /// Whether the island stands in the middle of the page or of the window. The switch stands
    /// held while the bar never floats, since there is no island to place.
    pub(super) fn player_bar_island_page_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.settings.read(cx);
        let on = settings.player_bar_island_page();
        let island = settings.player_bar_island() != PlayerBarIsland::Off;
        Row::switch(
            t!("settings-player-bar-island-page"),
            Switch::new("player-bar-island-page", on)
                .disabled(!island)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.set_player_bar_island_page(!on, cx);
                    });
                })),
        )
        .detail(match island {
            true => t!("settings-player-bar-island-page-detail"),
            false => t!("settings-player-bar-island-page-needs-island"),
        })
        .into_any_element()
    }

    pub(super) fn player_bar_time_left_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).player_bar_time_left();
        Row::switch(
            t!("settings-player-bar-time-left"),
            Switch::new("player-bar-time-left", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_player_bar_time_left(!on, cx);
                });
            })),
        )
        .detail(t!("settings-player-bar-time-left-detail"))
        .into_any_element()
    }

    /// The layout cards, which share the saved choice with the workspace's player bar.
    pub(super) fn player_bar_cards(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).player_bar_layout();
        let height = cx.theme().metrics.list_row * 1.6;
        grid(PlayerBarLayout::ALL.len() as u16, window, cx)
            .children(PlayerBarLayout::ALL.map(|layout| {
                LayoutCard::new(layout, height)
                    .selected(layout == chosen)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.update(cx, |settings, cx| {
                            settings.set_player_bar_layout(layout, cx);
                        });
                    }))
            }))
            .into_any_element()
    }

    /// One card per seek bar style, its thumbnail a seek line between two clocks drawn in it.
    pub(super) fn seek_bar_cards(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).seek_bar_style();
        let height = cx.theme().metrics.list_row * 1.1;
        grid(SeekBarStyle::ALL.len() as u16, window, cx)
            .children(
                SeekBarStyle::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(place, style)| {
                        OptionCard::new(style.id())
                            .choice(
                                i18n::lookup(style.key(), None),
                                style == chosen,
                                place,
                                SeekBarStyle::ALL.len(),
                            )
                            .thumb_height(height)
                            .thumb(seek_sketch(style, cx))
                            .label(i18n::lookup(style.key(), None))
                            .selected(style == chosen)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.update(cx, |settings, cx| {
                                    settings.set_seek_bar_style(style, cx);
                                });
                            }))
                    }),
            )
            .into_any_element()
    }

    /// Explains that transparency also moves the page behind the player bar. The switch stands
    /// off and held while Blur UI is off, since the bar cannot be see-through without it.
    pub(super) fn player_bar_transparent_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.settings.read(cx);
        let on = settings.player_bar_transparent();
        let blur = settings.blur();
        Row::switch(
            t!("settings-player-bar-transparent"),
            Switch::new("player-bar-transparent", on && blur)
                .disabled(!blur)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.set_player_bar_transparent(!on, cx);
                    });
                })),
        )
        .detail(match blur {
            true => t!("settings-player-bar-transparent-detail"),
            false => t!("settings-player-bar-transparent-needs-blur"),
        })
        .into_any_element()
    }
}

/// A still seek line in `style` in the middle of a thumbnail, a mark for a clock at either end.
fn seek_sketch(style: SeekBarStyle, cx: &App) -> Div {
    let theme = *cx.theme();
    let pad = theme.metrics.pad;
    let muted = theme.muted_foreground.opacity(0.3);
    let clock = || {
        div()
            .flex_none()
            .w(pad * 2.)
            .h(pad * 0.5)
            .rounded_full()
            .bg(theme.muted_foreground.opacity(0.4))
    };
    let line = div().relative().w(relative(SEEK_SPAN)).rounded_full();
    let line = match style {
        SeekBarStyle::Fluid => line.h(pad * SEEK_BAR).bg(muted).overflow_hidden().child(
            div()
                .h_full()
                .w(relative(SEEK_AT))
                .rounded_l(pad * SEEK_BAR / 2.)
                .bg(theme.progress_bar),
        ),
        SeekBarStyle::Classic => line
            .h(pad * SEEK_TRACK)
            .bg(muted)
            .child(
                div()
                    .h_full()
                    .w(relative(SEEK_AT))
                    .rounded_full()
                    .bg(theme.progress_bar),
            )
            .child(
                div()
                    .absolute()
                    .top(pad * (SEEK_TRACK - SEEK_THUMB) / 2.)
                    .left(relative(SEEK_AT))
                    .ml(-pad * SEEK_THUMB / 2.)
                    .size(pad * SEEK_THUMB)
                    .rounded_full()
                    .bg(theme.foreground),
            ),
    };

    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(pad)
        .child(clock())
        .child(line)
        .child(clock())
}
