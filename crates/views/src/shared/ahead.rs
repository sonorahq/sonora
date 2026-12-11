use gpui::prelude::*;
use gpui::{App, Div, Stateful};
use router::{Destination, Link as _};
use state::{Ahead, Peek, Spot};
use ui::Card;

use crate::shared::shelved::routed;

/// Tells the reader ahead that the pointer came to a `spot` leading to `peek`'s page, or left
/// it.
pub(crate) fn rest(peek: Peek, spot: Spot, resting: bool, cx: &mut App) {
    Ahead::global(cx).update(cx, |ahead, cx| ahead.rest(peek, spot, resting, cx));
}

/// The page `to` opens when it is one worth reading ahead. A router destination is text, so its
/// id is read back here.
pub(crate) fn peek(to: &Destination) -> Option<Peek> {
    match to {
        Destination::Album(id) => Some(Peek::Album(routed(id))),
        Destination::Artist(id) => Some(Peek::Artist(routed(id))),
        Destination::Playlist(id) => Some(Peek::Playlist(routed(id), 0)),
        _ => None,
    }
}

/// A card that reads its page ahead while the pointer rests on it.
pub(crate) trait CardAhead {
    fn reads_ahead(self, peek: Peek) -> Self;
}

impl CardAhead for Card {
    fn reads_ahead(self, peek: Peek) -> Self {
        self.ahead(move |resting, cx| rest(peek.clone(), Spot::Card, resting, cx))
    }
}

/// [`router::Link`] that also reads the page ahead while the pointer rests on the link. The
/// element takes no other `on_hover`.
pub(crate) trait LinkAhead {
    fn link_ahead(self, to: Destination) -> Self;
}

impl LinkAhead for Stateful<Div> {
    fn link_ahead(self, to: Destination) -> Self {
        let peek = peek(&to);
        self.link(to).when_some(peek, |this, peek| {
            this.on_hover(move |resting, _, cx| rest(peek.clone(), Spot::Link, *resting, cx))
        })
    }
}
