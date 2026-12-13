use gpui::{Hsla, SharedString};
use music::{ArtistRef, SavedArtist};
use router::{Destination, navigate};
use state::{Peek, Sonora, Spot};
use ui::{InlineLink, InlineLinks, Pin, PinKind};

use crate::shared::ahead::rest;
use crate::shared::menus::{CardMenu, Item};
use crate::shared::shelved::routed;

/// Artist names as links, the way every page lists the artists of a track or an album.
pub(crate) trait ArtistLinks {
    /// Links each of `artists` to its page. A right click opens the artist's menu and a drag
    /// hauls a pin of the artist. `fallback` shows when the list is empty.
    fn artists(
        id: impl Into<SharedString>,
        artists: &[ArtistRef],
        fallback: impl Into<SharedString>,
        color: Hsla,
    ) -> Self;
}

impl ArtistLinks for InlineLinks {
    fn artists(
        id: impl Into<SharedString>,
        artists: &[ArtistRef],
        fallback: impl Into<SharedString>,
        color: Hsla,
    ) -> Self {
        InlineLinks::new(
            id,
            artists.iter().map(|artist| {
                InlineLink::new(
                    artist.name.clone(),
                    artist.id.clone().map(|id| id.text().into()),
                )
            }),
            fallback,
            color,
        )
        .on_click(|id, cx| navigate(Destination::Artist(id), cx))
        .on_rest(|id, resting, cx| rest(Peek::Artist(routed(&id)), Spot::Link, resting, cx))
        .on_secondary(|link, event, window, cx| {
            let Some(id) = link.value.as_deref().map(routed) else {
                return;
            };
            let sonora = Sonora::global(cx);
            let artist = sonora
                .library
                .read(cx)
                .artist(&id)
                .cloned()
                .unwrap_or_else(|| SavedArtist {
                    id,
                    name: link.label.to_string(),
                    ..SavedArtist::default()
                });
            let playback = sonora.playback.clone();
            CardMenu::opener(Item::Artist(artist), playback)(event, window, cx);
        })
        .pin_with(|link, cx| {
            let id = routed(link.value.as_deref()?);
            let library = Sonora::global(cx).library.read(cx);
            let cover = library.artist(&id).and_then(|artist| artist.cover.clone());
            Some(Pin::new(PinKind::Artist, id.to_string(), link.label.as_ref()).cover(cover))
        })
    }
}
