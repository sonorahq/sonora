//! Playback: one task that owns the play order and the engine of the account it plays from.
//!
//! The order is the desktop app's `logic::queue::Order` and the engine is the provider's own, so
//! what plays after what and how it sounds follow the same code as on the desktop. This file only
//! joins the two and tells the app what changed.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use logic::origin::Provenance;
use logic::queue::{Fetched, Order, QueueKind, QueuePlacement, QueuePosition, Request, Resume};
use logic::session::PROBE;
use music::vault::Vault;
use music::{
    Cause, Encoding, ItemId, PlaybackConfig, PlaybackEvent, PlaybackFactory, TrackId, TrackSignal,
    Tuning, Unplayable,
};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::connect::{self, Lineup, PlaybackDevice};
use crate::guard::{attempt, caught};
use crate::history::History;
use crate::keeper::{Keeper, Kept, Left};
use crate::models::{Copier, Track};
use crate::reports::{self, Reports};
use crate::retiring::Retiring;
use crate::session::{Accounts, Renewal};
use crate::streams::Streams;
use crate::webplayer::AppleOutput;
use crate::{apple, systemplayer};

pub(crate) mod ai;
mod foresight;
pub(crate) mod listening;
pub(crate) mod radio;
pub(crate) mod sections;
#[cfg(test)]
pub(crate) mod tests;

pub use listening::{
    SessionMember, SessionNotice, SessionServerAnswer, SessionWait, SharedSession, Together,
};
pub use sections::SkippedPart;

const POSITION_INTERVAL: Duration = Duration::from_millis(500);
/// How close to its end a track is when the next one is lined up behind it.
const PRELOAD_BEFORE_END: Duration = Duration::from_secs(10);
/// How far into a track "previous" starts it over rather than stepping back.
const RESTART_AFTER: Duration = Duration::from_secs(3);
/// The service whose streams need a token the app mints.
const YOUTUBE: &str = "youtube";
/// How many tracks in a row may fail to load before the queue stops skipping ahead.
const FAILURES_IN_A_ROW: u32 = 3;
/// How many tracks the engine's word on their sound is kept for. It reports a track fetched ahead
/// before that track is the current one.
const KEPT_SIGNALS: usize = 8;

/// Skips closer together than this are a burst, of which only the last one loads.
const SKIP_DEBOUNCE: Duration = Duration::from_millis(250);
/// How long the next load waits after a track failed.
const FAILURE_COOLDOWN: Duration = Duration::from_secs(1);
/// How long to wait after the provider first turned a track down for now, the longest that wait
/// grows to, and how many refusals in a row end it.
const THROTTLE_WAIT: Duration = Duration::from_secs(2);
const THROTTLE_CAP: Duration = Duration::from_secs(30);
const THROTTLE_LIMIT: u32 = 6;
/// How long a service may take to answer a probe.
const PROBE_PATIENCE: Duration = Duration::from_secs(6);
/// A network that is gone for longer than this leaves the track paused, so no music starts out of
/// nowhere much later.
const LONGEST_OUTAGE: Duration = Duration::from_secs(5 * 60);
/// How long a track may load. The providers wait for an answer without a limit, and on a phone a
/// request can go out on a connection that has long been dropped.
const LOAD_PATIENCE: Duration = Duration::from_secs(25);
/// A track that ends with more than this left did not end, its stream broke.
const CUT_SHORT: Duration = Duration::from_secs(10);
/// Two ends closer together than this are in the same place.
const SAME_PLACE: Duration = Duration::from_secs(1);
/// How many position reports from before a seek are passed over before the seek counts as lost.
const STALE_POSITIONS: u8 = 2;
/// How far short of its target a seek may land and still be shown at the target.
const SEEK_SNAP: Duration = Duration::from_millis(100);
/// How long the position is counted on without a report from the engine.
const LONGEST_COUNT: Duration = Duration::from_millis(1500);
/// After a pause this long the engine's connection is not trusted and the track loads again.
const STALE_PAUSE: Duration = Duration::from_secs(5 * 60);
/// How far the position moves before it is written for the next launch.
const KEPT_STEP: Duration = Duration::from_secs(10);

/// The collection a track was queued from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Origin {
    pub kind: OriginKind,
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum OriginKind {
    Album,
    Playlist,
    Artist,
    Library,
    Search,
    Home,
    /// The songs like a song or a collection.
    Radio,
    /// A station of the provider's own, which goes on without an end.
    Station,
}

impl Provenance for Origin {
    fn source(&self) -> Option<logic::origin::Origin> {
        let id = ItemId::provider(&self.id);
        match self.kind {
            OriginKind::Album => Some(logic::origin::Origin::album(id)),
            OriginKind::Playlist => Some(logic::origin::Origin::playlist(id)),
            OriginKind::Artist => Some(logic::origin::Origin::artist(id)),
            OriginKind::Station => Some(logic::origin::Origin::station(id)),
            OriginKind::Library | OriginKind::Search | OriginKind::Home | OriginKind::Radio => None,
        }
    }

    fn radio_of(seed: &music::Track) -> Self {
        let id = seed
            .id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        Self {
            kind: OriginKind::Radio,
            id,
            name: seed.name.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Enum)]
pub enum Status {
    /// Nothing is loaded.
    #[default]
    Idle,
    Loading,
    Playing,
    Paused,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// What plays now, as the player bar and the lock screen show it.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct Playback {
    pub track: Option<Track>,
    pub origin: Option<Origin>,
    pub status: Status,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub has_next: bool,
    pub has_previous: bool,
    /// Whether similar tracks follow the queue once it runs out.
    pub autoplay: bool,
    /// How the playing track is encoded, such as `FLAC 24/96` or `Opus 160`, once the engine knows.
    pub quality: Option<String>,
    /// Whether that encoding is lossless.
    pub lossless: bool,
    pub sleep: Option<SleepTimer>,
    /// The parts of the track that are passed over.
    pub skipped: Vec<SkippedPart>,
    /// The number of the last tap this takes in. One that names an earlier tap than the listener's
    /// last is from before it.
    pub tap: u64,
    /// The device that plays in place of Sonora, for an account its service denies.
    pub device: Option<PlaybackDevice>,
}

/// Why a song is in the queue, which decides the heading it stands under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum QueuedAs {
    /// Queued by hand.
    Asked,
    /// Part of the collection the queue was started from.
    Context,
    /// A similar track that autoplay added.
    Similar,
}

/// One song of the queue. `uid` names this occurrence, so the same song queued twice
/// makes two rows a list can tell apart.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Queued {
    pub uid: String,
    pub track: Track,
    pub reason: QueuedAs,
}

#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct Queue {
    /// The most recently played songs, oldest first.
    pub past: Vec<Queued>,
    pub current: Option<Track>,
    pub upcoming: Vec<Queued>,
    /// The collection behind the songs that were not queued by hand.
    pub source: Option<Origin>,
}

/// Why a track did not play.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum Problem {
    Unavailable,
    TimedOut,
    Throttled,
    Refused,
    /// The service lets this account play nothing in Sonora. The rest of the account works.
    Denied,
    /// The device that plays in place of Sonora does not answer.
    DeviceLost {
        device: String,
    },
    Gated,
    /// The account's plan streams no full tracks. `upgrade` is the provider's page for one that does.
    Unsubscribed {
        upgrade: String,
    },
    /// The provider refuses the network the phone connects from.
    Blocked,
    /// The network is gone. The song goes on by itself if it returns soon enough.
    Offline,
    /// Several songs in a row did not load, so playback stopped. `timed_out` is about the last.
    Stopped {
        timed_out: bool,
    },
    /// The radio of `name` brought no songs.
    NoRadio {
        name: String,
    },
    Failed {
        message: String,
    },
}

/// Something the listener is told that is no failure to play.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum PlayerNotice {
    /// The sleep timer stopped the music.
    SleepEnded,
    /// `count` songs were taken out of the queue since the last such notice went away, the last of
    /// them `name`. `undo_queue` with `undo` puts all of them back.
    QueueRemoved { undo: u64, count: u32, name: String },
    /// The coming songs were dropped, which `undo_queue` takes back.
    QueueCleared { undo: u64 },
    /// A scrobbling service turned the listener's API key down.
    KeyRefused { service: String },
}

/// When the sleep timer stops the music.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SleepTimer {
    /// At a time in milliseconds since 1970.
    At {
        millis: u64,
    },
    EndOfTrack,
}

/// What the listener asks of the sleep timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sleep {
    After(Duration),
    EndOfTrack,
}

/// The sleep timer under way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asleep {
    At(SystemTime),
    EndOfTrack,
}

/// What was last taken out of the queue, for as long as it can be put back.
struct Taken {
    number: u64,
    songs: logic::queue::Taken<Origin>,
    /// Whether the next song that is removed joins these.
    joins: bool,
}

/// Where the player reports. Every call comes from a background thread.
#[uniffi::export(with_foreign)]
pub trait Listener: Send + Sync {
    fn playback(&self, playback: Playback);
    /// The position moved, with nothing else changed.
    fn progress(&self, position_ms: u64, duration_ms: u64);
    fn queue(&self, queue: Queue);
    fn problem(&self, problem: Problem);
    fn notice(&self, notice: PlayerNotice);
    /// The listener came into a session or left it, or something about it changed.
    fn session(&self, together: Together);
    fn session_notice(&self, notice: SessionNotice);
    /// The session plays from the account `slug`, which the pages have to show for it.
    fn session_follows(&self, slug: String);
}

pub(crate) enum Command {
    /// What the listener tapped, with the number of the tap.
    Tapped(u64, Box<Command>),
    Play {
        slug: String,
        tracks: Vec<music::Track>,
        index: usize,
        origin: Option<Origin>,
    },
    /// Plays a collection, in a random order with `shuffled`. It opens with the song at `opener`,
    /// or with one the player picks.
    PlayAny {
        slug: String,
        tracks: Vec<music::Track>,
        origin: Option<Origin>,
        shuffled: bool,
        opener: Option<usize>,
    },
    /// The songs of a collection that were not read yet when it started to play.
    Complete {
        slug: String,
        origin: Origin,
        rest: Vec<music::Track>,
    },

