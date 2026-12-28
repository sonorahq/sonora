//! The play order around the current song: what was played, what plays now and what comes next.
//!
//! [`Order`] is the whole model. It knows where a hand-queued song goes, how shuffle mixes and
//! restores a collection, what a selection does to the songs it skips, and what is saved for the
//! next launch. It also follows a station, asks for similar songs and says how the queue goes on
//! once it runs out. It holds no UI state, so the desktop app wraps it in an entity and a phone can
//! drive it from another player.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use music::connect::{QueuedTrack, Repeat, Shuffle};
use music::{ArtistRef, ItemId, ReleaseDate, Track, TrackId, TrackMeta, picture, stations};
use serde::{Deserialize, Serialize};

use crate::origin::Provenance;
use crate::smart::Supply;
use crate::station::Station;

mod onward;
mod refill;
mod sections;
pub use onward::{Onward, opener};
pub use refill::{Fetched, Landing, Request, Want};
pub use sections::{QueuePosition, QueueSections, QueueSlot};

const PAST_LIMIT: usize = 500;
const KEPT_PAST: usize = 20;
const KEPT_UPCOMING: usize = 200;
/// How many of the collection's songs play between two of smart shuffle's recommendations.
const SMART_SPACING: usize = 3;
/// How far ahead smart shuffle's recommendations reach before no more are wanted, in songs.
const SMART_REACH: usize = 4 * SMART_SPACING;

/// A queue as it is saved for the next launch. `O` is how the app names the collection a track
/// was queued from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    default,
    bound(serialize = "O: Serialize", deserialize = "O: Deserialize<'de>")
)]
pub struct Resume<O> {
    pub provider: String,
    pub position: f32,
    /// The one origin older versions saved for the whole queue, read only to restore such a queue.
    #[serde(skip_serializing)]
    pub origin: Option<O>,
    /// The collections the saved tracks were queued from. Each stub points into this list.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<O>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<Stub>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub past: Vec<Stub>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub upcoming: Vec<Stub>,
    /// The collection the queue was following as a provider's station, so the next launch
    /// follows it again. A station only queued behind something else is not one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station: Option<O>,
    /// Legacy boundary, read only to migrate queues saved before per-song provenance.
    #[serde(skip_serializing)]
    pub manual: usize,
}

/// A track as a saved queue keeps it: what the queue and the player bar show of it, which is
/// enough to list it and to ask the provider for it again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stub {
    pub id: TrackId,
    pub name: String,
    pub artists: Arc<str>,
    #[serde(skip_serializing_if = "<[ArtistRef]>::is_empty")]
    pub credited: Arc<[ArtistRef]>,
    pub album: Arc<str>,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub album_artist: Arc<str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_id: Option<ItemId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<Arc<str>>,
    pub seconds: f32,
    pub explicit: bool,
    /// Which of the resume's `origins` the track was queued from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<usize>,
    /// Provenance survives saving and replaying history.
    #[serde(skip_serializing_if = "QueueKind::is_context")]
    pub kind: QueueKind,
    /// Whether the provider mixed the song in as a recommendation, as smart shuffle does.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recommended: bool,
    /// When the track came out, which Apple Music's AI marks need to tell an older band from a
    /// newer AI project filed under the same name.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "music::calendar::lenient"
    )]
    pub released: Option<ReleaseDate>,
    /// Whether the service marked the track as made by AI when it listed it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ai: bool,
    /// The recording's ISRC, which scrobblers use to match the track after a restart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub isrc: Option<String>,
    /// Whether this upcoming song is one that already played and shuffle lined up again, so a
    /// restart counts it once in the collection.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub replay: bool,
    /// Whether another listener picked the station or the cover, which holds both to public
    /// addresses after a restart too.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
}

impl<O> Default for Resume<O> {
    fn default() -> Self {
        Self {
            provider: String::new(),
            position: 0.,
            origin: None,
            origins: Vec::new(),
            current: None,
            past: Vec::new(),
            upcoming: Vec::new(),
            station: None,
            manual: 0,
        }
    }
}

/// One occurrence with identity, collection and provenance independent of position.
/// Source and active orders share its immutable song metadata.
#[derive(Clone, Debug, PartialEq)]
struct Entry<O> {
    uid: String,
    track: Arc<Track>,
    origin: Option<O>,
    kind: QueueKind,
    /// Whether the provider mixed the song in as a recommendation, as smart shuffle does.
    recommended: bool,
}

/// Where fetched tracks go in the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueuePlacement {
    /// Right after the current track.
    Next,
    /// After the tracks queued by hand, ahead of the rest of the source.
    End,
    /// After everything, once the source has run out.
    Last,
    /// After this many upcoming tracks; a gap past the end appends.
    Gap(usize),
}

impl QueuePlacement {
    /// The toast key for a placement worth announcing.
    pub fn toast(self, source: &str) -> Option<String> {
        match self {
            Self::Next => Some(format!("toast-next-{source}")),
            Self::End => Some(format!("toast-queued-{source}")),
            Self::Last => Some(format!("toast-last-{source}")),
            Self::Gap(_) => None,
        }
    }
}

/// How much of this app's queue a queue window from another device stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// An edit to the queue this app reported, which showed the last `past` and the first
    /// `upcoming` provider songs. Whatever the report did not show was never seen, so it stays.
    Reported { past: usize, upcoming: usize },
    /// Another device's own queue taking over, which carries only the start of what it plays.
    /// What the collection loaded for it holds beyond that window stays after it.
    Handed,
}

/// Why a song is in play order, independent of where it currently sits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueKind {
    #[default]
    Context,
    Queued,
    Suggested,
}

impl QueueKind {
    fn is_context(&self) -> bool {
        *self == Self::Context
    }

    pub fn heading(self) -> &'static str {
        match self {
            Self::Context => "queue-up-next",
            Self::Queued => "queue-next-in-queue",
            Self::Suggested => "queue-similar",
        }
    }

    /// Why another device lists `row` in its play order: queued by hand, picked by the provider
    /// to follow the collection, or part of the collection itself.
    pub fn of(row: &QueuedTrack) -> Self {
        match (row.queued, row.suggested) {
            (true, _) => Self::Queued,
            (false, true) => Self::Suggested,
            (false, false) => Self::Context,
        }
    }
}

impl<O> Entry<O> {
    fn new(track: Track, origin: Option<O>, kind: QueueKind) -> Self {
        Self::with_uid(queue_uid(), track, origin, kind)
    }

    fn with_uid(uid: String, track: Track, origin: Option<O>, kind: QueueKind) -> Self {
        Self {
            uid,
            track: Arc::new(track),
            origin,
            kind,
            recommended: false,
        }
    }

    fn id(&self) -> Option<&TrackId> {
        self.track.id.as_ref()
    }

    /// Whether it is a file on this disk or a station of this network, which means nothing to
    /// anyone else.
    fn is_private(&self) -> bool {
        self.id().is_some_and(TrackId::is_private)
    }
}

/// One song taken out of the queue, and where it sat.
struct Removed<O> {
    entry: Entry<O>,
    index: usize,
    batch: u64,
    /// Whether the track came out of the queue history rather than what is still to come.
    played: bool,
}

/// What was taken out of the queue: songs, and the station a clear let go of. Handing it back to
/// [`Order::put_back`] undoes that.
pub struct Taken<O> {
    songs: Vec<Removed<O>>,
    station: Option<Station<O>>,
}

impl<O> Taken<O> {
    /// Whether there is nothing to put back.
    pub fn is_empty(&self) -> bool {
        self.songs.is_empty() && self.station.is_none()
    }

    /// How many songs it holds.
    pub fn len(&self) -> usize {
        self.songs.len()
    }

    /// The name of the song taken last.
    pub fn name(&self) -> Option<&str> {
        self.songs.last().map(|song| song.entry.track.name.as_str())
    }

    /// Adds what was taken after this, so both go back together.
    pub fn join(&mut self, later: Self) {
        self.songs.extend(later.songs);
        self.station = later.station.or_else(|| self.station.take());
    }
}

fn stub(track: &Track) -> Option<Stub> {
    let station = track.id.as_ref().and_then(TrackId::station);
    let cover = track.cover.as_deref();
    Some(Stub {
        shared: station.is_some_and(stations::is_shared)
            || cover.is_some_and(picture::is_distrusted),
        id: track.id.clone()?,
        name: track.name.clone(),
        artists: track.artists.clone(),
        credited: track.artist_refs.clone(),
        album: track.album.clone(),
        album_artist: track.album_artist.clone(),
        album_id: track.album_id.clone(),
        cover: track.cover.clone(),
        seconds: track.duration.as_secs_f32(),
        explicit: track.explicit,
        from: None,
        kind: QueueKind::Context,
        recommended: false,
        released: track.release_date,
        ai: track.meta.ai,
        isrc: track.meta.isrc.clone(),
        replay: false,
    })
}

fn hydrate(stub: Stub) -> Track {
    if stub.shared {
        stub.id
            .station()
            .into_iter()
            .for_each(stations::note_shared);
        stub.cover
            .as_deref()
            .into_iter()
            .for_each(picture::distrust);
    }
    Track {
        id: Some(stub.id),
        name: stub.name,
        playable: true,
        artists: stub.artists,
        artist_refs: stub.credited,
        album: stub.album,
        album_artist: stub.album_artist,
        album_id: stub.album_id,
        cover: stub.cover,
        duration: Duration::try_from_secs_f32(stub.seconds.max(0.))
            .map(music::length)
            .unwrap_or_default(),
        release_date: stub.released,
        explicit: stub.explicit,
        meta: TrackMeta {
            ai: stub.ai,
            isrc: stub.isrc,
            ..TrackMeta::default()
        }
        .into(),
        ..Default::default()
    }
    .fitted()
}

/// Snapshots provenance and collection metadata for the next launch, omitting suggestions.
fn record<'a, O: Clone + PartialEq + 'a>(
    provider: &str,
    past: &[Entry<O>],
    current: Option<&Entry<O>>,
    upcoming: impl Iterator<Item = &'a Entry<O>>,
) -> Resume<O> {
    let mut origins: Vec<O> = Vec::new();
    let mut save = |entry: &Entry<O>| {
        let mut stub = stub(&entry.track)?;
        stub.kind = entry.kind;
        stub.recommended = entry.recommended;
        stub.from = entry.origin.as_ref().map(|origin| {
            match origins.iter().position(|known| known == origin) {
                Some(index) => index,
                None => {
                    origins.push(origin.clone());
                    origins.len() - 1
                }
            }
        });
        Some(stub)
    };
    let past = &past[past.len().saturating_sub(KEPT_PAST)..];
    let heard: HashSet<&str> = past
        .iter()
        .chain(current)
        .map(|entry| entry.uid.as_str())
        .collect();
    let upcoming = upcoming
        .filter(|entry| entry.kind != QueueKind::Suggested)
        .take(KEPT_UPCOMING)
        .filter_map(|entry| {
            let mut stub = save(entry)?;
            stub.replay = heard.contains(entry.uid.as_str());
            Some(stub)
        })
        .collect();
    let past = past.iter().filter_map(&mut save).collect();
    let current = current.and_then(&mut save);
    Resume {
        provider: provider.to_owned(),
        position: 0.,
        origin: None,
        origins,
        current,
        past,
        upcoming,
        station: None,
        manual: 0,
    }
}

