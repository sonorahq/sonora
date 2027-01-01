use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Context, Entity, FontWeight, Render, ScrollHandle, SharedString, Window, div, px};
use i18n::t;
use router::{Destination, Link as _, navigate};
use state::{History, HistoryState, RankedPlay, StatsRange, listening_stats};
use ui::{ActiveTheme as _, Artwork, Button, Label, Scrollbar, TabBar, clock, runtime};

use crate::shared::hero::{HeroMetaStrip, PageHero};
use crate::shared::page::Page;
use crate::shared::stage::Stage;

const BAR: f32 = 72.;

pub(crate) struct StatsView {
    history: Entity<History>,
    scrollbar: Entity<Scrollbar>,
    range: StatsRange,
}

impl StatsView {
    pub(crate) fn new(history: Entity<History>, cx: &mut Context<Self>) -> Self {
        cx.observe(&history, |_, _, cx| cx.notify()).detach();
        let chrome = crate::chrome::Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let id = cx.entity_id();
        Self {
            history,
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            range: StatsRange::All,
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.history.update(cx, |history, cx| history.refresh(cx));
    }

    fn header(&self, cx: &App) -> PageHero {
        let history = self.history.read(cx);
        let stats = listening_stats(
            history.tracks(),
            self.range,
            jiff::Timestamp::now(),
            &jiff::tz::TimeZone::system(),
        );
        let mut strip = HeroMetaStrip::new().text(t!("stats-plays", count = stats.plays as i64));
        if !stats.listened.is_zero() {
            strip = strip.text(runtime(stats.listened));
        }
        PageHero::new("stats-hero", t!("nav-stats"))
            .fallback("icons/gauge.svg")
            .accent()
            .when(Stage::shown(cx), PageHero::shadowed)
            .eyebrow(t!("stats-eyebrow"))
            .meta(strip)
            .action(
                Button::new("stats-open-history")
                    .secondary()
                    .icon("icons/rotate-ccw-clock.svg")
                    .label(t!("nav-history"))
                    .on_click(|_, _, cx| navigate(Destination::History, cx)),
            )
    }
}

impl Render for StatsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inset = cx.theme().metrics.inset;
        let theme = *cx.theme();
        let history = self.history.read(cx);
        let loading = matches!(history.state(), HistoryState::Loading);
        let failed = matches!(history.state(), HistoryState::Failed);
        let stats = listening_stats(
            history.tracks(),
            self.range,
            jiff::Timestamp::now(),
            &jiff::tz::TimeZone::system(),
        );
        let range = self.range;
        let ranges = TabBar::segmented(
            "stats-range",
            StatsRange::ALL.map(|choice| (choice, i18n::lookup(choice.key(), None))),
            range,
            cx.listener(|this, choice: &StatsRange, _, cx| {
                this.range = *choice;
                cx.notify();
            }),
        )
        .name(t!("stats-range"));

        let figures = match (
            loading && stats.plays == 0,
            failed && stats.plays == 0,
            stats.plays == 0,
        ) {
            (true, _, _) => Label::new(t!("stats-loading")).vacant().into_any_element(),
            (_, true, _) => Label::new(t!("history-not-loaded"))
                .vacant()
                .into_any_element(),
            (_, _, true) => Label::new(t!("stats-empty")).vacant().into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .gap_6()
                .child(summary(&stats, cx))
                .child(charts(&stats, cx))
                .child(rank_list(
                    "stats-top-tracks",
                    t!("stats-top-tracks"),
                    &stats.top_tracks,
                    RankKind::Track,
                    cx,
                ))
                .child(rank_list(
                    "stats-top-artists",
                    t!("stats-top-artists"),
                    &stats.top_artists,
                    RankKind::Artist,
                    cx,
                ))
                .child(rank_list(
                    "stats-top-albums",
                    t!("stats-top-albums"),
                    &stats.top_albums,
                    RankKind::Album,
                    cx,
                ))
                .child(Label::new(t!("stats-kept")).text_color(theme.muted_foreground))
                .into_any_element(),
        };
        // The column would stretch the range bar to the full page width.
        let body = div()
            .flex()
            .flex_col()
            .gap_6()
            .child(div().flex().child(ranges))
            .child(figures);

        let page = Page::new("stats-page", &self.scrollbar)
            .side(inset)
            .pt(inset)
            .pb(inset)
            .sticky_header(
                Stage::backdrop(&self.scrollbar).accent(),
                self.header(cx),
                window,
                cx,
            )
            .child(body);

        div().size_full().child(page)
    }
}

fn summary(stats: &state::ListeningStats, cx: &App) -> impl IntoElement {
    let theme = *cx.theme();
    div()
        .flex()
        .flex_wrap()
        .gap_3()
        .child(card(
            "stats-card-plays",
            t!("stats-plays-label"),
            t!("stats-plays", count = stats.plays as i64),
            cx,
        ))
        .child(card(
            "stats-card-time",
            t!("stats-time-label"),
            match stats.listened.is_zero() {
                true => t!("stats-none"),
                false => runtime(stats.listened),
            },
            cx,
        ))
        .child(card(
            "stats-card-tracks",
            t!("stats-tracks-label"),
            SharedString::from(stats.tracks.to_string()),
            cx,
        ))
        .child(card(
            "stats-card-artists",
            t!("stats-artists-label"),
            SharedString::from(stats.artists.to_string()),
            cx,
        ))
        .child(card(
            "stats-card-albums",
            t!("stats-albums-label"),
            SharedString::from(stats.albums.to_string()),
            cx,
        ))
        .child(card(
            "stats-card-streak",
            t!("stats-streak-label"),
            t!("stats-streak", count = stats.streak as i64),
            cx,
        ))
        .child(card(
            "stats-card-today",
            t!("stats-today-label"),
            match stats.today_listened.is_zero() {
                true => t!("stats-plays", count = stats.today_plays as i64),
                false => runtime(stats.today_listened),
            },
            cx,
        ))
        .text_color(theme.foreground)
}