    /// Queues songs at a place of the queue, or plays them when nothing plays.
    Place {
        slug: String,
        tracks: Vec<music::Track>,
        origin: Option<Origin>,
        placement: QueuePlacement,
    },
    Radio(radio::Tuned),
    /// What the account of this slug answered to a request for more songs.
    Refilled(String, Request<Origin>, anyhow::Result<Fetched>),
    Toggle,
    Pause,
    /// Something other than the listener stops the music, which a session does not hear of.
    Aside,
    Resume,
    Next,
    Previous,
    /// Back to the track before, however far into the current one the listener is.
    StepBack,
    Seek(Duration),
    Shuffle(bool),
    Repeat(Repeat),
    Jump(String),
    Remove(String),
    /// Moves the upcoming song at the first index to the gap before the second.
    Move(usize, usize),
    ClearUpcoming,
    /// Puts back what the notice of this number said was taken out.
    PutBack(u64),
    /// The notice of this number is gone, so nothing joins it any more.
    Settled(u64),
    Sleep(Option<Sleep>),
    /// The songs of this account play on another device from now on, the current one first.
    Moved(String),
    /// A scrobbling service was linked, unlinked or switched.
    Scrobblers,
    /// The app came to the front, a good moment to send what waits.
    Wake,
    /// The phone has a connection again.
    Linked,
    Autoplay(bool),
    /// The settings changed how songs play. With `reload` the current one is fetched again when it
    /// would now stream differently.
    Retune {
        reload: bool,
    },
    /// Which of the songs that were asked about are made by AI, or nothing when nobody answered.
    Sifted(logic::ai::Question, Option<Vec<TrackId>>),
    /// The sections of a song to skip.
    Sections(sections::Song, Vec<music::SkipSegment>),
    Session(listening::Ask),
    /// What work for the session with this number brought.
    News(u64, listening::News),
    /// The account is signed in, so the queue it left behind can come back.
    Adopt(String),
    /// The account signed out, so its queue and engine go.
    Forget(String),
    /// The pages went over to another account, so nothing that plays or waits stays.
    Leave,
    Engine(u64, PlaybackEvent),
    /// The engine of this number ended by itself and reports nothing any more.
    Gone(u64),
    /// The token a failed track was waiting on is settled, so the track gets its second try.
    Retry(TrackId),
    /// The wait before the load of this number is over.
    Due(u64),
    /// The load of this number has taken `LOAD_PATIENCE`.
    Overdue(u64),
    /// Nothing may have played for a while, which every command checks.
    Quiet,
    /// What the current track's service said after the load of this number failed.
    Probed {
        ticket: u64,
        answer: Answer,
        timed_out: bool,
    },
}

impl Command {
    /// Whether the listener wants to hear something with it.
    fn plays(&self) -> bool {
        if let Self::Tapped(_, tapped) = self {
            return tapped.plays();
        }
        matches!(
            self,
            Self::Play { .. }
                | Self::PlayAny { .. }
                | Self::Radio(_)
                | Self::Toggle
                | Self::Resume
                | Self::Next
                | Self::Previous
                | Self::StepBack
                | Self::Jump(_)
        )
    }

    /// Whether it lets the song on show go on, rather than ask for another one.
    fn resumes(&self) -> bool {
        match self {
            Self::Tapped(_, tapped) => tapped.resumes(),
            _ => matches!(self, Self::Toggle | Self::Resume),
        }
    }

    /// Whether a collection that is still being read for playback is not wanted any more after it.
    /// A sign-out and a switch count too, so what was still loading of that account does not start.
    fn overtakes(&self) -> bool {
        match self {
            Self::Tapped(_, tapped) => tapped.overtakes(),
            _ => matches!(
                self,
                Self::Play { .. }
                    | Self::PlayAny { .. }
                    | Self::Radio(_)
                    | Self::Forget(_)
                    | Self::Leave
            ),
        }
    }
}

/// What asking a track's service whether it is there came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// It is there, so the track failed by itself.
    There,
    /// It cannot be reached.
    Lost,
    /// The account's session had ended and has been replaced.
    Renewed,
    /// Nobody is signed in there any more.
    SignedOut,
}

/// What the app reads without waiting for the player task.
#[derive(Default)]
struct Shown {
    playback: Playback,
    queue: Queue,
    spectrum: Option<(u64, Option<music::Spectrum>)>,
    /// When `playback` was told.
    since: Option<Instant>,
    /// Where the music of the current song starts, past an opening that is skipped.
    opening: Duration,
    /// What was said ahead of the player.
    foreseen: Option<foresight::Foreseen>,
}

/// The way in to the player task.
#[derive(Clone)]
pub(crate) struct Handle {
    commands: UnboundedSender<Command>,
    shown: Arc<Mutex<Shown>>,
    /// Counts what was started, so a collection that was still loading knows it was overtaken.
    starts: Arc<AtomicU64>,
    /// Counts the listener's taps.
    taps: Arc<AtomicU64>,
    accounts: Arc<Accounts>,
    stock: Arc<dyn Stock>,
}

impl Handle {
    pub fn send(&self, command: Command) {
        if command.overtakes() {
            self.claim();
        }
        self.commands.send(command).ok();
    }

    /// Announces that something is about to play and answers its number.
    pub fn claim(&self) -> u64 {
        self.starts.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Whether nothing else was started since `claim` answered `start`.
    pub fn holds(&self, start: u64) -> bool {
        self.starts.load(Ordering::Relaxed) == start
    }

    pub fn playback(&self) -> Playback {
        self.shown().playback.clone()
    }

    pub fn queue(&self) -> Queue {
        self.shown().queue.clone()
    }

    /// The current engine's analyzer, together with the generation that owns its samples.
    pub(crate) fn spectrum(&self) -> Option<(u64, music::Spectrum)> {
        let shown = self.shown();
        let (generation, spectrum) = shown.spectrum.as_ref()?;
        Some((*generation, spectrum.as_ref()?.clone()))
    }

    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the player has to know about the songs kept on the phone.
pub(crate) trait Stock: Send + Sync {
    /// Where the engine keeps what it plays and finds what was downloaded.
    fn vault(&self) -> Option<Arc<Vault>>;
    /// Whether a song of the account `slug` plays without a network.
    fn has(&self, slug: &str, id: &str) -> bool;
    /// Whether the phone has a network.
    fn online(&self) -> bool;
}

/// Starts the player task on `runtime` and answers the way in to it. `Handle::playback` tells the
/// settings of the last launch from the first moment.
pub(crate) fn start(
    runtime: &tokio::runtime::Handle,
    accounts: Arc<Accounts>,
    stock: Arc<dyn Stock>,
    history: Arc<History>,
    keeper: Keeper,
    reports: Reports,
    listener: Arc<dyn Listener>,
) -> Handle {
    let (commands, incoming) = unbounded_channel();
    let shown = Arc::new(Mutex::new(Shown::default()));
    let deck = Deck::new(
        accounts.clone(),
        stock.clone(),
        history,
        keeper,
        reports,
        Outward {
            listener,
            shown: shown.clone(),
            commands: commands.clone(),
        },
    );
    shown
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .playback = Playback {
        shuffle: deck.order.shuffle(),
        repeat: deck.repeat(),
        autoplay: deck.order.autoplay(),
        ..Playback::default()
    };
    runtime.spawn(deck.run(incoming));
    Handle {
        commands,
        shown,
        starts: Arc::default(),
        taps: Arc::default(),
        accounts,
        stock,
    }
}

struct Engine {
    slug: String,
    /// What started it. A new sign-in to the same account brings another one, and the engine of
    /// the old session is replaced at the next load.
    factory: Arc<dyn PlaybackFactory>,
    player: Retiring<Box<dyn music::Player>>,
    generation: u64,
    /// What it was last told to play with.
    tuning: Tuning,
}

/// How a load joins what played before it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    /// The listener chose it, so whatever the engine had queued is dropped.
    Chosen,
    /// The listener skipped to it. A burst of skips loads only the last one.
    Skip,
    /// The track before it ran out, so a gapless engine joins the two.
    Segue,
    /// The same track again after it was turned down or its output was lost.
    Retry,
    /// The listener plays on after a pause that left the engine without the track.
    Resume,
}

/// Asks `slug` for its account, and for a new session where the old one ended.
async fn ask(accounts: &Accounts, slug: &str) -> Answer {
    if let Ok(signed) = accounts.signed(slug).as_ref()
        && signed.api.alive()
    {
        let there = match tokio::time::timeout(PROBE_PATIENCE, signed.api.profile()).await {
            Ok(Err(error)) => !music::trouble::offline(&format!("{error:#}")),
            answer => answer.is_ok(),
        };
        // The answer may be what ends the session.
        if signed.api.alive() {
            return if there { Answer::There } else { Answer::Lost };
        }
    }
    match accounts.renew(slug).await {
        Renewal::Back => Answer::Renewed,
        Renewal::Unreachable => Answer::Lost,
        Renewal::Refused => Answer::SignedOut,
        Renewal::Later => Answer::There,
    }
}

/// Says which songs of the queue play right now. Those of an account that is out of reach only do
/// when they were downloaded.
struct Reach<'a> {
    accounts: &'a Accounts,
    stock: &'a dyn Stock,
    guests: &'a HashMap<String, String>,
    slug: Option<&'a str>,
}

impl<'a> Reach<'a> {
    /// The account the queue entry `uid` belongs to.
    fn owner(&self, uid: &str) -> &'a str {
        self.guests
            .get(uid)
            .map(String::as_str)
            .or(self.slug)
            .unwrap_or_default()
    }

    fn plays(&self, uid: &str, track: &music::Track) -> bool {
        let id = track.id.as_ref().map(TrackId::to_string);
        foresight::plays(
            self.accounts,
            self.stock,
            self.owner(uid),
            id.as_deref(),
            track.playable,
        )
    }
}

