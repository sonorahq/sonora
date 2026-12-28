//! Synchronizes Sonora's queue with Soloist. Playback starts and reorders use Spotify Connect.
//! State reports, pause, seek and volume use the local WebSocket, and so do the controls of a Jam.
//! Sonora owns shuffle and follows Soloist when it segues into the expected track or another app
//! takes control.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::{
    mpsc::{UnboundedReceiver, UnboundedSender},
    watch,
};

use music::connect::{
    Collection, Command, QueueWindow, QueuedTrack, RECENT_QUEUE_LIMIT, Repeat, Shuffle, Snapshot,
    Start, UPCOMING_QUEUE_LIMIT,
};
use music::{PlaybackEvent, TrackId, Unplayable};

/// How close to its end a song counts as played out rather than left by someone.
const END_SLACK: Duration = Duration::from_secs(2);
/// Soloist can segue before the reported duration, so allow more time when it plays the queued next song.
const SEGUE_SLACK: Duration = Duration::from_secs(6);
/// The furthest Soloist's timestamp may lie from this clock and still be trusted as Unix time.
const CLOCK_TRUST: Duration = Duration::from_secs(60);
/// How long after a start Soloist may still put its volume back to full on its own.
const VOLUME_RESET: Duration = Duration::from_secs(5);
/// The shortest start offset worth a seek once a track starts.
const START_SEEK: Duration = Duration::from_millis(500);
/// How long the song Soloist moved on to plays while Sonora's queue decides on the next one.
const SEGUE_GRACE: Duration = Duration::from_secs(2);
/// How long the song another app picked plays while Sonora reads its album or playlist.
const HANDOVER_GRACE: Duration = Duration::from_secs(15);
/// How far a song Sonora takes over may be from where Sonora asks for it before a seek moves it.
const KEPT_SEEK: Duration = Duration::from_secs(2);
/// How close to its end a song is left to segue on its own rather than have its next songs
/// reordered, since the reorder could land after Soloist moved on.
const REQUEUE_MARGIN: Duration = Duration::from_secs(2);
/// How long a change to Soloist's queue has to hold while the same song plays before it counts
/// as another app's edit. Another app starting something new changes the queue first and the
/// song a moment later.
const EDIT_SETTLE: Duration = Duration::from_secs(1);
/// How long a Connect start Spotify took may go without Soloist playing anything before the
/// song is asked for by its uri instead.
const START_PATIENCE: Duration = Duration::from_secs(8);

const TRACK_PREFIX: &str = "spotify:track:";
/// What Soloist names in place of a song while it has none to name, as when a Jam lets go of it.
const NO_SONG: &str = "spotify:media:0000000000000000000000";

/// What Soloist needs from the Spotify provider, which owns the account's Connect session.
pub trait Bridge: Send + Sync {
    /// Sends a playback or queue command to the paired device.
    fn write(&self, device: String, write: Write) -> BoxFuture<'static, anyhow::Result<()>>;

    /// The album or playlist a Spotify context uri names, when Sonora can play it as one.
    fn collection(&self, uri: &str) -> Option<Collection>;

    /// Whether the account is in a Jam, during which Soloist follows the Jam and not Sonora's queue.
    fn jam(&self) -> watch::Receiver<bool>;

    /// The controls for the Jam Soloist plays, which go to the Soloist that asked last.
    fn jam_controls(&self) -> UnboundedReceiver<Command>;
}

/// An occurrence in Soloist's queue.
#[derive(Clone, Debug)]
pub struct Queued {
    pub uri: String,
    /// The id of Soloist's own entry for the song, which keeps it inside the playing context.
    /// A song Soloist does not list yet has none.
    pub uid: Option<String>,
    source: Source,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Source {
    Context,
    Queue,
    Autoplay,
    Other,
}

impl Queued {
    /// Whether this occurrence came from Spotify's manual queue.
    pub fn by_hand(&self) -> bool {
        self.source == Source::Queue
    }

    /// The provider track ID, when the entry names a song.
    fn id(&self) -> Option<&str> {
        self.uri.strip_prefix(TRACK_PREFIX)
    }
}

/// A request from the player to the connection with Soloist.
pub(crate) enum Order {
    Load {
        id: TrackId,
        at: Duration,
        playing: bool,
    },
    Context(Option<Collection>),
    Play,
    Pause,
    Stop,
    Seek(Duration),
    /// From 0 to 100.
    Volume(u8),
    Repeat(Repeat),
    Lineup(QueueWindow),
}

/// A Connect request waiting to be sent to the paired device.
pub enum Write {
    Start(Start),
    Jump {
        entry: Queued,
        forward: bool,
    },
    Queue {
        previous: Vec<Queued>,
        next: Vec<Queued>,
    },
}

/// The result of one Connect request.
pub(crate) enum Written {
    Play(anyhow::Result<()>),
    Queue(anyhow::Result<()>),
}

/// The WebSocket state, wanted track, and pending commands for Soloist.
pub(crate) struct Desk {
    events: UnboundedSender<PlaybackEvent>,
    bridge: Arc<dyn Bridge>,
    pub(crate) outbox: Vec<Value>,
    pub(crate) write: Option<(u64, Write)>,
    within: Option<Collection>,
    lineup: QueueWindow,
    /// Control commands sent and not answered yet, oldest first. Soloist answers each with a
    /// result or an error in the order they arrived.
    sent: VecDeque<Sent>,
    /// Whether a connection is open and Soloist is signed in, so commands can go out.
    ready: bool,
    want: Option<Want>,
    volume: u8,
    status: Status,
    anchor: Option<Anchor>,
    /// A seek sent to the playing track whose landing has not been reported yet.
    seeking: bool,
    /// When the last track was asked for. Soloist turns its volume up to full as a track starts,
    /// so a change of volume soon after is undone.
    asked_at: Option<Instant>,
    /// Invalidates Connect replies when the requested playback changes.
    serial: u64,
    /// The song Soloist reported last, and whether it reported one since the last ask.
    heard: Option<Heard>,
    fresh: bool,
    /// The context uri Soloist reported last.
    context: Option<String>,
    /// Whether Soloist is the account's active device. One that is not only restored what it
    /// played last, which no app asked it to start.
    active: bool,
    /// Whether an inactive Soloist reported moving to a song, as a transfer to it does.
    overheard: bool,
    /// Whether the account is in a Jam. Its songs and its queue are everyone's, so Soloist's
    /// reports are only recorded, and the app steers it like any other device.
    jam: bool,
    /// How Sonora's queue repeats, which Soloist shows to the other apps.
    repeat: Repeat,
    /// How Soloist last said it shuffles and repeats.
    options: Option<Options>,
    /// A song Soloist plays that Sonora did not ask for, kept until Sonora's queue loads it or
    /// the time runs out.
    drift: Option<Drift>,
    /// Everything Soloist plays next as it last reported it in full or was told, unknown until
    /// it reports its queue after a start. Spotify's own autoplay is left out.
    queue: Option<Vec<Queued>>,
    /// The song Soloist played when `queue` was last read, so a change to the queue while that
    /// song plays on is told apart from Soloist moving on.
    queue_under: Option<String>,
    /// What Soloist last said it played before, most recent first.
    played: Vec<Queued>,
    /// Local and remote occurrence IDs paired by a queue report for the sounding track.
    bindings: HashMap<String, String>,
    /// Whether the last correction included upcoming tracks. History can be retried with an
    /// upcoming edit, but a failed history-only write must never restart playback.
    requeued: Option<bool>,
    /// The next songs the last reorder sent named, which a reorder that lands late, after a song
    /// started meanwhile, makes Soloist show. That is no other app's edit.
    reordered: Option<Vec<String>>,
    /// Whether the whole queue was asked for, whose answer the reorder waits on.
    reading: bool,
    /// A change to Soloist's queue that looks like another app's edit and when it was first
    /// read, taken over once a read after [`EDIT_SETTLE`] still shows it while the same song plays.
    suspect: Option<(Vec<String>, Instant)>,
    /// The kinds of Connect start Soloist stopped at once on this connection, whose songs are
    /// asked for by their uri from then on.
    stops: Vec<Route>,
    /// Set when Soloist stopped as soon as Spotify started a song through Connect, which an
    /// earlier build may not do. The caller takes it.
    pub(crate) stalled: bool,
}

/// A command waiting for Soloist's answer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sent {
    Start,
    /// A change of shuffle or repeat, whose own reports are not another app's doing.
    Option,
    Other,
}

/// The track Sonora wants played and how far Soloist has got with it.
struct Want {
    id: TrackId,
    uri: String,
    /// Where it starts, and later where it was last heard, so a restarted daemon picks it up
    /// there.
    at: Duration,
    playing: bool,
    duration: Option<Duration>,
    within: Option<Collection>,
    lineup: QueueWindow,
    stage: Stage,
    /// Whether Soloist's queue has shown Sonora's order since the song started. Any song Sonora
    /// starts finds what the account kept queued by hand from before, even across restarts, and
    /// that is no other app's edit.
    settled: bool,
}

#[derive(Clone, PartialEq, Eq)]
enum Stage {
    /// Not sent to Soloist yet. A paused load waits here until it is played.
    Held,
    /// The track was asked for along `route`. `answered` says Soloist or Spotify accepted the
    /// request, after which the next track Soloist reports is this one, even under the uri of a
    /// relinked copy. `stopped` says Soloist stopped while a Connect start was under way.
    Asked {
        answered: bool,
        route: Route,
        stopped: bool,
    },
    /// Soloist plays it, under the uri it reports.
    Started { uri: String },
}

/// How a track is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Route {
    /// Through Spotify Connect, inside its album or playlist.
    Collection,
    /// Through Spotify Connect, with the queue's next songs as a list.
    List,
    /// To an occurrence in the current Connect queue.
    Jump { uid: String, unique_uri: bool },
    /// By its uri over the WebSocket.
    Uri,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Idle,
    Playing,
    Paused,
    Buffering,
}

impl Status {
    fn of(status: &Value) -> Option<Self> {
        match status.as_str()? {
            "playing" => Some(Self::Playing),
            "paused" => Some(Self::Paused),
            "buffering" => Some(Self::Buffering),
            "idle" => Some(Self::Idle),
            _ => None,
        }
    }
}

/// Soloist's last position report, which the position between reports is reckoned from.
#[derive(Clone, Copy)]
struct Anchor {
    position: Duration,
    at: Instant,
    speed: f64,
}

/// How Soloist shuffles and repeats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Options {
    shuffle: bool,
    repeat: Repeat,
}

impl Options {
    fn read(options: &Value) -> Option<Self> {
        Some(Self {
            shuffle: options["shuffle"].as_bool()?,
            repeat: match options["repeat"].as_str()? {
                "off" => Repeat::Off,
                "context" => Repeat::All,
                "track" => Repeat::One,
                _ => return None,
            },
        })
    }
}

#[derive(Clone)]
struct Heard {
    uri: String,
    uid: Option<String>,
    duration: Option<Duration>,
    context: Option<String>,
}

struct Drift {
    uri: String,
    selected: Option<String>,
    duration: Option<Duration>,
    until: Instant,
}

impl Desk {
    pub(crate) fn new(
        events: UnboundedSender<PlaybackEvent>,
        bridge: Arc<dyn Bridge>,
        volume: u8,
    ) -> Self {
        Self {
            events,
            bridge,
            outbox: Vec::new(),
            write: None,
            within: None,
            lineup: QueueWindow::default(),
            sent: VecDeque::new(),
            ready: false,
            want: None,
            volume,
            status: Status::Idle,
            anchor: None,
            seeking: false,
            asked_at: None,
            serial: 0,
            heard: None,
            fresh: false,
            context: None,
            active: false,
            overheard: false,
            jam: false,
            repeat: Repeat::default(),
            options: None,
            drift: None,
            queue: None,
            queue_under: None,
            played: Vec::new(),
            bindings: HashMap::new(),
            requeued: None,
            reordered: None,
            reading: false,
            suspect: None,
            stops: Vec::new(),
            stalled: false,
        }
    }

    pub(crate) fn order(&mut self, order: Order) {
        match order {
            Order::Load { id, at, playing } => self.load(id, at, playing),
            Order::Context(within) => self.within = within,
            Order::Play => self.play(),
            Order::Pause => self.pause(),
            Order::Stop => {
                self.pause();
                self.forget_queue();
                self.want = None;
                if self.drift.take().is_some() && self.ready {
                    self.command(Sent::Other, json!({"command": "pause"}));
                }
            }
            Order::Seek(position) => self.seek(position),
            Order::Repeat(repeat) => {
                self.repeat = repeat;
                self.show_options();
            }
            // the next tick compares it, since a lineup can come just ahead of a load
            Order::Lineup(lineup) => {
                if let Some(want) = self.want.as_mut().filter(|want| {
                    want.lineup.current_uid == lineup.current_uid && want.lineup != lineup
                }) {
                    want.lineup = lineup.clone();
                    if want.started() {
                        self.write = None;
                        self.serial += 1;
                    }
                    self.requeued = None;
                    self.suspect = None;
                }
                self.lineup = lineup;
            }
            Order::Volume(volume) => {
                self.volume = volume;
                if self.ready {
                    self.show_volume();
                }
            }
        }
    }

