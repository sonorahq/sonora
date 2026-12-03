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
    NewRelease, Origin, Playback, ReleaseDay, ReleaseKind, Releases, ReleasesState, Sonora,
    release_days,
};
use ui::{ActiveTheme as _, Button, Card, Deck, Scrollbar, Scroller, Text, Vacancy, snapped};

use crate::chrome::Chrome;
use crate::shared::album_grid::CardGrid;
use crate::shared::cards;
use crate::shared::cells::{self, Showing};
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

/// The feed worked out for one list of releases and one choice of kinds, which a frame that
/// changes neither reuses rather than grouping every release by day again.
struct Feed {
    releases: Rc<Vec<NewRelease>>,
    kinds: HashSet<ReleaseKind>,
    days: Rc<Vec<ReleaseDay>>,
    /// How many releases the days hold together.
    count: usize,
    /// The albums the cards play, so a playback change none of them shows redraws nothing.
    origins: Vec<Origin>,
    layout: Option<Layout>,
}

/// The rows of the feed for one grid: what each row holds and how tall it stands.
struct Layout {
    columns: usize,
    tile: Pixels,
    heading: Pixels,
    rows: Rc<Vec<Row>>,
    heights: Vec<Pixels>,
}

/// The releases of the followed artists, newest day first, each day a heading over a grid of
/// its releases. Pills above the feed pick the kinds of release it shows.
pub(crate) struct ReleasesView {
    releases: Entity<Releases>,
    playback: Entity<Playback>,
    /// What the cards last drew of playback.
    showing: Showing,
    feed: Option<Feed>,
    scrollbar: Entity<Scrollbar>,
    /// The kinds the feed shows. Appearances start hidden, since a busy guest would bury the
    /// artists' own releases.
    kinds: HashSet<ReleaseKind>,
    width: Pixels,
}

impl Feed {
    /// `releases` grouped by day, keeping the `kinds` shown.
    fn of(releases: Rc<Vec<NewRelease>>, kinds: &HashSet<ReleaseKind>) -> Self {
        let days = release_days(&releases, kinds);
        let seats = days.iter().flat_map(|day| &day.releases);
        let origins = seats
            .clone()
            .filter_map(|seat| releases.get(*seat))
            .map(|release| Origin::album(release.album.id.clone()))
            .collect();

        Self {
            count: seats.count(),
            days: Rc::new(days),
            origins,
            kinds: kinds.clone(),
            releases,
            layout: None,
        }
    }
}

