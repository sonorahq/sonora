//! Songs kept for a phone without a network: the vault that played and downloaded songs lie in,
//! and the line of songs still to fetch. The rules and figures are the desktop app's own.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use music::features::{DownloadGap, Downloads as Offered};
use music::vault::{MASTER, Vault};
use music::{Arrival, Features, Fraction, PlaybackConfig, PlaybackFactory, Player, TrackId};
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use tokio::task::AbortHandle;

use crate::covers::Covers;
use crate::guard::{caught, lasting};
use crate::lyrics::Lyricist;
use crate::models::{Item, Track};
use crate::network::{Link, Network};
use crate::retiring::Retiring;
use crate::session::{Accounts, Signed};
use crate::{CoreError, Sonora, apple, borrowed, opened};
use art::Art;
use store::{Restored, Row, Store};

mod art;
mod store;
#[cfg(test)]
mod tests;

/// How many songs download at once from a service that takes bursts.
const AT_ONCE: usize = 2;
/// How long the line rests after a service refuses a download for asking too much. Each refusal in
/// a row doubles it.
const FIRST_REST: Duration = Duration::from_secs(15);
const LONGEST_REST: Duration = Duration::from_secs(60);
/// Downloads in a row that work before a gap that a refusal widened narrows again.
const SPEED_UP_AFTER: u8 = 8;
/// How many finished downloads the pace is read from, and how long it counts after the last.
const PACE_WINDOW: usize = 12;
const PACE_FRESH: Duration = Duration::from_secs(5 * 60);
/// How often a running download is reported.
const TICK: Duration = Duration::from_millis(250);
/// How often every downloaded playlist is listed again, so songs added to it download too.
const SYNC_EVERY: Duration = Duration::from_secs(60 * 60);
/// How long a change of the likes waits before the playlists are listed again.
const SYNC_SETTLE: Duration = Duration::from_secs(5);
/// How long to wait before a download that lost its connection goes again. The last one repeats.
const REACHING: [Duration; 4] = [
    Duration::from_secs(3),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];

/// How often the stream of one song may break off before the song counts as failed.
const BREAKS: u8 = 3;

const GIGABYTE: u64 = 1 << 30;
/// What the played songs may take at first and at most, in gigabytes.
const CACHE_START: u32 = 2;
const CACHE_MOST: u32 = 64;

/// The names the settings are kept under.
const WIFI_ONLY: &str = "wifi_only";
const CACHE_LIMIT: &str = "cache_gigabytes";
const KEEPS_PLAYED: &str = "keeps_played";

/// What a downloaded collection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum CollectionKind {
    Album,
    Playlist,
    /// The favorite songs of the account. There is one such collection, so its id says nothing.
    Favorites,
}

impl CollectionKind {
    fn name(self) -> &'static str {
        match self {
            Self::Album => "album",
            Self::Playlist => "playlist",
            Self::Favorites => "favorites",
        }
    }

    fn named(name: &str) -> Option<Self> {
        [Self::Album, Self::Playlist, Self::Favorites]
            .into_iter()
            .find(|kind| kind.name() == name)
    }

    /// What a collection of this kind is found under.
    fn key(self, id: &str) -> Key {
        let id = match self {
            Self::Album | Self::Playlist => id,
            Self::Favorites => "",
        };
        (self, id.to_owned())
    }

    /// Whether songs come and go, so that it is listed again now and then.
    fn changes(self) -> bool {
        self != Self::Album
    }
}

/// Where a song, an album or a playlist stands on its way to being downloaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DownloadState {
    /// It waits its turn or for the network.
    Waiting,
    Running,
    Done,
    /// The last try did not work. Asking again or signing in again tries once more.
    Failed,
}

/// An album or a playlist that was downloaded, or a single song that is still on its way.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Downloaded {
    pub item: Item,
    pub state: DownloadState,
    /// How many of its songs are in, and how many there are to download.
    pub done: u32,
    pub total: u32,
    /// How much of it has arrived, from 0 to 1.
    pub share: f32,
}

/// Why nothing downloads although songs wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DownloadPause {
    /// There is no network, or the service cannot be reached.
    Offline,
    /// The network is paid for by the byte, and the listener wants Wi-Fi.
    Metered,
    /// The service asked for a rest of this many seconds.
    Resting { seconds: u32 },
}

/// Everything of one account that is still on its way.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct DownloadsLeft {
    pub songs: u32,
    pub share: f32,
    /// How long the rest should take, once a few songs have told the pace.
    pub seconds: Option<u32>,
    pub pause: Option<DownloadPause>,
}

/// Where a whole collection stands.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct CollectionDownload {
    pub state: DownloadState,
    /// How many of its songs are in, and how many there are to download.
    pub done: u32,
    pub total: u32,
    /// How much of it is in, from 0 to 1.
    pub share: f32,
}

/// What was downloaded from one account.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct DownloadList {
    /// The albums and playlists that are in, the latest first. The favorites are not among them, and
    /// `collection_download` tells where they stand.
    pub collections: Vec<Downloaded>,
    /// Every song that is in, the latest request first and its songs in their own order.
    pub songs: Vec<Track>,
}

/// What one account is still fetching.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct DownloadsUnderway {
    /// The albums, playlists and single songs on their way, with those songs that failed. The
    /// favorites are not among them, as in [`DownloadList`].
    pub active: Vec<Downloaded>,
    pub left: Option<DownloadsLeft>,
}

/// How songs are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DownloadSettings {
    pub wifi_only: bool,
    /// Whether songs that played are kept for the next time.
    pub keeps_played: bool,
    pub cache_gigabytes: u32,
}

/// What songs take on the phone, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DownloadUsage {
    pub played: u64,
    pub downloads: u64,
}

/// Hears of downloads from background threads.
#[uniffi::export(with_foreign)]
pub trait DownloadsListener: Send + Sync {
    /// Something was added, finished or removed, so everything read before is out of date.
    fn changed(&self);
    /// Only how far the running ones are is different.
    fn progressed(&self);
}

/// What is known of a collection besides its songs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Head {
    Album(music::Album),
    Playlist(music::Playlist),
    Favorites,
}

impl Head {
    fn cover(&self) -> Option<&str> {
        match self {
            Self::Album(album) => album.cover.as_deref(),
            Self::Playlist(playlist) => playlist.cover.as_deref(),
            Self::Favorites => None,
        }
    }
}

/// A collection that was downloaded whole, with its songs, so its page opens without a network.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Set {
    head: Head,
    tracks: Vec<music::Track>,
    /// Whether the service adds songs at the top of its playlists rather than at the end, where it
    /// says. Sorting by date needs it when the songs carry none.
    #[serde(default)]
    newest_first: Option<bool>,
}

impl Set {
    fn album(detail: music::AlbumDetail) -> Self {
        Self {
            head: Head::Album(detail.album),
            tracks: detail.tracks,
            newest_first: None,
        }
    }

    /// A playlist without a picture borrows the cover of its first song, as its page does.
    fn playlist(signed: &Signed, detail: music::PlaylistDetail) -> Self {
        let mut playlist = music::Playlist {
            revision: None,
            ..detail.playlist
        };
        if playlist.cover.is_none() {
            let song = detail
                .tracks
                .iter()
                .find_map(|track| track.cover.as_deref());
            playlist.cover = song.map(|cover| borrowed::large(&*signed.api, cover.to_owned()));
        }
        let newest_first = opened::arrival(signed).map(|arrival| arrival == Arrival::NewestFirst);
        Self {
            head: Head::Playlist(playlist),
            tracks: detail.tracks,
            newest_first,
        }
    }

    fn favorites(tracks: Vec<music::Track>) -> Self {
        Self {
            head: Head::Favorites,
            tracks,
            newest_first: None,
        }
    }

    /// The songs that can be downloaded, which are the only ones its progress counts.
    fn ids(&self) -> impl Iterator<Item = &str> + Clone {
        self.tracks
            .iter()
            .filter(|track| downloadable(track))
            .filter_map(|track| track.provider_id())
    }

