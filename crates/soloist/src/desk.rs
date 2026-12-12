//! What Sonora asks of Soloist and what Soloist reports back over its local WebSocket. Sonora's
//! queue decides every song. A song that plays inside an album or playlist in its own order starts
//! there through Spotify Connect, a song in any other order starts with the queue's next songs as
//! its context, so the account's other apps see what comes next, and a lone song starts by its uri
//! alone. Pause, seek, volume and every report go over the WebSocket.
//!
//! When Soloist moves on at the end of a song, Sonora's queue picks the next one, and Soloist keeps
//! playing what it moved to when that is the same song. When Sonora's queue changes in the middle
//! of a song, as a shuffle does, Soloist's next songs are put in the new order through Connect, so
//! the song plays on and the next one still joins without a gap. When Soloist skips ahead to the
//! song Sonora's queue plays next, the queue skips along. When another app moves Soloist to any
//! other song in the middle of one, Sonora takes over what that app picked. Repeat is kept the same
//! on both sides. Sonora shuffles its own queue and hands Soloist that order, so Soloist itself
//! never shuffles, and shuffle switched on in another app switches on Sonora's.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use music::connect::{Collection, Command, QueuedTrack, Repeat, Snapshot, Start};
use music::{PlaybackEvent, TrackId};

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
const EPISODE_PREFIX: &str = "spotify:episode:";

/// What Soloist needs from the Spotify provider, which owns the account's Connect session.
pub trait Bridge: Send + Sync {
    /// Starts `start` on the paired device `device` through Spotify Connect. The future answers
    /// once Spotify took the command.
    fn start(&self, device: String, start: Start) -> BoxFuture<'static, anyhow::Result<()>>;

    /// Replaces what the paired device `device` played before and plays next, oldest first,
    /// keeping the song it plays now. The future answers once Spotify took the command.
    fn requeue(
        &self,
        device: String,
        previous: Vec<Queued>,
        next: Vec<Queued>,
    ) -> BoxFuture<'static, anyhow::Result<()>>;

    /// The album or playlist a Spotify context uri names, when Sonora can play it as one.
    fn collection(&self, uri: &str) -> Option<Collection>;
}

/// One song Soloist is to play next.
#[derive(Clone, Debug)]
pub struct Queued {
    pub uri: String,
    /// The id of Soloist's own entry for the song, which keeps it inside the playing context.
    /// A song Soloist does not list yet has none.
    pub uid: Option<String>,
    /// Whether someone queued it by hand in another app, so it stays in Soloist's own queue.
    pub by_hand: bool,
}

/// A request from the player to the connection with Soloist.
pub(crate) enum Order {
    Load {
        id: TrackId,
        at: Duration,
        playing: bool,
        /// The collection the queue follows in its own order, which the song starts inside.
        within: Option<Collection>,
        /// What the queue plays next, which goes along when it does not follow a collection.
        lineup: Vec<QueuedTrack>,
    },
    Play,
    Pause,
    Stop,
    Seek(Duration),
    /// From 0 to 100.
    Volume(u8),
    Repeat(Repeat),
    /// What the queue now plays after the loaded track, which changed while it plays.
    Lineup(Vec<QueuedTrack>),
}

/// A Connect start the caller sends for the desk, numbered so a late answer is told apart.
pub(crate) struct Launch {
    pub(crate) serial: u64,
    pub(crate) start: Start,
}

/// A Connect reorder of Soloist's next songs the caller sends for the desk, numbered like a
/// [`Launch`].
pub(crate) struct Requeue {
    pub(crate) serial: u64,
    /// The start it was made after, as numbered in its [`Launch`].
    pub(crate) after: u64,
    /// What Soloist played before, oldest first, which goes back as it was.
    pub(crate) previous: Vec<Queued>,
    pub(crate) next: Vec<Queued>,
}