impl ReleasesView {
    pub(crate) fn new(
        releases: Entity<Releases>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&releases, |this, _, cx| {
            this.rewatch(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&playback, |this, playback, cx| {
            let current = Showing::of(&playback, &this.feed(cx).origins, cx);
            if this.showing != current {
                this.showing = current;
                cx.notify();
            }
        })
        .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let id = cx.entity_id();

        let mut view = Self {
            releases,
            playback,
            showing: Showing::default(),
            feed: None,
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            kinds: [
                ReleaseKind::Album,
                ReleaseKind::Single,
                ReleaseKind::Compilation,
            ]
            .into_iter()
            .collect(),
            width: Pixels::ZERO,
        };
        view.rewatch(cx);
        view
    }

    /// Takes what the cards show of playback now as drawn, once the cards themselves changed.
    fn rewatch(&mut self, cx: &App) {
        let playback = self.playback.clone();
        self.showing = Showing::of(&playback, &self.feed(cx).origins, cx);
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
        self.rewatch(cx);
        cx.notify();
    }

    /// The feed for the releases and kinds as they are now, grouped again only once either
    /// changed.
    fn feed(&mut self, cx: &App) -> &mut Feed {
        let releases = self.releases.read(cx).releases();
        let feed = match self.feed.take() {
            Some(feed) if Rc::ptr_eq(&feed.releases, &releases) && feed.kinds == self.kinds => feed,
            _ => Feed::of(releases, &self.kinds),
        };
        self.feed.insert(feed)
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
    fn deck(&mut self, window: &Window, cx: &App) -> AnyElement {
        let grid = CardGrid::layout(self.width, window);
        let columns = grid.columns.max(1);
        let card = grid.card;
        let tile = Card::tile_height(card, window, cx);
        let heading = snapped(window.rem_size() * 3., window);
        let gap = snapped(window.rem_size() * 1.5, window);
        let playback = self.playback.clone();

        let feed = self.feed(cx);
        let releases = feed.releases.clone();
        let days = feed.days.clone();
        let fits = feed.layout.as_ref().is_some_and(|layout| {
            layout.columns == columns && layout.tile == tile && layout.heading == heading
        });
        if !fits {
            feed.layout = Some(lay_out(&days, columns, tile, heading));
        }
        let Some(layout) = feed.layout.as_ref() else {
            return div().into_any_element();
        };
        let rows = layout.rows.clone();

        Deck::new("releases-deck")
            .rows(layout.heights.iter().copied())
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

        let state = self.releases.read(cx);
        let loading = state.is_loading();
        let load_more = state.can_load_more();
        let supported = state.state() != ReleasesState::Unsupported;
        let (shown, count) = {
            let feed = self.feed(cx);
            (feed.days.len(), feed.count)
        };
        let body = match (shown, loading) {
            (0, true) => Some(self.pending(window)),
            (0, false) => None,
            _ => Some(self.deck(window, cx)),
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

/// The rows of `days` on a grid of `columns`: each day's heading, then its cards a row at a
/// time, with the height each row stands.
fn lay_out(days: &[ReleaseDay], columns: usize, tile: Pixels, heading: Pixels) -> Layout {
    let mut rows = Vec::new();
    for (index, day) in days.iter().enumerate() {
        rows.push(Row::Day(index));
        rows.extend(
            (0..day.releases.len())
                .step_by(columns)
                .map(|start| Row::Cards { day: index, start }),
        );
    }
    let heights = rows
        .iter()
        .map(|row| match row {
            Row::Day(_) => heading,
            Row::Cards { .. } => tile,
        })
        .collect();

    Layout {
        columns,
        tile,
        heading,
        rows: Rc::new(rows),
        heights,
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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::rc::Rc;

    use gpui::px;
    use music::{Album, ReleaseDate};
    use state::{NewRelease, Origin, ReleaseKind};

    use super::{Feed, Row, lay_out};

    fn release(id: &str, kind: ReleaseKind, day: i32) -> NewRelease {
        NewRelease {
            album: Album {
                id: id.to_owned(),
                ..Default::default()
            },
            kind,
            day: ReleaseDate::from_parts(2026, 3, day).unwrap(),
        }
    }

    #[test]
    fn a_feed_keeps_the_kinds_shown_and_the_albums_their_cards_play() {
        let releases = Rc::new(vec![
            release("a", ReleaseKind::Album, 14),
            release("b", ReleaseKind::AppearsOn, 14),
            release("c", ReleaseKind::Single, 14),
            release("d", ReleaseKind::Album, 13),
        ]);
        let kinds: HashSet<_> = [ReleaseKind::Album, ReleaseKind::Single].into();
        let feed = Feed::of(releases, &kinds);

        assert_eq!(feed.count, 3);
        assert_eq!(feed.days.len(), 2);
        assert_eq!(
            feed.origins,
            ["a", "c", "d"].map(Origin::album).to_vec(),
            "an appearance left out of the feed plays from no card"
        );
    }

    #[test]
    fn a_layout_heads_each_day_and_rows_its_cards() {
        let releases = Rc::new(vec![
            release("a", ReleaseKind::Album, 14),
            release("b", ReleaseKind::Album, 14),
            release("c", ReleaseKind::Album, 14),
            release("d", ReleaseKind::Album, 13),
        ]);
        let feed = Feed::of(releases, &[ReleaseKind::Album].into());
        let (tile, heading) = (px(200.), px(40.));
        let layout = lay_out(&feed.days, 2, tile, heading);

        let rows: Vec<String> = layout
            .rows
            .iter()
            .map(|row| match row {
                Row::Day(day) => format!("day {day}"),
                Row::Cards { day, start } => format!("cards {day}:{start}"),
            })
            .collect();
        assert_eq!(
            rows,
            ["day 0", "cards 0:0", "cards 0:2", "day 1", "cards 1:0"]
        );
        assert_eq!(layout.heights, [heading, tile, tile, heading, tile]);
    }
}
