use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, ElementId, Entity, FontWeight, HighlightStyle, SharedString, StyledText, Window, div,
};
use i18n::t;
use router::{Destination, SettingsPage, navigate};
use state::{
    LyricResolution, LyricSearchRow, LyricsSearch, LyricsSearchAccess, LyricsSearchError,
    LyricsSearchState,
};
use ui::{ActiveTheme as _, Artwork, Button, Label, Scrollbar, Scroller, Spinner, Text, Vacancy};

use crate::chrome::Chrome;

/// The results of a submitted lyric fragment, or the state that explains their absence.
#[derive(IntoElement)]
pub(super) struct Results {
    search: Entity<LyricsSearch>,
    scroll: Entity<Scrollbar>,
}

impl Results {
    pub(super) fn new(search: &Entity<LyricsSearch>, scroll: &Entity<Scrollbar>) -> Self {
        Self {
            search: search.clone(),
            scroll: scroll.clone(),
        }
    }

    fn recordings(&self, rows: &[LyricSearchRow], cx: &App) -> impl IntoElement {
        let caption = t!("search-lyrics-results", count = rows.len());
        // only a source whose results are on screen is credited
        let credited = rows
            .iter()
            .find_map(|row| ::lyrics::credit(row.recording.key.source));
        let credit = credited.map(|credit| {
            let label = t!("search-lyrics-credit");
            div()
                .id("search-lyrics-credit")
                .role(Role::Link)
                .aria_label(label.clone())
                .tab_index(0)
                .cursor_pointer()
                .text_size(cx.theme().text(Text::Small))
                .text_color(cx.theme().foreground)
                .underline()
                .focus_visible(|style| style.bg(cx.theme().table_active))
                .on_click(move |_, _, cx| cx.open_url(credit.url))
                .child(label)
        });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(cx.theme().metrics.pad)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(cx.theme().metrics.pad)
                    .child(
                        Label::new(caption.clone())
                            .eyebrow()
                            .heading("search-lyrics-heading", 2),
                    )
                    .children(credit),
            )
            .child(
                Scroller::new("search-lyrics-scroll", &self.scroll)
                    .bottom_inset(Chrome::track_bottom(cx))
                    .child(
                        div()
                            .id("search-lyrics-results")
                            .role(Role::List)
                            .aria_label(caption)
                            .flex()
                            .flex_col()
                            .children(rows.iter().enumerate().map(|(index, row)| {
                                recording(row, index + 1, rows.len(), &self.search, cx)
                            })),
                    ),
            )
    }
}

impl RenderOnce for Results {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let search = self.search.read(cx);
        let vacancy = match search.access() {
            LyricsSearchAccess::Disabled => Vacancy::new(t!("search-lyrics-disabled"))
                .detail(t!("search-lyrics-disabled-detail"))
                .action(
                    Button::new("search-lyrics-settings")
                        .label(t!("search-lyrics-settings"))
                        .secondary()
                        .tab_index(0)
                        .on_click(|_, _, cx| {
                            navigate(Destination::Settings(SettingsPage::Lyrics), cx)
                        }),
                ),
            LyricsSearchAccess::Offline => {
                Vacancy::new(t!("search-lyrics-offline")).detail(t!("search-lyrics-offline-detail"))
            }
            LyricsSearchAccess::Allowed => match search.state() {
                LyricsSearchState::Idle => Vacancy::new(t!("search-lyrics-idle")),
                LyricsSearchState::Loading => {
                    let label = t!("search-lyrics-loading");
                    return div()
                        .id("search-lyrics-loading")
                        .role(Role::Status)
                        .aria_label(label.clone())
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(cx.theme().metrics.pad)
                        .text_color(cx.theme().muted_foreground)
                        .child(Spinner::new("search-lyrics-spinner"))
                        .child(label)
                        .into_any_element();
                }
                LyricsSearchState::Results(rows) if rows.is_empty() => {
                    Vacancy::new(t!("search-lyrics-empty"))
                }
                LyricsSearchState::Results(rows) => {
                    return self.recordings(rows, cx).into_any_element();
                }
                LyricsSearchState::Failed(LyricsSearchError::RateLimited) => {
                    Vacancy::new(t!("search-lyrics-rate-limited"))
                }
                LyricsSearchState::Failed(LyricsSearchError::RequestFailed) => {
                    Vacancy::new(t!("search-lyrics-failed"))
                }
            },
        };
        vacancy
            .spoken("search-lyrics-status")
            .flex_1()
            .into_any_element()
    }
}