    /// Runs every cover through `change`.
    fn covers(&mut self, change: impl Fn(&str) -> Option<String>) {
        match &mut self.head {
            Head::Album(album) => {
                for cover in [&mut album.cover, &mut album.cover_large] {
                    *cover = cover.take().and_then(|cover| change(&cover));
                }
            }
            Head::Playlist(playlist) => {
                playlist.cover = playlist.cover.take().and_then(|cover| change(&cover))
            }
            Head::Favorites => {}
        }
        for track in &mut self.tracks {
            recover(track, &change);
        }
    }
}

fn recover(track: &mut music::Track, change: impl Fn(&str) -> Option<String>) {
    track.cover = track
        .cover
        .take()
        .and_then(|cover| change(&cover))
        .map(Arc::from);
}

/// Whether a song can be downloaded at all.
fn downloadable(track: &music::Track) -> bool {
    track.playable && track.provider_id().is_some_and(|id| !id.is_empty())
}

/// Whether songs of an account can be downloaded. Apple's players stream for themselves, so there
/// is nothing the phone could keep.
fn offers(signed: &Signed) -> bool {
    offered(
        &signed.account.slug,
        &signed.features,
        signed.playback.as_ref(),
    )
}

/// The same for a session that is only being opened.
pub(crate) fn offered(slug: &str, features: &Features, playback: &dyn PlaybackFactory) -> bool {
    slug != apple::SLUG && features.has::<Offered>() && playback.downloads()
}

/// How long the line rests after `refusals` in a row.
fn rest(refusals: u32) -> Duration {
    FIRST_REST
        .saturating_mul(1 << refusals.saturating_sub(1).min(8))
        .min(LONGEST_REST)
}

/// A song that is downloaded or on its way.
struct Entry {
    track: music::Track,
    /// Whether it was asked for by itself, which keeps it when an album or playlist goes.
    single: bool,
    done: bool,
    /// Whether its cover and lyrics were fetched as well.
    dressed: bool,
    /// Which request brought it, and its place among the songs of that one.
    order: (u64, usize),
    /// How many times its stream broke off.
    breaks: u8,
}

struct Running {
    /// Tells this download from an earlier one of the same song that was removed meanwhile.
    serial: u64,
    progress: Fraction,
    task: AbortHandle,
}

/// An engine that only fetches. The one that plays is the player's own, which changes with the
/// queue's account.
struct Engine {
    factory: Arc<dyn PlaybackFactory>,
    player: Arc<Retiring<Box<dyn Player>>>,
    /// The quality it fetches at.
    ask: music::Ask,
}

type Key = (CollectionKind, String);

/// The downloads of one account.
struct Line {
    /// What the account's rows are stored under: its slug, and its server where it has one, since
    /// two servers may use one id for different songs.
    place: String,
    /// The session the line last fetched with.
    session: Weak<Signed>,
    tracks: HashMap<String, Entry>,
    sets: HashMap<Key, (Set, u64)>,
    orders: u64,
    queue: VecDeque<String>,
    running: HashMap<String, Running>,
    /// Downloads whose song was removed while they ran. A fetch cannot be stopped, so what it
    /// kept is removed at its end.
    abandoned: HashSet<u64>,
    engine: Option<Engine>,
    resting: Option<Instant>,
    /// When a sleeping line is looked at again.
    waking: Option<Instant>,
    refusals: u32,
    /// The gap between downloads for a service that does not take bursts, once it was changed.
    pace: Option<Duration>,
    successes: u8,
    finished_at: VecDeque<Instant>,
    failed: HashSet<String>,
    /// Songs whose download lost its connection. They go back in line when it returns.
    stalled: HashSet<String>,
    /// How many times in a row the connection was lost.
    losses: usize,
    /// Collections whose songs are still being listed, with the number of that listing. One taken
    /// out here was cancelled and adds nothing more.
    listing: HashMap<Key, u64>,
    synced_at: Option<Instant>,
    syncing: bool,
    /// Whether something changed while the playlists were listed, which calls for another round.
    sync_owed: bool,
}

impl Line {
    fn new(place: String, restored: Restored) -> Self {
        let mut line = Self {
            place,
            session: Weak::new(),
            tracks: HashMap::new(),
            sets: HashMap::new(),
            orders: 0,
            queue: VecDeque::new(),
            running: HashMap::new(),
            abandoned: HashSet::new(),
            engine: None,
            resting: None,
            waking: None,
            refusals: 0,
            pace: None,
            successes: 0,
            finished_at: VecDeque::new(),
            failed: HashSet::new(),
            stalled: HashSet::new(),
            losses: 0,
            listing: HashMap::new(),
            synced_at: None,
            syncing: false,
            sync_owed: false,
        };
        let mut asked = None;
        for (
            at,
            Row {
                track,
                single,
                done,
                dressed,
                added,
            },
        ) in restored.tracks.into_iter().enumerate()
        {
            let Some(id) = track.provider_id().map(str::to_owned) else {
                continue;
            };
            if !done {
                line.queue.push_back(id.clone());
            }
            if asked.replace(added) != Some(added) {
                line.next_order();
            }
            line.tracks.insert(
                id,
                Entry {
                    track,
                    single,
                    done,
                    dressed,
                    order: (line.orders, at),
                    breaks: 0,
                },
            );
        }
        for (kind, id, set) in restored.sets {
            let order = line.next_order();
            line.sets.insert((kind, id), (set, order));
        }
        line
    }

    fn next_order(&mut self) -> u64 {
        self.orders += 1;
        self.orders
    }

    fn state(&self, id: &str) -> Option<DownloadState> {
        let entry = self.tracks.get(id)?;
        Some(match () {
            () if entry.done => DownloadState::Done,
            () if self.running.contains_key(id) => DownloadState::Running,
            () if self.failed.contains(id) => DownloadState::Failed,
            () => DownloadState::Waiting,
        })
    }

    fn has(&self, id: &str) -> bool {
        self.tracks.get(id).is_some_and(|entry| entry.done)
    }

    fn on_its_way(&self, id: &str) -> bool {
        matches!(
            self.state(id),
            Some(DownloadState::Waiting | DownloadState::Running)
        )
    }

    /// The songs of `set` its progress counts, without those that failed.
    fn counted<'a>(&'a self, set: &'a Set) -> impl Iterator<Item = &'a str> + Clone {
        set.ids().filter(|id| !self.failed.contains(*id))
    }

    /// Where a collection stands. A song that failed is passed over, so the rest still finish it,
    /// and only a collection whose every song failed has failed.
    fn set_state(&self, set: &Set) -> DownloadState {
        let states: Vec<_> = self
            .counted(set)
            .map(|id| self.state(id).unwrap_or(DownloadState::Failed))
            .collect();
        if states.is_empty() && set.ids().next().is_some() {
            return DownloadState::Failed;
        }
        if states.iter().all(|state| *state == DownloadState::Done) {
            return DownloadState::Done;
        }
        [DownloadState::Running, DownloadState::Waiting]
            .into_iter()
            .find(|state| states.contains(state))
            .unwrap_or(DownloadState::Failed)
    }

    /// Where a collection stands and how much of it is in.
    fn standing(&self, set: &Set) -> CollectionDownload {
        let ids = self.counted(set);
        CollectionDownload {
            state: self.set_state(set),
            done: ids.clone().filter(|id| self.has(id)).count() as u32,
            total: ids.clone().count() as u32,
            share: self.share(ids),
        }
    }