struct Deck {
    accounts: Arc<Accounts>,
    stock: Arc<dyn Stock>,
    history: Arc<History>,
    keeper: Keeper,
    /// The queue of the last launch, until its account is signed in again.
    revivable: Option<Left>,
    /// What the keeper last wrote, so only a change is written again.
    written: Option<Written>,
    /// The account and song the history already holds as playing, so neither a pause nor a repeat
    /// counts as another play.
    noted: Option<(String, TrackId)>,
    listener: Arc<dyn Listener>,
    shown: Arc<Mutex<Shown>>,
    commands: UnboundedSender<Command>,
    order: Order<Origin>,
    /// The account of the collection the queue was started from.
    slug: Option<String>,
    /// The accounts of the queue entries that came from any other, by entry.
    guests: HashMap<String, String>,
    engine: Option<Engine>,
    /// The number of the last tap that was carried out.
    tap: u64,
    /// Counts engines, so an event of one that was replaced is told apart and dropped.
    generation: u64,
    status: Status,
    /// Whether the listener wants sound, which a pause during a load turns off before the
    /// engine has anything to pause.
    wants_play: bool,
    /// Whether the engine holds nothing of the current track, so play has to load it again from
    /// `position`.
    unloaded: bool,
    /// Where the track was at `since`, or where it stands when nothing runs.
    position: Duration,
    since: Option<Instant>,
    duration: Duration,
    /// When the listener paused, by the wall clock, which goes on while the phone sleeps.
    paused_at: Option<SystemTime>,
    /// Since when nothing is meant to play while an engine is still there.
    quiet_since: Option<SystemTime>,
    /// The seek the engine has not answered yet. The clock is parked at its target meanwhile.
    seeking: Option<Duration>,
    /// A seek asked for while another one was on its way.
    next_seek: Option<Duration>,
    /// Position reports that came in during a seek, which are about the place it left.
    stale_positions: u8,
    /// Counts loads, so one that was put off knows whether another one replaced it.
    ticket: u64,
    /// No load goes out before this, after a track failed or the provider asked to slow down.
    blocked_until: Option<Instant>,
    skipped_at: Option<Instant>,
    /// The track lined up behind the current one for a gapless join.
    lined: Option<TrackId>,
    failures: u32,
    throttles: u32,
    /// The track that was loaded again because it never came.
    hung: Option<TrackId>,
    /// Since when the network is gone, and how often it was looked for.
    lost: Option<(Instant, usize)>,
    /// The track whose stream broke last, and where it stopped.
    cut: Option<(TrackId, Duration)>,
    /// The track that already had its second try after a token was minted.
    retried: Option<TrackId>,
    /// The track the account's session was last replaced for. One that fails again right after has
    /// another reason to.
    renewed: Option<TrackId>,
    /// The account that was last denied every song. Skips through its queue load nothing, so the
    /// listener is told only when they ask for a song.
    denied: Option<String>,
    /// What the provider of the playing track hears once playback leaves it.
    streams: Streams,
    /// What the provider and the scrobbling services hear while it plays.
    reports: Reports,
    /// Whether a seek landed that the provider has not heard of.
    jumped: bool,
    sleep: Option<Asleep>,
    taken: Option<Taken>,
    /// Counts the notices about songs taken out of the queue.
    removals: u64,
    sifter: ai::Sifter,
    sections: sections::Sections,
    told_revision: u64,
    signals: VecDeque<(TrackId, TrackSignal)>,
    acts: listening::Acts,
    /// The song that failed to load last.
    failed: Option<TrackId>,
    /// Whether what is being done is the session's doing, which is not counted.
    for_session: bool,
    listening: listening::Listening,
}

/// What the last write of the queue and the settings held.
#[derive(Clone, Copy, PartialEq)]
struct Written {
    revision: u64,
    shuffle: bool,
    repeat: Repeat,
    autoplay: bool,
    paused: bool,
    position: Duration,
}

impl Written {
    /// Whether `now` differs enough to write again. The position alone counts every `KEPT_STEP`.
    fn outdated_by(&self, now: &Self) -> bool {
        self.position.abs_diff(now.position) >= KEPT_STEP
            || Self {
                position: now.position,
                ..*self
            } != *now
    }
}

/// Where the deck tells what it did: the app, what the app reads without asking, and its own task.
struct Outward {
    listener: Arc<dyn Listener>,
    shown: Arc<Mutex<Shown>>,
    commands: UnboundedSender<Command>,
}

impl Deck {
    fn new(
        accounts: Arc<Accounts>,
        stock: Arc<dyn Stock>,
        history: Arc<History>,
        keeper: Keeper,
        reports: Reports,
        reach: Outward,
    ) -> Self {
        let Outward {
            listener,
            shown,
            commands,
        } = reach;
        let kept = keeper.read();
        let mut order = Order::new(kept.shuffle);
        order.set_repeat(connected(kept.repeat));
        order.set_autoplay(kept.autoplay);
        Self {
            accounts,
            stock,
            history,
            keeper,
            revivable: kept.queue,
            guests: HashMap::new(),
            lost: None,
            hung: None,
            written: None,
            noted: None,
            listener,
            shown,
            commands,
            order,
            slug: None,
            engine: None,
            tap: 0,
            generation: 0,
            status: Status::Idle,
            wants_play: false,
            unloaded: true,
            position: Duration::ZERO,
            since: None,
            duration: Duration::ZERO,
            paused_at: None,
            quiet_since: None,
            seeking: None,
            next_seek: None,
            stale_positions: 0,
            ticket: 0,
            blocked_until: None,
            skipped_at: None,
            lined: None,
            failures: 0,
            throttles: 0,
            cut: None,
            retried: None,
            renewed: None,
            denied: None,
            streams: Streams::new(),
            reports,
            jumped: false,
            sleep: None,
            taken: None,
            removals: 0,
            sifter: Default::default(),
            sections: Default::default(),
            told_revision: 0,
            signals: VecDeque::new(),
            acts: Default::default(),
            failed: None,
            for_session: false,
            listening: Default::default(),
        }
    }

    async fn run(mut self, mut incoming: UnboundedReceiver<Command>) {
        self.reports.changed();
        while let Some(command) = incoming.recv().await {
            self = self.survive(command);
        }
    }

    /// Carries out one command. When that panics the player starts over with the queue where it was,
    /// paused, and says that the song could not be played. It does not try the song again by itself,
    /// since that may panic every time.
    fn survive(mut self, command: Command) -> Self {
        let wanted = self.wants_play || command.plays();
        if attempt(|| self.take(command)).is_some() {
            return self;
        }
        log::error!("player: starting over");
        let mut fresh = self.anew();
        // The song first, which the message names.
        attempt(|| fresh.tell());
        if wanted {
            fresh.listener.problem(Problem::Unavailable);
        }
        attempt(|| fresh.keep());
        fresh
    }

    /// A deck that takes over from this one, which broke off in the middle of something. The queue
    /// goes through the form it is kept in, so nothing half changed comes along.
    fn anew(mut self) -> Self {
        let left = match attempt(|| self.left()) {
            Some(left) => left.or(self.revivable),
            None => self.keeper.read().queue,
        };
        if let Some(engine) = self.engine.take() {
            attempt(move || engine.player.stop());
        }
        let reports = self.reports.anew();
        let mut fresh = Self::new(
            self.accounts,
            self.stock,
            self.history,
            self.keeper,
            reports,
            Outward {
                listener: self.listener,
                shown: self.shown,
                commands: self.commands,
            },
        );
        fresh.order = Order::new(self.order.shuffle());
        fresh.order.set_repeat(self.order.repeat());
        fresh.order.set_autoplay(self.order.autoplay());
        (fresh.sleep, fresh.noted, fresh.signals) = (self.sleep, self.noted, self.signals);
        fresh.denied = self.denied;
        // What is still on its way to the old deck carries these numbers and finds nobody.
        (fresh.generation, fresh.removals, fresh.tap) = (self.generation, self.removals, self.tap);
        fresh.ticket = self.ticket + 1;
        fresh.told_revision = u64::MAX;
        // The session plays on without this phone until the listener presses play.
        fresh.listening = self.listening;
        fresh.listening.step_aside();
        let slug = left.as_ref().map(|left| left.resume.provider.clone());
        fresh.revivable = left;
        // A queue that waited for its account goes on waiting.
        if let Some(slug) = slug.filter(|slug| self.slug.as_ref() == Some(slug)) {
            attempt(|| fresh.adopt(&slug));
            if let Some(station) = self.order.station().cloned() {
                fresh.order.follow(station);
            }
        }
        fresh
    }