    /// Lets go of playback as a Jam begins. When it ends, the song it left playing plays on for
    /// the app's queue to load, and stops if that never happens.
    pub(crate) fn set_jam(&mut self, joined: bool) {
        if std::mem::replace(&mut self.jam, joined) == joined {
            return;
        }
        self.forget_queue();
        self.reordered = None;
        self.overheard = false;
        self.seeking = false;
        if joined {
            self.drift = None;
            let at = self.heard_at();
            // a track that waits for Soloist to sign in again would start over the Jam's song
            let Some(want) = self
                .want
                .as_mut()
                .filter(|want| want.stage != Stage::Held || want.playing)
            else {
                return;
            };
            if let Some(at) = at.filter(|_| want.started()) {
                want.at = at;
            }
            want.hold();
            let (id, at) = (Some(want.id.clone()), want.at);
            return self.emit(PlaybackEvent::Paused { id, at });
        }
        if !self.active {
            return;
        }
        // the track from before the Jam is over, and pausing it would report where it stood then
        self.want = None;
        self.drift = self.heard.clone().map(|heard| Drift {
            uri: heard.uri,
            selected: None,
            duration: heard.duration,
            until: Instant::now() + HANDOVER_GRACE,
        });
        // the app's queue takes over how the Jam repeated, and shuffles on its own
        if let Some(options) = self.options {
            self.repeat = options.repeat;
        }
        self.show_options();
    }

    /// Presses a control in the Jam Soloist plays, as a listener does in Spotify's own apps.
    /// Dropped outside a Jam and while Soloist is not there to hear it.
    pub(crate) fn control(&mut self, command: Command) {
        if !self.jam || !self.ready {
            return log::warn!("soloist: no jam to control");
        }
        let command = match command {
            Command::Play => json!({"command": "play"}),
            Command::Pause => json!({"command": "pause"}),
            Command::Next => json!({"command": "skip_next"}),
            Command::Previous => json!({"command": "skip_prev"}),
            Command::Seek(at) => return self.seek_remote(at),
            Command::Shuffle(mode) => return self.option("set_shuffle", mode.shuffles()),
            Command::Repeat(repeat) => return self.repeat_remote(repeat),
            Command::Enqueue { id, .. } => {
                json!({"command": "add_to_queue", "uri": format!("{TRACK_PREFIX}{id}")})
            }
            _ => return,
        };
        self.command(Sent::Other, command);
    }

    /// Clears the connection so the wanted track can resume after reconnecting.
    pub(crate) fn lost(&mut self) {
        self.ready = false;
        self.sent.clear();
        self.outbox.clear();
        self.forget_queue();
        self.reordered = None;
        self.status = Status::Idle;
        self.anchor = None;
        self.seeking = false;
        self.heard = None;
        self.fresh = false;
        self.context = None;
        self.active = false;
        self.options = None;
        self.drift = None;
        self.stops.clear();
        if let Some(want) = &mut self.want {
            want.stage = Stage::Held;
        }
    }

