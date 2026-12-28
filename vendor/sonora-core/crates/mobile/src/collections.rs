//! Whole albums, playlists and artists played or queued by name, radios, and the library of a
//! provider that keeps it apart from the favorites.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use logic::queue::QueuePlacement;
use logic::station::Station;
use music::features::{
    AccountFollows, EditableLibrary, PlaylistCovers, PlaylistOrder, PlaylistVisibility, Radio,
};
use music::{Features, ItemId, MediaKind, MusicApi, RadioSeed, TrackId};

use crate::links::ItemKind;
use crate::player::radio::Tuned;
use crate::player::{Command, Origin, OriginKind, Playback};
use crate::session::Signed;
use crate::{CoreError, Sonora, catalogue};

/// What the account of a provider can do, so a menu offers nothing it has no answer for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct Abilities {
    /// Whether songs and collections seed a radio.
    pub radio: bool,
    /// Whether the library is apart from the favorites and takes songs and albums.
    pub editable_library: bool,
    /// Whether playlists can be made and changed, which a guest cannot do.
    pub playlists: bool,
    pub playlist_covers: bool,
    pub playlist_order: bool,
    pub playlist_visibility: bool,
    /// Whether other accounts can be followed.
    pub follows: bool,
}

/// Where songs go in the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum QueuePlace {
    /// Right after the playing song.
    Next,
    /// After what was queued by hand.
    End,
    /// After everything but the similar songs.
    Last,
}

/// What became of songs meant for the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct QueueAnswer {
    pub count: u32,
    /// Whether they started playing, since nothing did.
    pub started: bool,
}

/// Somebody a song names for their part in it, and what that was. The role is empty for a label.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SongCredit {
    pub name: String,
    pub role: String,
}

/// What the library of an `editable_library` provider holds.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct LibraryIds {
    pub tracks: Vec<String>,
    pub albums: Vec<String>,
}

impl From<QueuePlace> for QueuePlacement {
    fn from(place: QueuePlace) -> Self {
        match place {
            QueuePlace::Next => Self::Next,
            QueuePlace::End => Self::End,
            QueuePlace::Last => Self::Last,
        }
    }
}

fn abilities(signed: &Signed) -> Abilities {
    let has: &Features = &signed.features;
    let member = signed.account.authenticated;
    Abilities {
        radio: has.has::<dyn Radio>(),
        editable_library: member && signed.shape.editable() && has.has::<dyn EditableLibrary>(),
        playlists: member,
        playlist_covers: member && has.has::<dyn PlaylistCovers>(),
        playlist_order: member && has.has::<dyn PlaylistOrder>(),
        playlist_visibility: member && has.has::<dyn PlaylistVisibility>(),
        follows: member && has.has::<dyn AccountFollows>(),
    }
}

/// Every song of the collection `origin` names, as the desktop loads it to play it.
async fn songs(api: &dyn MusicApi, origin: &Origin) -> Result<Vec<music::Track>> {
    match origin.kind {
        OriginKind::Album => api.album_tracks(&origin.id).await,
        OriginKind::Playlist => api.playlist_tracks(&origin.id).await,
        OriginKind::Artist => api.artist_tracks(&origin.id).await,
        OriginKind::Library => api.saved_tracks().await,
        kind => anyhow::bail!("{kind:?} is not a collection"),
    }
}

/// What of `all` is left to queue behind `held`, the songs of the same collection already there.
/// A song that is in the collection twice counts twice.
fn rest(all: Vec<music::Track>, held: &[music::Track]) -> Vec<music::Track> {
    let mut known: HashMap<&TrackId, usize> = HashMap::new();
    for id in held.iter().filter_map(|track| track.id.as_ref()) {
        *known.entry(id).or_default() += 1;
    }
    all.into_iter()
        .filter(|track| {
            match track
                .id
                .as_ref()
                .and_then(|id| known.get_mut(id))
                .filter(|left| **left > 0)
            {
                Some(left) => {
                    *left -= 1;
                    false
                }
                None => true,
            }
        })
        .collect()
}

