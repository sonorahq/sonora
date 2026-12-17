use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result};
use futures::future::BoxFuture;
use futures::stream::{self, StreamExt as _};
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, SharedString, Task, WeakEntity};
use logic::live::ListenMode;
use logic::station::{self, unheard};
use music::connect::{self, Command, Repeat};
use music::features::{AiMarks, CollectionRadio, Dj, Radio};
use music::vault::Vault;
use music::{
    Analyzer, Ask, Contributor, Features, ItemId, Meter, MusicApi, PlaybackConfig,
    PlaybackEvent as BackendEvent, PlaybackEvents, PlaybackFactory, Player, Quality, RadioSeed,
    Spectrum, Track, TrackId, TrackSignal, Transcode, Tuning,
};
use ui::{Pin, PinKind};

/// Why the provider will play nothing more this session. Every later load fails the same way
/// without asking the engine again.
#[derive(Clone, Copy, PartialEq)]
enum Refusal {
    /// Spotify denied an audio key for the account.
    Keys,
    /// The provider streams only to a signed-in listener.
    SignIn,
    /// The account's plan streams no full tracks. It holds the provider's page for a plan that
    /// does.
    Plan(&'static str),
}

/// How a load came about, which decides its debounce and whether the engine may keep its queue.
#[derive(Clone, Copy, PartialEq)]
enum Start {
    /// The user chose a track.
    Pick,
    /// The user skipped once.
    Skip,
    /// The user is skipping repeatedly; the load waits for the skipping to stop.
    Burst,
    /// The queue moved on by itself, so a gapless engine keeps the tail of the last track.
    Segue,
    /// The provider turned the last load down for now and the same track is asked for again.
    Retry,
}

impl Start {
    fn debounce(self) -> Duration {
        match self {
            Self::Burst => SKIP_DEBOUNCE,
            Self::Pick | Self::Skip | Self::Segue | Self::Retry => Duration::ZERO,
        }
    }
}

/// Whether tracks may take the DJ's spoken links from the session's loaded sets. A set batch
/// from the DJ carries the links its own set said, even when it said none; a songs-only list
/// such as the playlist page gets each song's links put back in front of it.
#[derive(Clone, Copy, PartialEq)]
enum LeadIns {
    /// The tracks are a set batch and keep whatever speech came with them.
    Kept,
    /// The tracks are songs alone and may be filled from the loaded sets.
    Filled,
}

/// What the user asked for last. It moves the moment they act, while `PlaybackState` waits for
/// the engine to confirm, so a control can follow the intent without waiting on the network.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Intent {
    Play,
    Pause,
}

use crate::on_air::OnAir;
use crate::queue::{Queue, QueuePlacement};
use serde::{Deserialize, Serialize};

use crate::devices::{collection_of, lined_up, recent_queue};
use crate::{
    AppSettings, Devices, Elsewhere, Equalizer, Io, Network, Outcome, QueueKind, QueuePosition,
    Session, SessionEvent, SessionState, Shelf, Sonora, Target, Toast, Toasts,
};

/// How many dropped songs are read at once.
const SONG_READS: usize = 8;
const POSITION_INTERVAL: Duration = Duration::from_millis(500);
const CLOCK_SETTLE: Duration = Duration::from_secs(1);
/// How far a position report may be from the clock and still be eased in. A report further off
/// means the clock was wrong rather than drifting, as when an engine started somewhere other
/// than where it said, so the clock jumps to it.
const CLOCK_JUMP: Duration = Duration::from_secs(2);
/// Position reports that can still arrive from before a seek: one already in the channel and
/// one for a packet decoded before the engine read the command. A successful seek keeps the
/// engine busy, so more than this while one is in flight means it never left the old position.
const STALE_POSITIONS: u8 = 2;
/// How far before a seek target the engine may land and still be shown at the target. A decoder
/// settles on the packet holding the target, a few tens of milliseconds early at most; showing
/// the target keeps a lyric clicked at its first word on that line, not the one before.
const SEEK_SNAP: Duration = Duration::from_millis(100);
const PRELOAD_BEFORE_END: Duration = Duration::from_secs(10);
const SKIP_DEBOUNCE: Duration = Duration::from_millis(250);
const RESTART_WINDOW: Duration = Duration::from_secs(3);
/// How long a radio station has to have played before its end counts as a dropped connection
/// worth tuning in to again.
const LIVE_RETUNE_AFTER: Duration = Duration::from_secs(10);
const KEY_COOLDOWN: Duration = Duration::from_secs(1);
/// How many more stretches a station fetches when every song of one is marked as made by AI and
/// left out, so a station that opens on such a song still starts.
const MARKED_STRETCHES: usize = 3;
/// How long after a play or pause press an engine event saying the opposite is taken for the
/// echo of an earlier press rather than news. Past it the engine is believed again, so a pause
/// the engine makes on its own is not lost for good.
const ECHO_WINDOW: Duration = Duration::from_secs(2);
/// How many loads in a row may fail before the queue stops moving on by itself and waits for
/// play.
const FAILURE_LIMIT: u8 = 3;
/// The wait before a track the provider turned down for now is asked for again. Each refusal in
/// a row doubles it, up to `THROTTLE_CAP`.
const THROTTLE_WAIT: Duration = Duration::from_secs(2);
const THROTTLE_CAP: Duration = Duration::from_secs(30);
/// How many refusals in a row a track is retried through before it is held paused until play.
const THROTTLE_LIMIT: u8 = 6;
const RESUME_STEP: Duration = Duration::from_secs(5);
/// How far one volume notch moves the level, as a share of full volume. The volume wheel and the
/// volume keys both take it, so the two agree.
pub const VOLUME_STEP: f32 = 0.05;
/// How far the seek keys move through the track.
const SEEK_STEP: Duration = Duration::from_secs(5);
/// How long a pause may last before play reloads the track instead of resuming the engine. What
/// an engine holds goes stale while paused, and resuming it plays out the queued audio and then
/// reports the track as ended. Apple's license asks for renewal 13 minutes after it is issued,
/// and that clock starts at the load rather than the pause, so this leaves room for a long track.
const STALE_PAUSE: Duration = Duration::from_secs(5 * 60);
const TAPER_DB: f32 = 50.;
/// A level this low counts as muted, matching the player's volume button.
const MUTE_THRESHOLD: f32 = 0.001;
/// How often a volume drag sends its level to the other device that has playback.
const VOLUME_SEND: Duration = Duration::from_millis(120);
/// The level a mute button restores when the volume was already zero.
const DEFAULT_UNMUTE_VOLUME: f32 = 0.7;
const SIMILAR_LIMIT: usize = 20;

/// How many unreadable files a toast names before it cuts the list short.
const LISTED_FILES: usize = 5;
/// How many tracks' signal reports are kept: the one playing, the one queued behind it, and
/// room for a skip that has not been heard yet.
const SIGNALS: usize = 4;
/// The FAQ entry on why Spotify may refuse an account the keys to its audio.
/// How long the pointer rests on a play button before its collection is fetched, so a pointer
/// crossing a row of covers asks for none of them.
const WARM_DWELL: Duration = Duration::from_millis(40);
/// How long a fetched collection may start a press without being asked for again.
const WARM_TTL: Duration = Duration::from_secs(120);
const KEYS_FAQ: &str = "https://sonorahq.org/faq#spotify-playback-keys";

/// A collection fetched for a play button, so a press on it need not wait for its tracks.
struct Warm {
    origin: Origin,
    /// The tracks, the radio continuation and when they arrived.
    loaded: Option<(Vec<Track>, Option<station::Next>, Instant)>,
    /// The fetch while it runs unclaimed. A press moves it to the playback's `fetch`.
    fetch: Option<Task<()>>,
    /// Drops `loaded` once `WARM_TTL` is up, so tracks no press can use any more are not held.
    expiry: Option<Task<()>>,
}

impl Warm {
    /// Whether a press on `origin` can use this, which takes a fetch still running or tracks
    /// that arrived recently.
    fn serves(&self, origin: &Origin) -> bool {
        let recent = self
            .loaded
            .as_ref()
            .is_some_and(|(_, _, at)| at.elapsed() < WARM_TTL);
        self.origin == *origin && (self.fetch.is_some() || recent)
    }
}

/// A track the engine was asked to fetch ahead, and whether it was also lined up to follow the
/// current one gaplessly.
struct Preloaded {
    id: TrackId,
    segue: bool,
}

/// The position shown between the engine's reports. It runs on wall time from `reset` and is
/// nudged toward each report by `correct`, spread over a moment so the progress bar and the
/// lyrics glide instead of stepping. Parked, it holds `base`.
struct LiveClock {
    base: Duration,
    since: Option<Instant>,
    /// Seconds still to fold in from the last report, negative when the clock was ahead.
    correction: f64,
    /// Seconds over which the correction is folded in.
    settle: f64,
}

impl LiveClock {
    fn new() -> Self {
        Self {
            base: Duration::ZERO,
            since: None,
            correction: 0.,
            settle: CLOCK_SETTLE.as_secs_f64(),
        }
    }

    /// Puts the clock at `at`, running from now or parked there.
    fn reset(&mut self, at: Duration, running: bool) {
        self.base = at;
        self.since = running.then(Instant::now);
        self.correction = 0.;
        self.settle = CLOCK_SETTLE.as_secs_f64();
    }

    /// Folds a reported position in without a jump, unless it is more than `CLOCK_JUMP` off.
    fn correct(&mut self, toward: Duration) {
        self.correct_at(toward, Instant::now());
    }

    fn correct_at(&mut self, toward: Duration, now: Instant) {
        let shown = self.at(now);
        self.since = Some(now);
        let gap = signed_gap(toward, shown);
        // Eased in, a gap of a minute would hold the clock nearly still for that minute.
        if gap.abs() > CLOCK_JUMP.as_secs_f64() {
            self.base = toward;
            self.correction = 0.;
            self.settle = CLOCK_SETTLE.as_secs_f64();
            return;
        }
        self.base = shown;
        self.correction = gap;
        // A negative correction is spread over longer than the discrepancy itself, which keeps
        // the clock moving forward while it converges instead of ever snapping back.
        self.settle = CLOCK_SETTLE.as_secs_f64() + self.correction.abs();
    }

    fn now(&self) -> Duration {
        self.at(Instant::now())
    }

    fn at(&self, now: Instant) -> Duration {
        let Some(since) = self.since else {
            return self.base;
        };
        let elapsed = now.saturating_duration_since(since).as_secs_f64();
        let blend = (elapsed / self.settle).clamp(0., 1.);
        shifted(self.base, elapsed + self.correction * blend)
    }
}

/// Seconds from `from` to `to`, negative when `to` is earlier.
fn signed_gap(to: Duration, from: Duration) -> f64 {
    match to >= from {
        true => (to - from).as_secs_f64(),
        false => -(from - to).as_secs_f64(),
    }
}

/// `base` moved by `seconds`, never below zero.
fn shifted(base: Duration, seconds: f64) -> Duration {
    match seconds >= 0. {
        true => base.saturating_add(Duration::from_secs_f64(seconds)),
        false => base.saturating_sub(Duration::from_secs_f64(-seconds)),
    }
}

/// The linear gain for a volume level, on a decibel taper that spans `TAPER_DB` and is silent
/// at zero.
fn gain(level: f32) -> f32 {
    match level.clamp(0., 1.) {
        level if level <= 0. => 0.,
        level => 10f32.powf(TAPER_DB * (level - 1.) / 20.),
    }
}

/// What the engine has confirmed. `Playing` means audio is reaching the output; a track being
/// fetched, or a seek still buffering, reads `Loading`. What the user asked for lives in
/// `Intent` and can run ahead of this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Idle,
    Playing,
    Paused,
    Loading,
    /// Nothing plays and this is why, in developer English.
    Failed(String),
}

/// Why a streaming track cannot play while the network is gone. Each reason is the Fluent key
/// of the toast that says so, and a row that cannot play shows the same words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unreachable {
    /// The track is downloaded, but the named provider opens its downloads only online, as
    /// Apple Music does.
    Download(SharedString),
    /// Offline mode keeps Sonora from streaming.
    OfflineMode,
    /// The network is gone.
    Offline,
}

impl Unreachable {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Download(_) => "toast-offline-unsupported",
            Self::OfflineMode => "toast-offline-mode",
            Self::Offline => "toast-offline",
        }
    }

    /// The provider the message names, for the `name` argument of its key.
    pub fn provider(&self) -> Option<&SharedString> {
        match self {
            Self::Download(provider) => Some(provider),
            Self::OfflineMode | Self::Offline => None,
        }
    }

    fn toast(&self, cx: &mut App) {
        match self.provider() {
            Some(provider) => Toasts::about(Outcome::Failed, self.key(), provider.clone(), cx),
            None => Toasts::show(Outcome::Failed, self.key(), cx),
        }
    }
}

/// What other entities hear from `Playback`: history records a start, the sheet closes on an
/// end, and scrobbling tells the provider about every pause and seek.
pub enum PlaybackEvent {
    StartedPlayback,
    EndedPlayback,
    Paused,
    /// The engine landed a seek, playing or paused.
    Seeked,
}

/// A drag of the volume slider: the level it is at, and the other device that had playback
/// when it began, `None` for this app.
struct Slide {
    level: f32,
    device: Option<String>,
    /// When the level was last sent to that device during the drag.
    sent: Option<Instant>,
}

/// Remembers the level silenced by a temporary mute, without saving it as a volume preference.
#[derive(Default)]
struct MuteMemory {
    restore: Option<f32>,
    target: Option<String>,
}

impl MuteMemory {
    /// Returns a temporary volume change for a mute request, preserving the first level silenced.
    fn change(&mut self, muted: bool, level: f32, target: Option<String>) -> Option<f32> {
        if self.restore.is_some() && self.target != target {
            self.forget();
        }
        if muted {
            return match level > MUTE_THRESHOLD {
                true => {
                    self.restore = Some(level);
                    self.target = target;
                    Some(0.)
                }
                false => None,
            };
        }
        match level > MUTE_THRESHOLD {
            true => {
                self.forget();
                None
            }
            false => {
                let restore = self.restore.take().unwrap_or(DEFAULT_UNMUTE_VOLUME);
                self.target = None;
                Some(restore)
            }
        }
    }

    /// Forgets the saved level when a volume change comes from another control.
    fn volume_changed(&mut self) {
        self.forget();
    }

    /// Forgets a mute restore level when its device reports a non-silent volume.
    fn reported_volume(&mut self, device: &str, level: f32) {
        if self.restore.is_some()
            && self.target.as_deref() == Some(device)
            && level > MUTE_THRESHOLD
        {
            self.forget();
        }
    }

    fn forget(&mut self) {
        self.restore = None;
        self.target = None;
    }
}

/// A one-shot request to pause after wall-clock time or when the current track ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sleep {
    After(Duration),
    EndOfTrack,
}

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
    pub name: Option<SharedString>,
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

    pub fn named(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Whether `load` can fetch this collection from its provider. Local files are listed only
    /// by the library, which starts them from its own table.
    fn fetched(&self) -> bool {
        !matches!(self.whence, Whence::Local)
    }

    /// Loads the collection once for playback or queue placement, retaining radio continuation.
    /// `features` are those of the provider holding it. Without [`Radio`] a song collection is
    /// just the track itself, and a collection's radio cannot be had at all.
    pub(crate) async fn load(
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
            Whence::Radio | Whence::CollectionRadio(_) => {
                let (mut tracks, next) = self.station(client, features, None, skip_ai).await?;
                tracks.retain(|track| track.playable);
                return Ok((tracks, next));
            }
            Whence::Local => anyhow::bail!("local collections are supplied by the library"),
        };
        Ok((tracks, None))
    }

    /// The stretch of the station this origin names, from its start or from the continuation
    /// `from`. Only a radio is a station. `features` decide whether a collection's radio comes
    /// from the provider or is blended from track radios. With `skip_ai` the songs the provider
    /// marks as made by AI are left out before any of them can start playing.
    async fn station(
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
        crate::ai_filter::drop_marked(Some(marks.clone()), &mut tracks).await;
        for _ in 0..MARKED_STRETCHES {
            let Some(from) = next.clone().filter(|_| tracks.is_empty()) else {
                break;
            };
            (tracks, next) = self.stretch(client, features, Some(&from)).await?;
            crate::ai_filter::drop_marked(Some(marks.clone()), &mut tracks).await;
        }
        Ok((tracks, next))
    }

    async fn stretch(
        &self,
        client: &dyn MusicApi,
        features: &Features,
        from: Option<&station::Next>,
    ) -> Result<(Vec<Track>, Option<station::Next>)> {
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

    fn of(whence: Whence, id: ItemId) -> Self {
        Self {
            whence,
            id,
            name: None,
        }
    }
}

impl Origin {
    /// The origin a pin plays as, or `None` for a folder, which holds playlists rather than
    /// tracks. The settings keep a pin's id as text, so this reads it back.
    pub fn of_pin(pin: &Pin) -> Option<Self> {
        let stored = || crate::pinned_item(pin);
        let origin = match pin.kind {
            PinKind::Album => Origin::album(stored()),
            PinKind::Playlist => Origin::playlist(stored()),
            PinKind::Artist => Origin::artist(stored()),
            PinKind::Song => Origin::radio(&crate::pinned_track(pin)),
            PinKind::Liked => Origin::saved(),
            // A station is tuned in rather than fetched, so its origin is one nothing loads, and
            // its address serves only to tell two stations apart
            PinKind::Station => Origin::of(Whence::Local, stored()),
            PinKind::Folder => return None,
        };
        Some(origin.named(pin.title.clone()))
    }
}

/// What a queue fetch reads: a whole collection, or songs by their ids in the order they go in.
enum Wanted {
    Collection(Origin),
    Songs(Vec<TrackId>),
}

/// A station the queue was started from: the collection its tracks are tagged with, and the
/// continuation its next stretch is fetched with.
#[derive(Clone, PartialEq)]
struct Station {
    origin: Origin,
    rest: station::Station,
}

impl Station {
    /// A radio or DJ set that the provider continues at `next`.
    fn of(origin: Origin, next: station::Next) -> Self {
        Self {
            rest: station::Station::new(origin.id.to_string(), next),
            origin,
        }
    }
}

/// Where files dropped on the queue go: `gap` upcoming tracks in, before the track whose queue
/// uid is `before`. The uid wins once the files are read, since the queue may have moved on.
struct DropAt {
    gap: usize,
    before: Option<String>,
}

impl DropAt {
    /// The gap to use now. Files dropped before a track that has since started or played go to
    /// the front of what is upcoming, and the recorded gap stands when the track is gone.
    fn resolve(&self, queue: &Queue) -> usize {
        let Some(before) = &self.before else {
            return self.gap;
        };
        match queue.position(before) {
            Some(crate::QueuePosition::Upcoming(at)) => at,
            Some(crate::QueuePosition::Current | crate::QueuePosition::Past(_)) => 0,
            None => self.gap,
        }
    }
}

/// A file handed in from the OS that could not be read as a track.
struct Unread {
    name: String,
    /// What the system said when the file was looked up, or `None` when the file is there but
    /// is not audio Sonora can read.
    error: Option<String>,
}

impl Unread {
    /// Names the file at `path` and keeps the error if it could not be reached at all.
    fn of(path: &Path) -> Self {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let error = std::fs::metadata(path).err().map(|error| error.to_string());
        Self { name, error }
    }
}

/// Notified on every position report, from the engine here or from the device being steered,
/// in place of `Playback`. It holds nothing; an observer reads the time from `Playback`, and
/// anything that draws or counts the position observes both.
pub struct PositionTick;