fn card(id: &'static str, label: SharedString, value: SharedString, cx: &App) -> impl IntoElement {
    let theme = *cx.theme();
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(format!("{label}: {value}"))
        .flex()
        .flex_col()
        .gap_1()
        .min_w(px(132.))
        .flex_1()
        .p_3()
        .rounded(theme.radius)
        .bg(theme.secondary)
        .child(Label::new(label).eyebrow())
        .child(
            Label::new(value)
                .text_size(theme.text(ui::Text::Title))
                .font_weight(FontWeight::SEMIBOLD),
        )
}

fn charts(stats: &state::ListeningStats, cx: &App) -> impl IntoElement {
    let days = [
        "stats-day-mon",
        "stats-day-tue",
        "stats-day-wed",
        "stats-day-thu",
        "stats-day-fri",
        "stats-day-sat",
        "stats-day-sun",
    ];
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(bars(
            "stats-weekdays",
            t!("stats-by-day"),
            days.iter().map(|key| i18n::lookup(key, None)).collect(),
            &stats.weekdays,
            cx,
        ))
        .child(bars(
            "stats-hours",
            t!("stats-by-hour"),
            (0..24)
                .map(|hour| SharedString::from(format!("{hour}")))
                .collect(),
            &stats.hours,
            cx,
        ))
}

fn bars(
    id: &'static str,
    title: SharedString,
    labels: Vec<SharedString>,
    values: &[usize],
    cx: &App,
) -> impl IntoElement {
    let theme = *cx.theme();
    let peak = values.iter().copied().max().unwrap_or(0).max(1);
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap_2()
        .child(Label::new(title).title())
        .child(div().flex().items_end().gap_1().h(px(BAR + 18.)).children(
            values.iter().enumerate().map(|(index, value)| {
                let height = px(BAR * (*value as f32 / peak as f32));
                let label = labels.get(index).cloned().unwrap_or_default();
                div()
                    .id((id, index))
                    .role(Role::Group)
                    .aria_label(format!("{label}: {value}"))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .w_full()
                            .h(height.max(px(2.)))
                            .rounded(px(3.))
                            .bg(match *value {
                                0 => theme.secondary,
                                _ => theme.primary,
                            }),
                    )
                    .child(
                        Label::new(label)
                            .text_size(theme.text(ui::Text::Small))
                            .text_color(theme.muted_foreground),
                    )
            }),
        ))
}

#[derive(Clone, Copy)]
enum RankKind {
    Track,
    Artist,
    Album,
}

fn rank_list(
    id: &'static str,
    title: SharedString,
    rows: &[RankedPlay],
    kind: RankKind,
    cx: &App,
) -> impl IntoElement {
    let theme = *cx.theme();
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap_2()
        .child(Label::new(title).title())
        .when(rows.is_empty(), |this| {
            this.child(Label::new(t!("stats-none")).text_color(theme.muted_foreground))
        })
        .children(rows.iter().enumerate().map(|(index, row)| {
            let destination = match kind {
                RankKind::Track => row
                    .track
                    .as_ref()
                    .map(|id| Destination::Song(id.to_string().into())),
                RankKind::Artist => row
                    .item
                    .as_ref()
                    .map(|id| Destination::Artist(id.text().into())),
                RankKind::Album => row
                    .item
                    .as_ref()
                    .map(|id| Destination::Album(id.text().into())),
            };
            let plays = t!("stats-plays", count = row.plays as i64);
            let meta = match row.detail.is_empty() {
                true => plays,
                false => SharedString::from(format!("{} · {}", row.detail, plays)),
            };
            let row_id = row
                .track
                .as_ref()
                .map(ToString::to_string)
                .or_else(|| row.item.as_ref().map(|item| item.text().to_string()))
                .unwrap_or_else(|| row.name.clone());
            div()
                .id(SharedString::from(format!("{id}-{row_id}")))
                .role(Role::ListItem)
                .aria_label(format!("{}. {} {}", index + 1, row.name, meta))
                .aria_position_in_set(index + 1)
                .aria_size_of_set(rows.len())
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .py_1p5()
                .rounded(theme.radius)
                .hover(|style| style.bg(theme.secondary))
                .when_some(destination, |this, destination| this.link(destination))
                .child(
                    Label::new(SharedString::from(format!("{}", index + 1)))
                        .text_color(theme.muted_foreground),
                )
                .child(
                    Artwork::new(row.cover.clone())
                        .size(px(40.))
                        .rounded(theme.radius),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(SharedString::from(row.name.clone())).truncate())
                        .child(
                            Label::new(meta)
                                .text_size(theme.text(ui::Text::Small))
                                .text_color(theme.muted_foreground),
                        ),
                )
                .child(Label::new(clock(row.listened)).text_color(theme.muted_foreground))
        }))
}