impl Sonora {
    /// Every song of a collection. An album or a playlist that is downloaded still has its songs
    /// when the service is out of reach.
    async fn listed(
        &self,
        provider: &str,
        origin: &Origin,
    ) -> Result<Vec<music::Track>, CoreError> {
        let (accounts, downloads) = (self.accounts.clone(), self.downloads.clone());
        let (provider, origin) = (provider.to_owned(), origin.clone());
        self.run(async move {
            let fresh = async { songs(&*accounts.arrived(&provider).await?.api, &origin).await };
            let copy = || match origin.kind {
                OriginKind::Album => Some(downloads.album(&provider, &origin.id)?.tracks),
                OriginKind::Playlist => Some(downloads.playlist(&provider, &origin.id)?.tracks),
                _ => None,
            };
            catalogue::kept(&accounts, &provider, fresh, copy).await
        })
        .await
    }
}

/// Where the song at `index` of `ids` is among `tracks`, which are the ones of them that are still
/// known. A list may hold the same song twice, so its id alone does not tell.
pub(crate) fn found_at(ids: &[String], tracks: &[music::Track], index: usize) -> usize {
    let mut at = 0;
    for id in ids.iter().take(index) {
        let known = tracks.get(at).and_then(|track| track.id.as_ref());
        at += usize::from(known.is_some_and(|known| *known == **id));
    }
    if at < tracks.len() { at } else { 0 }
}

/// What the radio of a collection or a station grows from.
fn radio_source(origin: &Origin) -> Option<logic::origin::Origin> {
    let id = ItemId::provider(&origin.id);
    match origin.kind {
        OriginKind::Album => Some(logic::origin::Origin::collection_radio(
            RadioSeed::Album,
            id,
        )),
        OriginKind::Playlist => Some(logic::origin::Origin::collection_radio(
            RadioSeed::Playlist,
            id,
        )),
        OriginKind::Artist => Some(logic::origin::Origin::collection_radio(
            RadioSeed::Artist,
            id,
        )),
        OriginKind::Station => Some(logic::origin::Origin::station(id)),
        _ => None,
    }
}

#[uniffi::export]
impl Sonora {
    /// What the account signed in to `provider` can do. Nothing when there is none.
    pub fn abilities(&self, provider: String) -> Abilities {
        self.accounts
            .signed(&provider)
            .map(|signed| abilities(&signed))
            .unwrap_or_default()
    }

    /// Plays a whole collection at once when `known`, the songs a page shows of it, is all there is
    /// of it. Otherwise it answers nothing, and `play_collection` reads the rest first.
    pub fn play_known(
        &self,
        provider: String,
        origin: Origin,
        shuffled: bool,
        known: Vec<String>,
    ) -> Option<Playback> {
        let whole = match origin.kind {
            OriginKind::Artist => false,
            OriginKind::Playlist => !self.accounts.is_partial(&provider, &origin.id),
            OriginKind::Library => !self.pages.library.arriving(&provider, known.len()),
            _ => true,
        };
        if !whole {
            return None;
        }
        let tracks = self.accounts.pooled(&provider, &known);
        (tracks.len() == known.len() && tracks.iter().any(|track| track.playable)).then(|| {
            self.player.tap(Command::PlayAny {
                slug: provider,
                tracks,
                origin: Some(origin),
                shuffled,
                opener: None,
            })
        })
    }

    /// Reads a whole collection and plays it, in a random order with `shuffled`. Whatever else was
    /// started meanwhile wins.
    pub async fn play_collection(
        &self,
        provider: String,
        origin: Origin,
        shuffled: bool,
    ) -> Result<(), CoreError> {
        let start = self.player.claim();
        let tracks = self.listed(&provider, &origin).await?;
        if !tracks.iter().any(|track| track.playable) {
            return Err(CoreError::Failed {
                message: "the collection has nothing to play".into(),
            });
        }
        if self.player.holds(start) {
            self.player.send(Command::PlayAny {
                slug: provider,
                tracks,
                origin: Some(origin),
                shuffled,
                opener: None,
            });
        }
        Ok(())
    }