    /// Reads one message from Soloist.
    pub(crate) fn message(&mut self, text: &str) {
        log::trace!("soloist: heard {text}");
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            log::debug!("soloist: cannot read a message: {text}");
            return;
        };
        let was = self.active;
        if let Some(active) = message["is_active"].as_bool() {
            self.active = active;
            if was && !active {
                self.released();
            }
        }
        let kind = message["type"].as_str().unwrap_or_default();
        // an inactive Soloist reports what the account plays on another device, which is none
        // of this app's playback, until a track asked for makes it the active device
        let own = matches!(
            kind,
            "auth_state" | "device_changed" | "command_result" | "error" | "volume_changed"
        );
        let asked = self
            .want
            .as_ref()
            .is_some_and(|want| matches!(want.stage, Stage::Asked { .. }));
        if !own && (self.jam || !self.active && !asked) {
            return self.overhear(kind, &message);
        }
        match kind {
            "auth_state" => self.signed_in(message["logged_in"].as_bool() == Some(true)),
            "playback_state" => {
                self.context_of(&message["context"]);
                // a snapshot can still show what played before the track just asked for, so it
                // tells whether a started track moved on, and starts an asked one only when it
                // shows that very song, which Soloist does not report as a change when it held it
                let item = &message["item"];
                let shown = self.want.as_ref().is_some_and(|want| match want.stage {
                    Stage::Started { .. } => true,
                    Stage::Asked { .. } => self.active && item["uri"].as_str() == Some(&want.uri),
                    Stage::Held => false,
                });
                if !item.is_null() && shown {
                    self.track(item, message["uid"].as_str(), false);
                }
                self.status(&message["status"]);
                self.position(&message["position"]);
                self.options(&message["options"]);
            }
            "context_changed" => self.context_of(&message["context"]),
            "track_changed" => self.track(&message["item"], message["uid"].as_str(), true),
            "playback_changed" => self.status(&message["status"]),
            "position_sync" => self.position(&message["position"]),
            "options_changed" => self.options(&message["options"]),
            "queue_changed" => self.queued(&message["previous"], &message["upcoming"]),
            "volume_changed" => {
                let reset = self.asked_at.is_some_and(|at| at.elapsed() < VOLUME_RESET);
                if reset && message["volume"].as_u64() != Some(u64::from(self.volume)) {
                    self.show_volume();
                }
            }
            "command_result" => {
                if self.sent.pop_front() == Some(Sent::Start) {
                    self.answered();
                }
            }
            "error" => {
                let error = message["message"].as_str().unwrap_or_default();
                log::warn!("soloist: refused a command: {error}");
                if self.sent.pop_front() == Some(Sent::Start) {
                    self.refused();
                }
            }
            _ => {}
        }
        // a transfer from another app makes Soloist the active device with a song this app did
        // not ask for, which it then takes over
        if !was
            && self.active
            && !asked
            && !self.jam
            && std::mem::take(&mut self.overheard)
            && let Some(heard) = self.heard.clone()
        {
            self.hand(heard);
        }
    }

    /// Records what Soloist reports while it is inactive or in a Jam, without acting on it, so the
    /// song it plays can be taken over once a transfer makes it the active device or the Jam ends.
    fn overhear(&mut self, kind: &str, message: &Value) {
        match kind {
            "track_changed" => {
                let Some(heard) = Heard::read(
                    &message["item"],
                    message["uid"].as_str(),
                    self.context.clone(),
                ) else {
                    return;
                };
                self.heard = Some(heard);
                self.anchor = None;
                self.overheard = true;
            }
            "context_changed" => self.context_of(&message["context"]),
            "position_sync" => {
                self.anchor_at(&message["position"]);
            }
            "playback_changed" | "playback_state" => {
                self.context_of(&message["context"]);
                if let Some(status) = Status::of(&message["status"]) {
                    self.status = status;
                }
                // a new connection names the song a Jam plays in this snapshot alone, while an
                // inactive Soloist names the one it played last
                if self.jam
                    && self.active
                    && kind == "playback_state"
                    && let Some(heard) = Heard::read(
                        &message["item"],
                        message["uid"].as_str(),
                        self.context.clone(),
                    )
                {
                    self.heard = Some(heard);
                    self.anchor_at(&message["position"]);
                }
            }
            _ => {}
        }
        if self.jam
            && let Some(options) = Options::read(&message["options"])
        {
            self.options = Some(options);
        }
    }

    /// Another device took playback from Soloist, so the wanted track pauses here and is asked
    /// for again when it is played.
    fn released(&mut self) {
        self.overheard = false;
        self.drift = None;
        self.seeking = false;
        let heard = self.heard_at();
        self.anchor = None;
        self.status = Status::Idle;
        let Some(want) = self.want.as_mut().filter(|want| want.stage != Stage::Held) else {
            return;
        };
        // a jump not sent yet belongs to playback that is no longer here
        if want.jumping() {
            self.write = None;
            self.serial += 1;
        }
        if let Some(heard) = heard.filter(|_| want.started()) {
            want.at = heard;
        }
        want.hold();
        let (id, at) = (Some(want.id.clone()), want.at);
        self.emit(PlaybackEvent::Paused { id, at });
    }

    /// Applies the result only while its request still describes playback.
    pub(crate) fn written(&mut self, (serial, reply): (u64, Written)) {
        if serial == self.serial {
            match reply {
                Written::Play(result) => self.play_written(result),
                Written::Queue(result) => self.requeued(result),
            }
        }
    }

    /// Falls back to a URI when Spotify refuses a Connect start.
    fn play_written(&mut self, result: anyhow::Result<()>) {
        match result {
            Ok(()) => self.answered(),
            Err(error) => {
                log::warn!("soloist: cannot start the song through connect: {error:#}");
                if self.jam {
                    if let Some(want) = &self.want {
                        let (id, at) = (Some(want.id.clone()), want.at);
                        self.emit(PlaybackEvent::Paused { id, at });
                    }
                } else if self.want.as_ref().is_some_and(Want::jumping) {
                    self.retry_jump();
                } else {
                    self.by_uri();
                }
            }
        }
    }

    /// Reports where the playing track is between Soloist's own reports, stops a song Soloist
    /// moved to once Sonora's queue has not taken it in time, and puts Soloist's next songs in
    /// Sonora's order when a report came while they could not be compared yet.
    pub(crate) fn tick(&mut self) {
        if self.jam {
            return;
        }
        let waited = self
            .asked_at
            .is_some_and(|at| at.elapsed() >= START_PATIENCE);
        if waited && self.want.as_ref().is_some_and(Want::jumping) {
            self.retry_jump();
        } else if waited
            && let Some(Want {
                stage:
                    Stage::Asked {
                        answered: true,
                        route: Route::Collection | Route::List,
                        ..
                    },
                ..
            }) = &self.want
        {
            log::warn!("soloist: nothing played after spotify started the song, asking by its uri");
            self.by_uri();
        }
        match &self.suspect {
            Some((_, since)) if since.elapsed() >= EDIT_SETTLE => self.read(),
            Some(_) => {}
            None => self.requeue(),
        }
        if self
            .drift
            .as_ref()
            .is_some_and(|drift| drift.until <= Instant::now())
        {
            self.drift = None;
            if self.ready {
                self.command(Sent::Other, json!({"command": "pause"}));
            }
        }
        if self.status != Status::Playing {
            return;
        }
        let Some(position) = self.heard_at() else {
            return;
        };
        let Some(want) = self.want.as_mut().filter(|want| want.started()) else {
            return;
        };
        want.at = position;
        let id = Some(want.id.clone());
        self.emit(PlaybackEvent::Position { id, at: position });
    }

    /// The serial of the playback the latest request belongs to. A request with an older one
    /// is stale.
    pub(crate) fn serial(&self) -> u64 {
        self.serial
    }

    /// Hands the player the next Connect request. A jump's confirmation timer starts here, since
    /// a request still under way can hold it back for longer than [`START_PATIENCE`].
    pub(crate) fn take_write(&mut self) -> Option<(u64, Write)> {
        let write = self.write.take()?;
        if matches!(write.1, Write::Jump { .. }) {
            self.asked_at = Some(Instant::now());
        }
        Some(write)
    }

    /// Starts the wanted track afresh after a jump failed or went unconfirmed. A listener who
    /// paused meanwhile gets the track held until Play instead.
    fn retry_jump(&mut self) {
        let Some(want) = &mut self.want else {
            return;
        };
        if want.playing {
            return self.ask();
        }
        want.stage = Stage::Held;
        let (id, at) = (Some(want.id.clone()), want.at);
        self.forget_queue();
        self.asked_at = None;
        self.emit(PlaybackEvent::Paused { id, at });
    }

    fn load(&mut self, id: TrackId, at: Duration, playing: bool) {
        let Some(uri) = id.provider().map(|id| format!("{TRACK_PREFIX}{id}")) else {
            return self.emit(PlaybackEvent::Unavailable {
                id: Some(id),
                cause: Unplayable::Failed,
            });
        };
        self.seeking = false;
        let mut want = Want {
            id: id.clone(),
            uri,
            at,
            playing,
            duration: None,
            within: self.within.take(),
            lineup: self.lineup.clone(),
            stage: Stage::Held,
            settled: true,
        };
        // the song Soloist already moved to plays on, so the join has no gap
        if let Some(drift) = self.drift.take_if(|drift| {
            drift.uri == want.uri
                && drift
                    .selected
                    .as_ref()
                    .is_none_or(|uid| want.lineup.current_uid.as_ref() == Some(uid))
        }) {
            return self.keep(want, drift.duration);
        }
        if let Some((route, jump)) = self.jump_target(&want) {
            log::debug!("soloist: jumping within the current queue to {}", want.uri);
            self.begin();
            // the timer starts once the player sends the jump
            self.asked_at = None;
            want.ask(route);
            self.want = Some(want);
            self.write = Some((self.serial, jump));
            return self.emit(PlaybackEvent::Loading { id: Some(id), at });
        }
        let sounding = self.drift.take().is_some()
            || self
                .want
                .as_ref()
                .is_some_and(|want| want.stage != Stage::Held);
        self.want = Some(want);
        if playing {
            return self.ask();
        }
        // what Soloist still plays from before would go on under a paused track
        if sounding && self.ready {
            self.command(Sent::Other, json!({"command": "pause"}));
        }
        let id = Some(id);
        self.emit(PlaybackEvent::Loading { id: id.clone(), at });
        self.emit(PlaybackEvent::Paused { id, at });
    }

    /// Finds Spotify's UID for the Sonora occurrence selected from the sounding queue.
    fn jump_target(&self, next: &Want) -> Option<(Route, Write)> {
        let heard = self.heard.as_ref()?;
        let want = self.want.as_ref().filter(|want| want.started())?;
        let uid = next.lineup.current_uid.as_deref()?;
        if !self.ready
            || !self.active
            || !next.playing
            || !next.at.is_zero()
            || self.status != Status::Playing
            || self.drift.is_some()
            || self.suspect.is_some()
            || heard.uri == next.uri
            || self.queue_under.as_deref() != Some(&heard.uri)
            || heard.context != self.context
        {
            return None;
        }
        let (_, entry, forward) = self
            .mapped_queue(want)
            .find(|(local, entry, _)| local.uid == uid && entry.uri == next.uri)?;
        // A report without a UID identifies the target only when both queues have one copy.
        let unique_uri = want.unique_occurrence(entry.id()?).is_some()
            && self
                .played
                .iter()
                .chain(self.queue.iter().flatten())
                .filter(|other| other.uri == entry.uri)
                .take(2)
                .count()
                == 1;
        Some((
            Route::Jump {
                uid: entry.uid.clone()?,
                unique_uri,
            },
            Write::Jump {
                entry: entry.clone(),
                forward,
            },
        ))
    }

    /// Takes the song Soloist already plays as `want`, without starting it again.
    fn keep(&mut self, mut want: Want, duration: Option<Duration>) {
        self.forget_queue();
        let asked = want.at;
        let heard = self.heard_at().unwrap_or(asked);
        want.at = heard;
        want.duration = duration;
        want.stage = Stage::Started {
            uri: want.uri.clone(),
        };
        let (id, playing) = (Some(want.id.clone()), want.playing);
        let kept = want.uri.clone();
        self.want = Some(want);
        // Soloist can move on again before Sonora's queue loads the song it moved to
        if let Some(heard) = self.heard.clone().filter(|heard| heard.uri != kept) {
            return self.moved_on(heard, None, false);
        }
        self.emit(PlaybackEvent::Loading {
            id: id.clone(),
            at: heard,
        });
        if let Some(duration) = duration {
            self.emit(PlaybackEvent::Length {
                id: id.clone(),
                duration,
            });
        }
        if self.ready && asked.abs_diff(heard) > KEPT_SEEK {
            self.seeking = true;
            self.seek_remote(asked);
        }
        match (playing, self.status) {
            (true, Status::Playing | Status::Buffering) => {
                self.emit(PlaybackEvent::Playing { id, at: heard });
            }
            (true, _) => {
                if self.ready {
                    self.command(Sent::Other, json!({"command": "play"}));
                }
            }
            (false, Status::Playing | Status::Buffering) => {
                if self.ready {
                    self.command(Sent::Other, json!({"command": "pause"}));
                }
            }
            (false, _) => self.emit(PlaybackEvent::Paused { id, at: heard }),
        }
    }

    fn play(&mut self) {
        let heard = self.heard_at();
        let Some(want) = &mut self.want else {
            return;
        };
        want.playing = true;
        match want.stage {
            Stage::Held => self.ask(),
            Stage::Asked { .. } => {}
            Stage::Started { .. } => {
                if !self.ready {
                    return;
                }
                // a paused Soloist resumes with what was left in its output when it paused, then
                // fades that out and starts again, and a seek in place drops it before resuming
                if let Some(at) = heard.filter(|_| self.status == Status::Paused && !self.seeking) {
                    self.seek_remote(at);
                }
                self.command(Sent::Other, json!({"command": "play"}));
            }
        }
    }

    fn pause(&mut self) {
        let Some(want) = &mut self.want else {
            return;
        };
        want.playing = false;
        match want.stage {
            Stage::Held => {
                let (id, at) = (Some(want.id.clone()), want.at);
                self.emit(PlaybackEvent::Paused { id, at });
            }
            Stage::Asked { .. } | Stage::Started { .. } => {
                // a jump still waiting behind another request is held rather than sent
                if matches!(want.stage, Stage::Asked { .. })
                    && matches!(self.write, Some((_, Write::Jump { .. })))
                {
                    self.write = None;
                    self.asked_at = None;
                    want.stage = Stage::Held;
                    let (id, at) = (Some(want.id.clone()), want.at);
                    self.emit(PlaybackEvent::Paused { id, at });
                }
                if self.ready {
                    self.command(Sent::Other, json!({"command": "pause"}));
                }
            }
        }
    }

    fn seek(&mut self, position: Duration) {
        let Some(want) = &mut self.want else {
            return;
        };
        want.at = position;
        match want.stage {
            Stage::Held => {
                let id = Some(want.id.clone());
                self.emit(PlaybackEvent::Seeked { id, at: position });
            }
            // the track starts where `at` says once Soloist reports it
            Stage::Asked { .. } => {}
            Stage::Started { .. } => {
                if self.ready {
                    self.seeking = true;
                    self.seek_remote(position);
                }
            }
        }
    }

    /// Sends the wanted track to Soloist, or leaves it held until Soloist is ready. A track the
    /// queue plays inside its collection starts there through Connect, any other by its uri. In a
    /// Jam the start is all Sonora has a say in, so the track is let go of once it is sent.
    fn ask(&mut self) {
        let Some(want) = &mut self.want else {
            return;
        };
        let (id, at) = (want.id.clone(), want.at);
        if self.ready {
            let track = id
                .provider()
                .map(|track| QueuedTrack::new(track.to_owned(), false));
            let uri = want.uri.clone();
            let (route, context, upcoming) = match (&want.within, &track) {
                (Some(context), Some(_)) if !self.stops.contains(&Route::Collection) => {
                    (Route::Collection, Some(context.clone()), Vec::new())
                }
                (None, Some(_))
                    if !want.lineup.upcoming.is_empty() && !self.stops.contains(&Route::List) =>
                {
                    (
                        Route::List,
                        None,
                        want.lineup
                            .upcoming
                            .iter()
                            .map(|track| QueuedTrack::new(track.id.clone(), false))
                            .collect(),
                    )
                }
                _ => (Route::Uri, None, Vec::new()),
            };
            let connect = route != Route::Uri;
            want.ask(route);
            self.begin();
            if connect && let Some(track) = track {
                log::debug!(
                    "soloist: starting {uri} in {context:?} with {} upcoming",
                    upcoming.len()
                );
                let preserve_queue = !upcoming.is_empty();
                let state = Snapshot {
                    context,
                    track: Some(track),
                    upcoming,
                    position: at,
                    playing: true,
                    shuffle: Some(Shuffle::Off),
                    repeat: Some(self.repeat),
                    ..Default::default()
                };
                self.write = Some((
                    self.serial,
                    Write::Start(Start {
                        state: Arc::new(state),
                        preserve_queue,
                        restart: true,
                    }),
                ));
            } else {
                self.command(Sent::Start, json!({"command": "play", "uri": uri}));
            }
            if self.jam
                && let Some(want) = &mut self.want
            {
                want.hold();
            }
        }
        self.emit(PlaybackEvent::Loading { id: Some(id), at });
    }

    /// Soloist or Spotify took the request for the wanted track, so the next track Soloist
    /// reports is it. One reported in the meantime is taken now.
    fn answered(&mut self) {
        let Some(Want {
            stage:
                Stage::Asked {
                    answered,
                    stopped,
                    route,
                },
            ..
        }) = &mut self.want
        else {
            return;
        };
        *answered = true;
        if *stopped {
            return self.stalled();
        }
        if !matches!(route, Route::Jump { .. })
            && self.fresh
            && let Some(heard) = self.heard.clone()
        {
            self.start(heard);
        }
    }

    /// Forgets what Soloist reported about the track before the one just asked for.
    fn begin(&mut self) {
        self.forget_queue();
        self.asked_at = Some(Instant::now());
        self.fresh = false;
        self.overheard = false;
    }

    /// Starts fresh when playback changes, invalidating Connect writes for the outgoing track.
    fn forget_queue(&mut self) {
        self.queue = None;
        self.bindings.clear();
        self.reading = false;
        self.suspect = None;
        self.requeued = None;
        self.write = None;
        self.serial += 1;
    }

    /// Asks Soloist for the wanted track by its uri, in place of a Connect start that Spotify
    /// turned down or that played nothing. Soloist's next songs are put in Sonora's order once it
    /// plays, unless a reorder of this song was already refused, since retrying it would restart
    /// the song over and over while Connect stays down.
    fn by_uri(&mut self) {
        // an inactive Soloist only names the song it played last, which is no start even when it is
        // the very song asked for
        let restored = !self.active;
        let Some(want) = self.want.as_mut().filter(|want| match want.stage {
            Stage::Asked { .. } => true,
            Stage::Started { .. } => restored,
            Stage::Held => false,
        }) else {
            return;
        };
        if want.started() && !want.playing {
            want.hold();
            let (id, at) = (Some(want.id.clone()), want.at);
            return self.emit(PlaybackEvent::Paused { id, at });
        }
        want.within = None;
        want.ask(Route::Uri);
        let uri = want.uri.clone();
        let tried = self.requeued.take();
        self.begin();
        self.requeued = tried;
        if self.ready {
            self.command(Sent::Start, json!({"command": "play", "uri": uri}));
        }
    }

    /// Soloist stopped while a Connect start of the wanted track was under way, as a build
    /// that cannot play that start does at once. It counts once Spotify took the start.
    fn stopped(&mut self) {
        if !self.active {
            return;
        }
        let Some(Want {
            stage:
                Stage::Asked {
                    answered,
                    route: Route::Collection | Route::List,
                    stopped,
                },
            ..
        }) = &mut self.want
        else {
            return;
        };
        *stopped = true;
        if *answered {
            self.stalled();
        }
    }

    /// A Connect start Spotify took ended with Soloist stopped. The song is asked for by its uri,
    /// starts of that kind go by uri for the rest of the connection, and the caller learns of it
    /// through `stalled`.
    fn stalled(&mut self) {
        let Some(Want {
            stage: Stage::Asked { route, .. },
            ..
        }) = &self.want
        else {
            return;
        };
        let route = route.clone();
        log::warn!(
            "soloist: stopped as soon as spotify started the song ({route:?}), asking by its uri"
        );
        if !self.stops.contains(&route) {
            self.stops.push(route);
        }
        self.stalled = true;
        self.by_uri();
    }

    /// The request for the wanted track was refused, so the track cannot play.
    fn refused(&mut self) {
        if let Some(want) = self
            .want
            .take_if(|want| matches!(want.stage, Stage::Asked { .. }))
        {
            self.emit(PlaybackEvent::Unavailable {
                id: Some(want.id),
                cause: Unplayable::Failed,
            });
        }
    }

    fn signed_in(&mut self, signed_in: bool) {
        if !signed_in {
            let was = self.ready;
            self.lost();
            if was {
                log::warn!("soloist: signed out");
            }
            return;
        }
        if self.ready {
            return;
        }
        self.ready = true;
        self.show_options();
        self.show_volume();
        if self.want.as_ref().is_some_and(|want| want.playing) {
            self.ask();
        }
    }

    fn context_of(&mut self, context: &Value) {
        if let Some(uri) = context["uri"].as_str() {
            // another app started something new, which is no edit of the queue
            if self.context.as_deref() != Some(uri) {
                self.suspect = None;
            }
            self.context = Some(uri.to_owned());
        }
    }

    /// Reads a song Soloist reports. `changed` marks a report that Soloist moved to it, rather
    /// than a snapshot repeating it.
    fn track(&mut self, item: &Value, uid: Option<&str>, changed: bool) {
        let Some(mut heard) = Heard::read(item, uid, self.context.clone()) else {
            return;
        };
        // the last position report belongs to the song before, so the new one reads as unknown
        // until Soloist reports where it is
        let moved = self.heard.as_ref().is_some_and(|before| {
            before.uri != heard.uri
                || changed
                    && before
                        .uid
                        .as_ref()
                        .zip(heard.uid.as_ref())
                        .is_some_and(|(a, b)| a != b)
        });
        let before = self.heard_at();
        let changed_context = self
            .heard
            .as_ref()
            .and_then(|before| before.context.as_ref())
            .zip(heard.context.as_ref())
            .is_some_and(|(before, now)| before != now);
        if moved {
            self.anchor = None;
            self.suspect = None;
        } else if heard.uid.is_none() {
            heard.uid = self.heard.as_ref().and_then(|before| before.uid.clone());
        }
        self.heard = Some(heard.clone());
        self.fresh |= changed;
        let Some(want) = &self.want else {
            // Sonora plays nothing of its own, so a song another app starts is taken over
            if changed && self.active && self.drift.is_none() && self.status != Status::Paused {
                self.hand(heard);
            }
            return;
        };
        match &want.stage {
            Stage::Held => {
                if changed && self.active {
                    self.hand(heard);
                }
            }
            Stage::Asked {
                route: Route::Jump { uid, unique_uri },
                ..
            } => {
                let target = heard.uid.as_ref().map_or(*unique_uri, |heard| heard == uid);
                if heard.uri == want.uri && target {
                    self.start(heard);
                }
            }
            Stage::Asked { answered, .. } if heard.uri == want.uri || *answered => {
                self.start(heard)
            }
            Stage::Asked { .. } => {}
            Stage::Started { uri: ours } if *ours == heard.uri && !moved => {}
            Stage::Started { .. } => self.moved_on(heard, before, changed_context),
        }
    }

    /// Follows Soloist from the started song to `heard`, another one. `before` is where the
    /// started song was last heard, and `changed_context` says Soloist plays from another album,
    /// playlist or list of songs now.
    fn moved_on(&mut self, heard: Heard, before: Option<Duration>, changed_context: bool) {
        let Some(want) = self.want.as_ref().filter(|want| want.started()) else {
            return;
        };
        let selected = (!changed_context && heard.context.is_some())
            .then(|| self.selected_occurrence(want, &heard))
            .flatten();
        let next = want.lineup.upcoming.first();
        // another occurrence of the next song than the one bound to it is not what plays next
        let follows = self.follows(want, &heard.uri)
            && selected
                .as_ref()
                .is_none_or(|uid| next.is_some_and(|next| next.uid == *uid))
            && heard.uid.as_ref().is_none_or(|uid| {
                next.and_then(|next| self.bindings.get(&next.uid))
                    .is_none_or(|bound| bound == uid)
            });
        let slack = if follows && want.playing && !changed_context {
            SEGUE_SLACK
        } else {
            END_SLACK
        };
        let near_end = before.is_some_and(|at| want.near_end(at, slack));
        let command = match (near_end, follows, selected.as_ref()) {
            (true, true, _) => None,
            (true, false, _) => {
                self.command(Sent::Other, json!({"command": "pause"}));
                return self.ended();
            }
            (false, true, _) if !changed_context => Some(Command::Next),
            (false, _, Some(uid)) => Some(Command::SelectQueue(uid.clone())),
            _ => return self.hand(heard),
        };
        self.drift = Some(Drift {
            uri: heard.uri,
            selected,
            duration: heard.duration,
            until: Instant::now() + SEGUE_GRACE,
        });
        if let Some(command) = command {
            self.forget_queue();
            self.want = None;
            self.seeking = false;
            self.emit(PlaybackEvent::Commanded(command));
        } else {
            self.ended();
        }
    }

    /// Maps a same-context Spotify jump to the existing Sonora occurrence.
    fn selected_occurrence(&self, want: &Want, heard: &Heard) -> Option<String> {
        let id = heard.uri.strip_prefix(TRACK_PREFIX)?;
        if let Some(uid) = &heard.uid
            && let Some((local, _, _)) = self
                .mapped_queue(want)
                .find(|(local, entry, _)| local.id == id && entry.uid.as_ref() == Some(uid))
            && !local.uid.is_empty()
        {
            return Some(local.uid.clone());
        }
        // a report naming another occurrence than the one bound to the local song is no match
        want.unique_occurrence(id)
            .filter(|local| !local.uid.is_empty())
            .filter(|local| {
                heard.uid.as_ref().is_none_or(|uid| {
                    self.bindings
                        .get(&local.uid)
                        .is_none_or(|bound| bound == uid)
                })
            })
            .map(|local| local.uid.clone())
    }

    /// Pairs occurrences outward from the current song while both orders agree.
    fn mapped_queue<'a>(
        &'a self,
        want: &'a Want,
    ) -> impl Iterator<Item = (&'a QueuedTrack, &'a Queued, bool)> {
        matched(want.lineup.upcoming.iter(), self.queue.iter().flatten())
            .map(|(local, entry)| (local, entry, true))
            .chain(
                matched(want.lineup.previous.iter().rev(), self.played.iter())
                    .map(|(local, entry)| (local, entry, false)),
            )
            .filter(|(local, entry, _)| {
                self.bindings
                    .get(&local.uid)
                    .is_some_and(|uid| entry.uid.as_ref() == Some(uid))
            })
    }

    /// Takes the song Soloist reported as the wanted track.
    fn start(&mut self, heard: Heard) {
        let Some(want) = &mut self.want else {
            return;
        };
        // a jump to the song that already plays, sent or not, has nothing left to do
        if want.jumping() {
            self.write = None;
            self.serial += 1;
        }
        want.stage = Stage::Started { uri: heard.uri };
        want.duration = heard.duration;
        let (id, at, playing) = (Some(want.id.clone()), want.at, want.playing);
        if let Some(duration) = heard.duration {
            self.emit(PlaybackEvent::Length {
                id: id.clone(),
                duration,
            });
        }
        if at >= START_SEEK {
            self.seek_remote(at);
        }
        self.read();
        match playing {
            true if self.status == Status::Playing => {
                self.emit(PlaybackEvent::Playing { id, at });
            }
            true => {}
            false => self.command(Sent::Other, json!({"command": "pause"})),
        }
    }

    /// Hands Sonora the song another app started on Soloist, with the album or playlist it plays
    /// from, so Sonora's queue takes it over. It plays on meanwhile and is kept once the queue
    /// loads it.
    fn hand(&mut self, heard: Heard) {
        let Some(track) = heard.uri.strip_prefix(TRACK_PREFIX) else {
            // an episode or an ad has no place in Sonora's queue
            return self.ended();
        };
        log::debug!("soloist: another app started {}", heard.uri);
        let context = self
            .context
            .as_deref()
            .and_then(|uri| self.bridge.collection(uri));
        let state = Snapshot {
            context,
            track: Some(QueuedTrack::new(track.to_owned(), false)),
            position: self.heard_at().unwrap_or_default(),
            playing: matches!(self.status, Status::Playing | Status::Buffering),
            stamp: Some(SystemTime::now()),
            ..Default::default()
        };
        self.seeking = false;
        self.want = None;
        self.drift = Some(Drift {
            uri: heard.uri,
            selected: None,
            duration: heard.duration,
            until: Instant::now() + HANDOVER_GRACE,
        });
        self.emit(PlaybackEvent::Commanded(Command::Start(Start {
            state: Arc::new(state),
            restart: true,
            ..Default::default()
        })));
    }

    fn status(&mut self, status: &Value) {
        let Some(status) = Status::of(status) else {
            return;
        };
        let before = std::mem::replace(&mut self.status, status);
        if before == status {
            return;
        }
        if status == Status::Idle {
            self.stopped();
        }
        // another app started or resumed a song on Soloist while Sonora plays nothing of its own
        if self.want.is_none()
            && status == Status::Playing
            && self.active
            && self.drift.is_none()
            && let Some(heard) = self.heard.clone()
        {
            return self.hand(heard);
        }
        let heard = self.heard_at();
        let Some(want) = self.want.as_mut().filter(|want| want.started()) else {
            return;
        };
        let at = heard.unwrap_or(want.at);
        let id = Some(want.id.clone());
        match status {
            Status::Playing => {
                want.playing = true;
                self.emit(PlaybackEvent::Playing { id, at });
            }
            Status::Paused if want.playing && want.near_end(at, END_SLACK) => self.ended(),
            Status::Paused => {
                want.playing = false;
                self.emit(PlaybackEvent::Paused { id, at });
            }
            Status::Idle if want.playing => self.ended(),
            Status::Idle | Status::Buffering => {}
        }
    }

    fn position(&mut self, position: &Value) {
        let before = self.heard_at();
        let Some(at) = self.anchor_at(position) else {
            return;
        };
        let seeking = std::mem::take(&mut self.seeking);
        let Some(want) = self.want.as_mut().filter(|want| want.started()) else {
            return;
        };
        // a repeating Soloist starts the song or its single-song context over by itself, which
        // ends it for Sonora's queue, and it plays on if the queue picks the same song again
        let wrapped = !seeking
            && want.playing
            && self.repeat != Repeat::Off
            && at < END_SLACK
            && before.is_some_and(|before| want.near_end(before, END_SLACK));
        if wrapped && let Stage::Started { uri } = &want.stage {
            self.drift = Some(Drift {
                uri: uri.clone(),
                selected: None,
                duration: want.duration,
                until: Instant::now() + SEGUE_GRACE,
            });
            return self.ended();
        }
        want.at = at;
        let id = Some(want.id.clone());
        match seeking {
            true => self.emit(PlaybackEvent::Seeked { id, at }),
            false => self.emit(PlaybackEvent::Position { id, at }),
        }
    }

    /// Takes Soloist's position report as the anchor the position between reports is reckoned
    /// from, and answers where it puts the song now.
    fn anchor_at(&mut self, position: &Value) -> Option<Duration> {
        let millis = position["position_ms"].as_u64()?;
        let speed = position["speed"].as_f64().unwrap_or(1.0);
        let mut at = Duration::from_millis(millis);
        // carry the report forward to now when its timestamp reads as this machine's Unix time
        if let Some(stamp) = position["timestamp_ms"].as_u64() {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            let since = now.saturating_sub(Duration::from_millis(stamp));
            if since < CLOCK_TRUST {
                at += since.mul_f64(speed.max(0.0));
            }
        }
        self.anchor = Some(Anchor {
            position: at,
            at: Instant::now(),
            speed,
        });
        Some(at)
    }

    /// Reads how Soloist shuffles and repeats. A change Sonora did not ask for came from another
    /// app, and Sonora's queue takes it over. Soloist never shuffles itself, since Sonora hands it
    /// the queue in Sonora's own order, so shuffle switched on there switches Sonora's on and goes
    /// back off on Soloist.
    fn options(&mut self, options: &Value) {
        let Some(options) = Options::read(options) else {
            return;
        };
        self.options = Some(options);
        let Options { shuffle, repeat } = options;
        let arranging = self.sent.contains(&Sent::Option);
        if !self.ready || arranging {
            return;
        }
        if shuffle {
            log::debug!("soloist: another app switched shuffle on");
            self.emit(PlaybackEvent::Commanded(Command::Shuffle(Shuffle::On)));
        }
        if repeat != self.repeat {
            log::debug!("soloist: another app switched repeat to {repeat:?}");
            self.repeat = repeat;
            self.emit(PlaybackEvent::Commanded(Command::Repeat(repeat)));
        }
        self.show_options();
    }

    /// Has Soloist repeat as Sonora's queue does, so the other apps show it, and keeps its own
    /// shuffle off.
    fn show_options(&mut self) {
        let shown = Options {
            shuffle: false,
            repeat: self.repeat,
        };
        if !self.ready || self.jam || self.options == Some(shown) {
            return;
        }
        let Options { shuffle, repeat } = shown;
        if self
            .options
            .is_none_or(|options| options.shuffle != shuffle)
        {
            self.option("set_shuffle", shuffle);
        }
        if self.options.is_none_or(|options| options.repeat != repeat) {
            self.repeat_remote(repeat);
        }
        self.options = Some(shown);
    }

    /// Repeat takes two commands, sent in the order Spotify documents.
    fn repeat_remote(&mut self, repeat: Repeat) {
        let (disable, other) = match repeat {
            Repeat::Off | Repeat::All => ("set_repeat_track", "set_repeat_context"),
            Repeat::One => ("set_repeat_context", "set_repeat_track"),
        };
        self.option(disable, false);
        self.option(other, repeat != Repeat::Off);
    }

    fn option(&mut self, command: &str, enabled: bool) {
        self.command(
            Sent::Option,
            json!({"command": command, "enabled": enabled}),
        );
    }

    /// Uses full queue reads and waits for a second observation before adopting a remote edit.
    fn queued(&mut self, previous: &Value, upcoming: &Value) {
        let Some(upcoming) = upcoming.as_array() else {
            return;
        };
        if !std::mem::take(&mut self.reading) {
            return self.read();
        }
        self.played = entries(previous.as_array().map_or(&[], Vec::as_slice))
            .filter(|entry| entry.id().is_some())
            .collect();
        let mut next: Vec<_> = entries(upcoming)
            .filter(|entry| entry.source != Source::Autoplay)
            .collect();
        let loose = self.loose();
        // Soloist reports what Sonora set through Connect as queued by hand, even when Sonora
        // took it from the playing collection. A queue that still lines up with Sonora's own
        // keeps Sonora's provenance instead of passing that mark on.
        let lining_up = self
            .want
            .as_ref()
            .filter(|want| want.started())
            .is_some_and(|want| lined_up(want, &next, self.repeat, &self.bindings));
        if lining_up && let Some(want) = &self.want {
            for (entry, track) in next.iter_mut().zip(&want.lineup.upcoming) {
                entry.source = match track.queued {
                    true => Source::Queue,
                    false => Source::Context,
                };
            }
            // A published queue can come back with fresh occurrence IDs for the same lined-up
            // tracks, so replace a binding whose old ID is gone from the report.
            for (entry, track) in next.iter().zip(&want.lineup.upcoming) {
                let Some(uid) = &entry.uid else {
                    continue;
                };
                if track.uid.is_empty() || self.bindings.get(&track.uid) == Some(uid) {
                    continue;
                }
                if self
                    .bindings
                    .get(&track.uid)
                    .is_some_and(|bound| next.iter().any(|other| other.uid.as_ref() == Some(bound)))
                    || self.bindings.values().any(|bound| bound == uid)
                {
                    continue;
                }
                self.bindings.insert(track.uid.clone(), uid.clone());
            }
        }
        let under = self.heard.as_ref().map(|heard| heard.uri.clone());
        let same = under == self.queue_under;
        let listed: Vec<String> = next.iter().map(|entry| entry.uri.clone()).collect();
        let edited = same
            && self
                .queue
                .as_ref()
                .is_some_and(|before| self.edited(before, &next));
        if let Some(want) = self.want.as_mut().filter(|want| want.started()) {
            bind(
                &mut self.bindings,
                loose,
                matched(want.lineup.upcoming.iter(), next.iter()).chain(matched(
                    want.lineup.previous.iter().rev(),
                    self.played.iter(),
                )),
            );
            want.settled |= lined_up(want, &next, self.repeat, &self.bindings);
        }
        // bound ids, taken after this read bound its own, tell apart two orders of the same
        // copies of a song, and the manual queue mark two edits of the same songs
        let by_hand = |entry: &Queued| !loose && entry.by_hand();
        let order: Vec<String> = next
            .iter()
            .map(|entry| {
                let mark = if by_hand(entry) { " queued" } else { "" };
                match &entry.uid {
                    Some(uid) if self.bindings.values().any(|bound| bound == uid) => {
                        format!("{} {uid}{mark}", entry.uri)
                    }
                    _ => format!("{}{mark}", entry.uri),
                }
            })
            .collect();
        let suspect = self
            .suspect
            .take()
            .filter(|(suspect, _)| same && *suspect == order);
        if self.reordered.as_ref() == Some(&listed) {
            self.reordered = None;
        }
        self.queue = Some(next);
        self.queue_under = under;
        match suspect {
            Some((_, since)) if since.elapsed() >= EDIT_SETTLE => self.adopt(),
            // a later tick reads it again
            Some(suspect) => self.suspect = Some(suspect),
            None if edited => self.suspect = Some((order, Instant::now())),
            None => self.requeue(),
        }
    }

    /// Checks whether a change while the same track plays is an edit from another app.
    fn edited(&self, before: &[Queued], next: &[Queued]) -> bool {
        let Some(want) = self
            .want
            .as_ref()
            .filter(|want| want.started() && want.settled)
        else {
            return false;
        };
        let loose = self.loose();
        let by_hand = |entry: &Queued| !loose && entry.by_hand();
        let bound = |entry: &Queued| {
            entry
                .uid
                .as_ref()
                .is_some_and(|uid| self.bindings.values().any(|bound| bound == uid))
        };
        // two copies of a song that trade places keep their uris, so their bound ids tell
        let same = before.iter().zip(next).all(|(a, b)| {
            a.uri == b.uri && by_hand(a) == by_hand(b) && (a.uid == b.uid || !bound(a) && !bound(b))
        });
        // A repeating collection adds only its own songs at the end.
        let tail = |count| {
            next.get(count..).is_some_and(|extra| {
                extra
                    .iter()
                    .all(|entry| loose || entry.source == Source::Context)
            })
        };
        let repeated = same && next.len() > before.len() && tail(before.len());
        let ours = !want.lineup.upcoming.is_empty()
            && tail(want.lineup.upcoming.len())
            && next
                .iter()
                .zip(&want.lineup.upcoming)
                .all(|(entry, track)| {
                    entry.id() == Some(&track.id)
                        && by_hand(entry) == (!loose && track.queued)
                        && self.bindings.get(&track.uid).is_none_or(|uid| {
                            entry.uid.as_ref() == Some(uid)
                                || !next.iter().any(|entry| entry.uid.as_ref() == Some(uid))
                        })
                });
        let late = self
            .reordered
            .as_ref()
            .is_some_and(|sent| next.iter().map(|entry| &entry.uri).eq(sent));
        !(same && next.len() == before.len() || repeated || ours || late)
    }

    /// Hands Sonora's queue the order another app gave Soloist's, each song as the entry Sonora's
    /// queue already has for it, and stops pushing Sonora's order back until the queue took it.
    fn adopt(&mut self) {
        let (Some(want), Some(next)) = (&self.want, &self.queue) else {
            return;
        };
        let loose = self.loose();
        let mut held = want.lineup.upcoming.clone();
        let mut upcoming = Vec::new();
        for entry in next {
            let Some(id) = entry.id() else {
                continue;
            };
            let queued = entry.by_hand();
            // A manual entry needs a manual match unless Soloist marks every song as queued.
            let kept = held
                .iter()
                .position(|track| {
                    track.id == id
                        && entry
                            .uid
                            .as_ref()
                            .is_some_and(|uid| self.bindings.get(&track.uid) == Some(uid))
                })
                .or_else(|| {
                    held.iter()
                        .position(|track| track.id == id && track.queued == queued)
                })
                .or_else(|| {
                    (!queued || loose)
                        .then(|| held.iter().position(|track| track.id == id))
                        .flatten()
                });
            match kept {
                Some(at) => upcoming.push(held.remove(at)),
                None if queued => upcoming.push(QueuedTrack::new(id.to_owned(), true)),
                // The remainder belongs to Soloist's collection or repeat tail.
                None => break,
            }
        }
        log::debug!(
            "soloist: another app reordered the next {} songs",
            upcoming.len()
        );
        // a correction of the order before is moot, and its failure must not restart the song
        self.write = None;
        self.serial += 1;
        self.requeued = Some(true);
        self.emit(PlaybackEvent::Commanded(Command::SetQueue { upcoming }));
    }

    /// Whether Soloist started by URI and marks every upcoming song as queued by hand.
    fn loose(&self) -> bool {
        self.context
            .as_deref()
            .is_none_or(|uri| uri.is_empty() || uri.starts_with(TRACK_PREFIX))
    }

    /// Asks Soloist for its whole queue, unless a read is under way or Soloist plays nothing of
    /// Sonora's. A query answers with its report alone, without a command result.
    fn read(&mut self) {
        if self.reading || !self.ready || !self.active || self.want.is_none() {
            return;
        }
        self.reading = true;
        self.outbox
            .push(json!({"type": "command", "command": "get_queue", "limit": 0}));
    }

    /// Puts Soloist's next songs in Sonora's order when they differ, keeping the entries
    /// Soloist has for them.
    fn requeue(&mut self) {
        let Some(queue) = &self.queue else {
            return self.read();
        };
        if self.queue_under.as_deref() != self.heard.as_ref().map(|heard| heard.uri.as_str()) {
            return self.read();
        }
        let Some(want) = self.want.as_ref().filter(|want| want.started()) else {
            return;
        };
        if !self.ready
            || !self.active
            || self.drift.is_some()
            || self.reading
            || self.suspect.is_some()
            || !matches!(self.status, Status::Playing | Status::Paused)
            || self
                .heard_at()
                .is_none_or(|at| want.near_end(at, REQUEUE_MARGIN))
        {
            return;
        }
        let upcoming = !lined_up(want, queue, self.repeat, &self.bindings);
        let played = &self.played;
        let past = &want.lineup.previous;
        let history = !past.is_empty()
            && (played.len().min(RECENT_QUEUE_LIMIT) != past.len().min(RECENT_QUEUE_LIMIT)
                || matched(past.iter().rev(), played.iter()).count() != past.len());
        if !upcoming && (!history || queue.len() > UPCOMING_QUEUE_LIMIT)
            || self.requeued == Some(true)
            || self.requeued == Some(false) && !upcoming
        {
            return;
        }

        let mut previous = if history {
            rebind(
                past.iter().rev(),
                played.iter().collect(),
                true,
                &self.bindings,
            )
        } else {
            played.iter().take(RECENT_QUEUE_LIMIT).cloned().collect()
        };
        previous.reverse();
        let mut next = if upcoming {
            rebind(
                want.lineup.upcoming.iter(),
                queue.iter().collect(),
                self.loose(),
                &self.bindings,
            )
        } else {
            queue.to_vec()
        };
        next.truncate(UPCOMING_QUEUE_LIMIT);
        log::debug!(
            "soloist: publishing {} previous and {} upcoming tracks",
            previous.len(),
            next.len()
        );
        self.reordered = Some(next.iter().map(|entry| entry.uri.clone()).collect());
        self.requeued = Some(upcoming);
        self.serial += 1;
        self.write = Some((self.serial, Write::Queue { previous, next }));
    }

    /// A refused reorder starts the song again where it is, with the new order behind it.
    fn requeued(&mut self, result: anyhow::Result<()>) {
        let Err(error) = result else {
            return;
        };
        log::warn!("soloist: cannot synchronize the queue: {error:#}");
        if self.requeued != Some(true) {
            return;
        }
        let heard = self.heard_at();
        let Some(want) = self.want.as_mut().filter(|want| want.started()) else {
            return;
        };
        if let Some(heard) = heard {
            want.at = heard;
        }
        want.stage = Stage::Held;
        want.within = None;
        if want.playing {
            // a start forgets the reorder, which would be tried and refused again after it
            let tried = self.requeued.take();
            self.ask();
            self.requeued = tried;
        }
    }

    /// Whether Sonora's queue plays `uri` after `want`. Only the first song lined up counts, since
    /// a queue that starts over or repeats the song picks it in Sonora alone.
    fn follows(&self, want: &Want, uri: &str) -> bool {
        self.repeat != Repeat::One
            && want
                .lineup
                .upcoming
                .first()
                .is_some_and(|next| uri.strip_prefix(TRACK_PREFIX) == Some(next.id.as_str()))
    }

    /// Hands the wanted track back as played out, so Sonora's queue picks the next one.
    fn ended(&mut self) {
        self.seeking = false;
        if let Some(want) = self.want.take() {
            self.emit(PlaybackEvent::Ended { id: Some(want.id) });
        }
    }

    /// Where Soloist is now, reckoned from its last report.
    fn heard_at(&self) -> Option<Duration> {
        let anchor = self.anchor?;
        let speed = match self.status {
            Status::Playing => anchor.speed.max(0.0),
            _ => 0.0,
        };
        Some(anchor.position + anchor.at.elapsed().mul_f64(speed))
    }

    fn seek_remote(&mut self, at: Duration) {
        self.command(
            Sent::Other,
            json!({"command": "seek", "position_ms": at.as_millis() as u64}),
        );
    }

    fn show_volume(&mut self) {
        self.command(
            Sent::Other,
            json!({"command": "set_volume", "volume": self.volume}),
        );
    }

    fn command(&mut self, kind: Sent, mut command: Value) {
        command["type"] = json!("command");
        log::debug!("soloist: asking {command}");
        self.sent.push_back(kind);
        self.outbox.push(command);
    }

    fn emit(&self, event: PlaybackEvent) {
        self.events.send(event).ok();
    }
}

