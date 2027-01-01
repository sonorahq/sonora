use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Hsla, Pixels, Window, div, linear_color_stop, linear_gradient,
    relative,
};
use i18n::t;
use state::{
    DynamicIslandAnchor, DynamicIslandPlace, DynamicIslandSize, PlayerBarIsland, PlayerBarLayout,
    SeekBarStyle,
};
use ui::{ActiveTheme as _, OptionCard, Smooth as _, Switch};

use super::rows::{Announced as _, grid};
use super::{Group, Row, SettingsView, Slot};

/// How much of the page a transparent bar's miniature lets through. The real bar is far more
/// solid, but at a thumbnail's size only a thin fill shows that the page runs on under it.
const SEE_THROUGH: f32 = 0.55;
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
                Slot::DynamicIsland,
                Slot::DynamicIslandPlace,
                Slot::DynamicIslandAnchor,
                Slot::DynamicIslandSize,
                Slot::DynamicIslandToday,
                Slot::DynamicIslandOpen,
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

    /// Miniature layouts share the saved choice with the actual workspace player bar, and float
    /// as islands while the bar may. Compact cannot be chosen then, since the bar draws it as
    /// classic, and its card shows the bar along the window's foot that it comes back as.
    pub(super) fn player_bar_cards(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).player_bar_layout();
        let transparent = self.settings.read(cx).player_bar_translucent();
        let island = self.settings.read(cx).player_bar_island() != PlayerBarIsland::Off;
        let height = cx.theme().metrics.list_row * 1.6;
        grid(PlayerBarLayout::ALL.len() as u16, window, cx)
            .children(
                PlayerBarLayout::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(place, layout)| {
                        let held = island && layout == PlayerBarLayout::Compact;
                        OptionCard::new(layout.id())
                            .choice(
                                i18n::lookup(layout.key(), None),
                                layout == chosen,
                                place,
                                PlayerBarLayout::ALL.len(),
                            )
                            .thumb_height(height)
                            .thumb(sketch(layout, island && !held, transparent, height, cx))
                            .label(i18n::lookup(layout.key(), None))
                            .selected(layout == chosen)
                            .disabled(held)
                            .when(held, |card| {
                                card.tooltip("settings-player-bar-compact-needs-bar")
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.update(cx, |settings, cx| {
                                    settings.set_player_bar_layout(layout, cx);
                                });
                            }))
                    }),
            )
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

    pub(super) fn dynamic_island_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).dynamic_island();
        Row::switch(
            t!("settings-dynamic-island"),
            Switch::new("dynamic-island", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_dynamic_island(!on, cx));
            })),
        )
        .detail(t!("settings-dynamic-island-detail"))
        .into_any_element()
    }

    pub(super) fn dynamic_island_place_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.settings.read(cx);
        let on = settings.dynamic_island();
        let chosen = settings.dynamic_island_place();
        let choices = ui::TabBar::segmented(
            "dynamic-island-place",
            DynamicIslandPlace::ALL.map(|place| (place, i18n::lookup(place.key(), None))),
            chosen,
            cx.listener(|this, place: &DynamicIslandPlace, _, cx| {
                let place = *place;
                this.settings.update(cx, |settings, cx| {
                    settings.set_dynamic_island_place(place, cx)
                });
            }),
        )
        .flex_none();
        Row::new(
            t!("settings-dynamic-island-place"),
            choices
                .name(t!("settings-dynamic-island-place"))
                .into_any_element(),
        )
        .detail(match on {
            true => t!("settings-dynamic-island-place-detail"),
            false => t!("settings-dynamic-island-needs-island"),
        })
        .into_any_element()
    }

    pub(super) fn dynamic_island_anchor_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).dynamic_island_anchor();
        let choices = ui::TabBar::segmented(
            "dynamic-island-anchor",
            DynamicIslandAnchor::ALL.map(|anchor| (anchor, i18n::lookup(anchor.key(), None))),
            chosen,
            cx.listener(|this, anchor: &DynamicIslandAnchor, _, cx| {
                let anchor = *anchor;
                this.settings.update(cx, |settings, cx| {
                    settings.set_dynamic_island_anchor(anchor, cx)
                });
            }),
        )
        .flex_none();
        Row::new(
            t!("settings-dynamic-island-anchor"),
            choices
                .name(t!("settings-dynamic-island-anchor"))
                .into_any_element(),
        )
        .detail(t!("settings-dynamic-island-anchor-detail"))
        .into_any_element()
    }

    pub(super) fn dynamic_island_size_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).dynamic_island_size();
        let choices = ui::TabBar::segmented(
            "dynamic-island-size",
            DynamicIslandSize::ALL.map(|size| (size, i18n::lookup(size.key(), None))),
            chosen,
            cx.listener(|this, size: &DynamicIslandSize, _, cx| {
                let size = *size;
                this.settings.update(cx, |settings, cx| {
                    settings.set_dynamic_island_size(size, cx)
                });
            }),
        )
        .flex_none();
        Row::new(
            t!("settings-dynamic-island-size"),
            choices
                .name(t!("settings-dynamic-island-size"))
                .into_any_element(),
        )
        .detail(t!("settings-dynamic-island-size-detail"))
        .into_any_element()
    }

    pub(super) fn dynamic_island_today_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).dynamic_island_today();
        Row::switch(
            t!("settings-dynamic-island-today"),
            Switch::new("dynamic-island-today", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_dynamic_island_today(!on, cx);
                });
            })),
        )
        .detail(t!("settings-dynamic-island-today-detail"))
        .into_any_element()
    }

    pub(super) fn dynamic_island_open_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).dynamic_island_open();
        Row::switch(
            t!("settings-dynamic-island-open"),
            Switch::new("dynamic-island-open", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_dynamic_island_open(!on, cx);
                });
            })),
        )
        .detail(t!("settings-dynamic-island-open-detail"))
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

