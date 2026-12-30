use music::{ItemId, TrackId};
use state::Shelf;
use ui::{Pin, PinKind};

/// A page item as a menu or the cover viewer holds it: the text its provider knows it by, and the
/// shelf of that provider. Two of them are the same item when both match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shelved {
    pub(crate) id: String,
    pub(crate) shelf: Shelf,
}

impl Shelved {
    pub(crate) fn item(id: &ItemId) -> Self {
        Self {
            id: id.to_string(),
            shelf: Shelf::of(id),
        }
    }

    pub(crate) fn track(id: &TrackId) -> Self {
        Self {
            id: id.to_string(),
            shelf: Shelf::of_track(id),
        }
    }

    /// What a pin stands for, or `None` for the liked songs, a station or a folder, which are no
    /// page item.
    pub(crate) fn pinned(pin: &Pin) -> Option<Self> {
        match pin.kind {
            PinKind::Song => Some(Self::track(&state::pinned_track(pin))),
            PinKind::Album | PinKind::Artist | PinKind::Playlist => {
                Some(Self::item(&state::pinned_item(pin)))
            }
            PinKind::Liked | PinKind::Radio | PinKind::Station | PinKind::Folder => None,
        }
    }
}

/// The album, artist, playlist or genre a route or an inline link opens. Both keep the id as
/// text, so this is where navigation reads it back.
pub(crate) fn routed(id: &str) -> ItemId {
    ItemId::read(id)
}