    /// Carries out one command and everything that follows from it.
    fn take(&mut self, command: Command) {
        // First, so a play pressed long after a timer ran out is not stopped by it.
        self.fall_asleep();
        let resumes = command.resumes();
        let back = self.listening.is_aside() && command.plays();
        self.handle(command);
        if back {
            self.come_back(resumes);
        }
        self.sift();
        self.refill();
        self.carry_on();
        self.keep_together();
        self.streams
            .listening(self.status == Status::Playing, self.now());
        let playing = match self.status {
            Status::Playing => Some(true),
            Status::Paused => Some(false),
            Status::Loading | Status::Idle => None,
        };
        let jumped = playing.is_some() && std::mem::take(&mut self.jumped);
        self.reports
            .follow(playing, jumped, self.now(), self.streams.listened());
        self.pass_sections();
        self.wind_down();
        self.line_up();
        self.tell();
        self.keep();
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Tapped(tap, command) => {
                self.tap = tap;
                self.handle(*command);
            }
            Command::Play {
                slug,
                tracks,
                index,
                origin,
            } => self.play(slug, tracks, index, origin),
            Command::PlayAny {
                slug,
                tracks,
                origin,
                shuffled,
                opener,
            } => {
                if shuffled {
                    self.order.set_shuffle(true);
                }
                let index = opener.unwrap_or_else(|| self.opener(&slug, &tracks));
                self.play(slug, tracks, index, origin);
            }
            Command::Complete { slug, origin, rest } => self.complete(slug, origin, rest),
            Command::Place {
                slug,
                tracks,
                origin,
                placement,
            } => self.place(slug, tracks, origin, placement),
            Command::Radio(tuned) => self.tune_in(tuned),
            Command::Refilled(slug, request, answer) => self.refilled(slug, request, answer),
            Command::Toggle => match self.wants_play {
                true => self.pause(),
                false => self.resume(),
            },
            Command::Pause => self.pause(),
            Command::Aside => {
                self.listening.step_aside();
                self.pause();
            }
            Command::Resume => self.resume(),
            Command::Next => self.skip(),
            Command::Previous => self.back(),
            Command::StepBack => self.step_back(),
            Command::Seek(position) => self.seek(position),
            Command::Shuffle(on) => {
                self.order.set_shuffle(on);
                self.relined();
            }
            Command::Repeat(repeat) => {
                self.order.set_repeat(connected(repeat));
                self.tell();
                if let Some(engine) = &self.engine {
                    engine.player.repeat(connected(repeat));
                }
                self.relined();
            }
            Command::Jump(uid) => {
                if let Some(at) = self.order.position(&uid)
                    && let Some(track) = self.order.select(at)
                {
                    self.load(&track, Start::Chosen);
                }
            }
            Command::Remove(uid) => {
                if let Some(at) = self.order.position(&uid)
                    && let Some(song) = self.order.remove(at)
                {
                    self.relined();
                    self.removed(song);
                }
            }
            Command::Move(from, gap) => {
                self.order.move_upcoming_to_gap(from, gap);
                self.relined();
            }
            Command::ClearUpcoming => {
                let songs = self.order.clear_upcoming();
                self.relined();
                if !songs.is_empty() {
                    self.removals += 1;
                    self.taken = Some(Taken {
                        number: self.removals,
                        songs,
                        joins: false,
                    });
                    self.listener.notice(PlayerNotice::QueueCleared {
                        undo: self.removals,
                    });
                }
            }
            Command::PutBack(number) => {
                if let Some(taken) = self.taken.take_if(|taken| taken.number == number) {
                    self.order.put_back(taken.songs);
                    self.relined();
                }
            }
            Command::Settled(number) => {
                self.taken.take_if(|taken| taken.number == number);
            }
            Command::Sleep(sleep) => self.set_sleep(sleep),
            Command::Moved(slug) => self.moved(&slug),
            Command::Scrobblers => self.reports.changed(),
            Command::Wake => {
                self.reports.wake();
                self.look_again();
                self.wake_session();
            }
            Command::Linked => {
                self.look_again();
                self.wake_session();
            }
            Command::Autoplay(on) => {
                self.order.set_autoplay(on);
                self.check_line();
            }
            Command::Retune { reload } => self.retune(reload),
            Command::Sifted(question, made) => self.sifted(question, made),
            Command::Sections(song, marked) => self.take_sections(song, marked),
            Command::Session(ask) => self.ask_session(ask),
            Command::News(number, news) => self.hear(number, news),
            Command::Adopt(slug) => {
                self.sift_again();
                self.adopt(&slug)
            }
            Command::Forget(slug) => self.forget(&slug),
            Command::Leave => {
                self.revivable = None;
                self.written = None;
                self.clear();
            }
            Command::Engine(generation, event) => {
                if self
                    .engine
                    .as_ref()
                    .is_some_and(|engine| engine.generation == generation)
                {
                    self.heard(event);
                }
            }
            Command::Gone(generation) => {
                if self
                    .engine
                    .as_ref()
                    .is_some_and(|engine| engine.generation == generation)
                {
                    self.replace_engine();
                }
            }
            Command::Due(ticket) => {
                if ticket == self.ticket && self.unloaded && self.wants_play {
                    self.open(false);
                }
            }
            Command::Quiet => {}
            Command::Overdue(ticket) => {
                if ticket == self.ticket
                    && !self.unloaded
                    && self.wants_play
                    && self.status == Status::Loading
                {
                    self.overdue();
                }
            }
            Command::Probed {
                ticket,
                answer,
                timed_out,
            } => {
                if ticket == self.ticket && self.unloaded && self.wants_play {
                    self.probed(answer, timed_out);
                }
            }
            Command::Retry(id) => {
                if self.wants_play && self.unloaded && self.current_id().as_ref() == Some(&id) {
                    self.open(false);
                }
            }
        }
    }

    /// Tells the listener that a song left the queue. Several in a row share one notice.
    fn removed(&mut self, song: logic::queue::Taken<Origin>) {
        let name = song.name().unwrap_or_default().to_owned();
        let songs = match self.taken.take().filter(|taken| taken.joins) {
            Some(Taken { mut songs, .. }) => {
                songs.join(song);
                songs
            }
            None => song,
        };
        self.removals += 1;
        let (undo, count) = (self.removals, songs.len() as u32);
        self.taken = Some(Taken {
            number: undo,
            songs,
            joins: true,
        });
        self.listener
            .notice(PlayerNotice::QueueRemoved { undo, count, name });
    }

    /// Sets the sleep timer or takes it back. The end of a track is no gapless join with the next
    /// one while the music stops there.
    fn set_sleep(&mut self, sleep: Option<Sleep>) {
        self.sleep = sleep.map(|sleep| match sleep {
            Sleep::EndOfTrack => Asleep::EndOfTrack,
            Sleep::After(after) => Asleep::At(SystemTime::now() + after),
        });
        match sleep {
            Some(Sleep::EndOfTrack) => self.relined(),
            Some(Sleep::After(after)) => {
                let commands = self.commands.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(after + Duration::from_millis(50)).await;
                    commands.send(Command::Quiet).ok();
                });
            }
            None => {}
        }
    }

    /// Pauses once the time of the sleep timer is over.
    fn fall_asleep(&mut self) {
        let over = |sleep: &mut Asleep| matches!(sleep, Asleep::At(at) if *at <= SystemTime::now());
        if self.sleep.take_if(over).is_some() && self.wants_play {
            self.listener.notice(PlayerNotice::SleepEnded);
            self.pause();
        }
    }

    /// Stops at the end of the track that a sleep timer waited for, with the next one ready.
    fn doze(&mut self) {
        self.sleep = None;
        self.listener.notice(PlayerNotice::SleepEnded);
        match self.next_held() {
            Some(track) => self.hold(&track),
            None => self.finish(),
        }
    }

    /// Lets the engine go once nothing has played for `STALE_PAUSE`. An engine keeps the phone's
    /// audio output open even when it is silent, and the system never suspends an app that does.
    fn wind_down(&mut self) {
        if self.wants_play || self.engine.is_none() {
            self.quiet_since = None;
            return;
        }
        match self.quiet_since {
            Some(since) if since.elapsed().unwrap_or(STALE_PAUSE) >= STALE_PAUSE => {
                log::info!("player: closing the audio output after a long silence");
                self.position = self.now();
                self.quiet_since = None;
                self.shut();
            }
            Some(_) => {}
            None => {
                self.quiet_since = Some(SystemTime::now());
                let commands = self.commands.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(STALE_PAUSE + Duration::from_secs(1)).await;
                    commands.send(Command::Quiet).ok();
                });
            }
        }
    }

    /// Runs an edit that adds tracks of `slug` to what is coming, and notes whose they are.
    fn add<T>(&mut self, slug: String, edit: impl FnOnce(&mut Order<Origin>) -> T) -> T {
        if *self.slug.get_or_insert_with(|| slug.clone()) == slug {
            return edit(&mut self.order);
        }
        let known: HashSet<String> = self.order.upcoming_uids().map(str::to_owned).collect();
        let answer = edit(&mut self.order);
        let added = self
            .order
            .upcoming_uids()
            .filter(|uid| !known.contains(*uid));
        self.guests
            .extend(added.map(|uid| (uid.to_owned(), slug.clone())));
        answer
    }

    /// Takes every queued track of an account that signed out from the queue.
    fn drop_guests(&mut self, slug: &str) {
        let gone: Vec<String> = self
            .guests
            .iter()
            .filter(|(_, owner)| *owner == slug)
            .map(|(uid, _)| uid.clone())
            .collect();
        for uid in gone {
            if let Some(at) = self.order.position(&uid) {
                self.order.remove(at);
            }
            self.guests.remove(&uid);
        }
        self.relined();
    }

    /// The account a queue entry belongs to.
    fn owner(&self, uid: &str) -> &str {
        self.reach().owner(uid)
    }

    /// The account of the current track, or of the queue while nothing plays.
    fn playing_slug(&self) -> Option<String> {
        self.slug.as_ref()?;
        Some(
            self.owner(self.order.current_uid().unwrap_or_default())
                .to_owned(),
        )
    }

    /// Takes the queue of the last launch back once the account it belongs to is there, paused
    /// where it stopped. A queue started since then stays.
    fn adopt(&mut self, slug: &str) {
        if !self.order.is_empty() || self.order.has_previous() {
            return;
        }
        let Some(Left { resume, guests }) =
            self.revivable.take_if(|left| left.resume.provider == slug)
        else {
            return;
        };
        let at = Duration::from_millis((resume.position.clamp(0., 1e6) * 1000.).round() as u64);
        self.slug = Some(slug.to_owned());
        if let Some(track) = self.order.revive(resume) {
            self.duration = track.duration;
            self.stand(at);
            self.status = Status::Paused;
        }
        let uids: Vec<&str> = self
            .order
            .past_uids()
            .chain(self.order.current_uid())
            .chain(self.order.upcoming_uids())
            .collect();
        self.guests = guests
            .into_iter()
            .filter_map(|(at, slug)| Some((uids.get(at)?.to_string(), slug)))
            .collect();
    }

    /// The queue as the next launch takes it up, without the similar tracks.
    fn left(&self) -> Option<Left> {
        let resume = self.order.record(self.slug.as_deref()?)?;
        let past = self
            .order
            .past_uids()
            .skip(self.order.past().len() - resume.past.len());
        let coming = self
            .order
            .upcoming_uids()
            .enumerate()
            .filter(|(index, _)| {
                self.order.kind(QueuePosition::Upcoming(*index)) != Some(QueueKind::Suggested)
            })
            .map(|(_, uid)| uid);
        let guests = past
            .chain(self.order.current_uid())
            .chain(coming.take(resume.upcoming.len()))
            .enumerate()
            .filter_map(|(at, uid)| Some((at, self.guests.get(uid)?.clone())))
            .collect();
        Some(Left {
            resume: Resume {
                position: self.now().as_secs_f32(),
                ..resume
            },
            guests,
        })
    }

    /// Drops the queue and the engine of an account that signed out, or only its songs when the
    /// queue is another account's and plays one of those.
    fn forget(&mut self, slug: &str) {
        let left = self.revivable.clone().and_then(|left| left.without(slug));
        if left != self.revivable {
            self.revivable = left;
            self.written = None;
        }
        self.taken = None;
        self.unsift(slug);
        self.noted.take_if(|(owner, _)| owner == slug);
        self.denied.take_if(|denied| denied == slug);
        if ![self.slug.as_deref(), self.playing_slug().as_deref()].contains(&Some(slug)) {
            return self.drop_guests(slug);
        }
        self.streams.forget(slug);
        self.reports.forget(slug);
        self.clear();
    }

    /// Stops the music and drops the engine and the whole queue, the songs that played included.
    fn clear(&mut self) {
        self.stream_ends(Cause::Listener);
        self.shut();
        self.sleep = None;
        self.taken = None;
        self.order.clear();
        self.slug = None;
        self.guests.clear();
        self.rest();
        self.listening.restart();
    }

    /// Leaves the deck with nothing playing.
    fn rest(&mut self) {
        self.silence();
        self.ticket += 1;
        self.status = Status::Idle;
        self.wants_play = false;
        self.duration = Duration::ZERO;
        self.stand(Duration::ZERO);
        self.unloaded = true;
    }

    /// Puts the clock at `at`, standing still, and forgets every seek on its way.
    fn stand(&mut self, at: Duration) {
        self.position = at;
        self.since = None;
        self.seeking = None;
        self.next_seek = None;
    }

    /// Puts the clock at `at`, running while the track plays.
    fn mark(&mut self, at: Duration) {
        self.position = at;
        self.since = (self.status == Status::Playing).then(Instant::now);
    }

    /// Where the track is now, counted on from the engine's last report. It counts on for
    /// `LONGEST_COUNT` at most, since an engine that went silent has no sound to follow.
    fn now(&self) -> Duration {
        let Some(since) = self.since else {
            return self.position;
        };
        let at = self.position + since.elapsed().min(LONGEST_COUNT);
        match self.duration.is_zero() {
            true => at,
            false => at.min(self.duration.max(self.position)),
        }
    }

    /// Queues tracks by hand, whichever account the rest of the queue plays from, or plays them
    /// when nothing does. Songs of a collection keep it as where they came from.
    fn place(
        &mut self,
        slug: String,
        tracks: Vec<music::Track>,
        origin: Option<Origin>,
        placement: QueuePlacement,
    ) {
        // The songs of a collection may arrive after their account signed out.
        if !self.accounts.has(&slug) {
            return;
        }
        if self.order.current().is_none() {
            let first = foresight::opener(&self.accounts, &*self.stock, &slug, &tracks, false);
            return self.play(slug, tracks, first, origin);
        }
        self.add(slug, |order| order.insert(tracks, origin, placement));
        self.relined();
    }

    /// Which of `tracks` a collection opens with: the first one that plays, or any of those when
    /// shuffle is on.
    fn opener(&self, slug: &str, tracks: &[music::Track]) -> usize {
        foresight::opener(
            &self.accounts,
            &*self.stock,
            slug,
            tracks,
            self.order.shuffle(),
        )
    }

    /// Replaces the queue and plays the track at `index`. A track the provider does not stream
    /// leaves the queue and whatever plays as they were.
    fn play(
        &mut self,
        slug: String,
        tracks: Vec<music::Track>,
        index: usize,
        origin: Option<Origin>,
    ) {
        let Some(selected) = tracks.get(index) else {
            return;
        };
        if !selected.playable {
            return self.listener.problem(Problem::Unavailable);
        }
        if let Some(track) = self.queue_up(slug, tracks, index, origin) {
            self.load(&track, Start::Chosen);
        }
    }

    /// Replaces the queue and answers the song at `index`, which is the current one now.
    fn queue_up(
        &mut self,
        slug: String,
        tracks: Vec<music::Track>,
        index: usize,
        origin: Option<Origin>,
    ) -> Option<music::Track> {
        self.slug = Some(slug);
        self.revivable = None;
        self.taken = None;
        self.guests.clear();
        self.order.start(tracks, index, origin)
    }

    /// Puts the songs a collection was missing when it started behind the ones it had, or in among
    /// them when they play shuffled. A queue that holds something else by now stays as it is.
    fn complete(&mut self, slug: String, origin: Origin, rest: Vec<music::Track>) {
        if self.slug.as_ref() != Some(&slug) {
            return;
        }
        self.order.complete(rest, origin);
        self.relined();
    }

    /// The engine of the current track's account, started on first use and replaced when the queue
    /// moved to another account or the account has a new session.
    fn engine(&mut self) -> Option<&Engine> {
        let slug = self.playing_slug()?;
        let factory = match self.accounts.sounding(&slug) {
            Ok(factory) => factory,
            Err(error) => {
                log::warn!("player: no engine for {slug}: {error:#}");
                self.listener.problem(Problem::Gated);
                return None;
            }
        };
        if self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.slug == slug && Arc::ptr_eq(&engine.factory, &factory))
        {
            return self.engine.as_ref();
        }
        self.shut();
        let tuning = self.accounts.settings.tuning(&slug);
        let (player, mut events) = factory.start(PlaybackConfig {
            tuning,
            position_interval: POSITION_INTERVAL,
            gain: 1.,
            equalizer: self.accounts.settings.equalizer(),
            meter: music::Meter::default(),
            analyzer: music::Analyzer::default(),
            vault: self.stock.vault(),
        });
        self.generation += 1;
        let generation = self.generation;
        let commands = self.commands.clone();
        tokio::spawn(async move {
            while let Ok(Some(event)) = caught(async { Ok(events.next().await) }).await {
                if commands.send(Command::Engine(generation, event)).is_err() {
                    return;
                }
            }
            commands.send(Command::Gone(generation)).ok();
        });
        self.engine = Some(Engine {
            slug,
            factory,
            player: Retiring::new(player),
            generation,
            tuning,
        });
        self.engine.as_ref()
    }

    /// Hands changed settings to the running engine. What it had lined up was fetched the old way
    /// and is gone, and a paused song is fetched again when it goes on.
    fn retune(&mut self, reload: bool) {
        let Some(engine) = &mut self.engine else {
            return;
        };
        let tuning = self.accounts.settings.tuning(&engine.slug);
        if tuning == engine.tuning {
            return;
        }
        let refetch = tuning.ask != engine.tuning.ask;
        engine.tuning = tuning;
        let taken = engine.player.retune(tuning);
        // Another device fetches and decodes by itself.
        if self.accounts.remote(&engine.slug).is_some() {
            return;
        }
        if refetch {
            self.lined = None;
        }
        if self.unloaded || taken && !(refetch && reload) {
            return;
        }
        let at = self.now();
        if !taken {
            self.shut();
        }
        match self.order.current().cloned() {
            Some(track) if self.wants_play => self.load_at(&track, at, Start::Retry),
            _ => {
                self.stand(at);
                self.unloaded = true;
            }
        }
    }

    fn repeat(&self) -> Repeat {
        match self.order.repeat() {
            music::connect::Repeat::Off => Repeat::Off,
            music::connect::Repeat::All => Repeat::All,
            music::connect::Repeat::One => Repeat::One,
        }
    }

    /// Stops and drops the engine.
    fn shut(&mut self) {
        if let Some(engine) = self.engine.take() {
            engine.player.stop();
        }
        self.lined = None;
        self.unloaded = true;
    }

    fn load(&mut self, track: &music::Track, start: Start) {
        self.load_at(track, Duration::ZERO, start);
    }

    /// Plays `track`, the queue's current one, from `at`. The load waits while a burst of skips
    /// goes on or a failure just before it cools down.
    fn load_at(&mut self, track: &music::Track, at: Duration, start: Start) {
        if start == Start::Skip && self.is_denied() {
            self.shut();
            return self.hold(track);
        }
        if !self.for_session && matches!(start, Start::Chosen | Start::Skip) {
            self.acts.starts += 1;
        }
        // The engine carries straight on into a track it has lined up, so the sound never stops
        // and neither does the clock.
        let joins = start == Start::Segue
            && self.lined.is_some()
            && self.lined == track.id
            && self.status == Status::Playing;
        match start {
            Start::Chosen | Start::Skip => self.stream_ends(Cause::Skipped),
            Start::Segue => self.stream_ends(Cause::Finished),
            Start::Retry | Start::Resume => {}
        }
        self.ticket += 1;
        self.lined = None;
        self.lost = None;
        if matches!(start, Start::Chosen | Start::Skip | Start::Resume) {
            self.failures = 0;
            self.throttles = 0;
        }
        if self
            .cut
            .as_ref()
            .is_some_and(|(id, _)| Some(id) != track.id.as_ref())
        {
            self.cut = None;
        }
        self.stand(at);
        self.duration = track.duration;
        self.wants_play = true;
        self.unloaded = true;
        self.paused_at = None;
        self.status = match joins {
            true => Status::Playing,
            false => Status::Loading,
        };
        self.mark(at);
        if !track.playable {
            return self.give_up(Problem::Unavailable);
        }

        let now = Instant::now();
        let mut wait = self
            .blocked_until
            .map_or(Duration::ZERO, |until| until.saturating_duration_since(now));
        if start == Start::Skip
            && self
                .skipped_at
                .replace(now)
                .is_some_and(|last| now - last < SKIP_DEBOUNCE)
        {
            wait = wait.max(SKIP_DEBOUNCE);
        }
        if wait.is_zero() {
            // An engine may take a while to start or to take the audio output.
            self.tell();
            return self.open(start == Start::Segue);
        }
        let (ticket, commands) = (self.ticket, self.commands.clone());
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            commands.send(Command::Due(ticket)).ok();
        });
    }

    /// Hands the current track to the engine, to play from `position`.
    fn open(&mut self, seamless: bool) {
        let Some(id) = self.current_id() else { return };
        let at = self.position;
        // The service of this track is away or ended the session, so that comes first. A download
        // needs neither.
        let needs =
            |slug: &str| self.accounts.troubled(slug) && !self.stock.has(slug, &id.to_string());
        if self.playing_slug().is_some_and(|slug| needs(&slug)) {
            return self.doubt(false);
        }
        if self.engine().is_none() {
            return self.stall();
        }
        self.line_up();
        let Some(engine) = &self.engine else { return };
        match engine.player.load(&id, at, seamless) {
            Ok(()) => {
                self.unloaded = false;
                // Apple's players have limits of their own, which cover asking for leave and opening
                // the page too.
                if self.playing_slug().as_deref() != Some(apple::SLUG) {
                    let (ticket, commands) = (self.ticket, self.commands.clone());
                    tokio::spawn(async move {
                        tokio::time::sleep(LOAD_PATIENCE).await;
                        commands.send(Command::Overdue(ticket)).ok();
                    });
                }
            }
            Err(error) => {
                log::warn!("player: cannot load {id}: {error:#}");
                self.give_up(Problem::Failed {
                    message: format!("{error:#}"),
                });
            }
        }
    }

    fn pause(&mut self) {
        self.wants_play = false;
        if matches!(self.status, Status::Playing | Status::Loading) {
            self.position = self.now();
            self.since = None;
            self.status = Status::Paused;
            self.paused_at = Some(SystemTime::now());
        }
        self.tell();
        if let Some(engine) = &self.engine {
            engine.player.pause();
        }
    }

    /// Plays on. A track the engine does not hold, or one paused for longer than `STALE_PAUSE`,
    /// is loaded afresh where it stood.
    fn resume(&mut self) {
        let Some(track) = self.order.current().cloned() else {
            // A queue that ran out starts over from its first song.
            if let Some(track) =
                self.with_order(|order, reach| order.restart(|uid, track| reach.plays(uid, track)))
            {
                self.load(&track, Start::Chosen);
            }
            return;
        };
        if self.order.waiting() {
            self.wants_play = true;
            self.status = Status::Loading;
            return;
        }
        if self.wants_play && !self.unloaded {
            return;
        }
        let stale = self
            .paused_at
            .take()
            .is_some_and(|since| since.elapsed().unwrap_or(STALE_PAUSE) >= STALE_PAUSE);
        if self.unloaded || stale {
            return self.load_at(&track, self.position, Start::Resume);
        }
        self.wants_play = true;
        self.status = Status::Loading;
        self.tell();
        if let Some(engine) = &self.engine {
            engine.player.play();
        }
    }

    /// Moves to `position`. While the track plays, the clock parks there until the engine reports
    /// sound from it, and a second seek meanwhile waits for the first to land. A track the engine
    /// does not hold only moves where it will start.
    fn seek(&mut self, position: Duration) {
        if self.order.current().is_none() || self.order.waiting() {
            return;
        }
        if !self.for_session {
            self.acts.seeks += 1;
        }
        let position = match self.duration.is_zero() {
            true => position,
            false => position.min(self.duration),
        };
        let underway = self.seeking.is_some();
        self.position = position;
        self.since = None;
        let Some(engine) = self.engine.as_ref().filter(|_| !self.unloaded) else {
            return;
        };
        if self.status == Status::Playing {
            if underway {
                self.next_seek = Some(position);
                return;
            }
            self.seeking = Some(position);
            self.stale_positions = 0;
        }
        engine.player.seek(position);
    }

    /// Takes in that the engine answered, and sends the seek that waited behind the one that
    /// landed. Says whether there was one.
    fn seek_landed(&mut self) -> bool {
        let landed = self.seeking.take().is_some();
        match self.next_seek.take() {
            Some(next) => {
                // It was counted when it was asked for.
                let for_session = std::mem::replace(&mut self.for_session, true);
                self.seek(next);
                self.for_session = for_session;
                true
            }
            None => {
                self.jumped |= landed;
                false
            }
        }
    }

    /// Where the engine landed, or the seek's own target when it stopped just short of it on a
    /// packet boundary.
    fn landed(&self, at: Duration) -> Duration {
        match self.seeking {
            Some(target) if at < target && target - at < SEEK_SNAP => target,
            _ => at,
        }
    }

    /// Runs `ask` on the queue together with what says which of its songs play right now.
    fn with_order<T>(&mut self, ask: impl FnOnce(&mut Order<Origin>, Reach) -> T) -> T {
        let Self {
            order,
            accounts,
            stock,
            guests,
            slug,
            ..
        } = self;
        ask(
            order,
            Reach {
                accounts,
                stock: &**stock,
                guests,
                slug: slug.as_deref(),
            },
        )
    }

    fn reach(&self) -> Reach<'_> {
        Reach {
            accounts: &self.accounts,
            stock: &*self.stock,
            guests: &self.guests,
            slug: self.slug.as_deref(),
        }
    }

    /// Moves the queue on to the next track that plays, or leaves it as it is without one.
    fn forward(&mut self) -> Option<music::Track> {
        self.with_order(|order, reach| order.skip(|uid, track| reach.plays(uid, track)))
    }

    /// Moves on because the listener asked.
    fn skip(&mut self) {
        if let Some(track) = self.forward() {
            self.load(&track, Start::Skip);
        }
    }

    fn back(&mut self) {
        let playing = self.order.current().is_some();
        let opening = self.opening();
        if playing && foresight::restarts(self.now(), opening, self.order.has_previous()) {
            return self.seek(opening);
        }
        self.step_back();
    }

    fn step_back(&mut self) {
        if let Some(track) = self.order.previous() {
            self.load(&track, Start::Skip);
        }
    }

    /// Moves on because the current track ran out, or waits for more songs when there are none.
    fn advance(&mut self) {
        if let Some(track) =
            self.with_order(|order, reach| order.ended(|uid, track| reach.plays(uid, track)))
        {
            return self.load(&track, Start::Segue);
        }
        self.unloaded = true;
        self.stand(self.duration);
        self.status = Status::Loading;
        self.refill();
        self.carry_on();
    }

    /// Ends a queue that ran out. Its first song is left ready, paused at its start, so the player
    /// stays on screen and play starts the queue over.
    fn finish(&mut self) {
        self.stream_ends(Cause::Finished);
        self.order.finish();
        match self.with_order(|order, reach| order.restart(|uid, track| reach.plays(uid, track))) {
            Some(first) => self.hold(&first),
            None => self.rest(),
        }
    }

    /// The track that plays after the current one if nobody touches the queue, and its account.
    fn following(&self) -> Option<(&str, TrackId)> {
        if self.sleep == Some(Asleep::EndOfTrack) {
            return None;
        }
        let (uid, next) = self
            .order
            .up_next(|uid, track| self.reach().plays(uid, track))?;
        Some((self.owner(uid), next.id.clone()?))
    }

    /// Takes back what was lined up behind the current track after the queue changed under it.
    fn relined(&mut self) {
        if self.lined.take().is_some()
            && let Some(engine) = &self.engine
        {
            engine.player.unline();
        }
    }

    /// Takes back what was lined up when a change of the queue put another track in its place.
    fn check_line(&mut self) {
        if self.lined.is_some() && self.following().map(|(_, id)| id) != self.lined {
            self.relined();
        }
    }

    /// Asks the engine to fetch the next track. With `segue` it also joins it behind the current
    /// one, which is done once the current track is close to its end. A track of another account
    /// starts in an engine of its own, so there is nothing to join.
    fn preload(&mut self, segue: bool) {
        if self.remote().is_some() {
            return;
        }
        let Some((slug, next)) = self.following() else {
            return;
        };
        // The engine holds this one already, and a track is not lined up behind itself.
        if self.lined.as_ref() == Some(&next) || self.current_id().as_ref() == Some(&next) {
            return;
        }
        let Some(engine) = &self.engine else { return };
        if engine.slug != slug {
            if slug == apple::SLUG {
                systemplayer::warm();
            }
            return;
        }
        if let Err(error) = engine.player.preload(&next, segue) {
            log::debug!("player: cannot preload {next}: {error:#}");
            return;
        }
        if segue {
            self.lined = Some(next);
        }
    }

    /// Puts the playing track into the history, unless it is still the one put there last.
    fn note_play(&mut self) {
        let playing = self.playing_slug().zip(self.current_id());
        if playing.is_none() || playing == self.noted {
            return;
        }
        self.noted = playing;
        if let (Some(slug), Some(track)) = (self.playing_slug(), self.order.current()) {
            if let Some(scope) = self.accounts.scope(&slug) {
                self.history.note(&scope, track.clone());
            }
            // The phone's own player tells Apple itself, and a second word would count the play twice.
            // So does the app of a device that plays.
            let told = slug == apple::SLUG && systemplayer::plays()
                || self.accounts.remote(&slug).is_some();
            if let (false, Ok(signed), Some(id)) =
                (told, self.accounts.signed(&slug), track.provider_id())
            {
                reports::started(signed, id.to_owned(), self.order.origin());
            }
        }
    }

    /// Notes that the current track is heard, for the account it belongs to.
    fn stream_begins(&mut self) {
        if let (Some(slug), Some(id)) = (self.playing_slug(), self.current_id()) {
            self.streams.begin(
                &slug,
                &id.to_string(),
                self.order.origin(),
                self.order.shuffle(),
            );
            if let (Ok(signed), Some(track)) = (self.accounts.signed(&slug), self.order.current()) {
                self.reports.begin(&slug, &signed, track);
            }
        }
    }

    /// Tells the provider how the play under way went, now that playback leaves it.
    fn stream_ends(&mut self, left: Cause) {
        self.reports.end(self.now());
        let Some((slug, stream)) = self.streams.end(left, self.now(), self.duration) else {
            return;
        };
        // The app that played tells its service by itself, and a second word would count it twice.
        if self.accounts.remote(&slug).is_some() {
            return;
        }
        let Ok(signed) = self.accounts.signed(&slug) else {
            return;
        };
        tokio::spawn(async move {
            if let Err(error) = signed.api.streamed(stream).await {
                log::warn!("player: cannot report the play: {error:#}");
            }
        });
    }

    fn current_id(&self) -> Option<TrackId> {
        self.order.current().and_then(|track| track.id.clone())
    }

    /// Takes in what the engine reported.
    fn heard(&mut self, event: PlaybackEvent) {
        if let PlaybackEvent::Signal { id, track } = event {
            self.signals.retain(|(known, _)| *known != id);
            self.signals.push_back((id, track));
            while self.signals.len() > KEPT_SIGNALS {
                self.signals.pop_front();
            }
            return;
        }
        if let PlaybackEvent::OutputChanged { heard } = event {
            return self.reopen(heard);
        }
        // An event that names another track is about one fetched ahead or one already left, and
        // one that comes while the engine holds nothing is about a load that was given up.
        let current = self.current_id();
        let about_current = event.id().is_none_or(|id| current.as_ref() == Some(id));
        if !about_current || self.unloaded {
            return;
        }
        match event {
            // The place it opens at is the one this asked for, or a seek made since.
            PlaybackEvent::Loading { .. } => {
                if self.wants_play {
                    self.status = Status::Loading;
                }
                self.since = None;
            }
            // The listener paused while it was still loading.
            PlaybackEvent::Playing { .. } if !self.wants_play => {
                if let Some(engine) = &self.engine {
                    engine.player.pause();
                }
            }
            PlaybackEvent::Playing { at, .. } => {
                let at = self.landed(at);
                self.status = Status::Playing;
                self.failures = 0;
                self.throttles = 0;
                self.hung = None;
                self.renewed = None;
                if self.is_denied() {
                    self.denied = None;
                }
                self.note_play();
                self.stream_begins();
                if !self.seek_landed() {
                    self.mark(at);
                }
            }
            // The listener pressed play again before the pause was answered.
            PlaybackEvent::Paused { .. } if self.wants_play => {}
            PlaybackEvent::Paused { at, .. } => {
                self.status = Status::Paused;
                if !self.seek_landed() {
                    self.stand(at);
                }
            }
            PlaybackEvent::Position { at, .. } => {
                if self.seeking.is_some() {
                    self.stale_positions += 1;
                    if self.stale_positions <= STALE_POSITIONS || self.seek_landed() {
                        return;
                    }
                }
                self.mark(at);
                self.listener.progress(millis(at), millis(self.duration));
                let left = self.duration.saturating_sub(at);
                let apple = self
                    .engine
                    .as_ref()
                    .is_some_and(|engine| engine.slug == apple::SLUG);
                let early = apple && systemplayer::plays();
                if self.status == Status::Playing
                    && !self.duration.is_zero()
                    && (early || left <= PRELOAD_BEFORE_END)
                {
                    self.preload(true);
                }
            }
            PlaybackEvent::Seeked { at, .. } => {
                let at = self.landed(at);
                if !self.seek_landed() {
                    self.jumped = true;
                    self.mark(at);
                    self.listener.progress(millis(at), millis(self.duration));
                }
            }
            PlaybackEvent::Length { duration, .. } if !duration.is_zero() => {
                self.duration = duration
            }
            PlaybackEvent::Downloaded { .. } => self.preload(false),
            PlaybackEvent::Ended { .. } if self.wants_play && self.broke_off() => {}
            PlaybackEvent::Ended { .. } => {
                self.acts.ends += 1;
                match self.sleep {
                    // It was on its way already when the listener paused.
                    _ if !self.wants_play => self.hold_next(),
                    Some(Asleep::EndOfTrack) => self.doze(),
                    _ => self.advance(),
                }
            }
            PlaybackEvent::Unavailable { .. }
                if let Some(id) = current
                    && self.retried.as_ref() != Some(&id)
                    && self
                        .playing_slug()
                        .is_some_and(|slug| music::credentials::kind(&slug) == YOUTUBE)
                    && crate::minting::unsettled() =>
            {
                // YouTube refused the stream while its token was still being minted. The track
                // goes again once the token is there, instead of the queue running past it.
                self.retried = Some(id.clone());
                self.unloaded = true;
                self.stand(self.position);
                if self.wants_play {
                    self.status = Status::Loading;
                }
                let commands = self.commands.clone();
                tokio::spawn(async move {
                    crate::minting::settled().await;
                    commands.send(Command::Retry(id)).ok();
                });
            }
            PlaybackEvent::Unavailable { cause, .. } if self.wants_play => {
                self.doubt(cause == Unplayable::TimedOut)
            }
            PlaybackEvent::Unavailable { cause, .. } => self.fail(cause == Unplayable::TimedOut),
            PlaybackEvent::Throttled { .. } => self.try_later(Problem::Throttled),
            PlaybackEvent::Refused
                if let Some(slug) = self
                    .playing_slug()
                    .filter(|slug| connect::turns_to_devices(slug)) =>
            {
                self.denied = Some(slug);
                self.give_up(Problem::Denied);
            }
            PlaybackEvent::Commanded(command) => self.commanded(command),
            PlaybackEvent::Refused => self.give_up(Problem::Refused),
            PlaybackEvent::Gated => self.give_up(Problem::Gated),
            PlaybackEvent::Unsubscribed { upgrade } => {
                self.give_up(Problem::Unsubscribed {
                    upgrade: upgrade.to_owned(),
                });
            }
            PlaybackEvent::Blocked => self.give_up(Problem::Blocked),
            PlaybackEvent::OutputChanged { .. }
            | PlaybackEvent::Length { .. }
            | PlaybackEvent::Titled { .. }
            | PlaybackEvent::SteppedBack { .. }
            | PlaybackEvent::Signal { .. } => {}
        }
    }

    /// Starts over with a new engine, since the old one went with its output, and takes the track
    /// up where it was heard. Unplugged headphones are a pause, which the app asks for itself.
    fn reopen(&mut self, heard: Option<(TrackId, Duration)>) {
        let current = self.order.current().cloned();
        let at = heard
            .filter(|(id, _)| current.as_ref().and_then(|track| track.id.as_ref()) == Some(id))
            .map_or_else(|| self.now(), |(_, at)| at);
        log::info!("player: the audio output changed, opening it again");
        self.shut();
        let Some(track) = current.filter(|_| !self.order.waiting()) else {
            return;
        };
        match self.wants_play {
            true => self.load_at(&track, at, Start::Retry),
            false => self.stand(at),
        }
    }

    /// Goes on in a new engine after the old one ended by itself, which it does when it panicked. A
    /// track whose engine ends twice in the same place counts as one that did not load.
    fn replace_engine(&mut self) {
        let at = self.now();
        log::warn!("player: the engine is gone, starting another one");
        self.shut();
        let Some(track) = self
            .order
            .current()
            .cloned()
            .filter(|_| !self.order.waiting())
        else {
            return;
        };
        self.stand(at);
        if !self.wants_play {
            return;
        }
        let same = |(id, was): &(TrackId, Duration)| {
            Some(id) == track.id.as_ref() && at.abs_diff(*was) < SAME_PLACE
        };
        if self.cut.as_ref().is_some_and(same) {
            return self.fail(false);
        }
        self.cut = track.id.clone().map(|id| (id, at));
        self.load_at(&track, at, Start::Retry);
    }

    /// Passes over a track that did not load, and stops on the one after `FAILURES_IN_A_ROW` of
    /// them. Without another track to go to it stays, so play tries it again.
    fn fail(&mut self, timed_out: bool) {
        self.failures += 1;
        self.note_failure();
        self.listener.problem(match timed_out {
            _ if self.failures >= FAILURES_IN_A_ROW => Problem::Stopped { timed_out },
            true => Problem::TimedOut,
            false => Problem::Unavailable,
        });
        self.blocked_until = Some(Instant::now() + FAILURE_COOLDOWN);
        if self.failures >= FAILURES_IN_A_ROW || !self.wants_play {
            log::warn!(
                "player: stopped after {} tracks that did not load",
                self.failures
            );
            return match self.repeat() {
                Repeat::One => self.stall(),
                _ => self.hold_next(),
            };
        }
        match self.forward() {
            Some(track) => {
                self.stream_ends(Cause::Skipped);
                self.load(&track, Start::Segue);
            }
            None => self.stall(),
        }
    }

    /// Whether the track ended long before its length because its stream broke, in which case it
    /// is loaded again where it stopped. A track that ends twice in the same place has ended.
    fn broke_off(&mut self) -> bool {
        let at = self.now();
        let Some(track) = self.order.current().cloned() else {
            return false;
        };
        let Some(id) = track.id.clone() else {
            return false;
        };
        if self.duration.saturating_sub(at) <= CUT_SHORT {
            return false;
        }
        if self
            .cut
            .as_ref()
            .is_some_and(|(known, was)| *known == id && at.abs_diff(*was) < SAME_PLACE)
        {
            return false;
        }
        log::warn!(
            "player: {id} broke off at {:.1} s, loading it again",
            at.as_secs_f32()
        );
        self.cut = Some((id, at));
        self.load_at(&track, at, Start::Retry);
        true
    }

    /// Loads a track that never came once more in a fresh engine, which lets go of the requests the
    /// old one waits on. The second time it counts as one that did not load.
    fn overdue(&mut self) {
        let Some(track) = self.order.current().cloned() else {
            return;
        };
        self.shut();
        if self.hung.is_some() && self.hung == track.id {
            self.hung = None;
            return self.doubt(true);
        }
        self.hung = track.id.clone();
        log::warn!("player: a track never came, loading it again");
        self.load_at(&track, self.position, Start::Retry);
    }

    /// Looks whether the network is there after a track did not load, since without it every other
    /// track would fail as well.
    fn doubt(&mut self, timed_out: bool) {
        self.unloaded = true;
        self.stand(self.now());
        self.status = Status::Loading;
        self.probe(Duration::ZERO, timed_out);
    }

    /// Asks the current track's service for the account after `wait`. Any answer means that the
    /// network is there. The provider's own probe is no use, since it knocks on port 443 of a
    /// server that may listen elsewhere. A session that ended is replaced on the way.
    fn probe(&self, wait: Duration, timed_out: bool) {
        let slug = self.playing_slug();
        let accounts = self.accounts.clone();
        let troubled = slug.as_deref().is_some_and(|slug| accounts.troubled(slug));
        let (ticket, commands) = (self.ticket, self.commands.clone());
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let answer = match &slug {
                Some(slug) => caught(async { Ok(ask(&accounts, slug).await) })
                    .await
                    .unwrap_or(Answer::There),
                None => Answer::There,
            };
            // The account may have come back before anybody was asked.
            let answer = match answer {
                Answer::There if troubled && slug.is_some_and(|slug| !accounts.troubled(&slug)) => {
                    Answer::Renewed
                }
                answer => answer,
            };
            commands
                .send(Command::Probed {
                    ticket,
                    answer,
                    timed_out,
                })
                .ok();
        });
    }

    /// Looks for a lost network at once, since the phone just gave a reason to expect it. The look
    /// that was planned is dropped and the waits start over.
    fn look_again(&mut self) {
        let Some((since, _)) = self.lost.filter(|_| self.unloaded && self.wants_play) else {
            return;
        };
        self.ticket += 1;
        self.lost = Some((since, 0));
        self.probe(Duration::ZERO, false);
    }

    /// Takes a probe's answer. Without a network the track stays and waits for it, for
    /// `LONGEST_OUTAGE` at most. With one, a track that waited or whose account has a new session
    /// loads again and any other failed by itself.
    fn probed(&mut self, answer: Answer, timed_out: bool) {
        let Some(track) = self.order.current().cloned() else {
            return;
        };
        if answer == Answer::SignedOut {
            self.lost = None;
            return self.give_up(Problem::Gated);
        }
        if answer == Answer::Renewed && self.renewed != track.id {
            self.renewed = track.id.clone();
            return self.load_at(&track, self.position, Start::Retry);
        }
        if answer != Answer::Lost {
            if self.lost.take().is_some() {
                log::info!("player: the network is back");
                self.reports.wake();
                return self.load_at(&track, self.position, Start::Retry);
            }
            let broke = self
                .cut
                .as_ref()
                .is_some_and(|(id, _)| track.id.as_ref() == Some(id));
            return match broke {
                true => self.try_later(Problem::TimedOut),
                false => self.fail(timed_out),
            };
        }
        let (since, tries) = self.lost.unwrap_or_else(|| {
            log::warn!("player: the network is gone");
            self.listener.problem(Problem::Offline);
            (Instant::now(), 0)
        });
        if since.elapsed() >= LONGEST_OUTAGE {
            self.lost = None;
            return self.stall();
        }
        self.lost = Some((since, tries + 1));
        self.probe(PROBE[tries.min(PROBE.len() - 1)], timed_out);
    }

    /// Asks for the same track again after a wait that doubles with every refusal in a row. The
    /// first refusal goes unmentioned, since a short burst has often cleared by the second try.
    fn try_later(&mut self, problem: Problem) {
        self.throttles += 1;
        let Some(track) = self.order.current().cloned().filter(|_| self.wants_play) else {
            return self.stall();
        };
        if self.throttles > THROTTLE_LIMIT {
            return self.give_up(problem);
        }
        if self.throttles == 2 {
            self.listener.problem(problem);
        }
        let wait = THROTTLE_WAIT
            .saturating_mul(1 << (self.throttles - 1))
            .min(THROTTLE_CAP);
        self.blocked_until = Some(Instant::now() + wait);
        self.load_at(&track, self.position, Start::Retry);
    }

    /// Moves on to the next track without playing it, or stays when there is none.
    fn hold_next(&mut self) {
        match self.next_held() {
            Some(track) => self.hold(&track),
            None => self.stall(),
        }
    }

    /// Moves the queue on to the track that a stop leaves ready.
    fn next_held(&mut self) -> Option<music::Track> {
        match self.repeat() {
            Repeat::One => self.order.current().cloned(),
            _ => self.forward(),
        }
    }

    /// Shows `track` paused at its start. Play loads it.
    fn hold(&mut self, track: &music::Track) {
        self.stream_ends(Cause::Skipped);
        self.ticket += 1;
        self.duration = track.duration;
        self.stand(Duration::ZERO);
        self.lined = None;
        self.stall();
    }

    /// Leaves the current track paused where it stands, with nothing of it in the engine, so
    /// play tries it again.
    fn stall(&mut self) {
        self.silence();
        self.wants_play = false;
        self.unloaded = true;
        self.paused_at = None;
        self.stand(self.now());
        self.status = Status::Paused;
    }

    /// Pauses the engine as playback stops, whatever it holds. It may have gone on by itself to a song
    /// that was lined up, which would play on behind a deck that shows a pause.
    fn silence(&self) {
        if let Some(engine) = &self.engine {
            engine.player.pause();
        }
    }

    /// The devices of the current track's account while it plays on one of them.
    fn remote(&self) -> Option<Arc<connect::Network>> {
        self.accounts.remote(&self.playing_slug()?)
    }

    /// Tells the device that plays what comes after the current track, so it goes on by itself while
    /// the phone keeps Sonora asleep.
    fn line_up(&self) {
        if self.engine.is_some()
            && let Some(network) = self.remote()
        {
            network.line_up(self.lineup());
        }
    }

    /// The current track and those behind it up to the first one of another account. A queue that
    /// repeats goes on with the tracks before it.
    fn lineup(&self) -> Lineup {
        let Some((uid, track)) = self.order.current_uid().zip(self.order.current()) else {
            return Lineup::default();
        };
        let (slug, dozes) = (self.owner(uid), self.sleep == Some(Asleep::EndOfTrack));
        let repeat = if dozes { Repeat::Off } else { self.repeat() };
        let song = |(uid, track): (&str, &music::Track)| {
            let id = track.provider_id().filter(|_| self.owner(uid) == slug)?;
            Some(music::connect::QueuedTrack {
                uid: uid.to_owned(),
                ..music::connect::QueuedTrack::new(id.to_owned(), false)
            })
        };
        let again = self
            .order
            .past_uids()
            .zip(self.order.past())
            .filter(|_| repeat == Repeat::All);
        let mut seen = HashSet::from([uid]);
        let ahead: Vec<_> = self
            .order
            .upcoming_uids()
            .zip(self.order.upcoming())
            .chain(again)
            .filter(|(uid, track)| !dozes && track.playable && seen.insert(uid))
            .collect();
        let songs: Vec<_> = std::iter::once((uid, track))
            .chain(ahead.iter().copied())
            .map_while(song)
            .take(Lineup::LIMIT)
            .collect();
        let whole = songs.len() == ahead.len() + 1;
        Lineup {
            songs,
            repeat: connected(repeat),
            whole,
        }
    }

    /// Goes on with the current track on the device the listener chose.
    fn moved(&mut self, slug: &str) {
        self.denied.take_if(|denied| denied == slug);
        if self.playing_slug().as_deref() != Some(slug) {
            // The output was lent while the other app opened, and nothing of it plays there after all.
            if !systemplayer::plays() {
                systemplayer::output(AppleOutput::Released);
            }
            return;
        }
        let at = self.now();
        self.shut();
        if let Some(track) = self.order.current().cloned() {
            self.load_at(&track, at, Start::Resume);
        }
    }

    /// Follows what the device that plays did by itself or was told by somebody else.
    fn commanded(&mut self, command: music::connect::Command) {
        use music::connect::Command as Asked;
        match command {
            Asked::Play => {
                self.paused_at = None;
                self.resume();
            }
            Asked::Pause => self.pause(),
            Asked::SelectQueue(uid) => {
                let track = match self.order.position(&uid) {
                    // The songs between were played on the way.
                    Some(QueuePosition::Upcoming(index)) => {
                        (0..=index).filter_map(|_| self.order.advance()).last()
                    }
                    Some(position) => self.order.select(position),
                    None => None,
                };
                if let Some(track) = track {
                    self.lined = track.id.clone();
                    self.load(&track, Start::Segue);
                }
            }
            Asked::Released => {
                let lost = self.remote().and_then(|network| network.take_lost());
                self.stall();
                if let Some(device) = lost {
                    self.listener.problem(Problem::DeviceLost { device });
                }
            }
            _ => {}
        }
    }

    /// Whether the current track belongs to the account that was last denied every song.
    fn is_denied(&self) -> bool {
        self.denied.is_some() && self.denied == self.playing_slug()
    }

    fn note_failure(&mut self) {
        self.acts.fails += 1;
        self.failed = self.current_id();
    }

    fn give_up(&mut self, problem: Problem) {
        self.note_failure();
        self.listener.problem(problem);
        self.stall();
    }

    /// Writes the queue and the settings for the next launch when they changed.
    fn keep(&mut self) {
        let now = Written {
            revision: self.order.revision(),
            shuffle: self.order.shuffle(),
            repeat: self.repeat(),
            autoplay: self.order.autoplay(),
            paused: self.status == Status::Paused,
            position: self.now(),
        };
        if self
            .written
            .as_ref()
            .is_some_and(|written| !written.outdated_by(&now))
        {
            return;
        }
        self.written = Some(now);
        self.keeper.write(Kept {
            shuffle: self.order.shuffle(),
            repeat: self.repeat(),
            autoplay: self.order.autoplay(),
            // A queue whose account is not back yet is kept until it is or another one starts.
            queue: self.left().or_else(|| self.revivable.clone()),
        });
    }

    /// Tells the app what changed since the last command.
    fn tell(&mut self) {
        self.tell_session();
        let copiers = Copiers::new(&self.accounts, self.slug.iter().chain(self.guests.values()));
        let signal = self.current_id().and_then(|id| {
            self.signals
                .iter()
                .find(|(known, _)| *known == id)
                .map(|(_, signal)| signal.clone())
        });
        let encoding = signal.as_ref().and_then(|signal| signal.encoding);
        let playback = Playback {
            track: self
                .order
                .current_uid()
                .zip(self.order.current())
                .map(|(uid, track)| copiers.of(self.owner(uid)).track(track)),
            origin: self.order.origin().cloned(),
            status: self.status,
            position_ms: millis(self.now()),
            duration_ms: millis(self.duration),
            shuffle: self.order.shuffle(),
            repeat: self.repeat(),
            has_next: self.order.can_next(),
            has_previous: self.order.has_previous(),
            autoplay: self.order.autoplay(),
            // A provider that does not name its encoding still has a sample rate to show.
            quality: encoding
                .and_then(quality)
                .or_else(|| signal.as_ref().map(|signal| kilohertz(signal.rate))),
            lossless: encoding.is_some_and(|encoding| encoding.depth().is_some()),
            skipped: self.skipped_parts(),
            tap: self.tap,
            device: self.remote().and_then(|network| network.chosen()),
            sleep: self.sleep.map(|sleep| match sleep {
                Asleep::EndOfTrack => SleepTimer::EndOfTrack,
                Asleep::At(at) => SleepTimer::At {
                    millis: at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, millis),
                },
            }),
        };
        let revision = self.order.revision();
        let reason = |position| match self.order.kind(position) {
            Some(QueueKind::Queued) => QueuedAs::Asked,
            Some(QueueKind::Suggested) => QueuedAs::Similar,
            _ => QueuedAs::Context,
        };
        let queue = (revision != self.told_revision).then(|| Queue {
            past: self
                .order
                .past_uids()
                .zip(self.order.past())
                .enumerate()
                .map(|(index, (uid, track))| Queued {
                    uid: uid.to_owned(),
                    track: copiers.of(self.owner(uid)).track(track),
                    reason: reason(QueuePosition::Past(index)),
                })
                .collect(),
            current: playback.track.clone(),
            upcoming: self
                .order
                .upcoming_uids()
                .zip(self.order.upcoming())
                .enumerate()
                .map(|(index, (uid, track))| Queued {
                    uid: uid.to_owned(),
                    track: copiers.of(self.owner(uid)).track(track),
                    reason: reason(QueuePosition::Upcoming(index)),
                })
                .collect(),
            source: self.order.context_origin().cloned(),
        });
        drop(copiers);
        self.told_revision = revision;

        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let generation = self.engine.as_ref().map(|engine| engine.generation);
        if shown.spectrum.as_ref().map(|(generation, _)| *generation) != generation {
            shown.spectrum = self
                .engine
                .as_ref()
                .map(|engine| (engine.generation, engine.player.spectrum()));
        }
        shown.opening = self.opening();
        shown.since = Some(Instant::now());
        let playback = (shown.playback != playback).then(|| {
            // A position that only moved is reported by `progress`.
            let moved_only = Playback {
                position_ms: shown.playback.position_ms,
                ..playback.clone()
            } == shown.playback;
            shown.playback = playback.clone();
            (!moved_only).then_some(playback)
        });
        if let Some(queue) = &queue {
            shown.queue = queue.clone();
        }
        drop(shown);

        if let Some(Some(playback)) = playback {
            self.listener.playback(playback);
        }
        if let Some(queue) = queue {
            self.listener.queue(queue);
        }
    }
}

