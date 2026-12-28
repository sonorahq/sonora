//! The rules of a station, the radio a queue is topped up from so it never runs dry.

use std::collections::HashSet;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use music::features::{AiMarks, CollectionRadio, Radio};
use music::{MusicApi, RadioSeed, Track, TrackId};

use crate::ai::drop_marked;
use crate::origin::{Origin, Provenance, Whence};

/// How many more stretches a station fetches when every song of one is marked as made by AI and
/// left out, so a station that opens on such a song still starts.
pub(crate) const MARKED_STRETCHES: usize = 3;
/// How few tracks may be left to play before the next stretch of radio is asked for. Asking this
/// early keeps the wait for the station off the gap between two tracks.
pub const LOOKAHEAD: usize = 10;

/// How many continuations in a row may bring nothing the queue has not heard before the station
/// is dropped. An empty stretch lands with the queue still short, which asks for the next one
/// straight away, so a provider serving the same tracks over would otherwise never be let go of.
pub const DRY_LIMIT: u8 = 3;

/// How many of a collection's songs seed one stretch of its blended radio.
const BLEND_WIDTH: usize = 3;

/// How many of a collection's songs a blended radio is seeded from before it ends.
const BLEND_SEEDS: usize = 24;

/// Where a station goes on from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// The continuation the provider handed out with the last stretch.
    Provider(String),
    /// A radio Sonora blends from a collection: every seed song, none of which is ever played as
    /// part of it, and the one the next stretch starts at.
    Blend { seeds: Arc<[String]>, at: usize },
}

impl Next {
    /// The provider's continuation, or `None` for a blended radio, which no provider continues.
    pub fn provider(&self) -> Option<&str> {
        match self {
            Self::Provider(token) => Some(token),
            Self::Blend { .. } => None,
        }
    }
}

/// How many stretches in a row have brought nothing new once one lands with `fresh` tracks the
/// queue had not heard, `dry` being the count before it.
pub fn dry_after(dry: u8, fresh: usize) -> u8 {
    match fresh {
        0 => dry.saturating_add(1),
        _ => 0,
    }
}

/// Whether a station that came back empty `dry` times in a row is dropped.
pub fn ran_dry(dry: u8) -> bool {
    dry >= DRY_LIMIT
}

/// Whether a queue with `ahead` tracks left to play is short enough to ask for more.
pub fn runs_low(ahead: usize) -> bool {
    ahead < LOOKAHEAD
}

/// Keeps the playable tracks that are not among `heard`, the ids a queue already holds.
pub fn unheard(tracks: &mut Vec<Track>, heard: &HashSet<TrackId>) {
    tracks
        .retain(|track| track.playable && track.id.as_ref().is_some_and(|id| !heard.contains(id)));
}