/// Keeps each reported UID at most once, matching occurrences in the supplied playback order.
fn rebind<'a>(
    tracks: impl Iterator<Item = &'a QueuedTrack>,
    mut listed: Vec<&Queued>,
    loose: bool,
    bindings: &HashMap<String, String>,
) -> Vec<Queued> {
    tracks
        .map(|track| {
            let uri = format!("{TRACK_PREFIX}{}", track.id);
            let expected = bindings.get(&track.uid);
            let fits = |entry: &Queued| loose || track.queued || !entry.by_hand();
            listed
                .iter()
                .position(|entry| {
                    entry.uri == uri
                        && fits(entry)
                        && expected.is_some_and(|uid| entry.uid.as_ref() == Some(uid))
                })
                .or_else(|| {
                    listed.iter().position(|entry| {
                        entry.uri == uri
                            && fits(entry)
                            && entry
                                .uid
                                .as_ref()
                                .is_none_or(|uid| !bindings.values().any(|bound| bound == uid))
                    })
                })
                .map_or_else(
                    || Queued {
                        uri: uri.clone(),
                        uid: None,
                        source: Source::Context,
                    },
                    |at| listed.remove(at).clone(),
                )
        })
        .collect()
}

/// Checks the queue order, allowing the tail of a longer or repeating collection.
fn lined_up(
    want: &Want,
    next: &[Queued],
    repeat: Repeat,
    bindings: &HashMap<String, String>,
) -> bool {
    let count = want.lineup.upcoming.len();
    let allow_tail = want.within.is_some() || repeat == Repeat::All;
    next.get(..count).is_some_and(|prefix| {
        (allow_tail || next.len() == count)
            && prefix
                .iter()
                .zip(&want.lineup.upcoming)
                .all(|(entry, track)| {
                    entry.id() == Some(&track.id)
                        && bindings.get(&track.uid).is_none_or(|uid| {
                            entry.uid.as_ref() == Some(uid)
                                || !next.iter().any(|entry| entry.uid.as_ref() == Some(uid))
                        })
                })
    })
}

