//! The choice of a player bar on its page.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Entity, Pixels, Window, div};
use i18n::t;
use state::{PlayerBarIsland, PlayerBarLayout, Sonora};
use ui::{ActiveTheme as _, Checkbox, Emphasized as _};

use super::words::Voice;
use super::{Flow, Step};
use crate::shared::layout_card::LayoutCard;

/// How tall the miniature of a layout stands, in list rows.
const MINIATURE: f32 = 1.3;

/// The layouts of the player bar as cards, two in a row, and whether the bar floats as an island.
/// They fill `width`. No card is marked until the listener picks one, and a pick changes the bar at once.
#[derive(IntoElement)]
pub(super) struct Bars {
    flow: Entity<Flow>,
    width: Pixels,
}

impl Bars {
    pub(super) fn new(flow: Entity<Flow>, width: Pixels) -> Self {
        Self { flow, width }
    }

    fn card(&self, layout: PlayerBarLayout, cx: &App) -> LayoutCard {
        let chosen = Sonora::global(cx).settings.read(cx).player_bar_layout();
        let flow = self.flow.clone();
        LayoutCard::new(layout, cx.theme().metrics.list_row * MINIATURE)
            .selected(self.flow.read(cx).picked && layout == chosen)
            .on_click(move |_, _, cx| flow.update(cx, |flow, cx| flow.pick_bar(layout, cx)))
    }
}

impl RenderOnce for Bars {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let settings = Sonora::global(cx).settings.clone();
        let island = settings.read(cx).player_bar_island() != PlayerBarIsland::Off;
        div()
            .w(self.width)
            .flex()
            .flex_col()
            .items_start()
            .gap_6()
            .child(
                div()
                    .id("onboarding-bars")
                    .role(Role::RadioGroup)
                    .aria_label(Step::Bar.title())
                    .w_full()
                    .grid()
                    .grid_cols(2)
                    .gap_4()
                    .children(PlayerBarLayout::ALL.map(|layout| self.card(layout, cx))),
            )
            .child(
                Checkbox::new("onboarding-island", island)
                    .label(t!("settings-player-bar-island"))
                    .text_size(Voice::Line.size(cx))
                    .emphasis(Voice::Line.emphasis())
                    .on_click(move |_, _, cx| {
                        let next = match island {
                            true => PlayerBarIsland::Off,
                            false => PlayerBarIsland::Fits,
                        };
                        settings.update(cx, |settings, cx| {
                            settings.set_player_bar_island(next, cx);
                        });
                    }),
            )
    }
}