    /// How much of `ids` has arrived, from 0 to 1.
    fn share<'a>(&self, ids: impl Iterator<Item = &'a str>) -> f32 {
        let (arrived, count) = ids.fold((0., 0usize), |(arrived, count), id| {
            let part = match self.has(id) {
                true => 1.,
                false => self
                    .running
                    .get(id)
                    .and_then(|run| run.progress.get())
                    .unwrap_or(0.),
            };
            (arrived + part, count + 1)
        });
        if count == 0 {
            0.
        } else {
            arrived / count as f32
        }
    }

    /// Puts a song on the list and in line unless it is there. One that failed goes again. `at` is
    /// its place in the request that `next_order` was called for.
    fn enlist(&mut self, track: &music::Track, single: bool, at: usize) {
        let Some(id) = track.provider_id().map(str::to_owned) else {
            return;
        };
        if let Some(entry) = self.tracks.get_mut(&id) {
            entry.single |= single;
            if !entry.done && self.failed.remove(&id) {
                self.queue.push_back(id);
            }
            return;
        }
        let order = (self.orders, at);
        let entry = Entry {
            track: track.clone(),
            single,
            done: false,
            dressed: false,
            order,
            breaks: 0,
        };
        self.tracks.insert(id.clone(), entry);
        self.queue.push_back(id);
    }

    /// Those of `tracks` that nothing keeps once the collection they were in is gone.
    fn unheld(&self, tracks: &[music::Track]) -> Vec<String> {
        let held: HashSet<&str> = self
            .sets
            .values()
            .flat_map(|(set, _)| set.tracks.iter().filter_map(|track| track.provider_id()))
            .collect();
        tracks
            .iter()
            .filter_map(|track| track.provider_id())
            .filter(|id| !held.contains(id))
            .filter(|id| self.tracks.get(*id).is_some_and(|entry| !entry.single))
            .map(str::to_owned)
            .collect()
    }

    /// Takes songs off the list. A download of one that still runs is left to end.
    fn drop_tracks(&mut self, ids: &[String]) {
        let gone: HashSet<&str> = ids.iter().map(String::as_str).collect();
        for id in ids {
            self.tracks.remove(id);
            if let Some(run) = self.running.remove(id) {
                self.abandoned.insert(run.serial);
            }
            self.failed.remove(id);
            self.stalled.remove(id);
        }
        self.queue.retain(|id| !gone.contains(id.as_str()));
    }

    /// Stops what runs and puts it back to the front of the line.
    fn halt(&mut self) {
        for (id, run) in self.running.drain() {
            run.task.abort();
            self.queue.push_front(id);
        }
        self.engine = None;
    }

    /// Puts the songs that lost their connection back to the front of the line.
    fn resume(&mut self) {
        for id in self.stalled.drain() {
            self.queue.push_front(id);
        }
    }

    /// Puts every song that failed back in line too.
    fn retry(&mut self) {
        self.resume();
        self.queue.extend(self.failed.drain());
    }

    /// Songs a minute over the latest downloads.
    fn songs_a_minute(&self) -> Option<f32> {
        let (first, last) = (self.finished_at.front()?, self.finished_at.back()?);
        let span = last.duration_since(*first).as_secs_f32();
        let told = self.finished_at.len() >= 3 && span > 0. && last.elapsed() <= PACE_FRESH;
        told.then(|| (self.finished_at.len() - 1) as f32 / span * 60.)
    }

    fn idle(&self) -> bool {
        self.running.is_empty() && self.abandoned.is_empty()
    }
}

struct State {
    settings: DownloadSettings,
    lines: HashMap<String, Line>,
    /// What had no cover or lyrics to fetch, which is not asked for again before the next launch.
    bare: HashSet<(String, String)>,
    dressing: bool,
    ticking: bool,
    serial: u64,
}

pub(crate) struct Downloads {
    runtime: Handle,
    accounts: Arc<Accounts>,
    covers: Arc<Covers>,
    lyricist: Arc<Lyricist>,
    network: Arc<Network>,
    vault: Arc<Vault>,
    store: Arc<Store>,
    art: Art,
    state: Mutex<State>,
    listener: Mutex<Option<Arc<dyn DownloadsListener>>>,
}

/// Opens the vault with the key in `folder`, which is made on the first launch. A key is never
/// replaced while there are downloads that only the old one opens.
fn open_vault(cache: PathBuf, folder: &Path, limit: u64) -> Vault {
    let vault = Vault::new(cache, folder.join("downloads"), limit);
    match master(&vault, &folder.join("vault.key")) {
        Ok(key) => vault.unlock(&key),
        Err(error) => {
            log::error!("downloads: the vault stays shut: {error:#}");
            vault.stay_locked();
        }
    }
    vault
}

fn master(vault: &Vault, file: &Path) -> Result<Vec<u8>> {
    match std::fs::read(file) {
        Ok(key) if key.len() == MASTER => return Ok(key),
        Ok(_) if vault.holds_downloads() => bail!("the key has the wrong length"),
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(error).context("cannot read the key");
        }
        Err(_) if vault.holds_downloads() => bail!("the key is gone"),
        _ => {}
    }
    let key = Vault::new_master()?;
    write_key(file, &key).context("cannot keep the key")?;
    Ok(key.to_vec())
}

/// Writes the key where only the app reads it, whole or not at all.
fn write_key(file: &Path, key: &[u8]) -> std::io::Result<()> {
    let fresh = file.with_extension("new");
    std::fs::remove_file(&fresh).ok();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.open(&fresh)?;
    out.write_all(key)?;
    out.sync_all()?;
    std::fs::rename(&fresh, file)
}

