use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use gpui::{App, Context, Entity, EventEmitter, SharedString, Task};
use music::features::{DownloadGap, PlainDownloads};
use music::{Album, AlbumDetail, Fraction, ItemId, Playlist, PlaylistDetail, Track};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use storage::Database;

use crate::catalog::CatalogSource;
use crate::{
    Collection, Io, Library, LibraryEvent, Network, Outcome, Playback, Reconnected, Session,
    SessionEvent, SessionState, Shelf, Target, Toast, Toasts, join,
};

/// How many tracks download at once. Two keep the line busy without starving a track that is
/// playing.
const AT_ONCE: usize = 2;
/// How long the queue first rests after a provider refuses a download for asking too much. Each
/// refusal in a row doubles it, up to `LONGEST_REST`.
const FIRST_REST: Duration = Duration::from_secs(15);
const LONGEST_REST: Duration = Duration::from_secs(60);
/// Downloads in a row that work before a gap a refusal widened narrows again, never below the
/// provider's own.
const SPEED_UP_AFTER: u8 = 8;
/// How many finished downloads the pace is read from.
const PACE_WINDOW: usize = 12;
/// How long after its last download the pace still counts, since a rest in between would
/// otherwise promise a speed that is gone.
const PACE_FRESH: Duration = Duration::from_secs(5 * 60);
const TICK: Duration = Duration::from_millis(250);
/// How often every downloaded playlist is listed again, so tracks added elsewhere download too.
const SYNC_EVERY: Duration = Duration::from_secs(60 * 60);
/// How long a change made in Sonora waits before its playlists are listed again, so a run of
/// likes or adds costs one listing.
const SYNC_SETTLE: Duration = Duration::from_secs(5);

/// Where one track stands on its way to being downloaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Asked for and waiting its turn, or waiting for the network.
    Waiting,
    Running,
    Done,
    /// The last try did not work. The next sign-in tries again.
    Failed,
}

/// What a download in the list of running ones is of, with the album or playlist it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    Album(ItemId),
    Playlist(ItemId),
    Song,
}

impl Subject {
    pub fn is_song(&self) -> bool {
        matches!(self, Self::Song)
    }
}

/// An album, playlist or song that is downloading, as the list of running downloads shows it.
#[derive(Clone, Debug)]
pub struct Active {
    pub subject: Subject,
    pub id: String,
    pub cover: Option<String>,
    pub name: SharedString,
    /// Its tracks still to come, the running ones first and the rest in the order it lists them.
    pub left: Vec<Pending>,
}

/// A track still on its way, as the list of running downloads shows it.
#[derive(Clone, Debug)]
pub struct Pending {
    pub id: String,
    pub name: SharedString,
    pub artists: SharedString,
    pub running: bool,
    /// How much of a running track has arrived, from 0 to 1, when the provider can tell.
    pub fraction: Option<f32>,
}

/// Everything still downloading, taken together.
#[derive(Clone, Copy, Debug)]
pub struct Remaining {
    /// How many tracks are still to come, each counted once however many downloads hold it.
    pub songs: usize,
    /// How much of all the running downloads is in, from 0 to 1.
    pub share: f32,
    /// How long the rest should take at the pace of the latest downloads.
    pub eta: Option<Duration>,
    /// How long the queue still waits because the provider asked it to slow down, while it does.
    pub paused: Option<Duration>,
}

/// Raised when what a Downloaded filter shows may have changed, which is when a track finished
/// or went, or an album or playlist was added or removed. Progress alone never raises it, so a
/// filtered list rebuilds on this rather than on every redraw of a running download.
pub struct DownloadsChanged;

/// An album or playlist that was downloaded whole, kept with its tracks so its page opens with
/// no network.
#[derive(Clone, Serialize, Deserialize)]
enum Head {
    Album(Album),
    Playlist(Playlist),
}

#[derive(Clone, Serialize, Deserialize)]
struct Set {
    head: Head,
    tracks: Vec<Track>,
}

impl Set {
    /// The ids of the tracks in the set that can be downloaded, which are the only ones its
    /// progress counts. The others are kept so the page still lists them.
    fn ids(&self) -> impl Iterator<Item = &str> + Clone {
        self.tracks
            .iter()
            .filter(|track| downloadable(track))
            .filter_map(|track| track.provider_id())
    }
}

/// A downloaded track, or one on its way.
struct Entry {
    /// Whether the listener asked for this track on its own rather than as part of a set, which
    /// keeps it when the set goes.
    single: bool,
    done: bool,
}

/// What a download toast names.
#[derive(Clone)]
enum About {
    /// An album or a playlist, by name and the page it opens.
    Set { name: SharedString, target: Target },
    /// One song picked on its own.
    Song { name: SharedString, target: Target },
    /// Several songs picked one by one.
    Songs(usize),
}

impl About {
    fn of(head: &Head) -> Self {
        match head {
            Head::Album(album) => Self::Set {
                name: album.name.clone().into(),
                target: Target::Album(album.id.text().into()),
            },
            Head::Playlist(playlist) => Self::Set {
                name: playlist.name.clone().into(),
                target: Target::Playlist(playlist.id.text().into()),
            },
        }
    }

    /// The toast that says the download started.
    fn started(&self) -> Toast {
        self.toast("toast-download-started", "toast-downloads-started")
    }

    /// The toast that says the download was cancelled.
    fn cancelled(&self) -> Toast {
        self.toast("toast-download-cancelled", "toast-downloads-cancelled")
    }

    /// A one-line toast that names the album, playlist or song with `named`, or counts the songs
    /// with `counted`.
    fn toast(&self, named: &'static str, counted: &'static str) -> Toast {
        match self {
            Self::Set { name, target } | Self::Song { name, target } => {
                Toast::new(Outcome::Plain, named)
                    .single_line()
                    .name(name.clone())
                    .target(Some(target.clone()))
            }
            Self::Songs(count) => Toast::new(Outcome::Plain, counted)
                .single_line()
                .count(*count),
        }
    }
}

/// One download under way.
struct Running {
    /// Tells this run apart from an earlier one of the same track that was removed while it ran.
    serial: u64,
    progress: Fraction,
    task: Task<()>,
}