    /// Reads a collection into the queue.
    pub async fn queue_collection(
        &self,
        provider: String,
        origin: Origin,
        place: QueuePlace,
    ) -> Result<QueueAnswer, CoreError> {
        let tracks = self.listed(&provider, &origin).await?;
        match self.placed(provider, tracks, Some(origin), place) {
            QueueAnswer { count: 0, .. } => Err(CoreError::Failed {
                message: "the collection has nothing to play".into(),
            }),
            placed => Ok(placed),
        }
    }

    /// Puts songs the core handed out into the queue. Ones the provider does not stream stay out.
    pub fn queue_tracks(
        &self,
        provider: String,
        track_ids: Vec<String>,
        place: QueuePlace,
    ) -> QueueAnswer {
        let tracks = self.accounts.pooled(&provider, &track_ids);
        self.placed(provider, tracks, None, place)
    }

    /// Everyone the provider credits on a song beyond its artists.
    pub async fn song_credits(
        &self,
        provider: String,
        track_id: String,
    ) -> Result<Vec<SongCredit>, CoreError> {
        let signed = self.accounts.arrived(&provider).await?;
        self.run(async move {
            let credits = signed.api.credits(&track_id).await?;
            Ok(credits
                .into_iter()
                .map(|credit| SongCredit {
                    name: credit.name,
                    role: credit.role,
                })
                .collect())
        })
        .await
    }

    /// Takes a song out of the plays kept on this phone.
    pub fn remove_from_history(&self, provider: String, track_id: String) {
        if let Some(scope) = self.accounts.scope(&provider) {
            self.history.remove(&scope, &track_id);
        }
    }

    /// Plays a song and then songs like it, for as long as the provider has more.
    /// Answers nothing when the song is not known any more.
    pub fn start_radio(&self, provider: String, track_id: String) -> Option<Playback> {
        let track = self
            .accounts
            .pooled(&provider, std::slice::from_ref(&track_id))
            .pop()?;
        let source = logic::origin::Origin::radio(track.id.as_ref()?);
        let origin = Origin {
            kind: OriginKind::Radio,
            id: track_id,
            name: track.name.clone(),
        };
        Some(self.player.tap(Command::Radio(Tuned {
            slug: provider,
            station: Some(Station::opening(origin.clone(), source)),
            origin,
            opener: vec![track],
        })))
    }

    /// Plays songs like those of a collection, or a station when `origin` is one. Whatever else was
    /// started meanwhile wins.
    pub async fn start_collection_radio(
        &self,
        provider: String,
        origin: Origin,
    ) -> Result<(), CoreError> {
        let start = self.player.claim();
        let signed = self.accounts.arrived(&provider).await?;
        let skip_ai = self.accounts.settings.blocks_ai();
        let source = radio_source(&origin);
        let (source, opener, next) = self
            .run(async move {
                let source = source.context("no radio grows from this")?;
                let (mut opener, next) = source
                    .station_stretch(&*signed.api, &signed.features, None, skip_ai)
                    .await?;
                opener.retain(|track| track.playable);
                anyhow::ensure!(!opener.is_empty(), "the radio is empty");
                Ok((source, opener, next))
            })
            .await?;
        if self.player.holds(start) {
            let kind = if origin.kind == OriginKind::Station {
                OriginKind::Station
            } else {
                OriginKind::Radio
            };
            let origin = Origin { kind, ..origin };
            let station = next.map(|next| Station::from(origin.clone(), source, next));
            self.player.send(Command::Radio(Tuned {
                slug: provider,
                origin,
                opener,
                station,
            }));
        }
        Ok(())
    }