/// The radio of the `seed` collection `id`, from its start or from the continuation `from`.
///
/// A provider that builds such a radio itself (`native`, when its seeds name `seed`) is asked
/// first. Any other, or one that fails or answers with nothing, gets a blend of the track radios
/// of a few of the collection's songs picked at random. It opens with the first of them alone,
/// the way a song's radio opens with the song, so playback starts as soon as the collection is
/// read and the radio follows. Each later stretch blends a few more of them until the seeds run
/// out, and none of the seeds is dealt out again.
pub async fn collection_radio(
    client: &dyn MusicApi,
    radio: &dyn Radio,
    native: Option<&dyn CollectionRadio>,
    seed: RadioSeed,
    id: &str,
    from: Option<&Next>,
) -> Result<(Vec<Track>, Option<Next>)> {
    match from {
        Some(Next::Blend { seeds, at }) => return blend(radio, seeds.clone(), *at).await,
        Some(Next::Provider(token)) => {
            let (tracks, next) = native
                .context("the provider builds no radio from a collection")?
                .collection_radio(seed, id, Some(token))
                .await?;
            return Ok((tracks, next.map(Next::Provider)));
        }
        None => {}
    }
    if let Some(native) = native.filter(|native| native.seeds().contains(&seed)) {
        match native.collection_radio(seed, id, None).await {
            Ok((tracks, next)) if !tracks.is_empty() => {
                return Ok((tracks, next.map(Next::Provider)));
            }
            Ok(_) => log::warn!("station: the {seed:?} radio of {id} came back empty, blending"),
            Err(error) => log::warn!("station: no {seed:?} radio of {id}, blending: {error:#}"),
        }
    }
    let songs = match seed {
        RadioSeed::Album => client.album_tracks(id).await?,
        RadioSeed::Playlist => client.playlist_tracks(id).await?,
        RadioSeed::Artist => client.artist_tracks(id).await?,
    };
    let mut seen = HashSet::new();
    let mut songs = songs
        .into_iter()
        .filter(|song| song.playable)
        .filter(|song| song.id.as_ref().is_some_and(|id| seen.insert(id.clone())))
        .collect::<Vec<_>>();
    fastrand::shuffle(&mut songs);
    songs.truncate(BLEND_SEEDS);
    let seeds: Arc<[String]> = songs
        .iter()
        .filter_map(|song| song.provider_id().map(str::to_owned))
        .collect();
    let opener = songs
        .into_iter()
        .next()
        .context("the collection has no song to seed a radio")?;
    Ok((vec![opener], Some(Next::Blend { seeds, at: 0 })))
}

/// The radio of `songs`, for a collection no provider knows by an id. It is blended from the
/// track radios of a few of them picked at random, none of which it deals out.
pub async fn songs_radio(
    radio: &dyn Radio,
    songs: &[String],
    from: Option<&Next>,
) -> Result<(Vec<Track>, Option<Next>)> {
    match from {
        Some(Next::Blend { seeds, at }) => blend(radio, seeds.clone(), *at).await,
        Some(Next::Provider(_)) => anyhow::bail!("no provider continues a blended radio"),
        None => {
            let seeds = fastrand::choose_multiple(songs.iter().cloned(), BLEND_SEEDS);
            blend(radio, seeds.into(), 0).await
        }
    }
}

/// The first songs of a track's radio that `heard` does not hold, for a queue that goes on by
/// itself. Songs `marks` says are made by AI are left out, and a page of nothing but those moves on
/// to the next, as a station does.
pub async fn unheard_radio(
    radio: &dyn Radio,
    seed: &str,
    heard: &HashSet<TrackId>,
    marks: Option<Arc<dyn AiMarks>>,
) -> Result<Vec<Track>> {
    let (mut tracks, mut next) = radio.track_radio(seed, None).await?;
    unheard(&mut tracks, heard);
    drop_marked(marks.clone(), &mut tracks).await;
    for _ in 0..MARKED_STRETCHES {
        let Some(from) = next.take().filter(|_| tracks.is_empty()) else {
            break;
        };
        (tracks, next) = radio.track_radio(seed, Some(&from)).await?;
        unheard(&mut tracks, heard);
        drop_marked(marks.clone(), &mut tracks).await;
    }
    Ok(tracks)
}

/// A stretch of a station: its tracks and where the station goes on after them, or `None` at its
/// end.
pub type Stretch = (Vec<Track>, Option<Next>);

/// The station a queue follows. [`crate::queue::Order`] holds it, asks for more of it once few
/// songs are left and lets go of it when it ends or the queue is cleared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Station<O> {
    pub(crate) origin: O,
    source: Origin,
    next: Option<Next>,
    dry: u8,
}

impl<O> Station<O> {
    /// The station of `source` that nothing has been asked of yet. Its songs are queued with
    /// `origin`, which is how the app names the same collection.
    pub fn opening(origin: O, source: Origin) -> Self {
        Self {
            origin,
            source,
            next: None,
            dry: 0,
        }
    }

