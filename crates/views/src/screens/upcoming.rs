use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, FontWeight, Render, ScrollHandle, SharedString,
    Task, Window, div,
};
use i18n::t;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use music::features::{UpcomingAlbum, UpcomingKind, UpcomingSection};
use router::{Destination, navigate};
use state::{Network, Upcoming};
use ui::{ActiveTheme as _, Card, ClippedText, Label, Scrollbar, Text, Vacancy};

use crate::chrome::Chrome;
use crate::shared::album_grid::{CardGrid, CardLayout};
use crate::shared::cards::spoken_caption;
use crate::shared::format;
use crate::shared::hero::{PageHero, release_date_label};
use crate::shared::page::Page;
use crate::shared::trouble;

const ICON: &str = "icons/clock.svg";

/// The streaming provider's shelves of forthcoming albums.
pub(crate) struct UpcomingView {
    hub: Entity<Upcoming>,
    scrollbar: Entity<Scrollbar>,
    expiry: Option<(Timestamp, Task<()>)>,
}

impl UpcomingView {
    pub(crate) fn new(hub: Entity<Upcoming>, cx: &mut Context<Self>) -> Self {
        cx.observe(&hub, |_, _, cx| cx.notify()).detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        cx.observe(&Network::global(cx), |_, _, cx| cx.notify())
            .detach();
        let id = cx.entity_id();
        Self {
            hub,
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            expiry: None,
        }
    }

    /// Schedules only the next expiry and replaces its timer if the feed changes.
    fn watch_expiry(&mut self, now: Timestamp, cx: &Context<Self>) {
        let next = match self.hub.read(cx).result() {
            Some(Ok(sections)) => next_release(sections, now),
            _ => None,
        };
        if self.expiry.as_ref().map(|(at, _)| *at) == next {
            return;
        }
        self.expiry = next.and_then(|at| {
            let wait = Duration::try_from(now.duration_until(at)).ok()?;
            let task = cx.spawn(async move |entity, cx| {
                cx.background_executor().timer(wait).await;
                entity
                    .update(cx, |this, cx| {
                        this.expiry = None;
                        cx.notify();
                    })
                    .ok();
            });
            Some((at, task))
        });
    }

    fn body(&self, layout: CardLayout, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let hub = self.hub.read(cx);
        let note = match hub.result() {
            Some(Ok(sections)) => {
                let sections: Vec<_> = sections
                    .iter()
                    .filter_map(|shelf| section(shelf, layout, now, cx))
                    .collect();
                if !sections.is_empty() {
                    return div()
                        .flex()
                        .flex_col()
                        .gap_8()
                        .children(sections)
                        .into_any_element();
                }
                t!("upcoming-empty")
            }
            _ if hub.is_loading() => {
                return Label::new(t!("upcoming-loading"))
                    .vacant()
                    .status("upcoming-loading")
                    .into_any_element();
            }
            Some(Err(error)) => {
                let error = error.clone();
                return self.failed(Some(&error), cx).into_any_element();
            }
            None if Network::lost(cx) => {
                return self.failed(None, cx).into_any_element();
            }
            None => t!("upcoming-unavailable"),
        };
        Vacancy::new(note)
            .spoken("upcoming-empty")
            .icon(ICON)
            .py_6()
            .into_any_element()
    }

    fn failed(&self, reason: Option<&str>, cx: &mut Context<Self>) -> Vacancy {
        trouble::lost(
            "upcoming-retry",
            t!("upcoming-failed"),
            reason,
            cx.listener(|this, _, _, cx| this.hub.update(cx, |hub, cx| hub.reload(cx))),
            cx,
        )
    }
}

impl Render for UpcomingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Timestamp::now();
        self.watch_expiry(now, cx);
        let cover = match self.hub.read(cx).result() {
            Some(Ok(sections)) => sections
                .iter()
                .flat_map(|section| &section.albums)
                .filter(|album| album.release.release_at > now.as_second())
                .find_map(|album| {
                    let album = &album.release.album;
                    album.cover_large.as_ref().or(album.cover.as_ref())
                })
                .cloned(),
            _ => None,
        };
        let inset = cx.theme().metrics.inset;
        let layout = CardGrid::layout(Page::content_width(window, inset * 2., cx), window, cx);
        Page::new("upcoming-page", &self.scrollbar)
            .side(inset)
            .py(inset)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(
                        PageHero::new("upcoming-hero", t!("nav-upcoming"))
                            .cover(cover)
                            .fallback(ICON)
                            .accent(),
                    )
                    .child(self.body(layout, now.as_second(), cx)),
            )
    }
}

/// The first future release across every shelf, using the same cutoff as the cards.
fn next_release(sections: &[UpcomingSection], now: Timestamp) -> Option<Timestamp> {
    let next = sections
        .iter()
        .flat_map(|section| &section.albums)
        .map(|album| album.release.release_at)
        .filter(|&release_at| release_at > now.as_second())
        .min()?;
    Timestamp::from_second(next).ok()
}