/// Everything the UI knows about what is playing, and the only thing that drives an engine.
/// Holds one engine for the streaming provider and one for local files, a `Queue` for what
/// comes next, and a clock for the position between the engine's reports. Views act through
/// its methods; the engine answers through `on_backend_event`; nothing else touches a `Player`.
pub struct Playback {
    state: PlaybackState,
    /// The last position the engine reported, or the one asked of it.
    position: Duration,
    clock: LiveClock,
    /// Notified on each position report, which notifies nothing else.
    ticks: Entity<PositionTick>,
    track: Option<Track>,
    /// What a radio station says it plays, laid over `track` while that station plays.
    on_air: OnAir,
    engine: Option<Box<dyn Player>>,
    local_engine: Option<Box<dyn Player>>,
    session: Entity<Session>,
    queue: Entity<Queue>,
    settings: Entity<AppSettings>,
    level: f32,
    mute: MuteMemory,
    /// The level the volume slider is being dragged to, heard and shown but not yet saved.
    sliding: Option<Slide>,
    normalisation: bool,
    gapless: bool,
    transcode: Transcode,
    quality: Quality,
    /// Whether tracks that played are cached in `vault`, so playing one again downloads nothing.
    keep_tracks: bool,
    /// How many gigabytes the cache in `vault` may take.
    cache_gb: u32,
    /// Where tracks are kept, the downloads and the cache, shared with every engine.
    vault: Arc<Vault>,
    /// Reads the vault's master key from the keychain. The vault keeps nothing until it ends.
    _unlock: Task<()>,
    /// Evicts what no longer fits after the cache limit came down.
    resize: Option<Task<()>>,
    /// What the cache and the downloads take on disk, in bytes, as last measured.
    usage: Option<(u64, u64)>,
    /// Measures the vault, or clears its cache and then measures it.
    measuring: Option<Task<()>>,
    /// The `state::Equalizer`'s reader, shared with every engine started here, so a change
    /// reaches the output without a restart.
    equalizer: music::Equalizer,
    /// Shared with every engine like the equalizer's reader, and read only while watched.
    meter: Meter,
    /// Shared with every engine like the meter, so the equalizer screen can hear the music ahead
    /// of the equalizer.
    analyzer: Analyzer,
    /// What the engines reported about the sound of the last few tracks they opened, newest
    /// last, for the signal path.
    signals: VecDeque<(TrackId, TrackSignal)>,
    repeat: Repeat,
    radio: bool,
    /// The track the current similar-tracks suggestions were drawn from.
    seeded: Option<TrackId>,
    /// The station the queue is playing, while the provider has more of it.
    station: Option<Station>,
    /// The fetch of the station's next stretch; done once it lands, so one runs at a time.
    topping: Option<Task<()>>,
    /// Continuations in a row that brought no track the queue had not already heard.
    dry: u8,
    /// The streaming engine's event pump; dropping it stops listening.
    task: Option<Task<()>>,
    local_task: Option<Task<()>>,
    /// The pending load, held through its debounce; a newer load cancels it.
    load: Option<Task<()>>,
    /// The collection being fetched to start or extend the queue.
    fetch: Option<Task<()>>,
    /// The collection a press is waiting on and whether it asked for shuffle. It means
    /// something only while `fetch` holds the load.
    sought: Option<(Origin, bool)>,
    /// The collection last fetched for a play button, before or after its press.
    warm: Option<Warm>,
    enqueue: Option<Task<()>>,
    suggest: Option<Task<()>>,
    /// The track the engine was asked to fetch ahead, so it is asked once.
    preloaded: Option<Preloaded>,
    /// When the user last skipped, for telling a burst of skips from one.
    skipped: Option<Instant>,
    /// No load goes out before this after a track failed, so a bad key cannot be hammered.
    blocked_until: Option<Instant>,
    /// Loads that failed since audio last played or the user last chose a track.
    failures: u8,
    /// Loads the provider turned down for now since audio last played or the user last picked a
    /// track. It sets how long the next retry waits.
    throttles: u8,
    /// When the engine last reported a pause. It is wall-clock time so a suspend counts toward
    /// `STALE_PAUSE`, and a clock set back counts as stale.
    paused_at: Option<SystemTime>,
    refused: Option<Refusal>,
    /// Where the restored track resumes. Set until the engine has it ready or the user plays.
    resume_at: Option<Duration>,
    /// The seek the engine is carrying out while playing. One is in flight at a time: the clock
    /// waits at its target until the engine reports audio from there, and position reports
    /// from before it are ignored.
    seek_in_flight: Option<Duration>,
    /// The latest seek asked for while one was in flight. It goes out when that one lands, so
    /// a burst of seeks costs the engine two rather than one per click.
    seek_next: Option<Duration>,
    /// Position reports seen while a seek is in flight.
    stale_positions: u8,
    /// Where the last seek asked to go, until the engine reports where it landed.
    seek_target: Option<Duration>,
    intent: Intent,
    /// When the user last pressed play or pause, until the engine reports the state they asked
    /// for. Engines answer each press in order, so a quick pause and play gets a late `Paused`
    /// after the play, which must not overwrite `intent`.
    pressed: Option<Instant>,
    /// Whether the engine holds the restored track paused at `resume_at`, so play is instant.
    resume_ready: bool,
    /// Whether playback stopped on a stale session and continues once it reconnects.
    awaiting_reconnect: bool,
    /// The position last written to settings for resuming.
    stored: Duration,
    sleep: Option<Sleep>,
    sleep_task: Option<Task<()>>,
    /// The task still reading files, which the next batch waits for.
    pending_open: Option<Task<()>>,
    /// Set while the files of an open have not yet started anything, so the first readable
    /// batch of the burst plays even when it arrives as a tail.
    opening: bool,
    /// The device network, asked whether another device has playback to steer.
    devices: Option<WeakEntity<Devices>>,
    /// Whether the call being carried out is this app's own doing, which never steers.
    local: bool,
    /// How many seeks the listener asked for, which a Sonora Session watches to share them. Seeks
    /// made for the session itself, through `locally`, are not counted.
    seeks: u64,
    /// How many tracks played out to their end, which a Sonora Session tells apart from the
    /// listener moving on.
    ends: u64,
    /// How many tracks were given up on after failing to load, which a Sonora Session tells
    /// apart from the listener moving on, so one member's failure never skips the song for
    /// everyone.
    fails: u64,
    /// The track given up on last, which a Sonora Session matches against the song it plays.
    given_up: Option<TrackId>,
    /// How many times something was started or asked for, so work that gathers tracks for a
    /// while can tell whether the listener moved on before it finished.
    starts: u64,
    /// Where the music of the track with this id starts after a section SponsorBlock skips from
    /// its opening. The previous button counts its restart window from there.
    lead_in: Option<(String, Duration)>,
}

impl EventEmitter<PlaybackEvent> for Playback {}

impl Playback {
    pub fn new(
        session: Entity<Session>,
        queue: Entity<Queue>,
        settings: Entity<AppSettings>,
        equalizer: &Entity<Equalizer>,
        cx: &mut Context<Self>,
    ) -> Self {
        // An engine can run a program of its own, as Soloist does. Letting go of the engine
        // stops it, and the app waits for that before it is gone.
        cx.on_app_quit(|this, _| {
            this.task = None;
            this.engine = None;
            soloist::stopped()
        })
        .detach();
        cx.subscribe(&session, |this, session, event, cx| match event {
            SessionEvent::SignedIn => {
                let Some(playback) = session.read(cx).playback() else {
                    if session.read(cx).local_only() {
                        this.adopt(cx);
                    }
                    return;
                };
                // an engine left from playing offline hands its track over where it stands
                match this.engine.is_some() && !this.local_active() {
                    true => this.rebind(playback, cx),
                    false => this.start_engine(playback, cx),
                }
                this.adopt(cx);
            }
            SessionEvent::Reconnected => {
                let Some(playback) = session.read(cx).playback() else {
                    return;
                };
                this.rebind(playback, cx);
            }
            SessionEvent::SignedOut => this.teardown(cx),
            // The online engine gives way to the one that plays downloads, picking the current
            // track up where it was. A provider with none stops streaming altogether.
            SessionEvent::WentOffline => match session.read(cx).playback() {
                Some(playback) if this.local_active() => this.start_engine(playback, cx),
                Some(playback) => this.rebind(playback, cx),
                None => this.teardown(cx),
            },
            SessionEvent::LocalChanged => {
                if this.local_engine.is_none()
                    && let Some(playback) = session.read(cx).local_playback()
                {
                    this.start_local_engine(playback, cx);
                }
                this.refresh_local_metadata(cx);
            }
        })
        .detach();
        // An account out of reach still plays its downloads, through an engine the session builds
        // from the stored sign-in alone.
        cx.observe(&session, |this, session, cx| {
            let session = session.read(cx);
            if this.engine.is_none()
                && matches!(session.state(), SessionState::Offline(_))
                && let Some(playback) = session.playback()
            {
                this.start_engine(playback, cx);
            }
        })
        .detach();
        cx.observe(&queue, |this, _, cx| {
            this.continue_station(cx);
            this.suggest_similar(false, cx);
            if let Some(engine) = this.active_engine() {
                this.line_up(engine, cx);
            }
        })
        .detach();

        let level = settings.read(cx).volume();
        let normalisation = settings.read(cx).normalisation();
        let gapless = settings.read(cx).gapless();
        let transcode = settings.read(cx).transcode();
        let quality = settings.read(cx).quality();
        let keep_tracks = settings.read(cx).keep_tracks();
        let cache_gb = settings.read(cx).cache_gb();
        let vault = Arc::new(Vault::standard(crate::vault::bytes(cache_gb)));
        vault.set_caching(keep_tracks);
        let unlock = crate::vault::unlock(vault.clone(), cx);
        let (equalizer, meter) = (equalizer.read(cx).reader(), equalizer.read(cx).meter());
        let repeat = settings.read(cx).repeat();
        let radio = settings.read(cx).radio();

        let mut playback = Self {
            state: PlaybackState::Idle,
            position: Duration::ZERO,
            clock: LiveClock::new(),
            ticks: cx.new(|_| PositionTick),
            track: None,
            engine: None,
            local_engine: None,
            session,
            queue,
            settings,
            level,
            mute: MuteMemory::default(),
            sliding: None,
            normalisation,
            gapless,
            transcode,
            quality,
            keep_tracks,
            cache_gb,
            vault,
            _unlock: unlock,
            resize: None,
            usage: None,
            measuring: None,
            equalizer,
            meter,
            analyzer: Analyzer::default(),
            signals: VecDeque::new(),
            repeat,
            radio,
            seeded: None,
            station: None,
            topping: None,
            dry: 0,
            task: None,
            local_task: None,
            load: None,
            fetch: None,
            sought: None,
            warm: None,
            enqueue: None,
            suggest: None,
            preloaded: None,
            skipped: None,
            blocked_until: None,
            failures: 0,
            throttles: 0,
            paused_at: None,
            refused: None,
            resume_at: None,
            seek_in_flight: None,
            seek_next: None,
            stale_positions: 0,
            on_air: OnAir::default(),
            seek_target: None,
            intent: Intent::Pause,
            pressed: None,
            resume_ready: false,
            awaiting_reconnect: false,
            stored: Duration::ZERO,
            sleep: None,
            sleep_task: None,
            pending_open: None,
            opening: false,
            devices: None,
            local: false,
            seeks: 0,
            starts: 0,
            ends: 0,
            fails: 0,
            given_up: None,
            lead_in: None,
        };
        // Start the local engine at startup so files can play before the first scan.
        if let Some(factory) = playback.session.read(cx).local_playback() {
            playback.start_local_engine(factory, cx);
        }
        playback
    }

    /// Takes the device network, which tells whether another device has playback to steer.
    pub(crate) fn set_devices(&mut self, devices: WeakEntity<Devices>) {
        self.devices = Some(devices);
    }

    /// Runs `act` as this app's own doing, on the engine here even while another device has
    /// playback. What the device network asks of this app goes through it, which also keeps it
    /// from reading `Devices`, as that is being updated when such a request comes in.
    pub(crate) fn locally(
        &mut self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        self.local = true;
        act(self, cx);
        self.local = false;
    }

    /// The device network and the other device that has playback, when one does and a user action
    /// is to reach it instead of the engine here.
    fn steering(&self, cx: &App) -> Option<(Entity<Devices>, Elsewhere)> {
        if self.local {
            return None;
        }
        let devices = self.devices.as_ref()?.upgrade()?;
        let steered = devices.read(cx).steered()?;
        Some((devices, steered))
    }

    /// The other device that has playback, which is shown in place of this app's own track.
    pub fn steered(&self, cx: &App) -> Option<Elsewhere> {
        self.steering(cx).map(|(_, steered)| steered)
    }

    /// The active queue for every consumer, selected once from local or remote playback.
    pub fn shown_queue(&self, cx: &App) -> crate::QueueView {
        let mut view = crate::QueueView::new(
            self.queue.clone(),
            self.steering(cx),
            matches!(self.state(), PlaybackState::Playing),
            cx,
        );
        // The DJ keeps what it plays next to itself, as its own app does, so only what plays
        // now shows
        if self.dj(cx).is_some() {
            view.sections = view
                .sections
                .without(|position| position != crate::QueuePosition::Current);
        }
        view
    }

    /// The track the player shows: the other device's while one is steered, else this app's own.
    pub fn shown_track(&self, cx: &App) -> Option<Track> {
        match self.steering(cx) {
            Some((devices, _)) => devices.read(cx).queue_tracks(crate::QueuePosition::Current),
            None => self.track.clone(),
        }
    }

    /// Whether [`Self::shown_track`] has a track, without copying it.
    /// How the shown track is listened to, the other device's while one is steered, without
    /// copying this app's own track out.
    pub fn shown_listen_mode(&self, cx: &App) -> ListenMode {
        match self.steering(cx) {
            Some((devices, _)) => ListenMode::of(
                devices
                    .read(cx)
                    .queue_tracks(crate::QueuePosition::Current)
                    .as_ref(),
            ),
            None => self.listen_mode(),
        }
    }

    pub fn has_shown_track(&self, cx: &App) -> bool {
        match self.steering(cx) {
            Some((devices, _)) => devices
                .read(cx)
                .has_queue_track(crate::QueuePosition::Current),
            None => self.track.is_some(),
        }
    }

    /// Who queued the shown track by hand, when the queue knows them by name. A track that plays
    /// on from an album or a playlist names nobody, even where the playlist credits whoever added
    /// it, so in a Jam this always answers who picked the song.
    pub fn shown_adder(&self, cx: &App) -> Option<Arc<Contributor>> {
        let queued = match self.steering(cx) {
            Some((_, remote)) => remote
                .state
                .track
                .as_ref()
                .is_some_and(|track| track.queued),
            None => self.queue.read(cx).kind(QueuePosition::Current) == Some(QueueKind::Queued),
        };
        if !queued {
            return None;
        }
        self.shown_track(cx)?
            .meta
            .added_by
            .clone()
            .filter(|added| !added.name.is_empty() && added.name != added.id)
    }

    /// How far into the shown track playback is, and how long that track is.
    pub fn shown_time(&self, cx: &App) -> (Duration, Duration) {
        match self.steered(cx) {
            Some(remote) => {
                let duration = match remote.state.duration.is_zero() {
                    true => self
                        .shown_track(cx)
                        .map_or(Duration::ZERO, |track| track.duration),
                    false => remote.state.duration,
                };
                (remote.state.live_position(), duration)
            }
            None => (
                self.position,
                self.track
                    .as_ref()
                    .map_or(Duration::ZERO, |track| track.duration),
            ),
        }
    }

    /// The volume the controls show and change, on the other device while one is steered.
    pub fn shown_volume(&self, cx: &App) -> f32 {
        if let Some(slide) = &self.sliding {
            return slide.level;
        }
        self.steered(cx)
            .map_or(self.level, |steered| steered.device.volume)
    }

    /// Sends the command `make` builds to the other device that has playback, if one does, and
    /// says whether it did. A caller that got `true` leaves its own engine and queue alone.
    fn steer(&self, make: impl FnOnce(&Elsewhere) -> Command, cx: &App) -> bool {
        let Some((devices, steered)) = self.steering(cx) else {
            return false;
        };
        devices.read(cx).control(&steered.device.id, make(&steered));
        true
    }

    /// Has `Devices` carry out `act` on the other device that has playback, if one does, and says
    /// whether it did. The device shows the outcome at once rather than once it reports it.
    fn steer_shown(
        &self,
        act: impl FnOnce(&mut Devices, &Elsewhere, &mut Context<Devices>),
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((devices, steered)) = self.steering(cx) else {
            return false;
        };
        devices.update(cx, |devices, cx| act(devices, &steered, cx));
        cx.notify();
        true
    }

    /// Plays or pauses the other device that has playback, if one does, and says whether it did.
    /// The device shows the new state at once rather than once it reports it.
    fn steer_playing(&self, playing: bool, cx: &mut Context<Self>) -> bool {
        let Some((devices, steered)) = self.steering(cx) else {
            return false;
        };
        devices.update(cx, |devices, cx| {
            devices.set_playing(&steered.device.id, playing, cx)
        });
        cx.notify();
        true
    }

    /// Has the other device that has playback start the track at `index` of `tracks`, from the
    /// collection `origin` names, and says whether it did. A local file has no place there and
    /// plays here. The tracks after it go along for a device that cannot read the collection
    /// itself, such as a cast screen. While the queue shuffles, every other track goes in a
    /// shuffled order, since a shuffled start may pick any track to begin with.
    fn hand_over(
        &self,
        tracks: &[Track],
        index: usize,
        origin: Option<&Origin>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = tracks
            .get(index)
            .and_then(|track| track.provider_id())
            .map(str::to_owned)
        else {
            return false;
        };
        let shuffled = self.queue.read(cx).shuffle();
        let mut upcoming: Vec<_> = tracks
            .iter()
            .enumerate()
            .filter(|(at, _)| *at > index || shuffled && *at != index)
            .filter_map(|(_, track)| track.provider_id())
            .map(|id| connect::QueuedTrack::new(id.to_owned(), false))
            .collect();
        // a device that plays these as given would otherwise play them in order while this app
        // shuffles
        if shuffled {
            fastrand::shuffle(&mut upcoming);
        }
        let context = origin.and_then(|origin| match origin.whence {
            Whence::Radio => Some(connect::Collection::Radio(origin.id.to_string())),
            Whence::CollectionRadio(seed) => Some(connect::Collection::CollectionRadio(
                seed,
                origin.id.to_string(),
            )),
            _ => collection_of(origin),
        });
        self.start_elsewhere(
            connect::Snapshot {
                context,
                track: Some(connect::QueuedTrack::new(id, false)),
                upcoming,
                playing: true,
                ..Default::default()
            },
            tracks,
            cx,
        )
    }

    /// Sends one start to the active device, if another one has playback. `tracks` are the songs
    /// it names, which the active device shows before it reports them.
    fn start_elsewhere(
        &self,
        state: connect::Snapshot,
        tracks: &[Track],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(devices) = self
            .devices
            .as_ref()
            .and_then(|devices| devices.upgrade())
            .filter(|_| !self.local)
        else {
            return false;
        };
        let Some(remote) = devices.read(cx).steered() else {
            return false;
        };
        let start = connect::Start {
            state: Arc::new(state),
            restart: true,
            ..Default::default()
        };
        devices.update(cx, |devices, cx| {
            devices.start_device(&remote.device.id, start, tracks, cx)
        });
        cx.notify();
        true
    }

    /// The album or playlist the current track plays inside while the queue follows its own
    /// order. A shuffled queue or a track queued on its own plays outside it.
    fn collection_for(&self, id: &TrackId, cx: &App) -> Option<connect::Collection> {
        let queue = self.queue.read(cx);
        let current = queue.current()?.id.as_ref() == Some(id);
        if !current || queue.shuffle() || queue.place().is_none() {
            return None;
        }
        collection_of(queue.origin()?).filter(|collection| {
            matches!(
                collection,
                connect::Collection::Album(_) | connect::Collection::Playlist(_)
            )
        })
    }

    /// Plays a track the user picked, from its start.
    pub fn play(&mut self, track: &Track, cx: &mut Context<Self>) {
        self.load_after(track, Start::Pick, cx);
    }

    /// The engine a track id belongs to: local files have their own.
    fn engine_for(&self, id: &TrackId) -> Option<&dyn Player> {
        match id.plays_locally() {
            true => self.local_engine.as_deref(),
            false => self.engine.as_deref(),
        }
    }

    fn active_engine(&self) -> Option<&dyn Player> {
        self.engine_for(self.track.as_ref()?.id.as_ref()?)
    }

    /// The spectrum of the music on its way into the equalizer, on every output.
    pub fn analyzer(&self) -> &Analyzer {
        &self.analyzer
    }

    /// The playing engine's spectrum, set to hear the track before or after the volume as the
    /// visualizer setting asks. Unavailable while another device has playback.
    pub fn spectrum(&self, cx: &App) -> Option<Spectrum> {
        if self.steered(cx).is_some() {
            return None;
        }
        let spectrum = self.active_engine()?.spectrum()?;
        spectrum.set_absolute(self.settings.read(cx).visualizer_absolute());
        Some(spectrum)
    }

    /// For the signal path, `None` while no engine is up for the track loaded now. Otherwise
    /// what its engine reported about the track's sound, `None` inside until it opened it.
    pub fn track_signal(&self) -> Option<Option<&TrackSignal>> {
        let id = self.track.as_ref()?.id.as_ref()?;
        self.engine_for(id)?;
        Some(
            self.signals
                .iter()
                .rev()
                .find(|(known, _)| known == id)
                .map(|(_, track)| track),
        )
    }

    /// Keeps what an engine reported about the sound of track `id`, in place of any older
    /// report for it.
    fn learn_signal(&mut self, id: TrackId, track: TrackSignal, cx: &mut Context<Self>) {
        self.signals.retain(|(known, _)| *known != id);
        if self.signals.len() == SIGNALS {
            self.signals.pop_front();
        }
        self.signals.push_back((id, track));
        cx.notify();
    }

    /// Pauses the engine the new track does not belong to, so the two never sound at once. A
    /// station that played there is stopped, or its broadcast would keep downloading.
    fn silence_other(&self, id: &TrackId) {
        let other = match id.plays_locally() {
            true => self.engine.as_deref(),
            false => self.local_engine.as_deref(),
        };
        let Some(engine) = other else {
            return;
        };
        match self.listen_mode().holds_place() {
            true => engine.pause(),
            false => engine.stop(),
        }
    }

    /// Fetches a track ahead, as when the pointer rests on its row, so playing it starts at
    /// once. Asked once per track; the current track is never preloaded.
    pub fn preload(&mut self, track: &Track) {
        self.preload_internal(track, false);
    }

    fn preload_internal(&mut self, track: &Track, segue: bool) {
        if !ListenMode::of(Some(track)).fetches_ahead() {
            return;
        }
        let Some(id) = track.id.as_ref() else {
            return;
        };
        if self.engine_for(id).is_none() {
            return;
        }
        if !track.playable || self.track.as_ref().and_then(|track| track.id.as_ref()) == Some(id) {
            return;
        }
        // A gapless join only ever happens inside one engine. Lining a track up in the engine
        // the current track does not play through would join it to whatever that engine last
        // held, and the load that follows would resume that track instead of this one.
        let segue = segue && id.plays_locally() == self.local_active();
        if self
            .preloaded
            .as_ref()
            .is_some_and(|held| held.id == *id && (held.segue || !segue))
        {
            return;
        }
        self.preloaded = Some(Preloaded {
            id: id.clone(),
            segue,
        });
        let Some(engine) = self.engine_for(id) else {
            return;
        };
        if let Err(error) = engine.preload(id, segue) {
            self.preloaded = None;
            log::warn!("playback: cannot preload {}: {error:#}", track.name);
        }
    }

    fn load_after(&mut self, track: &Track, start: Start, cx: &mut Context<Self>) {
        self.load_from(track, Duration::ZERO, start, cx);
    }