/// Whether `track` plays without the account: a file on this disk or a radio station.
fn local(track: &Track) -> bool {
    track.id.as_ref().is_some_and(TrackId::plays_locally)
}

fn sift<T>(
    past: &mut Vec<T>,
    current: &mut Option<T>,
    upcoming: &mut VecDeque<T>,
    source: &mut Vec<T>,
    keep: impl Fn(&T) -> bool,
) -> bool {
    let tally = |past: &Vec<T>, current: &Option<T>, upcoming: &VecDeque<T>, source: &Vec<T>| {
        past.len() + usize::from(current.is_some()) + upcoming.len() + source.len()
    };

    let before = tally(past, current, upcoming, source);
    past.retain(&keep);
    if current.as_ref().is_some_and(|item| !keep(item)) {
        *current = None;
    }
    upcoming.retain(&keep);
    source.retain(&keep);
    before != tally(past, current, upcoming, source)
}

fn scramble<O: Clone>(
    upcoming: &mut VecDeque<Entry<O>>,
    source: &[Entry<O>],
    current: Option<&Entry<O>>,
) {
    let mut entries = unknown(upcoming, source);
    entries.extend(
        source
            .iter()
            .filter(|entry| current.is_none_or(|playing| entry.uid != playing.uid))
            .cloned(),
    );

    fastrand::shuffle(&mut entries);
    // Keep ties random and bound the search even for large libraries.
    for i in 0..entries.len() {
        let previous = if i == 0 { current } else { entries.get(i - 1) };
        let Some(previous) = previous else { continue };
        let end = (i + 64).min(entries.len());
        if let Some(best) = (i..end).min_by_key(|&j| distance(&previous.track, &entries[j].track)) {
            entries.swap(i, best);
        }
    }
    *upcoming = entries.into();
}

fn distance(a: &Track, b: &Track) -> u8 {
    let artist = !a.artists.trim().is_empty() && a.artists.eq_ignore_ascii_case(&b.artists);
    let genre = a.genres.iter().any(|g| {
        !g.trim().is_empty() && b.genres.iter().any(|other| g.eq_ignore_ascii_case(other))
    });
    match (genre, artist) {
        (true, true) => 0,
        (true, false) => 1,
        (false, true) => 2,
        _ => 3,
    }
}

fn restore<O: Clone>(
    upcoming: &mut VecDeque<Entry<O>>,
    source: &[Entry<O>],
    current: Option<&Entry<O>>,
) {
    let extra = unknown(upcoming, source);
    let at = current.and_then(|playing| source.iter().position(|entry| entry.uid == playing.uid));
    let tail = match at {
        Some(at) => &source[at + 1..],
        None => source,
    };

    *upcoming = tail.iter().cloned().chain(extra).collect();
}

fn move_item<T>(items: &mut VecDeque<T>, from: usize, to: usize) -> bool {
    if from >= items.len() || to >= items.len() || from == to {
        return false;
    }
    let Some(item) = items.remove(from) else {
        return false;
    };
    items.insert(to, item);
    true
}

fn select_past<T>(
    past: &mut Vec<T>,
    current: &mut Option<T>,
    upcoming: &mut VecDeque<T>,
    index: usize,
) -> bool {
    if index >= past.len() {
        return false;
    }

    let mut replay = VecDeque::from(past.split_off(index));
    let selected = replay.pop_front().expect("past index was checked");
    if let Some(playing) = current.replace(selected) {
        replay.push_back(playing);
    }
    replay.append(upcoming);
    *upcoming = replay;
    true
}

fn select_upcoming<T>(
    past: &mut Vec<T>,
    current: &mut Option<T>,
    upcoming: &mut VecDeque<T>,
    index: usize,
    preserve: impl Fn(&T) -> bool,
) -> bool {
    let Some(selected) = upcoming.remove(index) else {
        return false;
    };

    past.extend(current.replace(selected));
    let mut kept = VecDeque::new();
    for entry in upcoming.drain(..index) {
        match preserve(&entry) {
            true => kept.push_back(entry),
            false => past.push(entry),
        }
    }
    kept.append(upcoming);
    *upcoming = kept;
    true
}

fn trim<T>(past: &mut Vec<T>, limit: usize) {
    past.drain(..past.len().saturating_sub(limit));
}

fn in_order<'a, T: PartialEq + 'a>(sequence: impl Iterator<Item = &'a T>, source: &[T]) -> bool {
    sequence.eq(source.iter())
}

/// The index a song at `from` ends up at when it is dropped into `gap` of a list of `len`, the gap
/// `n` being the one in front of the song at `n`. Taking the song out first moves every gap
/// behind it down by one.
pub fn gap_target(from: usize, gap: usize, len: usize) -> usize {
    let gap = gap.min(len);
    if gap > from { gap - 1 } else { gap }
}

/// Pairs each track with the collection it was queued from.
fn tagged<O: Clone>(
    tracks: impl IntoIterator<Item = Track>,
    origin: Option<O>,
    kind: QueueKind,
) -> impl Iterator<Item = Entry<O>> {
    tracks
        .into_iter()
        .map(move |track| Entry::new(track, origin.clone(), kind))
}

/// The collection order a play order keeps for reset and unshuffle.
fn source_of<O>(entries: impl IntoIterator<Item = Entry<O>>) -> Vec<Entry<O>> {
    entries
        .into_iter()
        .filter(|entry| entry.kind == QueueKind::Context && !entry.recommended)
        .collect()
}

/// The entries `upcoming` holds that are not occurrences from `source`, such as a song added by
/// hand that the collection also has.
fn unknown<O>(upcoming: &mut VecDeque<Entry<O>>, source: &[Entry<O>]) -> Vec<Entry<O>> {
    let known: HashSet<&str> = source.iter().map(|entry| entry.uid.as_str()).collect();
    upcoming
        .drain(..)
        .filter(|entry| !known.contains(entry.uid.as_str()))
        .collect()
}

/// One play order around the current song. Entries retain their provenance when moved;
/// `source` keeps only the original collection order for reset and unshuffle. Every edit that
/// changes the order moves [`Order::revision`] on, which is how an owner learns to redraw and
/// save.
pub struct Order<O> {
    past: Vec<Entry<O>>,
    current: Option<Entry<O>>,
    upcoming: VecDeque<Entry<O>>,
    source: Vec<Entry<O>>,
    /// Derived runs are rebuilt on edits, so playback-clock redraws never scan the playlist.
    pub sections: QueueSections,
    shuffle: Shuffle,
    revision: u64,
    /// Counts the times the order was laid out afresh from a collection.
    round: u64,
    /// Counts the times the suggestions were replaced or dropped.
    suggested: u64,
    /// The station the queue is kept going from, while the provider has more of it.
    station: Option<Station<O>>,
    repeat: Repeat,
    autoplay: bool,
    /// The song the similar songs were last asked for by, so one song asks once.
    seeded: Option<TrackId>,
    asked: Option<refill::Asked>,
    /// How far smart shuffle's recommendations have been drawn, and for which round.
    supply: Option<(u64, Supply)>,
    /// The revision at which a draw failed, so only a change of the queue tries again.
    dry: Option<u64>,
    /// Whether the queue ran out and goes on as soon as more songs arrive.
    waiting: bool,
}

impl<O: Provenance> Order<O> {
    /// An empty order that shuffles what it is given the way `shuffle` says.
    pub fn new(shuffle: impl Into<Shuffle>) -> Self {
        Self {
            past: Vec::new(),
            current: None,
            upcoming: VecDeque::new(),
            source: Vec::new(),
            sections: QueueSections::new(0, false, []),
            shuffle: shuffle.into(),
            revision: 0,
            round: 0,
            suggested: 0,
            station: None,
            repeat: Repeat::Off,
            autoplay: false,
            seeded: None,
            asked: None,
            supply: None,
            dry: None,
            waiting: false,
        }
    }

    /// Drops the whole queue and keeps how it shuffles, repeats and goes on.
    pub fn clear(&mut self) {
        self.past.clear();
        self.current = None;
        self.upcoming.clear();
        self.source.clear();
        self.suggested += 1;
        self.forget_supply();
        self.waiting = false;
        self.changed();
    }

    /// Whether what is ahead is shuffled, smartly or not.
    pub fn shuffle(&self) -> bool {
        self.shuffle.shuffles()
    }

    pub fn shuffle_mode(&self) -> Shuffle {
        self.shuffle
    }

    /// Turns shuffle on or off. An order that already shuffles keeps the way it does.
    pub fn set_shuffle(&mut self, on: bool) {
        if self.shuffle() != on {
            self.set_shuffle_mode(on.into());
        }
    }

    /// Switches how the order shuffles and reorders what is ahead when it starts or stops
    /// shuffling. Plain and smart shuffle share one order, so moving between them only drops the
    /// recommendations. A finished queue keeps its history as it is, since starting it over
    /// applies the new order.
    pub fn set_shuffle_mode(&mut self, mode: Shuffle) {
        if self.shuffle == mode {
            return;
        }
        let reorders = self.shuffle() != mode.shuffles();
        self.shuffle = mode;
        if mode != Shuffle::Smart {
            self.forget_recommendations();
            self.upcoming
                .retain(|entry| !entry.recommended || entry.kind == QueueKind::Queued);
        }
        if reorders && (self.current.is_some() || self.past.is_empty()) {
            self.reorder();
        }
        self.changed();
    }