/// The tracks, albums and playlists the listener downloaded from the active provider, and the
/// line of tracks still to fetch.
///
/// What is downloaded is listed in `state.sqlite`, while the audio itself lives in the vault
/// that [`Playback`] shares with its engines. A download goes through the same engine a play
/// would, so it needs the provider signed in, and plays back with no network once it is done.
pub struct Downloads {
    session: Entity<Session>,
    playback: Entity<Playback>,
    store: Store,
    io: Io,
    /// The provider the lists below belong to.
    provider: Option<&'static str>,
    tracks: HashMap<String, Entry>,
    sets: HashMap<(Collection, ItemId), Set>,
    /// The songs picked one by one this run while they are still to download, so the list of
    /// running downloads can name them. A song leaves once it is in or taken off.
    songs: HashMap<String, Track>,
    queue: VecDeque<String>,
    /// The downloads under way, each with how far it has got.
    running: HashMap<String, Running>,
    /// Downloads removed while they ran, by serial. An engine cannot stop a fetch it started, so
    /// each runs to its end and whatever it kept is removed then.
    abandoned: HashMap<u64, Task<()>>,
    /// The serial the next download gets.
    serial: u64,
    /// Redraws whoever shows downloads while any is under way, so their progress moves.
    ticker: Option<Task<()>>,
    /// When the next download may start, after a provider refused the last ones or asks for
    /// room between them.
    resting: Option<Instant>,
    /// How many downloads in a row the provider refused for asking too much, which sets how
    /// long the queue rests.
    refusals: u32,
    /// The current interval and successes since the last pacing change.
    pace: Option<Duration>,
    successes: u8,
    /// When the latest downloads finished, for the pace the list of running ones reports.
    finished_at: VecDeque<Instant>,
    /// Starts the queue again once it has rested.
    wake: Option<Task<()>>,
    failed: HashSet<String>,
    /// Downloads that stopped because the connection went. They count as waiting and go back in
    /// line when the network returns.
    stalled: HashSet<String>,
    /// Fetches the tracks of an album or playlist asked for from a menu, which has none to hand.
    fetching: HashMap<ItemId, Task<()>>,
    restore: Option<Task<()>>,
    /// The pass rewriting downloads made before their provider kept plain files.
    unsealing: Option<Task<()>>,
    /// Whether that pass is owed after a sign-in, once there is an engine to run it through.
    unsealed: bool,
    /// Downloaded playlists waiting to be listed again, in the order they were asked for.
    owed: VecDeque<ItemId>,
    /// Lists the owed playlists one after another and catches each download up with it.
    syncing: Option<Task<()>>,
    /// Holds back a sync that a change in Sonora asked for until the changes stop coming.
    settling: Option<Task<()>>,
    /// When every downloaded playlist was last listed again.
    synced_at: Option<Instant>,
    /// Lists every downloaded playlist again once `SYNC_EVERY` has passed.
    _hourly: Task<()>,
}

impl EventEmitter<DownloadsChanged> for Downloads {}