impl Downloads {
    /// Keeps what lasts in the folder `offline` and the played songs in `cache`.
    pub fn open(
        runtime: Handle,
        accounts: Arc<Accounts>,
        covers: Arc<Covers>,
        lyricist: Arc<Lyricist>,
        network: Arc<Network>,
        cache: &Path,
        offline: &Path,
    ) -> Arc<Self> {
        let store = Arc::new(Store::new(offline.join("downloads.sqlite")));
        let on = |flag| store.flag(flag).is_none_or(|value| value != 0);
        let settings = DownloadSettings {
            wifi_only: on(WIFI_ONLY),
            keeps_played: on(KEEPS_PLAYED),
            cache_gigabytes: store
                .flag(CACHE_LIMIT)
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(CACHE_START)
                .clamp(1, CACHE_MOST),
        };
        let vault = open_vault(
            cache.join("vault"),
            offline,
            u64::from(settings.cache_gigabytes) * GIGABYTE,
        );
        vault.set_caching(settings.keeps_played);
        let art = Art::new(offline.join("covers"), covers.clone(), store.clone());
        let state = State {
            settings,
            lines: HashMap::new(),
            bare: HashSet::new(),
            dressing: false,
            ticking: false,
            serial: 0,
        };
        let downloads = Arc::new(Self {
            runtime,
            accounts,
            covers,
            lyricist,
            network,
            vault: Arc::new(vault),
            store,
            art,
            state: Mutex::new(state),
            listener: Mutex::default(),
        });
        let watching = downloads.clone();
        downloads.runtime.spawn(async move {
            lasting("the watch over the downloads", || watching.clone().watch()).await
        });
        downloads
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn listener(&self) -> Option<Arc<dyn DownloadsListener>> {
        self.listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn changed(&self) {
        if let Some(listener) = self.listener() {
            listener.changed();
        }
    }

    /// Follows the accounts and the network for as long as the app runs.
    async fn watch(self: Arc<Self>) {
        let mut accounts = self.accounts.changes();
        let mut network = self.network.watch();
        loop {
            let link = *network.borrow_and_update();
            self.settle(link).await;
            tokio::select! {
                changed = accounts.changed() => if changed.is_err() { return },
                changed = network.changed() => if changed.is_err() { return },
                () = tokio::time::sleep(SYNC_EVERY) => {}
            }
        }
    }

    /// Brings the lines in step with the accounts there are and with the network.
    async fn settle(self: &Arc<Self>, link: Link) {
        let slugs: Vec<String> = self
            .accounts
            .accounts()
            .into_iter()
            .map(|account| account.slug)
            .collect();
        for slug in &slugs {
            self.restore(slug).await;
        }
        {
            let mut state = self.state();
            state.bare.clear();
            let flows = link.reachable && !(link.metered && state.settings.wifi_only);
            state.lines.retain(|slug, line| {
                let stays = slugs.contains(slug);
                if !stays || !flows {
                    line.halt();
                }
                stays
            });
            for (slug, line) in &mut state.lines {
                let Ok(signed) = self.accounts.signed(slug) else {
                    continue;
                };
                if !line
                    .session
                    .upgrade()
                    .is_some_and(|known| Arc::ptr_eq(&known, &signed))
                {
                    line.session = Arc::downgrade(&signed);
                    line.retry();
                }
                if flows {
                    line.losses = 0;
                    line.resume();
                }
            }
        }
        self.changed();
        for slug in &slugs {
            self.pump(slug);
            self.sync(slug, false);
        }
        self.dress();
    }

    /// Reads the list of an account from the disk unless that was done.
    async fn restore(&self, slug: &str) {
        let Ok(provider) = self.accounts.provider(slug) else {
            return;
        };
        let place = match provider.location() {
            Some(server) => format!("{slug}@{server}"),
            None => slug.to_owned(),
        };
        if self
            .state()
            .lines
            .get(slug)
            .is_some_and(|line| line.place == place)
        {
            return;
        }
        let answer = self.store.restore(place.clone());
        let restored = tokio::task::spawn_blocking(move || answer.recv()).await;
        let Ok(Ok(mut restored)) = restored else {
            return log::warn!("downloads: the list of {slug} is not there");
        };
        for row in &mut restored.tracks {
            recover(&mut row.track, |cover| self.dressed_as(slug, cover));
        }
        for (.., set) in &mut restored.sets {
            set.covers(|cover| self.dressed_as(slug, cover));
        }
        log::info!(
            "downloads: {} songs of {slug} are listed",
            restored.tracks.len()
        );
        let mut state = self.state();
        // Another restore may have ended meanwhile, and its line can already hold new requests.
        if state.lines.get(slug).is_none_or(|line| line.place != place) {
            state
                .lines
                .insert(slug.to_owned(), Line::new(place, restored));
        }
    }

    /// A stored cover as it is asked for. One whose sign-in is gone stays blank, which still finds
    /// its file.
    fn dressed_as(&self, slug: &str, cover: &str) -> Option<String> {
        Some(
            self.covers
                .signed(slug, cover)
                .unwrap_or_else(|| cover.to_owned()),
        )
    }

    /// Downloads songs picked one by one. Answers how many of them can be.
    pub fn download_tracks(self: &Arc<Self>, slug: &str, tracks: Vec<music::Track>) -> usize {
        let tracks: Vec<_> = tracks.into_iter().filter(downloadable).collect();
        match self.state().lines.get_mut(slug) {
            Some(line) => self.enlist(slug, line, &tracks, true),
            None => return 0,
        }
        self.pump(slug);
        self.changed();
        tracks.len()
    }

    /// Puts songs in line and on the disk's list.
    fn enlist(&self, slug: &str, line: &mut Line, tracks: &[music::Track], single: bool) {
        line.next_order();
        for (at, track) in tracks.iter().enumerate() {
            line.enlist(track, single, at);
        }
        let mut rows = tracks.to_vec();
        for track in &mut rows {
            recover(track, |cover| Some(self.covers.bare(slug, cover)));
        }
        self.store.enlist(
            line.place.clone(),
            rows.into_iter().map(|track| (track, single)).collect(),
        );
    }

    fn keep_set(&self, slug: &str, place: String, (kind, id): &Key, mut set: Set) {
        set.covers(|cover| Some(self.covers.bare(slug, cover)));
        self.store.keep_set(place, *kind, id.clone(), set);
    }

    /// Downloads a whole collection. The pages of a long playlist join as they come.
    pub async fn download_set(
        self: &Arc<Self>,
        slug: &str,
        kind: CollectionKind,
        id: &str,
    ) -> Result<()> {
        let signed = self.accounts.arrived(slug).await?;
        anyhow::ensure!(offers(&signed), "the service offers no downloads");
        let key = kind.key(id);
        let run = {
            let mut state = self.state();
            let State { lines, serial, .. } = &mut *state;
            let line = lines.get_mut(slug).context("the account is not ready")?;
            if line.listing.contains_key(&key) {
                return Ok(());
            }
            *serial += 1;
            line.listing.insert(key.clone(), *serial);
            *serial
        };
        let listed = caught(self.list(slug, &signed, &key, run)).await;
        if let Some(line) = self.state().lines.get_mut(slug)
            && line.listing.get(&key) == Some(&run)
        {
            line.listing.remove(&key);
        }
        self.changed();
        listed
    }

    async fn list(
        self: &Arc<Self>,
        slug: &str,
        signed: &Signed,
        key: &Key,
        run: u64,
    ) -> Result<()> {
        let (set, mut next) = match key.0 {
            CollectionKind::Album => (Set::album(signed.api.album(&key.1).await?), None),
            CollectionKind::Playlist => {
                let mut detail = signed.api.playlist(&key.1).await?;
                let next = detail.continuation.take();
                (Set::playlist(signed, detail), next)
            }
            CollectionKind::Favorites => (Set::favorites(signed.api.saved_tracks().await?), None),
        };
        self.put(slug, key, set, Some(run));
        while let Some(continuation) = next {
            let (tracks, more) = signed.api.playlist_continuation(&continuation).await?;
            let whole = match self
                .state()
                .lines
                .get(slug)
                .and_then(|line| line.sets.get(key))
            {
                Some((set, _)) => Set {
                    tracks: [set.tracks.clone(), tracks].concat(),
                    ..set.clone()
                },
                // It was removed while it was listed.
                None => return Ok(()),
            };
            self.put(slug, key, whole, Some(run));
            next = more;
        }
        Ok(())
    }

    /// Takes in a collection as it is now and puts its songs in line. What comes of a listing, whose
    /// number is `run`, is left out once that was cancelled.
    fn put(self: &Arc<Self>, slug: &str, key: &Key, set: Set, run: Option<u64>) {
        let tracks: Vec<_> = set
            .tracks
            .iter()
            .filter(|track| downloadable(track))
            .cloned()
            .collect();
        {
            let mut state = self.state();
            let Some(line) = state.lines.get_mut(slug) else {
                return;
            };
            if run.is_some() && line.listing.get(key) != run.as_ref() {
                return;
            }
            self.enlist(slug, line, &tracks, false);
            let order = line
                .sets
                .get(key)
                .map(|(_, order)| *order)
                .unwrap_or_else(|| line.next_order());
            line.sets.insert(key.clone(), (set.clone(), order));
            self.keep_set(slug, line.place.clone(), key, set);
        }
        self.pump(slug);
        self.dress();
        self.changed();
    }

    /// Removes songs, also from the albums and playlists that held them. One left without songs
    /// goes too.
    pub fn remove_tracks(self: &Arc<Self>, slug: &str, ids: &[String]) {
        {
            let mut state = self.state();
            let Some(line) = state.lines.get_mut(slug) else {
                return;
            };
            let place = line.place.clone();
            line.sets.retain(|key, (set, _)| {
                let before = set.tracks.len();
                set.tracks.retain(|track| {
                    !track
                        .provider_id()
                        .is_some_and(|id| ids.iter().any(|gone| gone == id))
                });
                if set.tracks.is_empty() {
                    self.store.forget_set(place.clone(), key.0, key.1.clone());
                } else if set.tracks.len() != before {
                    self.keep_set(slug, place.clone(), key, set.clone());
                }
                !set.tracks.is_empty()
            });
        }
        self.drop_tracks(slug, ids.to_vec());
        self.changed();
    }

    /// Removes a collection and every song of it that nothing else keeps.
    pub fn remove_set(self: &Arc<Self>, slug: &str, kind: CollectionKind, id: &str) {
        let key = kind.key(id);
        let gone = {
            let mut state = self.state();
            let Some(line) = state.lines.get_mut(slug) else {
                return;
            };
            line.listing.remove(&key);
            line.sets.remove(&key).map(|(set, _)| {
                self.store.forget_set(line.place.clone(), kind, key.1);
                line.unheld(&set.tracks)
            })
        };
        if let Some(gone) = gone {
            self.drop_tracks(slug, gone);
        }
        self.changed();
    }

    /// Takes songs off every list and removes what is kept of them.
    fn drop_tracks(self: &Arc<Self>, slug: &str, ids: Vec<String>) {
        {
            let mut state = self.state();
            let Some(line) = state.lines.get_mut(slug) else {
                return;
            };
            line.drop_tracks(&ids);
            self.store.forget(line.place.clone(), ids.clone());
        }
        let (this, account) = (self.clone(), slug.to_owned());
        self.runtime.spawn(async move {
            this.discard(&account, &ids).await;
            this.lyricist.release(&account, &ids).await;
            this.sweep().await;
        });
        self.pump(slug);
    }

    /// Removes the files of songs, which only an engine of their service can name.
    async fn discard(self: &Arc<Self>, slug: &str, ids: &[String]) {
        let running = self
            .state()
            .lines
            .get(slug)
            .and_then(|line| line.engine.as_ref().map(|engine| engine.player.clone()));
        let player = match running.map_or_else(|| self.engine(slug).map(|engine| engine.player), Ok)
        {
            Ok(player) => player,
            Err(error) => return log::warn!("downloads: cannot remove songs of {slug}: {error:#}"),
        };
        let ids: Vec<TrackId> = ids.iter().map(TrackId::from).collect();
        let removed =
            tokio::task::spawn_blocking(move || ids.iter().for_each(|id| player.discard(id))).await;
        if let Err(error) = removed {
            log::warn!("downloads: the songs are not removed: {error}");
        }
    }

    /// Removes the covers nothing needs any more.
    async fn sweep(self: &Arc<Self>) {
        let this = self.clone();
        let swept = tokio::task::spawn_blocking(move || {
            if let Ok(used) = this.store.covers_in_use().recv() {
                this.art.sweep(&used);
            }
        });
        swept.await.ok();
    }

    /// Removes every download of every account, those signed out among them.
    pub async fn remove_all(self: &Arc<Self>) {
        {
            let mut state = self.state();
            for line in state.lines.values_mut() {
                line.halt();
                *line = Line {
                    session: line.session.clone(),
                    ..Line::new(line.place.clone(), Restored::default())
                };
            }
        }
        self.store.forget_everything();
        self.changed();
        let vault = self.vault.clone();
        tokio::task::spawn_blocking(move || vault.forget_downloads())
            .await
            .ok();
        self.lyricist.release_all().await;
        self.sweep().await;
        self.changed();
    }

    /// Cancels whatever is still on its way. Answers how many songs that were.
    pub fn cancel_all(self: &Arc<Self>, slug: &str) -> usize {
        let (sets, songs, count) = {
            let mut state = self.state();
            let Some(line) = state.lines.get_mut(slug) else {
                return 0;
            };
            line.listing.clear();
            let line = &*line;
            let sets: Vec<Key> = line
                .sets
                .iter()
                .filter(|(_, (set, _))| {
                    matches!(
                        line.set_state(set),
                        DownloadState::Waiting | DownloadState::Running
                    )
                })
                .map(|(key, _)| key.clone())
                .collect();
            let left = line.tracks.iter().filter(|(id, _)| line.on_its_way(id));
            let songs: Vec<String> = left
                .clone()
                .filter(|(_, entry)| entry.single)
                .map(|(id, _)| id.clone())
                .collect();
            (sets, songs, left.count())
        };
        for (kind, id) in sets {
            self.remove_set(slug, kind, &id);
        }
        self.remove_tracks(slug, &songs);
        count
    }

    /// An engine of the account that fetches into the vault.
    fn engine(&self, slug: &str) -> Result<Engine> {
        let _inside = self.runtime.enter();
        let factory = self.accounts.playback(slug)?;
        let ask = self.accounts.settings.lasting(slug);
        let (player, _) = factory.start(PlaybackConfig {
            tuning: music::Tuning {
                normalisation: false,
                gapless: true,
                ask,
            },
            position_interval: Duration::from_secs(1),
            gain: 1.,
            equalizer: self.accounts.settings.equalizer(),
            meter: music::Meter::default(),
            analyzer: music::Analyzer::default(),
            vault: Some(self.vault.clone()),
        });
        Ok(Engine {
            factory,
            player: Arc::new(Retiring::new(player)),
            ask,
        })
    }

    /// Starts the next downloads in line, as many as may run at once.
    fn pump(self: &Arc<Self>, slug: &str) {
        let link = self.network.link();
        let Ok(signed) = self.accounts.signed(slug) else {
            return;
        };
        if !link.reachable || !signed.api.alive() || !offers(&signed) {
            return;
        }
        let mut state = self.state();
        if link.metered && state.settings.wifi_only {
            return;
        }
        let State {
            lines,
            serial,
            ticking,
            ..
        } = &mut *state;
        let Some(line) = lines.get_mut(slug) else {
            return;
        };
        if let Some(until) = line.resting.filter(|until| *until > Instant::now()) {
            return self.wake(slug, line, until);
        }
        // A service that refuses bursts gets its downloads one at a time.
        let least = signed
            .features
            .get::<DownloadGap>()
            .map_or(Duration::ZERO, |gap| gap.0);
        let gap = line.pace.unwrap_or(least);
        let ask = self.accounts.settings.lasting(slug);
        let at_once = if gap.is_zero() { AT_ONCE } else { 1 };
        while line.running.len() < at_once && (gap.is_zero() || line.abandoned.is_empty()) {
            let Some(id) = line.queue.pop_front() else {
                break;
            };
            if line.has(&id) || !line.tracks.contains_key(&id) || line.running.contains_key(&id) {
                continue;
            }
            // A changed quality waits until what runs at the old one is through.
            let fresh = line.engine.as_ref().is_some_and(|engine| {
                Arc::ptr_eq(&engine.factory, &signed.playback)
                    && (engine.ask == ask || !line.running.is_empty())
            });
            if !fresh {
                match self.engine(slug) {
                    Ok(engine) => line.engine = Some(engine),
                    Err(error) => {
                        log::warn!("downloads: no engine for {slug}: {error:#}");
                        line.queue.push_front(id);
                        break;
                    }
                }
            }
            let Some(engine) = &line.engine else { break };
            let progress = Fraction::default();
            let download = engine
                .player
                .download(&TrackId::from(&id), progress.clone());
            *serial += 1;
            let (this, account, song, run) = (self.clone(), slug.to_owned(), id.clone(), *serial);
            let task = self.runtime.spawn(async move {
                let fetched = caught(download).await;
                this.finished(&account, &song, run, fetched);
            });
            line.running.insert(
                id,
                Running {
                    serial: run,
                    progress,
                    task: task.abort_handle(),
                },
            );
            if !gap.is_zero() {
                line.resting = Some(Instant::now() + gap);
            }
        }
        if line.queue.is_empty() && line.idle() {
            line.engine = None;
        }
        if !line.running.is_empty() && !std::mem::replace(ticking, true) {
            let this = self.clone();
            self.runtime.spawn(async move { this.tick().await });
        }
    }

    /// Looks at a line again at `at`, unless that is arranged.
    fn wake(self: &Arc<Self>, slug: &str, line: &mut Line, at: Instant) {
        if line
            .waking
            .is_some_and(|due| due > Instant::now() && due <= at)
        {
            return;
        }
        line.waking = Some(at);
        let (this, slug) = (self.clone(), slug.to_owned());
        self.runtime.spawn(async move {
            tokio::time::sleep_until(at.into()).await;
            if let Some(line) = this.state().lines.get_mut(&slug) {
                line.waking = None;
                line.resume();
            }
            this.pump(&slug);
            this.changed();
        });
    }

    /// Reports the progress of running downloads until none is left.
    async fn tick(self: Arc<Self>) {
        loop {
            tokio::time::sleep(TICK).await;
            {
                let mut state = self.state();
                if state.lines.values().all(|line| line.running.is_empty()) {
                    state.ticking = false;
                    return;
                }
            }
            if let Some(listener) = self.listener() {
                listener.progressed();
            }
        }
    }

    /// Settles a download. One whose song was removed while it ran leaves a file to remove, unless
    /// the song was asked for anew.
    fn finished(self: &Arc<Self>, slug: &str, id: &str, serial: u64, fetched: Result<()>) {
        let least = self
            .accounts
            .signed(slug)
            .ok()
            .and_then(|signed| signed.features.get::<DownloadGap>())
            .map_or(Duration::ZERO, |gap| gap.0);
        {
            let mut state = self.state();
            let Some(line) = state.lines.get_mut(slug) else {
                return;
            };
            if line.abandoned.remove(&serial) {
                if fetched.is_ok() && !line.tracks.contains_key(id) {
                    let (this, account, id) = (self.clone(), slug.to_owned(), id.to_owned());
                    self.runtime
                        .spawn(async move { this.discard(&account, &[id]).await });
                }
            } else if line.running.get(id).is_some_and(|run| run.serial == serial) {
                line.running.remove(id);
                match fetched {
                    Ok(()) => self.landed(line, id, least),
                    Err(error) => self.missed(slug, line, id, least, &error),
                }
            } else {
                return;
            }
        }
        self.changed();
        self.pump(slug);
        self.dress();
    }

    fn landed(&self, line: &mut Line, id: &str, least: Duration) {
        line.refusals = 0;
        line.losses = 0;
        if !least.is_zero() {
            line.successes += 1;
            if line.successes == SPEED_UP_AFTER {
                line.pace = Some((line.pace.unwrap_or(least) * 3 / 4).max(least));
                line.successes = 0;
            }
        }
        line.finished_at.push_back(Instant::now());
        if line.finished_at.len() > PACE_WINDOW {
            line.finished_at.pop_front();
        }
        if let Some(entry) = line.tracks.get_mut(id) {
            entry.done = true;
            self.store.done(line.place.clone(), id.to_owned());
        }
    }

    /// Decides what becomes of a song that did not arrive. A refusal for asking too much sends it
    /// to the back of the line, a lost connection keeps it for when that is back, and anything
    /// else has failed.
    fn missed(
        self: &Arc<Self>,
        slug: &str,
        line: &mut Line,
        id: &str,
        least: Duration,
        error: &anyhow::Error,
    ) {
        line.successes = 0;
        if error.downcast_ref::<music::Throttled>().is_some() {
            line.refusals = line.refusals.saturating_add(1);
            let wait = rest(line.refusals);
            if !least.is_zero() {
                line.pace = Some((line.pace.unwrap_or(least) * 2).clamp(least, least * 4));
            }
            log::warn!("downloads: {slug} asks for a rest of {} s", wait.as_secs());
            line.resting = Some(Instant::now() + wait);
            line.queue.push_back(id.to_owned());
            return;
        }
        let reason = format!("{error:#}");
        log::warn!("downloads: {id} did not arrive: {reason}");
        // The crate does not count a stream that breaks midway as a lost connection.
        let broke = reason.contains("the stream broke")
            && line.tracks.get_mut(id).is_some_and(|entry| {
                entry.breaks += 1;
                entry.breaks <= BREAKS
            });
        if !broke && !music::trouble::offline(&reason) {
            line.failed.insert(id.to_owned());
            return;
        }
        line.stalled.insert(id.to_owned());
        let wait = REACHING[line.losses.min(REACHING.len() - 1)];
        line.losses += 1;
        // The rest of the line would lose its connection as well.
        let at = Instant::now() + wait;
        line.resting = Some(at);
        self.wake(slug, line, at);
    }

    /// Lists the downloaded playlists and favorites of an account again and takes in what changed,
    /// once an hour or when `now` says so.
    fn sync(self: &Arc<Self>, slug: &str, now: bool) {
        let Ok(signed) = self.accounts.signed(slug) else {
            return;
        };
        let owed: Vec<Key> = {
            let mut state = self.state();
            let Some(line) = state.lines.get_mut(slug) else {
                return;
            };
            let due = now || line.synced_at.is_none_or(|at| at.elapsed() >= SYNC_EVERY);
            if !due || !self.network.reachable() {
                return;
            }
            if line.syncing {
                line.sync_owed |= now;
                return;
            }
            line.synced_at = Some(Instant::now());
            let owed = line
                .sets
                .keys()
                .filter(|(kind, _)| kind.changes())
                .cloned()
                .collect();
            line.syncing = true;
            owed
        };
        let (this, slug) = (self.clone(), slug.to_owned());
        self.runtime.spawn(async move {
            for key in owed {
                match caught(whole(&signed, &key)).await {
                    Ok(fresh) => this.catch_up(&slug, &key, fresh),
                    Err(error) => {
                        log::warn!(
                            "downloads: cannot list {} {} again: {error:#}",
                            key.0.name(),
                            key.1
                        );
                        if music::trouble::offline(&format!("{error:#}"))
                            && let Some(line) = this.state().lines.get_mut(&slug)
                        {
                            line.synced_at = None;
                            break;
                        }
                    }
                }
            }
            let again = this.state().lines.get_mut(&slug).is_some_and(|line| {
                line.syncing = false;
                std::mem::take(&mut line.sync_owed)
            });
            if again {
                this.sync(&slug, true);
            }
        });
    }

    /// Brings a downloaded playlist or the favorites in line with a fresh listing. An empty one
    /// changes nothing, since it is more likely a failure than a playlist that was emptied.
    fn catch_up(self: &Arc<Self>, slug: &str, key: &Key, fresh: Set) {
        let old = match self.state().lines.get(slug) {
            Some(line) if !line.listing.contains_key(key) => {
                line.sets.get(key).map(|(set, _)| set.clone())
            }
            _ => None,
        };
        let Some(old) = old.filter(|old| !fresh.tracks.is_empty() && *old != fresh) else {
            return;
        };
        self.put(slug, key, fresh, None);
        let gone = self
            .state()
            .lines
            .get(slug)
            .map(|line| line.unheld(&old.tracks))
            .unwrap_or_default();
        if !gone.is_empty() {
            self.drop_tracks(slug, gone);
            self.changed();
        }
    }

    /// Lists the playlists and favorites again soon, since a like or an edit may have changed one
    /// of them.
    pub fn touched(self: &Arc<Self>, slug: &str) {
        let (this, slug) = (self.clone(), slug.to_owned());
        self.runtime.spawn(async move {
            tokio::time::sleep(SYNC_SETTLE).await;
            this.sync(&slug, true);
        });
    }

    /// Fetches the covers and lyrics of what is downloaded, one after another, until all are there
    /// or the network is not.
    fn dress(self: &Arc<Self>) {
        if std::mem::replace(&mut self.state().dressing, true) {
            return;
        }
        let this = self.clone();
        self.runtime.spawn(async move {
            while let Some(next) = this.undressed() {
                let tried = (next.slug.clone(), next.name());
                let dressing = async {
                    this.dress_one(next).await;
                    Ok(())
                };
                if caught(dressing).await.is_err() {
                    this.state().bare.insert(tried);
                }
            }
        });
    }

    /// The next thing without its cover or lyrics. Ends the pass in the same moment when there is
    /// none, so whatever comes later starts a new one.
    fn undressed(&self) -> Option<Undressed> {
        let link = self.network.link();
        let mut state = self.state();
        let flows = link.reachable && !(link.metered && state.settings.wifi_only);
        let found = state
            .lines
            .iter()
            .filter(|_| flows)
            .find_map(|(slug, line)| {
                let signed = self
                    .accounts
                    .signed(slug)
                    .ok()
                    .filter(|signed| signed.api.alive())?;
                let tried = |what: &str| state.bare.contains(&(slug.clone(), what.to_owned()));
                let head = line.sets.values().find_map(|(set, _)| {
                    let cover = set
                        .head
                        .cover()
                        .filter(|cover| !self.art.has(cover) && !tried(cover))?;
                    let large = match &set.head {
                        Head::Album(album) => album.cover_large.clone(),
                        Head::Playlist(_) | Head::Favorites => None,
                    };
                    Some((None, Some((cover.to_owned(), large))))
                });
                let song = || {
                    let (id, entry) = line
                        .tracks
                        .iter()
                        .find(|(id, entry)| entry.done && !entry.dressed && !tried(id))?;
                    Some((
                        Some((id.clone(), entry.track.clone())),
                        entry
                            .track
                            .cover
                            .as_deref()
                            .map(|cover| (cover.to_owned(), None)),
                    ))
                };
                let (song, cover) = head.or_else(song)?;
                Some(Undressed {
                    slug: slug.clone(),
                    signed,
                    song,
                    cover,
                })
            });
        if found.is_none() {
            state.dressing = false;
        }
        found
    }

    async fn dress_one(&self, next: Undressed) {
        let name = next.name();
        let Undressed {
            slug,
            signed,
            song,
            cover,
        } = next;
        let mut whole = true;
        if let Some((small, large)) = cover.filter(|(small, _)| !self.art.has(small)) {
            let mut large = large.or_else(|| signed.api.cover_at(&small, music::CoverSize::Large));
            // Some services tell the large cover of a song only on its album.
            if let (None, Some(album)) = (
                &large,
                song.as_ref().and_then(|(_, track)| track.album_id.as_ref()),
            ) {
                large = match signed.api.album(album.as_str()).await {
                    Ok(detail) => detail.album.cover_large,
                    Err(error) => {
                        log::warn!("downloads: no large cover for {name}: {error:#}");
                        None
                    }
                };
            }
            let large = large.unwrap_or_else(|| small.clone());
            if let Err(error) = self.art.fetch(&small, &large).await {
                log::warn!("downloads: no cover for {name}: {error:#}");
                whole = false;
            }
        }
        if let Some((id, track)) = &song {
            let kept = match self.accounts.lyrics_query(&slug, track) {
                Ok(query) => self.lyricist.keep(query).await,
                Err(error) => Err(error),
            };
            if let Err(error) = kept {
                log::warn!("downloads: no lyrics for {id}: {error:#}");
                whole = false;
            }
        }
        let mut state = self.state();
        match (whole, song) {
            (true, Some((id, _))) => {
                if let Some(line) = state.lines.get_mut(&slug)
                    && let Some(entry) = line.tracks.get_mut(&id)
                {
                    entry.dressed = true;
                    self.store.dressed(line.place.clone(), id);
                }
            }
            (true, None) => {}
            (false, _) => {
                state.bare.insert((slug, name));
            }
        }
    }

    /// The large address of a cover whose service cannot be asked for it.
    pub fn large_cover(&self, slug: &str, cover: &str) -> Option<String> {
        self.art.large(slug, cover)
    }

    /// The stored copy of an album page.
    pub fn album(&self, slug: &str, id: &str) -> Option<music::AlbumDetail> {
        let set = self.set(slug, CollectionKind::Album, id)?;
        let Head::Album(album) = set.head else {
            return None;
        };
        Some(music::AlbumDetail {
            album,
            tracks: set.tracks,
            release_at: None,
        })
    }

    /// The stored copy of a playlist page.
    pub fn playlist(&self, slug: &str, id: &str) -> Option<music::PlaylistDetail> {
        let set = self.set(slug, CollectionKind::Playlist, id)?;
        let Head::Playlist(playlist) = set.head else {
            return None;
        };
        Some(music::PlaylistDetail {
            playlist,
            tracks: set.tracks,
            continuation: None,
        })
    }

    /// Which end of a downloaded playlist its service adds to, as it said when it was listed.
    pub fn arrival(&self, slug: &str, id: &str) -> Option<Arrival> {
        self.set(slug, CollectionKind::Playlist, id)?
            .newest_first
            .map(|newest| match newest {
                true => Arrival::NewestFirst,
                false => Arrival::OldestFirst,
            })
    }

    fn set(&self, slug: &str, kind: CollectionKind, id: &str) -> Option<Set> {
        let state = self.state();
        state
            .lines
            .get(slug)?
            .sets
            .get(&kind.key(id))
            .map(|(set, _)| set.clone())
    }

    fn pause(&self, slug: &str, state: &State) -> Option<DownloadPause> {
        let link = self.network.link();
        let line = state.lines.get(slug)?;
        if !link.reachable
            || self.accounts.signed(slug).is_err()
            || line.losses > 0 && line.running.is_empty()
        {
            return Some(DownloadPause::Offline);
        }
        if link.metered && state.settings.wifi_only {
            return Some(DownloadPause::Metered);
        }
        let left = line.resting?.checked_duration_since(Instant::now())?;
        (line.refusals > 0 && line.running.is_empty()).then_some(DownloadPause::Resting {
            seconds: left.as_secs_f32().ceil() as u32,
        })
    }

    /// The albums and playlists of a line that are `underway` or those that are not, the latest
    /// first.
    fn sets_of(&self, slug: &str, line: &Line, underway: bool) -> Vec<Downloaded> {
        let copier = self.accounts.copier(slug);
        let mut sets: Vec<_> = line
            .sets
            .values()
            .map(|(set, order)| (set, *order, line.set_state(set)))
            .collect();
        sets.retain(|(.., state)| {
            matches!(state, DownloadState::Waiting | DownloadState::Running) == underway
        });
        sets.sort_by_key(|(_, order, _)| std::cmp::Reverse(*order));
        let told = sets.into_iter().filter_map(|(set, ..)| {
            let item = match &set.head {
                Head::Album(album) => Item::Album {
                    album: copier.album(album),
                },
                Head::Playlist(playlist) => Item::Playlist {
                    playlist: copier.playlist(playlist),
                },
                Head::Favorites => return None,
            };
            let CollectionDownload {
                state,
                done,
                total,
                share,
            } = line.standing(set);
            Some(Downloaded {
                item,
                state,
                done,
                total,
                share,
            })
        });
        told.collect()
    }

    fn list_of(&self, slug: &str) -> Option<DownloadList> {
        let state = self.state();
        let line = state.lines.get(slug)?;
        let copier = self.accounts.copier(slug);
        let mut songs: Vec<_> = line.tracks.values().filter(|entry| entry.done).collect();
        songs.sort_by_key(|entry| (std::cmp::Reverse(entry.order.0), entry.order.1));
        Some(DownloadList {
            songs: songs
                .into_iter()
                .map(|entry| copier.track(&entry.track))
                .collect(),
            collections: self.sets_of(slug, line, false),
        })
    }

    fn underway(&self, slug: &str) -> Option<DownloadsUnderway> {
        let state = self.state();
        let line = state.lines.get(slug)?;
        let copier = self.accounts.copier(slug);
        let mut singles: Vec<_> = line
            .tracks
            .iter()
            .filter(|(_, entry)| entry.single && !entry.done)
            .collect();
        singles.sort_by_key(|(_, entry)| entry.order);
        let mut active = self.sets_of(slug, line, true);
        active.extend(singles.into_iter().filter_map(|(id, entry)| {
            Some(Downloaded {
                item: Item::Track {
                    track: copier.track(&entry.track),
                },
                state: line.state(id)?,
                done: 0,
                total: 1,
                share: line.share(std::iter::once(id.as_str())),
            })
        }));
        Some(DownloadsUnderway {
            active,
            left: self.left(slug, &state),
        })
    }

    /// What is still to come, or nothing when everything is in.
    fn left(&self, slug: &str, state: &State) -> Option<DownloadsLeft> {
        let line = state.lines.get(slug)?;
        let songs = line.tracks.keys().filter(|id| line.on_its_way(id)).count();
        if songs == 0 {
            return None;
        }
        let whole: HashSet<&str> = line
            .sets
            .values()
            .filter(|(set, _)| {
                matches!(
                    line.set_state(set),
                    DownloadState::Waiting | DownloadState::Running
                )
            })
            .flat_map(|(set, _)| line.counted(set))
            .chain(
                line.tracks
                    .keys()
                    .map(String::as_str)
                    .filter(|id| line.on_its_way(id)),
            )
            .collect();
        Some(DownloadsLeft {
            songs: songs as u32,
            share: line.share(whole.into_iter()),
            seconds: line
                .songs_a_minute()
                .map(|pace| (songs as f32 / pace * 60.) as u32),
            pause: self.pause(slug, state),
        })
    }
}

/// Something downloaded whose cover or lyrics are missing.
struct Undressed {
    slug: String,
    signed: Arc<Signed>,
    song: Option<(String, music::Track)>,
    /// The cover, and its large size where it is known already.
    cover: Option<(String, Option<String>)>,
}

impl Undressed {
    /// What it goes by among the things that were tried.
    fn name(&self) -> String {
        match (&self.song, &self.cover) {
            (Some((id, _)), _) => id.clone(),
            (None, cover) => cover
                .as_ref()
                .map(|(small, _)| small.clone())
                .unwrap_or_default(),
        }
    }
}

/// A playlist with every page of its songs, or the favorites.
async fn whole(signed: &Signed, (kind, id): &Key) -> Result<Set> {
    if *kind == CollectionKind::Favorites {
        return Ok(Set::favorites(signed.api.saved_tracks().await?));
    }
    let mut detail = signed.api.playlist(id).await?;
    while let Some(continuation) = detail.continuation.take() {
        let (tracks, more) = signed.api.playlist_continuation(&continuation).await?;
        detail.tracks.extend(tracks);
        detail.continuation = more;
    }
    Ok(Set::playlist(signed, detail))
}

#[uniffi::export]
impl Sonora {
    /// Tells `listener` about downloads from now on.
    pub fn watch_downloads(&self, listener: Arc<dyn DownloadsListener>) {
        *self
            .downloads
            .listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(listener);
    }

    /// Says what network the phone is on. `metered` is one that is paid for by the byte, which
    /// holds downloads back and decides which of a service's two choices the next song streams at.
    pub fn set_network(&self, reachable: bool, metered: bool) {
        log::info!("network: reachable {reachable}, metered {metered}");
        if self.network.tell(Link { reachable, metered }) {
            self.accounts.check();
        }
        self.meter(metered);
        if reachable {
            self.player.send(crate::player::Command::Linked);
        }
    }

    /// Whether songs of `provider` can be downloaded.
    pub fn offers_downloads(&self, provider: String) -> bool {
        self.accounts
            .signed(&provider)
            .is_ok_and(|signed| offers(&signed))
    }

    /// Downloads songs the core handed out. Answers how many of them can be.
    pub fn download_tracks(&self, provider: String, track_ids: Vec<String>) -> u32 {
        let tracks = self.accounts.pooled(&provider, &track_ids);
        self.downloads.download_tracks(&provider, tracks) as u32
    }

    /// Downloads a whole collection. Returns once its songs are listed, not when they are there.
    /// Songs that join a playlist or the favorites later are downloaded too.
    pub async fn download_collection(
        &self,
        provider: String,
        kind: CollectionKind,
        id: String,
    ) -> Result<(), CoreError> {
        let downloads = self.downloads.clone();
        self.run(async move { downloads.download_set(&provider, kind, &id).await })
            .await
    }

    /// Removes songs, or cancels them while they are on their way.
    pub fn remove_downloaded_tracks(&self, provider: String, track_ids: Vec<String>) {
        self.downloads.remove_tracks(&provider, &track_ids);
    }

    /// Removes a collection, or cancels it while it is on its way. A song stays that was
    /// also picked by itself or is part of another collection.
    pub fn remove_downloaded_collection(&self, provider: String, kind: CollectionKind, id: String) {
        self.downloads.remove_set(&provider, kind, &id);
    }

    /// Cancels everything of `provider` that is on its way and answers how many songs that were.
    pub fn cancel_downloads(&self, provider: String) -> u32 {
        self.downloads.cancel_all(&provider) as u32
    }

    /// Removes every download of every service.
    pub async fn remove_all_downloads(&self) -> Result<(), CoreError> {
        let downloads = self.downloads.clone();
        self.run(async move {
            downloads.remove_all().await;
            Ok(())
        })
        .await
    }

    /// Tries what failed or waits for its service once more, at once.
    pub fn retry_downloads(&self, provider: String) {
        if let Some(line) = self.downloads.state().lines.get_mut(&provider) {
            line.retry();
            if line.refusals == 0 {
                line.resting = None;
            }
        }
        self.downloads.pump(&provider);
        self.downloads.changed();
    }

    /// Where a song stands, or nothing when it was never asked for.
    pub fn track_download(&self, provider: String, track_id: String) -> Option<DownloadState> {
        self.downloads
            .state()
            .lines
            .get(&provider)?
            .state(&track_id)
    }

    /// Where a collection stands that was downloaded as a whole, or nothing when it was not.
    pub fn collection_download(
        &self,
        provider: String,
        kind: CollectionKind,
        id: String,
    ) -> Option<CollectionDownload> {
        let state = self.downloads.state();
        let line = state.lines.get(&provider)?;
        let key = kind.key(&id);
        match line.sets.get(&key) {
            Some((set, _)) => Some(line.standing(set)),
            None => line
                .listing
                .contains_key(&key)
                .then_some(CollectionDownload {
                    state: DownloadState::Waiting,
                    done: 0,
                    total: 0,
                    share: 0.,
                }),
        }
    }

    /// What was downloaded from `provider`.
    pub fn downloads(&self, provider: String) -> DownloadList {
        self.downloads.list_of(&provider).unwrap_or(DownloadList {
            collections: Vec::new(),
            songs: Vec::new(),
        })
    }

    /// What is on its way from `provider`, which is short enough to read as often as it changes.
    pub fn downloads_underway(&self, provider: String) -> DownloadsUnderway {
        self.downloads
            .underway(&provider)
            .unwrap_or(DownloadsUnderway {
                active: Vec::new(),
                left: None,
            })
    }

    /// How much of everything on its way has arrived over all accounts, with the number of songs
    /// left, or nothing when none is.
    pub fn downloads_left(&self) -> Option<DownloadsLeft> {
        let state = self.downloads.state();
        let all: Vec<DownloadsLeft> = state
            .lines
            .keys()
            .filter_map(|slug| self.downloads.left(slug, &state))
            .collect();
        let first = all.first()?;
        Some(DownloadsLeft {
            songs: all.iter().map(|left| left.songs).sum(),
            share: all.iter().map(|left| left.share).sum::<f32>() / all.len() as f32,
            seconds: all.iter().filter_map(|left| left.seconds).max(),
            pause: first
                .pause
                .filter(|_| all.iter().all(|left| left.pause.is_some())),
        })
    }

    /// The file with the picture at `address`, when it came with a download.
    pub fn offline_cover(&self, address: String) -> Option<String> {
        Some(
            self.downloads
                .art
                .file(&address)?
                .to_string_lossy()
                .into_owned(),
        )
    }

    pub fn download_settings(&self) -> DownloadSettings {
        self.downloads.state().settings
    }

    /// Changes how songs are kept. A smaller cache lets go of the songs played longest ago, and
    /// without one every played song goes.
    pub fn set_download_settings(&self, settings: DownloadSettings) {
        let settings = DownloadSettings {
            cache_gigabytes: settings.cache_gigabytes.clamp(1, CACHE_MOST),
            ..settings
        };
        let before = std::mem::replace(&mut self.downloads.state().settings, settings);
        let store = &self.downloads.store;
        store.set_flag(WIFI_ONLY, settings.wifi_only.into());
        store.set_flag(KEEPS_PLAYED, settings.keeps_played.into());
        store.set_flag(CACHE_LIMIT, settings.cache_gigabytes.into());
        let vault = self.downloads.vault.clone();
        vault.set_caching(settings.keeps_played);
        self.runtime.spawn_blocking(move || {
            if settings.cache_gigabytes != before.cache_gigabytes {
                vault.set_limit(u64::from(settings.cache_gigabytes) * GIGABYTE);
            }
            if before.keeps_played && !settings.keeps_played {
                vault.forget();
            }
        });
        if settings.wifi_only != before.wifi_only {
            let (downloads, link) = (self.downloads.clone(), self.network.link());
            self.runtime
                .spawn(async move { downloads.settle(link).await });
        }
    }

    /// What the played songs and the downloads take, counted on the disk.
    pub async fn download_usage(&self) -> Result<DownloadUsage, CoreError> {
        let vault = self.downloads.vault.clone();
        self.run(async move {
            let (played, downloads) = tokio::task::spawn_blocking(move || vault.usage()).await?;
            Ok(DownloadUsage { played, downloads })
        })
        .await
    }

    /// Removes the played songs. The downloads stay.
    pub async fn clear_played(&self) -> Result<(), CoreError> {
        let vault = self.downloads.vault.clone();
        self.run(async move { Ok(tokio::task::spawn_blocking(move || vault.forget()).await?) })
            .await
    }
}

impl crate::player::Stock for Downloads {
    fn vault(&self) -> Option<Arc<Vault>> {
        Some(self.vault.clone())
    }

    fn has(&self, slug: &str, id: &str) -> bool {
        self.state()
            .lines
            .get(slug)
            .is_some_and(|line| line.has(id))
    }

    fn online(&self) -> bool {
        self.network.reachable()
    }
}