    /// Rebuilds collection order while keeping additions and recommendations out of the source.
    /// Shuffling mixes the hand-queued songs in with the collection, so turning shuffle off and
    /// on again reshuffles the whole queue. Unshuffling queues every song the collection lacks
    /// by hand again, ahead of the collection.
    fn reorder(&mut self) {
        let shuffle = self.shuffle();
        let known: HashSet<&str> = self.source.iter().map(|entry| entry.uid.as_str()).collect();
        let mut suggested = VecDeque::new();
        let mut manual = VecDeque::new();
        self.upcoming.retain(|entry| match entry.kind {
            QueueKind::Context if shuffle || known.contains(entry.uid.as_str()) => true,
            QueueKind::Queued if shuffle => true,
            QueueKind::Context | QueueKind::Queued => {
                manual.push_back(Entry {
                    kind: QueueKind::Queued,
                    ..entry.clone()
                });
                false
            }
            QueueKind::Suggested => {
                suggested.push_back(entry.clone());
                false
            }
        });
        match shuffle {
            true => {
                scramble(&mut self.upcoming, &self.source, self.current.as_ref());
                for entry in &mut self.upcoming {
                    entry.kind = QueueKind::Context;
                }
            }
            false => restore(&mut self.upcoming, &self.source, self.current.as_ref()),
        }
        manual.append(&mut self.upcoming);
        self.upcoming = manual;
        self.upcoming.append(&mut suggested);
    }

    fn changed(&mut self) {
        trim(&mut self.past, PAST_LIMIT);
        self.sections = QueueSections::new(
            self.past.len(),
            self.current.is_some(),
            self.upcoming.iter().map(|entry| entry.kind),
        );
        self.revision = self.revision.wrapping_add(1);
    }

    fn blank(&self) -> bool {
        self.past.is_empty() && self.current.is_none() && self.upcoming.is_empty()
    }

    /// What to save of this order for the next launch of `provider`, or nothing when it is empty.
    pub fn record(&self, provider: &str) -> Option<Resume<O>> {
        (!self.blank()).then(|| Resume {
            station: self
                .station
                .as_ref()
                .map(|station| &station.origin)
                .filter(|origin| Station::lasting(*origin).is_some())
                .cloned(),
            ..record(
                provider,
                &self.past,
                self.current.as_ref(),
                self.upcoming.iter(),
            )
        })
    }

    /// Restores a saved queue. A queue saved by an older version has one origin for all of it,
    /// which goes to every track except the ones queued by hand.
    pub fn revive(&mut self, resume: Resume<O>) -> Option<Track> {
        let origins = resume.origins;
        let entry = |stub: Stub| {
            let kind = stub.kind;
            let recommended = stub.recommended;
            let origin = stub.from.and_then(|index| origins.get(index).cloned());
            Entry {
                recommended,
                ..Entry::new(hydrate(stub), origin, kind)
            }
        };
        let replays: Vec<bool> = resume.upcoming.iter().map(|stub| stub.replay).collect();
        self.past = resume.past.into_iter().map(entry).collect();
        self.current = resume.current.map(entry);
        self.upcoming = resume.upcoming.into_iter().map(entry).collect();
        for entry in self.upcoming.iter_mut().take(resume.manual) {
            entry.kind = QueueKind::Queued;
        }
        self.suggested += 1;
        if let Some(origin) = resume.origin {
            self.past
                .iter_mut()
                .chain(self.current.as_mut())
                .chain(self.upcoming.iter_mut())
                .filter(|entry| entry.kind == QueueKind::Context)
                .for_each(|entry| entry.origin = Some(origin.clone()));
        }
        let fresh = self
            .upcoming
            .iter()
            .zip(&replays)
            .filter(|(_, replay)| !**replay)
            .map(|(entry, _)| entry);
        self.source = source_of(
            self.past
                .iter()
                .chain(self.current.as_ref())
                .chain(fresh)
                .cloned(),
        );
        // The saved station is taken as it is: its tracks may all be in the past by now, while
        // a hand-queued song plays, and it still goes on after that.
        self.forget_supply();
        self.station = resume.station.as_ref().and_then(Station::lasting);
        self.moved();
        self.changed();
        self.current().cloned()
    }

    /// Drops the recommendations, saying whether there were any.
    fn drop_suggested(&mut self) -> bool {
        let before = self.upcoming.len();
        self.upcoming
            .retain(|entry| entry.kind != QueueKind::Suggested);
        before != self.upcoming.len()
    }

    /// Drops everything but the listener's own files and radio stations, as when the account
    /// signs out.
    pub fn purge(&mut self) {
        self.forget_supply();
        let suggested = self.drop_suggested();
        self.suggested += 1;
        let sifted = sift(
            &mut self.past,
            &mut self.current,
            &mut self.upcoming,
            &mut self.source,
            |entry| local(&entry.track),
        );
        self.waiting &= self.current.is_some();
        if suggested || sifted {
            self.changed();
        }
    }

