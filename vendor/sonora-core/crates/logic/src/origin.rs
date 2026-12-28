//! Where the tracks of a queue came from: the album, playlist, radio or station they were started
//! from, how it loads and how a station goes on.

use std::sync::Arc;

use anyhow::{Context as _, Result};
use music::features::{AiMarks, CollectionRadio, Radio, Stations};
use music::{Features, ItemId, MusicApi, RadioSeed, Track, TrackId};
use serde::{Deserialize, Serialize};

use crate::ai::drop_marked;
use crate::library::Shelf;
use crate::station::{self, MARKED_STRETCHES};

/// What kind of collection a queued track came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Whence {
    Album,
    Playlist,
    Artist,
    /// The radio of a track, whose id the origin carries.
    Radio,
    /// The radio of a whole album, playlist or artist, whose id the origin carries.
    #[serde(rename = "collection-radio")]
    CollectionRadio(RadioSeed),
    /// A station of the provider's own, which plays on without end.
    Station,
    Saved,
    Local,
}

/// The collection a queued track came from. While one of its tracks plays, its page shows a pause
/// button and the queue names it. Two origins are the same collection when kind and id match, and
/// the name is only for display.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Origin {
    pub whence: Whence,
    /// The collection, or the seed track of a track's radio. The saved songs and the local
    /// files carry an empty one.
    pub id: ItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Arc<str>>,
}

impl PartialEq for Origin {
    fn eq(&self, other: &Self) -> bool {
        self.whence == other.whence && self.id == other.id
    }
}

impl Eq for Origin {}

impl Origin {
    pub fn album(id: ItemId) -> Self {
        Self::of(Whence::Album, id)
    }

    pub fn playlist(id: ItemId) -> Self {
        Self::of(Whence::Playlist, id)
    }

    pub fn artist(id: ItemId) -> Self {
        Self::of(Whence::Artist, id)
    }

    /// The radio `seed` starts. A station seeds none, and comes back with an empty id.
    pub fn radio(seed: &TrackId) -> Self {
        Self::of(Whence::Radio, ItemId::of_track(seed).unwrap_or_default())
    }

    pub fn collection_radio(seed: RadioSeed, id: ItemId) -> Self {
        Self::of(Whence::CollectionRadio(seed), id)
    }

    pub fn station(id: ItemId) -> Self {
        Self::of(Whence::Station, id)
    }

    pub fn saved() -> Self {
        Self::of(Whence::Saved, ItemId::default())
    }

    pub fn local() -> Self {
        Self::of(Whence::Local, ItemId::default())
    }

    /// The shelf whose provider holds the collection.
    pub fn shelf(&self) -> Shelf {
        match self.whence {
            Whence::Local => Shelf::Local,
            _ => Shelf::of(&self.id),
        }
    }