    /// Loads a track to play from `at`, after the debounce `start` asks for. The state reads
    /// Loading from here until the engine reports audio; a refusal or an unplayable track fails
    /// without reaching the engine.
    fn load_from(&mut self, track: &Track, at: Duration, start: Start, cx: &mut Context<Self>) {
        let Some(id) = track.id.clone() else {
            return self.failed(format!("{} has no track id", track.name), cx);
        };
        // a station is heard where its broadcast is now, wherever a resume or a session says
        let at = match ListenMode::of(Some(track)).holds_place() {
            true => at,
            false => Duration::ZERO,
        };
        let is_local = id.plays_locally();
        if !is_local {
            match self.refused {
                Some(Refusal::Keys) => return self.refuse(cx),
                Some(Refusal::SignIn) => return self.gate(cx),
                Some(Refusal::Plan(upgrade)) => return self.unsubscribed(upgrade, cx),
                None => {}
            }
        }
        if !track.playable {
            return self.unavailable(track, cx);
        }
        if let Some(reason) = self.reason(&id, cx) {
            return Self::unreachable(reason, start, cx);
        }
        if self.engine_for(&id).is_none() {
            return;
        }
        self.silence_other(&id);
        if !matches!(start, Start::Segue | Start::Retry) {
            self.failures = 0;
        }
        if start == Start::Pick {
            self.throttles = 0;
        }

        // a station tuned in again starts bare, rather than as the song it last named
        self.track = Some(self.on_air.reset(track));
        self.state = PlaybackState::Loading;
        self.position = at;
        self.clock.reset(at, false);
        self.preloaded = None;
        self.resume_at = None;
        self.seek_in_flight = None;
        self.seek_next = None;
        self.seek_target = None;
        self.intent = Intent::Play;
        self.resume_ready = false;
        cx.notify();

        let wait = self
            .blocked_until
            .and_then(|until| until.checked_duration_since(Instant::now()))
            .unwrap_or_default()
            .max(start.debounce());

        self.load = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                if this.intent == Intent::Pause {
                    return this.hold(at, cx);
                }
                let Some(engine) = this.engine_for(&id) else {
                    return;
                };
                this.line_up(engine, cx);
                engine.within(this.collection_for(&id, cx).as_ref());
                if let Err(error) = engine.load(&id, at, start == Start::Segue) {
                    let reason = crate::blamed(&error, cx);
                    this.failed(reason, cx);
                }
            })
            .ok();
        }));
    }

    /// Replaces the queue with `tracks` and plays the one at `index` if it is playable.
    pub fn start(
        &mut self,
        tracks: Vec<Track>,
        index: usize,
        origin: Option<Origin>,
        cx: &mut Context<Self>,
    ) {
        if tracks.get(index).is_some_and(|track| !track.playable) {
            return;
        }
        self.fetch = None;
        self.begin(tracks, index, origin, LeadIns::Filled, cx);
    }

    /// Plays `track` on its own from `at`, as a page plays a song from one of its moments. A
    /// seek after `start` would be lost while the track loads. Another device that has
    /// playback starts the song from its beginning.
    pub fn start_from(&mut self, track: Track, at: Duration, cx: &mut Context<Self>) {
        if !track.playable {
            return;
        }
        self.fetch = None;
        self.begin_at(vec![track], 0, None, at, LeadIns::Filled, cx);
    }

    /// Replaces the queue with `tracks` and plays the one at `index` here from `at`, as another
    /// device handed it over.
    pub(crate) fn start_at(
        &mut self,
        tracks: Vec<Track>,
        index: usize,
        origin: Option<Origin>,
        at: Duration,
        cx: &mut Context<Self>,
    ) {
        self.fetch = None;
        // A DJ set and any speech it carries play in the order they were laid out
        let ordered = origin
            .as_ref()
            .is_some_and(|origin| self.dj_of(origin, cx).is_some())
            || tracks
                .iter()
                .any(|track| track.id.as_ref().is_some_and(|id| self.speaks(id, cx)));
        if ordered {
            self.play_in_order(cx);
        }
        let Some(track) = self
            .queue
            .update(cx, |queue, cx| queue.start(tracks, index, origin, cx))
        else {
            return;
        };
        self.leave_station();
        self.load_from(&track, at, Start::Pick, cx);
    }

    /// Replaces the queue with `tracks` and plays the first playable one, or a random one when
    /// shuffle is on.
    pub fn start_any(
        &mut self,
        tracks: Vec<Track>,
        origin: Option<Origin>,
        cx: &mut Context<Self>,
    ) {
        let index = self.opener(&tracks, cx).unwrap_or_default();
        self.start(tracks, index, origin, cx);
    }

    /// Turn shuffle on and start the tracks from a random playable one.
    pub fn shuffle_any(
        &mut self,
        tracks: Vec<Track>,
        origin: Option<Origin>,
        cx: &mut Context<Self>,
    ) {
        if self.opener(&tracks, cx).is_some() {
            self.queue
                .update(cx, |queue, cx| queue.set_shuffle(true, cx));
        }
        self.start_any(tracks, origin, cx);
    }

    /// Which of `tracks` a collection opens with.
    fn opener(&self, tracks: &[Track], cx: &Context<Self>) -> Option<usize> {
        let playable = startable(tracks, |track| self.unreachable_reason(track, cx).is_none());
        match self.queue.read(cx).shuffle() {
            true => fastrand::choice(&playable).copied(),
            false => playable.first().copied(),
        }
    }

    /// Plays `seed` now and fills the queue behind it with its radio once that arrives.
    pub fn play_radio(&mut self, seed: &Track, cx: &mut Context<Self>) {
        let Some(id) = seed.id.clone() else {
            return self.failed(format!("{} has no track id", seed.name), cx);
        };
        if !seed.playable {
            return self.unavailable(seed, cx);
        }
        // a station has no radio of songs like it, so it plays on its own
        if ListenMode::of(Some(seed)).live() {
            return self.start(vec![seed.clone()], 0, None, cx);
        }

        let origin = Origin::radio(&id).named(seed.name.clone());
        if self.client_for(Shelf::of_track(&id), cx).is_none() {
            return;
        }
        let radio = self.features(Shelf::of_track(&id), cx).get::<dyn Radio>();

        self.fetch = None;
        if !self.begin(
            vec![seed.clone()],
            0,
            Some(origin.clone()),
            LeadIns::Filled,
            cx,
        ) {
            return;
        }

        let seed_id = seed.id.clone();
        let title = seed.name.clone();
        self.sought = None;
        // A provider that seeds no station plays the track on its own.
        let Some(radio) = radio else {
            return;
        };
        self.starts += 1;
        self.fetch = Some(Io::global(cx).load(
            async move {
                let (mut tracks, next) = radio.track_radio(&id.to_string(), None).await?;
                tracks.retain(|track| track.id != seed_id && track.playable);
                Ok((tracks, next.map(station::Next::Provider)))
            },
            move |this, loaded, cx| match loaded {
                Ok((tracks, next)) if this.origin(cx) == Some(&origin) => {
                    this.station = next.map(|next| Station::of(origin.clone(), next));
                    this.queue
                        .update(cx, |queue, cx| queue.extend_context(tracks, origin, cx));
                }
                Ok(_) => {}
                Err(error) => {
                    log::error!("playback: cannot load radio queue: {error:#}");
                    crate::noted(&error, cx);
                    if this.origin(cx) == Some(&origin) {
                        Toasts::about(Outcome::Failed, "toast-radio-failed", title, cx);
                    }
                }
            },
            cx,
        ));
    }

    /// Appends a track, or starts playing it when nothing is queued.
    pub fn enqueue(&mut self, track: Track, cx: &mut Context<Self>) {
        self.enqueue_tracks(vec![track], None, QueuePlacement::End, cx);
    }

    pub fn play_next(&mut self, track: Track, cx: &mut Context<Self>) {
        self.enqueue_tracks(vec![track], None, QueuePlacement::Next, cx);
    }

    /// Queues a track after everything already lined up, or starts playing it when nothing is.
    pub fn play_last(&mut self, track: Track, cx: &mut Context<Self>) {
        self.enqueue_tracks(vec![track], None, QueuePlacement::Last, cx);
    }

    /// Places tracks the user picked and says where they went, naming one track and counting
    /// several. Nothing is said when they start playback instead, since playing is the answer.
    pub fn enqueue_tracks(
        &mut self,
        tracks: Vec<Track>,
        origin: Option<Origin>,
        placement: QueuePlacement,
        cx: &mut Context<Self>,
    ) {
        let count = tracks.len();
        let named = match tracks.as_slice() {
            [only] => Some((only.name.clone(), song_target(only))),
            _ => None,
        };
        if count == 0 {
            return;
        }
        let Some(placed) = self.place(tracks, origin, placement, cx) else {
            return;
        };
        match named {
            Some((name, target)) => {
                if let Some(key) = placed.toast("track") {
                    Toasts::linked(Outcome::Done, key, name, target, cx);
                }
            }
            None => {
                if let Some(key) = placed.toast("tracks") {
                    Toasts::post(Toast::new(Outcome::Done, key).count(count), cx);
                }
            }
        }
    }

    /// The occurrence id of a queue row, for callers that address edits by id. A queue shown by
    /// another device has no local ids to give out.
    pub fn queue_uid(&self, position: QueuePosition, cx: &App) -> Option<String> {
        if self.steered(cx).is_some() {
            return None;
        }
        self.queue.read(cx).uid(position).map(str::to_owned)
    }

    /// Removes the upcoming queue row with `uid`, saying whether it was there. The current and
    /// past rows cannot be removed.
    pub fn remove_queued(&mut self, uid: &str, cx: &mut Context<Self>) -> bool {
        if self.steered(cx).is_some() {
            return false;
        }
        let Some(index) = self
            .queue
            .read(cx)
            .position(uid)
            .and_then(QueuePosition::upcoming)
        else {
            return false;
        };
        self.queue.update(cx, |queue, cx| {
            queue.remove(QueuePosition::Upcoming(index), cx)
        });
        true
    }

    /// Moves the upcoming row with `uid` to `gap`, saying whether it could be moved.
    pub fn move_queued(&mut self, uid: &str, gap: usize, cx: &mut Context<Self>) -> bool {
        if self.steered(cx).is_some() {
            return false;
        }
        let Some(from) = self
            .queue
            .read(cx)
            .position(uid)
            .and_then(QueuePosition::upcoming)
        else {
            return false;
        };
        self.queue
            .update(cx, |queue, cx| queue.move_upcoming_to_gap(from, gap, cx));
        true
    }

    /// Drops everything queued after the current track, the same as the queue's Clear button.
    /// Does nothing while another device has playback.
    pub fn clear_queued(&mut self, cx: &mut Context<Self>) {
        if self.steered(cx).is_some() {
            return;
        }
        self.queue.update(cx, |queue, cx| queue.clear_upcoming(cx));
    }

    /// Puts tracks into the queue at `placement` without a word, or starts playing them when
    /// nothing is queued. While another device has playback they go to the end of its queue
    /// instead. Returns where they went, for the toast, or `None` when they started playback or
    /// went nowhere.
    fn place(
        &mut self,
        tracks: Vec<Track>,
        origin: Option<Origin>,
        placement: QueuePlacement,
        cx: &mut Context<Self>,
    ) -> Option<QueuePlacement> {
        let playing = self.queue.read(cx).current().is_some();
        if tracks.is_empty() {
            return playing.then_some(placement);
        }
        // the device that plays keeps its own queue, whatever this one holds
        if let Some(sent) = self.queue_elsewhere(&tracks, cx) {
            let placed = match placement {
                QueuePlacement::Gap(gap) => QueuePlacement::Gap(gap),
                _ => QueuePlacement::End,
            };
            return sent.then_some(placed);
        }
        let (tracks, _) = self.voiced(tracks, 0, origin.as_ref(), LeadIns::Filled, cx);
        if self.mixes(&tracks, cx) {
            return None;
        }
        // a queued DJ set plays in order too, so repeat cannot hold it on one song
        if playing
            && origin
                .as_ref()
                .is_some_and(|origin| self.dj_of(origin, cx).is_some())
        {
            self.play_in_order(cx);
        }
        if !playing {
            self.begin(tracks, 0, origin, LeadIns::Filled, cx);
            return None;
        }
        // In a Jam a song the listener queues names them, as it does for everyone else. A song
        // the device network queues here comes from inside an update of `Devices`, which cannot
        // be read then, and it already names whoever queued it.
        let you = match (placement, self.local) {
            (QueuePlacement::Last, _) | (_, true) => None,
            _ => self
                .devices
                .as_ref()
                .and_then(WeakEntity::upgrade)
                .and_then(|devices| devices.read(cx).you()),
        };
        let tracks = tracks.into_iter().map(|mut track| {
            if track.meta.added_by.is_none() {
                track.meta.edit(|meta| meta.added_by.clone_from(&you));
            }
            track
        });
        self.queue
            .update(cx, |queue, cx| queue.insert(tracks, origin, placement, cx));
        Some(placement)
    }

    /// Adds tracks to the end of the queue of the other device that has playback, and says
    /// whether all of them went. `None` while no other device is steered. Local files have no
    /// place there, so they stay behind with a toast saying so.
    fn queue_elsewhere(&self, tracks: &[Track], cx: &mut Context<Self>) -> Option<bool> {
        let (devices, steered) = self.steering(cx)?;
        let mut kept = false;
        for track in tracks {
            match &track.id {
                Some(TrackId::Provider(id)) => devices.read(cx).control(
                    &steered.device.id,
                    Command::Enqueue {
                        id: id.clone(),
                        added_by: None,
                    },
                ),
                Some(TrackId::Local(_) | TrackId::Station(_)) => kept = true,
                None => {}
            }
        }
        if kept {
            Toasts::show(Outcome::Info, "toast-queue-local-elsewhere", cx);
        }
        Some(!kept)
    }

    /// Opens paths handed in from the OS (a file-association launch or hand-off). They join the
    /// end of the manual queue in the order they were given. The first batch of a burst starts
    /// playing at once and skips what was queued by hand before it. A `tail` batch only joins,
    /// unless no batch of the burst has started anything yet or nothing is playing.
    pub fn open_paths(&mut self, paths: Vec<PathBuf>, tail: bool, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.resolve_paths(paths, None, tail, cx);
    }

    /// Queues paths dropped on the queue at `gap` upcoming tracks in, or at the end of the queue.
    pub fn enqueue_paths(
        &mut self,
        paths: Vec<PathBuf>,
        gap: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let gap = gap.unwrap_or(usize::MAX);
        let before = self
            .queue
            .read(cx)
            .uid(crate::QueuePosition::Upcoming(gap))
            .map(str::to_owned);
        self.resolve_paths(paths, Some(DropAt { gap, before }), false, cx);
    }

    /// Reads the files on the tokio runtime and plays what it could read. A later batch waits for
    /// the one before it, so tracks reach the queue in the order they came. Files it could not read
    /// are reported on a toast, as a failure when none could be read and as a warning otherwise.
    fn resolve_paths(
        &mut self,
        paths: Vec<PathBuf>,
        drop: Option<DropAt>,
        tail: bool,
        cx: &mut Context<Self>,
    ) {
        let provider = self.session.read(cx).local_provider();
        let previous_open = self.pending_open.take();
        self.pending_open = Some(Io::global(cx).load(
            async move {
                if let Some(previous) = previous_open {
                    previous.await;
                }
                // reading the tags blocks on the disk, which a tokio worker must not
                let read = tokio::task::spawn_blocking(move || {
                    let mut tracks = Vec::new();
                    let mut unread = Vec::new();
                    for path in paths {
                        let files = provider
                            .files_from_playlist(&path)
                            .or_else(|| provider.files_from_folder(&path))
                            .unwrap_or_else(|| vec![path.clone()]);
                        if files.is_empty() {
                            log::warn!("local: nothing to play in {}", path.display());
                            unread.push(Unread::of(&path));
                        }
                        for file in files {
                            match provider.track_from_path(&file) {
                                Some(track) => tracks.push(track),
                                None => {
                                    log::warn!("local: cannot open {}", file.display());
                                    unread.push(Unread::of(&file));
                                }
                            }
                        }
                    }
                    (tracks, unread)
                });
                anyhow::Ok(read.await?)
            },
            move |this, loaded, cx| match loaded {
                Ok((tracks, unread)) => {
                    if drop.is_none() && !tail {
                        this.opening = true;
                    }
                    report_unread(&unread, tracks.is_empty(), cx);
                    if tracks.is_empty() {
                        return;
                    }
                    match drop {
                        Some(drop) => {
                            let gap = drop.resolve(this.queue.read(cx));
                            this.insert_all(tracks, gap, None, cx);
                        }
                        None => this.locally(cx, |this, cx| {
                            let play = this.opening || this.track.is_none();
                            let at = this.queue.read(cx).manual_end();
                            let first = tracks.iter().position(|track| track.playable);
                            this.queue.update(cx, |queue, cx| {
                                queue.insert(tracks, None, QueuePlacement::End, cx)
                            });
                            if play && let Some(first) = first {
                                this.opening = false;
                                this.fetch = None;
                                let track = this.queue.update(cx, |queue, cx| {
                                    queue.select(crate::QueuePosition::Upcoming(at + first), cx)
                                });
                                if let Some(track) = track {
                                    this.load_after(&track, Start::Pick, cx);
                                }
                            }
                        }),
                    }
                }
                Err(error) => log::warn!("playback: cannot open files: {error:#}"),
            },
            cx,
        ));
    }

    /// Inserts tracks `gap` places into the upcoming list without a word, or starts playing
    /// them when nothing is queued.
    pub fn insert_all(
        &mut self,
        tracks: Vec<Track>,
        gap: usize,
        origin: Option<Origin>,
        cx: &mut Context<Self>,
    ) {
        self.place(tracks, origin, QueuePlacement::Gap(gap), cx);
    }

    /// Fetches dropped pins and inserts them `gap` tracks ahead, or at the end. Songs go in
    /// without an origin, in the order given, and a pinned collection goes in alone. A station
    /// or a folder never joins songs, and neither does a mix of songs and anything else.
    pub fn enqueue_pins(&mut self, pins: &[Pin], gap: Option<usize>, cx: &mut Context<Self>) {
        let songs = pins.iter().all(|pin| pin.kind == PinKind::Song);
        let wanted = match pins {
            _ if songs => Wanted::Songs(pins.iter().map(crate::pinned_track).collect()),
            [pin] if pin.kind != PinKind::Station => match Origin::of_pin(pin) {
                Some(origin) => Wanted::Collection(origin),
                None => return,
            },
            _ => return,
        };
        self.enqueue_from(wanted, QueuePlacement::Gap(gap.unwrap_or(usize::MAX)), cx);
    }

    /// Fetches any collection through the same queue placement path.
    pub fn enqueue_collection(
        &mut self,
        origin: Origin,
        placement: QueuePlacement,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_from(Wanted::Collection(origin), placement, cx);
    }

    fn client_for(&self, shelf: Shelf, cx: &Context<Self>) -> Option<Arc<dyn MusicApi>> {
        let session = self.session.read(cx);
        match shelf.local() {
            true => session.local_client(),
            false => session.client(),
        }
    }

    /// Whether the provider that owns `id` can seed a station. Without one there is nothing to
    /// keep a queue going, so the radio paths leave it alone rather than asking and getting
    /// nothing back.
    fn stations(&self, id: &TrackId, cx: &Context<Self>) -> bool {
        self.features(Shelf::of_track(id), cx).has::<dyn Radio>()
    }

    /// What the provider of `shelf` can do.
    fn features(&self, shelf: Shelf, cx: &Context<Self>) -> Features {
        self.session.read(cx).features_of(shelf).clone()
    }

    /// Fetches tracks for the queue on the tokio runtime and places them on arrival, with a
    /// toast once they land or the fetch fails. One fetch runs at a time, and a second request
    /// while one runs is dropped before it shows anything. The tracks keep `origin` as the
    /// collection they were queued from.
    fn enqueue_from(&mut self, wanted: Wanted, placement: QueuePlacement, cx: &mut Context<Self>) {
        if self.enqueue.is_some() {
            return;
        }
        let origin = match &wanted {
            Wanted::Collection(origin) => Some(origin.clone()),
            Wanted::Songs(_) => None,
        };
        let source = match origin.as_ref().map(|origin| origin.whence) {
            Some(Whence::Album) => "album",
            Some(Whence::Playlist) => "playlist",
            Some(Whence::Artist) => "artist",
            _ => "tracks",
        };
        let load: BoxFuture<'static, Result<Vec<Track>>> = match wanted {
            Wanted::Collection(origin) => {
                let shelf = origin.shelf();
                let Some(client) = self.client_for(shelf, cx) else {
                    return;
                };
                let features = self.features(shelf, cx);
                let skip_ai = self.skips_ai(cx);
                let held = Self::held_favorites(&origin, cx);
                Box::pin(async move {
                    if let Some(tracks) = held {
                        return Ok(Arc::unwrap_or_clone(tracks));
                    }
                    origin
                        .load(&*client, &features, skip_ai)
                        .await
                        .map(|(tracks, _)| tracks)
                })
            }
            Wanted::Songs(ids) => {
                let songs: Vec<_> = ids
                    .iter()
                    .filter_map(|id| {
                        Some((self.client_for(Shelf::of_track(id), cx)?, id.to_string()))
                    })
                    .collect();
                if songs.is_empty() {
                    return;
                }
                Box::pin(read_songs(songs))
            }
        };
        self.enqueue = Some(Io::global(cx).load(
            load,
            move |this, loaded, cx| {
                this.enqueue = None;
                match loaded {
                    Ok(tracks) => {
                        let count = tracks.len();
                        let placed = this.place(tracks, origin, placement, cx);
                        if let Some(key) = placed.and_then(|placed| placed.toast(source)) {
                            Toasts::post(Toast::new(Outcome::Done, key).count(count), cx);
                        }
                    }
                    Err(error) => {
                        log::error!("playback: cannot enqueue {source}: {error:#}");
                        Toasts::show(Outcome::Failed, "toast-queue-failed", cx);
                    }
                }
            },
            cx,
        ));
    }

    /// The collection the current track was queued from. `None` when the user added it on its
    /// own.
    pub fn origin<'a>(&self, cx: &'a App) -> Option<&'a Origin> {
        self.queue.read(cx).origin()
    }

    /// The collection the visible player is playing, including playback on Connect devices.
    pub fn shown_origin(&self, cx: &App) -> Option<Origin> {
        match self.steering(cx) {
            Some((devices, _)) => devices.read(cx).origin(cx),
            None => self.origin(cx).cloned(),
        }
    }

    /// What a play button for `origin` shows, read like `control`. `None` when the current track
    /// came from somewhere else, so pressing it starts `origin` afresh.
    pub fn playing_from(&self, origin: &Origin, cx: &App) -> Option<bool> {
        if let Some((devices, remote)) = self.steering(cx) {
            return (devices.read(cx).origin(cx).as_ref() == Some(origin))
                .then_some(remote.state.playing);
        }
        match self.origin(cx) == Some(origin) {
            true => self.control(),
            false => None,
        }
    }

    /// Whether a play button for `origin` shows pause: its tracks play, or a press on it is
    /// still fetching them. The second half is what answers the press in the frame it lands.
    pub fn engaged(&self, origin: &Origin, cx: &App) -> bool {
        self.playing_from(origin, cx) == Some(true) || self.awaits(origin)
    }

    /// Whether a press on `origin` is waiting for its tracks.
    fn awaits(&self, origin: &Origin) -> bool {
        self.fetch.is_some()
            && self
                .sought
                .as_ref()
                .is_some_and(|(sought, _)| sought == origin)
    }

    /// Fetches `origin` ahead of a press, as when the pointer rests on its play button, so the
    /// press starts it at once. One collection is kept at a time. Asking again for the one held
    /// or the one playing does nothing.
    pub fn warm_origin(&mut self, origin: &Origin, cx: &mut Context<Self>) {
        if !origin.fetched() {
            return;
        }
        if self.origin(cx) == Some(origin) || self.awaits(origin) {
            return;
        }
        if self.warm.as_ref().is_some_and(|warm| warm.serves(origin)) {
            return;
        }
        let Some(client) = self.client_for(origin.shelf(), cx) else {
            return;
        };
        self.warm = Some(Warm {
            origin: origin.clone(),
            loaded: None,
            fetch: Some(self.collect(origin.clone(), client, WARM_DWELL, cx)),
            expiry: None,
        });
    }

    /// Lets go of the warmed collection `origin` once no press can use it any more.
    fn expire_warm(origin: Origin, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WARM_TTL).await;
            this.update(cx, |this, _| {
                if this
                    .warm
                    .as_ref()
                    .is_some_and(|warm| warm.origin == origin && warm.fetch.is_none())
                {
                    this.warm = None;
                }
            })
            .ok();
        })
    }

    /// Fetches the tracks of `origin` after `dwell` and hands them to `collected`.
    fn collect(
        &self,
        origin: Origin,
        client: Arc<dyn MusicApi>,
        dwell: Duration,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let io = Io::global(cx);
        let features = self.features(origin.shelf(), cx);
        let skip_ai = self.skips_ai(cx);
        let held = Self::held_favorites(&origin, cx);
        // Only playback can keep fetching a DJ set. Enqueuing a collection still reads it whole.
        let dj = self.dj_of(&origin, cx);
        cx.spawn(async move |this, cx| {
            if !dwell.is_zero() {
                cx.background_executor().timer(dwell).await;
            }
            let from = origin.clone();
            let loaded = crate::join(io.spawn(async move {
                if let Some(dj) = dj {
                    return Ok(station::Next::dj(dj.start().await?));
                }
                match held {
                    // the library has every favorite already, so no page is read again
                    Some(tracks) => Ok((Arc::unwrap_or_clone(tracks), None)),
                    None => from.load(&*client, &features, skip_ai).await,
                }
            }))
            .await;
            this.update(cx, |this, cx| this.collected(origin, loaded, cx))
                .ok();
        })
    }

    /// The favorites the library holds whole, when `origin` is the favorites, so playing them
    /// needs no second read of every page from the provider.
    fn held_favorites(origin: &Origin, cx: &App) -> Option<Arc<Vec<Track>>> {
        if origin.whence != Whence::Saved {
            return None;
        }
        let tracks = cx
            .try_global::<Sonora>()?
            .library
            .read(cx)
            .whole_favorites(origin.shelf())?;
        log::info!(
            "playback: the favorites come from the {} songs the library holds",
            tracks.len()
        );
        Some(tracks)
    }

    /// Takes the tracks of `origin` once they arrive. A press that was waiting on them starts
    /// the queue. With no press they are kept for one, and the track a press would open is
    /// fetched ahead too.
    fn collected(
        &mut self,
        origin: Origin,
        loaded: Result<(Vec<Track>, Option<station::Next>)>,
        cx: &mut Context<Self>,
    ) {
        let pressed = match self.awaits(&origin) {
            true => self.sought.take().map(|(_, shuffled)| shuffled),
            false => None,
        };
        let held = self.warm.as_ref().is_some_and(|warm| warm.origin == origin);
        match (loaded, pressed) {
            // the press takes the tracks, and the queue holds them from here
            (Ok((tracks, next)), Some(shuffled)) => {
                if held {
                    self.warm = None;
                }
                self.arrive(origin, tracks, next, shuffled, cx);
            }
            (Ok((tracks, next)), None) => {
                if !self.queue.read(cx).shuffle()
                    && let Some(index) = self.opener(&tracks, cx)
                {
                    self.preload(&tracks[index]);
                }
                let kept = Some((tracks, next, Instant::now()));
                let expiry = Some(Self::expire_warm(origin.clone(), cx));
                match &mut self.warm {
                    Some(warm) if held => {
                        warm.loaded = kept;
                        warm.fetch = None;
                        warm.expiry = expiry;
                    }
                    // another collection is being fetched for the pointer, so this one is
                    // not kept
                    Some(warm) if warm.fetch.is_some() => {}
                    _ => {
                        self.warm = Some(Warm {
                            origin,
                            loaded: kept,
                            fetch: None,
                            expiry,
                        })
                    }
                }
            }
            (Err(error), pressed) => {
                if held {
                    self.warm = None;
                }
                match pressed {
                    None => log::debug!("playback: cannot fetch a collection ahead: {error:#}"),
                    Some(_) if self.has_active_playback() => {
                        log::error!("playback: cannot load context: {error:#}");
                        cx.notify();
                    }
                    Some(_) => {
                        let reason = crate::blamed(&error, cx);
                        self.failed(reason, cx);
                    }
                }
            }
        }
    }

    /// Starts the queue from the fetched tracks of `origin`, shuffled when the press asked.
    fn arrive(
        &mut self,
        origin: Origin,
        tracks: Vec<Track>,
        next: Option<station::Next>,
        shuffled: bool,
        cx: &mut Context<Self>,
    ) {
        // The collection fetch is done. A track will set Loading again if it can start.
        if self.is_loading() && self.track.is_none() {
            self.state = PlaybackState::Idle;
            cx.notify();
        }
        // The DJ opens with its first song whatever shuffle says. `begin` turns shuffle off only
        // once the set plays here, so a start on another device leaves this queue alone.
        let dj = self.dj_of(&origin, cx).is_some();
        if shuffled && !dj && self.opener(&tracks, cx).is_some() {
            self.queue
                .update(cx, |queue, cx| queue.set_shuffle(true, cx));
        }
        let index = match dj {
            true => tracks
                .iter()
                .position(|track| track.playable && self.unreachable_reason(track, cx).is_none()),
            false => self.opener(&tracks, cx),
        }
        .unwrap_or_default();
        let station = next.map(|next| Station::of(origin.clone(), next));
        if self.begin(tracks, index, Some(origin), LeadIns::Kept, cx) {
            self.station = station;
        }
    }

    /// Drops the station the queue was playing, continuation and fetch alike, once the queue
    /// is something else.
    fn leave_station(&mut self) {
        self.station = None;
        self.topping = None;
        self.dry = 0;
    }

    /// Puts the DJ's spoken links back in front of the songs they lead to when `origin` is the
    /// DJ, moving `index` to the first link of its song. Tracks that already hold them pass as
    /// they are, so a queue started over is not voiced twice.
    fn voiced(
        &self,
        tracks: Vec<Track>,
        index: usize,
        origin: Option<&Origin>,
        links: LeadIns,
        cx: &App,
    ) -> (Vec<Track>, usize) {
        let Some(dj) = origin.and_then(|origin| self.dj_of(origin, cx)) else {
            return (tracks, index);
        };
        let speaks = |track: &Track| track.id.as_ref().is_some_and(|id| dj.speaks(id));
        voiced_tracks(tracks, index, links, speaks, |id| dj.lead_in(id))
    }

    /// Starts a collection at `index` and returns whether the local queue took it. A remote start
    /// or an unavailable track leaves the local queue alone.
    fn begin(
        &mut self,
        tracks: Vec<Track>,
        index: usize,
        origin: Option<Origin>,
        links: LeadIns,
        cx: &mut Context<Self>,
    ) -> bool {
        self.begin_at(tracks, index, origin, Duration::ZERO, links, cx)
    }

    /// `begin`, with the track at `index` playing from `at` where the local queue takes it.
    fn begin_at(
        &mut self,
        tracks: Vec<Track>,
        index: usize,
        origin: Option<Origin>,
        at: Duration,
        links: LeadIns,
        cx: &mut Context<Self>,
    ) -> bool {
        self.starts += 1;
        if self.hand_over(&tracks, index, origin.as_ref(), cx) {
            return false;
        }
        let (tracks, index) = self.voiced(tracks, index, origin.as_ref(), links, cx);
        let selected = tracks.get(index);
        // A track that cannot play here leaves the queue and whatever plays as they were.
        if let Some(reason) = selected.and_then(|track| self.unreachable_reason(track, cx)) {
            Self::unreachable(reason, Start::Pick, cx);
            return false;
        }
        if origin
            .as_ref()
            .is_some_and(|origin| self.dj_of(origin, cx).is_some())
        {
            self.play_in_order(cx);
        }
        let name = selected
            .map(|track| track.name.clone())
            .or_else(|| origin.as_ref()?.name.as_ref().map(ToString::to_string));
        let Some(track) = self
            .queue
            .update(cx, |queue, cx| queue.start(tracks, index, origin, cx))
        else {
            if !self.has_active_playback() {
                let problem = match &name {
                    Some(name) => format!("{name} is not available to stream"),
                    None => "no tracks are available to stream".to_owned(),
                };
                self.failed(problem, cx);
                match name {
                    Some(name) => {
                        Toasts::about(Outcome::Failed, "toast-track-unavailable", name, cx)
                    }
                    None => Toasts::show(Outcome::Failed, "toast-nothing-available", cx),
                }
            }
            return false;
        };
        self.leave_station();
        self.load_from(&track, at, Start::Pick, cx);
        true
    }

    /// Starts the queue from a collection, keeping the continuation if it is a station. Tracks
    /// fetched ahead by `warm_origin` start it at once, and a fetch still running is waited on
    /// rather than repeated. Shows Loading only when nothing plays yet, so a failure
    /// mid-playback is logged rather than shown.
    fn gather(&mut self, origin: Origin, shuffled: bool, cx: &mut Context<Self>) {
        let Some(client) = self.client_for(origin.shelf(), cx) else {
            return;
        };
        if self.awaits(&origin) {
            return;
        }
        let serves = self.warm.as_ref().is_some_and(|warm| warm.serves(&origin));
        let loaded = serves && self.warm.as_ref().is_some_and(|warm| warm.loaded.is_some());
        // the queue holds the tracks once they start it, so the warm copy is let go
        if loaded && let Some((tracks, next, _)) = self.warm.take().and_then(|warm| warm.loaded) {
            self.fetch = None;
            self.sought = None;
            return self.arrive(origin, tracks, next, shuffled, cx);
        }
        let running = match serves {
            true => self.warm.as_mut().and_then(|warm| warm.fetch.take()),
            false => None,
        };
        if !self.has_active_playback() && self.steering(cx).is_none() {
            // A collection fetch has no current track until it finds one to start.
            self.track = None;
            self.state = PlaybackState::Loading;
        } else if self.steering(cx).is_none() && self.dj_of(&origin, cx).is_some() {
            // the DJ takes a moment to put its set together, so what plays stops at once rather
            // than going on as if the press went unheard
            self.halt(cx);
        }
        self.starts += 1;
        self.fetch = Some(match running {
            Some(running) => running,
            None => self.collect(origin.clone(), client, Duration::ZERO, cx),
        });
        self.sought = Some((origin, shuffled));
        cx.notify();
    }

    /// Whether a next press has a track to go to. Another device that has playback decides for
    /// itself, and repeat-all wraps a queue that has played anything back to its start.
    pub fn can_next(&self, cx: &App) -> bool {
        if self.steering(cx).is_some() {
            return true;
        }
        let sections = &self.queue.read(cx).sections;
        self.listen_mode().can_next(
            self.repeat,
            sections.upcoming,
            sections.past,
            sections.current,
        )
    }

    /// The provider's DJ while the shown queue plays from it, here or on another device.
    fn dj(&self, cx: &App) -> Option<Arc<dyn Dj>> {
        self.dj_of(&self.shown_origin(cx)?, cx)
    }

    /// Whether `origin` is played rather than browsed, as the provider's DJ is: it has no list
    /// of its own to show, only what plays now.
    pub fn only_plays(&self, origin: &Origin, cx: &App) -> bool {
        self.dj_of(origin, cx).is_some()
    }

    /// The provider's DJ when `origin` is it.
    fn dj_of(&self, origin: &Origin, cx: &App) -> Option<Arc<dyn Dj>> {
        if origin.whence != Whence::Playlist {
            return None;
        }
        let features = self.session.read(cx).features_of(origin.shelf());
        features
            .get::<dyn Dj>()
            .filter(|dj| dj.is_dj(origin.id.as_str()))
    }

    /// Whether `id` is one of the DJ's spoken links rather than a song.
    pub fn speaks(&self, id: &TrackId, cx: &App) -> bool {
        self.session
            .read(cx)
            .features_of(Shelf::of_track(id))
            .get::<dyn Dj>()
            .is_some_and(|dj| dj.speaks(id))
    }

    /// Whether this app is playing one of the DJ's spoken links, during which the listener
    /// cannot pause, seek, go back or change the sound, only skip ahead or ask for another
    /// section.
    pub fn dj_speaking(&self, cx: &App) -> bool {
        if !self.wants_playing() || self.steering(cx).is_some() {
            return false;
        }
        let Some(id) = self.track.as_ref().and_then(|track| track.id.as_ref()) else {
            return false;
        };
        self.dj(cx).is_some_and(|dj| dj.speaks(id))
    }

    /// Where in the upcoming queue the first song after the DJ's spoken link lies, while one plays.
    fn song_after_speech(&self, cx: &App) -> Option<usize> {
        if !self.dj_speaking(cx) {
            return None;
        }
        let dj = self.dj(cx)?;
        self.queue
            .read(cx)
            .upcoming()
            .position(|track| track.id.as_ref().is_some_and(|id| !dj.speaks(id)))
    }

    /// Gives the DJ its name when `origin` starts it without one, as a link to it does, so the
    /// queue can say where it plays from.
    fn named(&self, origin: Origin, cx: &App) -> Origin {
        match (&origin.name, self.dj_of(&origin, cx)) {
            (None, Some(dj)) => origin.named(dj.name()),
            _ => origin,
        }
    }

    /// Turns shuffle and repeat off, since the DJ plays its set in the order it speaks it.
    fn play_in_order(&mut self, cx: &mut Context<Self>) {
        self.queue
            .update(cx, |queue, cx| queue.set_shuffle(false, cx));
        self.repeat = Repeat::Off;
        if let Some(engine) = &self.engine {
            engine.repeat(Repeat::Off);
        }
    }

    /// Whether the shown queue plays from the provider's DJ, which can move on to another
    /// section.
    pub fn plays_dj(&self, cx: &App) -> bool {
        self.dj(cx).is_some()
    }

    /// Asks the DJ for something else: moves on to the first song of its next section, or to
    /// the next song when the set holds no further section. On another device the section
    /// starts there, through the same jump a pick in its queue makes.
    pub fn next_dj_section(&mut self, cx: &mut Context<Self>) {
        use crate::QueuePosition;
        let Some(dj) = self.dj(cx) else {
            return;
        };
        let remote = self.steering(cx);
        let opener = match &remote {
            Some((_, remote)) => remote
                .state
                .upcoming
                .iter()
                .position(|row| row.opens_section),
            None => self
                .queue
                .read(cx)
                .upcoming()
                .position(|track| track.id.as_ref().is_some_and(|id| dj.opens_section(id))),
        };
        let Some(index) = opener else {
            if remote.is_none() && self.station.is_none() {
                let Some(origin) = self.origin(cx).cloned() else {
                    return;
                };
                return self.play_origin(self.named(origin, cx), cx);
            }
            return self.next(cx);
        };
        match remote {
            Some(_) => {
                let pick = self
                    .shown_queue(cx)
                    .remote_pick(QueuePosition::Upcoming(index), cx);
                match pick {
                    Some(pick) => self.jump_remote_queue(&pick, cx),
                    None => self.next(cx),
                }
            }
            None => self.play_upcoming_at(index, Duration::ZERO, cx),
        }
    }

    /// Skips to the next playable track. Skipping what the DJ says goes straight to the song it
    /// leads to, past any further spoken link.
    pub fn next(&mut self, cx: &mut Context<Self>) {
        if let Some(song) = self.song_after_speech(cx) {
            return self.play_upcoming_at(song, Duration::ZERO, cx);
        }
        if self.steer_shown(
            |devices, remote, cx| devices.skip_device(&remote.device.id, true, cx),
            cx,
        ) {
            return;
        }
        self.fetch = None;
        let start = self.burst();
        // Next on the last song of a repeating queue wraps like the end of the song does
        if self.repeat_in_effect() == Repeat::All && self.queue.read(cx).ahead() == 0 {
            if let Some(track) = self.queue.update(cx, |queue, cx| queue.rewind(cx)) {
                self.follow_after(track, start, cx);
            }
            return;
        }
        self.follow_queue(start, cx);
    }

    /// Leaves `ids` out of what is still to come, keeping the current track and what already
    /// played. A track the engine lined up to join gaplessly is taken back, so it never starts.
    pub(crate) fn leave_out(&mut self, ids: &[TrackId], cx: &mut Context<Self>) {
        let next_left = self
            .queue
            .read(cx)
            .upcoming()
            .next()
            .and_then(|track| track.id.as_ref())
            .is_some_and(|id| ids.contains(id));
        self.queue
            .update(cx, |queue, cx| queue.remove_upcoming(ids, cx));
        if next_left
            || self
                .preloaded
                .as_ref()
                .is_some_and(|held| ids.contains(&held.id))
        {
            self.unline();
        }
    }

    /// Whether songs marked as made by AI are to be left out of what plays.
    fn skips_ai(&self, cx: &App) -> bool {
        self.settings.read(cx).skip_ai_music()
    }

    /// The marks of the provider holding `shelf` while songs made by AI are to be left out, for
    /// a batch that may start playing before the queue is looked at.
    fn ai_marks(&self, shelf: Shelf, cx: &Context<Self>) -> Option<Arc<dyn AiMarks>> {
        self.skips_ai(cx)
            .then(|| self.features(shelf, cx).get::<dyn AiMarks>())
            .flatten()
    }

    /// Removing tracks from queue
    pub fn remove_from_queue(&mut self, ids: &[TrackId], cx: &mut Context<Self>) {
        let current_removed = self
            .queue
            .update(cx, |queue, cx| queue.remove_tracks(ids, cx));
        if !current_removed {
            return;
        }
        self.pause(cx);
        self.track = None;
        self.next(cx);
    }

    /// Notes a skip and says whether it is part of a burst, which loads only once the skipping
    /// stops.
    fn burst(&mut self) -> Start {
        let now = Instant::now();
        let rapid = self
            .skipped
            .replace(now)
            .is_some_and(|last| now.duration_since(last) < SKIP_DEBOUNCE);
        match rapid {
            true => Start::Burst,
            false => Start::Skip,
        }
    }

    /// Lines the next track up behind the current one once it is near its end, so a gapless
    /// engine can join them. An engine that fetched it already only queues it here.
    fn preload_next(&mut self, position: Duration, cx: &Context<Self>) {
        let Some(duration) = self.track.as_ref().map(|track| track.duration) else {
            return;
        };
        if duration.is_zero()
            || self.state != PlaybackState::Playing
            || duration.saturating_sub(position) > PRELOAD_BEFORE_END
        {
            return;
        }
        self.preload_upcoming(true, cx);
    }

    /// Asks the engine to fetch the next track, borrowing it from the queue.
    /// With `segue` it also queues that track for gapless playback near the end of the current track.
    fn preload_upcoming(&mut self, segue: bool, cx: &Context<Self>) {
        let queue = self.queue.clone();
        let queue = queue.read(cx);
        let next = match self.repeat {
            // nothing plays after the track a sleep request ends on
            _ if self.sleep == Some(Sleep::EndOfTrack) => None,
            Repeat::One => None,
            // the end of the queue wraps to its first playable song, which `advance` rewinds to
            Repeat::All if queue.ahead() == 0 => queue
                .past()
                .chain(queue.current())
                .find(|track| track.playable),
            _ => queue.upcoming().next(),
        };
        let Some(next) = next else {
            self.preloaded = None;
            return;
        };

        self.preload_internal(next, segue);
    }

    pub fn radio(&self) -> bool {
        self.radio
    }

    /// Whether similar tracks may follow the queue. Repeating the whole queue rules them out, since
    /// the queue would never loop back to its start with suggestions after it.
    pub fn suggestions_allowed(&self) -> bool {
        self.repeat != Repeat::All
    }

    /// Whether similar tracks follow the queue right now, which takes radio on and a repeat that
    /// allows them.
    pub fn suggesting(&self) -> bool {
        self.radio && self.suggestions_allowed()
    }

    pub fn toggle_radio(&mut self, cx: &mut Context<Self>) {
        self.radio = !self.radio;
        let radio = self.radio;
        self.settings
            .update(cx, |settings, cx| settings.set_radio(radio, cx));
        match radio {
            true => self.suggest_similar(true, cx),
            false => self.forget_similar(cx),
        }
    }

    fn forget_similar(&mut self, cx: &mut Context<Self>) {
        self.seeded = None;
        self.suggest = None;
        self.queue.update(cx, |queue, cx| queue.clear_similar(cx));
        cx.notify();
    }

    /// The track the suggestions are drawn from, which is whatever is playing. It is the track
    /// the listener chose and it is playable by definition, so a station is never seeded from
    /// something at the end of the queue that will be skipped for being unavailable.
    fn seed(&self, cx: &Context<Self>) -> Option<Track> {
        self.queue.read(cx).current().cloned()
    }

    /// Fetches the station's next stretch once fewer than `station::LOOKAHEAD` tracks are left to
    /// play. Radio skips songs already heard. The DJ keeps the order it announced, repeats included.
    /// A failed fetch hands the end of the queue back to `advance` through `stranded`.
    fn continue_station(&mut self, cx: &mut Context<Self>) {
        if self.topping.is_some() || !station::runs_low(self.queue.read(cx).ahead()) {
            return;
        }
        let Some(station) = self.station.clone() else {
            return;
        };
        let Some(client) = self.client_for(station.origin.shelf(), cx) else {
            return;
        };

        let heard = self.queue.read(cx).ids();
        let features = self.features(station.origin.shelf(), cx);
        let seed = station.origin.clone();
        let token = station.rest.next().clone();
        let skip_ai = self.skips_ai(cx);
        self.topping = Some(Io::global(cx).load(
            async move {
                if let station::Next::Dj(page) = &token {
                    return Ok(station::Next::dj(page.0.load().await?));
                }
                let (mut tracks, next) = seed
                    .station(&*client, &features, Some(&token), skip_ai)
                    .await?;
                unheard(&mut tracks, &heard);
                anyhow::Ok((tracks, next))
            },
            move |this, loaded, cx| {
                this.topping = None;
                if this.station.as_ref() != Some(&station) {
                    return;
                }
                match loaded {
                    Ok((tracks, next)) => {
                        this.dry = station::dry_after(this.dry, tracks.len());
                        this.station = next
                            .filter(|_| !station::ran_dry(this.dry))
                            .map(|next| Station::of(station.origin.clone(), next));
                        let idle = this.track.is_none() && !this.queue.read(cx).has_next();
                        let links = match station.rest.next() {
                            station::Next::Dj(_) => LeadIns::Kept,
                            _ => LeadIns::Filled,
                        };
                        let (tracks, _) = this.voiced(tracks, 0, Some(&station.origin), links, cx);
                        this.queue.update(cx, |queue, cx| {
                            queue.extend_context(tracks, station.origin.clone(), cx)
                        });
                        if idle && this.queue.read(cx).has_next() {
                            this.follow_queue(Start::Segue, cx);
                        }
                    }
                    Err(error) => {
                        this.station = None;
                        log::warn!("playback: cannot continue the station: {error:#}");
                    }
                }
                if this.station.is_none() {
                    this.stranded(cx);
                }
            },
            cx,
        ));
    }

    /// Picks playback back up when the station that was covering the end of the queue stops
    /// answering, by putting the track that ended through `advance` again, which is where radio
    /// takes over. Does nothing while anything is still playing or waiting to.
    fn stranded(&mut self, cx: &mut Context<Self>) {
        if self.track.is_some() || self.queue.read(cx).has_next() {
            return;
        }
        let ended = self.seed(cx);
        self.advance(ended, cx);
    }

    /// Fills the suggestions from the current track's radio when radio is on and there are
    /// none, and tops them up once fewer than `station::LOOKAHEAD` tracks are left to play, so the
    /// next batch has arrived long before the queue reaches it. What is already queued is left
    /// out, and the provider's best `SIMILAR_LIMIT` of the rest are kept. A failure is shown
    /// only when `asked`, that is when the user just turned radio on, since a top-up failing
    /// on its own is retried at the next change.
    fn suggest_similar(&mut self, asked: bool, cx: &mut Context<Self>) {
        if !self.radio {
            return;
        }
        if !self.suggestions_allowed() {
            return self.forget_similar(cx);
        }
        let held = self.queue.read(cx).similar().count();
        if held > 0 && !station::runs_low(self.queue.read(cx).upcoming().len()) {
            return;
        }
        let Some(seed) = self.seed(cx) else {
            return self.forget_similar(cx);
        };
        let Some(id) = seed.id.clone() else {
            return self.forget_similar(cx);
        };
        if self.speaks(&id, cx) || ListenMode::of_id(Some(&id)).live() || !self.stations(&id, cx) {
            return self.forget_similar(cx);
        }
        if self.seeded.as_ref() == Some(&id) {
            return;
        }
        let Some(radio) = self.features(Shelf::of_track(&id), cx).get::<dyn Radio>() else {
            return self.forget_similar(cx);
        };

        let queued = self.queue.read(cx).ids();
        let marks = self.ai_marks(Shelf::of_track(&id), cx);
        self.seeded = Some(id.clone());
        let title = seed.name.clone();
        let origin = Origin::radio(&id).named(seed.name);
        self.suggest = Some(Io::global(cx).load(
            async move {
                let (mut tracks, _) = radio.track_radio(&id.to_string(), None).await?;
                unheard(&mut tracks, &queued);
                crate::ai_filter::drop_marked(marks, &mut tracks).await;
                tracks.truncate(SIMILAR_LIMIT);
                anyhow::Ok(tracks)
            },
            move |this, loaded, cx| match loaded {
                Ok(_) if !this.suggesting() => {}
                Ok(tracks) => this.queue.update(cx, |queue, cx| match held {
                    0 => queue.suggest(tracks, origin, cx),
                    _ => queue.extend_similar(tracks, origin, cx),
                }),
                Err(error) => {
                    this.seeded = None;
                    log::warn!("playback: cannot load similar tracks: {error:#}");
                    crate::noted(&error, cx);
                    if asked && this.suggesting() {
                        Toasts::about(Outcome::Failed, "toast-similar-failed", title, cx);
                    }
                }
            },
            cx,
        ));
    }

    pub fn repeat(&self) -> Repeat {
        self.repeat
    }

    /// Switches the repeat mode and remembers it in settings.
    pub fn set_repeat(&mut self, repeat: Repeat, cx: &mut Context<Self>) {
        if self.plays_dj(cx) && repeat != Repeat::Off {
            return;
        }
        if self.steer(|_| Command::Repeat(repeat), cx) {
            return;
        }
        if !self.listen_mode().reorders() {
            return;
        }
        if self.repeat == repeat {
            return;
        }
        self.repeat = repeat;
        self.unline();
        self.settings
            .update(cx, |settings, cx| settings.set_repeat(repeat, cx));
        if let Some(engine) = &self.engine {
            engine.repeat(repeat);
        }
        self.suggest_similar(false, cx);
        cx.notify();
    }

    /// Tells `engine` what the queue plays after the current track, as far as an edit from
    /// another app reaches, ahead of a load and whenever the queue changes.
    fn line_up(&self, engine: &dyn Player, cx: &App) {
        let queue = self.queue.read(cx);
        // the line ends at a song the provider cannot play, such as a local file, which another
        // engine plays in between
        engine.lineup(connect::QueueWindow {
            previous: recent_queue(queue),
            current_uid: queue.current_uid().map(str::to_owned),
            upcoming: queue.connect_upcoming().take(lined_up(queue)).collect(),
        });
    }

    /// Takes back the track lined up behind the current one, for a change that alters what
    /// follows it.
    fn unline(&mut self) {
        self.preloaded = None;
        if let Some(engine) = self.active_engine() {
            engine.unline();
        }
    }

    pub fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        let repeat = match self.shown_repeat(cx) {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
        self.set_repeat(repeat, cx);
    }

    /// A binary on/off flip for surfaces (tray, dock menu) that do not fit the three-way
    /// cycle the player bar's button drives; `One` counts as on and flips straight to `Off`.
    pub fn toggle_repeat(&mut self, cx: &mut Context<Self>) {
        let repeat = match self.shown_repeat(cx) {
            Repeat::Off => Repeat::All,
            Repeat::All | Repeat::One => Repeat::Off,
        };
        self.set_repeat(repeat, cx);
    }

    /// The repeat setting of the device that has playback, which is this app's own unless
    /// another device is being steered.
    pub fn shown_repeat(&self, cx: &App) -> Repeat {
        self.steered(cx).map_or(self.repeat, |remote| {
            remote.state.repeat.unwrap_or_default()
        })
    }

    /// Turns shuffle on or off, on the other device when one has playback.
    pub fn set_shuffle(&mut self, on: bool, cx: &mut Context<Self>) {
        let speech_ahead = {
            let upcoming: Vec<_> = self
                .queue
                .read(cx)
                .upcoming()
                .filter_map(|track| track.id.clone())
                .collect();
            upcoming.iter().any(|id| self.speaks(id, cx))
        };
        if on && (self.plays_dj(cx) || speech_ahead) {
            return;
        }
        if self.steer(|_| Command::Shuffle(on), cx) {
            return;
        }
        if !self.listen_mode().reorders() {
            return;
        }
        self.queue.update(cx, |queue, cx| queue.set_shuffle(on, cx));
    }

    /// Flips shuffle from what the player shows, which is the other device's when it has playback.
    pub fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        self.set_shuffle(!self.shown_shuffle(cx), cx);
    }

    /// Whether the device that has playback shuffles, which is this app's queue unless another
    /// device is being steered.
    pub fn shown_shuffle(&self, cx: &App) -> bool {
        self.steered(cx).map_or_else(
            || self.queue.read(cx).shuffle(),
            |remote| remote.state.shuffle.unwrap_or_default(),
        )
    }

    /// Decides what follows a track that ended: the same one on repeat-one, the queue's start
    /// on repeat-all, more radio when it is on and the queue ran out, else the next in line.
    fn advance(&mut self, ended: Option<Track>, cx: &mut Context<Self>) {
        // A station that ended at once would only end again, so repeat never sends it back
        if ListenMode::of(ended.as_ref()).live() {
            return self.segue_queue(cx);
        }
        // Repeat-one belongs to songs, never to one of the DJ's spoken links
        let spoken = ended
            .as_ref()
            .and_then(|track| track.id.as_ref())
            .is_some_and(|id| self.speaks(id, cx));
        match self.repeat {
            Repeat::One if !spoken => match ended {
                Some(track) => self.load_after(&track, Start::Segue, cx),
                None => self.segue_queue(cx),
            },
            Repeat::All if self.queue.read(cx).ahead() == 0 => {
                self.fetch = None;
                if let Some(track) = self.queue.update(cx, |queue, cx| queue.rewind(cx)) {
                    self.follow_after(track, Start::Segue, cx);
                }
            }
            // The station's next stretch is on its way; playing resumes when it lands.
            _ if self.topping.is_some() && !self.queue.read(cx).has_next() => {
                self.fetch = None;
            }
            _ if self.radio && !self.queue.read(cx).has_next() => {
                let seed = ended
                    .or_else(|| self.track.clone())
                    .filter(|seed| seed.id.as_ref().is_some_and(|id| self.stations(id, cx)));
                match seed {
                    Some(seed) => self.extend_radio(&seed, cx),
                    None => self.segue_queue(cx),
                }
            }
            _ => self.segue_queue(cx),
        }
    }

    /// Ends a queue that has run out with repeat off, moving its last song to history so Play
    /// can start it over. Does nothing while a track is loaded or more is queued.
    fn finish_queue(&mut self, cx: &mut Context<Self>) {
        if self.repeat == Repeat::Off && self.track.is_none() && !self.queue.read(cx).has_next() {
            self.fetch = None;
            self.queue.update(cx, |queue, cx| queue.finish(cx));
            cx.notify();
        }
    }

    fn segue_queue(&mut self, cx: &mut Context<Self>) {
        self.fetch = None;
        self.follow_queue(Start::Segue, cx);
    }

    /// Appends the seed's radio to the queue and moves on, or just moves on if it fails.
    fn extend_radio(&mut self, seed: &Track, cx: &mut Context<Self>) {
        let Some(id) = seed.id.clone() else {
            return self.next(cx);
        };
        let Some(radio) = self.features(Shelf::of_track(&id), cx).get::<dyn Radio>() else {
            return self.next(cx);
        };

        let origin = Origin::radio(&id).named(seed.name.clone());
        let heard = self.queue.read(cx).ids();
        let marks = self.ai_marks(Shelf::of_track(&id), cx);
        self.sought = None;
        self.fetch = Some(Io::global(cx).load(
            async move {
                let seed = id.to_string();
                let (mut tracks, mut next) = radio.track_radio(&seed, None).await?;
                unheard(&mut tracks, &heard);
                crate::ai_filter::drop_marked(marks.clone(), &mut tracks).await;
                // a page of nothing but marked songs moves on to the next, as a station does
                for _ in 0..MARKED_STRETCHES {
                    let Some(from) = next.take().filter(|_| tracks.is_empty() && marks.is_some())
                    else {
                        break;
                    };
                    (tracks, next) = radio.track_radio(&seed, Some(&from)).await?;
                    unheard(&mut tracks, &heard);
                    crate::ai_filter::drop_marked(marks.clone(), &mut tracks).await;
                }
                anyhow::Ok(tracks)
            },
            move |this, loaded, cx| match loaded {
                Ok(tracks) if !tracks.is_empty() => {
                    this.queue.update(cx, |queue, cx| {
                        queue.insert(tracks, Some(origin), QueuePlacement::End, cx)
                    });
                    this.leave_station();
                    this.follow_queue(Start::Segue, cx);
                }
                Ok(_) => {
                    log::warn!("playback: radio returned no tracks");
                    this.finish_queue(cx);
                }
                Err(error) => {
                    log::warn!("playback: cannot extend radio: {error:#}");
                    this.finish_queue(cx);
                }
            },
            cx,
        ));
    }

    fn follow_queue(&mut self, start: Start, cx: &mut Context<Self>) {
        let Some(track) = self.playable_next(cx) else {
            return self.finish_queue(cx);
        };
        self.load_after(&track, start, cx);
    }

    /// The next playable track the queue has, dropping the ones that are not. Reaching the
    /// suggestions means radio has taken over from the station the queue was playing.
    fn playable_next(&mut self, cx: &mut Context<Self>) -> Option<Track> {
        loop {
            let suggested = self.queue.read(cx).next_is_suggested();
            let track = self.queue.update(cx, |queue, cx| queue.next(cx))?;
            if suggested {
                self.leave_station();
            }
            if track.playable {
                return Some(track);
            }
        }
    }

    fn follow_after(&mut self, track: Track, start: Start, cx: &mut Context<Self>) {
        let track = match track.playable {
            true => Some(track),
            false => self.playable_next(cx),
        };
        let Some(track) = track else {
            return;
        };
        self.load_after(&track, start, cx);
    }

    pub fn has_previous(&self, cx: &App) -> bool {
        self.track.is_some() || self.queue.read(cx).has_previous()
    }

    /// Whether the previous button restarts the track rather than going back: a few seconds
    /// past its lead-in, or nothing to go back to.
    fn restarts(&self, cx: &App) -> bool {
        if self.track.is_none() {
            return false;
        }
        !self.queue.read(cx).has_previous()
            || (self.listen_mode().holds_place()
                && self.live_position() > self.restart_at() + RESTART_WINDOW)
    }

    /// The station `id` as listed, without the song it says it plays, while it is the one that
    /// plays.
    pub fn bare_station(&self, id: &TrackId) -> Option<Track> {
        self.on_air.bare(id).cloned()
    }

    /// How the current track is listened to, which decides the rules of the queue around it.
    pub fn listen_mode(&self) -> ListenMode {
        ListenMode::of(self.track.as_ref())
    }

    /// The repeat that steers next and previous.
    fn repeat_in_effect(&self) -> Repeat {
        self.listen_mode().repeat(self.repeat)
    }

    /// Tunes in to the last station in the queue, which is what previous does on the first one.
    fn last_station(&mut self, cx: &mut Context<Self>) {
        let ahead = self.queue.read(cx).upcoming().len();
        if ahead == 0 {
            return;
        }
        self.fetch = None;
        let start = self.burst();
        let last = crate::QueuePosition::Upcoming(ahead - 1);
        let Some(track) = self.queue.update(cx, |queue, cx| queue.select(last, cx)) else {
            return;
        };
        self.load_after(&track, start, cx);
    }

    /// Whether `tracks` would put songs and radio stations in one queue, which never happens.
    pub fn mixes(&self, tracks: &[Track], cx: &App) -> bool {
        logic::live::mixes(tracks, self.queue.read(cx).current())
    }

    /// Stops a station rather than pausing it. Its stream is dropped, so nothing piles up while
    /// it is silent, and play tunes in again where the broadcast is by then.
    fn stop_live(&mut self, cx: &mut Context<Self>) {
        self.intent = Intent::Pause;
        self.pressed = Some(Instant::now());
        if let Some(engine) = self.active_engine() {
            engine.stop();
        }
        if let Some(track) = self.track.take() {
            self.track = Some(self.on_air.reset(&track));
        }
        self.resume_at = Some(Duration::ZERO);
        self.resume_ready = false;
        self.state = PlaybackState::Paused;
        self.position = Duration::ZERO;
        self.clock.reset(Duration::ZERO, false);
        cx.notify();
    }

    /// Whether a station that just ended was cut off rather than refused. A station never ends
    /// on its own, so one that played for a while lost its connection and is tuned in again.
    /// One that ends at once would only end again, so it moves on like any track.
    fn dropped_live(&self) -> bool {
        self.listen_mode().live() && self.live_position() >= LIVE_RETUNE_AFTER
    }

    /// Where the current track's music starts, past an opening SponsorBlock skips.
    fn restart_at(&self) -> Duration {
        let current = self.track.as_ref().and_then(|track| track.id.as_ref());
        self.lead_in
            .as_ref()
            .filter(|(id, _)| current.is_some_and(|current| current == id.as_str()))
            .map_or(Duration::ZERO, |(_, at)| *at)
    }

    pub fn lead_in(&self) -> Option<&(String, Duration)> {
        self.lead_in.as_ref()
    }

    /// Records where the music of the track with this id starts, so a restart lands there and
    /// going back still works right after the opening was skipped. It notifies nothing.
    pub fn set_lead_in(&mut self, lead_in: Option<(String, Duration)>) {
        self.lead_in = lead_in;
    }

    pub fn previous(&mut self, cx: &mut Context<Self>) {
        if self.dj_speaking(cx) {
            return;
        }
        if self.steer_shown(
            |devices, remote, cx| {
                let state = &remote.state;
                match state.track.is_some() && state.live_position() > RESTART_WINDOW {
                    true => devices.seek_device(&remote.device.id, Duration::ZERO, cx),
                    false => devices.skip_device(&remote.device.id, false, cx),
                }
            },
            cx,
        ) {
            return;
        }
        if self.listen_mode().wraps_back() && !self.queue.read(cx).has_previous() {
            return self.last_station(cx);
        }
        if self.restarts(cx) {
            return self.seek(self.restart_at(), cx);
        }
        self.fetch = None;
        let start = self.burst();
        let Some(track) = self.queue.update(cx, |queue, cx| queue.previous(cx)) else {
            return;
        };
        self.load_after(&track, start, cx);
    }

    /// Jumps within the queue of the device that still owns the displayed playback.
    pub fn jump_remote_queue(&self, pick: &crate::RemoteQueuePick, cx: &mut Context<Self>) {
        if let Some((devices, remote)) = self.steering(cx)
            && remote.device.id == pick.device
            && remote.state.context == pick.context
        {
            devices.update(cx, |devices, cx| devices.jump_queue(pick, cx));
            cx.notify();
        }
    }

    /// Selects a stable local occurrence; selecting current toggles playback.
    pub fn play_queue(&mut self, uid: &str, cx: &mut Context<Self>) {
        if self.dj_speaking(cx) {
            return;
        }
        use crate::QueuePosition;
        let Some(position) = self.queue.read(cx).position(uid) else {
            return;
        };
        if position == QueuePosition::Current {
            return self.toggle_play(cx);
        }
        self.fetch = None;
        self.starts += 1;
        let suggested = self.queue.read(cx).kind(position) == Some(crate::QueueKind::Suggested);
        let track = self
            .queue
            .update(cx, |queue, cx| queue.select(position, cx));
        let Some(track) = track else { return };
        if suggested {
            self.leave_station();
        }
        self.load_after(&track, Start::Pick, cx);
    }

    /// Moves the queue on to the upcoming track at `index` and plays it from `at`, as a Sonora
    /// Session does when it moves to a track this queue already has, so the rest of it stays.
    pub(crate) fn play_upcoming_at(&mut self, index: usize, at: Duration, cx: &mut Context<Self>) {
        use crate::QueuePosition;
        let position = QueuePosition::Upcoming(index);
        self.fetch = None;
        self.starts += 1;
        let suggested = self.queue.read(cx).kind(position) == Some(crate::QueueKind::Suggested);
        let track = self
            .queue
            .update(cx, |queue, cx| queue.select(position, cx));
        let Some(track) = track else { return };
        if suggested {
            self.leave_station();
        }
        self.load_from(&track, at, Start::Pick, cx);
    }

    /// Plays on. A restored track the engine does not hold yet, or one paused for longer than
    /// `STALE_PAUSE`, is loaded afresh at its position.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if self.steer_playing(true, cx) {
            return;
        }
        if self.can_restart_queue(cx) {
            if let Some(track) = self.queue.update(cx, |queue, cx| queue.rewind(cx)) {
                self.follow_after(track, Start::Pick, cx);
            }
            return;
        }
        self.intent = Intent::Play;
        self.pressed = Some(Instant::now());
        if let Some(at) = self.resume_at {
            if !self.resume_ready {
                return self.reload_and_seek(at, cx);
            }
            self.resume_at = None;
            self.resume_ready = false;
        }
        if self
            .paused_at
            .take()
            .is_some_and(|since| since.elapsed().unwrap_or(STALE_PAUSE) >= STALE_PAUSE)
        {
            log::info!("playback: paused too long to trust the engine, reloading the track");
            return self.reload_and_seek(self.position, cx);
        }
        if let Some(engine) = self.active_engine() {
            engine.play();
            cx.notify();
        }
    }

    fn reload_and_seek(&mut self, at: Duration, cx: &mut Context<Self>) {
        let Some(track) = self.track.clone() else {
            return;
        };
        if self.active_engine().is_none() {
            return;
        }
        self.load_from(&track, at, Start::Pick, cx);
    }

    /// Has the engine fetch the restored track and hold it paused at `resume_at`, so the first
    /// play is instant. Until it says so, play loads the track instead.
    fn prepare_resume(&mut self, cx: &mut Context<Self>) {
        self.resume_ready = false;
        let Some(at) = self.resume_at else {
            return;
        };
        let Some(track) = self.track.clone() else {
            return;
        };
        // A station held paused would download the broadcast the whole time, so play tunes in
        let Some(id) = track
            .id
            .as_ref()
            .filter(|_| track.playable && ListenMode::of(Some(&track)).holds_place())
        else {
            return;
        };
        let Some(engine) = self.engine_for(id) else {
            return;
        };
        self.line_up(engine, cx);
        engine.within(self.collection_for(id, cx).as_ref());
        match engine.load_paused_at(id, at) {
            Ok(()) => {
                self.resume_ready = true;
                self.state = PlaybackState::Paused;
                self.position = at;
                self.clock.reset(at, false);
            }
            Err(error) => log::warn!(
                "playback: cannot prepare {} for resume: {error:#}",
                track.name
            ),
        }
        cx.notify();
    }

    /// Restores the last session's track and queue from settings, paused where it stopped.
    /// Only when nothing is playing or queued, and only for the provider that saved it.
    fn adopt(&mut self, cx: &mut Context<Self>) {
        if self.track.is_some() || !self.queue.read(cx).is_empty() {
            return;
        }
        let session = self.session.read(cx);
        let Some(slug) = session.playback_slug() else {
            return;
        };
        let Some(resume) = self
            .settings
            .read(cx)
            .resume()
            .filter(|resume| resume.provider == slug)
            .cloned()
        else {
            return;
        };

        let at = Duration::from_secs_f32(resume.position.max(0.));
        let Some(track) = self.queue.update(cx, |queue, cx| queue.revive(resume, cx)) else {
            return;
        };
        self.track = Some(track);
        // a saved repeat would hold the DJ on one song, so its restored set plays in order
        if self.dj(cx).is_some() {
            self.play_in_order(cx);
        }
        self.state = PlaybackState::Paused;
        self.position = at;
        self.clock.reset(at, false);
        self.stored = at;
        self.resume_at = Some(at);
        self.prepare_resume(cx);
    }

    /// Writes the position to settings for resuming, every few seconds or when `force`d.
    fn remember(&mut self, force: bool, cx: &mut Context<Self>) {
        // a station has no place to come back to, so the next launch tunes in afresh
        let position = match self.listen_mode().holds_place() {
            true => self.position,
            false => Duration::ZERO,
        };
        if !force && position.abs_diff(self.stored) < RESUME_STEP {
            return;
        }
        self.stored = position;
        let seconds = position.as_secs_f32();
        self.settings
            .update(cx, |settings, cx| settings.set_resume_position(seconds, cx));
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        if self.dj_speaking(cx) {
            return;
        }
        self.halt(cx);
    }

    /// Pauses whatever plays, the DJ's spoken links included, for the sleep timer and for
    /// another device taking playback over.
    pub(crate) fn halt(&mut self, cx: &mut Context<Self>) {
        if self.steer_playing(false, cx) {
            return;
        }
        if !self.listen_mode().holds_place() {
            return self.stop_live(cx);
        }
        self.intent = Intent::Pause;
        self.pressed = Some(Instant::now());
        if let Some(engine) = self.active_engine() {
            engine.pause();
            cx.notify();
        }
    }

    pub fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.dj_speaking(cx) {
            return;
        }
        if let Some(remote) = self.steered(cx) {
            self.steer_playing(!remote.state.playing, cx);
            return;
        }
        match self.wants_playing() {
            true => self.pause(cx),
            false => self.resume(cx),
        }
    }

    pub fn sleep(&self) -> Option<Sleep> {
        self.sleep
    }

    /// Replaces the active sleep request, dropping its timer task when cancelled or superseded.
    /// A timer that runs out while music plays pauses it and says so on a toast.
    pub fn set_sleep(&mut self, sleep: Option<Sleep>, cx: &mut Context<Self>) {
        if sleep == Some(Sleep::EndOfTrack) {
            self.unline();
        }
        self.sleep = sleep;
        self.sleep_task = match sleep {
            Some(Sleep::After(after)) => Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(after).await;
                this.update(cx, |this, cx| {
                    this.sleep = None;
                    if this.wants_playing() {
                        Toasts::show(Outcome::Info, "toast-sleep-ended", cx);
                    }
                    this.halt(cx);
                    cx.notify();
                })
                .ok();
            })),
            _ => None,
        };
        cx.notify();
    }

    /// Ends an end-of-track sleep request once its track has ended, holding the next track
    /// paused, and says so on a toast. It counts as a pause press, so the play a gapless join
    /// already sent for the next track is dropped rather than reported as a new listen.
    fn doze(&mut self, cx: &mut Context<Self>) {
        Toasts::show(Outcome::Info, "toast-sleep-ended", cx);
        self.sleep = None;
        self.sleep_task = None;
        self.intent = Intent::Pause;
        self.pressed = Some(Instant::now());
        self.fetch = None;
        let Some(track) = self.playable_next(cx) else {
            return self.finish_queue(cx);
        };
        self.track = Some(track);
        self.resume_at = Some(Duration::ZERO);
        self.remember(true, cx);
        self.prepare_resume(cx);
    }

    /// Moves to the next playable track and holds it paused without fetching it, so play loads
    /// it then. Leaves nothing loaded when the queue has run out.
    fn hold_next(&mut self, cx: &mut Context<Self>) {
        self.fetch = None;
        self.track = self.playable_next(cx);
        if self.track.is_some() {
            self.hold(Duration::ZERO, cx);
            self.remember(true, cx);
        }
    }

    /// Keeps the current track paused at `at` without asking the engine for it, so play loads
    /// it from there.
    fn hold(&mut self, at: Duration, cx: &mut Context<Self>) {
        self.intent = Intent::Pause;
        self.state = PlaybackState::Paused;
        self.position = at;
        self.clock.reset(at, false);
        self.resume_at = Some(at);
        self.resume_ready = false;
        cx.notify();
    }

    /// Whether the user wants the current track playing, whatever the engine has managed so
    /// far. A transport control reads this; anything that follows the sound reads `state`.
    /// Whether the engine reporting `reported` answers a press the user has since reversed.
    fn overtaken(&self, reported: Intent) -> bool {
        reported != self.intent
            && self
                .pressed
                .is_some_and(|pressed| pressed.elapsed() < ECHO_WINDOW)
    }

    pub fn wants_playing(&self) -> bool {
        self.intent == Intent::Play && self.track.is_some()
    }

    /// What a play button for the current track shows. `Some(true)` is pause and `Some(false)`
    /// is play, and pressing either goes to `toggle_play`. `None` means nothing is loaded that a
    /// press could resume, so the button starts its tracks instead.
    pub fn control(&self) -> Option<bool> {
        self.has_active_playback().then(|| self.wants_playing())
    }

    /// Whether a play press with no track loaded starts the finished queue over instead of
    /// doing nothing.
    pub fn can_restart_queue(&self, cx: &App) -> bool {
        self.fetch.is_none()
            && self.track.is_none()
            && self.queue.read(cx).current().is_none()
            && self.queue.read(cx).has_previous()
    }

    /// Starts `origin` once its tracks are loaded. Local files are left to the library table.
    pub fn play_origin(&mut self, origin: Origin, cx: &mut Context<Self>) {
        if origin.fetched() {
            self.gather(origin, false, cx);
        }
    }

    /// Turns shuffle on and plays `origin` from a random track once its tracks are loaded.
    pub fn shuffle_origin(&mut self, origin: Origin, cx: &mut Context<Self>) {
        if origin.fetched() {
            self.gather(origin, true, cx);
        }
    }

    /// The play button of a collection page: pauses or resumes when the queue came from it,
    /// starts it otherwise.
    pub fn toggle_origin(&mut self, origin: &Origin, cx: &mut Context<Self>) {
        match self.playing_from(origin, cx) {
            Some(_) => self.toggle_play(cx),
            None => self.play_origin(self.named(origin.clone(), cx), cx),
        }
    }

    /// Moves to `position`. While playing, the clock parks there until the engine reports
    /// audio from it, and a second seek meanwhile waits for the first to land. A restored track
    /// not yet held by the engine only moves its resume point.
    pub fn seek(&mut self, position: Duration, cx: &mut Context<Self>) {
        if self.dj_speaking(cx) {
            return;
        }
        if !self.local {
            self.seeks += 1;
        }
        if self.steer_shown(
            |devices, remote, cx| devices.seek_device(&remote.device.id, position, cx),
            cx,
        ) {
            return;
        }
        if !self.listen_mode().holds_place() {
            return;
        }
        if self.resume_at.is_some() {
            self.resume_at = Some(position);
            if self.resume_ready
                && let Some(engine) = self.active_engine()
            {
                engine.seek(position);
            }
            self.position = position;
            self.clock.reset(position, false);
            self.remember(true, cx);
            cx.notify();
            return;
        }
        if self.active_engine().is_none() {
            return;
        }
        // The clock parks at the target; the engine's Seeked starts it again once audio from
        // there is playing. A loading or paused engine takes the seek at once and reports the
        // position with its Playing, so only a playing one needs the seek tracked. A loading
        // engine keeps only the latest target itself, and the audio thread merges seeks that
        // queue up behind a slow reopen.
        self.position = position;
        self.clock.reset(position, false);
        self.seek_target = Some(position);
        let playing = self.state == PlaybackState::Playing;
        let parked = playing && self.seek_in_flight.is_some();
        log::debug!(
            "playback: seek to {position:?} while {:?}{}",
            self.state,
            match parked {
                true => ", parked behind the one in flight",
                false => "",
            }
        );
        match (playing, self.seek_in_flight) {
            (true, Some(_)) => self.seek_next = Some(position),
            (true, None) => {
                self.seek_in_flight = Some(position);
                self.stale_positions = 0;
                self.send_seek(position);
            }
            (false, _) => self.send_seek(position),
        }
        cx.notify();
    }

    fn send_seek(&self, position: Duration) {
        if let Some(engine) = self.active_engine() {
            engine.seek(position);
        }
    }

    /// The position to show for where the engine reports it landed: the seek target itself
    /// when the engine stopped just short of it on a packet boundary.
    fn landed(&mut self, at: Duration) -> Duration {
        match self.seek_target.take() {
            Some(target) if at < target && target - at < SEEK_SNAP => target,
            _ => at,
        }
    }

    /// Sends the seek that queued up behind the one that just landed. It was counted in `seeks`
    /// when it was asked for, so it goes out as this app's own doing, or a Sonora Session would
    /// share a seek the session itself made as the listener's.
    fn follow_up_seek(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.seek_next.take() {
            self.locally(cx, |this, cx| this.seek(next, cx));
        }
    }

    /// Seeks to a share of the track, as the progress bar asks.
    pub fn seek_fraction(&mut self, fraction: f32, cx: &mut Context<Self>) {
        if self.steered(cx).is_some() {
            let (_, total) = self.shown_time(cx);
            return self.seek(total.mul_f32(fraction.clamp(0., 1.)), cx);
        }
        let Some(total) = self
            .track
            .as_ref()
            .map(|track| track.duration)
            .filter(|total| !total.is_zero())
        else {
            return;
        };

        let position = Duration::from_secs_f32(total.as_secs_f32() * fraction.clamp(0., 1.));
        self.seek(position, cx);
    }

    /// How many seeks the listener asked for since launch.
    pub fn seeks(&self) -> u64 {
        self.seeks
    }

    /// How many tracks played out to their end since launch.
    pub fn ends(&self) -> u64 {
        self.ends
    }

    /// How many tracks failed to load and were given up on since launch.
    pub fn fails(&self) -> u64 {
        self.fails
    }

    /// The track given up on last after it failed to load.
    pub fn given_up(&self) -> Option<&TrackId> {
        self.given_up.as_ref()
    }

    /// How many starts and fetches were asked for since launch.
    pub fn starts(&self) -> u64 {
        self.starts
    }

    /// Claims the next start for work that gathers its tracks elsewhere, such as a folder's
    /// Shuffle. A collection fetch still pending is dropped, since this request is newer. The
    /// work starts its tracks only while `starts` still answers the number this returns.
    pub fn claim_start(&mut self) -> u64 {
        self.fetch = None;
        self.starts += 1;
        self.starts
    }

    pub fn state(&self) -> &PlaybackState {
        &self.state
    }

    /// The entity notified on every position report, which `Playback` itself is not. Observe it
    /// as well as `Playback` to follow the position as it moves.
    pub fn ticks(&self) -> &Entity<PositionTick> {
        &self.ticks
    }

    /// Tells the observers of `ticks` that the position moved.
    fn tick(&self, cx: &mut App) {
        self.ticks.update(cx, |_, cx| cx.notify());
    }

    /// The position as last reported or asked for. It only moves on events.
    pub fn position(&self) -> Duration {
        self.position
    }

    /// The position right now: the clock while playing, else `position`. Never past the end.
    pub fn live_position(&self) -> Duration {
        let live = match self.state == PlaybackState::Playing {
            true => self.clock.now(),
            false => self.position,
        };
        match self.track.as_ref().map(|track| track.duration) {
            Some(total) if !total.is_zero() => live.min(total),
            _ => live,
        }
    }

    pub fn track(&self) -> Option<&Track> {
        self.track.as_ref()
    }

    /// Shows the song the playing station says it plays in place of the station, or the station
    /// again once it names nothing, and looks up the song's cover.
    fn hear(&mut self, title: Option<String>, cx: &mut Context<Self>) {
        // a title still on its way when the station was stopped names nothing that plays
        if self.intent == Intent::Pause {
            return;
        }
        let Some(playing) = self.track.as_ref().filter(|_| self.listen_mode().live()) else {
            return;
        };
        let (shown, lookup) = self.on_air.hear(playing, title);
        self.track = Some(shown);
        cx.notify();
        let Some(lookup) = lookup else {
            return;
        };
        let searched = lookup.run(cx);
        let task = cx.spawn(async move |this, cx| {
            let (title, found) = searched.await;
            this.update(cx, |this, cx| {
                let Some(cover) = this.on_air.found(&title, found) else {
                    return;
                };
                // a song played since then keeps its own cover
                if this.listen_mode().live()
                    && let Some(track) = this.track.as_mut()
                {
                    track.cover = Some(cover.into());
                    cx.notify();
                }
            })
            .ok();
        });
        self.on_air.hold(task);
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.state, PlaybackState::Loading)
    }

    /// Whether a track is loaded, whatever it is doing.
    fn has_active_playback(&self) -> bool {
        self.track.is_some()
            && matches!(
                self.state,
                PlaybackState::Playing | PlaybackState::Paused | PlaybackState::Loading
            )
    }

    pub fn volume(&self) -> f32 {
        self.level
    }

    /// Whether the shown playback device is silent.
    pub fn muted(&self, cx: &App) -> bool {
        self.shown_volume(cx) <= MUTE_THRESHOLD
    }

    /// Toggles mute using the volume of the current playback device.
    pub fn toggle_muted(&mut self, cx: &mut Context<Self>) {
        self.set_muted(!self.muted(cx), cx);
    }

    /// Mutes or restores the shown playback device without saving the temporary level.
    pub fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        if self.dj_speaking(cx) {
            return;
        }
        let target = self.steered(cx).map(|remote| remote.device.id);
        let current = self.shown_volume(cx);
        let Some(level) = self.mute.change(muted, current, target) else {
            return;
        };
        self.apply_volume(level, false, cx);
    }

    /// Updates mute memory when the steered device reports its volume.
    pub(crate) fn reported_steered_volume(&mut self, device: &str, level: f32) {
        self.mute.reported_volume(device, level);
    }

    /// The gain the volume applies, 1 at full volume.
    pub fn volume_gain(&self) -> f32 {
        gain(self.level)
    }

    pub fn set_volume(&mut self, level: f32, cx: &mut Context<Self>) {
        if self.dj_speaking(cx) {
            return;
        }
        self.mute.volume_changed();
        self.apply_volume(level, true, cx);
    }

    /// Changes the volume on the shown device and optionally remembers it as the preference.
    fn apply_volume(&mut self, level: f32, remember: bool, cx: &mut Context<Self>) {
        self.sliding = None;
        if let Some((devices, steered)) = self.steering(cx) {
            devices.update(cx, |devices, cx| {
                devices.set_volume(&steered.device.id, level.clamp(0., 1.), cx)
            });
            cx.notify();
            return;
        }
        self.level = level.clamp(0., 1.);
        if remember {
            self.settings
                .update(cx, |settings, cx| settings.set_volume(self.level, cx));
        }
        self.apply_gain();
        cx.notify();
    }

    /// Follows the volume slider while it is dragged: the level is heard at once, but nothing is
    /// saved and no observer wakes, since nearly every view and the media controls observe
    /// playback. The caller repaints itself, and calls `end_volume_slide` when the slider is let go.
    /// Another device that has playback is sent the level at most every `VOLUME_SEND`, since each
    /// change is a request it takes its time to answer.
    pub fn slide_volume(&mut self, level: f32, cx: &App) {
        if self.dj_speaking(cx) {
            return;
        }
        let level = level.clamp(0., 1.);
        self.mute.volume_changed();
        let steering = self.steering(cx);
        let steered = steering
            .as_ref()
            .map(|(_, steered)| steered.device.id.clone());
        let (device, mut sent) = match self.sliding.take() {
            Some(slide) => (slide.device, slide.sent),
            None => (steered.clone(), None),
        };
        if let (Some((devices, _)), Some(id)) = (&steering, &device)
            && device == steered
            && sent.is_none_or(|sent| sent.elapsed() >= VOLUME_SEND)
        {
            devices.read(cx).control(id, Command::Volume(level));
            sent = Some(Instant::now());
        }
        // only a drag that began here and still is here is heard here
        let here = device.is_none() && steered.is_none();
        self.sliding = Some(Slide {
            level,
            device,
            sent,
        });
        if !here {
            return;
        }
        self.level = level;
        self.apply_gain();
    }

    /// Saves the level the slider was let go at and tells every observer, once per drag. A drag
    /// goes only to the device it started on, so one whose playback moved meanwhile is dropped.
    pub fn end_volume_slide(&mut self, cx: &mut Context<Self>) {
        let Some(slide) = self.sliding.take() else {
            return;
        };
        let steered = self.steered(cx).map(|steered| steered.device.id);
        if slide.device != steered {
            cx.notify();
            return;
        }
        self.set_volume(slide.level, cx);
    }

    /// Turns the volume by `steps` notches of `VOLUME_STEP` from the level shown, which is the
    /// other device's level while one is steered.
    pub fn nudge_volume(&mut self, steps: i8, cx: &mut Context<Self>) {
        let level = volume_after(self.shown_volume(cx), steps);
        self.set_volume(level, cx);
    }

    /// Moves `SEEK_STEP` forward or back through the shown track, stopping at its start and end.
    /// Seeks the other device while one is steered, and does nothing without a track.
    pub fn skip(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.dj_speaking(cx) {
            return;
        }
        let (shown, total) = self.shown_time(cx);
        if total.is_zero() {
            return;
        }
        let at = match self.steered(cx) {
            Some(_) => shown,
            None => self.seek_target.unwrap_or_else(|| self.live_position()),
        };
        self.seek(seek_target(at, total, forward), cx);
    }

    /// Sends the gain for the current level to both engines.
    fn apply_gain(&self) {
        let level = gain(self.level);
        if let Some(engine) = self.engine.as_ref() {
            engine.set_gain(level);
        }
        if let Some(engine) = self.local_engine.as_ref() {
            engine.set_gain(level);
        }
    }

    pub fn normalisation(&self) -> bool {
        self.normalisation
    }

    pub fn gapless(&self) -> bool {
        self.gapless
    }

    pub fn transcode(&self) -> Transcode {
        self.transcode
    }

    pub fn quality(&self) -> Quality {
        self.quality
    }

    pub fn keep_tracks(&self) -> bool {
        self.keep_tracks
    }

    pub fn cache_gb(&self) -> u32 {
        self.cache_gb
    }

    /// What the cache and the downloads take on disk, in bytes, as last measured.
    pub fn usage(&self) -> Option<(u64, u64)> {
        self.usage
    }

    /// Measures what the cache and the downloads take on disk, off the main thread.
    pub fn measure_storage(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        self.measured(cx, move || vault.usage());
    }

    /// Removes every download of every provider and measures the vault again after. The lists
    /// of what was downloaded are [`Downloads`](crate::Downloads)' to clear.
    pub(crate) fn remove_downloads(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        self.measured(cx, move || {
            vault.forget_downloads();
            vault.usage()
        });
    }

    /// Removes every cached track, downloads aside, and measures the vault again after.
    pub fn clear_cache(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        self.measured(cx, move || {
            vault.forget();
            vault.usage()
        });
    }

    /// Runs `work` off the main thread and keeps the usage it answers.
    fn measured(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> (u64, u64) + Send + 'static,
    ) {
        self.measuring = Some(cx.spawn(async move |this, cx| {
            let usage = cx.background_executor().spawn(async move { work() }).await;
            this.update(cx, |this, cx| {
                if this.usage != Some(usage) {
                    this.usage = Some(usage);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Changes how many gigabytes the cache of played tracks may take. A lower limit evicts
    /// the least recently played tracks right away. Downloads do not count toward it, and
    /// Spotify's own files do but only follow a new limit at its next sign-in.
    pub fn set_cache_gb(&mut self, gb: u32, cx: &mut Context<Self>) {
        let (low, high) = crate::vault::CACHE_GB_RANGE;
        let gb = gb.clamp(low, high);
        if self.cache_gb == gb {
            return;
        }
        self.cache_gb = gb;
        self.settings
            .update(cx, |settings, cx| settings.set_cache_gb(gb, cx));
        let vault = self.vault.clone();
        let bytes = crate::vault::bytes(gb);
        self.resize = Some(cx.background_spawn(async move { vault.set_limit(bytes) }));
        cx.notify();
    }

    /// Fetches all of a streaming track into the downloads without playing it, through the
    /// engine that would play it. `None` while there is no streaming engine.
    pub fn download(
        &self,
        id: &str,
        progress: music::Fraction,
    ) -> Option<BoxFuture<'static, Result<()>>> {
        self.engine
            .as_deref()
            .map(|engine| engine.download(&TrackId::Provider(id.to_owned()), progress))
    }

    /// Whether a streaming track plays with no network, which takes a download the provider can
    /// open offline. Until the vault has its key the engine cannot tell which tracks are
    /// downloaded, so the list of downloads answers for it, and the engine waits for the key.
    fn plays_offline(&self, id: &str, cx: &App) -> bool {
        let Some(engine) = self.engine.as_deref() else {
            return false;
        };
        let track = TrackId::Provider(id.to_owned());
        match self.vault.unlocking() {
            true => engine.plays_offline(&track) && crate::downloads::downloaded(id, cx),
            false => engine.plays_offline(&track),
        }
    }

    /// Removes the download of a streaming track.
    pub fn discard(&self, id: &str) {
        if let Some(engine) = self.engine.as_deref() {
            engine.discard(&TrackId::Provider(id.to_owned()));
        }
    }

    /// The vault downloads and the cache share, for removing every download at once.
    pub fn vault(&self) -> &Arc<Vault> {
        &self.vault
    }

    /// Rewrites the downloads `ids` that are still sealed as plain files, for a provider that
    /// keeps plain downloads. `None` while there is no streaming engine.
    pub fn unseal(&self, ids: Vec<String>) -> Option<BoxFuture<'static, ()>> {
        let ids = ids.into_iter().map(TrackId::Provider).collect();
        self.engine.as_deref().map(|engine| engine.unseal(ids))
    }

    /// Turns caching played tracks on or off. Turning it off also removes every cached track,
    /// and downloads stay.
    pub fn set_keep_tracks(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.keep_tracks == on {
            return;
        }
        self.keep_tracks = on;
        self.vault.set_caching(on);
        self.settings
            .update(cx, |settings, cx| settings.set_keep_tracks(on, cx));
        if !on {
            self.clear_cache(cx);
        }
        cx.notify();
    }

    pub fn set_gapless(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.gapless == on {
            return;
        }
        self.gapless = on;
        self.settings
            .update(cx, |settings, cx| settings.set_gapless(on, cx));
        self.retune(false, cx);
    }

    /// Changes how a converting server is asked to send tracks. The current track reloads in the
    /// new format where it was.
    pub fn set_transcode(&mut self, transcode: Transcode, cx: &mut Context<Self>) {
        if self.transcode == transcode {
            return;
        }
        self.transcode = transcode;
        self.settings
            .update(cx, |settings, cx| settings.set_transcode(transcode, cx));
        self.retune(true, cx);
    }

    /// Changes the stream level asked of a streaming service. The current track reloads at the
    /// new level where it was.
    pub fn set_quality(&mut self, quality: Quality, cx: &mut Context<Self>) {
        if self.quality == quality {
            return;
        }
        self.quality = quality;
        self.settings
            .update(cx, |settings, cx| settings.set_quality(quality, cx));
        self.retune(true, cx);
    }

    pub fn set_normalisation(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.normalisation == on {
            return;
        }
        self.normalisation = on;
        self.settings
            .update(cx, |settings, cx| settings.set_normalisation(on, cx));
        self.retune(false, cx);
    }

    /// Whether the current track plays through the local engine.
    pub(crate) fn local_active(&self) -> bool {
        self.track
            .as_ref()
            .and_then(|track| track.id.as_ref())
            .is_some_and(TrackId::plays_locally)
    }

    /// Hands the changed settings to the running engines. One that cannot take them is rebuilt.
    /// With `refetch` the streaming engine reloads the current track at the new ask where it
    /// stands, since what it fetched is at the old one.
    fn retune(&mut self, refetch: bool, cx: &mut Context<Self>) {
        let tuning = self.tuning();
        // both engines drop what they fetched or lined up ahead at the old ask
        if refetch {
            self.preloaded = None;
        }
        if self
            .local_engine
            .as_ref()
            .is_some_and(|engine| !engine.retune(tuning))
        {
            self.restart_output(true, None, cx);
        }
        match self.engine.as_ref().map(|engine| engine.retune(tuning)) {
            Some(false) => self.restart_output(false, None, cx),
            Some(true) if refetch => self.reopen(false, None, false, cx),
            _ => {}
        }
        cx.notify();
    }

    /// The settings the engines play with.
    fn tuning(&self) -> Tuning {
        Tuning {
            normalisation: self.normalisation,
            gapless: self.gapless,
            ask: Ask {
                quality: self.quality,
                transcode: self.transcode,
            },
        }
    }

    /// Rebuilds the streaming engine, resuming where it was unless a local track is playing.
    fn restart_engine(&mut self, cx: &mut Context<Self>) {
        self.restart_output(false, None, cx);
        cx.notify();
    }

    /// Rebuilds the streaming engine after the provider changed which engine it plays through,
    /// and lifts a refusal the old one ran into. The track carries over where it stands.
    pub(crate) fn switch_engine(&mut self, cx: &mut Context<Self>) {
        self.refused = None;
        self.failures = 0;
        self.restart_engine(cx);
    }

    /// Rebuilds every running engine on the audio device it should play on now, as when the
    /// device is chosen in settings.
    pub(crate) fn restart_outputs(&mut self, cx: &mut Context<Self>) {
        self.restart_output(false, None, cx);
        self.restart_output(true, None, cx);
    }

    /// Rebuilds the streaming engine when it plays through a program that stays on the device it
    /// opened, so it moves to the system's new default output as Sonora's own stream did.
    pub(crate) fn follow_default_output(&mut self, cx: &mut Context<Self>) {
        if !self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.keeps_device())
        {
            return;
        }
        log::info!("playback: the system default output moved, restarting the streaming engine");
        self.restart_output(false, None, cx);
    }

    /// Rebuilds the streaming engine when it plays through a program that takes the chosen
    /// output device only as it starts, so it moves on or off that device as it comes or goes.
    pub(crate) fn follow_chosen_output(&mut self, cx: &mut Context<Self>) {
        if !self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.takes_device_at_start())
        {
            return;
        }
        log::info!("playback: the chosen output came or went, restarting the streaming engine");
        self.restart_output(false, None, cx);
    }

    /// Rebuilds the local or the streaming engine, if it is running, on the audio device it
    /// should play on now. The engine of the current track reloads it where the clock stood,
    /// playing if it was and held paused there if it was not; the other one, or one with nothing
    /// loaded, comes back empty, so its stream still reopens at the device's new rate. A failed
    /// track is left as it is.
    fn restart_output(
        &mut self,
        local: bool,
        heard: Option<(TrackId, Duration)>,
        cx: &mut Context<Self>,
    ) {
        self.reopen(local, heard, true, cx);
    }

    /// Reloads the current track where it stands on the local or the streaming engine, as
    /// [`Self::restart_output`] says, rebuilding that engine first when `rebuild` is set.
    fn reopen(
        &mut self,
        local: bool,
        heard: Option<(TrackId, Duration)>,
        rebuild: bool,
        cx: &mut Context<Self>,
    ) {
        let running = match local {
            true => self.local_engine.is_some(),
            false => self.engine.is_some(),
        };
        if !running {
            return;
        }
        let playback = match local {
            true => self.session.read(cx).local_playback(),
            false => self.session.read(cx).playback(),
        };
        let Some(playback) = playback else {
            return;
        };
        let current = self
            .track
            .clone()
            .filter(|track| track.id.is_some() && local == self.local_active());
        // what the output had played beats the clock, which kept running while the device
        // switched and would put the reload past the start of a track that just began
        let at = heard
            .filter(|(id, _)| current.as_ref().and_then(|track| track.id.as_ref()) == Some(id))
            .map(|(_, at)| at)
            .unwrap_or_else(|| self.live_position());
        // a play the engine has yet to confirm, as when the output it woke had to reopen,
        // still plays on the new one
        let playing = match self.state {
            PlaybackState::Playing => Some(true),
            PlaybackState::Loading | PlaybackState::Paused => Some(self.intent == Intent::Play),
            PlaybackState::Idle => Some(false),
            PlaybackState::Failed(_) => None,
        };
        // the engine holds a paused track where it stood as it starts, as it does a restored one
        if current.is_some() {
            self.load = None;
            self.preloaded = None;
            self.resume_at = (playing == Some(false)).then_some(at);
        }

        match (rebuild, local) {
            (false, _) => self.prepare_resume(cx),
            (true, true) => {
                log::info!("playback: restarting the audio engine");
                self.local_task = None;
                retire(self.local_engine.take());
                self.start_local_engine(playback, cx);
            }
            (true, false) => {
                log::info!("playback: restarting the audio engine");
                self.task = None;
                retire(self.engine.take());
                self.start_engine(playback, cx);
            }
        }
        if let Some(track) = current
            && playing == Some(true)
        {
            self.load_from(&track, at, Start::Pick, cx);
        }
    }

    /// Whether a track's failure is the session having gone stale, in which case the session
    /// reconnects and playback continues from `rebind`.
    fn ask_for_reconnect(&mut self, cx: &mut Context<Self>) -> bool {
        if self.track.is_none() {
            return false;
        }
        self.awaiting_reconnect = self
            .session
            .update(cx, |session, cx| session.reconnect_if_stale(cx));
        self.awaiting_reconnect
    }

    /// Moves playback onto a fresh engine, as after a reconnect, and resumes where it was if it
    /// was playing, loading to play, or waiting to.
    fn rebind(&mut self, playback: Arc<dyn PlaybackFactory>, cx: &mut Context<Self>) {
        let resume = match self.state {
            PlaybackState::Playing => true,
            PlaybackState::Loading => self.intent == Intent::Play,
            _ => false,
        } || self.awaiting_reconnect;
        self.awaiting_reconnect = false;
        let at = self.live_position();
        self.task = None;
        self.engine = None;
        self.preloaded = None;
        self.blocked_until = None;
        if self.track.is_some() {
            self.resume_at = Some(at);
        }
        self.start_engine(playback, cx);
        if resume {
            self.resume(cx);
        }
    }

    /// What an engine starts with: the settings and the handles every engine shares.
    fn config(&self) -> PlaybackConfig {
        PlaybackConfig {
            tuning: self.tuning(),
            position_interval: POSITION_INTERVAL,
            gain: gain(self.level),
            equalizer: self.equalizer.clone(),
            meter: self.meter.clone(),
            analyzer: self.analyzer.clone(),
            vault: Some(self.vault.clone()),
        }
    }

    /// Builds the streaming engine and starts pumping its events.
    fn start_engine(&mut self, playback: Arc<dyn PlaybackFactory>, cx: &mut Context<Self>) {
        let (engine, events) = playback.start(self.config());

        self.listen(events, false, cx);
        engine.repeat(self.repeat);
        self.engine = Some(engine);
        self.refused = None;
        if !self.local_active() {
            self.state = PlaybackState::Idle;
            self.position = Duration::ZERO;
            self.clock.reset(Duration::ZERO, false);
        }
        self.prepare_resume(cx);
        cx.notify();
    }

    fn start_local_engine(&mut self, playback: Arc<dyn PlaybackFactory>, cx: &mut Context<Self>) {
        let (engine, events) = playback.start(self.config());

        self.listen(events, true, cx);
        self.local_engine = Some(engine);
        self.prepare_resume(cx);
    }

    /// Shows `fresh` as the playing track when it is a newer copy of the same one, leaving the
    /// audio alone. The length the engine reported stays, since positions are measured against it,
    /// and so does who queued it when the copy does not say.
    pub(crate) fn refresh_track(&mut self, fresh: &Track, cx: &mut Context<Self>) {
        let Some(track) = self.track.as_ref().filter(|track| track.id == fresh.id) else {
            return;
        };
        let mut fresh = Track {
            duration: track.duration,
            ..fresh.clone()
        };
        if fresh.meta.added_by.is_none() {
            fresh
                .meta
                .edit(|meta| meta.added_by.clone_from(&track.meta.added_by));
        }
        if track == &fresh {
            return;
        }
        self.track = Some(fresh);
        cx.notify();
    }

    /// Applies rescanned tags without restarting audio; a moved file reopens at the same position.
    fn refresh_local_metadata(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.track.as_ref() else {
            return;
        };
        let Some(track) = previous
            .id
            .as_ref()
            .and_then(|id| self.session.read(cx).refreshed_local_track(id))
            .cloned()
        else {
            return;
        };
        if previous == &track {
            return;
        }
        let moved = previous.id != track.id;
        if moved
            && track.playable
            && let Some(id) = track.id.as_ref()
        {
            let playing = self.intent == Intent::Play
                && matches!(self.state, PlaybackState::Playing | PlaybackState::Loading);
            self.load = None;
            self.seek_in_flight = None;
            self.seek_next = None;
            self.seek_target = None;
            self.intent = match playing {
                true => Intent::Play,
                false => Intent::Pause,
            };
            self.resume_ready = !playing;
            self.clock.reset(self.position, false);
            if let Some(engine) = self.engine_for(id) {
                let reopened = match playing {
                    true => engine.load(id, self.position, false),
                    false => engine.load_paused_at(id, self.position),
                };
                if let Err(error) = reopened {
                    self.track = Some(track);
                    return self
                        .failed(format!("cannot reopen a moved local track: {error:#}"), cx);
                }
            }
        }
        self.track = Some(track);
        self.preloaded = None;
        self.remember(true, cx);
        cx.notify();
    }

    /// Pumps an engine's events into `on_backend_event` until the engine is dropped.
    fn listen(&mut self, mut events: Box<dyn PlaybackEvents>, local: bool, cx: &mut Context<Self>) {
        let task = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                if this
                    .update(cx, |this, cx| this.on_backend_event(event, local, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        match local {
            true => self.local_task = task,
            false => self.task = task,
        }
    }

    /// Applies what an engine reports. Events from the engine not playing the current track,
    /// or about another track, are dropped, so a late event from a previous load cannot move
    /// the clock.
    fn on_backend_event(&mut self, event: BackendEvent, local: bool, cx: &mut Context<Self>) {
        // an engine whose output has to reopen is rebuilt whether it plays the current track
        // or sits idle, since a dead engine would take the next track and play nothing
        if let BackendEvent::OutputChanged { heard } = event {
            self.restart_output(local, heard, cx);
            return;
        }
        // kept for whichever track it names, since a queued track reports before it plays
        if let BackendEvent::Signal { id, track } = event {
            self.learn_signal(id, track, cx);
            return;
        }
        // another app asked the engine for something, which Devices carries out as it does a
        // command over Connect. It reads playback while it runs, so it waits for this update.
        if let BackendEvent::Commanded(command) = event {
            if let Some(devices) = self.devices.as_ref().and_then(|devices| devices.upgrade()) {
                cx.defer(move |cx| devices.update(cx, |devices, cx| devices.run(command, cx)));
            }
            return;
        }
        if local != self.local_active() {
            return;
        }
        let current_id = self.track.as_ref().and_then(|track| track.id.as_ref());
        if let Some(event_id) = event.id()
            && current_id != Some(event_id)
        {
            return;
        }
        match event {
            // A Loading with the current id is the engine restarting the load at a seek
            // target, so a seek queued behind it must survive.
            BackendEvent::Position { .. }
            | BackendEvent::Length { .. }
            | BackendEvent::Downloaded { .. }
            | BackendEvent::Titled { .. }
            | BackendEvent::Loading { .. } => {}
            BackendEvent::Playing { .. }
            | BackendEvent::Paused { .. }
            | BackendEvent::Seeked { .. } => {
                self.seek_in_flight = None;
            }
            _ => {
                self.seek_in_flight = None;
                self.seek_next = None;
            }
        }
        match event {
            // rebuilt or kept before the filters above
            BackendEvent::OutputChanged { .. }
            | BackendEvent::Signal { .. }
            | BackendEvent::Commanded(_) => {}
            BackendEvent::Unavailable { .. }
            | BackendEvent::Throttled { .. }
            | BackendEvent::Refused
            | BackendEvent::Unsubscribed { .. }
            | BackendEvent::Blocked
                if self.resume_ready =>
            {
                self.resume_ready = false;
                self.state = PlaybackState::Paused;
                log::warn!("playback: cannot hold the restored track, waiting for play");
            }
            BackendEvent::Playing { .. } if self.overtaken(Intent::Play) => {
                log::debug!("playback: ignoring a play the user has since paused");
            }
            BackendEvent::Paused { .. } if self.overtaken(Intent::Pause) => {
                log::debug!("playback: ignoring a pause the user has since undone");
            }
            BackendEvent::Loading { at, .. } => {
                self.state = PlaybackState::Loading;
                self.position = at;
                self.clock.reset(at, false);
            }
            BackendEvent::Playing { at, .. } => {
                let at = self.landed(at);
                let started = self.state != PlaybackState::Playing;
                self.intent = Intent::Play;
                self.pressed = None;
                self.state = PlaybackState::Playing;
                self.paused_at = None;
                self.failures = 0;
                self.throttles = 0;
                self.position = at;
                self.clock.reset(at, true);
                if started {
                    cx.emit(PlaybackEvent::StartedPlayback);
                }
                self.follow_up_seek(cx);
            }
            BackendEvent::Paused { at, .. } => {
                self.intent = Intent::Pause;
                self.pressed = None;
                self.state = PlaybackState::Paused;
                self.paused_at = Some(SystemTime::now());
                self.position = at;
                self.clock.reset(at, false);
                self.remember(true, cx);
                cx.emit(PlaybackEvent::Paused);
                self.follow_up_seek(cx);
            }
            BackendEvent::Seeked { at, .. } => {
                let at = self.landed(at);
                self.position = at;
                self.clock.reset(at, self.state == PlaybackState::Playing);
                self.remember(true, cx);
                cx.emit(PlaybackEvent::Seeked);
                self.follow_up_seek(cx);
            }
            BackendEvent::Position { at, .. } => {
                let mut failed = false;
                if self.seek_in_flight.is_some() {
                    self.stale_positions += 1;
                    if self.stale_positions <= STALE_POSITIONS {
                        return;
                    }
                    log::warn!("playback: the seek did not land, carrying on from {at:?}");
                    self.seek_in_flight = None;
                    failed = true;
                }
                self.position = at;
                match (self.state == PlaybackState::Playing, failed) {
                    (true, true) => self.clock.reset(at, true),
                    (true, false) => self.clock.correct(at),
                    (false, _) => self.clock.reset(at, false),
                }
                self.remember(false, cx);
                self.preload_next(at, cx);
                self.tick(cx);
                // a report that only moves the clock reaches the observers of `ticks` alone
                if !failed {
                    return;
                }
                self.follow_up_seek(cx);
            }
            BackendEvent::Downloaded { .. } => self.preload_upcoming(false, cx),
            BackendEvent::Titled { title, .. } => self.hear(title, cx),
            BackendEvent::Length { duration, .. } => {
                if let Some(track) = self.track.as_mut()
                    && !duration.is_zero()
                    && track.duration != duration
                {
                    track.duration = duration;
                }
            }
            // an end already on its way when the listener stopped the station moves nowhere
            BackendEvent::Ended { .. }
                if self.listen_mode().live() && self.intent == Intent::Pause => {}
            BackendEvent::Ended { .. } if self.dropped_live() => {
                let Some(station) = self.track.clone() else {
                    return;
                };
                log::info!("playback: the station stopped sending, tuning in again");
                // a fresh load, since the station's decoder is gone and a seamless one would
                // resume nothing
                self.load_after(&station, Start::Retry, cx);
            }
            BackendEvent::Ended { .. } => {
                let ended = self.track.take();
                self.ends += 1;
                self.state = PlaybackState::Idle;
                self.position = Duration::ZERO;
                self.clock.reset(Duration::ZERO, false);
                cx.emit(PlaybackEvent::EndedPlayback);
                match self.sleep == Some(Sleep::EndOfTrack) {
                    true => self.doze(cx),
                    false => self.advance(ended, cx),
                }
            }
            BackendEvent::SteppedBack { .. } => {
                self.track = None;
                self.state = PlaybackState::Idle;
                self.position = Duration::ZERO;
                self.clock.reset(Duration::ZERO, false);
                cx.emit(PlaybackEvent::EndedPlayback);
                if let Some(track) = self.queue.update(cx, |queue, cx| queue.previous(cx)) {
                    self.load_after(&track, Start::Segue, cx);
                }
            }
            BackendEvent::Throttled { .. } => self.throttled(cx),
            BackendEvent::Unavailable { .. } if self.ask_for_reconnect(cx) => {
                self.state = PlaybackState::Loading;
                log::warn!("playback: the provider went stale, waiting for a reconnect");
            }
            BackendEvent::Unavailable { timed_out, .. } => {
                let failed = self.track.take();
                self.fails += 1;
                self.given_up = failed.as_ref().and_then(|track| track.id.clone());
                let target = failed.as_ref().and_then(song_target);
                let name = failed
                    .as_ref()
                    .map_or_else(|| "?".to_owned(), |track| track.name.clone());
                log::warn!(
                    "playback: {name} failed to load, backing off {}s",
                    KEY_COOLDOWN.as_secs()
                );
                self.blocked_until = Some(Instant::now() + KEY_COOLDOWN);
                self.failures = self.failures.saturating_add(1);
                self.state = PlaybackState::Idle;
                self.position = Duration::ZERO;
                self.clock.reset(Duration::ZERO, false);
                let exhausted = self.failures >= FAILURE_LIMIT;
                match exhausted {
                    true => {
                        log::warn!("playback: {FAILURE_LIMIT} tracks failed in a row, stopping");
                        match timed_out || !self.module_suspect(cx) {
                            true => Toasts::show(
                                Outcome::Failed,
                                match timed_out {
                                    true => "toast-playback-timed-out",
                                    false => "toast-playback-stopped",
                                },
                                cx,
                            ),
                            false => {
                                let toast = Toast::new(Outcome::Failed, "toast-widevine-failed")
                                    .note("toast-widevine-borrowed")
                                    .open("nav-settings", Target::PlaybackSettings)
                                    .lasting();
                                Toasts::post(toast, cx);
                            }
                        }
                    }
                    false => Toasts::linked(
                        Outcome::Failed,
                        match timed_out {
                            true => "toast-track-timed-out",
                            false => "toast-track-unplayable",
                        },
                        name,
                        target,
                        cx,
                    ),
                }
                cx.emit(PlaybackEvent::EndedPlayback);
                match (exhausted || self.intent == Intent::Pause, self.repeat) {
                    (true, _) => self.hold_next(cx),
                    (false, Repeat::One) => self.segue_queue(cx),
                    (false, _) => self.advance(failed, cx),
                }
            }
            BackendEvent::Refused => {
                self.refuse(cx);
                cx.emit(PlaybackEvent::EndedPlayback);
            }
            BackendEvent::Gated => {
                self.gate(cx);
                cx.emit(PlaybackEvent::EndedPlayback);
            }
            BackendEvent::Unsubscribed { upgrade } => {
                self.unsubscribed(upgrade, cx);
                cx.emit(PlaybackEvent::EndedPlayback);
            }
            BackendEvent::Blocked => self.network_blocked(cx),
        }
        cx.notify();
    }

    /// Whether failing tracks point at the Widevine module: the current provider needs one,
    /// and the one in use is a browser's copy rather than one the user downloaded.
    fn module_suspect(&self, cx: &App) -> bool {
        self.session.read(cx).wants_drm()
            && cx
                .try_global::<Sonora>()
                .is_some_and(|sonora| sonora.drm.read(cx).borrowed())
    }

    /// Drops the streaming engine and everything derived from its session on sign-out. A local
    /// track keeps playing.
    fn teardown(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        self.engine = None;
        self.signals.retain(|(id, _)| id.plays_locally());
        self.on_air.forget_covers();

        if !self.local_active() {
            self.load = None;
            self.fetch = None;
            self.sought = None;
            self.warm = None;
            self.enqueue = None;
            self.suggest = None;
            self.seeded = None;
            self.leave_station();
            self.preloaded = None;
            self.skipped = None;
            self.blocked_until = None;
            self.failures = 0;
            self.throttles = 0;
            self.paused_at = None;
            self.refused = None;
            self.track = None;
            self.state = PlaybackState::Idle;
            self.position = Duration::ZERO;
            self.clock.reset(Duration::ZERO, false);
            self.resume_at = None;
            self.seek_in_flight = None;
            self.seek_next = None;
            self.seek_target = None;
            self.resume_ready = false;
            self.awaiting_reconnect = false;
            self.stored = Duration::ZERO;
            self.sleep = None;
            self.sleep_task = None;
        }
        cx.notify();
    }

    /// Stops with a reason the UI can show.
    fn failed(&mut self, problem: String, cx: &mut Context<Self>) {
        // A spoken link the DJ can no longer voice, such as one kept from an earlier launch,
        // gives way to the song it led to
        if self.dj_speaking(cx) {
            log::warn!("playback: skipping a DJ link that cannot play: {problem}");
            if self.song_after_speech(cx).is_some() {
                return self.next(cx);
            }
            // nothing follows the link, so the queue ends here
            self.halt(cx);
            self.track = None;
            self.state = PlaybackState::Idle;
            self.finish_queue(cx);
            return cx.notify();
        }
        log::error!("playback: {problem}");
        self.state = PlaybackState::Failed(problem);
        cx.notify();
    }

    /// Fails on a track its provider will not stream, such as a SoundCloud upload blocked in
    /// this region, and says so in a toast that links to its song page.
    fn unavailable(&mut self, track: &Track, cx: &mut Context<Self>) {
        self.failed(format!("{} is not available to stream", track.name), cx);
        Toasts::linked(
            Outcome::Failed,
            "toast-track-unavailable",
            track.name.clone(),
            song_target(track),
            cx,
        );
    }

    /// Asks for the current track again after the provider turned it down for now. The wait
    /// doubles with each refusal in a row. The first retry goes quietly, since a short burst
    /// often clears by then, and only the second refusal toasts. Past `THROTTLE_LIMIT`,
    /// or once the user has paused, the track is held until play.
    fn throttled(&mut self, cx: &mut Context<Self>) {
        let Some(track) = self.track.clone() else {
            return;
        };
        let provider = self
            .session
            .read(cx)
            .provider_name()
            .unwrap_or("this provider")
            .to_owned();
        let at = self.position;
        self.throttles = self.throttles.saturating_add(1);
        if self.intent == Intent::Pause {
            return self.hold(at, cx);
        }
        if self.throttles > THROTTLE_LIMIT {
            log::warn!(
                "playback: {provider} kept turning {} down, waiting for play",
                track.name
            );
            Toasts::about(Outcome::Failed, "toast-still-throttled", provider, cx);
            return self.hold(at, cx);
        }
        let wait = throttle_wait(self.throttles);
        log::warn!(
            "playback: {provider} turned {} down for now, retrying in {}s",
            track.name,
            wait.as_secs()
        );
        if self.throttles == 2 {
            Toasts::about(Outcome::Failed, "toast-throttled", provider, cx);
        }
        self.blocked_until = Some(Instant::now() + wait);
        self.load_from(&track, at, Start::Retry, cx);
    }

    /// Holds the track the provider would not load because it refuses the network the app
    /// connects from. Every other track would fail the same way, so the queue stays put, and
    /// pressing play tries again once the listener has changed networks.
    fn network_blocked(&mut self, cx: &mut Context<Self>) {
        let provider = self
            .session
            .read(cx)
            .provider_name()
            .unwrap_or("this provider")
            .to_owned();
        log::warn!("playback: {provider} refuses requests from this network, waiting for play");
        Toasts::about(Outcome::Failed, "toast-network-blocked", provider, cx);
        self.hold(self.position, cx);
    }

    /// Turns down a track that has to be streamed while the network is gone. Whatever plays
    /// keeps playing, since a local file needs nothing, and only a track the user picked says
    /// so out loud: the queue moving on by itself would otherwise toast once a track.
    fn unreachable(reason: Unreachable, start: Start, cx: &mut App) {
        log::warn!("playback: nothing streams while the network is gone");
        if start == Start::Pick {
            reason.toast(cx);
        }
    }

    /// Why `track` cannot play here while the network is gone, or `None` when it can. A local
    /// file and a download the provider opens offline always play.
    pub fn unreachable_reason(&self, track: &Track, cx: &App) -> Option<Unreachable> {
        self.reason(track.id.as_ref()?, cx)
    }

    fn reason(&self, id: &TrackId, cx: &App) -> Option<Unreachable> {
        if id.is_local() || !Network::lost(cx) {
            return None;
        }
        // a station streams like any song, but nothing of it is ever downloaded
        let song = id.provider();
        if song.is_some_and(|song| self.plays_offline(song, cx)) {
            return None;
        }
        Some(
            match song.is_some_and(|song| crate::downloads::downloaded(song, cx)) {
                true => {
                    let provider = self.session.read(cx).provider_name();
                    Unreachable::Download(provider.unwrap_or("this provider").to_owned().into())
                }
                false if Network::offline(cx) => Unreachable::OfflineMode,
                false => Unreachable::Offline,
            },
        )
    }

    /// Records that the provider wants a signed-in listener and stops until sign-in.
    fn gate(&mut self, cx: &mut Context<Self>) {
        let first = self.refused.is_none();
        self.refused = Some(Refusal::SignIn);
        self.track = None;
        self.blocked_until = None;
        let provider = self
            .session
            .read(cx)
            .provider_name()
            .unwrap_or("this provider");
        self.state = PlaybackState::Failed(format!(
            "{provider} only streams to a signed-in listener; nothing will play until you sign in"
        ));
        if first {
            log::warn!(
                "playback: {provider} only streams to a signed-in listener, nothing will play \
                 until you sign in"
            );
        }
        Toasts::about(
            Outcome::Failed,
            "toast-sign-in-to-play",
            provider.to_owned(),
            cx,
        );
        cx.notify();
    }

    /// Records that the account's plan streams no full tracks and stops until the account or
    /// its engine changes. The toast links to `upgrade`, the provider's page for a plan that
    /// does, since Soloist and retrying cannot get past it.
    fn unsubscribed(&mut self, upgrade: &'static str, cx: &mut Context<Self>) {
        let first = self.refused.is_none();
        self.refused = Some(Refusal::Plan(upgrade));
        self.track = None;
        self.blocked_until = None;
        let provider = self
            .session
            .read(cx)
            .provider_name()
            .unwrap_or("this provider")
            .to_owned();
        self.state = PlaybackState::Failed(format!(
            "{provider} streams no full tracks to this account's plan"
        ));
        if first {
            log::warn!(
                "playback: {provider} streams no full tracks to this account's plan, nothing \
                 will play until the account changes"
            );
        }
        let toast = Toast::new(Outcome::Failed, "toast-plan-refused")
            .name(provider)
            .visit("toast-plan-upgrade", upgrade);
        Toasts::post(toast, cx);
        cx.notify();
    }

    /// Whether the account in use has a plan that streams no full tracks, as the last load
    /// found. The account card says so.
    pub fn plan_refused(&self) -> bool {
        matches!(self.refused, Some(Refusal::Plan(_)))
    }

    /// Records that Spotify denied an audio key, or that Soloist can no longer sign in, and
    /// stops for the rest of the session. Where Soloist runs, the toast leads to its setup, which
    /// is the way past either. Elsewhere it explains the refusal.
    fn refuse(&mut self, cx: &mut Context<Self>) {
        let first = self.refused.is_none();
        self.refused = Some(Refusal::Keys);
        self.track = None;
        self.blocked_until = None;
        self.state = PlaybackState::Failed(
            "spotify denied an audio key for this account; nothing will play in this session"
                .to_owned(),
        );
        if first {
            log::error!(
                "playback: spotify denied an audio key for this account; nothing will play in \
                 this session"
            );
        }
        let note = match self
            .session
            .read(cx)
            .soloist_account()
            .is_some_and(soloist::ready_for)
        {
            true => "toast-soloist-refused",
            false => "toast-keys-refused",
        };
        let toast = Toast::new(Outcome::Failed, "toast-keys-error").note(note);
        let toast = match soloist::supported() {
            true => toast.lead("soloist-setup-title", Target::PlaybackSettings, |cx| {
                let soloist = Sonora::global(cx).soloist.clone();
                soloist.update(cx, |soloist, cx| soloist.begin(cx));
            }),
            false => toast.visit("toast-why", KEYS_FAQ),
        };
        Toasts::post(toast, cx);
        if let Some(soloist) = cx
            .try_global::<Sonora>()
            .map(|sonora| sonora.soloist.clone())
        {
            soloist.update(cx, |soloist, cx| soloist.refused(cx));
        }
        cx.notify();
    }
}

/// The song page a toast about `track` links to. A radio station has none.
fn song_target(track: &Track) -> Option<Target> {
    track
        .id
        .as_ref()
        .filter(|id| !id.is_station())
        .map(|id| Target::Song(SharedString::from(id.to_string())))
}

/// Says which files handed in from the OS could not be opened. One file is named with its
/// reason, several are counted with their names below, and when others did open it is a
/// warning, since those still play.
fn report_unread(unread: &[Unread], nothing_read: bool, cx: &mut App) {
    match (unread, nothing_read) {
        ([], _) => {}
        ([only], true) => match &only.error {
            Some(error) => Toasts::with_detail(
                Outcome::Failed,
                "toast-open-failed",
                Some(only.name.clone().into()),
                error.clone(),
                cx,
            ),
            None => Toasts::about(
                Outcome::Failed,
                "toast-open-unsupported",
                only.name.clone(),
                cx,
            ),
        },
        (_, true) => {
            let toast = Toast::new(Outcome::Failed, "toast-open-all-failed")
                .count(unread.len())
                .detail(listed(unread));
            Toasts::post(toast, cx);
        }
        (_, false) => Toasts::with_detail(
            Outcome::Warning,
            "toast-open-some-failed",
            None,
            listed(unread),
            cx,
        ),
    }
}

/// The names of unreadable files for a toast's detail line, cut short after `LISTED_FILES`.
fn listed(unread: &[Unread]) -> String {
    let mut names = unread
        .iter()
        .take(LISTED_FILES)
        .map(|file| file.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if unread.len() > LISTED_FILES {
        names.push_str(", …");
    }
    names
}

/// How long to wait before the retry that follows the `throttles`th refusal in a row.
fn throttle_wait(throttles: u8) -> Duration {
    let doublings = u32::from(throttles.saturating_sub(1)).min(8);
    THROTTLE_WAIT
        .saturating_mul(1 << doublings)
        .min(THROTTLE_CAP)
}

/// Drops an engine on a thread of its own. Spotify's waits for its player thread to end, which
/// sits out an output device that takes CoreAudio ten seconds to give up on, so dropping it here
/// would hold the window for as long.
fn retire(engine: Option<Box<dyn Player>>) {
    let Some(engine) = engine else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("engine-retire".to_owned())
        .spawn(move || drop(engine));
    if let Err(error) = spawned {
        log::warn!("playback: cannot retire the old engine off the main thread: {error}");
    }
}
/// The level `steps` notches of `VOLUME_STEP` from `level`, kept between silence and full volume.
fn volume_after(level: f32, steps: i8) -> f32 {
    (level + f32::from(steps) * VOLUME_STEP).clamp(0., 1.)
}

/// The position `SEEK_STEP` from `at` in the given direction, kept between the start of the track
/// and its end.
fn seek_target(at: Duration, total: Duration, forward: bool) -> Duration {
    match forward {
        true => at.saturating_add(SEEK_STEP).min(total),
        false => at.saturating_sub(SEEK_STEP),
    }
}

/// The positions in `tracks` that can start playback here: playable and not turned down from
/// this machine. Shuffling a replacement turns shuffle on only when one exists, so a folder that
/// cannot start leaves the queue already playing in its own order.
fn startable(tracks: &[Track], reachable: impl Fn(&Track) -> bool) -> Vec<usize> {
    tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| track.playable && reachable(track))
        .map(|(index, _)| index)
        .collect()
}

/// Puts the spoken links `lead_in` names in front of each song of `tracks`, moving `index` to
/// the first link of the song it names. A set batch keeps its own speech, even when it has none,
/// and a list that already holds speech passes as it is so it is not voiced twice.
fn voiced_tracks(
    tracks: Vec<Track>,
    index: usize,
    links: LeadIns,
    speaks: impl Fn(&Track) -> bool,
    lead_in: impl Fn(&TrackId) -> Vec<Track>,
) -> (Vec<Track>, usize) {
    if links == LeadIns::Kept || tracks.iter().any(speaks) {
        return (tracks, index);
    }
    let mut voiced = Vec::with_capacity(tracks.len() * 2);
    let mut start = index;
    for (at, track) in tracks.into_iter().enumerate() {
        if at == index {
            start = voiced.len();
        }
        if let Some(id) = &track.id {
            voiced.extend(lead_in(id));
        }
        voiced.push(track);
    }
    (voiced, start)
}

/// Reads songs, each through the client of its own shelf, a few at a time and in their order. A
/// song that cannot be read is left out, and the read fails only when none could be.
async fn read_songs(songs: Vec<(Arc<dyn MusicApi>, String)>) -> Result<Vec<Track>> {
    let reads: Vec<_> = songs
        .into_iter()
        .map(|(client, id)| async move { client.track(&id).await })
        .collect();
    let read: Vec<Result<Track>> = stream::iter(reads).buffered(SONG_READS).collect().await;
    let mut tracks = Vec::new();
    let mut failure = None;
    for song in read {
        match song {
            Ok(track) => tracks.push(track),
            Err(error) => {
                log::warn!("playback: cannot read a dropped song: {error:#}");
                failure = Some(error);
            }
        }
    }
    match (tracks.is_empty(), failure) {
        (true, Some(error)) => Err(error),
        _ => Ok(tracks),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use music::{Track, TrackId};

    use super::{
        DEFAULT_UNMUTE_VOLUME, LeadIns, LiveClock, MuteMemory, VOLUME_STEP, gain, seek_target,
        startable, voiced_tracks, volume_after,
    };

    #[test]
    fn never_amplifies_past_unity() {
        assert_eq!(gain(1.), 1.);
        for step in 0..=100 {
            assert!(gain(step as f32 / 100.) <= 1.);
        }
    }

    #[test]
    fn silences_a_closed_slider() {
        assert_eq!(gain(0.), 0.);
        assert_eq!(gain(-1.), 0.);
        assert_eq!(gain(2.), 1.);
    }

    #[test]
    fn rises_with_the_slider() {
        let mut last = gain(0.);
        for step in 1..=100 {
            let next = gain(step as f32 / 100.);
            assert!(next > last, "gain fell at {step}");
            last = next;
        }
    }

    #[test]
    fn halves_the_slider_to_the_taper_midpoint() {
        let expected = 10f32.powf(-super::TAPER_DB / 40.);
        assert!((gain(0.5) - expected).abs() < 1e-6);
    }

    #[test]
    fn mute_restores_the_last_volume_and_repeated_switches_are_safe() {
        let mut mute = MuteMemory::default();
        assert_eq!(mute.change(true, 0.62, None), Some(0.));
        assert_eq!(mute.change(true, 0., None), None);
        assert_eq!(mute.change(false, 0., None), Some(0.62));
        assert_eq!(mute.change(false, 0.62, None), None);
    }

    #[test]
    fn a_volume_change_while_muted_discards_the_stale_restore_level() {
        let mut mute = MuteMemory::default();
        assert_eq!(mute.change(true, 0.4, None), Some(0.));
        mute.volume_changed();
        assert_eq!(mute.change(false, 0.25, None), None);
    }

    #[test]
    fn mute_handles_zero_volume_without_inventing_a_restore_level() {
        let mut mute = MuteMemory::default();
        assert_eq!(mute.change(true, 0., None), None);
        assert_eq!(mute.change(false, 0., None), Some(DEFAULT_UNMUTE_VOLUME));
    }

    #[test]
    fn mute_does_not_restore_a_different_remote_device() {
        let mut mute = MuteMemory::default();
        assert_eq!(mute.change(true, 0.55, Some("device-a".into())), Some(0.));
        assert_eq!(
            mute.change(false, 0., Some("device-b".into())),
            Some(DEFAULT_UNMUTE_VOLUME)
        );
    }

    #[test]
    fn live_clock_does_not_jump_when_corrected() {
        let began = Instant::now();
        let mut clock = LiveClock {
            base: Duration::from_secs(10),
            since: Some(began),
            correction: 0.,
            settle: 1.,
        };
        let corrected = began + Duration::from_millis(500);
        let before = clock.at(corrected);

        clock.correct_at(Duration::from_secs(10), corrected);

        assert_eq!(clock.at(corrected), before);
    }

    #[test]
    fn live_clock_slews_backward_corrections_without_reversing() {
        let began = Instant::now();
        let corrected = began + Duration::from_secs(1);
        let mut clock = LiveClock {
            base: Duration::from_secs(10),
            since: Some(began),
            correction: 0.,
            settle: 1.,
        };
        clock.correct_at(Duration::from_secs(9), corrected);

        let samples = (0..=30).map(|step| clock.at(corrected + Duration::from_millis(step * 100)));
        let mut previous = Duration::ZERO;
        for sample in samples {
            assert!(sample >= previous);
            previous = sample;
        }
    }

    #[test]
    fn volume_keys_move_by_the_wheel_step() {
        assert!((volume_after(0.5, 1) - (0.5 + VOLUME_STEP)).abs() < 1e-6);
        assert!((volume_after(0.5, -1) - (0.5 - VOLUME_STEP)).abs() < 1e-6);
        assert!((volume_after(0.5, 1) - 0.55).abs() < 1e-6);
    }

    #[test]
    fn volume_keys_stop_at_silence_and_full_volume() {
        assert_eq!(volume_after(0.98, 1), 1.);
        assert_eq!(volume_after(0.02, -1), 0.);
        assert_eq!(volume_after(1., 1), 1.);
    }

    #[test]
    fn seek_keys_move_five_seconds_each_way() {
        let total = Duration::from_secs(100);
        assert_eq!(
            seek_target(Duration::from_secs(10), total, true),
            Duration::from_secs(15)
        );
        assert_eq!(
            seek_target(Duration::from_secs(10), total, false),
            Duration::from_secs(5)
        );
    }

    #[test]
    fn seek_keys_stop_at_the_start_and_end_of_the_track() {
        let total = Duration::from_secs(100);
        assert_eq!(
            seek_target(Duration::from_secs(2), total, false),
            Duration::ZERO
        );
        assert_eq!(seek_target(Duration::from_secs(98), total, true), total);
    }

    #[test]
    fn a_dj_set_without_speech_keeps_none_from_another_set() {
        let song = Track {
            id: Some(TrackId::Provider("song".to_owned())),
            name: "song".to_owned(),
            playable: true,
            ..Track::default()
        };
        let later = Track {
            id: Some(TrackId::Provider("later".to_owned())),
            name: "later".to_owned(),
            playable: true,
            ..Track::default()
        };
        let (kept, index) = voiced_tracks(
            vec![song.clone()],
            0,
            LeadIns::Kept,
            |_| false,
            |_| vec![later.clone()],
        );
        assert_eq!(kept, vec![song.clone()]);
        assert_eq!(index, 0);

        let (filled, index) = voiced_tracks(
            vec![song.clone()],
            0,
            LeadIns::Filled,
            |_| false,
            |_| vec![later.clone()],
        );
        assert_eq!(filled, vec![later, song]);
        assert_eq!(index, 0);
    }

    #[test]
    fn only_playable_reachable_tracks_can_start_shuffled() {
        let track = |playable| Track {
            playable,
            ..Track::default()
        };
        assert!(startable(&[track(false)], |_| true).is_empty());
        assert!(startable(&[track(true)], |_| false).is_empty());
        assert_eq!(startable(&[track(false), track(true)], |_| true), vec![1]);
    }
}