/// Draws the verified excerpt and makes the whole recording a keyboard and mouse target.
fn recording(
    row: &LyricSearchRow,
    position: usize,
    count: usize,
    search: &Entity<LyricsSearch>,
    cx: &App,
) -> impl IntoElement {
    let theme = *cx.theme();
    let hit = &row.recording;
    let id = (
        ElementId::from("lyric-hit"),
        SharedString::from(format!("{}:{}", hit.key.source, hit.key.id)),
    );
    let artist = SharedString::from(hit.artist.clone());
    let title = SharedString::from(hit.title.clone());
    let label = match &row.highlight {
        Some(_) => t!(
            "search-lyrics-row-excerpt",
            title = hit.title.as_str(),
            artist = hit.artist.as_str(),
            excerpt = hit.excerpt.as_str()
        ),
        None => t!(
            "search-lyrics-row",
            title = hit.title.as_str(),
            artist = hit.artist.as_str()
        ),
    };
    let edition = match (hit.album.as_deref(), hit.release_date) {
        (Some(album), Some(date)) => Some(t!(
            "search-lyrics-edition",
            album = album,
            year = date.year().to_string()
        )),
        (Some(album), None) => Some(SharedString::from(album.to_owned())),
        (None, Some(date)) => Some(SharedString::from(date.year().to_string())),
        (None, None) => None,
    };
    let status = match search.read(cx).resolution(&hit.key) {
        LyricResolution::Unresolved | LyricResolution::Available(_) => None,
        LyricResolution::Resolving => Some(t!("search-lyrics-resolving")),
        LyricResolution::Unavailable => Some(t!("search-lyrics-unavailable")),
        LyricResolution::Failed(LyricsSearchError::RateLimited) => {
            Some(t!("search-lyrics-rate-limited"))
        }
        LyricResolution::Failed(LyricsSearchError::RequestFailed) => {
            Some(t!("search-lyrics-play-failed"))
        }
    };
    let key = hit.key.clone();
    let search = search.clone();

    div()
        .id(id)
        .role(Role::ListItem)
        .aria_position_in_set(position)
        .aria_size_of_set(count)
        .aria_label(label)
        .when_some(status.clone(), |this, status| this.aria_description(status))
        .tab_index(0)
        .flex()
        .items_start()
        .gap(theme.metrics.pad)
        .p(theme.metrics.pad)
        .rounded(theme.radius)
        .cursor_pointer()
        .hover(move |style| style.bg(theme.table_hover))
        .focus_visible(move |style| style.bg(theme.table_active))
        .on_click(move |_, _, cx| search.update(cx, |search, cx| search.play(&key, cx)))
        .child(
            Artwork::new(hit.cover.clone())
                .size(theme.metrics.thumb)
                .flex_none(),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(Label::new(title))
                .child(
                    div()
                        .text_size(theme.text(Text::Small))
                        .text_color(theme.muted_foreground)
                        .child(artist),
                )
                .when_some(edition, |this, edition| {
                    this.child(
                        div()
                            .text_size(theme.text(Text::Small))
                            .text_color(theme.muted_foreground)
                            .child(edition),
                    )
                })
                .when_some(row.highlight.clone(), |this, range| {
                    this.child(
                        div()
                            .pt(theme.metrics.pad)
                            .text_color(theme.muted_foreground)
                            .child(StyledText::new(hit.excerpt.clone()).with_highlights([(
                                range,
                                HighlightStyle {
                                    color: Some(theme.accent(theme.primary)),
                                    font_weight: Some(FontWeight::SEMIBOLD),
                                    ..Default::default()
                                },
                            )])),
                    )
                })
                .when_some(status, |this, status| {
                    this.child(
                        div()
                            .pt(theme.metrics.pad)
                            .text_size(theme.text(Text::Small))
                            .text_color(theme.muted_foreground)
                            .child(status),
                    )
                }),
        )
}
