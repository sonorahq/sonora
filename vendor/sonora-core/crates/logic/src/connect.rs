//! Playback shared with the account's other devices: what a start from one of them loads, what is
//! told of the queue here, and how a command looks before the device it went to confirms it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use music::connect::{
    Collection, QueuedTrack, RECENT_QUEUE_LIMIT as PREVIOUS, Shuffle, Snapshot, Start,
    UPCOMING_QUEUE_LIMIT as UPCOMING,
};
use music::features::{Profiles, Radio};
use music::{Contributor, Features, ItemId, MusicApi, Track, TrackId};

use crate::origin::{Origin, Whence};
use crate::queue::{Order, QueueKind, QueuePosition};

/// How long a volume or a play state asked of another device is shown before the device has
/// reported it. Reports still on their way when it was asked would otherwise undo it.
pub const HOLD: Duration = Duration::from_secs(5);
/// How close a reported position has to come to the one asked for to count as it.
pub const SEEK_MATCH: Duration = Duration::from_secs(2);

/// What a start loads: the collection to play, where in it, its origin, the queue window to
/// apply, and whether that window still misses songs.
pub type Loaded = (
    Vec<Track>,
    usize,
    Option<Origin>,
    Option<RemoteWindow>,
    bool,
);

/// A queue's past and current occurrences, its upcoming ones with their kinds, and its shuffle,
/// compared to learn whether the listener or playback changed it.
pub type Chosen = (
    Vec<String>,
    Option<String>,
    Vec<(String, QueueKind)>,
    Shuffle,
);

/// The actual history and upcoming order supplied by another device.
pub type RemoteWindow = (
    Vec<(Track, QueuedTrack)>,
    Option<QueuedTrack>,
    Vec<(Track, QueuedTrack)>,
);

/// A value asked of another device, shown in place of what it reports until it reports it.
pub struct Held<T> {
    pub device: String,
    pub value: T,
    pub asked: Instant,
}

impl<T> Held<T> {
    pub fn new(device: &str, value: T) -> Self {
        Self {
            device: device.to_owned(),
            value,
            asked: Instant::now(),
        }
    }

    /// Whether it still stands for `device`.
    pub fn holds(&self, device: &str) -> bool {
        self.holds_for(device, HOLD)
    }

    /// Whether it still stands for `device` when it may be shown for `hold`.
    pub fn holds_for(&self, device: &str, hold: Duration) -> bool {
        self.device == device && self.asked.elapsed() < hold
    }
}

/// Playback asked of another device, drawn in place of its reports until one shows it.
pub struct Shift {
    pub state: Arc<Snapshot>,
    /// What the device last reported, shown again when the hold runs out unconfirmed.
    pub reported: Arc<Snapshot>,
    /// Whether the asked track differs from the last reported one.
    pub new_track: bool,
    pub kind: Shifting,
    /// When it was asked, which a report has to postdate to confirm a position.
    pub asked: SystemTime,
}

/// What a predicted command does, which decides how a report confirms it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shifting {
    /// Moves within a track, so only the asked position confirms it.
    Seek,
    /// Skips to another track and leaves the play state alone.
    Skip,
    /// Starts a track playing, so its play state stands over the reported one.
    Play,
}

impl Shift {
    /// Whether `reported` shows what was asked. Reaching another track is enough for a skip or a
    /// start. Otherwise the device has to have measured, after the ask, a position between the
    /// asked one and where the asked clock has run to, so a seek it carried out late still counts.
    pub fn landed(&self, reported: &Snapshot) -> bool {
        if current_id(reported) != current_id(&self.state) {
            return false;
        }
        if self.new_track && self.kind != Shifting::Seek {
            return true;
        }
        let fresh = reported
            .stamp
            .is_some_and(|stamp| stamp + SEEK_MATCH >= self.asked);
        let live = reported.live_position();
        fresh
            && live + SEEK_MATCH >= self.state.position
            && live <= self.state.live_position() + SEEK_MATCH
    }

