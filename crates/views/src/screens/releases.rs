use std::collections::HashSet;
use std::rc::Rc;

use gpui::accesskit::{Role, Toggled};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Pixels, Render, ScrollHandle, SharedString,
    Window, div, px,
};
use i18n::t;
use state::{
    NewRelease, Playback, ReleaseDay, ReleaseKind, Releases, ReleasesState, Sonora, release_days,
};
use ui::{ActiveTheme as _, Button, Card, Deck, Scrollbar, Scroller, Text, Vacancy, snapped};

use crate::chrome::Chrome;
use crate::shared::album_grid::CardGrid;
use crate::shared::cards;
use crate::shared::cells;
use crate::shared::hero::{HeroMetaStrip, PageHero, release_date_label};
use crate::shared::trouble;

/// How far a width has to move before the grid is packed again.
const STEADY: Pixels = px(0.5);
/// How many rows of placeholder cards stand in for the feed while nothing has landed.
const PENDING_ROWS: usize = 2;

/// One row of the feed: a day's heading, or a row of that day's cards starting at a seat.
#[derive(Clone, Copy)]
enum Row {
    Day(usize),
    Cards { day: usize, start: usize },
}

/// The releases of the followed artists, newest day first, each day a heading over a grid of
/// its releases. Pills above the feed pick the kinds of release it shows.
pub(crate) struct ReleasesView {
    releases: Entity<Releases>,
    playback: Entity<Playback>,
    scrollbar: Entity<Scrollbar>,
    /// The kinds the feed shows. Appearances start hidden, since a busy guest would bury the
    /// artists' own releases.
    kinds: HashSet<ReleaseKind>,
    width: Pixels,
}

impl ReleasesView {
    pub(crate) fn new(
        releases: Entity<Releases>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&releases, |_, _, cx| cx.notify()).detach();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let id = cx.entity_id();

        Self {
            releases,
            playback,
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            kinds: [
                ReleaseKind::Album,
                ReleaseKind::Single,
                ReleaseKind::Compilation,
            ]
            .into_iter()
            .collect(),
            width: Pixels::ZERO,
        }
    }

    /// Fetches the feed unless it is loaded or loading.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.releases.update(cx, |releases, cx| releases.load(cx));
    }

    /// Shows or hides a kind. Showing appearances for the first time has the feed read them.
    fn toggle(&mut self, kind: ReleaseKind, cx: &mut Context<Self>) {
        if !self.kinds.remove(&kind) {
            self.kinds.insert(kind);
            if kind == ReleaseKind::AppearsOn {
                self.releases
                    .update(cx, |releases, cx| releases.show_appearances(cx));
            }
        }
        cx.notify();
    }

    /// The page hero, counting the `count` releases the chosen kinds show.
    fn header(&self, count: usize, cx: &App) -> AnyElement {
        let releases = self.releases.read(cx);
        let (done, total) = releases.progress();
        let strip = match releases.is_loading() && total > 0 {
            true => HeroMetaStrip::new()
                .text(t!("count-releases", count = count))
                .text(t!("releases-checking", done = done, total = total)),
            false => HeroMetaStrip::new().text(t!("count-releases", count = count)),
        };

        PageHero::new("releases-hero", t!("nav-releases"))
            .fallback("icons/bell.svg")
            .accent()
            .when(releases.state() != ReleasesState::Unsupported, |hero| {
                hero.eyebrow(t!("releases-eyebrow")).meta(strip)
            })
            .into_any_element()
    }

    fn filters(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("releases-filters")
            .role(Role::Group)
            .aria_label(t!("releases-filters"))
            .flex()
            .flex_wrap()
            .gap_1()
            .children(ReleaseKind::ALL.into_iter().map(|kind| {
                let on = self.kinds.contains(&kind);
                Button::new(filter_id(kind))
                    .label(filter_label(kind))
                    .small()
                    .outline()
                    .selected(on)
                    .aria_toggled(Toggled::from(on))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(kind, cx)))
            }))
            .into_any_element()
    }

    /// What the page says instead of the feed, when it has nothing to show.
    fn note(&self, shown: usize, cx: &App) -> Option<AnyElement> {
        let releases = self.releases.read(cx);
        if releases.is_incomplete() {
            let feed = self.releases.clone();
            return Some(
                Vacancy::new(t!("releases-incomplete"))
                    .spoken("releases-incomplete")
                    .icon("icons/circle-alert.svg")
                    .action(
                        Button::new("releases-retry")
                            .label(t!("trouble-retry"))
                            .outline()
                            .on_click(move |_, _, cx| feed.update(cx, |feed, cx| feed.retry(cx))),
                    )
                    .into_any_element(),
            );
        }
        let label = match releases.state() {
            ReleasesState::Idle | ReleasesState::Loading => return None,
            ReleasesState::Unsupported if Sonora::global(cx).session.read(cx).guest() => {
                t!("releases-guest")
            }
            ReleasesState::Unsupported => t!("releases-unsupported"),
            ReleasesState::Offline => t!("releases-offline"),
            ReleasesState::Failed => {
                let reason = releases.error().map(str::to_owned);
                let feed = self.releases.clone();
                return Some(
                    trouble::lost(
                        "releases-lost",
                        t!("releases-not-loaded"),
                        reason.as_deref(),
                        move |_, _, cx| feed.update(cx, |feed, cx| feed.retry(cx)),
                        cx,
                    )
                    .into_any_element(),
                );
            }
            ReleasesState::Ready if shown > 0 => return None,
            ReleasesState::Ready if releases.progress().1 == 0 => t!("releases-no-artists"),
            ReleasesState::Ready if releases.releases().is_empty() => t!("releases-empty"),
            ReleasesState::Ready => t!("releases-filtered"),
        };

        Some(
            div()
                .id("releases-empty")
                .role(Role::Status)
                .aria_label(label.clone())
                .child(Vacancy::new(label).icon("icons/bell.svg").py_6())
                .into_any_element(),
        )
    }

    /// Placeholder cards for a feed that has nothing to show yet.
    fn pending(&self, window: &Window) -> AnyElement {
        let grid = CardGrid::layout(self.width, window);
        div()
            .flex()
            .flex_col()
            .gap_6()
            .children((0..PENDING_ROWS).map(|row| {
                CardGrid::new(grid).children((0..grid.columns).map(move |column| {
                    let index = row * grid.columns + column;
                    Card::skeleton(("releases-skeleton", index))
                        .tile(grid.card)
                        .into_any_element()
                }))
            }))
            .into_any_element()
    }

    /// The feed: each day's heading, then its releases a grid row at a time. Only the rows on
    /// screen are built, so hundreds of followed artists scroll as lightly as one.
    fn feed(
        &self,
        releases: Rc<Vec<NewRelease>>,
        days: Rc<Vec<ReleaseDay>>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let grid = CardGrid::layout(self.width, window);
        let columns = grid.columns.max(1);
        let card = grid.card;
        let tile = Card::tile_height(card, window, cx);
        let heading = snapped(window.rem_size() * 3., window);
        let gap = snapped(window.rem_size() * 1.5, window);

        let mut rows = Vec::new();
        for (index, day) in days.iter().enumerate() {
            rows.push(Row::Day(index));
            rows.extend(
                (0..day.releases.len())
                    .step_by(columns)
                    .map(|start| Row::Cards { day: index, start }),
            );
        }
        let heights: Vec<Pixels> = rows
            .iter()
            .map(|row| match row {
                Row::Day(_) => heading,
                Row::Cards { .. } => tile,
            })
            .collect();
        let playback = self.playback.clone();

        Deck::new("releases-deck")
            .rows(heights)
            .gap(gap)
            .draw(move |index, _, cx| {
                let Some(row) = rows.get(index).copied() else {
                    return div().into_any_element();
                };
                match row {
                    Row::Day(day) => day_heading(days[day].day, cx),
                    Row::Cards { day, start } => {
                        let seats = &days[day].releases;
                        let total = seats.len();
                        let end = (start + columns).min(total);
                        let cards = (start..end).filter_map(|seat| {
                            let release = releases.get(seats[seat])?;
                            let id = SharedString::from(format!(
                                "release-{}-{}",
                                release.day, release.album.id
                            ));
                            Some(
                                cards::album_card(id, &release.album, &playback, cx)
                                    .tile(card)
                                    .flat()
                                    .aria_position_in_set(seat + 1)
                                    .aria_size_of_set(total)
                                    .into_any_element(),
                            )
                        });
                        CardGrid::new(grid).children(cards).into_any_element()
                    }
                }
            })
            .into_any_element()
    }
}

