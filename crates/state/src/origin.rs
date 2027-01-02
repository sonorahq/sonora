//! The desktop queue remembers which library page started a saved collection.
//! Providers and Connect both see the same collection.

use std::ops::Deref;
use std::sync::Arc;

use logic::origin::{Origin as Collection, Provenance, Whence};
use music::connect;
use music::{ItemId, RadioSeed, Track, TrackId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Source {
    #[default]
    Standard,
    Favorites,
    ConnectSaved,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    #[serde(flatten)]
    pub(crate) collection: Collection,
    #[serde(default, skip_serializing_if = "Source::implicit")]
    source: Source,
}

impl Source {
    fn implicit(&self) -> bool {
        *self == Self::Standard
    }
}

impl From<Collection> for Origin {
    fn from(collection: Collection) -> Self {
        Self {
            collection,
            source: Source::Standard,
        }
    }
}

impl Deref for Origin {
    type Target = Collection;

    fn deref(&self) -> &Collection {
        &self.collection
    }
}

impl Provenance for Origin {
    fn source(&self) -> Option<Collection> {
        self.collection.source()
    }

    fn radio_of(seed: &Track) -> Self {
        Collection::radio_of(seed).into()
    }
}

impl Origin {
    pub fn favorites() -> Self {
        Self {
            collection: Collection::saved(),
            source: Source::Favorites,
        }
    }

    pub fn is_favorites(&self) -> bool {
        self.source == Source::Favorites
    }

    pub(crate) fn handed_over(collection: Collection) -> Self {
        // Taking back playback changes the device, but Connect still supplied
        // the context and did not distinguish Songs from Favorites.
        let source = match collection.whence {
            Whence::Saved => Source::ConnectSaved,
            _ => Source::Standard,
        };
        Self { collection, source }
    }

    pub(crate) fn remote(context: &connect::Collection) -> Self {
        match context {
            connect::Collection::Saved => Self::handed_over(Collection::saved()),
            connect::Collection::Album(id) => Self::album(ItemId::provider(id)),
            connect::Collection::Playlist(id) => Self::playlist(ItemId::provider(id)),
            connect::Collection::Radio(id) => Self::radio(&TrackId::Provider(id.clone())),
            connect::Collection::CollectionRadio(seed, id) => {
                Self::collection_radio(*seed, ItemId::provider(id))
            }
        }
    }

    /// Connect reports a single saved context. Either library button can control it.
    pub(crate) fn controls(&self, requested: &Self) -> bool {
        self == requested
            || (self.source == Source::ConnectSaved && requested.whence == Whence::Saved)
    }

    pub fn named(mut self, name: impl Into<Arc<str>>) -> Self {
        self.collection = self.collection.named(name);
        self
    }

    pub fn saved() -> Self {
        Collection::saved().into()
    }
    pub fn local() -> Self {
        Collection::local().into()
    }
    pub fn album(id: ItemId) -> Self {
        Collection::album(id).into()
    }
    pub fn artist(id: ItemId) -> Self {
        Collection::artist(id).into()
    }
    pub fn playlist(id: ItemId) -> Self {
        Collection::playlist(id).into()
    }
    pub fn station(id: ItemId) -> Self {
        Collection::station(id).into()
    }
    pub fn radio(seed: &TrackId) -> Self {
        Collection::radio(seed).into()
    }
    pub fn collection_radio(seed: RadioSeed, id: ItemId) -> Self {
        Collection::collection_radio(seed, id).into()
    }
    pub fn of(whence: Whence, id: ItemId) -> Self {
        Collection::of(whence, id).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logic::queue::Order;

    #[test]
    fn a_restored_queue_keeps_favorites_distinct_from_songs() {
        let mut queue = Order::new(false);
        let track = |id| Track {
            id: Some(TrackId::Provider(String::from(id))),
            playable: true,
            ..Track::default()
        };
        queue.start(vec![track("favorite")], 0, Some(Origin::favorites()));
        let saved = queue.record("fixture").unwrap();
        let bytes = serde_json::to_vec(&saved).unwrap();
        let mut restored = Order::<Origin>::new(false);
        restored.revive(serde_json::from_slice(&bytes).unwrap());
        assert_eq!(restored.origin(), Some(&Origin::favorites()));
        assert_ne!(restored.origin(), Some(&Origin::saved()));
        assert_eq!(
            restored.origin().unwrap().source(),
            Some(Collection::saved())
        );

        let legacy = serde_json::to_value(Collection::saved()).unwrap();
        assert_eq!(
            serde_json::from_value::<Origin>(legacy.clone()).unwrap(),
            Origin::saved()
        );
        assert_eq!(serde_json::to_value(Origin::saved()).unwrap(), legacy);
    }
}