    /// Updates tracks in place without changing their order, kind or origin, and reports whether any
    /// entry changed. Entries that shared a track continue to share its replacement.
    pub fn refresh<'a>(&mut self, fresh: impl Fn(&TrackId) -> Option<&'a Track>) -> bool {
        let mut copies: HashMap<*const Track, Arc<Track>> = HashMap::new();
        let mut changed = false;
        for entry in self
            .past
            .iter_mut()
            .chain(self.current.iter_mut())
            .chain(self.upcoming.iter_mut())
            .chain(self.source.iter_mut())
        {
            let Some(track) = entry.track.id.as_ref().and_then(&fresh) else {
                continue;
            };
            if entry.track.as_ref() != track {
                let copy = copies
                    .entry(std::ptr::from_ref(track))
                    .or_insert_with(|| Arc::new(track.clone()));
                entry.track = Arc::clone(copy);
                changed = true;
            }
        }
        if changed {
            self.changed();
        }
        changed
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn past(&self) -> impl ExactSizeIterator<Item = &Track> {
        self.past.iter().map(|entry| entry.track.as_ref())
    }

    /// The occurrence identities of the played songs, in the same order as `past`.
    pub fn past_uids(&self) -> impl ExactSizeIterator<Item = &str> {
        self.past.iter().map(|entry| entry.uid.as_str())
    }

    pub fn current(&self) -> Option<&Track> {
        self.current.as_ref().map(|entry| entry.track.as_ref())
    }

    /// The collection the current track was queued from. `None` while nothing plays or when the
    /// user added the current track on its own.
    pub fn origin(&self) -> Option<&O> {
        self.current.as_ref()?.origin.as_ref()
    }

    /// The occurrence identity of the song playing, independent of its queue position.
    pub fn current_uid(&self) -> Option<&str> {
        self.current.as_ref().map(|entry| entry.uid.as_str())
    }

    pub fn connect_current(&self) -> Option<QueuedTrack> {
        connect_entry(self.current.as_ref()?)
    }

    /// Recent provider tracks with identities that survive a move from current to past.
    pub fn connect_previous(&self) -> impl DoubleEndedIterator<Item = QueuedTrack> + '_ {
        self.past.iter().filter_map(connect_entry)
    }

    /// The upcoming play order reported to other clients, the suggestions with it, so another
    /// device shows what plays on here once the collection runs out. Local files stay out.
    pub fn connect_upcoming(&self) -> impl Iterator<Item = QueuedTrack> + '_ {
        self.upcoming.iter().filter_map(connect_entry)
    }

    /// Every track the queue holds, for reading a remote queue without asking the provider
    /// again for what is already here.
    pub fn tracks(&self) -> impl Iterator<Item = &Track> {
        self.past
            .iter()
            .chain(self.current.as_ref())
            .chain(self.upcoming.iter())
            .map(|entry| entry.track.as_ref())
    }

    /// The underlying collection, retained while a hand-queued track is playing.
    pub fn context_origin(&self) -> Option<&O> {
        self.source.iter().find_map(|entry| entry.origin.as_ref())
    }

    /// The collection's own songs in its order, without what was queued by hand, suggested or
    /// recommended.
    pub fn collection(&self) -> impl Iterator<Item = &Track> {
        self.source.iter().map(|entry| entry.track.as_ref())
    }

    /// Where the current track sits in the collection the queue was started from. `None` when it
    /// is not in that collection, as for a track queued by hand.
    pub fn place(&self) -> Option<usize> {
        let current = self.current.as_ref()?;
        self.source
            .iter()
            .position(|entry| entry.uid == current.uid)
    }

    /// The full upcoming play order, including recommendations.
    pub fn upcoming(&self) -> impl ExactSizeIterator<Item = &Track> {
        self.upcoming.iter().map(|entry| entry.track.as_ref())
    }

    /// The occurrence identities of the upcoming play order, in the same order as `upcoming`.
    pub fn upcoming_uids(&self) -> impl ExactSizeIterator<Item = &str> {
        self.upcoming.iter().map(|entry| entry.uid.as_str())
    }

    /// How many playable songs are left before the recommendations. Songs that cannot play are
    /// skipped on the way, so a queue whose rest is all unavailable has nothing ahead.
    pub fn ahead(&self) -> usize {
        self.upcoming
            .iter()
            .filter(|entry| entry.kind != QueueKind::Suggested && entry.track.playable)
            .count()
    }

    pub fn similar(&self) -> impl Iterator<Item = &Track> {
        self.upcoming
            .iter()
            .filter(|entry| entry.kind == QueueKind::Suggested)
            .map(|entry| entry.track.as_ref())
    }

    pub fn kind(&self, position: QueuePosition) -> Option<QueueKind> {
        self.entry(position).map(|entry| entry.kind)
    }

    /// Whether the provider mixed the song at `position` in as a recommendation.
    pub fn recommended(&self, position: QueuePosition) -> bool {
        self.entry(position).is_some_and(|entry| entry.recommended)
    }

    fn entry(&self, position: QueuePosition) -> Option<&Entry<O>> {
        match position {
            QueuePosition::Past(at) => self.past.get(at),
            QueuePosition::Current => self.current.as_ref(),
            QueuePosition::Upcoming(at) => self.upcoming.get(at),
        }
    }

    /// Resolves an occurrence identity without depending on a previously rendered index.
    pub fn position(&self, uid: &str) -> Option<QueuePosition> {
        if self.current_uid() == Some(uid) {
            return Some(QueuePosition::Current);
        }
        self.past
            .iter()
            .position(|entry| entry.uid == uid)
            .map(QueuePosition::Past)
            .or_else(|| {
                self.upcoming
                    .iter()
                    .position(|entry| entry.uid == uid)
                    .map(QueuePosition::Upcoming)
            })
    }

    pub fn uid(&self, position: QueuePosition) -> Option<&str> {
        self.entry(position).map(|entry| entry.uid.as_str())
    }

    pub fn ids(&self) -> HashSet<TrackId> {
        self.past
            .iter()
            .chain(self.current.as_ref())
            .chain(self.upcoming.iter())
            .filter_map(|entry| entry.track.id.clone())
            .collect()
    }

    /// Drops the coming songs `uids` for good, so neither a shuffle nor a reset brings them back. The
    /// current song and what already played stay.
    pub fn leave_out(&mut self, uids: &[String]) {
        let heard: HashSet<String> = self
            .past
            .iter()
            .chain(self.current.as_ref())
            .map(|entry| entry.uid.clone())
            .collect();
        let before = self.upcoming.len() + self.source.len();
        // shuffle lines up played songs again under their own uid, so upcoming is sifted alone
        self.upcoming.retain(|entry| !uids.contains(&entry.uid));
        self.source
            .retain(|entry| heard.contains(&entry.uid) || !uids.contains(&entry.uid));
        if before != self.upcoming.len() + self.source.len() {
            self.changed();
        }
    }

    pub fn remove_tracks(&mut self, ids: &[TrackId]) -> bool {
        if ids.is_empty() {
            return false;
        }
        let matches = |entry: &Entry<O>| entry.track.id.as_ref().is_some_and(|id| ids.contains(id));
        let current_removed = self.current.as_ref().is_some_and(matches);
        if sift(
            &mut self.past,
            &mut self.current,
            &mut self.upcoming,
            &mut self.source,
            |entry| !matches(entry),
        ) {
            self.changed();
        }
        current_removed
    }

    pub fn is_empty(&self) -> bool {
        self.current.is_none() && self.upcoming.is_empty()
    }

    pub fn has_next(&self) -> bool {
        !self.upcoming.is_empty()
    }

    /// Whether the track `next` would hand back is a radio suggestion rather than one the queue
    /// was started with.
    pub fn next_is_suggested(&self) -> bool {
        self.upcoming
            .front()
            .is_some_and(|entry| entry.kind == QueueKind::Suggested)
    }

    pub fn has_previous(&self) -> bool {
        !self.past.is_empty()
    }

    /// Whether [`Order::clear_upcoming`] has a song to drop or a station to let go of.
    pub fn can_clear(&self) -> bool {
        self.station.is_some() || self.chosen_upcoming().next().is_some()
    }

    /// Drops everything queued and lets go of the station that would fill the queue again. The
    /// similar songs stay, since autoplay has a switch of its own. Answers what it dropped, so the
    /// owner can offer to put it back.
    pub fn clear_upcoming(&mut self) -> Taken<O> {
        let mut songs = Vec::new();
        let mut kept = 0;
        self.upcoming.retain(|entry| {
            if entry.kind == QueueKind::Suggested {
                kept += 1;
                return true;
            }
            songs.push(Removed {
                entry: entry.clone(),
                index: kept,
                batch: self.suggested,
                played: false,
            });
            false
        });
        if !songs.is_empty() {
            self.changed();
        }
        if kept == 0 {
            // the last answer left out what the queue held then
            self.seeded = None;
        }
        self.call_off_draw();
        Taken {
            songs,
            station: self.leave_station(),
        }
    }

    /// Whether the play order differs from the collection's, which is what Reset undoes. A
    /// finished queue answers false, since nothing is playing that Reset could keep.
    pub fn reordered(&self) -> bool {
        if self.current.is_none() {
            return false;
        }
        let current = self.current.as_ref().filter(|_| self.place().is_some());
        let sequence = self.past.iter().chain(current).chain(self.upcoming.iter());

        !self.source.is_empty() && !in_order(sequence, &self.source)
    }

    /// Puts the collection back in its own order and drops what was queued by hand or
    /// suggested. The playing song stays current even when the collection lacks it.
    pub fn reset(&mut self) -> Option<Track> {
        if self.source.is_empty() {
            return None;
        }

        // the similar songs go too, so the playing one asks for them again
        self.seeded = None;
        let source = self.source.clone();
        match self.place() {
            Some(index) => self.fill(source, index),
            None if self.current.is_some() => self.fill_around(source),
            None => self.fill(source, 0),
        }
    }

    /// Plays the track at `index` and queues the collection from `origin`, leaving out preview slots.
    /// Songs of a provider's station play on as that station once they run low. Any other one is
    /// followed with [`Order::follow`].
    pub fn start(&mut self, tracks: Vec<Track>, index: usize, origin: Option<O>) -> Option<Track> {
        let included = |track: &Track| track.playable || track.id.is_some();
        if !included(tracks.get(index)?) {
            return None;
        }
        let index = tracks[..index]
            .iter()
            .filter(|track| included(track))
            .count();
        let tracks = tracks.into_iter().filter(included);
        self.forget_supply();
        self.station = origin.as_ref().and_then(Station::lasting);
        self.fill(tagged(tracks, origin, QueueKind::Context).collect(), index)
    }

    /// Rebuilds play order while retaining only collection entries for reset and unshuffle.
    fn fill(&mut self, entries: Vec<Entry<O>>, index: usize) -> Option<Track> {
        if index >= entries.len() {
            return None;
        }

        self.source = source_of(entries.iter().cloned());
        let mut past = entries;
        self.upcoming = past.split_off(index + 1).into();
        self.suggested += 1;
        self.current = past.pop();
        let listening =
            crate::live::ListenMode::of(self.current.as_ref().map(|entry| entry.track.as_ref()));
        self.round += 1;
        self.call_off_draw();
        if self.shuffle() && listening.reorders() {
            self.reorder();
            past.clear();
        }
        self.past = past;
        self.moved();
        self.changed();
        self.current().cloned()
    }

    /// Rebuilds the collection order around a current song the collection does not hold, such
    /// as one queued by hand. The collection picks up after the last of its songs that played.
    fn fill_around(&mut self, source: Vec<Entry<O>>) -> Option<Track> {
        let played: HashSet<&str> = self.past.iter().map(|entry| entry.uid.as_str()).collect();
        let split = source
            .iter()
            .rposition(|entry| played.contains(entry.uid.as_str()))
            .map_or(0, |index| index + 1);
        let mut past = source;
        self.upcoming = past.split_off(split).into();
        self.suggested += 1;
        self.round += 1;
        self.call_off_draw();
        if self.shuffle() {
            self.reorder();
            past.clear();
        }
        self.past = past;
        self.changed();
        self.current().cloned()
    }

    /// Applies a remote queue window while keeping the current entry and playback position.
    /// `reach` says how much of this queue the window stands for, so what lies beyond it stays.
    /// The suggestions are reported like any other song, so one the window no longer names is
    /// gone like any other too.
    pub fn replace_remote(
        &mut self,
        past: Vec<(Track, QueuedTrack)>,
        current: Option<QueuedTrack>,
        upcoming: Vec<(Track, QueuedTrack)>,
        reach: Reach,
    ) {
        let origin = self.origin().or_else(|| self.context_origin()).cloned();
        let old_past = std::mem::take(&mut self.past);
        let old_upcoming: Vec<_> = self.upcoming.drain(..).collect();
        let (earlier, left_past, mut known, left_upcoming, beyond) = match reach {
            Reach::Reported {
                past: shown_past,
                upcoming: shown_upcoming,
            } => {
                let mut seen_past = old_past;
                let earlier = seen_past
                    .drain(..seen_start(&seen_past, shown_past))
                    .collect();
                let mut seen_upcoming = old_upcoming;
                let beyond = seen_upcoming.split_off(seen_end(&seen_upcoming, shown_upcoming));
                // what the report left out, such as a local file, stays where it was
                let (left_past, seen_past): (Vec<_>, Vec<_>) =
                    seen_past.into_iter().partition(|entry| !reported(entry));
                let (left_upcoming, seen_upcoming): (Vec<_>, Vec<_>) = seen_upcoming
                    .into_iter()
                    .partition(|entry| !reported(entry));
                let known: Vec<_> = seen_past.into_iter().chain(seen_upcoming).collect();
                (earlier, left_past, known, left_upcoming, beyond)
            }
            // the collection loaded for a handover may hold the window's history ahead, as it
            // does when it was shuffled, so both halves are looked for across all of it
            Reach::Handed => {
                let split = old_past.len();
                let pool: Vec<_> = old_past.into_iter().chain(old_upcoming).collect();
                let named = named(&pool, past.iter().chain(&upcoming).map(|(track, _)| track));
                let mut known = Vec::new();
                let mut earlier = Vec::new();
                let mut beyond = Vec::new();
                for (index, (entry, named)) in pool.into_iter().zip(named).enumerate() {
                    match (named, index < split) {
                        (true, _) => known.push(entry),
                        (false, true) => earlier.push(entry),
                        (false, false) => beyond.push(entry),
                    }
                }
                (earlier, Vec::new(), known, Vec::new(), beyond)
            }
        };
        // the occurrence a track of the window stands for here, when the queue has one
        let mut matched = |track: &Track| {
            let index = known.iter().position(|entry| entry.track.id == track.id)?;
            Some(known.remove(index))
        };
        let past_len = past.len();
        let mut entries: Vec<_> = past
            .into_iter()
            .chain(upcoming)
            .map(|(track, listed)| {
                let kind = QueueKind::of(&listed);
                let before = matched(&track);
                let from = match kind {
                    QueueKind::Queued => None,
                    QueueKind::Context => origin.clone(),
                    // a suggestion keeps the radio it came from, which the collection that
                    // plays is not
                    QueueKind::Suggested => before
                        .as_ref()
                        .filter(|before| before.kind == QueueKind::Suggested)
                        .and_then(|before| before.origin.clone())
                        .or_else(|| origin.clone()),
                };
                let uid = before.map_or_else(queue_uid, |before| before.uid);
                Entry {
                    recommended: listed.recommended,
                    ..Entry::with_uid(uid, track, from, kind)
                }
            })
            .collect();
        let window: Vec<_> = entries.split_off(past_len);
        self.past = earlier
            .into_iter()
            .chain(left_past)
            .chain(entries)
            .collect();
        self.upcoming = window
            .into_iter()
            .chain(left_upcoming)
            .chain(beyond)
            .collect();
        if let Some(entry) = self.current.as_mut() {
            entry.kind = current.as_ref().map_or(QueueKind::Context, QueueKind::of);
            entry.recommended = current.is_some_and(|listed| listed.recommended);
        }
        // only the collection's own songs belong in its order, or a shuffle would deal a queued,
        // a suggested or a recommended one in a second time
        let apart: HashSet<_> = self
            .past
            .iter()
            .chain(&self.current)
            .chain(&self.upcoming)
            .filter(|entry| entry.kind != QueueKind::Context || entry.recommended)
            .map(|entry| &entry.uid)
            .collect();
        self.source.retain(|entry| !apart.contains(&entry.uid));
        self.suggested += 1;
        self.changed();
    }

    /// The upcoming tracks the listener or a collection put there, without the suggestions.
    pub fn chosen_upcoming(&self) -> impl Iterator<Item = &Track> {
        self.upcoming
            .iter()
            .filter(|entry| entry.kind != QueueKind::Suggested)
            .map(|entry| entry.track.as_ref())
    }

    /// What a Sonora Session sees of the upcoming tracks, in play order: every one queued by hand
    /// and the next `window` of the collection's, each with whether it was queued by hand. Local
    /// files, stations of this network and suggestions are never shared.
    pub fn shared_upcoming(&self, window: usize) -> impl Iterator<Item = (&Track, bool)> {
        let mut left = window;
        self.upcoming
            .iter()
            .filter(|entry| entry.kind != QueueKind::Suggested && !entry.is_private())
            .filter(move |entry| match entry.kind {
                QueueKind::Queued => true,
                _ if left == 0 => false,
                _ => {
                    left -= 1;
                    true
                }
            })
            .map(|entry| (entry.track.as_ref(), entry.kind == QueueKind::Queued))
    }

    /// Makes `tracks` what plays after the current track, as a Sonora Session shares it, each
    /// with whether it was queued by hand. The session only sees the start of the collection, so
    /// the songs here past the last one it names play on after them. Local files, stations of
    /// this network and suggestions are never shared, so the ones here stay last.
    pub fn share_upcoming(&mut self, tracks: Vec<(Track, bool)>) {
        let origin = self.origin().cloned();
        let last = tracks
            .iter()
            .rev()
            .find(|(_, queued)| !queued)
            .and_then(|(track, _)| track.id.clone());
        let mut beyond = last.is_none();
        let mut tail = Vec::new();
        let mut kept = Vec::new();
        let known: HashSet<&str> = self.source.iter().map(|entry| entry.uid.as_str()).collect();
        // the collection's songs and smart shuffle's picks the session names keep their
        // occurrence ids and markers, so the source still knows the one and not the other
        let mut reused: HashMap<TrackId, VecDeque<(String, bool)>> = HashMap::new();
        for entry in self.upcoming.drain(..) {
            if entry.kind == QueueKind::Suggested || entry.is_private() {
                kept.push(entry);
                continue;
            }
            let named = last.is_some() && entry.id() == last.as_ref();
            if beyond && entry.kind == QueueKind::Context {
                tail.push(entry);
            } else if (entry.recommended || known.contains(entry.uid.as_str()))
                && let Some(id) = entry.id().cloned()
            {
                reused
                    .entry(id)
                    .or_default()
                    .push_back((entry.uid, entry.recommended));
            }
            beyond |= named;
        }
        let shared = tracks.into_iter().map(|(track, queued)| {
            let matched = match queued {
                true => None,
                false => track
                    .id
                    .as_ref()
                    .and_then(|id| reused.get_mut(id)?.pop_front()),
            };
            let kind = match queued {
                true => QueueKind::Queued,
                false => QueueKind::Context,
            };
            let (uid, recommended) = matched.unwrap_or_else(|| (queue_uid(), false));
            let mut entry = Entry::with_uid(uid, track, origin.clone(), kind);
            entry.recommended = recommended;
            entry
        });
        self.upcoming = shared.chain(tail).chain(kept).collect();
        self.suggested += 1;
        self.changed();
    }

    /// Where the first upcoming occurrence of the track `id` sits, for a Sonora Session moving on
    /// to a track this queue already has.
    pub fn upcoming_index(&self, id: &TrackId) -> Option<usize> {
        self.upcoming
            .iter()
            .position(|entry| entry.id() == Some(id))
    }

    /// Inserts hand-queued tracks at `placement`, keeping their order and provenance.
    pub fn insert(
        &mut self,
        tracks: impl IntoIterator<Item = Track>,
        origin: Option<O>,
        placement: QueuePlacement,
    ) {
        let (at, kind) = match placement {
            QueuePlacement::Next => (0, QueueKind::Queued),
            QueuePlacement::End => (self.manual_end(), QueueKind::Queued),
            // what plays once the collection has run out is not part of the hand-queued run
            QueuePlacement::Last => (self.context_end(), QueueKind::Context),
            QueuePlacement::Gap(gap) => {
                // a song dropped among the suggestions lands at the end of the queue instead
                let at = gap.min(self.context_end());
                let kind = match joins_manual(self.upcoming.iter(), at) {
                    true => QueueKind::Queued,
                    false => QueueKind::Context,
                };
                (at, kind)
            }
        };
        self.insert_entries(at, tagged(tracks, origin, kind));
        self.changed();
    }

    /// The gap right after the hand-queued run, where Add to queue puts a song. Hand-queued
    /// songs only ever sit in that run, which songs replayed from the history may precede.
    pub fn manual_end(&self) -> usize {
        self.upcoming
            .iter()
            .rposition(|entry| entry.kind == QueueKind::Queued)
            .map_or(0, |at| at + 1)
    }

    /// Counts the times the order was laid out afresh from a collection, by a start, a reset or
    /// a new loop. None of them keeps a recommendation, so each needs new ones.
    fn round(&self) -> u64 {
        self.round
    }

    /// Whether smart shuffle needs more recommendations: the ones ahead reach fewer than
    /// [`SMART_REACH`] songs, and enough of the collection follows them to take another.
    fn wants_recommendations(&self) -> bool {
        self.shuffle == Shuffle::Smart
            && self.mixed_end() < SMART_REACH
            && self.unmixed() >= SMART_SPACING
    }

    /// Mixes `tracks` into what is ahead as smart shuffle's recommendations, one after every
    /// [`SMART_SPACING`] of the collection's songs, carrying on after the ones mixed in before.
    /// Only smart shuffle takes them, and what does not fit before the suggestions is dropped.
    fn recommend(&mut self, tracks: Vec<Track>, origin: O) {
        if self.shuffle != Shuffle::Smart {
            return;
        }
        let mut tracks = tracks.into_iter().peekable();
        let mut at = self.mixed_end();
        let mut end = self.context_end();
        let mut counted = 0;
        let mut mixed = false;
        let known: HashSet<&str> = self.source.iter().map(|entry| entry.uid.as_str()).collect();
        while at < end && tracks.peek().is_some() {
            let song = spaces(&known, &self.upcoming[at]);
            at += 1;
            if !song {
                continue;
            }
            counted += 1;
            if counted < SMART_SPACING {
                continue;
            }
            counted = 0;
            let Some(track) = tracks.next() else {
                break;
            };
            let mut entry = Entry::new(track, Some(origin.clone()), QueueKind::Context);
            entry.recommended = true;
            self.upcoming.insert(at, entry);
            at += 1;
            end += 1;
            mixed = true;
        }
        if mixed {
            self.changed();
        }
    }

    /// How many of the collection's songs are ahead after the last recommendation smart shuffle
    /// mixed in, which is how far its recommendations still have to reach. Songs added by hand
    /// are not the collection's and unavailable ones are skipped, so neither counts.
    fn unmixed(&self) -> usize {
        let known: HashSet<&str> = self.source.iter().map(|entry| entry.uid.as_str()).collect();
        self.upcoming
            .range(self.mixed_end()..self.context_end())
            .filter(|entry| spaces(&known, entry))
            .count()
    }

    /// The gap right after the last recommendation ahead, or the start when there is none, which
    /// says how far ahead smart shuffle's recommendations reach.
    fn mixed_end(&self) -> usize {
        self.upcoming
            .iter()
            .rposition(|entry| entry.recommended)
            .map_or(0, |at| at + 1)
    }

    /// Inserts `entries` at `at`, keeping their order.
    fn insert_entries(&mut self, at: usize, entries: impl IntoIterator<Item = Entry<O>>) {
        for (offset, entry) in entries.into_iter().enumerate() {
            self.upcoming.insert(at + offset, entry);
        }
    }

    /// The gap before trailing recommendations, even after earlier recommendations were replayed.
    fn context_end(&self) -> usize {
        self.upcoming
            .iter()
            .rposition(|entry| entry.kind != QueueKind::Suggested)
            .map_or(0, |at| at + 1)
    }

    /// Moves a song to `gap`. Landing inside or right after the hand-queued run joins it and
    /// leaving that run leaves it, and a suggestion dragged ahead of the queue's end becomes part
    /// of the queue, so the next radio refill keeps it.
    pub fn move_upcoming_to_gap(&mut self, from: usize, gap: usize) {
        // only a suggestion moves among the suggestions, anything else stops at the queue's end
        let gap = match self.upcoming.get(from).map(|entry| entry.kind) {
            Some(QueueKind::Suggested) | None => gap,
            Some(_) => gap.min(self.context_end()),
        };
        let to = gap_target(from, gap, self.upcoming.len());
        if !move_item(&mut self.upcoming, from, to) {
            return;
        }
        let others = self
            .upcoming
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != to)
            .map(|(_, entry)| entry);
        let joins = joins_manual(others, to);
        let in_body = self
            .upcoming
            .iter()
            .skip(to + 1)
            .any(|entry| entry.kind != QueueKind::Suggested);
        if let Some(entry) = self.upcoming.get_mut(to) {
            entry.kind = match (joins, entry.kind) {
                (true, _) => QueueKind::Queued,
                (false, QueueKind::Queued) => QueueKind::Context,
                (false, QueueKind::Suggested) if in_body => QueueKind::Context,
                (false, kind) => kind,
            };
            // a hand-queued song is no longer the collection's, or a reshuffle would bring it
            // back from the collection a second time
            if entry.kind == QueueKind::Queued {
                let uid = entry.uid.clone();
                self.source.retain(|kept| kept.uid != uid);
            }
        }
        self.changed();
    }

    /// Moves the songs at `rows` together to `gap`, keeping their order, under the same rules
    /// as one move: a run landing in or right after the hand-queued stretch joins it, and one
    /// dragged out of it back into the collection leaves it. A run holding a song that is not
    /// a suggestion stops at the queue's end, so it never lands among the recommendations.
    pub fn move_upcoming_to_gap_many(&mut self, rows: &[usize], gap: usize) {
        let mut rows = rows.to_vec();
        rows.retain(|&row| row < self.upcoming.len());
        rows.sort_unstable();
        rows.dedup();
        if rows.is_empty() {
            return;
        }
        let suggestions = rows.iter().all(|&row| {
            self.upcoming
                .get(row)
                .is_some_and(|entry| entry.kind == QueueKind::Suggested)
        });
        let gap = match suggestions {
            true => gap,
            false => gap.min(self.context_end()),
        };
        let gap = gap.min(self.upcoming.len());
        let at = gap - rows.iter().filter(|&&row| row < gap).count();
        if rows.iter().copied().eq(at..at + rows.len()) {
            return;
        }
        let moved: Vec<Entry<O>> = rows
            .iter()
            .rev()
            .map(|&row| self.upcoming.remove(row).expect("rows were checked"))
            .collect();
        for (offset, entry) in moved.into_iter().rev().enumerate() {
            self.upcoming.insert(at + offset, entry);
        }
        let run = at..at + rows.len();
        // The run lands in one gap, so the entries around that gap decide its kind for all of
        // it, exactly as they do for a single move: the run itself is not part of the stretch
        // it joins.
        let joins = joins_manual(
            self.upcoming
                .iter()
                .enumerate()
                .filter(|(index, _)| !run.contains(index))
                .map(|(_, entry)| entry),
            at,
        );
        let mut unqueued = HashSet::new();
        for position in run {
            let in_body = self
                .upcoming
                .iter()
                .skip(position + 1)
                .any(|entry| entry.kind != QueueKind::Suggested);
            let Some(entry) = self.upcoming.get_mut(position) else {
                continue;
            };
            entry.kind = match (joins, entry.kind) {
                (true, _) => QueueKind::Queued,
                (false, QueueKind::Queued) => QueueKind::Context,
                (false, QueueKind::Suggested) if in_body => QueueKind::Context,
                (false, kind) => kind,
            };
            if entry.kind == QueueKind::Queued {
                unqueued.insert(entry.uid.clone());
            }
        }
        self.source.retain(|kept| !unqueued.contains(&kept.uid));
        self.changed();
    }

    /// Removes a played or upcoming song or suggestion and answers it with its position, for
    /// Undo. The current song cannot be removed this way.
    pub fn remove(&mut self, position: QueuePosition) -> Option<Taken<O>> {
        let (entry, index, played) = match position {
            QueuePosition::Past(index) if index < self.past.len() => {
                (self.past.remove(index), index, true)
            }
            QueuePosition::Upcoming(index) => (self.upcoming.remove(index)?, index, false),
            QueuePosition::Past(_) | QueuePosition::Current => return None,
        };
        self.changed();
        Some(Taken {
            songs: vec![Removed {
                entry,
                index,
                batch: self.suggested,
                played,
            }],
            station: None,
        })
    }

    /// Restores removals newest first, clamping positions to today's queue. Occurrences already
    /// played and recommendations from a replaced batch are not restored. A song taken from the
    /// history goes back there unless the queue holds that occurrence again by then. A station that
    /// went with them is followed again unless another collection plays by now.
    pub fn put_back(&mut self, taken: Taken<O>) {
        let Taken {
            songs: removed,
            station,
        } = taken;
        // A reset or shuffle may have restored the same occurrence already. Identities
        // distinguish those from separate additions of the same song.
        let restoring: HashSet<_> = removed
            .iter()
            .filter(|taken| !taken.played)
            .map(|taken| &taken.entry.uid)
            .collect();
        self.upcoming
            .retain(|entry| !restoring.contains(&entry.uid));
        for Removed {
            entry,
            index,
            batch,
            played,
        } in removed.into_iter().rev()
        {
            if played {
                if self.position(&entry.uid).is_none() {
                    self.past.insert(index.min(self.past.len()), entry);
                }
                continue;
            }
            if (entry.recommended && self.shuffle != Shuffle::Smart)
                || (entry.kind == QueueKind::Suggested && batch != self.suggested)
                || self.current_uid() == Some(&entry.uid)
                || self.past.iter().any(|played| played.uid == entry.uid)
            {
                continue;
            }
            self.upcoming.insert(index.min(self.upcoming.len()), entry);
        }
        self.changed();
        if let Some(station) = station.filter(|_| self.station.is_none()) {
            self.follow(station);
        }
    }

    /// Moves on to the next song and answers it, or nothing when the queue has run out.
    pub fn advance(&mut self) -> Option<Track> {
        let next = self.upcoming.pop_front()?;
        if let Some(played) = self.current.replace(next) {
            self.past.push(played);
        }
        self.moved();
        self.changed();
        self.current().cloned()
    }

    /// Ends a queue that has run out. Its last song moves to the queue history.
    pub fn finish(&mut self) {
        let Some(last) = self.current.take() else {
            return;
        };
        self.past.push(last);
        self.moved();
        self.changed();
    }

    /// Starts the queue over from its first song, for repeat all. What was queued by hand joins
    /// the collection it played in, so the next loop has no stale hand-queued run. A song that
    /// shuffle lined up again after it played comes round once.
    pub fn rewind(&mut self) -> Option<Track> {
        self.drop_suggested();
        let mut entries = std::mem::take(&mut self.past);
        entries.extend(self.current.take());
        entries.extend(self.upcoming.drain(..));
        // smart shuffle's picks would be shuffled in as the collection's songs, so they go and
        // the next loop is mixed afresh
        entries.retain(|entry| !entry.recommended);
        let mut seen = HashSet::new();
        entries.retain(|entry| seen.insert(entry.uid.clone()));
        for entry in &mut entries {
            entry.kind = QueueKind::Context;
        }
        self.fill(entries, 0)
    }

    /// Selects a song in play order. Replaying history queues the interrupted songs first;
    /// selecting the collection preserves manual additions, while selecting a suggestion skips them.
    pub fn select(&mut self, position: QueuePosition) -> Option<Track> {
        match position {
            QueuePosition::Past(index) => {
                if !select_past(&mut self.past, &mut self.current, &mut self.upcoming, index) {
                    return None;
                }
            }
            QueuePosition::Upcoming(index) => {
                let preserve = self.upcoming.get(index)?.kind == QueueKind::Context;
                select_upcoming(
                    &mut self.past,
                    &mut self.current,
                    &mut self.upcoming,
                    index,
                    |entry| preserve && entry.kind == QueueKind::Queued,
                );
            }
            _ => return None,
        }
        self.moved();
        self.changed();
        self.current().cloned()
    }
}