    pub fn named(mut self, name: impl Into<Arc<str>>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Whether `load` can fetch this collection from its provider. Local files are listed only
    /// by the library, which starts them from its own table.
    pub fn fetched(&self) -> bool {
        !matches!(self.whence, Whence::Local)
    }

    /// Loads the collection once for playback or queue placement, retaining radio continuation.
    /// `features` are those of the provider holding it. Without [`Radio`] a song collection is
    /// just the track itself, and a collection's radio cannot be had at all.
    pub async fn load(
        &self,
        client: &dyn MusicApi,
        features: &Features,
        skip_ai: bool,
    ) -> Result<(Vec<Track>, Option<station::Next>)> {
        let tracks = match self.whence {
            Whence::Album => client.album_tracks(self.id.as_str()).await?,
            Whence::Playlist => client.playlist_tracks(self.id.as_str()).await?,
            Whence::Artist => client.artist_tracks(self.id.as_str()).await?,
            Whence::Saved => client.saved_tracks().await?,
            Whence::Radio if !features.has::<dyn Radio>() => {
                return Ok((vec![client.track(self.id.as_str()).await?], None));
            }
            Whence::CollectionRadio(_) if !features.has::<dyn Radio>() => {
                anyhow::bail!("the provider seeds no radio")
            }
            Whence::Radio | Whence::CollectionRadio(_) | Whence::Station => {
                let (mut tracks, next) = self
                    .station_stretch(client, features, None, skip_ai)
                    .await?;
                tracks.retain(|track| track.playable);
                return Ok((tracks, next));
            }
            Whence::Local => anyhow::bail!("local collections are supplied by the library"),
        };
        Ok((tracks, None))
    }

    /// The stretch of the station this origin names, from its start or from the continuation
    /// `from`. Only a radio or a provider's station is a station. `features` decide whether a collection's radio comes
    /// from the provider or is blended from track radios. With `skip_ai` the songs the provider
    /// marks as made by AI are left out before any of them can start playing.
    pub async fn station_stretch(
        &self,
        client: &dyn MusicApi,
        features: &Features,
        from: Option<&station::Next>,
        skip_ai: bool,
    ) -> Result<(Vec<Track>, Option<station::Next>)> {
        let (mut tracks, mut next) = self.stretch(client, features, from).await?;
        if !skip_ai {
            return Ok((tracks, next));
        }
        let Some(marks) = features.get::<dyn AiMarks>() else {
            return Ok((tracks, next));
        };
        drop_marked(Some(marks.clone()), &mut tracks).await;
        for _ in 0..MARKED_STRETCHES {
            let Some(from) = next.clone().filter(|_| tracks.is_empty()) else {
                break;
            };
            (tracks, next) = self.stretch(client, features, Some(&from)).await?;
            drop_marked(Some(marks.clone()), &mut tracks).await;
        }
        Ok((tracks, next))
    }

    /// Whether a provider with `features` can go on from this collection, which only a radio or a
    /// station does.
    pub fn goes_on(&self, features: &Features) -> bool {
        match self.whence {
            Whence::Station => features.has::<dyn Stations>(),
            Whence::Radio | Whence::CollectionRadio(_) => features.has::<dyn Radio>(),
            _ => false,
        }
    }

    async fn stretch(
        &self,
        client: &dyn MusicApi,
        features: &Features,
        from: Option<&station::Next>,
    ) -> Result<(Vec<Track>, Option<station::Next>)> {
        if self.whence == Whence::Station {
            let stations = features
                .get::<dyn Stations>()
                .context("the provider plays no stations")?;
            let token = match from {
                Some(next) => Some(next.provider().context("a station is never blended")?),
                None => None,
            };
            let (tracks, next) = stations.stretch(self.id.as_str(), token).await?;
            return Ok((tracks, next.map(station::Next::Provider)));
        }
        let radio = features
            .get::<dyn Radio>()
            .context("the provider seeds no radio")?;
        match self.whence {
            Whence::CollectionRadio(seed) => {
                let native = features.get::<dyn CollectionRadio>();
                station::collection_radio(
                    client,
                    &*radio,
                    native.as_deref(),
                    seed,
                    self.id.as_str(),
                    from,
                )
                .await
            }
            _ => {
                let token = match from {
                    Some(next) => Some(next.provider().context("a song's radio is never blended")?),
                    None => None,
                };
                let (tracks, next) = radio.track_radio(self.id.as_str(), token).await?;
                Ok((tracks, next.map(station::Next::Provider)))
            }
        }
    }

    pub fn of(whence: Whence, id: ItemId) -> Self {
        Self {
            whence,
            id,
            name: None,
        }
    }
}

/// How an app names the collection a queued song came from. The play order tags its songs with it
/// and reads from it which collections go on by themselves.
pub trait Provenance: Clone + PartialEq {
    /// The collection this names, or `None` for one the queue could not go on from, such as a
    /// search.
    fn source(&self) -> Option<Origin>;

    /// The radio of `seed`, which the similar songs behind a queue are tagged with.
    fn radio_of(seed: &Track) -> Self;
}

impl Provenance for Origin {
    fn source(&self) -> Option<Origin> {
        Some(self.clone())
    }

    fn radio_of(seed: &Track) -> Self {
        let id = seed.id.clone().unwrap_or_default();
        Self::radio(&id).named(seed.name.clone())
    }
}