    /// The report with the asked track, queue and position drawn over it.
    pub fn over(&self, reported: &Arc<Snapshot>) -> Arc<Snapshot> {
        Arc::new(Snapshot {
            playing: match self.kind {
                Shifting::Play => self.state.playing,
                Shifting::Seek | Shifting::Skip => reported.playing,
            },
            volume: reported.volume,
            shuffle: reported.shuffle,
            repeat: reported.repeat,
            ..(*self.state).clone()
        })
    }
}

/// How many of the queue's next songs the engine playing them is told of: those before the first
/// one the provider cannot play, such as a local file, and at most [`UPCOMING`].
pub fn lined_up(queue: &Order<Origin>) -> usize {
    queue
        .upcoming()
        .take_while(|track| track.id.as_ref().is_some_and(|id| id.provider().is_some()))
        .count()
        .min(UPCOMING)
}

/// Returns the tail of the provider's play history in chronological order.
pub fn recent_queue(queue: &Order<Origin>) -> Vec<QueuedTrack> {
    let mut previous: Vec<_> = queue.connect_previous().rev().take(PREVIOUS).collect();
    previous.reverse();
    previous
}

/// The collection a track was queued from, as the device network names it. `None` for one it has
/// no name for, such as an artist or a radio.
pub fn collection_of(origin: &Origin) -> Option<Collection> {
    match origin.whence {
        Whence::Album => Some(Collection::Album(origin.id.to_string())),
        Whence::Playlist => Some(Collection::Playlist(origin.id.to_string())),
        Whence::Saved => Some(Collection::Saved),
        _ => None,
    }
}

/// Reads a track and, when `adder` is someone the Jam does not list, who they are.
pub async fn read_track(
    client: Arc<dyn MusicApi>,
    features: Features,
    id: String,
    adder: Option<String>,
) -> Result<(Track, Option<(String, Arc<Contributor>)>)> {
    let track = client.track(&id).await?;
    let person = match adder {
        Some(adder) => person(&features, adder).await,
        None => None,
    };
    Ok((track, person))
}

/// Who someone is that a queue names by an id the Jam's members do not list, keyed by that id.
pub async fn person(features: &Features, id: String) -> Option<(String, Arc<Contributor>)> {
    match features.get::<dyn Profiles>()?.account(&id).await {
        Ok(account) => Some((id, Arc::new(account))),
        Err(error) => {
            log::warn!("connect: cannot read who queued a track: {error:#}");
            None
        }
    }
}