/// Remembers the first pairing of each occurrence until the sounding track changes. Unless
/// `loose`, a song Sonora plays from its collection is never bound to a copy queued by hand.
fn bind<'a>(
    bindings: &mut HashMap<String, String>,
    loose: bool,
    pairs: impl Iterator<Item = (&'a QueuedTrack, &'a Queued)>,
) {
    for (local, entry) in pairs {
        if let Some(uid) = &entry.uid
            && !local.uid.is_empty()
            && (loose || local.queued || !entry.by_hand())
            && !bindings.contains_key(&local.uid)
            && !bindings.values().any(|bound| bound == uid)
        {
            bindings.insert(local.uid.clone(), uid.clone());
        }
    }
}

/// Binds Sonora and Spotify entries up to the first difference in order.
fn matched<'a>(
    local: impl Iterator<Item = &'a QueuedTrack>,
    remote: impl Iterator<Item = &'a Queued>,
) -> impl Iterator<Item = (&'a QueuedTrack, &'a Queued)> {
    local
        .zip(remote)
        .take_while(|(local, entry)| entry.id() == Some(&local.id))
}

/// Reads the track entries of a queue report, leaving out hidden markers such as the delimiter
/// Spotify places after the last song and other non-track placeholders.
fn entries(list: &[Value]) -> impl Iterator<Item = Queued> + '_ {
    list.iter().filter_map(|entry| {
        let uri = entry["item"]["uri"].as_str()?;
        if !uri.starts_with(TRACK_PREFIX) {
            return None;
        }
        let uid = entry["uid"]
            .as_str()
            .filter(|uid| !uid.is_empty() && *uid != uri);
        let source = match entry["source"].as_str() {
            Some("context") => Source::Context,
            Some("queue") => Source::Queue,
            Some("autoplay") => Source::Autoplay,
            _ => Source::Other,
        };
        Some(Queued {
            uid: uid.map(str::to_owned),
            uri: uri.to_owned(),
            source,
        })
    })
}

