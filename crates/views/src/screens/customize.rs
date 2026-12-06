//! The customize page, which stands in for the page while the bars are arranged.
//!
//! It holds every item no slot has, as captioned tiles to drag into the title bar, the sidebar
//! or the player bar around it. An item dragged out of a bar and let go anywhere off the bars
//! leaves its bar.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, Render, SharedString, Window, div};
use i18n::t;
use router::{Destination, navigate};
use state::{AppSettings, Item, Sonora};
use ui::{ActiveTheme as _, Button, Flight, Springs};

use crate::chrome::Chrome;
use crate::chrome::panels::{
    self, Shape, figure, flying, landing, landing_spot, lifted, offered, tile_size,
};

/// The most tiles a row of the page holds.
const COLUMNS: usize = 5;
/// The room between two tiles, as a share of the pad metric.
const GAP: f32 = 1.5;

pub(crate) struct CustomizeView {
    settings: Entity<AppSettings>,
}

impl CustomizeView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        panels::install(cx);
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        Self { settings }
    }

    /// One item waiting on the page, captioned with its name, which a drag takes into the slot
    /// and the place the listener picks. It hides while it is held, unless it is the separator,
    /// which the page always offers.
    fn tile(&self, item: Item, index: usize, count: usize, cx: &App) -> AnyElement {
        let theme = *cx.theme();
        let name = i18n::lookup(panels::label(item), None);
        let size = tile_size(cx);
        let held = lifted(item, cx) && !item.repeats();

        let tile = figure(item, Shape::Tile.pose(size, cx), cx)
            .id(SharedString::from(format!("customize-{}", item.id())))
            .role(Role::ListItem)
            .aria_label(name)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .border_1()
            .border_color(theme.border)
            .hover(|style| style.bg(theme.secondary_hover))
            .cursor_grab()
            .when(held, |this| this.invisible());
        let tile = offered(item, size, tile)
            .children(landing_spot(item, Shape::Tile, cx))
            .when(landing(item, cx), |this| this.invisible());
        // A held tile leaves its flight behind, so it does not slide while it is away.
        if held {
            return tile.into_any_element();
        }
        Flight::new(
            SharedString::from(format!("customize-flight-{}", item.id())),
            tile,
        )
        .unscaled()
        .above()
        .spring(Springs::REORDER)
        .into_any_element()
    }
}

impl Render for CustomizeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panels::animate(window, cx);
        let theme = *cx.theme();
        let offers = self.settings.read(cx).panels().unplaced();
        let count = offers.len();
        // The tiles fill as few rows as they can and split them evenly, so no row is left with
        // one tile under a full one.
        let rows = count.div_ceil(COLUMNS).max(1);
        let columns = count.div_ceil(rows).max(1);
        let gap = theme.metrics.pad * GAP;
        let width = tile_size(cx).width * columns as f32 + gap * (columns - 1) as f32;
        let tiles: Vec<AnyElement> = offers
            .into_iter()
            .enumerate()
            .map(|(index, item)| self.tile(item, index, count, cx))
            .collect();

        div()
            .id("customize")
            .role(Role::Region)
            .aria_label(t!("panels-title"))
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme.metrics.inset)
            .p(theme.metrics.inset)
            .pb(theme.metrics.inset + Chrome::bottom(cx))
            .child(
                div()
                    .id("customize-offers")
                    .role(Role::List)
                    .aria_label(t!("panels-offers"))
                    .flex()
                    .flex_wrap()
                    .gap(gap)
                    .w(width)
                    .children(tiles),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("customize-restore")
                            .ghost()
                            .icon("icons/undo-2.svg")
                            .label(t!("panels-restore"))
                            .on_click(|_, _, cx| panels::restore(cx)),
                    )
                    .child(
                        Button::new("customize-done")
                            .primary()
                            .label(t!("panels-done"))
                            .on_click(|_, _, cx| done(cx)),
                    ),
            )
            .children(flying(window, cx))
            .child(panels::catcher())
    }
}

/// Leaves the customize page for the page it was opened from, or Home when it was the first.
pub(crate) fn done(cx: &mut App) {
    match router::trail(cx).read(cx).can_go_back() {
        true => router::back(cx),
        false => navigate(Destination::Home, cx),
    }
}
