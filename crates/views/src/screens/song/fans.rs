//! Who listens to a song the most, as its page shows where the provider ranks fans.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ElementId, FontWeight, Pixels, SharedString, Window, div, px};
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
/// How many fans the podium raises, and how few a board needs to have one at all.
const PODIUM: usize = 3;
/// How much larger than a row's face the winner's is on the podium.
const WINNER: f32 = 2.;
/// How much larger than a row's face the faces beside the winner are.
const BESIDE: f32 = 1.5;
/// How large the badge with a place is against the small text it is set in.
const BADGE: f32 = 1.5;
/// How wide the ring around the winner's face is.
const RING: Pixels = px(1.5);
/// How far the winner's ring stands off the face, and a place's badge off what is behind it.
const CLEAR: Pixels = px(2.);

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
        let count = fans.len();
        // a board too short for a podium stays a plain list
        let raised = match count >= PODIUM {
            true => PODIUM,
            false => 0,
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
            // the places pad themselves for their hover, so they step out by as much
            .when(raised > 0, |this| {
                // second, first, third: the winner stands in the middle. The places are as
                // tall as the winner's, so the three light up as one row of equal cells
                this.child(
                    div().flex().gap_1().mx(-pad).pb_1().children(
                        [1, 0, 2]
                            .into_iter()
                            .map(|place| stand(place, &fans[place], count, shelf, window, cx)),
                    ),
                )
            })
            .child(
                div().flex().flex_col().mx(-pad).children(
                    fans.iter()
                        .enumerate()
                        .skip(raised)
                        .map(|(place, fan)| fan_row(place, fan, count, shelf, cx)),
                ),
            )
    }
}

/// One of the three places on the podium: the fan's face with their place on it, their name
/// and how many times they played the song. The winner's face is the largest and ringed. It
/// opens their page.
fn stand(
    place: usize,
    fan: &Fan,
    count: usize,
    shelf: Shelf,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = *cx.theme();
    let pad = theme.metrics.pad;
    let winner = place == 0;
    let small = theme.text(Text::Small);
    let face = ui::snapped(
        theme.metrics.thumb
            * match winner {
                true => WINNER,
                false => BESIDE,
            },
        window,
    );
    let badge = ui::snapped(small * BADGE, window);
    let (badge_bg, badge_fg) = match winner {
        true => (theme.primary, theme.primary_foreground),
        false => (theme.secondary, theme.foreground),
    };
    let plays = plays(fan);
    div()
        .id(("song-fan", place))
        // the link role comes from `Link`, with the plays read after the name
        .aria_label(SharedString::from(fan.who.name.clone()))
        .aria_description(plays.clone())
        .aria_position_in_set(place + 1)
        .aria_size_of_set(count)
        .flex()
        .flex_col()
        .flex_1()
        .items_center()
        .justify_end()
        .min_w_0()
        .px(pad / 2.)
        .py(pad)
        .rounded(theme.radius)
        .child(
            div()
                .relative()
                .flex_none()
                // room for the badge, which hangs half out of the face
                .mb(badge / 2. + pad / 2.)
                .child(match winner {
                    true => div()
                        .p(CLEAR)
                        .rounded_full()
                        .border(RING)
                        .border_color(theme.primary)
                        .child(jam::adder_face(&fan.who, face)),
                    false => div().child(jam::adder_face(&fan.who, face)),
                })
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(-badge / 2.)
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(badge + CLEAR * 2.)
                                .rounded_full()
                                .border(CLEAR)
                                .border_color(theme.background)
                                .bg(badge_bg)
                                .text_size(small)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(badge_fg)
                                .font_features(tabular())
                                .child(SharedString::from((place + 1).to_string())),
                        ),
                ),
        )
        .child(named(fan, cx).max_w_full().justify_center())
        .child(
            div()
                .max_w_full()
                .truncate()
                .text_size(small)
                .text_color(theme.muted_foreground)
                .font_features(tabular())
                .child(plays),
        )
        .cursor_pointer()
        .link(cells::account(fan.who.id.clone(), shelf, cx))
        .glowed(theme.secondary_hover)
        .into_any_element()
}

/// One row of the board: the fan's place, face and name, and how many times they played the
/// song. It opens their page.
fn fan_row(place: usize, fan: &Fan, count: usize, shelf: Shelf, cx: &App) -> AnyElement {
    let theme = *cx.theme();
    let plays = plays(fan);
    div()
        .id(("song-fan", place))
        // the link role comes from `Link`, with the plays read after the name
        .aria_label(SharedString::from(fan.who.name.clone()))
        .aria_description(plays.clone())
        .aria_position_in_set(place + 1)
        .aria_size_of_set(count)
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
        .child(named(fan, cx).flex_1())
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

/// The fan's name on one line, cut where it runs out of room, with the mark of an account the
/// provider vouches for after it.
fn named(fan: &Fan, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(SharedString::from(fan.who.name.clone())),
        )
        .when(fan.verified, |this| {
            this.child(
                gpui::svg()
                    .flex_none()
                    .size(theme.text(Text::Small))
                    .path(icons::path("icons/circle-check.svg"))
                    .text_color(theme.primary),
            )
        })
}

/// How many times the fan played the song, as the board words it.
fn plays(fan: &Fan) -> SharedString {
    let shown = short(fan.plays);
    t!("song-fan-plays", count = fan.plays, shown = shown.as_ref())
}