impl Render for ReleasesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pad = cx.theme().metrics.inset;
        let room = cells::content_width(window, pad * 2., cx);
        if (room - self.width).abs() >= STEADY {
            self.width = room;
        }

        let feed = self.releases.read(cx);
        let releases = feed.releases();
        let loading = feed.is_loading();
        let load_more = feed.can_load_more();
        let supported = feed.state() != ReleasesState::Unsupported;
        let days = Rc::new(release_days(&releases, &self.kinds));
        let shown = days.len();
        let count = days.iter().map(|day| day.releases.len()).sum();
        let body = match (shown, loading) {
            (0, true) => Some(self.pending(window)),
            (0, false) => None,
            _ => Some(self.feed(releases, days, window, cx)),
        };
        let note = self.note(shown, cx);

        Scroller::new("releases-page", &self.scrollbar)
            .bottom_inset(Chrome::bottom(cx))
            .p(pad)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(self.header(count, cx))
                    .when(supported, |content| content.child(self.filters(cx)))
                    .children(note)
                    .children(body)
                    .when(load_more, |content| {
                        content.child(
                            div().flex().justify_center().child(
                                Button::new("releases-load-more")
                                    .outline()
                                    .label(t!("releases-load-more"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.releases.update(cx, |feed, cx| feed.load_more(cx));
                                    })),
                            ),
                        )
                    }),
            )
    }
}

/// The heading over one day's releases, its date spelled out.
fn day_heading(day: music::ReleaseDate, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let label = release_date_label(day);
    div()
        .id(SharedString::from(format!("releases-day-{day}")))
        .role(Role::Heading)
        .aria_level(2)
        .aria_label(label.clone())
        .size_full()
        .flex()
        .items_end()
        .text_size(theme.text(Text::Title))
        .font_weight(FontWeight::BOLD)
        .child(label)
        .into_any_element()
}

/// The element id of a kind's filter pill.
fn filter_id(kind: ReleaseKind) -> &'static str {
    match kind {
        ReleaseKind::Album => "releases-filter-albums",
        ReleaseKind::Single => "releases-filter-singles",
        ReleaseKind::Compilation => "releases-filter-compilations",
        ReleaseKind::AppearsOn => "releases-filter-appears-on",
    }
}

/// A kind's filter pill label, resolved for the active language.
fn filter_label(kind: ReleaseKind) -> SharedString {
    match kind {
        ReleaseKind::Album => t!("releases-filter-albums"),
        ReleaseKind::Single => t!("releases-filter-singles"),
        ReleaseKind::Compilation => t!("releases-filter-compilations"),
        ReleaseKind::AppearsOn => t!("releases-filter-appears-on"),
    }
}