/// Whether a song put at `at` joins the hand-queued run in `upcoming`: inside it or right after
/// it, or at the very top when there is no run.
fn joins_manual<'a, O: 'a>(upcoming: impl Iterator<Item = &'a Entry<O>>, at: usize) -> bool {
    let run = upcoming
        .enumerate()
        .filter(|(_, entry)| entry.kind == QueueKind::Queued)
        .fold(None, |run, (index, _)| match run {
            None => Some((index, index)),
            Some((first, _)) => Some((first, index)),
        });
    match run {
        Some((first, last)) => (first..=last + 1).contains(&at),
        None => at == 0,
    }
}

/// Whether a report to other devices carries `entry`, which it does for a provider song.
fn reported<O>(entry: &Entry<O>) -> bool {
    entry.id().is_some_and(|id| !id.is_local())
}

/// Where the last `shown` reported songs of `past` begin, the part of the history a report
/// carried.
fn seen_start<O>(past: &[Entry<O>], shown: usize) -> usize {
    let mut left = shown;
    for (index, entry) in past.iter().enumerate().rev() {
        if left == 0 {
            return index + 1;
        }
        left -= usize::from(reported(entry));
    }
    0
}

/// Where the first `shown` reported songs of `upcoming` end, the part of the queue a report
/// carried.
fn seen_end<O>(upcoming: &[Entry<O>], shown: usize) -> usize {
    let mut left = shown;
    for (index, entry) in upcoming.iter().enumerate() {
        if left == 0 {
            return index;
        }
        left -= usize::from(reported(entry));
    }
    upcoming.len()
}