/// A copier for each account the queue holds tracks of.
struct Copiers<'a>(HashMap<&'a str, Copier<'a>>);

impl<'a> Copiers<'a> {
    fn new(accounts: &'a Accounts, slugs: impl Iterator<Item = &'a String>) -> Self {
        let slugs = slugs.map(String::as_str).chain([""]);
        Self(slugs.map(|slug| (slug, accounts.copier(slug))).collect())
    }

    fn of(&self, slug: &str) -> &Copier<'a> {
        self.0.get(slug).unwrap_or_else(|| &self.0[""])
    }
}

fn connected(repeat: Repeat) -> music::connect::Repeat {
    match repeat {
        Repeat::Off => music::connect::Repeat::Off,
        Repeat::All => music::connect::Repeat::All,
        Repeat::One => music::connect::Repeat::One,
    }
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis() as u64
}

/// A sample rate as the player shows it, `44.1 kHz` or `48 kHz`.
fn kilohertz(rate: u32) -> String {
    let khz = rate as f32 / 1000.;
    match khz.fract() == 0. {
        true => format!("{khz:.0} kHz"),
        false => format!("{khz:.1} kHz"),
    }
}

/// How an encoding is named on the player, or nothing for one with no figures worth showing.
fn quality(encoding: Encoding) -> Option<String> {
    let lossy = |name: &str, kbps: u32| match kbps {
        0 => name.to_owned(),
        kbps => format!("{name} {kbps}"),
    };
    Some(match encoding {
        Encoding::Flac { depth, rate } => {
            let khz = rate as f32 / 1000.;
            match khz.fract() == 0. {
                true => format!("FLAC {depth}/{khz:.0}"),
                false => format!("FLAC {depth}/{khz:.1}"),
            }
        }
        Encoding::Alac { depth } => format!("ALAC {depth}-bit"),
        Encoding::Pcm { depth } => format!("PCM {depth}-bit"),
        Encoding::Aac { kbps } => lossy("AAC", kbps),
        Encoding::Vorbis { kbps } => lossy("Vorbis", kbps),
        Encoding::Mp3 { kbps } => lossy("MP3", kbps),
        Encoding::Opus { kbps } => lossy("Opus", kbps),
        Encoding::Other => return None,
    })
}