/// A still miniature of a page and its player bar, `height` tall. The page is placed in
/// proportions of the thumbnail and the bar in flex rows sized from `height`, so the bar's
/// pieces stay centred on one line whatever width the settings column gives the card. The
/// page runs on under the bar, which shows it through while `transparent` and stands on the
/// chrome's colour, as the real bar does, while not. As an `island` the bar floats as a pill.
fn sketch(
    layout: PlayerBarLayout,
    island: bool,
    transparent: bool,
    height: Pixels,
    cx: &App,
) -> Div {
    let theme = *cx.theme();
    let radius = theme.radius * 0.25;
    let ink = theme.foreground.opacity(0.6);
    let muted = theme.muted_foreground.opacity(0.4);
    // The island's pill is as low as the minimal row in every layout, its seek line slim.
    let bar = height
        * match (island, layout) {
            (true, _) | (false, PlayerBarLayout::Minimal) => 0.3,
            (false, PlayerBarLayout::Compact) => 0.26,
            (false, PlayerBarLayout::Classic | PlayerBarLayout::Centered) => 0.34,
        };
    let gap = height * 0.06;
    let title = height * 0.035;
    let line = height * 0.025;

    // A full-height bar keeps its cover well inside its height, as the real bar does around a
    // row-sized cover. The compact bar is about as tall as its cover.
    let cover_side = bar
        * match layout {
            PlayerBarLayout::Classic | PlayerBarLayout::Centered => 0.6,
            PlayerBarLayout::Compact | PlayerBarLayout::Minimal => 0.7,
        };
    let cover = div()
        .flex_none()
        .size(cover_side)
        .smooth(radius)
        .bg(theme.primary.opacity(0.6));
    let details = |centered: bool| {
        div()
            .flex()
            .flex_col()
            .when(centered, |this| this.items_center())
            .gap(title)
            .child(stroke(0.8, title, ink, radius))
            .child(stroke(0.55, line, muted, radius))
    };
    let seek = div()
        .relative()
        .w_full()
        .h(line)
        .smooth(radius)
        .bg(muted)
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .h_full()
                .w(relative(0.4))
                .smooth(radius)
                .bg(ink),
        );
    let sound = |width: f32| {
        div()
            .flex()
            .justify_end()
            .child(stroke(width, line, muted, radius))
    };

    // The island floats clear of the thumbnail's edges as a pill, its end marks set in from its
    // round ends. A bar spans the thumbnail.
    let panel = div()
        .absolute()
        .h(bar)
        .flex()
        .items_center()
        .gap(gap)
        .border_color(theme.border)
        .map(|panel| match island {
            true => panel
                .bottom(gap)
                .left(gap * 2.)
                .right(gap * 2.)
                .px(bar * 0.3)
                .rounded(bar / 2.)
                .border_1(),
            false => panel.bottom_0().w_full().px(gap).border_t_1(),
        })
        .map(|panel| match (transparent, island) {
            (true, _) => panel.bg(theme.popover.opacity(SEE_THROUGH)),
            (false, true) => panel.bg(theme.popover),
            (false, false) => panel.bg(theme.sidebar),
        });
    let panel = match layout {
        PlayerBarLayout::Classic => panel
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(gap)
                    .child(cover)
                    .child(details(false).flex_1().min_w_0()),
            )
            .child(
                div()
                    .w(relative(0.3))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(gap * 0.6)
                    .child(transport(height, cx))
                    .child(seek),
            )
            .child(sound(0.5).flex_1()),
        PlayerBarLayout::Centered => panel
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(gap)
                    .child(cover)
                    .child(transport(height, cx)),
            )
            .child(
                div()
                    .w(relative(0.3))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(gap * 0.6)
                    .child(details(true).w_full())
                    .child(seek),
            )
            .child(sound(0.5).flex_1()),
        PlayerBarLayout::Compact => panel
            .child(cover)
            .child(details(false).w(relative(0.14)))
            .child(transport(height, cx))
            .child(div().flex_1().child(seek))
            .child(sound(1.).w(relative(0.12))),
        // The cover and title sit over the seek line, all three small enough to share the pill's
        // height, with the tools after them as marks like the transport's.
        PlayerBarLayout::Minimal => panel
            .child(transport(height, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(title)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(gap * 0.6)
                            .child(
                                div()
                                    .flex_none()
                                    .size(bar * 0.4)
                                    .smooth(radius)
                                    .bg(theme.primary.opacity(0.6)),
                            )
                            .child(details(false).flex_1().min_w_0()),
                    )
                    .child(seek),
            )
            .child(transport(height, cx)),
    };
    // Under the island the page fades into its own colour, the way it does in the window.
    let fade = island.then(|| {
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(bar + gap * 2.)
            .bg(linear_gradient(
                180.,
                linear_color_stop(theme.background.opacity(0.), 0.),
                linear_color_stop(theme.background, 0.7),
            ))
    });

    div()
        .relative()
        .size_full()
        .bg(theme.background)
        .child(tile([0.05, 0.10, 0.35, 0.05], muted, radius))
        .children((0..4).map(|index| {
            tile(
                [0.05 + index as f32 * 0.24, 0.28, 0.18, 0.72],
                theme.primary.opacity(0.15),
                radius,
            )
        }))
        .children(fade)
        .child(panel)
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

/// One block of the page behind the bar, placed in proportions of the thumbnail.
fn tile([left, top, width, height]: [f32; 4], fill: Hsla, radius: Pixels) -> Div {
    div()
        .absolute()
        .left(relative(left))
        .top(relative(top))
        .w(relative(width))
        .h(relative(height))
        .smooth(radius)
        .bg(fill)
}

/// A line of text or a level in the bar, `width` of its slot across and `thickness` tall.
fn stroke(width: f32, thickness: Pixels, fill: Hsla, radius: Pixels) -> Div {
    div()
        .w(relative(width))
        .h(thickness)
        .smooth(radius)
        .bg(fill)
}

/// Three muted marks that suggest the playback buttons without drawing the live icons.
fn transport(height: Pixels, cx: &App) -> Div {
    let theme = cx.theme();
    let mark = height * 0.07;
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(mark * 0.8)
        .children((0..3).map(|_| {
            div()
                .size(mark)
                .smooth(theme.radius * 0.15)
                .bg(theme.muted_foreground.opacity(0.45))
        }))
}
