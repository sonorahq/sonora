//! The card of one player bar layout, for the choice in Settings and in the setup.

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, Hsla, Pixels, Window, div, linear_color_stop, linear_gradient, relative,
};
use state::{PlayerBarIsland, PlayerBarLayout, Sonora};
use ui::{ActiveTheme as _, OptionCard, Smooth as _};

/// How much of the page a transparent bar's miniature lets through. The real bar is far more
/// solid, but at a thumbnail's size only a thin fill shows that the page runs on under it.
const SEE_THROUGH: f32 = 0.55;
type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// One of the layouts of the player bar as a miniature `height` tall with its name under it. The
/// bar in it floats as an island and lets the page through when the settings say so. Compact
/// cannot be chosen beside an island, since the bar draws it as classic then, and its card keeps
/// the bar along the window's foot that it comes back as.
#[derive(IntoElement)]
pub(crate) struct LayoutCard {
    layout: PlayerBarLayout,
    height: Pixels,
    selected: bool,
    on_click: Option<Click>,
}

impl LayoutCard {
    pub(crate) fn new(layout: PlayerBarLayout, height: Pixels) -> Self {
        Self {
            layout,
            height,
            selected: false,
            on_click: None,
        }
    }

    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for LayoutCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            layout,
            height,
            selected,
            on_click,
        } = self;
        let settings = Sonora::global(cx).settings.read(cx);
        let transparent = settings.player_bar_translucent();
        let island = settings.player_bar_island() != PlayerBarIsland::Off;
        let held = island && layout == PlayerBarLayout::Compact;
        let name = i18n::lookup(layout.key(), None);
        let place = PlayerBarLayout::ALL.iter().position(|at| *at == layout);
        OptionCard::new(layout.id())
            .aria_position_in_set(place.unwrap_or_default() + 1)
            .aria_size_of_set(PlayerBarLayout::ALL.len())
            .thumb_height(height)
            .thumb(sketch(layout, island && !held, transparent, height, cx))
            .label(name)
            .selected(selected)
            .disabled(held)
            .when(held, |card| {
                card.tooltip("settings-player-bar-compact-needs-bar")
            })
            .when_some(on_click, OptionCard::on_click)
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
