//! Who listens to a song the most, as its page shows where the provider ranks fans.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, ElementId, FontWeight, SharedString, Window, div};
use i18n::t;
use music::{Fan, Fans};
use router::Link as _;
use state::{Shelf, SongDetail};
use ui::{ActiveTheme as _, Button, Glowing as _, Label, TabBar, Text, tabular};

use super::rail::Rail;
use crate::chrome::jam;
use crate::shared::cells;
use crate::shared::text::short;

/// How wide a fan's place on the board is, in the small text it is set in, so one to five line up.
const PLACE: f32 = 1.2;

/// Who played the song the most, of all time or in its first days as the tabs pick. The pick of the board is kept per song, so another song opens
/// on its top fans again.
#[derive(IntoElement)]
pub(crate) struct FansBoard {
    /// What the board's own state is kept under, which names the song.
    key: ElementId,
    shelf: Shelf,
    fans: Fans,
}

impl FansBoard {
    /// The board of the song `detail` has open, or `None` when its provider ranks no fans.
    pub(crate) fn of(detail: &SongDetail) -> Option<Self> {
        let id = detail.id()?;
        let fans = detail.fans().cloned()?;
        if fans.top.is_empty() && fans.first.is_empty() {
            return None;
        }
        Some(Self {
            key: SharedString::from(format!("song-fans-{id}")).into(),
            shelf: Shelf::of_track(id),
            fans,
        })
    }
}

impl RenderOnce for FansBoard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let pad = theme.metrics.pad;
        let shelf = self.shelf;
        let first_picked = window.use_keyed_state(self.key, cx, |_, _| false);
        let (top, first) = (!self.fans.top.is_empty(), !self.fans.first.is_empty());
        let showing_first = first && (*first_picked.read(cx) || !top);
        let tab = |id: &'static str, label: SharedString, choice: bool| {
            let picked = first_picked.clone();
            Button::new(id)
                .small()
                .ghost()
                .label(label)
                .selected(showing_first == choice)
                .on_click(move |_, _, cx| {
                    picked.update(cx, |picked, cx| {
                        *picked = choice;
                        cx.notify();
                    });
                })
        };
        let tabs = (top && first).then(|| {
            TabBar::new("song-fans-boards")
                .name(t!("song-fans-boards"))
                .flex_none()
                .items([
                    tab("song-fans-top", t!("song-fans-top"), false),
                    tab("song-fans-first", t!("song-fans-first"), true),
                ])
        });
        let (fans, caption) = match showing_first {
            true => (
                &self.fans.first,
                t!("song-fans-first-caption", days = self.fans.first_days),
            ),
            false => (&self.fans.top, t!("song-fans-top-caption")),
        };

        div()
            .id("song-fans")
            .role(Role::Group)
            .aria_label(t!("song-fans"))
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .min_w_0()
                    .child(Rail::head("song-fans-heading", t!("song-fans")))
                    .children(tabs),
            )
            .child(
                Label::new(caption)
                    .spoken("song-fans-caption")
                    .min_w_0()
                    .truncate()
                    .pb_2()
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground),
            )
            // the rows pad themselves for their hover, so they step out by as much
            .child(
                div().flex().flex_col().mx(-pad).children(
                    fans.iter()
                        .enumerate()
                        .map(|(place, fan)| fan_row(place, fan, shelf, cx)),
                ),
            )
    }
}

/// One row of the board: the fan's place, face and name, and how many times they played the
/// song. It opens their page.
fn fan_row(place: usize, fan: &Fan, shelf: Shelf, cx: &App) -> AnyElement {
    let theme = *cx.theme();
    let name = SharedString::from(fan.who.name.clone());
    let shown = short(fan.plays);
    let plays = t!("song-fan-plays", count = fan.plays, shown = shown.as_ref());
    div()
        .id(("song-fan", place))
        // the link role comes from `Link`, with the plays read after the name
        .aria_label(name.clone())
        .aria_description(plays.clone())
        .flex()
        .items_center()
        .min_w_0()
        .gap_3()
        .px(theme.metrics.pad)
        .py(theme.metrics.pad / 2.)
        .rounded(theme.radius)
        .child(
            div()
                .flex_none()
                .w(theme.text(Text::Small) * PLACE)
                .whitespace_nowrap()
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .font_features(tabular())
                .child(SharedString::from((place + 1).to_string())),
        )
        .child(jam::adder_face(&fan.who, theme.metrics.thumb))
        .child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name),
                )
                .when(fan.verified, |this| {
                    this.child(
                        gpui::svg()
                            .flex_none()
                            .size(theme.text(Text::Small))
                            .path(icons::path("icons/circle-check.svg"))
                            .text_color(theme.primary),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .font_features(tabular())
                .child(plays),
        )
        .cursor_pointer()
        .link(cells::account(fan.who.id.clone(), shelf, cx))
        .glowed(theme.secondary_hover)
        .into_any_element()
}