impl Heard {
    /// Reads the track and duration from a Soloist playback report, `None` when it names no song.
    fn read(item: &Value, uid: Option<&str>, context: Option<String>) -> Option<Self> {
        let uri = item["uri"]
            .as_str()
            .filter(|uri| !uri.is_empty() && *uri != NO_SONG)?
            .to_owned();
        let duration = item["decorations"]["playback"]["duration_ms"]
            .as_u64()
            .map(Duration::from_millis);
        let uid = uid
            .or_else(|| item["uid"].as_str())
            .filter(|uid| !uid.is_empty() && *uid != uri)
            .map(str::to_owned);
        Some(Self {
            uri,
            uid,
            context,
            duration,
        })
    }
}

impl Want {
    /// Finds a song only when it has one occurrence in the local queue window.
    fn unique_occurrence(&self, id: &str) -> Option<&QueuedTrack> {
        let mut matches = self
            .lineup
            .previous
            .iter()
            .chain(&self.lineup.upcoming)
            .filter(|entry| entry.id == id);
        matches.next().filter(|_| matches.next().is_none())
    }

    fn jumping(&self) -> bool {
        matches!(
            self.stage,
            Stage::Asked {
                route: Route::Jump { .. },
                ..
            }
        )
    }

    fn ask(&mut self, route: Route) {
        self.stage = Stage::Asked {
            answered: false,
            route,
            stopped: false,
        };
        self.settled = false;
    }

    /// Keeps the track paused here until it is played again.
    fn hold(&mut self) {
        self.stage = Stage::Held;
        self.playing = false;
    }

    fn started(&self) -> bool {
        matches!(self.stage, Stage::Started { .. })
    }