/// Which of `entries` a remote window names, in their order. A song the window names twice
/// takes two occurrences.
fn named<'a, O>(entries: &[Entry<O>], window: impl Iterator<Item = &'a Track>) -> Vec<bool> {
    let mut wanted: HashMap<&TrackId, usize> = HashMap::new();
    for id in window.filter_map(|track| track.id.as_ref()) {
        *wanted.entry(id).or_default() += 1;
    }
    entries
        .iter()
        .map(|entry| {
            let Some(count) = entry.id().and_then(|id| wanted.get_mut(id)) else {
                return false;
            };
            let named = *count > 0;
            *count = count.saturating_sub(1);
            named
        })
        .collect()
}

/// Makes a fresh identity for a newly queued occurrence, never for a change of position.
fn queue_uid() -> String {
    format!("sonora-{:016x}", fastrand::u64(..))
}

/// Excludes local files and stations from the provider's queue report while retaining
/// occurrence identities.
fn connect_entry<O>(entry: &Entry<O>) -> Option<QueuedTrack> {
    let id = entry.id()?.provider()?;
    Some(QueuedTrack {
        id: id.to_owned(),
        uid: entry.uid.clone(),
        queued: entry.kind == QueueKind::Queued,
        suggested: entry.kind == QueueKind::Suggested,
        recommended: entry.recommended,
        added_by: entry
            .track
            .meta
            .added_by
            .as_ref()
            .map(|person| person.id.clone()),
    })
}