    /// The songs and albums in the library of a provider that keeps it apart from the favorites.
    pub async fn library_ids(&self, provider: String) -> Result<LibraryIds, CoreError> {
        let signed = self.accounts.arrived(&provider).await?;
        self.run(async move {
            let (tracks, albums) =
                futures::try_join!(signed.api.all_tracks(), signed.api.all_albums())?;
            Ok(LibraryIds {
                tracks: tracks
                    .iter()
                    .filter_map(|track| Some(track.id.as_ref()?.to_string()))
                    .collect(),
                albums: albums
                    .iter()
                    .map(|album| album.id.as_str().to_owned())
                    .collect(),
            })
        })
        .await
    }

    /// Puts a song or an album into the library, or takes it out.
    pub async fn set_in_library(
        &self,
        provider: String,
        kind: ItemKind,
        id: String,
        present: bool,
    ) -> Result<(), CoreError> {
        let (signed, shelves) = (
            self.accounts.arrived(&provider).await?,
            self.pages.library.clone(),
        );
        self.run(async move {
            let library: Arc<dyn EditableLibrary> = signed
                .features
                .get()
                .context("the library cannot be edited")?;
            library
                .set_in_library(MediaKind::from(kind), &id, present)
                .await?;
            shelves.reread(&provider, &signed);
            Ok(())
        })
        .await
    }
}

impl Sonora {
    /// Reads the rest of a playlist that starts to play from the page of it that was read, and
    /// queues it behind `held`.
    pub(crate) fn complete(&self, slug: String, origin: Origin, held: Vec<music::Track>) {
        let (accounts, player) = (self.accounts.clone(), self.player.clone());
        let start = player.claim();
        self.runtime.spawn(async move {
            let Ok(signed) = accounts.arrived(&slug).await else {
                return;
            };
            match songs(&*signed.api, &origin).await {
                Ok(all) if player.holds(start) => {
                    player.send(Command::Complete {
                        slug,
                        origin,
                        rest: rest(all, &held),
                    });
                }
                Ok(_) => {}
                Err(error) => {
                    log::warn!("player: only a part of the playlist is queued: {error:#}")
                }
            }
        });
    }

    fn placed(
        &self,
        slug: String,
        mut tracks: Vec<music::Track>,
        origin: Option<Origin>,
        place: QueuePlace,
    ) -> QueueAnswer {
        tracks.retain(|track| track.playable);
        let count = tracks.len() as u32;
        let started = self.player.playback().track.is_none();
        if count > 0 {
            self.player.send(Command::Place {
                slug,
                tracks,
                origin,
                placement: place.into(),
            });
        }
        QueueAnswer { count, started }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_song_that_is_in_a_list_twice_is_found_where_it_was_tapped() {
        let ids = ["a", "b", "a", "c"].map(str::to_owned);
        let known = |ids: &[&str]| -> Vec<music::Track> {
            ids.iter()
                .map(|id| music::Track {
                    id: Some(TrackId::from(*id)),
                    ..Default::default()
                })
                .collect()
        };
        let whole = known(&["a", "b", "a", "c"]);
        assert_eq!(
            [0, 1, 2, 3].map(|index| found_at(&ids, &whole, index)),
            [0, 1, 2, 3]
        );
        assert_eq!(
            found_at(&ids, &known(&["a", "a", "c"]), 2),
            1,
            "the pool forgot one before it"
        );
        assert_eq!(
            found_at(&ids, &known(&["a", "b", "a"]), 3),
            0,
            "the pool forgot the song itself"
        );
        assert_eq!(found_at(&ids, &[], 1), 0);
    }

    #[test]
    fn the_rest_of_a_playlist_leaves_out_each_song_it_has_once() {
        let songs = |ids: &[&str]| -> Vec<music::Track> {
            ids.iter()
                .map(|id| music::Track {
                    id: Some(TrackId::from(*id)),
                    ..Default::default()
                })
                .collect()
        };
        let left = rest(songs(&["a", "b", "a", "c", "b"]), &songs(&["a", "b"]));
        let left: Vec<_> = left
            .iter()
            .filter_map(|track| track.id.as_ref())
            .map(|id| id.to_string())
            .collect();
        assert_eq!(left, ["a", "c", "b"]);
    }
}