    /// The station of `source` that goes on from `next`, once its first stretch is in the queue.
    pub fn from(origin: O, source: Origin, next: Next) -> Self {
        Self {
            next: Some(next),
            ..Self::opening(origin, source)
        }
    }

    /// The collection its stretches are fetched from.
    pub fn source(&self) -> &Origin {
        &self.source
    }

    /// Where the next stretch goes on from, or `None` while the station has yet to start.
    pub fn next(&self) -> Option<&Next> {
        self.next.as_ref()
    }

    /// The station after a stretch landed with `fresh` tracks the queue had not heard and the
    /// continuation `next`. It is gone when the provider has no more of it, or when it came back
    /// empty [`DRY_LIMIT`] times in a row.
    pub(crate) fn landed(self, fresh: usize, next: Option<Next>) -> Option<Self> {
        let dry = dry_after(self.dry, fresh);
        let next = next.filter(|_| !ran_dry(dry))?;
        Some(Self {
            next: Some(next),
            dry,
            ..self
        })
    }
}

impl<O: Provenance> Station<O> {
    /// The station `origin` goes on as when it is a provider's own, which always continues from
    /// its own id as [`music::features::Stations::stretch`] promises. Its continuation needs nothing
    /// from the launch it started in, so a saved queue follows it again.
    pub fn lasting(origin: &O) -> Option<Self> {
        let source = origin
            .source()
            .filter(|source| source.whence == Whence::Station)?;
        let next = Next::Provider(source.id.to_string());
        Some(Self::from(origin.clone(), source, next))
    }
}

/// One stretch of a blended radio: the track radios of the [`BLEND_WIDTH`] seeds from `at`, asked
/// for at once and dealt out in turn, with every seed left out. A seed whose radio fails is
/// skipped, and the stretch fails only when every one of them did. It ends the radio once no
/// seed is left after it.
async fn blend(
    radio: &dyn Radio,
    seeds: Arc<[String]>,
    at: usize,
) -> Result<(Vec<Track>, Option<Next>)> {
    let round = seeds
        .get(at..(at + BLEND_WIDTH).min(seeds.len()))
        .unwrap_or_default();
    let radios = futures::future::join_all(
        round
            .iter()
            .map(|seed| async move { radio.track_radio(seed, None).await }),
    )
    .await;
    let mut failure = None;
    let mut lanes = Vec::new();
    for (seed, radio) in round.iter().zip(radios) {
        match radio {
            Ok((mut tracks, _)) => {
                tracks.retain(|track| !seeded(track, &seeds));
                lanes.push(tracks);
            }
            Err(error) => {
                log::warn!("station: no radio of {seed} to blend: {error:#}");
                failure.get_or_insert(error);
            }
        }
    }
    if let (true, Some(error)) = (lanes.is_empty(), failure) {
        return Err(error);
    }
    let after = at + round.len();
    let next = (after < seeds.len()).then(|| Next::Blend {
        seeds: seeds.clone(),
        at: after,
    });
    Ok((deal(lanes), next))
}

/// Whether `track` is one of the collection's songs the radio grew from.
fn seeded(track: &Track, seeds: &[String]) -> bool {
    track
        .provider_id()
        .is_some_and(|id| seeds.iter().any(|seed| seed == id))
}

/// Deals the tracks of `lanes` out in turn, first of each, then second of each, leaving out any
/// track an earlier lane already dealt.
fn deal(lanes: Vec<Vec<Track>>) -> Vec<Track> {
    let mut seen = HashSet::new();
    let mut lanes = lanes.into_iter().map(Vec::into_iter).collect::<Vec<_>>();
    let mut dealt = Vec::new();
    loop {
        let mut any = false;
        for lane in &mut lanes {
            let Some(track) = lane.next() else {
                continue;
            };
            any = true;
            if track.id.as_ref().is_none_or(|id| seen.insert(id.clone())) {
                dealt.push(track);
            }
        }
        if !any {
            return dealt;
        }
    }
}