/// Reads in what a start names: the collection if it has one the track is in, otherwise the
/// track and the tracks that follow it. `features` are the provider's, which pick where a
/// collection's radio comes from. A handover reads only its current song beyond what is known,
/// so it plays at once, and says whether songs are missing for `Devices::fill` to read.
pub async fn load(
    client: Arc<dyn MusicApi>,
    features: Features,
    start: Start,
    mut known: HashMap<String, Track>,
) -> Result<Loaded> {
    let Start {
        state: start,
        preserve_queue,
        restart,
    } = start;
    let (tracks, origin) = if restart {
        match &start.context {
            Some(Collection::Album(id)) => {
                let origin = Origin::album(ItemId::provider(id.as_str()));
                (client.album_tracks(id).await?, Some(origin))
            }
            Some(Collection::Playlist(id)) => (
                client.playlist_tracks(id).await?,
                Some(Origin::playlist(ItemId::provider(id.as_str()))),
            ),
            Some(Collection::Saved) => (client.saved_tracks().await?, Some(Origin::saved())),
            // a radio that was refused elsewhere plays here: its seed, then what the station brings
            Some(Collection::Radio(id)) => {
                let mut tracks = match features.get::<dyn Radio>() {
                    Some(radio) => radio
                        .track_radio(id, None)
                        .await
                        .map(|(tracks, _)| tracks)
                        .unwrap_or_default(),
                    None => Vec::new(),
                };
                tracks.retain(|track| track.playable && track.provider_id() != Some(id));
                tracks.insert(0, client.track(id).await?);
                (tracks, Some(Origin::radio(&TrackId::Provider(id.clone()))))
            }
            Some(Collection::CollectionRadio(seed, id)) => {
                let origin = Origin::collection_radio(*seed, ItemId::provider(id.as_str()));
                // the other device's playback carries on here as it was, so it is taken as chosen
                let (tracks, _) = origin.load(&*client, &features, false).await?;
                (tracks, Some(origin))
            }
            None => (Vec::new(), None),
        }
    } else {
        (Vec::new(), None)
    };

    known.extend(
        tracks
            .iter()
            .filter_map(|track| Some((track.provider_id()?.to_owned(), track.clone()))),
    );
    let accepts = |track: &Track| {
        start
            .track
            .as_ref()
            .is_none_or(|listed| track.provider_id() == Some(listed.id.as_str()))
    };
    let index = start
        .index
        .filter(|at| tracks.get(*at).is_some_and(accepts))
        .or_else(|| {
            let mut matches = tracks
                .iter()
                .enumerate()
                .filter(|(_, track)| accepts(track));
            let (index, _) = matches.next()?;
            (start.track.is_none() || matches.next().is_none()).then_some(index)
        });
    let resolved = if preserve_queue || index.is_none() {
        let ids: Vec<_> = start
            .previous
            .iter()
            .chain(&start.track)
            .chain(&start.upcoming)
            .map(|track| track.id.clone())
            .collect();
        let read = match restart {
            true => start.track.iter().map(|track| track.id.clone()).collect(),
            false => ids.clone(),
        };
        resolve_queue(&*client, &mut known, read).await;
        ids.iter().map(|id| known.get(id).cloned()).collect()
    } else {
        Vec::new()
    };
    let gaps = restart && resolved.iter().any(Option::is_none);
    let (tracks, index) = if restart {
        match index {
            Some(index) => (tracks, index),
            None => {
                anyhow::ensure!(
                    start.track.is_some()
                        && resolved
                            .get(start.previous.len())
                            .is_some_and(Option::is_some),
                    "cannot load the transferred current track"
                );
                let index = resolved.iter().take(start.previous.len()).flatten().count();
                let tracks: Vec<_> = resolved.iter().flatten().cloned().collect();
                (tracks, index)
            }
        }
    } else {
        (Vec::new(), 0)
    };
    let window = preserve_queue.then(|| {
        let mut resolved = resolved.into_iter();
        let past = resolved
            .by_ref()
            .take(start.previous.len())
            .zip(&start.previous)
            .filter_map(|(track, listed)| Some((track?, listed.clone())))
            .collect();
        // The current song has its own slot in the resolver, outside history and upcoming.
        if start.track.is_some() {
            resolved.next();
        }
        let next = resolved
            .zip(&start.upcoming)
            .filter_map(|(track, listed)| Some((track?, listed.clone())))
            .collect();
        (past, start.track.clone(), next)
    });

    Ok((tracks, index, origin, window, gaps))
}

/// Fetches each missing song once, concurrently, then reconstructs the requested order.
/// Repeated occurrences share metadata; an unavailable song remains an explicit gap.
pub async fn resolve_queue(
    client: &dyn MusicApi,
    known: &mut HashMap<String, Track>,
    ids: Vec<String>,
) -> Vec<Option<Track>> {
    let mut requested = HashSet::new();
    let missing: Vec<_> = ids
        .iter()
        .filter(|id| !known.contains_key(*id) && requested.insert(*id))
        .cloned()
        .collect();
    if !missing.is_empty() {
        match client.tracks_by_id(&missing).await {
            Ok(tracks) => known.extend(tracks),
            Err(error) => log::warn!("connect: cannot read queue tracks: {error:#}"),
        }
    }
    ids.iter().map(|id| known.get(id).cloned()).collect()
}