    fn near_end(&self, at: Duration, slack: Duration) -> bool {
        self.duration
            .is_some_and(|duration| duration.saturating_sub(at) <= slack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    /// A Connect bridge for replaying local Soloist messages without Spotify.
    struct ReplayBridge;

    impl Bridge for ReplayBridge {
        fn write(&self, _: String, _: Write) -> BoxFuture<'static, anyhow::Result<()>> {
            panic!("replay does not send Connect commands");
        }

        fn collection(&self, _: &str) -> Option<Collection> {
            None
        }

        fn jam(&self) -> watch::Receiver<bool> {
            watch::channel(false).1
        }

        fn jam_controls(&self) -> UnboundedReceiver<Command> {
            unbounded_channel().1
        }
    }

    /// What a replayed report made Soloist's desk tell Sonora's queue.
    #[derive(Debug, PartialEq, Eq)]
    enum Outcome {
        Ended,
        Next,
        HandedOver,
    }

    impl Outcome {
        fn of(event: PlaybackEvent) -> Self {
            match event {
                PlaybackEvent::Ended { .. } => Self::Ended,
                PlaybackEvent::Commanded(Command::Next) => Self::Next,
                PlaybackEvent::Commanded(Command::Start(_)) => Self::HandedOver,
                event => panic!("unexpected {event:?}"),
            }
        }
    }

    /// A desk playing `current` inside `playlist` at `position_ms` of its 69 seconds, with
    /// `lineup` after it.
    fn playing(
        current: &str,
        lineup: &[&str],
        position_ms: u64,
    ) -> (Desk, tokio::sync::mpsc::UnboundedReceiver<PlaybackEvent>) {
        let (events, mut received) = unbounded_channel();
        let mut desk = Desk::new(events, Arc::new(ReplayBridge), 50);
        desk.ready = true;
        load(&mut desk, current, lineup);
        report(&mut desk, current, "playlist");
        desk.message(r#"{"type":"playback_changed","status":"playing"}"#);
        desk.message(
            &json!({"type": "position_sync", "position": {"position_ms": position_ms}}).to_string(),
        );
        while received.try_recv().is_ok() {}
        (desk, received)
    }

    fn load(desk: &mut Desk, current: &str, lineup: &[&str]) {
        load_at(desk, current, lineup, Duration::ZERO);
    }

    fn load_at(desk: &mut Desk, current: &str, lineup: &[&str], at: Duration) {
        desk.order(Order::Lineup(QueueWindow {
            upcoming: lineup
                .iter()
                .map(|id| QueuedTrack::new((*id).into(), false))
                .collect(),
            ..QueueWindow::default()
        }));
        desk.order(Order::Load {
            id: TrackId::Provider(current.to_owned()),
            at,
            playing: true,
        });
    }

    fn report(desk: &mut Desk, track: &str, context: &str) {
        report_occurrence(desk, track, context, None);
    }

    /// Reports a track change with the occurrence UID, when Soloist knows it.
    fn report_occurrence(desk: &mut Desk, track: &str, context: &str, uid: Option<&str>) {
        desk.message(
            &json!({"type": "context_changed", "is_active": true, "context": {"uri": context}})
                .to_string(),
        );
        desk.message(
            &json!({
                "type": "track_changed",
                "is_active": true,
                "uid": uid,
                "item": {
                    "uri": format!("spotify:track:{track}"),
                    "decorations": {"playback": {"duration_ms": 69_000}}
                }
            })
            .to_string(),
        );
    }

    /// The last event that tells Sonora's queue to move, skipping reports of where a song is.
    fn outcome(received: &mut tokio::sync::mpsc::UnboundedReceiver<PlaybackEvent>) -> Outcome {
        std::iter::from_fn(|| received.try_recv().ok())
            .filter(|event| {
                matches!(
                    event,
                    PlaybackEvent::Ended { .. } | PlaybackEvent::Commanded(_)
                )
            })
            .map(Outcome::of)
            .last()
            .expect("no event moved the queue")
    }

    /// A Jam moves between songs and reorders its queue without Sonora sending Soloist a thing,
    /// and the song it leaves playing goes on once Sonora's queue loads it.
    #[test]
    fn a_jam_plays_without_sonoras_queue() {
        let (mut desk, mut received) = playing("current", &["next"], 30_000);
        desk.set_jam(true);
        assert!(matches!(
            received.try_recv(),
            Ok(PlaybackEvent::Paused { .. })
        ));
        desk.outbox.clear();
        report(&mut desk, "guest-pick", "jam");
        desk.message(r#"{"type":"options_changed","options":{"shuffle":true,"repeat":"context"}}"#);
        desk.message(r#"{"type":"queue_changed","previous":[],"upcoming":[]}"#);
        desk.message(r#"{"type":"playback_changed","status":"idle"}"#);
        desk.message(r#"{"type":"playback_changed","status":"playing"}"#);
        desk.order(Order::Pause);
        desk.tick();
        assert!(desk.outbox.is_empty() && desk.write.is_none());

        desk.set_jam(false);
        desk.outbox.clear();
        while received.try_recv().is_ok() {}
        desk.order(Order::Pause);
        assert!(received.try_recv().is_err());
        load(&mut desk, "guest-pick", &["next"]);
        assert!(desk.outbox.is_empty() && desk.write.is_none());
        let events: Vec<_> = std::iter::from_fn(|| received.try_recv().ok()).collect();
        assert!(matches!(events.last(), Some(PlaybackEvent::Playing { .. })));
    }

    /// After its connection drops in a Jam, Soloist names the song only in a snapshot, and that
    /// song still plays on once the Jam ends.
    #[test]
    fn a_jam_song_plays_on_after_a_reconnect() {
        for active in [true, false] {
            let (mut desk, _received) = playing("current", &["next"], 30_000);
            desk.set_jam(true);
            report(&mut desk, "guest-pick", "jam");
            desk.lost();
            desk.message(r#"{"type":"auth_state","logged_in":true}"#);
            desk.message(
                &json!({
                    "type": "playback_state",
                    "is_active": active,
                    "status": "playing",
                    "item": {"uri": "spotify:track:guest-pick"},
                    "position": {"position_ms": 40_000}
                })
                .to_string(),
            );
            desk.set_jam(false);
            desk.outbox.clear();
            load_at(&mut desk, "guest-pick", &["next"], Duration::from_secs(40));
            assert_eq!(desk.write.is_none(), active);
            assert!(desk.outbox.is_empty());
        }
    }

    /// Soloist names no song for a moment as a Jam lets go of it. That neither ends the song nor
    /// restarts it, whether it comes ahead of the Jam's end, after it or once the queue has the
    /// song.
    #[test]
    fn a_moment_without_a_song_ends_nothing() {
        for moment in 0..3 {
            let (mut desk, mut received) = playing("current", &["next"], 30_000);
            desk.set_jam(true);
            report(&mut desk, "guest-pick", "jam");
            desk.message(r#"{"type":"position_sync","position":{"position_ms":40000}}"#);
            while received.try_recv().is_ok() {}
            for step in 0..3 {
                if step == moment {
                    desk.message(
                        &json!({"type": "track_changed", "item": {"uri": NO_SONG}}).to_string(),
                    );
                    report(&mut desk, "guest-pick", "jam");
                }
                match step {
                    0 => {
                        desk.set_jam(false);
                        desk.outbox.clear();
                    }
                    1 => load_at(&mut desk, "guest-pick", &["next"], Duration::from_secs(40)),
                    _ => {}
                }
            }
            assert!(desk.write.is_none() && desk.outbox.is_empty());
            assert!(desk.want.as_ref().is_some_and(Want::started));
            assert!(
                !std::iter::from_fn(|| received.try_recv().ok()).any(|event| matches!(
                    event,
                    PlaybackEvent::Ended { .. } | PlaybackEvent::Commanded(_)
                ))
            );
        }
    }

    /// Soloist restores the song it played last as it starts, and Spotify refuses to start that
    /// very song on a device it has not listed yet. It is asked for by its uri then.
    #[test]
    fn a_restored_song_is_not_a_started_one() {
        for playing in [true, false] {
            let (events, mut received) = unbounded_channel();
            let mut desk = Desk::new(events, Arc::new(ReplayBridge), 50);
            desk.ready = true;
            load(&mut desk, "current", &["next"]);
            let (serial, _) = desk.write.take().expect("a connect start");
            desk.message(r#"{"type":"track_changed","item":{"uri":"spotify:track:current"}}"#);
            desk.message(r#"{"type":"playback_changed","status":"paused"}"#);
            if !playing {
                desk.order(Order::Pause);
            }
            desk.outbox.clear();
            desk.written((serial, Written::Play(Err(anyhow::anyhow!("not found")))));
            let asked = desk
                .outbox
                .iter()
                .any(|command| command["uri"] == "spotify:track:current");
            assert_eq!(asked, playing);
            let last = std::iter::from_fn(|| received.try_recv().ok()).last();
            assert_eq!(matches!(last, Some(PlaybackEvent::Paused { .. })), !playing);
        }
    }

    /// Soloist takes a Jam's controls over its own socket, and none once the Jam is over, when
    /// Sonora's queue is in charge again.
    #[test]
    fn a_jam_is_controlled_through_soloist() {
        let (mut desk, _received) = playing("current", &["next"], 30_000);
        desk.set_jam(true);
        desk.outbox.clear();
        for command in [
            Command::Pause,
            Command::Next,
            Command::Seek(Duration::from_secs(5)),
            Command::Repeat(Repeat::One),
            Command::Enqueue {
                id: "pick".into(),
                added_by: None,
            },
        ] {
            desk.control(command);
        }
        let sent: Vec<_> = std::mem::take(&mut desk.outbox)
            .into_iter()
            .map(|mut command| {
                command.as_object_mut().unwrap().remove("type");
                command
            })
            .collect();
        assert_eq!(
            sent,
            [
                json!({"command": "pause"}),
                json!({"command": "skip_next"}),
                json!({"command": "seek", "position_ms": 5000}),
                json!({"command": "set_repeat_context", "enabled": false}),
                json!({"command": "set_repeat_track", "enabled": true}),
                json!({"command": "add_to_queue", "uri": "spotify:track:pick"}),
            ]
        );

        desk.set_jam(false);
        desk.outbox.clear();
        desk.control(Command::Next);
        assert!(desk.outbox.is_empty());
    }

    /// Replays an early segue and checks that only the expected next song advances Sonora's
    /// queue, and that a skip to it mid-song skips the queue rather than replacing it.
    #[test]
    fn early_segue_keeps_the_queue() {
        for (next, position_ms, context, expected) in [
            ("next", 65_000, "playlist", Outcome::Ended),
            ("other", 65_000, "playlist", Outcome::HandedOver),
            ("next", 30_000, "playlist", Outcome::Next),
            ("next", 65_000, "different-playlist", Outcome::HandedOver),
        ] {
            let (mut desk, mut received) = playing("current", &["next"], position_ms);
            report(&mut desk, next, context);
            assert_eq!(outcome(&mut received), expected, "{next} at {position_ms}");
        }
    }

    /// Replays #2213, where a seek to the very end made Soloist run through the song after it
    /// within milliseconds, and checks that Sonora's queue skips along instead of emptying.
    #[test]
    fn running_past_the_next_song_keeps_the_queue() {
        for reported_before_load in [false, true] {
            let (mut desk, mut received) = playing("current", &["next", "after", "last"], 68_500);
            report(&mut desk, "next", "playlist");
            assert_eq!(outcome(&mut received), Outcome::Ended);
            if reported_before_load {
                report(&mut desk, "after", "playlist");
            }
            load(&mut desk, "next", &["after", "last"]);
            if !reported_before_load {
                report(&mut desk, "after", "playlist");
            }
            assert_eq!(
                outcome(&mut received),
                Outcome::Next,
                "reported before load: {reported_before_load}"
            );
        }
    }

    /// Replays Soloist's report of one queue, each song as `(uri id, source)`.
    fn queue(desk: &mut Desk, upcoming: &[(&str, &str)]) {
        queue_with_history(desk, &[], upcoming);
    }

    fn queue_with_history(desk: &mut Desk, previous: &[(&str, &str)], upcoming: &[(&str, &str)]) {
        let entries = |songs: &[(&str, &str)]| -> Vec<Value> {
            songs
                .iter()
                .enumerate()
                .map(|(at, (id, source))| {
                    json!({
                        "uid": format!("{source}{at}"),
                        "source": source,
                        "item": {"uri": format!("spotify:track:{id}")},
                    })
                })
                .collect()
        };
        desk.message(
            &json!({"type": "queue_changed", "is_active": true, "previous": entries(previous), "upcoming": entries(upcoming)})
                .to_string(),
        );
    }

    #[test]
    fn queue_jumps_keep_the_context_from_sonora_and_remote_apps() {
        for (remote, forward) in [(true, true), (false, true), (true, false), (false, false)] {
            let (mut desk, mut received) = playing("current", &["next", "later", "tail"], 3_000);
            let mut lineup = desk.lineup.clone();
            lineup
                .previous
                .push(QueuedTrack::new("earlier".into(), false));
            let target = if forward {
                &mut lineup.upcoming[1]
            } else {
                &mut lineup.previous[0]
            };
            target.uid = "locally-selected".into();
            let track = target.id.clone();
            desk.order(Order::Lineup(lineup));
            for _ in 0..2 {
                queue_with_history(
                    &mut desk,
                    &[("earlier", "context")],
                    &[
                        ("next", "context"),
                        ("later", "context"),
                        ("tail", "context"),
                    ],
                );
            }
            if remote {
                report(&mut desk, &track, "playlist");
                assert!(std::iter::from_fn(|| received.try_recv().ok()).any(|event| {
                    matches!(event, PlaybackEvent::Commanded(Command::SelectQueue(uid)) if uid == "locally-selected")
                }));
            }
            desk.order(Order::Lineup(QueueWindow {
                current_uid: Some("locally-selected".into()),
                ..QueueWindow::default()
            }));
            desk.order(Order::Load {
                id: TrackId::Provider(track.clone()),
                at: Duration::ZERO,
                playing: true,
            });
            if !remote {
                let Some((
                    serial,
                    Write::Jump {
                        entry,
                        forward: sent_forward,
                    },
                )) = desk.write.take()
                else {
                    panic!("expected a Connect jump")
                };
                assert_eq!(sent_forward, forward);
                assert_eq!(
                    entry.uid.as_deref(),
                    Some(if forward { "context1" } else { "context0" })
                );
                report(&mut desk, "current", "playlist");
                desk.written((serial, Written::Play(Ok(()))));
                assert!(desk.want.as_ref().is_some_and(Want::jumping));
                if forward {
                    report_occurrence(&mut desk, &track, "playlist", Some("wrong-occurrence"));
                    report(&mut desk, &track, "playlist");
                    assert!(desk.want.as_ref().is_some_and(Want::jumping));
                    report_occurrence(&mut desk, &track, "playlist", entry.uid.as_deref());
                } else {
                    report(&mut desk, &track, "playlist");
                }
            }
            assert!(desk.write.is_none());
            assert!(desk.want.as_ref().is_some_and(Want::started));
        }
    }

    #[test]
    fn unexpected_mapped_segue_ends_the_track() {
        let (mut desk, mut received) = playing("current", &["next", "later"], 68_000);
        let mut lineup = desk.lineup.clone();
        lineup.upcoming[1].uid = "local-later".into();
        desk.order(Order::Lineup(lineup));
        desk.read();
        queue(&mut desk, &[("next", "context"), ("later", "context")]);

        report_occurrence(&mut desk, "later", "playlist", Some("context1"));
        assert_eq!(outcome(&mut received), Outcome::Ended);
        assert_eq!(desk.outbox.last().unwrap()["command"], "pause");
    }

    #[test]
    fn reordered_duplicates_keep_their_occurrence_ids() {
        let (mut desk, _) = playing("current", &["same", "same"], 3_000);
        let mut lineup = desk.lineup.clone();
        lineup.upcoming[0].uid = "first".into();
        lineup.upcoming[1].uid = "second".into();
        desk.order(Order::Lineup(lineup.clone()));
        desk.read();
        queue(&mut desk, &[("same", "context"), ("same", "context")]);

        lineup.upcoming.swap(0, 1);
        desk.order(Order::Lineup(lineup));
        desk.requeue();
        assert_eq!(desk.mapped_queue(desk.want.as_ref().unwrap()).count(), 0);
        let Some((_, Write::Queue { next, .. })) = desk.write.take() else {
            panic!("expected a queue correction for swapped occurrences");
        };
        assert_eq!(next[0].uid.as_deref(), Some("context1"));
        assert_eq!(next[1].uid.as_deref(), Some("context0"));

        desk.read();
        desk.queued(
            &json!([]),
            &json!([
                {"uid": "context1", "source": "context", "item": {"uri": "spotify:track:same"}},
                {"uid": "context0", "source": "context", "item": {"uri": "spotify:track:same"}},
            ]),
        );
        desk.order(Order::Lineup(QueueWindow {
            current_uid: Some("second".into()),
            ..QueueWindow::default()
        }));
        desk.order(Order::Load {
            id: TrackId::Provider("same".into()),
            at: Duration::ZERO,
            playing: true,
        });
        let Some((
            serial,
            Write::Jump {
                entry,
                forward: true,
            },
        )) = desk.write.take()
        else {
            panic!("expected a jump after the new order was confirmed");
        };
        assert_eq!(entry.uid.as_deref(), Some("context1"));
        desk.written((serial, Written::Play(Ok(()))));
        report_occurrence(&mut desk, "same", "playlist", Some("context0"));
        report(&mut desk, "same", "playlist");
        assert!(desk.want.as_ref().is_some_and(Want::jumping));
        report_occurrence(&mut desk, "same", "playlist", entry.uid.as_deref());
        assert!(desk.want.as_ref().is_some_and(Want::started));
    }

    #[test]
    fn aligns_history_without_restarting_playback() {
        let (mut desk, _) = playing("current", &["next"], 3_000);
        desk.repeat = Repeat::All;
        desk.order(Order::Lineup(QueueWindow {
            previous: vec![QueuedTrack::new("earlier".into(), false)],
            ..desk.lineup.clone()
        }));
        let reported = vec![("next", "context"); UPCOMING_QUEUE_LIMIT + 1];
        for _ in 0..2 {
            queue(&mut desk, &reported);
        }
        assert!(desk.write.is_none());

        desk.read();
        queue(&mut desk, &reported[..UPCOMING_QUEUE_LIMIT]);
        let Some((serial, Write::Queue { previous, next })) = desk.write.take() else {
            panic!("expected a history update");
        };
        assert_eq!(previous[0].uri, "spotify:track:earlier");
        assert_eq!(next.len(), UPCOMING_QUEUE_LIMIT);
        assert_eq!(next[0].uid.as_deref(), Some("context0"));
        desk.written((serial, Written::Queue(Err(anyhow::anyhow!("refused")))));
        assert!(desk.want.as_ref().is_some_and(Want::started));
    }

    /// Replays #2420, where Connect answered every write with 404 after a network switch, and
    /// checks that the song started over by its uri does not try the refused reorder again,
    /// which restarted it every half second.
    #[test]
    fn refused_reorder_restarts_the_song_once() {
        let (mut desk, _) = playing("current", &["next", "later"], 3_000);
        let reported = [("later", "context"), ("next", "context")];
        for _ in 0..2 {
            queue(&mut desk, &reported);
        }
        let Some((serial, Write::Queue { .. })) = desk.write.take() else {
            panic!("expected a reorder");
        };
        desk.written((serial, Written::Queue(Err(anyhow::anyhow!("404")))));
        let Some((serial, Write::Start(_))) = desk.write.take() else {
            panic!("expected a connect restart with the new order");
        };
        desk.outbox.clear();
        desk.written((serial, Written::Play(Err(anyhow::anyhow!("404")))));
        let plays = |desk: &Desk| {
            desk.outbox
                .iter()
                .filter(|command| command["command"] == "play")
                .count()
        };
        assert_eq!(plays(&desk), 1);
        desk.message(r#"{"type":"command_result"}"#);
        report(&mut desk, "current", "playlist");
        assert!(desk.want.as_ref().is_some_and(Want::started));
        for _ in 0..2 {
            queue(&mut desk, &reported);
        }
        assert!(desk.write.is_none(), "the refused reorder was tried again");
        assert_eq!(plays(&desk), 1);
    }

    /// Replays the reports of a lab run on 2026-12-09, where songs the account kept queued by hand
    /// from an earlier session came ahead of the playlist Sonora started, and checks that Sonora's
    /// queue keeps its own songs and Soloist is told to drop the leftovers.
    #[test]
    fn leftover_account_queue_is_no_edit() {
        let (events, mut received) = unbounded_channel();
        let mut desk = Desk::new(events, Arc::new(ReplayBridge), 50);
        desk.ready = true;
        load(&mut desk, "current", &["next", "after"]);
        let (serial, _) = desk.write.take().expect("a connect start");
        desk.written((serial, Written::Play(Ok(()))));
        report(&mut desk, "current", "spotify:internal:queue");
        desk.message(r#"{"type":"playback_changed","status":"playing"}"#);
        desk.message(r#"{"type":"position_sync","position":{"position_ms":3000,"speed":1}}"#);
        let leftovers = [("old", "queue"), ("next", "queue")];
        let full = [
            leftovers.as_slice(),
            &[("next", "context"), ("after", "context")],
        ]
        .concat();
        for list in [leftovers.as_slice(), &leftovers, &full, &full] {
            queue(&mut desk, list);
        }
        if let Some((_, since)) = &mut desk.suspect {
            *since -= EDIT_SETTLE;
        }
        desk.tick();
        queue(&mut desk, &full);
        let adopted = std::iter::from_fn(|| received.try_recv().ok())
            .any(|event| matches!(event, PlaybackEvent::Commanded(Command::SetQueue { .. })));
        assert!(!adopted, "the leftovers were taken for another app's edit");
        let Some((_, Write::Queue { next, .. })) = &desk.write else {
            panic!("expected a reorder");
        };
        let next: Vec<(&str, bool)> = next
            .iter()
            .map(|entry| (entry.uri.as_str(), entry.by_hand()))
            .collect();
        assert_eq!(
            next,
            [
                ("spotify:track:next", false),
                ("spotify:track:after", false)
            ]
        );
    }

    /// Gives each upcoming song of the desk's lineup a local occurrence id.
    fn name_occurrences(desk: &mut Desk, uids: &[&str]) {
        let mut lineup = desk.lineup.clone();
        for (track, uid) in lineup.upcoming.iter_mut().zip(uids) {
            track.uid = (*uid).into();
        }
        desk.order(Order::Lineup(lineup));
    }

    /// A jump held back behind another Connect request only starts its timer once sent, and a
    /// pause before Spotify confirmed it, or before it was even sent, holds the song instead of
    /// starting it over.
    #[test]
    fn jump_waits_for_its_send_and_for_play_after_a_pause() {
        for sent in [true, false] {
            let (mut desk, mut received) = playing("current", &["next", "later"], 3_000);
            name_occurrences(&mut desk, &["local-next", "local-later"]);
            for _ in 0..2 {
                queue(&mut desk, &[("next", "context"), ("later", "context")]);
            }
            desk.order(Order::Lineup(QueueWindow {
                current_uid: Some("local-later".into()),
                ..QueueWindow::default()
            }));
            desk.order(Order::Load {
                id: TrackId::Provider("later".into()),
                at: Duration::ZERO,
                playing: true,
            });
            assert!(desk.asked_at.is_none(), "the timer started before the send");
            if sent {
                desk.take_write().expect("a connect jump");
                let at = desk.asked_at.expect("the timer starts with the send");
                desk.order(Order::Pause);
                desk.asked_at = Some(at - START_PATIENCE);
                desk.outbox.clear();
                desk.tick();
            } else {
                desk.order(Order::Pause);
            }
            assert!(desk.write.is_none(), "sent: {sent}");
            let play = |desk: &Desk| {
                desk.outbox
                    .iter()
                    .any(|command| command["command"] == "play")
            };
            assert!(!play(&desk), "sent: {sent}");
            assert!(
                desk.want
                    .as_ref()
                    .is_some_and(|want| want.stage == Stage::Held)
            );
            assert!(
                std::iter::from_fn(|| received.try_recv().ok())
                    .any(|event| matches!(event, PlaybackEvent::Paused { .. }))
            );
            desk.order(Order::Play);
            assert!(play(&desk), "sent: {sent}");
        }
    }

    /// A jump to an occurrence other than the one bound to Sonora's only copy of the song is no
    /// selection of that copy.
    #[test]
    fn conflicting_occurrence_is_no_selection() {
        for track in ["next", "later"] {
            let (mut desk, mut received) = playing("current", &["next", "later"], 3_000);
            name_occurrences(&mut desk, &["local-next", "local-later"]);
            for _ in 0..2 {
                queue(&mut desk, &[("next", "context"), ("later", "context")]);
            }
            report_occurrence(&mut desk, track, "playlist", Some("context9"));
            assert_eq!(outcome(&mut received), Outcome::HandedOver, "{track}");
        }
    }

    /// A copy the account queued by hand ahead of the playlist does not stand in for the
    /// playlist's own copy of the song when Soloist's queue is put in Sonora's order.
    #[test]
    fn context_song_skips_a_manual_copy() {
        let (mut desk, _) = playing("current", &["same", "after"], 3_000);
        name_occurrences(&mut desk, &["local-same", "local-after"]);
        for _ in 0..2 {
            queue(
                &mut desk,
                &[("same", "queue"), ("same", "context"), ("after", "context")],
            );
        }
        let Some((_, Write::Queue { next, .. })) = desk.write.take() else {
            panic!("expected a reorder that drops the manual copy");
        };
        let uids: Vec<_> = next.iter().map(|entry| entry.uid.as_deref()).collect();
        assert_eq!(uids, [Some("context1"), Some("context2")]);
    }

    /// Replays #2532: a playlist context start where Sonora publishes its order through Connect
    /// and Soloist echoes the entries as manual queue entries with new occurrence ids and its
    /// hidden delimiter after each auto-advance. The desk must keep the playlist context instead
    /// of adopting those echoes as queued tracks or emitting `SetQueue` with fake queued entries.
    #[test]
    fn published_playlist_queue_keeps_context() {
        let context = "spotify:playlist:list";
        let playlist = ["start", "one", "two", "three"];
        let song = |id: &str| QueuedTrack {
            uid: format!("sonora-{id}"),
            ..QueuedTrack::new(id.to_owned(), false)
        };
        let window = |at: usize| QueueWindow {
            previous: playlist[..at].iter().map(|id| song(id)).collect(),
            current_uid: Some(format!("sonora-{}", playlist[at])),
            upcoming: playlist[at + 1..].iter().map(|id| song(id)).collect(),
        };
        let queue_report = |songs: &[&str], source: &str, tag: &str, delimiter: bool| -> Value {
            let mut entries: Vec<Value> = songs
                .iter()
                .enumerate()
                .map(|(at, id)| {
                    json!({
                        "uid": format!("{tag}{at}"),
                        "source": source,
                        "item": {"uri": format!("spotify:track:{id}")},
                    })
                })
                .collect();
            if delimiter {
                entries.push(json!({
                    "uid": "delimiter0",
                    "source": "context",
                    "item": {"uri": "spotify:delimiter"},
                }));
            }
            json!({
                "type": "queue_changed",
                "is_active": true,
                "previous": [],
                "upcoming": entries,
            })
        };

        let (events, mut received) = unbounded_channel();
        let mut desk = Desk::new(events, Arc::new(ReplayBridge), 50);
        desk.ready = true;
        desk.order(Order::Context(Some(Collection::Playlist("list".into()))));
        desk.order(Order::Lineup(window(0)));
        desk.order(Order::Load {
            id: TrackId::Provider(playlist[0].into()),
            at: Duration::ZERO,
            playing: true,
        });
        desk.write.take();
        report(&mut desk, playlist[0], context);
        desk.message(r#"{"type":"playback_changed","status":"playing"}"#);
        desk.message(r#"{"type":"position_sync","position":{"position_ms":3000,"speed":1}}"#);
        desk.message(&queue_report(&playlist[1..], "context", "context", false).to_string());
        while received.try_recv().is_ok() {}
        let mut sounding_uid = "context0".to_owned();

        for step in 1..playlist.len() {
            desk.message(
                &json!({"type":"position_sync","position":{"position_ms":68_500,"speed":1}})
                    .to_string(),
            );
            report_occurrence(&mut desk, playlist[step], context, Some(&sounding_uid));
            desk.order(Order::Lineup(window(step)));
            desk.order(Order::Load {
                id: TrackId::Provider(playlist[step].into()),
                at: Duration::ZERO,
                playing: true,
            });
            desk.message(r#"{"type":"playback_changed","status":"playing"}"#);
            desk.message(
                &json!({"type":"position_sync","position":{"position_ms":3000,"speed":1}})
                    .to_string(),
            );

            // Soloist reports the playlist context, then Sonora publishes it and Soloist echoes
            // it back as the manual queue with new ids and the hidden delimiter.
            desk.read();
            desk.message(
                &queue_report(&playlist[step + 1..], "context", "context", false).to_string(),
            );
            let published = desk.write.take();
            assert!(
                matches!(published, Some((_, Write::Queue { .. }))),
                "step {step}: expected Sonora to publish the queue"
            );
            let echo = queue_report(
                &playlist[step + 1..],
                "queue",
                &format!("echo{step}-"),
                true,
            );
            desk.read();
            desk.message(&echo.to_string());
            if let Some((_, since)) = &mut desk.suspect {
                *since -= EDIT_SETTLE;
            }
            desk.tick();
            if desk.reading {
                desk.message(&echo.to_string());
            }

            let want = desk.want.as_ref().expect("a playing track");
            let ids: Vec<_> = want
                .lineup
                .upcoming
                .iter()
                .map(|track| track.id.as_str())
                .collect();
            assert_eq!(ids, playlist[step + 1..], "step {step}");
            assert!(
                want.lineup.upcoming.iter().all(|track| !track.queued),
                "step {step}: playlist tracks turned queued"
            );
            assert!(
                desk.queue
                    .as_ref()
                    .is_some_and(|queue| queue.iter().all(|entry| !entry.by_hand())),
                "step {step}: Soloist echo was kept as a manual queue"
            );
            let adopted: Vec<_> = std::iter::from_fn(|| received.try_recv().ok())
                .filter_map(|event| match event {
                    PlaybackEvent::Commanded(Command::SetQueue { upcoming }) => Some(upcoming),
                    _ => None,
                })
                .collect();
            assert!(
                adopted.is_empty(),
                "step {step}: adopted the echo as {adopted:?}"
            );
            if step + 1 < playlist.len() {
                sounding_uid = format!("echo{step}-0");
            }
            desk.write = None;
        }
    }

    /// Another app swapping two copies of a song is an edit Sonora's queue takes over, rather
    /// than an order to push back.
    #[test]
    fn remote_swap_of_duplicates_is_an_edit() {
        let (mut desk, mut received) = playing("current", &["same", "same"], 3_000);
        name_occurrences(&mut desk, &["first", "second"]);
        for _ in 0..2 {
            queue(&mut desk, &[("same", "context"), ("same", "context")]);
        }
        assert!(desk.write.is_none());
        let swapped = json!([
            {"uid": "context1", "source": "context", "item": {"uri": "spotify:track:same"}},
            {"uid": "context0", "source": "context", "item": {"uri": "spotify:track:same"}},
        ]);
        desk.read();
        desk.queued(&json!([]), &swapped);
        assert!(desk.write.is_none(), "the swap was pushed back");
        if let Some((_, since)) = &mut desk.suspect {
            *since -= EDIT_SETTLE;
        }
        desk.tick();
        desk.queued(&json!([]), &swapped);
        let adopted =
            std::iter::from_fn(|| received.try_recv().ok()).find_map(|event| match event {
                PlaybackEvent::Commanded(Command::SetQueue { upcoming }) => Some(upcoming),
                _ => None,
            });
        let uids: Vec<_> = adopted
            .expect("the swap was not taken over")
            .into_iter()
            .map(|track| track.uid)
            .collect();
        assert_eq!(uids, ["second", "first"]);
    }
}