/// The state of one connection with Soloist and the track Sonora wants it to play. Outgoing
/// WebSocket commands collect in `outbox` and Connect starts in `launches` until the caller sends
/// them.
pub(crate) struct Desk {
    events: UnboundedSender<PlaybackEvent>,
    bridge: Arc<dyn Bridge>,
    pub(crate) outbox: Vec<Value>,
    pub(crate) launches: Vec<Launch>,
    pub(crate) requeues: Vec<Requeue>,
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
    /// Counts the tracks asked for, so the answer to an older Connect start is ignored.
    asks: u64,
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
    /// How Sonora's queue repeats, which Soloist shows to the other apps.
    repeat: Repeat,
    /// How Soloist last said it shuffles and repeats.
    options: Option<Options>,
    /// A song Soloist plays that Sonora did not ask for, kept until Sonora's queue loads it or
    /// the time runs out.
    drift: Option<Drift>,
    /// Everything Soloist plays next as it last reported it in full or was told, unknown until
    /// it reports its queue after a start. Spotify's own autoplay is left out.
    queue: Option<Vec<Entry>>,
    /// The song Soloist played when `queue` was last read, so a change to the queue while that
    /// song plays on is told apart from Soloist moving on.
    queue_under: Option<String>,
    /// What Soloist last said it played before, most recent first.
    played: Vec<Entry>,
    /// The next songs a reorder was last asked for, so a reorder Soloist does not show is not
    /// asked for again and again.
    requeued: Option<Vec<String>>,
    /// The next songs the last reorder sent named, which a reorder that lands late, after a song
    /// started meanwhile, makes Soloist show. That is no other app's edit.
    reordered: Option<Vec<String>>,
    /// Whether the whole queue was asked for, whose answer the reorder waits on.
    reading: bool,
    /// A change to Soloist's queue that looks like another app's edit and when it was first
    /// read, taken over once a read after [`EDIT_SETTLE`] still shows it while the same song plays.
    suspect: Option<(Vec<String>, Instant)>,
    /// Counts the reorders, so the answer to an older one is ignored.
    requeue_serial: u64,
    /// The kinds of Connect start Soloist stopped at once on this connection, whose songs are
    /// asked for by their uri from then on.
    stops: Vec<Route>,
    /// Set when Soloist stopped as soon as Spotify started a song through Connect, which an
    /// earlier build may not do. The caller takes it.
    pub(crate) stalled: bool,
}