/// The queue's occurrences by section and its shuffle, with why each upcoming one is there,
/// leaving out the autoplay suggestions, which arrive on their own while a handover's songs load
/// and change nothing the listener or playback did. A skip shows as the current occurrence
/// changing.
pub fn chosen(queue: &Order<Origin>) -> Chosen {
    let uid = |at| queue.uid(at).map(str::to_owned);
    let past = (0..queue.past().len())
        .filter_map(|at| uid(QueuePosition::Past(at)))
        .collect();
    let upcoming = (0..queue.upcoming().len())
        .map(QueuePosition::Upcoming)
        .filter_map(|at| Some((uid(at)?, queue.kind(at)?)))
        .filter(|(_, kind)| *kind != QueueKind::Suggested)
        .collect();
    (
        past,
        uid(QueuePosition::Current),
        upcoming,
        queue.shuffle_mode(),
    )
}

/// Shows `state` as playing or paused from where it is now.
pub fn hold_playing(state: &mut Arc<Snapshot>, playing: bool) {
    let position = state.live_position();
    let state = Arc::make_mut(state);
    state.position = position;
    state.stamp = Some(SystemTime::now());
    state.playing = playing;
}

/// The id of the track `state` plays.
pub fn current_id(state: &Snapshot) -> Option<&str> {
    state.track.as_ref().map(|track| track.id.as_str())
}

/// `state` playing from `at`, measured now.
pub fn seeked(state: &Snapshot, at: Duration) -> Snapshot {
    Snapshot {
        position: at,
        stamp: Some(SystemTime::now()),
        ..state.clone()
    }
}

/// `state` moved on to the first track of its upcoming queue, or `None` when that is empty.
pub fn skipped_forward(state: &Snapshot) -> Option<Snapshot> {
    let mut next = state.clone();
    if next.upcoming.is_empty() {
        return None;
    }
    let track = next.upcoming.remove(0);
    next.previous.extend(next.track.replace(track));
    next.index = None;
    Some(seeked(&next, Duration::ZERO))
}

/// `state` back on the track it played before, or `None` when it names none.
pub fn skipped_back(state: &Snapshot) -> Option<Snapshot> {
    let mut back = state.clone();
    let track = back.previous.pop()?;
    if let Some(current) = back.track.replace(track) {
        back.upcoming.insert(0, current);
    }
    back.index = None;
    Some(seeked(&back, Duration::ZERO))
}

/// `state` once a start of `asked` took over, with the track it played moved into its history.
/// `None` when the start names no track, since the device picks one itself then.
pub fn started(state: &Snapshot, asked: &Snapshot) -> Option<Snapshot> {
    asked.track.as_ref()?;
    let mut previous = state.previous.clone();
    previous.extend(state.track.clone());
    Some(seeked(
        &Snapshot {
            previous,
            volume: state.volume,
            shuffle: asked.shuffle.or(state.shuffle),
            repeat: state.repeat,
            ..asked.clone()
        },
        asked.position,
    ))
}

/// `state` once it jumped to `row` of its queue, ahead when `forward` and back otherwise, with
/// the rows it passed moved over to the other side. `None` when the row is no longer there.
pub fn jumped(state: &Snapshot, row: &QueuedTrack, forward: bool) -> Option<Snapshot> {
    let same = |listed: &QueuedTrack| match row.uid.is_empty() {
        true => listed.id == row.id,
        false => listed.uid == row.uid,
    };
    let mut jump = state.clone();
    match forward {
        true => {
            let at = jump.upcoming.iter().position(same)?;
            let mut passed: Vec<_> = jump.upcoming.drain(..=at).collect();
            let track = passed.pop()?;
            jump.previous.extend(jump.track.replace(track));
            jump.previous.extend(passed);
        }
        false => {
            let at = jump.previous.iter().rposition(same)?;
            let mut later: Vec<_> = jump.previous.drain(at..).collect();
            let track = later.remove(0);
            later.extend(jump.track.replace(track));
            jump.upcoming.splice(0..0, later);
        }
    }
    jump.index = None;
    jump.playing = true;
    Some(seeked(&jump, Duration::ZERO))
}
