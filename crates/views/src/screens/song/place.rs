//! Where a song stands on its album, as its page lists the songs around it.

use std::ops::Range;
use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Entity, MouseDownEvent, SharedString, Window, div};
use i18n::t;
use music::{ItemId, Track};
use router::{Destination, navigate};
use state::{Origin, Playback};
use ui::{ActiveTheme as _, Button};

use crate::shared::shelves::PagedHead;
use crate::shared::track_card::{ContextHandler, StartHandler, TrackCard};

/// The longest album the list shows whole.
const WHOLE: usize = 14;
/// How many songs of a longer album the list shows around the open one, which stands in their
/// middle unless it is near either end.
const SHOWN: usize = 9;

/// The songs of an album around one of them, which is marked, under a heading that opens the
/// album. A song plays the album from itself, so the queue runs on as it would from the album's
/// own page.
#[derive(IntoElement)]
pub(crate) struct Place {
    tracks: Rc<Vec<Track>>,
    /// Where the open song stands among `tracks`.
    at: usize,
    album: ItemId,
    name: SharedString,
    playback: Entity<Playback>,
    on_context_menu: Option<ContextHandler>,
}

impl Place {
    pub(crate) fn new(
        tracks: Rc<Vec<Track>>,
        at: usize,
        album: ItemId,
        name: impl Into<SharedString>,
        playback: Entity<Playback>,
    ) -> Self {
        Self {
            tracks,
            at,
            album,
            name: name.into(),
            playback,
            on_context_menu: None,
        }
    }

    /// Runs `handler` on a right click of a song, with its place on the album.
    pub(crate) fn on_context_menu(
        mut self,
        handler: impl Fn(usize, &MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_context_menu = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Place {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pad = cx.theme().metrics.pad;
        let title = t!("song-on-album", album = self.name.as_ref());
        let start: StartHandler = {
            let tracks = self.tracks.clone();
            let playback = self.playback.clone();
            let origin = Origin::album(self.album.clone()).named(self.name.clone());
            Rc::new(move |place: usize, cx: &mut App| {
                playback.update(cx, |playback, cx| {
                    playback.start(tracks.as_ref().clone(), place, Some(origin.clone()), cx)
                });
            })
        };
        let shown = shown(self.at, self.tracks.len());
        let cut = shown.len() < self.tracks.len();
        let full = Destination::Album(self.album.text().into());
        let rows = shown.map(|place| {
            let track = &self.tracks[place];
            let number = match track.track_number {
                0 => place + 1,
                number => number as usize,
            };
            TrackCard::new(
                "song-place",
                place,
                self.tracks.clone(),
                self.playback.clone(),
            )
            .detailed(true)
            .context(self.on_context_menu.clone())
            .start(Some(start.clone()))
            .render(cx)
            .number(SharedString::from(number.to_string()))
            .chosen(place == self.at)
        });

        div()
            .id("song-place")
            .role(Role::Group)
            .aria_label(title.clone())
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                PagedHead::new("song-place", title)
                    .more(Some(full.clone()))
                    .pb_3(),
            )
            // the rows pad themselves for their hover, so they step out by as much and their
            // numbers line up with the heading
            .child(div().flex().flex_col().gap_1().mx(-pad).children(rows))
            .when(cut, |this| {
                // as wide as the rows, with its label under the heading
                let button = Button::new("song-place-album")
                    .label(t!("song-show-full-album"))
                    .trailing("icons/chevron-right.svg")
                    .small()
                    .ghost()
                    .row()
                    .px(pad)
                    .on_click(move |_, _, cx| navigate(full.clone(), cx));
                this.child(div().mx(-pad).pt_2().child(button))
            })
    }
}

/// Which of `count` songs the list shows for the one at `at`: all of them up to [`WHOLE`], else the
/// [`SHOWN`] around it.
fn shown(at: usize, count: usize) -> Range<usize> {
    if count <= WHOLE {
        return 0..count;
    }
    let start = at.saturating_sub(SHOWN / 2).min(count - SHOWN);
    start..start + SHOWN
}

#[cfg(test)]
mod tests {
    use super::{SHOWN, WHOLE, shown};

    #[test]
    fn a_short_album_shows_whole() {
        assert_eq!(shown(5, WHOLE), 0..WHOLE);
        assert_eq!(shown(0, 1), 0..1);
    }

    #[test]
    fn a_long_album_shows_the_songs_around_the_open_one() {
        assert_eq!(shown(10, 30), 6..15);
        // near either end the window stops at the album's edge and stays as long
        assert_eq!(shown(1, 30), 0..SHOWN);
        assert_eq!(shown(29, 30), 30 - SHOWN..30);
    }
}
