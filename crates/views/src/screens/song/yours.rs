//! What the listener has to do with a song, as its page tells them.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, FontWeight, SharedString, Window, div};
use i18n::t;
use music::TrackId;
use router::Destination;
use state::{Peek, Shelf, Sonora, Spot};
use ui::{ActiveTheme as _, InlineLink, InlineLinks, Text};

use super::rail::Rail;
use crate::shared::ahead::rest;
use crate::shared::format::{relative_stamp, stamp};
use crate::shared::shelved::routed;

/// What the listener has to do with a song: how often they played it and when last, as far as
/// their history goes, when they liked it, which of their own playlists hold it and whether it
/// is downloaded.
#[derive(IntoElement)]
pub(crate) struct Yours {
    /// How many plays the history holds, and the Unix time of the last.
    plays: Option<(usize, i64)>,
    /// The Unix time the listener liked the song, where their library tells it.
    liked: Option<i64>,
    /// Whether the song is downloaded and plays with no network.
    downloaded: bool,
    /// The listener's playlists that hold the song, each as the link that opens it.
    playlists: Vec<InlineLink>,
}

impl Yours {
    /// What the listener has to do with the song `id`, of which the history holds `plays`.
    /// `None` for a song they neither played nor kept in any way.
    pub(crate) fn of(id: &TrackId, plays: Option<(usize, i64)>, cx: &App) -> Option<Self> {
        let library = Sonora::global(cx).library.read(cx);
        let liked = library.track_saved_at(id);
        let downloaded = id.provider().is_some_and(|id| state::downloaded(id, cx));
        let playlists: Vec<InlineLink> = library
            .state(Shelf::of_track(id))
            .playlists()
            .iter()
            .filter(|playlist| library.holds(&playlist.id, id) == Some(true))
            .map(|playlist| InlineLink::new(playlist.name.clone(), Some(playlist.id.text().into())))
            .collect();
        (plays.is_some() || liked.is_some() || downloaded || !playlists.is_empty()).then_some(
            Self {
                plays,
                liked,
                downloaded,
                playlists,
            },
        )
    }
}

impl RenderOnce for Yours {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let line = window.line_height();
        let caption = |id: &'static str, text: SharedString| {
            div()
                .id(id)
                .role(Role::Label)
                .aria_value(text.clone())
                .min_w_0()
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let said = |id: &'static str, text: SharedString| {
            div()
                .id(id)
                .role(Role::Label)
                .aria_value(text.clone())
                .font_weight(FontWeight::MEDIUM)
                .child(text)
        };
        // one fact: what it is about as an icon beside its first line, then the lines
        let fact = |icon: &'static str| {
            div().flex().gap_3().min_w_0().child(
                div().flex().flex_none().items_center().h(line).child(
                    gpui::svg()
                        .size(theme.text(Text::Body))
                        .path(icons::path(icon))
                        .text_color(theme.muted_foreground),
                ),
            )
        };
        let lines = || div().flex().flex_col().flex_1().min_w_0();

        let plays = self.plays.map(|(count, last)| {
            fact("icons/play.svg").child(
                lines()
                    .child(said(
                        "song-yours-plays",
                        t!("song-yours-plays", count = count),
                    ))
                    .child(caption("song-yours-last", relative_stamp(Some(last)))),
            )
        });
        let liked = self.liked.map(|at| {
            let date = stamp(Some(at));
            fact("icons/heart.svg").child(lines().child(said(
                "song-yours-liked",
                t!("song-yours-liked", date = date.as_ref()),
            )))
        });
        let playlists = (!self.playlists.is_empty()).then(|| {
            let count = self.playlists.len();
            let names = self
                .playlists
                .iter()
                .map(|playlist| playlist.label.as_ref())
                .collect::<Vec<_>>()
                .join(", ");
            fact("icons/list-music.svg").child(
                lines()
                    .child(
                        InlineLinks::new(
                            "song-yours-playlists",
                            self.playlists,
                            names,
                            theme.foreground,
                        )
                        .wrap()
                        .font_weight(FontWeight::MEDIUM)
                        .on_click(|id, cx| router::navigate(Destination::Playlist(id), cx))
                        .on_rest(|id, resting, cx| {
                            rest(Peek::Playlist(routed(&id), 0), Spot::Link, resting, cx)
                        }),
                    )
                    .child(caption(
                        "song-yours-filed",
                        t!("song-yours-playlists", count = count),
                    )),
            )
        });
        let downloaded = self.downloaded.then(|| {
            fact("icons/download.svg").child(
                lines()
                    .child(said("song-yours-downloaded", t!("filter-downloaded")))
                    .child(caption("song-yours-offline", t!("song-yours-offline"))),
            )
        });

        div()
            .id("song-yours")
            .role(Role::Group)
            .aria_label(t!("song-yours"))
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .pb_3()
                    .child(Rail::head("song-yours-heading", t!("song-yours"))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(plays)
                    .children(liked)
                    .children(playlists)
                    .children(downloaded),
            )
    }
}