/// Draws a section's cards in provider order, with stable ids scoped to the section.
fn section(
    section: &UpcomingSection,
    layout: CardLayout,
    now: i64,
    cx: &App,
) -> Option<AnyElement> {
    let albums: Vec<_> = section
        .albums
        .iter()
        .enumerate()
        .filter(|(_, album)| album.release.release_at > now)
        .collect();
    if albums.is_empty() {
        return None;
    }
    let (id, title) = match section.kind {
        UpcomingKind::ForYou => ("upcoming-for-you", t!("upcoming-for-you")),
        UpcomingKind::TopPresaved => ("upcoming-top", t!("upcoming-top")),
        UpcomingKind::ComingSoon => ("upcoming-coming-soon", t!("upcoming-coming-soon")),
        UpcomingKind::TopPreadded => ("upcoming-top-preadded", t!("upcoming-top-preadded")),
    };
    let ranked = matches!(
        section.kind,
        UpcomingKind::TopPresaved | UpcomingKind::TopPreadded
    );
    Some(
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                Label::new(title.clone())
                    .title()
                    .heading((ElementId::from(id), "heading"), 2),
            )
            .child(
                div()
                    .id(id)
                    .role(Role::List)
                    .aria_label(title)
                    .flex()
                    .flex_col()
                    .gap_4()
                    .children(
                        albums
                            .chunks(layout.columns)
                            .enumerate()
                            .map(|(row, cards)| {
                                CardGrid::new(layout).children(cards.iter().enumerate().map(
                                    |(column, (rank, album))| {
                                        card(
                                            album,
                                            layout,
                                            ranked.then_some(rank + 1),
                                            row * layout.columns + column,
                                            albums.len(),
                                            cx,
                                        )
                                    },
                                ))
                            }),
                    ),
            )
            .into_any_element(),
    )
}

/// A countdown card opens the regular album page, which handles playback and saving.
fn card(
    entry: &UpcomingAlbum,
    layout: CardLayout,
    rank: Option<usize>,
    position: usize,
    total: usize,
    cx: &App,
) -> AnyElement {
    let album = &entry.release.album;
    let id = SharedString::from(album.id.text());
    let date = album
        .release_date
        .or_else(|| {
            let at = Timestamp::from_second(entry.release.release_at).ok()?;
            format::release_day(TimeZone::system().to_datetime(at).date())
        })
        .map(release_date_label);
    let eyebrow = match (rank, date) {
        (Some(rank), Some(date)) => Some(t!("upcoming-ranked-date", rank = rank, date = &date)),
        (Some(rank), None) => Some(t!("upcoming-rank", rank = rank)),
        (None, date) => date,
    };
    let presaves = entry.presave_count.map(|count| {
        let formatted = format::count(count);
        t!("upcoming-presaves", count = count, formatted = &formatted)
    });
    let artist = SharedString::from(album.artists.clone());
    let artist = (!artist.is_empty()).then_some(artist);
    let description = spoken_caption(
        [artist.clone(), eyebrow.clone(), presaves.clone()]
            .into_iter()
            .flatten(),
    );
    let theme = cx.theme();
    let caption = div()
        .flex()
        .flex_col()
        .min_w_0()
        .truncate()
        .text_size(theme.text(Text::Small))
        .text_color(theme.muted_foreground)
        .children(artist.map(|artist| ClippedText::new("upcoming-artist", artist)))
        .children(presaves.map(|count| ClippedText::new("upcoming-presaves", count)));
    Card::new(
        (ElementId::from("upcoming-album"), id.clone()),
        album.name.clone(),
    )
    .description(description)
    .cover(album.cover.clone())
    .tile(layout.card)
    .flat()
    .weight(FontWeight::SEMIBOLD)
    .when_some(eyebrow, Card::eyebrow)
    .bare_meta(caption)
    .aria_position_in_set(position + 1)
    .aria_size_of_set(total)
    .press(move |_, _, cx| navigate(Destination::Album(id.clone()), cx))
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use music::{Album, UpcomingRelease};

    #[test]
    fn watches_the_earliest_unreleased_album_across_shelves() {
        let shelf = |kind, times: &[i64]| UpcomingSection {
            kind,
            albums: times
                .iter()
                .map(|&release_at| UpcomingAlbum {
                    release: UpcomingRelease {
                        album: Album::default(),
                        release_at,
                    },
                    presave_count: None,
                })
                .collect(),
        };
        let shelves = [
            shelf(UpcomingKind::ForYou, &[110, 90, 100]),
            shelf(UpcomingKind::TopPreadded, &[115, 105]),
        ];
        let next = |second| next_release(&shelves, Timestamp::from_second(second).unwrap());
        assert_eq!(next(100).map(Timestamp::as_second), Some(105));
        assert_eq!(next(105).map(Timestamp::as_second), Some(110));
        assert_eq!(next(115), None);
    }
}