/// Whether `entry` counts toward smart shuffle's spacing: a playable song of the collection,
/// whose occurrence ids are `known`. One that cannot play is skipped, so it spaces nothing.
fn spaces<O>(known: &HashSet<&str>, entry: &Entry<O>) -> bool {
    entry.track.playable && known.contains(entry.uid.as_str())
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Arc;
    use std::time::Duration;

    use music::connect::Shuffle;
    use music::{ArtistRef, ItemId, Track, TrackId, picture, stations};

    use super::{
        Entry, Order, QueuePlacement, QueuePosition, Stub, gap_target, hydrate, in_order, local,
        move_item, record, restore, scramble, select_past, select_upcoming, sift, stub, trim,
    };

    impl crate::origin::Provenance for () {
        fn source(&self) -> Option<crate::origin::Origin> {
            None
        }

        fn radio_of(_: &Track) -> Self {}
    }

    fn track(id: &str) -> Track {
        Track {
            id: Some(TrackId::from(id)),
            name: id.to_owned(),
            playable: true,
            duration: Duration::from_secs(180),
            ..Default::default()
        }
    }

    #[test]
    fn shuffle_prefers_shared_genres_then_falls_back_to_artist() {
        let mut song = track("a");
        song.artists = "A".into();
        song.genres.push("Rock".into());
        let mut other = track("b");
        assert_eq!(super::distance(&song, &other), 3);
        other.artists = "A".into();
        assert_eq!(super::distance(&song, &other), 2);
        other.genres.push("rock".into());
        assert_eq!(super::distance(&song, &other), 0);
        other.artists = "B".into();
        assert_eq!(super::distance(&song, &other), 1);
    }

    fn entry(id: &str) -> Entry<()> {
        Entry {
            uid: format!("test-{id}"),
            track: Arc::new(track(id)),
            origin: None,
            kind: super::QueueKind::Context,
            recommended: false,
        }
    }

    fn ids(entries: &VecDeque<Entry<()>>) -> Vec<String> {
        entries
            .iter()
            .map(|entry| entry.track.name.clone())
            .collect::<Vec<_>>()
    }

    fn listing(count: usize) -> Vec<Entry<()>> {
        (0..count).map(|index| entry(&index.to_string())).collect()
    }

    #[test]
    fn scrambling_keeps_every_track() {
        let source = listing(20);
        let mut upcoming = VecDeque::new();

        scramble(&mut upcoming, &source, None);

        let mut seen = ids(&upcoming);
        let mut expected = ids(&source.iter().cloned().collect());
        seen.sort();
        expected.sort();
        assert_eq!(seen, expected);
    }

    #[test]
    fn restoring_returns_the_source_order() {
        let source = listing(20);
        let mut upcoming: VecDeque<Entry<()>> = source.iter().cloned().collect();

        scramble(&mut upcoming, &source, None);
        restore(&mut upcoming, &source, None);

        assert_eq!(ids(&upcoming), ids(&source.iter().cloned().collect()));
    }

    #[test]
    fn restoring_puts_unknown_tracks_last() {
        let source = vec![entry("a"), entry("b"), entry("c")];
        let mut upcoming = VecDeque::from(vec![
            entry("queued-one"),
            entry("c"),
            entry("queued-two"),
            entry("a"),
        ]);

        restore(&mut upcoming, &source, None);

        assert_eq!(ids(&upcoming), ["a", "b", "c", "queued-one", "queued-two"]);
    }

    #[test]
    fn restoring_keeps_both_copies_of_a_repeated_track() {
        let copy = |uid: &str| Entry {
            uid: uid.to_owned(),
            ..entry("a")
        };
        let source = vec![copy("first"), entry("b"), copy("second")];
        let mut upcoming = VecDeque::from(vec![copy("second"), copy("first"), entry("b")]);

        restore(&mut upcoming, &source, None);

        let uids: Vec<_> = upcoming.iter().map(|entry| entry.uid.as_str()).collect();
        assert_eq!(uids, ["first", "test-b", "second"]);
    }

    #[test]
    fn restoring_continues_after_the_current_track() {
        let source = listing(12);
        let mut upcoming: VecDeque<Entry<()>> = source.iter().cloned().collect();

        scramble(&mut upcoming, &source, Some(&source[8]));
        restore(&mut upcoming, &source, Some(&source[8]));

        assert_eq!(ids(&upcoming), ids(&source[9..].iter().cloned().collect()));
    }

    #[test]
    fn spots_a_reordered_queue() {
        let source = [1, 2, 3, 4];

        assert!(in_order([1, 2, 3, 4].iter(), &source));
        assert!(!in_order([1, 3, 2, 4].iter(), &source));
        assert!(!in_order([1, 2, 3].iter(), &source));
        assert!(!in_order([1, 2, 3, 4, 5].iter(), &source));
    }

    #[test]
    fn moves_items_in_both_directions() {
        let mut items = VecDeque::from([1, 2, 3, 4]);

        assert!(move_item(&mut items, 0, 2));
        assert_eq!(items, [2, 3, 1, 4]);
        assert!(move_item(&mut items, 3, 1));
        assert_eq!(items, [2, 4, 3, 1]);
    }

    #[test]
    fn ignores_invalid_moves() {
        let mut items = VecDeque::from([1, 2, 3]);

        assert!(!move_item(&mut items, 1, 1));
        assert!(!move_item(&mut items, 3, 0));
        assert!(!move_item(&mut items, 0, 3));
        assert_eq!(items, [1, 2, 3]);
    }

    #[test]
    fn moving_a_run_keeps_its_order_and_lands_at_the_gap() {
        let mut order = Order::<()>::new(false);
        order.start(
            (0..6).map(|index| track(&index.to_string())).collect(),
            0,
            None,
        );

        // upcoming is 1, 2, 3, 4, 5: taking 1 and 3 lands them before 5
        order.move_upcoming_to_gap_many(&[0, 2], 4);

        let names: Vec<_> = order.upcoming().map(|track| track.name.clone()).collect();
        assert_eq!(names, ["2", "4", "1", "3", "5"]);
    }

    #[test]
    fn moving_a_run_into_its_own_place_changes_nothing() {
        let mut order = Order::<()>::new(false);
        order.start(
            (0..4).map(|index| track(&index.to_string())).collect(),
            0,
            None,
        );
        let before = order.revision();

        order.move_upcoming_to_gap_many(&[0, 1], 2);

        let names: Vec<_> = order.upcoming().map(|track| track.name.clone()).collect();
        assert_eq!(names, ["1", "2", "3"]);
        assert_eq!(order.revision(), before);
    }

    #[test]
    fn a_run_dropped_on_the_hand_queued_stretch_joins_it() {
        let mut order = Order::<()>::new(false);
        order.start(
            (0..4).map(|index| track(&index.to_string())).collect(),
            0,
            None,
        );
        order.insert([track("hand")], None, super::QueuePlacement::Next);
        // upcoming is hand, 1, 2, 3

        // the collection song 2 lands right after the hand-queued one
        order.move_upcoming_to_gap_many(&[2], 1);

        let names: Vec<_> = order.upcoming().map(|track| track.name.clone()).collect();
        assert_eq!(names, ["hand", "2", "1", "3"]);
        assert_eq!(
            order.kind(QueuePosition::Upcoming(1)),
            Some(super::QueueKind::Queued)
        );
    }

    #[test]
    fn every_song_of_a_run_dropped_on_the_hand_queued_stretch_joins_it() {
        let mut order = Order::<()>::new(false);
        order.start(
            (0..4).map(|index| track(&index.to_string())).collect(),
            0,
            None,
        );
        order.insert([track("hand")], None, super::QueuePlacement::Next);
        // upcoming is hand, 1, 2, 3

        // the collection songs 2 and 3 land right after the hand-queued one
        order.move_upcoming_to_gap_many(&[2, 3], 1);

        let names: Vec<_> = order.upcoming().map(|track| track.name.clone()).collect();
        assert_eq!(names, ["hand", "2", "3", "1"]);
        for at in 1..3 {
            assert_eq!(
                order.kind(QueuePosition::Upcoming(at)),
                Some(super::QueueKind::Queued),
                "the whole run joins the stretch it landed on, not just its first song"
            );
        }
    }

    #[test]
    fn selecting_past_rebuilds_the_queue_from_that_track() {
        let mut past = vec![entry("1"), entry("2"), entry("3")];
        let mut current = Some(entry("4"));
        let mut queued = entry("5");
        queued.kind = super::QueueKind::Queued;
        let mut upcoming = VecDeque::from([queued, entry("6")]);

        assert!(select_past(&mut past, &mut current, &mut upcoming, 1));
        assert_eq!(past, [entry("1")]);
        assert_eq!(current, Some(entry("2")));
        assert_eq!(ids(&upcoming), ["3", "4", "5", "6"]);
        assert_eq!(
            upcoming.iter().map(|entry| entry.kind).collect::<Vec<_>>(),
            [
                super::QueueKind::Context,
                super::QueueKind::Context,
                super::QueueKind::Queued,
                super::QueueKind::Context
            ]
        );
    }

    #[test]
    fn selecting_invalid_past_track_keeps_the_queue() {
        let mut past = vec![1, 2];
        let mut current = Some(3);
        let mut upcoming = VecDeque::from([4, 5]);

        assert!(!select_past(&mut past, &mut current, &mut upcoming, 2));
        assert_eq!(past, [1, 2]);
        assert_eq!(current, Some(3));
        assert_eq!(upcoming, [4, 5]);
    }

    #[test]
    fn selecting_upcoming_moves_skipped_tracks_to_the_past() {
        let mut past = vec![1];
        let mut current = Some(2);
        let mut upcoming = VecDeque::from([3, 4, 5]);

        assert!(select_upcoming(
            &mut past,
            &mut current,
            &mut upcoming,
            1,
            |_| false
        ));
        assert_eq!(past, [1, 2, 3]);
        assert_eq!(current, Some(4));
        assert_eq!(upcoming, [5]);

        // Selecting collection playback keeps explicit additions available afterwards.
        let mut past = vec![1];
        let mut current = Some(2);
        let mut upcoming = VecDeque::from([3, 4, 5, 6]);
        assert!(select_upcoming(
            &mut past,
            &mut current,
            &mut upcoming,
            2,
            |entry| *entry == 3
        ));
        assert_eq!(past, [1, 2, 4]);
        assert_eq!(current, Some(5));
        assert_eq!(upcoming, [3, 6]);
    }

    #[test]
    fn selecting_invalid_upcoming_track_keeps_the_queue() {
        let mut past = vec![1];
        let mut current = Some(2);
        let mut upcoming = VecDeque::from([3, 4]);

        assert!(!select_upcoming(
            &mut past,
            &mut current,
            &mut upcoming,
            2,
            |_| false
        ));
        assert_eq!(past, [1]);
        assert_eq!(current, Some(2));
        assert_eq!(upcoming, [3, 4]);
    }

    #[test]
    fn converts_gaps_to_insertion_indices() {
        assert_eq!(gap_target(0, 3, 4), 2);
        assert_eq!(gap_target(0, 4, 4), 3);
        assert_eq!(gap_target(3, 1, 4), 1);
        assert_eq!(gap_target(2, 0, 4), 0);
        assert_eq!(gap_target(1, 1, 4), 1);
        assert_eq!(gap_target(1, 2, 4), 1);
        assert_eq!(gap_target(0, 10, 4), 3);
    }

    #[test]
    fn gap_moves_match_visual_positions() {
        let mut items = VecDeque::from([1, 2, 3, 4]);

        let to = gap_target(0, 3, items.len());
        assert!(move_item(&mut items, 0, to));
        assert_eq!(items, [2, 3, 1, 4]);

        let to = gap_target(3, 0, items.len());
        assert!(move_item(&mut items, 3, to));
        assert_eq!(items, [4, 2, 3, 1]);

        let to = gap_target(1, 2, items.len());
        assert!(!move_item(&mut items, 1, to));
        assert_eq!(items, [4, 2, 3, 1]);
    }

    #[test]
    fn a_saved_track_keeps_what_the_player_bar_shows() {
        let mut source = track("abc");
        source.artists = "One, Two".into();
        source.artist_refs = Arc::from([
            ArtistRef {
                name: "One".to_owned(),
                id: Some(ItemId::provider("a1")),
                channel: false,
            },
            ArtistRef {
                name: "Two".to_owned(),
                id: None,
                channel: false,
            },
        ]);
        source.album = "Album".into();
        source.album_id = Some(ItemId::provider("al"));
        source.cover = Some("https://cover".into());
        source.explicit = true;
        source
            .meta
            .edit(|meta| meta.isrc = Some("USQW18300001".to_owned()));

        let saved = stub(&source).expect("a track with an id");
        let json = serde_json::to_string(&saved).expect("a serializable stub");
        let restored = hydrate(serde_json::from_str(&json).expect("a readable stub"));

        assert_eq!(restored.id, source.id);
        assert_eq!(restored.name, source.name);
        assert_eq!(restored.artists, source.artists);
        assert_eq!(restored.artist_refs, source.artist_refs);
        assert_eq!(restored.album, source.album);
        assert_eq!(restored.album_id, source.album_id);
        assert_eq!(restored.cover, source.cover);
        assert_eq!(restored.duration, source.duration);
        assert!(restored.explicit);
        assert!(restored.playable);
        assert_eq!(restored.meta.isrc.as_deref(), Some("USQW18300001"));
    }

    #[test]
    fn a_track_without_an_id_is_never_saved() {
        let mut orphan = track("abc");
        orphan.id = None;

        assert!(stub(&orphan).is_none());
    }

    #[test]
    fn a_record_caps_the_history_and_the_queue() {
        let past = listing(60);
        let mut upcoming = listing(300);
        upcoming[1].kind = super::QueueKind::Queued;
        let current = entry("now");

        let resume = record("spotify", &past, Some(&current), upcoming.iter());

        assert_eq!(resume.provider, "spotify");
        assert_eq!(resume.position, 0.);
        assert_eq!(
            resume.current.map(|stub| stub.id),
            Some(TrackId::from("now"))
        );
        assert_eq!(resume.past.len(), 20);
        assert_eq!(
            resume
                .past
                .first()
                .map(|stub| stub.id.to_string())
                .as_deref(),
            Some("40")
        );
        assert_eq!(resume.upcoming.len(), 200);
        assert_eq!(resume.upcoming[0].kind, super::QueueKind::Context);
        assert_eq!(resume.upcoming[1].kind, super::QueueKind::Queued);
        assert_eq!(resume.manual, 0);
        assert_eq!(
            resume
                .upcoming
                .first()
                .map(|stub| stub.id.to_string())
                .as_deref(),
            Some("0")
        );
    }

    #[test]
    fn sifting_keeps_only_what_is_wanted() {
        let mut past = vec![1, 2, 3];
        let mut current = Some(4);
        let mut upcoming = VecDeque::from([5, 6]);
        let mut source = vec![1, 2, 3, 4, 5, 6];

        assert!(sift(
            &mut past,
            &mut current,
            &mut upcoming,
            &mut source,
            |item| item % 2 == 0
        ));
        assert_eq!(past, [2]);
        assert_eq!(current, Some(4));
        assert_eq!(upcoming, [6]);
        assert_eq!(source, [2, 4, 6]);
    }

    #[test]
    fn sifting_reports_an_untouched_queue() {
        let mut past = vec![1];
        let mut current = Some(2);
        let mut upcoming = VecDeque::from([3]);
        let mut source = vec![1, 2, 3];

        assert!(!sift(
            &mut past,
            &mut current,
            &mut upcoming,
            &mut source,
            |_| true
        ));
        assert_eq!(past, [1]);
        assert_eq!(current, Some(2));
        assert_eq!(upcoming, [3]);
    }

    #[test]
    fn signing_out_leaves_only_imported_tracks() {
        let imported = format!("{}song.flac", music::LOCAL_TRACK_PREFIX);
        let mut past = vec![track("streamed"), track(&imported)];
        let mut current = Some(track("playing"));
        let mut upcoming = VecDeque::from([track("next"), track(&imported)]);
        let mut source = vec![track("streamed"), track(&imported)];

        assert!(sift(
            &mut past,
            &mut current,
            &mut upcoming,
            &mut source,
            local
        ));
        assert_eq!(past.len(), 1);
        assert!(current.is_none());
        assert_eq!(upcoming.len(), 1);
        assert_eq!(source.len(), 1);
        assert!(past.iter().chain(&source).all(local));
    }

    #[test]
    fn an_imported_track_outlives_the_session() {
        let imported = format!("{}song.flac", music::LOCAL_TRACK_PREFIX);
        let mut past = Vec::new();
        let mut current = Some(track(&imported));
        let mut upcoming = VecDeque::new();
        let mut source = Vec::new();

        assert!(!sift(
            &mut past,
            &mut current,
            &mut upcoming,
            &mut source,
            local
        ));
        assert!(current.is_some());
    }

    #[test]
    fn removed_history_comes_back_in_place() {
        let mut order = super::Order::<()>::new(false);
        let tracks = ["a", "b", "c", "d"].map(track).to_vec();
        order.start(tracks, 3, None);

        let mut taken = order.remove(super::QueuePosition::Past(1)).unwrap();
        let second = order.remove(super::QueuePosition::Past(1)).unwrap();
        let names = |order: &super::Order<()>| {
            order
                .past()
                .map(|track| track.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&order), ["a"]);
        assert!(order.remove(super::QueuePosition::Past(1)).is_none());

        taken.join(second);
        order.put_back(taken);
        assert_eq!(names(&order), ["a", "b", "c"]);
        assert_eq!(order.current().unwrap().name, "d");
    }

    #[test]
    fn trimming_drops_the_oldest_history() {
        let mut past = vec![1, 2, 3, 4, 5];

        trim(&mut past, 3);
        assert_eq!(past, [3, 4, 5]);

        trim(&mut past, 3);
        assert_eq!(past, [3, 4, 5]);

        trim(&mut past, 0);
        assert!(past.is_empty());
    }

    /// Six songs queued in order, three of them played before shuffle came on and lined them up
    /// again.
    fn reshuffled_midway() -> Order<()> {
        let mut order = Order::new(false);
        order.start(
            (0..6).map(|index| track(&index.to_string())).collect(),
            0,
            None,
        );
        for _ in 0..3 {
            order.advance();
        }
        order.set_shuffle(true);
        order
    }

    /// The names of every song the order holds, sorted.
    fn held(order: &Order<()>) -> Vec<String> {
        let mut names: Vec<String> = order
            .past()
            .chain(order.current())
            .chain(order.upcoming())
            .map(|track| track.name.clone())
            .collect();
        names.sort();
        names
    }

    /// What keeps a stranger's station off this network only lives in memory, so the saved queue
    /// carries it over a restart.
    #[test]
    fn a_restart_remembers_what_another_listener_shared() {
        let track = |station: &str, cover: &str| Track {
            id: Some(TrackId::Station(station.into())),
            cover: Some(cover.into()),
            ..Track::default()
        };
        let own = stub(&track("http://own.example/live", "https://own.example/a")).unwrap();
        assert!(!own.shared);
        stations::note_shared("http://shared.example/live");
        let kept = stub(&track(
            "http://shared.example/live",
            "https://own.example/a",
        ))
        .unwrap();
        assert!(kept.shared);

        let kept = Stub {
            id: TrackId::Station("http://restored.example/live".into()),
            cover: Some("https://restored.example/a".into()),
            ..kept
        };
        let text = serde_json::to_string(&kept).unwrap();
        hydrate(serde_json::from_str(&text).unwrap());
        assert!(stations::is_shared("http://restored.example/live"));
        assert!(picture::is_distrusted("https://restored.example/b"));
        hydrate(own);
        assert!(!stations::is_shared("http://own.example/live"));
    }

    #[test]
    fn a_restart_keeps_each_song_of_a_reshuffled_queue_once() {
        let saved = reshuffled_midway()
            .record("local")
            .expect("the queue holds songs");
        let mut order = Order::new(true);

        order.revive(saved);
        order.reset();

        assert_eq!(held(&order), ["0", "1", "2", "3", "4", "5"]);
    }

    #[test]
    fn a_restart_keeps_a_lined_up_again_song_apart_from_its_played_copy() {
        let saved = reshuffled_midway()
            .record("local")
            .expect("the queue holds songs");
        let mut order = Order::new(true);

        order.revive(saved);

        let again = order
            .upcoming()
            .position(|track| track.name == "0")
            .expect("shuffle lined the played song up again");
        let uid = order.uid(QueuePosition::Upcoming(again)).unwrap();
        assert_eq!(order.position(uid), Some(QueuePosition::Upcoming(again)));
    }

    fn with_smart_pick() -> Order<()> {
        let mut order = Order::new(Shuffle::Smart);
        let songs = (0..=super::SMART_SPACING)
            .map(|index| track(&index.to_string()))
            .collect();
        order.start(songs, 0, Some(()));
        order.recommend(vec![track("pick")], ());
        order
    }

    #[test]
    fn undo_cannot_restore_a_smart_pick_after_shuffle_is_off() {
        let mut order = with_smart_pick();
        let at = order
            .upcoming()
            .position(|song| song.name == "pick")
            .unwrap();
        let removed = order.remove(QueuePosition::Upcoming(at)).unwrap();
        order.set_shuffle(false);
        order.put_back(removed);
        assert!(!held(&order).iter().any(|name| name == "pick"));
    }

    #[test]
    fn plain_shuffle_drops_the_picks_and_keeps_the_order() {
        let mut order = with_smart_pick();
        let mut original = held(&order);
        original.retain(|name| name != "pick");
        order.set_shuffle_mode(Shuffle::On);
        assert_eq!(held(&order), original);
    }

    #[test]
    fn a_pick_queued_by_hand_outlives_smart_shuffle() {
        let mut order = with_smart_pick();
        order.insert([track("mine")], None, QueuePlacement::Next);
        let at = order.upcoming().position(|song| song.name == "pick");
        order.move_upcoming_to_gap(at.unwrap(), 1);
        order.set_shuffle(false);
        assert!(held(&order).iter().any(|name| name == "pick"));
    }

    #[test]
    fn shuffle_switched_on_again_stays_smart() {
        let mut order = with_smart_pick();
        order.set_shuffle(true);
        assert_eq!(order.shuffle_mode(), Shuffle::Smart);
        assert!(held(&order).iter().any(|name| name == "pick"));
    }

    #[test]
    fn repeat_all_drops_smart_picks_but_keeps_the_playlist() {
        let mut order = with_smart_pick();
        let mut original = held(&order);
        original.retain(|name| name != "pick");
        while order.advance().is_some() {}
        order.rewind();
        assert_eq!(held(&order), original);
    }

    #[test]
    fn repeat_all_plays_a_reshuffled_song_once() {
        let mut order = reshuffled_midway();

        order.rewind();

        assert_eq!(held(&order), ["0", "1", "2", "3", "4", "5"]);
    }
}
