//! The customize page, which stands in for the page while the bars are arranged.
//!
//! It holds every item no slot has, as jiggling tiles to drag into the title bar, the sidebar or
//! the player bar around it. An item dragged out of a bar and dropped anywhere on the page leaves
//! its bar, and a click on a tile puts its item back where it usually stands.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, Render, SharedString, Window, div};
use i18n::t;
use router::{Destination, navigate};
use state::{AppSettings, Item, Sonora};
use ui::{ActiveTheme as _, Button, Perch, Text, Tipped as _};

use crate::chrome::Chrome;
use crate::chrome::panels::{self, glyph_turned, jiggle, lifted, offered, seed, sway};

/// A tile's side as a share of a control's height, and its corner as a share of the theme's
/// radius.
const TILE: f32 = 2.;
const TILE_RADIUS: f32 = 2.;
/// How far a tile bobs up and down as it jiggles, as a share of the pad metric.
const BOB: f32 = 0.12;
/// How faded a tile is while it is picked up.
const LIFTED: f32 = 0.3;

pub(crate) struct CustomizeView {
    settings: Entity<AppSettings>,
}

impl CustomizeView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        Self { settings }
    }

    /// One item waiting on the page, which a drag takes into a slot and a click adds to the slot
    /// it usually stands in. Its name shows on hover and to screen readers, never as a caption.
    fn tile(&self, item: Item, index: usize, count: usize, cx: &App) -> AnyElement {
        let theme = *cx.theme();
        let name = i18n::lookup(panels::label(item), None);
        let seed = seed(item) + index;
        let turn = jiggle(seed, cx);
        // The bob runs a quarter sway behind the tilt, so a tile rocks rather than nods.
        let bob = theme.metrics.pad * BOB * sway(seed, 0.25, cx);
        let side = theme.metrics.control * TILE;

        let tile = div()
            .id(SharedString::from(format!("customize-{}", item.id())))
            .role(Role::Button)
            .aria_label(t!("panels-add", name = name.as_ref()))
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .tip_label(name, Perch::Below)
            .relative()
            .top(bob)
            .pixel_snap(false)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(side)
            .rounded(theme.radius * TILE_RADIUS)
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .hover(|style| style.bg(theme.secondary_hover))
            .shadow_sm()
            .cursor_grab()
            .when(lifted(item, None, cx), |this| this.opacity(LIFTED))
            .child(glyph_turned(
                item,
                theme.text(Text::Title),
                theme.foreground,
                turn,
            ))
            .on_click(move |_, _, cx| panels::add(item, cx));
        offered(item, tile).into_any_element()
    }
}

impl Render for CustomizeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panels::animate(window, cx);
        let theme = *cx.theme();
        let offers = self.settings.read(cx).panels().unplaced();
        let count = offers.len();
        let tiles: Vec<AnyElement> = offers
            .into_iter()
            .enumerate()
            .map(|(index, item)| self.tile(item, index, count, cx))
            .collect();

        let page = div()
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
                    .justify_center()
                    .gap_4()
                    .max_w(theme.metrics.cover * 4.)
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
            );
        panels::discards(page)
    }
}

/// Leaves the customize page for the page it was opened from, or Home when it was the first.
pub(crate) fn done(cx: &mut App) {
    match router::trail(cx).read(cx).can_go_back() {
        true => router::back(cx),
        false => navigate(Destination::Home, cx),
    }
}