/// One entry of Soloist's queue as it reports it.
#[derive(Clone, Debug)]
struct Entry {
    uid: String,
    uri: String,
    source: String,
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
    lineup: Vec<QueuedTrack>,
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// Through Spotify Connect, inside its album or playlist.
    Collection,
    /// Through Spotify Connect, with the queue's next songs as a list.
    List,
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

#[derive(Clone)]
struct Heard {
    uri: String,
    duration: Option<Duration>,
    context: Option<String>,
}

struct Drift {
    uri: String,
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
            launches: Vec::new(),
            requeues: Vec::new(),
            sent: VecDeque::new(),
            ready: false,
            want: None,
            volume,
            status: Status::Idle,
            anchor: None,
            seeking: false,
            asked_at: None,
            asks: 0,
            heard: None,
            fresh: false,
            context: None,
            active: false,
            overheard: false,
            repeat: Repeat::default(),
            options: None,
            drift: None,
            queue: None,
            queue_under: None,
            played: Vec::new(),
            requeued: None,
            reordered: None,
            reading: false,
            suspect: None,
            requeue_serial: 0,
            stops: Vec::new(),
            stalled: false,
        }
    }

    pub(crate) fn order(&mut self, order: Order) {
        match order {
            Order::Load {
                id,
                at,
                playing,
                within,
                lineup,
            } => self.load(id, at, playing, within, lineup),
            Order::Play => self.play(),
            Order::Pause => self.pause(),
            Order::Stop => {
                self.pause();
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
                if let Some(want) = self.want.as_mut().filter(|want| want.lineup != lineup) {
                    want.lineup = lineup;
                    self.requeued = None;
                    // an edit another app seemed to make was made on the order before this one
                    self.suspect = None;
                }
            }
            Order::Volume(volume) => {
                self.volume = volume;
                if self.ready {
                    self.command(
                        Sent::Other,
                        json!({"command": "set_volume", "volume": volume}),
                    );
                }
            }
        }
    }

    /// Forgets the connection. A track Soloist had is asked for again once the next connection
    /// is ready, from where it was last heard.
    pub(crate) fn lost(&mut self) {
        self.ready = false;
        self.sent.clear();
        self.outbox.clear();
        self.launches.clear();
        self.requeues.clear();
        self.reordered = None;
        self.suspect = None;
        self.queue = None;
        self.reading = false;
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
        if !self.active && !own && !asked {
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
                    self.track(item, false);
                }
                self.status(&message["status"]);
                self.position(&message["position"]);
                self.options(&message["options"]);
            }
            "context_changed" => self.context_of(&message["context"]),
            "track_changed" => self.track(&message["item"], true),
            "playback_changed" => self.status(&message["status"]),
            "position_sync" => self.position(&message["position"]),
            "options_changed" => self.options(&message["options"]),
            "queue_changed" => self.queued(&message["previous"], &message["upcoming"]),
            "volume_changed" => {
                let reset = self.asked_at.is_some_and(|at| at.elapsed() < VOLUME_RESET);
                if reset && message["volume"].as_u64() != Some(u64::from(self.volume)) {
                    let volume = self.volume;
                    self.command(
                        Sent::Other,
                        json!({"command": "set_volume", "volume": volume}),
                    );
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
            && std::mem::take(&mut self.overheard)
            && let Some(heard) = self.heard.clone()
        {
            self.hand(heard);
        }
    }

    /// Records what an inactive Soloist reports without acting on it, so the song a transfer
    /// makes it play can be taken over once it is the active device.
    fn overhear(&mut self, kind: &str, message: &Value) {
        match kind {
            "track_changed" => {
                let item = &message["item"];
                let Some(uri) = item["uri"].as_str().filter(|uri| !uri.is_empty()) else {
                    return;
                };
                self.heard = Some(Heard {
                    uri: uri.to_owned(),
                    context: self.context.clone(),
                    duration: item["decorations"]["playback"]["duration_ms"]
                        .as_u64()
                        .map(Duration::from_millis),
                });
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
            }
            _ => {}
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
        if let Some(heard) = heard.filter(|_| want.started()) {
            want.at = heard;
        }
        want.stage = Stage::Held;
        want.playing = false;
        let (id, at) = (Some(want.id.clone()), want.at);
        self.emit(PlaybackEvent::Paused { id, at });
    }

    /// Takes Spotify's answer to the Connect start numbered `serial`. A start Spotify turned down
    /// is asked for again by uri alone.
    pub(crate) fn launched(&mut self, serial: u64, result: anyhow::Result<()>) {
        if serial != self.asks {
            return;
        }
        match result {
            Ok(()) => self.answered(),
            Err(error) => {
                log::warn!("soloist: cannot start the song through connect: {error:#}");
                self.by_uri();
            }
        }
    }

    /// Reports where the playing track is between Soloist's own reports, stops a song Soloist
    /// moved to once Sonora's queue has not taken it in time, and puts Soloist's next songs in
    /// Sonora's order when a report came while they could not be compared yet.
    pub(crate) fn tick(&mut self) {
        let waited = self
            .asked_at
            .is_some_and(|at| at.elapsed() >= START_PATIENCE);
        if waited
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

    fn load(
        &mut self,
        id: TrackId,
        at: Duration,
        playing: bool,
        within: Option<Collection>,
        lineup: Vec<QueuedTrack>,
    ) {
        let Some(uri) = id.provider().map(uri_of) else {
            return self.emit(PlaybackEvent::Unavailable {
                id: Some(id),
                timed_out: false,
            });
        };
        self.seeking = false;
        let want = Want {
            id: id.clone(),
            uri,
            at,
            playing,
            duration: None,
            within,
            lineup,
            stage: Stage::Held,
            settled: true,
        };
        // the song Soloist already moved to plays on, so the join has no gap
        if let Some(drift) = self.drift.take_if(|drift| drift.uri == want.uri) {
            return self.keep(want, drift.duration);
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

    /// Takes the song Soloist already plays as `want`, without starting it again.
    fn keep(&mut self, mut want: Want, duration: Option<Duration>) {
        // the queue Soloist reported belongs to the song before, so it is read again, and the
        // answer to a reorder made for that song no longer counts
        self.queue = None;
        self.suspect = None;
        self.requeued = None;
        self.requeue_serial += 1;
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
            let millis = asked.as_millis() as u64;
            self.command(
                Sent::Other,
                json!({"command": "seek", "position_ms": millis}),
            );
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
                    let millis = at.as_millis() as u64;
                    self.command(
                        Sent::Other,
                        json!({"command": "seek", "position_ms": millis}),
                    );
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
                    let millis = position.as_millis() as u64;
                    self.command(
                        Sent::Other,
                        json!({"command": "seek", "position_ms": millis}),
                    );
                }
            }
        }
    }

    /// Sends the wanted track to Soloist, or leaves it held until Soloist is ready. A track the
    /// queue plays inside its collection starts there through Connect, any other by its uri.
    fn ask(&mut self) {
        let Some(want) = &mut self.want else {
            return;
        };
        let (id, at) = (want.id.clone(), want.at);
        if self.ready {
            let track = id
                .provider()
                .map(|track| QueuedTrack::new(track.to_owned(), false));
            let route = match (&want.within, want.lineup.is_empty(), &track) {
                (_, _, None) => Route::Uri,
                (Some(_), _, _) if !self.stops.contains(&Route::Collection) => Route::Collection,
                (None, false, _) if !self.stops.contains(&Route::List) => Route::List,
                _ => Route::Uri,
            };
            want.stage = Stage::Asked {
                answered: false,
                route,
                stopped: false,
            };
            want.settled = false;
            let uri = want.uri.clone();
            // in the collection's own order Spotify reads the collection itself, and in any other
            // order the queue's next songs go along, so the other apps show what comes next. The
            // queue's own ids stay here, as Spotify cannot play them.
            let start = match route {
                Route::Collection => Some((want.within.clone(), Vec::new())),
                Route::List => Some((
                    None,
                    want.lineup
                        .iter()
                        .map(|track| QueuedTrack::new(track.id.clone(), false))
                        .collect(),
                )),
                Route::Uri => None,
            };
            self.begin();
            match start.zip(track) {
                Some(((context, upcoming), track)) => {
                    log::debug!(
                        "soloist: starting {uri} inside {context:?} with {} songs after it",
                        upcoming.len()
                    );
                    let preserve_queue = !upcoming.is_empty();
                    let state = Snapshot {
                        context,
                        track: Some(track),
                        upcoming,
                        position: at,
                        playing: true,
                        shuffle: Some(false),
                        repeat: Some(self.repeat),
                        ..Default::default()
                    };
                    self.launches.push(Launch {
                        serial: self.asks,
                        start: Start {
                            state: Arc::new(state),
                            preserve_queue,
                            restart: true,
                        },
                    });
                }
                None => self.command(Sent::Start, json!({"command": "play", "uri": uri})),
            }
        }
        self.emit(PlaybackEvent::Loading { id: Some(id), at });
    }

    /// Soloist or Spotify took the request for the wanted track, so the next track Soloist
    /// reports is it. One reported in the meantime is taken now.
    fn answered(&mut self) {
        let Some(Want {
            stage: Stage::Asked {
                answered, stopped, ..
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
        if self.fresh
            && let Some(heard) = self.heard.clone()
        {
            self.start(heard);
        }
    }

    /// Forgets what Soloist reported about the track before the one just asked for.
    fn begin(&mut self) {
        self.asks += 1;
        self.asked_at = Some(Instant::now());
        self.fresh = false;
        self.overheard = false;
        self.queue = None;
        self.reading = false;
        self.suspect = None;
        self.requeued = None;
        self.requeue_serial += 1;
    }

    /// Asks Soloist for the wanted track by its uri, in place of a Connect start that Spotify
    /// turned down or that played nothing. Soloist's next songs are put in Sonora's order once it
    /// plays.
    fn by_uri(&mut self) {
        let Some(want) = self
            .want
            .as_mut()
            .filter(|want| matches!(want.stage, Stage::Asked { .. }))
        else {
            return;
        };
        want.within = None;
        want.settled = false;
        want.stage = Stage::Asked {
            answered: false,
            route: Route::Uri,
            stopped: false,
        };
        let uri = want.uri.clone();
        self.begin();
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
        let route = *route;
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
                timed_out: false,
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
        let volume = self.volume;
        self.command(
            Sent::Other,
            json!({"command": "set_volume", "volume": volume}),
        );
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
    fn track(&mut self, item: &Value, changed: bool) {
        let Some(uri) = item["uri"].as_str().filter(|uri| !uri.is_empty()) else {
            return;
        };
        let heard = Heard {
            uri: uri.to_owned(),
            context: self.context.clone(),
            duration: item["decorations"]["playback"]["duration_ms"]
                .as_u64()
                .map(Duration::from_millis),
        };
        // the last position report belongs to the song before, so the new one reads as unknown
        // until Soloist reports where it is
        let moved = self
            .heard
            .as_ref()
            .is_some_and(|before| before.uri != heard.uri);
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
            Stage::Asked { answered, .. } if *answered || heard.uri == want.uri => {
                self.start(heard)
            }
            Stage::Asked { .. } => {}
            Stage::Started { uri: ours } if *ours == heard.uri => {}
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
        let follows = self.follows(want, &heard.uri);
        let slack = match follows && want.playing && !changed_context {
            true => SEGUE_SLACK,
            false => END_SLACK,
        };
        let near_end = before.is_some_and(|at| want.near_end(at, slack));
        match (near_end, follows) {
            // Soloist moved on to the song Sonora's queue plays next, which plays on while the
            // queue loads it
            (true, true) => {
                self.drift = Some(Drift {
                    uri: heard.uri,
                    duration: heard.duration,
                    until: Instant::now() + SEGUE_GRACE,
                });
                self.ended();
            }
            // Soloist went on to a song Sonora's queue does not play next, as autoplay or an
            // order not reordered in time, which stops before it is heard
            (true, false) => {
                self.command(Sent::Other, json!({"command": "pause"}));
                self.ended();
            }
            // Soloist skipped ahead to the song Sonora's queue plays next, as another app's next
            // or Soloist running past a song it had just started does, so the queue skips with
            // it and keeps the rest
            (false, true) if !changed_context => {
                log::debug!("soloist: skipped ahead to {}", heard.uri);
                self.seeking = false;
                self.want = None;
                self.drift = Some(Drift {
                    uri: heard.uri,
                    duration: heard.duration,
                    until: Instant::now() + SEGUE_GRACE,
                });
                self.emit(PlaybackEvent::Commanded(Command::Next));
            }
            (false, _) => self.hand(heard),
        }
    }

    /// Takes the song Soloist reported as the wanted track.
    fn start(&mut self, heard: Heard) {
        let Some(want) = &mut self.want else {
            return;
        };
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
            let millis = at.as_millis() as u64;
            self.command(
                Sent::Other,
                json!({"command": "seek", "position_ms": millis}),
            );
        }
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
        let Some(track) = id_of(&heard.uri) else {
            // an ad has no place in Sonora's queue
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
        let repeat = match options["repeat"].as_str() {
            Some("off") => Repeat::Off,
            Some("context") => Repeat::All,
            Some("track") => Repeat::One,
            _ => return,
        };
        let Some(shuffle) = options["shuffle"].as_bool() else {
            return;
        };
        self.options = Some(Options { shuffle, repeat });
        let arranging = self.sent.contains(&Sent::Option);
        if !self.ready || arranging {
            return;
        }
        if shuffle {
            log::debug!("soloist: another app switched shuffle on");
            self.emit(PlaybackEvent::Commanded(Command::Shuffle(true)));
        }
        if repeat != self.repeat {
            log::debug!("soloist: another app switched repeat to {repeat:?}");
            self.repeat = repeat;
            self.emit(PlaybackEvent::Commanded(Command::Repeat(repeat)));
        }
        self.show_options();
    }

    /// Has Soloist repeat as Sonora's queue does, so the other apps show it, and keeps its own
    /// shuffle off. Repeat takes two commands, sent in the order Spotify documents.
    fn show_options(&mut self) {
        let shown = Options {
            shuffle: false,
            repeat: self.repeat,
        };
        if !self.ready || self.options == Some(shown) {
            return;
        }
        let Options { shuffle, repeat } = shown;
        let option = |command: &str, enabled: bool| json!({"command": command, "enabled": enabled});
        if self
            .options
            .is_none_or(|options| options.shuffle != shuffle)
        {
            self.command(Sent::Option, option("set_shuffle", shuffle));
        }
        if self.options.is_none_or(|options| options.repeat != repeat) {
            let (first, second) = match repeat {
                Repeat::Off => (
                    option("set_repeat_track", false),
                    option("set_repeat_context", false),
                ),
                Repeat::All => (
                    option("set_repeat_track", false),
                    option("set_repeat_context", true),
                ),
                Repeat::One => (
                    option("set_repeat_context", false),
                    option("set_repeat_track", true),
                ),
            };
            self.command(Sent::Option, first);
            self.command(Sent::Option, second);
        }
        self.options = Some(shown);
    }

    /// Reads what Soloist says it played and plays next. Every report of its own is followed by
    /// a read of the whole queue, which comes after any report of a new song, and the queue is
    /// judged on that. A change another app made is handed to Sonora's queue once a second read
    /// shows it too, and one that only differs from Sonora's is put in Sonora's order.
    fn queued(&mut self, previous: &Value, upcoming: &Value) {
        let Some(upcoming) = upcoming.as_array() else {
            return;
        };
        if !std::mem::take(&mut self.reading) {
            return self.read();
        }
        self.played = previous
            .as_array()
            .map(|list| entries(list))
            .unwrap_or_default();
        let next: Vec<Entry> = entries(upcoming)
            .into_iter()
            .filter(|entry| entry.source != "autoplay")
            .collect();
        let under = self.heard.as_ref().map(|heard| heard.uri.clone());
        let same = under == self.queue_under;
        let listed: Vec<String> = next.iter().map(|entry| entry.uri.clone()).collect();
        let suspect = self
            .suspect
            .take()
            .filter(|(suspect, _)| same && *suspect == listed);
        let edited = same
            && self
                .queue
                .as_ref()
                .is_some_and(|before| self.edited(before, &next));
        let shown = uris(&next);
        let lined_up = self
            .want
            .as_ref()
            .is_some_and(|want| self.lined_up(want, &shown));
        if lined_up && let Some(want) = &mut self.want {
            want.settled = true;
        }
        // a reorder Soloist shows has landed, and a later list like it is someone's edit again
        if self
            .reordered
            .as_ref()
            .is_some_and(|sent| uris(&next) == uris_of(sent))
        {
            self.reordered = None;
        }
        self.queue = Some(next.clone());
        self.queue_under = under;
        match suspect {
            Some((_, since)) if since.elapsed() >= EDIT_SETTLE => self.adopt(&next),
            // a later tick reads it again
            Some(suspect) => self.suspect = Some(suspect),
            None if edited => self.suspect = Some((listed, Instant::now())),
            None => self.requeue(),
        }
    }

    /// Whether `next`, read while the same song plays as when `before` was, is an edit another
    /// app made rather than a round of a repeating collection added at the end or the order
    /// Sonora gave Soloist.
    fn edited(&self, before: &[Entry], next: &[Entry]) -> bool {
        let Some(want) = self
            .want
            .as_ref()
            .filter(|want| want.started() && want.settled)
        else {
            return false;
        };
        // each song counts with whether it was queued by hand, so a queued copy of a song that
        // comes next anyway is told apart from it, where Soloist's report can tell
        let loose = self.loose();
        let keyed = |entries: &[Entry]| -> Vec<(String, bool)> {
            entries
                .iter()
                .map(|entry| (entry.uri.clone(), !loose && entry.source == "queue"))
                .collect()
        };
        let (next_keys, before_keys) = (keyed(next), keyed(before));
        let lined: Vec<(String, bool)> = want
            .lineup
            .iter()
            .map(|track| (uri_of(&track.id), !loose && track.queued))
            .collect();
        // a round of a repeating collection adds only its own songs at the end
        let extends = |list: &[(String, bool)]| {
            next_keys.starts_with(list)
                && next[list.len()..]
                    .iter()
                    .all(|entry| loose || entry.source == "context")
        };
        let repeated = next.len() > before.len() && extends(&before_keys);
        let ours = !lined.is_empty() && extends(&lined);
        let late = self
            .reordered
            .as_ref()
            .is_some_and(|sent| uris(next) == uris_of(sent));
        next_keys != before_keys && !repeated && !ours && !late
    }

    /// Hands Sonora's queue the order another app gave Soloist's, each song as the entry Sonora's
    /// queue already has for it, and stops pushing Sonora's order back until the queue took it.
    fn adopt(&mut self, next: &[Entry]) {
        let Some(want) = &self.want else {
            return;
        };
        let loose = self.loose();
        let mut held = want.lineup.clone();
        let mut upcoming = Vec::new();
        for entry in next {
            let Some(id) = id_of(&entry.uri) else {
                continue;
            };
            let queued = entry.source == "queue";
            // a song queued by hand matches only a queued entry, never its later copy, unless
            // Soloist lists every song as queued
            let kept = held
                .iter()
                .position(|track| track.id == id && track.queued == queued)
                .or_else(|| {
                    (!queued || loose)
                        .then(|| held.iter().position(|track| track.id == id))
                        .flatten()
                });
            match kept {
                Some(at) => upcoming.push(held.remove(at)),
                None if queued => upcoming.push(QueuedTrack::new(id.to_owned(), true)),
                // the edit ends where Soloist goes on past what Sonora lined up, into the rest of
                // a long collection or a round of a repeating one
                None => break,
            }
        }
        log::debug!(
            "soloist: another app reordered the next {} songs",
            upcoming.len()
        );
        self.requeued = Some(lined(want));
        self.emit(PlaybackEvent::Commanded(Command::SetQueue { upcoming }));
    }

    /// The songs Sonora's queue plays next, as uris, when Soloist would play others after the
    /// song it plays now and there is time to put that right before the song ends.
    fn misqueued(&self) -> Option<Vec<String>> {
        if !self.ready || !self.active || self.drift.is_some() || self.reading {
            return None;
        }
        // a change another app may have made is waited out before Sonora's order goes back
        if self.suspect.is_some() || !matches!(self.status, Status::Playing | Status::Paused) {
            return None;
        }
        let want = self.want.as_ref().filter(|want| want.started())?;
        let queue = self.queue.as_ref()?;
        let at = self.heard_at()?;
        if want
            .duration
            .is_some_and(|duration| at + REQUEUE_MARGIN >= duration)
        {
            return None;
        }
        (!self.lined_up(want, &uris(queue))).then(|| lined(want))
    }

    /// Whether `next` holds the songs Sonora's queue plays after `want`, in its order. Soloist
    /// lists more than Sonora lined up when it reads a long collection itself or adds a round of
    /// a repeating one, and only then.
    fn lined_up(&self, want: &Want, next: &[&str]) -> bool {
        let wanted = lined(want);
        match want.within.is_some() || self.repeat == Repeat::All {
            true => next.starts_with(&uris_of(&wanted)),
            false => next == uris_of(&wanted),
        }
    }

    /// Whether Soloist plays a song started by its uri rather than inside an album, playlist or
    /// list of songs. It then lists every song it plays next as queued by hand, whoever put it
    /// there.
    fn loose(&self) -> bool {
        self.context
            .as_deref()
            .is_none_or(|uri| uri.is_empty() || id_of(uri).is_some())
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
        if self.queue.is_none() {
            return self.read();
        }
        let Some(wanted) = self.misqueued() else {
            return;
        };
        if self.requeued.as_ref() == Some(&wanted) {
            return;
        }
        let queue = self.queue.clone().unwrap_or_default();
        let mut listed: Vec<&Entry> = queue.iter().collect();
        let loose = self.loose();
        let queued: Vec<bool> = self
            .want
            .iter()
            .flat_map(|want| want.lineup.iter().map(|track| track.queued))
            .collect();
        let next: Vec<Queued> = wanted
            .iter()
            .enumerate()
            .map(|(index, uri)| {
                // a song Sonora did not queue by hand never takes the entry of a copy the account
                // queued by hand, or that copy would stay queued in Spotify after the next start
                let by_hand = queued.get(index).copied().unwrap_or_default();
                let entry = listed
                    .iter()
                    .position(|entry| {
                        entry.uri == *uri && (loose || by_hand || entry.source != "queue")
                    })
                    .map(|at| listed.remove(at));
                Queued {
                    uri: uri.clone(),
                    uid: entry
                        .map(|entry| entry.uid.clone())
                        .filter(|uid| !uid.is_empty()),
                    by_hand: entry.is_some_and(|entry| entry.source == "queue"),
                }
            })
            .collect();
        // the placeholders Spotify keeps among the played songs are its own, so they stay out
        let previous = self
            .played
            .iter()
            .rev()
            .filter(|entry| id_of(&entry.uri).is_some())
            .map(|entry| Queued {
                uri: entry.uri.clone(),
                uid: Some(entry.uid.clone()),
                by_hand: entry.source == "queue",
            })
            .collect();
        log::debug!(
            "soloist: reordering the next {} songs, {} of them new to Soloist",
            next.len(),
            next.iter().filter(|entry| entry.uid.is_none()).count()
        );
        // what Soloist is told is what it plays next, so its report of it is no edit
        self.queue = Some(
            next.iter()
                .map(|entry| Entry {
                    uid: entry.uid.clone().unwrap_or_default(),
                    uri: entry.uri.clone(),
                    source: match entry.by_hand {
                        true => "queue".to_owned(),
                        false => "context".to_owned(),
                    },
                })
                .collect(),
        );
        self.reordered = Some(wanted.clone());
        self.requeued = Some(wanted);
        self.requeue_serial += 1;
        self.requeues.push(Requeue {
            serial: self.requeue_serial,
            after: self.asks,
            previous,
            next,
        });
    }

    /// Takes Spotify's answer to the reorder numbered `serial`. A reorder Spotify turned down
    /// starts the song again where it is, with the new order behind it.
    pub(crate) fn requeued(&mut self, serial: u64, result: anyhow::Result<()>) {
        if serial != self.requeue_serial {
            return;
        }
        let Err(error) = result else {
            return;
        };
        log::warn!("soloist: cannot reorder the next songs: {error:#}");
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
                .first()
                .is_some_and(|next| id_of(uri) == Some(next.id.as_str()))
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

/// The uris of queue entries, in order.
fn uris(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.uri.as_str()).collect()
}

fn uris_of(uris: &[String]) -> Vec<&str> {
    uris.iter().map(String::as_str).collect()
}

/// The uris of the songs Sonora's queue plays after `want`.
fn lined(want: &Want) -> Vec<String> {
    want.lineup.iter().map(|track| uri_of(&track.id)).collect()
}

/// Reads the entries of a queue report.
fn entries(list: &[Value]) -> Vec<Entry> {
    list.iter()
        .filter_map(|entry| {
            Some(Entry {
                uid: entry["uid"].as_str()?.to_owned(),
                uri: entry["item"]["uri"].as_str()?.to_owned(),
                source: entry["source"].as_str().unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

impl Want {
    fn started(&self) -> bool {
        matches!(self.stage, Stage::Started { .. })
    }

    fn near_end(&self, at: Duration, slack: Duration) -> bool {
        self.duration
            .is_some_and(|duration| duration.saturating_sub(at) <= slack)
    }
}

/// Whether a track id names a song or an episode Soloist can be asked to play.
pub(crate) fn playable(id: &str) -> bool {
    let id = id.strip_prefix(EPISODE_PREFIX).unwrap_or(id);
    id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// The URI Soloist plays a track id as. The Spotify provider names a song by its base62 id and
/// an episode by its whole URI.
fn uri_of(id: &str) -> String {
    match id.starts_with(EPISODE_PREFIX) {
        true => id.to_owned(),
        false => format!("{TRACK_PREFIX}{id}"),
    }
}

/// The track id of a song or episode URI, or `None` for anything else Soloist plays, such as
/// an ad.
fn id_of(uri: &str) -> Option<&str> {
    if let Some(id) = uri.strip_prefix(TRACK_PREFIX) {
        return Some(id).filter(|id| !id.is_empty());
    }
    let episode = uri.strip_prefix(EPISODE_PREFIX)?;
    (!episode.is_empty()).then_some(uri)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    /// A Connect bridge for replaying local Soloist messages without Spotify.
    struct ReplayBridge;

    impl Bridge for ReplayBridge {
        fn start(&self, _: String, _: Start) -> BoxFuture<'static, anyhow::Result<()>> {
            panic!("replay does not send Connect commands");
        }

        fn requeue(
            &self,
            _: String,
            _: Vec<Queued>,
            _: Vec<Queued>,
        ) -> BoxFuture<'static, anyhow::Result<()>> {
            panic!("replay does not send Connect commands");
        }

        fn collection(&self, _: &str) -> Option<Collection> {
            None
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
        desk.order(Order::Load {
            id: TrackId::Provider(current.into()),
            at: Duration::ZERO,
            playing: true,
            within: None,
            lineup: lineup
                .iter()
                .map(|id| QueuedTrack::new((*id).into(), false))
                .collect(),
        });
    }

    /// Replays Soloist moving to `track` inside `context`.
    fn report(desk: &mut Desk, track: &str, context: &str) {
        desk.message(
            &json!({"type": "context_changed", "is_active": true, "context": {"uri": context}})
                .to_string(),
        );
        desk.message(
            &json!({
                "type": "track_changed",
                "is_active": true,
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
        let upcoming: Vec<Value> = upcoming
            .iter()
            .enumerate()
            .map(|(at, (id, source))| {
                json!({
                    "uid": format!("{source}{at}"),
                    "source": source,
                    "item": {"uri": format!("spotify:track:{id}")},
                })
            })
            .collect();
        desk.message(
            &json!({"type": "queue_changed", "is_active": true, "previous": [], "upcoming": upcoming})
                .to_string(),
        );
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
        let serial = desk.launches.pop().expect("a connect start").serial;
        desk.launched(serial, Ok(()));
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
        let requeue = desk.requeues.last().expect("a reorder");
        let next: Vec<(&str, bool)> = requeue
            .next
            .iter()
            .map(|entry| (entry.uri.as_str(), entry.by_hand))
            .collect();
        assert_eq!(
            next,
            [
                ("spotify:track:next", false),
                ("spotify:track:after", false)
            ]
        );
    }
}