impl Downloads {
    pub fn new(
        session: Entity<Session>,
        playback: Entity<Playback>,
        library: &Entity<Library>,
        network: &Entity<Network>,
        database: Database,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        // The queue stops while the network is gone, and picks up again once it is back.
        cx.subscribe(network, |this, _, _: &Reconnected, cx| {
            this.resume(cx);
            this.sync_due(cx);
        })
        .detach();
        cx.subscribe(&session, |this, session, event, cx| match event {
            SessionEvent::SignedIn | SessionEvent::Reconnected => {
                let provider = session.read(cx).provider_slug();
                this.adopt(provider, cx);
                this.failed.clear();
                this.requeue();
                this.pump(cx);
                this.sync_due(cx);
            }
            SessionEvent::SignedOut => this.clear(cx),
            SessionEvent::WentOffline => this.halt(cx),
            SessionEvent::LocalChanged => {}
        })
        .detach();
        // A run that starts offline never signs in, but its downloads are still listed.
        cx.observe(&session, |this, session, cx| {
            let session = session.read(cx);
            if this.provider.is_none() && matches!(session.state(), SessionState::Offline(_)) {
                let provider = session.provider_slug();
                this.adopt(provider, cx);
            }
        })
        .detach();
        // The streaming engine starts a moment after sign-in, and the queue waits for it.
        cx.observe(&playback, |this, _, cx| {
            this.pump(cx);
            this.unseal(cx);
        })
        .detach();
        // A downloaded playlist changed in Sonora downloads what was added to it.
        cx.subscribe(library, |this, _, event, cx| match event {
            LibraryEvent::TrackAdded { playlist }
            | LibraryEvent::TracksDropped { playlist, .. }
            | LibraryEvent::PlaylistChanged(playlist)
            | LibraryEvent::PlaylistChangedRemotely(playlist, _) => {
                this.sync_soon([playlist.clone()], cx)
            }
            // A like can land in a playlist, as YouTube Music's Liked Music, under an id
            // nothing here can tell apart, so every downloaded playlist is listed again.
            LibraryEvent::TrackSaved => {
                let playlists = this.playlists();
                this.sync_soon(playlists, cx);
            }
            _ => {}
        })
        .detach();
        let hourly = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SYNC_EVERY).await;
                if this.update(cx, |this, cx| this.sync_all(cx)).is_err() {
                    return;
                }
            }
        });
        Self {
            session,
            playback,
            store: Store { database },
            io,
            provider: None,
            tracks: HashMap::new(),
            sets: HashMap::new(),
            songs: HashMap::new(),
            queue: VecDeque::new(),
            running: HashMap::new(),
            abandoned: HashMap::new(),
            serial: 0,
            ticker: None,
            resting: None,
            refusals: 0,
            pace: None,
            successes: 0,
            finished_at: VecDeque::new(),
            wake: None,
            failed: HashSet::new(),
            stalled: HashSet::new(),
            fetching: HashMap::new(),
            restore: None,
            unsealing: None,
            unsealed: false,
            owed: VecDeque::new(),
            syncing: None,
            settling: None,
            synced_at: None,
            _hourly: hourly,
        }
    }

    /// Where a track stands, or `None` when it was never asked for.
    pub fn track(&self, id: &str) -> Option<Progress> {
        let entry = self.tracks.get(id)?;
        Some(match () {
            () if entry.done => Progress::Done,
            () if self.running.contains_key(id) => Progress::Running,
            () if self.failed.contains(id) => Progress::Failed,
            () => Progress::Waiting,
        })
    }

    /// How much of a track that is downloading has arrived, from 0 to 1, when the provider can
    /// tell.
    pub fn fraction(&self, id: &str) -> Option<f32> {
        self.running.get(id)?.progress.get()
    }

    /// Whether a track is downloaded and plays with no network.
    pub fn has(&self, id: &str) -> bool {
        self.tracks.get(id).is_some_and(|entry| entry.done)
    }

    /// Where a downloaded album or playlist stands, taken from the tracks in it that can be
    /// downloaded. A track that failed is skipped, so the rest still finish the set, and the set
    /// only fails when every track did. `None` when it was never downloaded as a whole.
    pub fn set(&self, kind: Collection, id: &ItemId) -> Option<Progress> {
        let set = self.sets.get(&(kind, id.clone()))?;
        let states: Vec<Progress> = self
            .counted(set)
            .map(|id| self.track(id).unwrap_or(Progress::Failed))
            .collect();
        if states.is_empty() && set.ids().next().is_some() {
            return Some(Progress::Failed);
        }
        Some(if states.iter().all(|state| *state == Progress::Done) {
            Progress::Done
        } else if states.contains(&Progress::Running) {
            Progress::Running
        } else if states.contains(&Progress::Waiting) {
            Progress::Waiting
        } else {
            Progress::Failed
        })
    }

    /// How many of a downloaded set's tracks are in, and how many of them can be downloaded.
    pub fn counts(&self, kind: Collection, id: &ItemId) -> Option<(usize, usize)> {
        let set = self.sets.get(&(kind, id.clone()))?;
        let ids = self.counted(set);
        let done = ids.clone().filter(|id| self.has(id)).count();
        Some((done, ids.count()))
    }

    /// Tracks finished per minute over the latest downloads, or `None` while there are too few
    /// or the last one was long ago.
    fn pace(&self) -> Option<f32> {
        let (first, last) = (self.finished_at.front()?, self.finished_at.back()?);
        let span = last.duration_since(*first).as_secs_f32();
        if self.finished_at.len() < 3 || span <= 0. || last.elapsed() > PACE_FRESH {
            return None;
        }
        Some((self.finished_at.len() - 1) as f32 / span * 60.)
    }

    /// The albums and playlists still downloading by name, then the songs picked one by one, each
    /// with the tracks of it still to come.
    pub fn active(&self) -> Vec<Active> {
        let mut active: Vec<Active> = self
            .active_sets()
            .map(|(_, set)| {
                let (name, id, cover, subject) = match &set.head {
                    Head::Album(album) => (
                        &album.name,
                        &album.id,
                        &album.cover,
                        Subject::Album(album.id.clone()),
                    ),
                    Head::Playlist(playlist) => (
                        &playlist.name,
                        &playlist.id,
                        &playlist.cover,
                        Subject::Playlist(playlist.id.clone()),
                    ),
                };
                let mut left: Vec<Pending> = set
                    .tracks
                    .iter()
                    .filter(|track| downloadable(track))
                    .filter_map(|track| self.pending(track))
                    .collect();
                left.sort_by_key(|pending| !pending.running);
                Active {
                    subject,
                    id: id.to_string(),
                    cover: cover.clone(),
                    name: name.clone().into(),
                    left,
                }
            })
            .collect();
        active.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        let mut songs: Vec<Active> = self
            .songs
            .iter()
            .filter_map(|(id, track)| {
                let pending = self.pending(track)?;
                Some(Active {
                    subject: Subject::Song,
                    id: id.clone(),
                    cover: track.cover.as_deref().map(str::to_owned),
                    name: track.name.clone().into(),
                    left: vec![pending],
                })
            })
            .collect();
        songs.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        active.extend(songs);
        active
    }

    /// How many tracks are still to come over every running download, how much of them is in
    /// and how long the rest should take. `None` while nothing is downloading.
    pub fn remaining(&self) -> Option<Remaining> {
        let mut ids: Vec<&str> = self
            .active_sets()
            .flat_map(|(_, set)| self.counted(set))
            .collect();
        ids.extend(
            self.songs
                .keys()
                .map(String::as_str)
                .filter(|id| self.on_its_way(id)),
        );
        ids.sort_unstable();
        ids.dedup();
        let songs = ids.iter().filter(|id| self.on_its_way(id)).count();
        if songs == 0 {
            return None;
        }
        Some(Remaining {
            songs,
            share: self.portion(ids.iter().copied()),
            eta: self
                .pace()
                .map(|rate| Duration::from_secs_f32(songs as f32 / rate * 60.)),
            paused: self.paused(),
        })
    }

    /// How much is left of a rest the provider asked for by refusing a download. The short gap
    /// a paced provider keeps between downloads does not count.
    fn paused(&self) -> Option<Duration> {
        if self.refusals == 0 || !self.running.is_empty() {
            return None;
        }
        self.resting
            .map(|until| until.saturating_duration_since(Instant::now()))
            .filter(|left| !left.is_zero())
    }

    /// The ids of the tracks of `set` its progress counts: the ones that can be downloaded,
    /// leaving out any that failed, such as a song the provider will not serve.
    fn counted<'a>(&'a self, set: &'a Set) -> impl Iterator<Item = &'a str> + Clone {
        set.ids().filter(|id| !self.failed.contains(*id))
    }

    /// The albums and playlists with a track still waiting or running.
    fn active_sets(&self) -> impl Iterator<Item = (&(Collection, ItemId), &Set)> {
        self.sets.iter().filter(|((kind, id), _)| {
            matches!(
                self.set(*kind, id),
                Some(Progress::Waiting | Progress::Running)
            )
        })
    }

    /// Whether a track is waiting its turn or running.
    fn on_its_way(&self, id: &str) -> bool {
        matches!(self.track(id), Some(Progress::Waiting | Progress::Running))
    }

    /// A track as the list of running downloads shows it, or `None` once it is in or failed.
    fn pending(&self, track: &Track) -> Option<Pending> {
        let id = track.provider_id().filter(|id| self.on_its_way(id))?;
        Some(Pending {
            id: id.to_owned(),
            name: track.name.clone().into(),
            artists: track.artists.clone().into(),
            running: self.running.contains_key(id),
            fraction: self.fraction(id),
        })
    }

    /// How much of a downloaded album or playlist is in, from 0 to 1, counting the part of each
    /// running track that has arrived.
    pub fn share(&self, kind: Collection, id: &ItemId) -> f32 {
        let Some(set) = self.sets.get(&(kind, id.clone())) else {
            return 0.;
        };
        self.portion(self.counted(set))
    }

    /// How much of `ids` is in, from 0 to 1, counting the part of each running track that has
    /// arrived. Nothing at all reads as none.
    fn portion<'a>(&self, ids: impl Iterator<Item = &'a str>) -> f32 {
        let (arrived, count) = ids.fold((0., 0usize), |(arrived, count), id| {
            let part = match self.has(id) {
                true => 1.,
                false => self.fraction(id).unwrap_or(0.),
            };
            (arrived + part, count + 1)
        });
        match count {
            0 => 0.,
            count => arrived / count as f32,
        }
    }

    /// Whether anything at all is downloaded or on its way.
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// How many tracks are downloaded or on their way.
    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    /// The ids of the artists credited on a downloaded album or playlist or on any of its tracks.
    pub fn credited(&self) -> impl Iterator<Item = &ItemId> {
        self.sets
            .values()
            .flat_map(|set| {
                let head = match &set.head {
                    Head::Album(album) => album.artist_refs.as_slice(),
                    Head::Playlist(_) => &[],
                };
                head.iter()
                    .chain(set.tracks.iter().flat_map(|track| track.artist_refs.iter()))
            })
            .filter_map(|artist| artist.id.as_ref())
    }

    /// The downloaded copy of an album page, for when the provider is out of reach.
    pub fn album_detail(&self, id: &ItemId) -> Option<AlbumDetail> {
        let set = self.sets.get(&(Collection::Album, id.clone()))?;
        let Head::Album(album) = &set.head else {
            return None;
        };
        Some(AlbumDetail {
            album: album.clone(),
            tracks: set.tracks.clone(),
            release_at: None,
        })
    }

    /// The downloaded copy of a playlist page, for when the provider is out of reach.
    pub fn playlist_detail(&self, id: &ItemId) -> Option<PlaylistDetail> {
        let set = self.sets.get(&(Collection::Playlist, id.clone()))?;
        let Head::Playlist(playlist) = &set.head else {
            return None;
        };
        Some(PlaylistDetail {
            playlist: Playlist {
                revision: None,
                ..playlist.clone()
            },
            tracks: set.tracks.clone(),
            ..Default::default()
        })
    }

    /// Downloads tracks the listener picked one by one.
    pub fn download_tracks(&mut self, tracks: Vec<Track>, cx: &mut Context<Self>) {
        let Some(provider) = self.provider else {
            return;
        };
        let tracks: Vec<Track> = tracks.into_iter().filter(downloadable).collect();
        for track in &tracks {
            self.enlist(track, true);
            // a song already in never finishes again, so its name would stay for good
            if let Some(id) = track.provider_id().map(str::to_owned)
                && self.tracks.get(&id).is_some_and(|entry| !entry.done)
            {
                self.songs.insert(id, track.clone());
            }
        }
        let about = match tracks.as_slice() {
            [track] => track.provider_id().map(|id| About::Song {
                name: track.name.clone().into(),
                target: Target::Song(id.to_owned().into()),
            }),
            [] => None,
            tracks => Some(About::Songs(tracks.len())),
        };
        self.persist(provider, None, tracks);
        self.pump(cx);
        if let Some(about) = about {
            Toasts::post(about.started(), cx);
        }
        cx.emit(DownloadsChanged);
        cx.notify();
    }

    /// Downloads an album whose tracks are already loaded.
    pub fn download_album(&mut self, detail: AlbumDetail, cx: &mut Context<Self>) {
        let (id, set) = album_set(detail);
        Toasts::post(About::of(&set.head).started(), cx);
        self.download_set(Collection::Album, id, set, cx);
    }

    /// Downloads a playlist whose tracks are already loaded.
    pub fn download_playlist(&mut self, detail: PlaylistDetail, cx: &mut Context<Self>) {
        let (id, set) = playlist_set(detail);
        Toasts::post(About::of(&set.head).started(), cx);
        self.download_set(Collection::Playlist, id, set, cx);
    }

    /// Downloads an album named from a menu, fetching its tracks first.
    pub fn download_album_by_id(&mut self, album: &Album, cx: &mut Context<Self>) {
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&album.id)) else {
            return;
        };
        let id = album.id.clone();
        Toasts::post(
            About::Set {
                name: album.name.clone().into(),
                target: Target::Album(id.text().into()),
            }
            .started(),
            cx,
        );
        let request = self.io.spawn({
            let id = id.clone();
            async move { catalog.album(id.as_str()).await }
        });
        let task = cx.spawn(async move |this, cx| {
            let loaded = join(request).await;
            this.update(cx, |this, cx| {
                this.fetching.remove(&id);
                match loaded {
                    Ok(detail) => {
                        let (id, set) = album_set((*detail).clone());
                        this.download_set(Collection::Album, id, set, cx);
                    }
                    Err(error) => this.failed_to_fetch(&error, cx),
                }
            })
            .ok();
        });
        self.fetching.insert(album.id.clone(), task);
    }

    /// Downloads a playlist named from a menu or its page. The first page of its tracks starts
    /// downloading as soon as it arrives, and every later page joins the download as it comes,
    /// so a long playlist does not wait for all of them.
    pub fn download_playlist_by_id(&mut self, playlist: &Playlist, cx: &mut Context<Self>) {
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&playlist.id)) else {
            return;
        };
        let id = playlist.id.clone();
        Toasts::post(
            About::Set {
                name: playlist.name.clone().into(),
                target: Target::Playlist(id.text().into()),
            }
            .started(),
            cx,
        );
        let io = self.io.clone();
        let task = cx.spawn(async move |this, cx| {
            let first = io.spawn({
                let (catalog, id) = (catalog.clone(), id.clone());
                async move { catalog.playlist(id.as_str()).await }
            });
            let first = join(first).await;
            let mut next = this
                .update(cx, |this, cx| match first {
                    Ok(detail) => {
                        let mut detail = (*detail).clone();
                        let next = detail.continuation.take();
                        let (id, set) = playlist_set(detail);
                        this.download_set(Collection::Playlist, id, set, cx);
                        next
                    }
                    Err(error) => {
                        this.failed_to_fetch(&error, cx);
                        None
                    }
                })
                .ok()
                .flatten();
            while let Some(continuation) = next {
                let page = io.spawn({
                    let catalog = catalog.clone();
                    async move { catalog.playlist_continuation(&continuation).await }
                });
                let page = join(page).await;
                next = this
                    .update(cx, |this, cx| match page {
                        Ok((tracks, more)) => this
                            .extend_set(Collection::Playlist, &id, tracks, cx)
                            .then_some(more)
                            .flatten(),
                        Err(error) => {
                            log::warn!("downloads: cannot list more of playlist {id}: {error:#}");
                            None
                        }
                    })
                    .ok()
                    .flatten();
            }
            this.update(cx, |this, _| this.fetching.remove(&id)).ok();
        });
        self.fetching.insert(playlist.id.clone(), task);
    }

    /// Removes the downloads of tracks, and takes them out of any downloaded album or playlist
    /// that held them. A set left with no tracks stops being downloaded.
    pub fn remove_tracks(&mut self, ids: &[String], cx: &mut Context<Self>) {
        let Some(provider) = self.provider else {
            return;
        };
        let gone: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let mut kept = Vec::new();
        let mut emptied = Vec::new();
        for ((kind, id), set) in &mut self.sets {
            let before = set.tracks.len();
            set.tracks
                .retain(|track| !track.provider_id().is_some_and(|id| gone.contains(id)));
            match (set.tracks.len() == before, set.tracks.is_empty()) {
                (true, _) => {}
                (false, true) => emptied.push((*kind, id.clone())),
                (false, false) => kept.push((*kind, id.clone(), set.clone())),
            }
        }
        for key in &emptied {
            self.sets.remove(key);
        }
        self.drop_tracks(provider, ids, cx);
        self.write(move |store| {
            for (kind, id, set) in &kept {
                store.keep_set(provider, *kind, id.as_str(), set)?;
            }
            for (kind, id) in &emptied {
                store.forget_set(provider, *kind, id.as_str())?;
            }
            Ok(())
        });
        cx.emit(DownloadsChanged);
        cx.notify();
    }

    /// Removes a downloaded album or playlist, and every track of it nothing else keeps.
    pub fn remove_set(&mut self, kind: Collection, id: &ItemId, cx: &mut Context<Self>) {
        let Some(provider) = self.provider else {
            return;
        };
        let key = (kind, id.clone());
        let Some(set) = self.sets.remove(&key) else {
            return;
        };
        let held = self.held_by_sets();
        let gone: Vec<String> = set
            .tracks
            .iter()
            .filter_map(|track| track.provider_id().map(str::to_owned))
            .filter(|id| !held.contains(id))
            .filter(|id| !self.tracks.get(id).is_some_and(|entry| entry.single))
            .collect();
        self.drop_tracks(provider, &gone, cx);
        let id = id.to_string();
        self.write(move |store| store.forget_set(provider, kind, &id));
        cx.emit(DownloadsChanged);
        cx.notify();
    }

    /// Removes every download of every provider, files and lists alike. The ones under way are
    /// removed again as they end.
    pub fn remove_all(&mut self, cx: &mut Context<Self>) {
        self.tracks.clear();
        self.songs.clear();
        self.sets.clear();
        self.queue.clear();
        for (_, run) in self.running.drain() {
            self.abandoned.insert(run.serial, run.task);
        }
        self.failed.clear();
        self.stalled.clear();
        self.fetching.clear();
        self.playback
            .update(cx, |playback, cx| playback.remove_downloads(cx));
        self.write(|store| store.forget_everything());
        cx.emit(DownloadsChanged);
        cx.notify();
    }

    /// The ids of the downloaded playlists.
    fn playlists(&self) -> Vec<ItemId> {
        self.sets
            .keys()
            .filter(|(kind, _)| *kind == Collection::Playlist)
            .map(|(_, id)| id.clone())
            .collect()
    }

    /// Lists every downloaded playlist again unless that happened within `SYNC_EVERY`, and
    /// carries on with any listing a lost connection left owed.
    fn sync_due(&mut self, cx: &mut Context<Self>) {
        match self.synced_at {
            Some(at) if at.elapsed() < SYNC_EVERY => self.sync(cx),
            _ => self.sync_all(cx),
        }
    }

    /// Lists every downloaded playlist again and quietly downloads the tracks added to it since.
    /// Nothing happens until the account is signed in and the list is read from disk.
    fn sync_all(&mut self, cx: &mut Context<Self>) {
        let playlists = self.playlists();
        let signed_in = matches!(self.session.read(cx).state(), SessionState::SignedIn(_));
        if playlists.is_empty() || !signed_in {
            return;
        }
        self.synced_at = Some(Instant::now());
        self.owe(playlists);
        self.sync(cx);
    }

    /// Lists those of `playlists` that are downloaded again once changes stop coming for
    /// `SYNC_SETTLE`.
    fn sync_soon(&mut self, playlists: impl IntoIterator<Item = ItemId>, cx: &mut Context<Self>) {
        let playlists: Vec<ItemId> = playlists
            .into_iter()
            .filter(|id| self.sets.contains_key(&(Collection::Playlist, id.clone())))
            .collect();
        if playlists.is_empty() {
            return;
        }
        self.owe(playlists);
        self.settling = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SYNC_SETTLE).await;
            this.update(cx, |this, cx| {
                this.settling = None;
                this.sync(cx);
            })
            .ok();
        }));
    }

    fn owe(&mut self, playlists: Vec<ItemId>) {
        for id in playlists {
            if !self.owed.contains(&id) {
                self.owed.push_back(id);
            }
        }
    }

    /// Starts listing the owed playlists one at a time, unless that is under way already or
    /// still settling.
    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.syncing.is_some() || self.settling.is_some() || self.owed.is_empty() {
            return;
        }
        let io = self.io.clone();
        self.syncing = Some(cx.spawn(async move |this, cx| {
            while let Some((id, catalog)) = this
                .update(cx, |this, cx| this.next_owed(cx))
                .ok()
                .flatten()
            {
                let listed = join(io.spawn({
                    let id = id.clone();
                    async move { list_whole(&catalog, id.as_str()).await }
                }))
                .await;
                let applied = this.update(cx, |this, cx| match listed {
                    Ok(detail) => this.catch_up(detail, cx),
                    Err(error) => {
                        log::warn!("downloads: cannot list playlist {id} again: {error:#}");
                        crate::noted(&error, cx);
                        if music::trouble::offline(&format!("{error:#}")) {
                            this.owed.push_front(id);
                        }
                    }
                });
                if applied.is_err() {
                    return;
                }
            }
        }));
    }

    /// The next owed playlist that is still downloaded, with the catalog to list it from. When
    /// none is left the sync ends in the same update, so a playlist owed later starts a new one.
    /// A playlist whose first listing is still running is skipped, since that one is fresh. The
    /// rest stay owed while the network is gone or the account is not signed in yet.
    fn next_owed(&mut self, cx: &mut Context<Self>) -> Option<(ItemId, Arc<CatalogSource>)> {
        while !Network::lost(cx) {
            let Some(id) = self.owed.pop_front() else {
                break;
            };
            if !self.sets.contains_key(&(Collection::Playlist, id.clone()))
                || self.fetching.contains_key(&id)
            {
                continue;
            }
            let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
                self.owed.push_front(id);
                break;
            };
            return Some((id, catalog));
        }
        self.syncing = None;
        None
    }

    /// Brings a downloaded playlist in line with a fresh listing of it. Tracks added since join
    /// the download with no toast, and tracks taken out lose their download unless a song pick
    /// or another set keeps them. A listing with no tracks changes nothing, since a provider
    /// that answers so has more likely failed than seen the playlist emptied.
    fn catch_up(&mut self, detail: PlaylistDetail, cx: &mut Context<Self>) {
        let Some(provider) = self.provider else {
            return;
        };
        let (id, fresh) = playlist_set(detail);
        if self.fetching.contains_key(&id) {
            return;
        }
        let key = (Collection::Playlist, id.clone());
        let Some(set) = self.sets.get(&key) else {
            return;
        };
        if fresh.tracks.is_empty() || same(set, &fresh) {
            return;
        }
        let Some(kept) = self.sets.insert(key, fresh.clone()) else {
            return;
        };
        let held = self.held_by_sets();
        let gone: Vec<String> = kept
            .tracks
            .iter()
            .filter_map(|track| track.provider_id().map(str::to_owned))
            .filter(|id| !held.contains(id))
            .filter(|id| !self.tracks.get(id).is_some_and(|entry| entry.single))
            .collect();
        let added: Vec<Track> = fresh
            .tracks
            .iter()
            .filter(|track| downloadable(track))
            .filter(|track| {
                track
                    .provider_id()
                    .is_some_and(|id| !self.tracks.contains_key(id))
            })
            .cloned()
            .collect();
        for track in &added {
            self.enlist(track, false);
        }
        if !added.is_empty() || !gone.is_empty() {
            log::info!(
                "downloads: playlist {id} gained {} tracks and lost {}",
                added.len(),
                gone.len()
            );
        }
        self.drop_tracks(provider, &gone, cx);
        self.persist(provider, Some((Collection::Playlist, id, fresh)), added);
        self.pump(cx);
        cx.emit(DownloadsChanged);
        cx.notify();
    }

    /// Downloads an album or playlist.
    fn download_set(&mut self, kind: Collection, id: ItemId, set: Set, cx: &mut Context<Self>) {
        let Some(provider) = self.provider else {
            return;
        };
        let tracks: Vec<Track> = set
            .tracks
            .iter()
            .filter(|track| downloadable(track))
            .cloned()
            .collect();
        for track in &tracks {
            self.enlist(track, false);
        }
        self.sets.insert((kind, id.clone()), set.clone());
        self.persist(provider, Some((kind, id, set)), tracks);
        self.pump(cx);
        cx.emit(DownloadsChanged);
        cx.notify();
    }

    /// Adds a later page of tracks to an album or playlist already downloading. Says whether the
    /// set is still there to take them, since one cancelled meanwhile wants no more pages.
    fn extend_set(
        &mut self,
        kind: Collection,
        id: &ItemId,
        tracks: Vec<Track>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(provider) = self.provider else {
            return false;
        };
        let Some(set) = self.sets.get_mut(&(kind, id.to_owned())) else {
            return false;
        };
        set.tracks.extend(tracks.iter().cloned());
        let set = set.clone();
        let tracks: Vec<Track> = tracks.into_iter().filter(downloadable).collect();
        for track in &tracks {
            self.enlist(track, false);
        }
        self.persist(provider, Some((kind, id.to_owned(), set)), tracks);
        self.pump(cx);
        cx.emit(DownloadsChanged);
        cx.notify();
        true
    }

    /// Puts a track on the list and in the line, unless it is there already.
    fn enlist(&mut self, track: &Track, single: bool) {
        let Some(id) = track.provider_id().map(str::to_owned) else {
            return;
        };
        match self.tracks.get_mut(&id) {
            Some(entry) => {
                entry.single |= single;
                if !entry.done && self.failed.remove(&id) {
                    self.queue.push_back(id);
                }
            }
            None => {
                self.tracks.insert(
                    id.clone(),
                    Entry {
                        single,
                        done: false,
                    },
                );
                self.queue.push_back(id);
            }
        }
    }

    /// Writes new entries and, for a whole album or playlist, the set itself.
    fn persist(
        &mut self,
        provider: &'static str,
        set: Option<(Collection, ItemId, Set)>,
        tracks: Vec<Track>,
    ) {
        let rows: Vec<(String, bool)> = tracks
            .into_iter()
            .filter_map(|track| {
                let id = track.provider_id()?.to_owned();
                let entry = self.tracks.get(&id)?;
                Some((id, entry.single))
            })
            .collect();
        self.write(move |store| {
            if let Some((kind, id, set)) = &set {
                store.keep_set(provider, *kind, id.as_str(), set)?;
            }
            store.enlist(provider, &rows)
        });
    }

    /// The interval the provider wants between starting downloads, zero when it takes bursts.
    fn download_gap(&self, cx: &App) -> Duration {
        self.session
            .read(cx)
            .features_of(Shelf::Streaming)
            .get::<DownloadGap>()
            .map_or(Duration::ZERO, |gap| gap.0)
    }

    /// Starts the next downloads in line, as many as may run at once, while there is an engine
    /// to fetch through, a network to fetch from, and the engine can download at all. Soloist
    /// cannot, so what waits stays queued while it plays.
    fn pump(&mut self, cx: &mut Context<Self>) {
        if Network::lost(cx) || self.provider.is_none() || !self.session.read(cx).downloads() {
            return;
        }
        if let Some(until) = self.resting.filter(|until| *until > Instant::now()) {
            return self.wake_at(until, cx);
        }
        // A provider that refuses bursts gets its downloads one at a time.
        let gap = self.pace.unwrap_or_else(|| self.download_gap(cx));
        let at_once = match gap.is_zero() {
            true => AT_ONCE,
            false => 1,
        };
        while self.running.len() < at_once && (gap.is_zero() || self.abandoned.is_empty()) {
            let Some(id) = self.queue.pop_front() else {
                return;
            };
            if self.tracks.get(&id).is_none_or(|entry| entry.done) {
                continue;
            }
            let progress = Fraction::default();
            let Some(download) = self.playback.read(cx).download(&id, progress.clone()) else {
                self.queue.push_front(id);
                return;
            };
            let request = self.io.spawn(download);
            let serial = self.serial;
            self.serial += 1;
            let task = cx.spawn({
                let id = id.clone();
                async move |this, cx| {
                    let fetched = join(request).await;
                    this.update(cx, |this, cx| this.finished(id, serial, fetched, cx))
                        .ok();
                }
            });
            self.running.insert(
                id,
                Running {
                    serial,
                    progress,
                    task,
                },
            );
            if !gap.is_zero() {
                self.resting = Some(Instant::now() + gap);
            }
            self.tick(cx);
            cx.notify();
        }
    }

    /// Keeps the views that show progress redrawing while a download runs, and stops once none
    /// does.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticker.is_some() {
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let going = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        let going = !this.running.is_empty() || this.paused().is_some();
                        if !going {
                            this.ticker = None;
                        }
                        going
                    })
                    .unwrap_or(false);
                if !going {
                    return;
                }
            }
        }));
    }

    /// Settles download `serial` of track `id`. One that was removed while it ran has its file
    /// removed again, unless the track was asked for anew in the meantime.
    fn finished(&mut self, id: String, serial: u64, fetched: Result<()>, cx: &mut Context<Self>) {
        if self.abandoned.remove(&serial).is_some() {
            if fetched.is_ok() && !self.tracks.contains_key(&id) {
                self.playback.read(cx).discard(&id);
            }
            self.pump(cx);
            return;
        }
        if self.running.get(&id).is_none_or(|run| run.serial != serial) {
            return;
        }
        self.running.remove(&id);
        let initial_gap = self.download_gap(cx);
        match fetched {
            Ok(()) => {
                self.refusals = 0;
                if !initial_gap.is_zero() {
                    self.successes += 1;
                    if self.successes == SPEED_UP_AFTER {
                        let gap = self.pace.unwrap_or(initial_gap);
                        self.pace = Some((gap * 3 / 4).max(initial_gap));
                        self.successes = 0;
                    }
                }
                self.finished_at.push_back(Instant::now());
                if self.finished_at.len() > PACE_WINDOW {
                    self.finished_at.pop_front();
                }
                self.songs.remove(&id);
                if let Some(entry) = self.tracks.get_mut(&id)
                    && let Some(provider) = self.provider
                {
                    entry.done = true;
                    let done = id.clone();
                    self.write(move |store| store.done(provider, &done));
                    cx.emit(DownloadsChanged);
                }
            }
            Err(error) if error.downcast_ref::<music::Throttled>().is_some() => {
                self.refusals = self.refusals.saturating_add(1);
                let wait = rest(self.refusals);
                self.successes = 0;
                if !initial_gap.is_zero() {
                    let gap = self.pace.unwrap_or(initial_gap);
                    self.pace = Some((gap * 2).clamp(initial_gap, initial_gap * 4));
                }
                log::warn!(
                    "downloads: the provider is throttling {id}, retrying after a {}s rest",
                    wait.as_secs()
                );
                self.resting = Some(Instant::now() + wait);
                self.tick(cx);
                // The track goes to the back of the line, so one the provider keeps refusing
                // cannot hold up every other download behind it.
                if self.tracks.contains_key(&id) {
                    self.queue.push_back(id);
                }
            }
            Err(error) => {
                self.successes = 0;
                let reason = format!("{error:#}");
                log::warn!("downloads: cannot download {id}: {reason}");
                crate::noted(&error, cx);
                if self.tracks.contains_key(&id) {
                    match music::trouble::offline(&reason) {
                        true => self.stalled.insert(id),
                        false => self.failed.insert(id),
                    };
                }
            }
        }
        self.pump(cx);
        cx.notify();
    }

    /// Starts the queue again at `at`, unless something already will.
    fn wake_at(&mut self, at: Instant, cx: &mut Context<Self>) {
        if self.wake.is_some() {
            return;
        }
        self.wake = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(at.saturating_duration_since(Instant::now()))
                .await;
            this.update(cx, |this, cx| {
                this.wake = None;
                this.pump(cx);
            })
            .ok();
        }));
    }

    /// Says the tracks of an album or playlist could not be listed.
    fn failed_to_fetch(&mut self, error: &anyhow::Error, cx: &mut Context<Self>) {
        log::warn!("downloads: cannot list the tracks to download: {error:#}");
        crate::noted(error, cx);
        Toasts::post(Toast::new(Outcome::Failed, "toast-download-failed"), cx);
    }

    /// Cancels the download of a song the listener stopped from the list of running downloads.
    pub fn cancel_song(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(track) = self.songs.remove(id) else {
            return;
        };
        self.remove_tracks(&[id.to_owned()], cx);
        Toasts::post(
            About::Song {
                name: track.name.into(),
                target: Target::Song(id.to_owned().into()),
            }
            .cancelled(),
            cx,
        );
    }

    /// Cancels the download of an album or playlist the listener stopped from the list of running
    /// downloads, removing its tracks, and puts up a toast that says so.
    pub fn cancel_set(&mut self, kind: Collection, id: &ItemId, cx: &mut Context<Self>) {
        let Some(set) = self.sets.get(&(kind, id.clone())) else {
            return;
        };
        let about = About::of(&set.head);
        self.fetching.remove(id);
        self.remove_set(kind, id, cx);
        Toasts::post(about.cancelled(), cx);
    }

    /// Cancels every album, playlist and song still downloading, along with the albums and
    /// playlists whose tracks are still being listed, and puts up one toast with how many tracks
    /// it stopped.
    pub fn cancel_all(&mut self, cx: &mut Context<Self>) {
        let stopped = self.remaining().map_or(0, |remaining| remaining.songs);
        let sets: Vec<(Collection, ItemId)> =
            self.active_sets().map(|(key, _)| key.clone()).collect();
        let songs: Vec<String> = self
            .songs
            .keys()
            .filter(|id| self.on_its_way(id))
            .cloned()
            .collect();
        self.fetching.clear();
        for (kind, id) in sets {
            self.remove_set(kind, &id, cx);
        }
        for id in &songs {
            self.songs.remove(id);
        }
        self.remove_tracks(&songs, cx);
        if stopped > 0 {
            Toasts::post(About::Songs(stopped).cancelled(), cx);
        }
    }

    /// Takes tracks off the list and removes their audio. A download of one still under way is
    /// left to end, and its file is removed when it does. Its place in line goes to the next
    /// track at once.
    fn drop_tracks(&mut self, provider: &'static str, ids: &[String], cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let playback = self.playback.read(cx);
        for id in ids {
            self.tracks.remove(id);
            self.songs.remove(id);
            if let Some(run) = self.running.remove(id) {
                self.abandoned.insert(run.serial, run.task);
            }
            self.failed.remove(id);
            self.stalled.remove(id);
            playback.discard(id);
        }
        self.queue.retain(|id| !ids.contains(id));
        let ids = ids.to_vec();
        self.write(move |store| store.forget(provider, &ids));
        self.pump(cx);
    }

    /// Every track a downloaded set holds.
    fn held_by_sets(&self) -> HashSet<String> {
        self.sets
            .values()
            .flat_map(|set| {
                set.tracks
                    .iter()
                    .filter_map(|track| track.provider_id().map(str::to_owned))
            })
            .collect()
    }

    /// Puts the downloads the lost connection stopped back at the front of the line, and starts
    /// it again.
    fn resume(&mut self, cx: &mut Context<Self>) {
        for id in self.stalled.drain() {
            self.queue.push_front(id);
        }
        self.pump(cx);
        cx.notify();
    }

    /// Stops the downloads under way and puts them back in the queue, which waits for the account
    /// to sign in again.
    fn halt(&mut self, cx: &mut Context<Self>) {
        self.running.clear();
        self.ticker = None;
        self.requeue();
        cx.notify();
    }

    /// Puts every track not yet in back in line, as after a sign-in.
    fn requeue(&mut self) {
        self.stalled.clear();
        self.queue = self
            .tracks
            .iter()
            .filter(|(id, entry)| !entry.done && !self.running.contains_key(*id))
            .map(|(id, _)| id.clone())
            .collect();
    }

    /// Reads the lists of `provider` from disk, unless they are the ones already up.
    fn adopt(&mut self, provider: Option<&'static str>, cx: &mut Context<Self>) {
        if self.provider == provider {
            return;
        }
        self.clear(cx);
        let Some(provider) = provider else {
            return;
        };
        self.provider = Some(provider);
        let store = self.store.clone();
        let request = self.io.spawn_blocking(move || store.restore(provider));
        self.restore = Some(cx.spawn(async move |this, cx| {
            let restored = join(request).await;
            this.update(cx, |this, cx| {
                if this.provider != Some(provider) {
                    return;
                }
                match restored {
                    Ok(Restored { tracks, sets }) => {
                        for (id, single, done) in tracks {
                            if !done && !this.queue.contains(&id) {
                                this.queue.push_back(id.clone());
                            }
                            this.tracks.entry(id).or_insert(Entry { single, done });
                        }
                        for (kind, id, set) in sets {
                            this.sets.entry((kind, id)).or_insert(set);
                        }
                    }
                    Err(error) => log::warn!("downloads: cannot read the list: {error:#}"),
                }
                this.unsealed = this
                    .session
                    .read(cx)
                    .features_of(Shelf::Streaming)
                    .has::<PlainDownloads>();
                this.unseal(cx);
                this.pump(cx);
                this.sync_due(cx);
                cx.emit(DownloadsChanged);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Forgets the lists of the provider that was up. The names of songs picked one by one stay,
    /// since the list read when that provider is back names only their ids.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.provider = None;
        self.tracks.clear();
        self.sets.clear();
        self.queue.clear();
        self.running.clear();
        self.abandoned.clear();
        self.ticker = None;
        self.resting = None;
        self.refusals = 0;
        self.pace = None;
        self.successes = 0;
        self.wake = None;
        self.failed.clear();
        self.stalled.clear();
        self.fetching.clear();
        self.restore = None;
        self.unsealing = None;
        self.unsealed = false;
        self.owed.clear();
        self.syncing = None;
        self.settling = None;
        self.synced_at = None;
        cx.emit(DownloadsChanged);
        cx.notify();
    }

    /// Starts the pass that rewrites the finished downloads still sealed as plain files, when
    /// one is owed and an engine is up to run it.
    fn unseal(&mut self, cx: &mut Context<Self>) {
        if !self.unsealed || self.unsealing.is_some() {
            return;
        }
        let ids = self
            .tracks
            .iter()
            .filter(|(_, entry)| entry.done)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        if ids.is_empty() {
            self.unsealed = false;
            return;
        }
        let Some(pass) = self.playback.read(cx).unseal(ids) else {
            return;
        };
        self.unsealed = false;
        let request = self.io.spawn(async move {
            pass.await;
            anyhow::Ok(())
        });
        self.unsealing = Some(cx.spawn(async move |this, cx| {
            join(request).await.ok();
            this.update(cx, |this, _| this.unsealing = None).ok();
        }));
    }

    /// Runs one write on a blocking thread and logs what went wrong. The lists in memory are
    /// already right, so nothing waits on it.
    fn write(&self, edit: impl FnOnce(&Store) -> Result<()> + Send + 'static) {
        let store = self.store.clone();
        self.io.spawn_blocking(move || {
            if let Err(error) = edit(&store) {
                log::warn!("downloads: cannot save the list: {error:#}");
            }
        });
    }
}

/// Whether a track is downloaded, for code with no handle on the [`Downloads`] entity.
pub fn downloaded(id: &str, cx: &App) -> bool {
    cx.try_global::<crate::Sonora>()
        .is_some_and(|sonora| sonora.downloads.read(cx).has(id))
}

/// Whether a track can be downloaded at all. It has to play and be a song of the streaming
/// provider rather than a file on disk or a station.
fn downloadable(track: &Track) -> bool {
    track.playable && track.provider_id().is_some()
}

/// What was downloaded from one provider, as read back from disk.
struct Restored {
    tracks: Vec<(String, bool, bool)>,
    sets: Vec<(Collection, ItemId, Set)>,
}

#[derive(Clone)]
struct Store {
    database: Database,
}

impl Store {
    fn open(&self) -> Result<Connection> {
        self.database
            .open()
            .context("cannot open the downloads list")
    }

    fn restore(&self, provider: &str) -> Result<Restored> {
        let connection = self.open()?;
        let mut statement = connection.prepare(
            "SELECT track_id, single, done FROM downloads WHERE provider = ? ORDER BY added_at",
        )?;
        let tracks = statement
            .query_map(params![provider], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            })?
            .filter_map(Result::ok)
            .collect();
        let mut statement = connection.prepare(
            "SELECT kind, set_id, value FROM downloaded_sets WHERE provider = ? ORDER BY added_at",
        )?;
        let sets = statement
            .query_map(params![provider], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .filter_map(|row| {
                let (kind, id, value) = row.ok()?;
                let kind = match kind.as_str() {
                    "album" => Collection::Album,
                    "playlist" => Collection::Playlist,
                    _ => return None,
                };
                let set = serde_json::from_str::<Set>(&value)
                    .inspect_err(|error| {
                        log::warn!(
                            "downloads: cannot restore {provider} download set {id}: {error}"
                        );
                    })
                    .ok()?;
                Some((kind, ItemId::provider(id), set))
            })
            .collect();
        Ok(Restored { tracks, sets })
    }

    fn enlist(&self, provider: &str, rows: &[(String, bool)]) -> Result<()> {
        let mut connection = self.open()?;
        let transaction = connection.transaction()?;
        let now = now();
        for (id, single) in rows {
            transaction.execute(
                "INSERT INTO downloads (provider, track_id, single, done, added_at)
                 VALUES (?1, ?2, ?3, 0, ?4)
                 ON CONFLICT (provider, track_id)
                 DO UPDATE SET single = single OR excluded.single",
                params![provider, id, single, now],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    fn done(&self, provider: &str, id: &str) -> Result<()> {
        self.open()?.execute(
            "UPDATE downloads SET done = 1 WHERE provider = ? AND track_id = ?",
            params![provider, id],
        )?;
        Ok(())
    }

    fn forget(&self, provider: &str, ids: &[String]) -> Result<()> {
        let connection = self.open()?;
        for id in ids {
            connection.execute(
                "DELETE FROM downloads WHERE provider = ? AND track_id = ?",
                params![provider, id],
            )?;
        }
        Ok(())
    }

    fn forget_everything(&self) -> Result<()> {
        self.open()?
            .execute_batch("DELETE FROM downloads; DELETE FROM downloaded_sets;")?;
        Ok(())
    }

    fn keep_set(&self, provider: &str, kind: Collection, id: &str, set: &Set) -> Result<()> {
        let value = serde_json::to_string(set)?;
        self.open()?.execute(
            "INSERT OR REPLACE INTO downloaded_sets (provider, kind, set_id, value, added_at)
             VALUES (?, ?, ?, ?, ?)",
            params![provider, kind_name(kind), id, value, now()],
        )?;
        Ok(())
    }

    fn forget_set(&self, provider: &str, kind: Collection, id: &str) -> Result<()> {
        self.open()?.execute(
            "DELETE FROM downloaded_sets WHERE provider = ? AND kind = ? AND set_id = ?",
            params![provider, kind_name(kind), id],
        )?;
        Ok(())
    }
}

fn kind_name(kind: Collection) -> &'static str {
    match kind {
        Collection::Album => "album",
        Collection::Playlist => "playlist",
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

/// How long the queue rests after `refusals` refusals in a row.
fn rest(refusals: u32) -> Duration {
    FIRST_REST
        .saturating_mul(1 << refusals.saturating_sub(1).min(8))
        .min(LONGEST_REST)
}

/// Lists a playlist with every page of its tracks.
async fn list_whole(catalog: &CatalogSource, id: &str) -> Result<PlaylistDetail> {
    let mut detail = Arc::unwrap_or_clone(catalog.playlist(id).await?);
    let mut next = detail.continuation.take();
    while let Some(continuation) = next {
        let (tracks, more) = catalog.playlist_continuation(&continuation).await?;
        detail.tracks.extend(tracks);
        next = more;
    }
    Ok(detail)
}

/// Whether two copies of a set would be kept the same, which spares a sync that found
/// nothing new the write.
/// Whether a fresh listing holds what the kept set already stores. A playlist's revision is never
/// stored, so it is left out of the comparison.
fn same(kept: &Set, fresh: &Set) -> bool {
    let head = match (&kept.head, &fresh.head) {
        (Head::Album(kept), Head::Album(fresh)) => kept == fresh,
        (Head::Playlist(kept), Head::Playlist(fresh)) => {
            let kept = Playlist {
                revision: fresh.revision.clone(),
                ..kept.clone()
            };
            kept == *fresh
        }
        _ => false,
    };
    head && kept.tracks == fresh.tracks
}

fn album_set(detail: AlbumDetail) -> (ItemId, Set) {
    let id = detail.album.id.clone();
    let set = Set {
        head: Head::Album(detail.album),
        tracks: detail.tracks,
    };
    (id, set)
}

fn playlist_set(detail: PlaylistDetail) -> (ItemId, Set) {
    let id = detail.playlist.id.clone();
    let set = Set {
        head: Head::Playlist(detail.playlist),
        tracks: detail.tracks,
    };
    (id, set)
}
