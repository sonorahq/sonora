//! Plays a Spotify account that Spotify denies every key through Spotify's own app, on this phone or
//! on another device of the account. The desktop's crate carries the commands and the reports, and
//! this file is the engine the queue plays with meanwhile.
//!
//! The queue stays Sonora's. A device gets the playing song with the songs behind it as one list, so
//! it goes on by itself while Sonora sleeps, and its reports move Sonora's queue along. The crate can
//! only start a list, so an edit of the coming songs starts it again where the song is.
//!
//! What sounds never passes through Sonora, so its sound settings do not reach it, and the lock
//! screen belongs to the app that plays.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime};

use anyhow::Result;
use async_trait::async_trait;
use music::connect::{
    Command as Order, Connect, Device, DeviceKind, Event, Mode, QueuedTrack, Repeat, Request,
    Roster, Shuffle, Snapshot, Start, UPCOMING_QUEUE_LIMIT,
};
use music::{
    PlaybackConfig, PlaybackEvent, PlaybackEvents, PlaybackFactory, Player, TrackId, Tuning,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::player::Command;
use crate::webplayer::AppleOutput;
use crate::{CoreError, Sonora, systemplayer};

#[cfg(any(test, debug_assertions))]
pub(crate) mod rehearsal;

/// The service that denies some accounts every key to its songs, on a paid plan or not.
const SPOTIFY: &str = "spotify";
/// How long a device may take to play what it was asked before it counts as gone.
const PATIENCE: Duration = Duration::from_secs(12);
/// How long a device may go on reporting what it did before it was told otherwise.
const SETTLE: Duration = Duration::from_secs(4);
/// How long the account may be without a playing device, as it is while the connection comes back.
const GRACE: Duration = Duration::from_secs(10);
/// How long the queue is left alone before an edit of it goes to the device.
const EDITING: Duration = Duration::from_millis(1200);
/// How often the position is told while a device plays.
const TICK: Duration = Duration::from_millis(500);
/// How close to its end a song counts as played through.
const NEAR_END: Duration = Duration::from_secs(3);
/// How close a reported position has to come to the one asked for.
const SAME_PLACE: Duration = Duration::from_secs(2);
/// How long the queue gets to answer what the device did by itself.
const ANSWER: Duration = Duration::from_secs(2);
/// How long the opened Spotify app has to turn up among the devices.
const OPENING: Duration = Duration::from_secs(45);
/// How often a device gets the same songs before its silence counts as a no.
const TRIES: u32 = 2;
/// How long an app that was listed before it was opened gets to wake up.
const WAKING: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PlaybackDeviceKind {
    Computer,
    Phone,
    Tablet,
    Speaker,
    Tv,
    Other,
}

/// A device of the account that Spotify's own app or a speaker plays on.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PlaybackDevice {
    pub id: String,
    pub name: String,
    pub kind: PlaybackDeviceKind,
}

impl From<&Device> for PlaybackDevice {
    fn from(device: &Device) -> Self {
        let kind = match device.kind {
            DeviceKind::Computer => PlaybackDeviceKind::Computer,
            DeviceKind::Phone => PlaybackDeviceKind::Phone,
            DeviceKind::Tablet => PlaybackDeviceKind::Tablet,
            DeviceKind::Speaker => PlaybackDeviceKind::Speaker,
            DeviceKind::Tv => PlaybackDeviceKind::Tv,
            DeviceKind::Console | DeviceKind::Car | DeviceKind::Other => PlaybackDeviceKind::Other,
        };
        Self {
            id: device.id.clone(),
            name: device.name.clone(),
            kind,
        }
    }
}

/// Hears of the account's devices, from a background thread.
#[uniffi::export(with_foreign)]
pub trait DeviceWatcher: Send + Sync {
    fn devices(&self, devices: Vec<PlaybackDevice>);
}

/// Whether `slug` is an account that may be denied its keys and has devices to turn to.
pub(crate) fn turns_to_devices(slug: &str) -> bool {
    #[cfg(debug_assertions)]
    if rehearsal::slug() == Some(slug) {
        return true;
    }
    slug == SPOTIFY
}

/// The playing song and those behind it, as Sonora's queue has them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Lineup {
    /// The playing song first. Each has the uid of its queue entry.
    pub songs: Vec<QueuedTrack>,
    pub repeat: Repeat,
    /// Whether `songs` is everything a repeated queue goes through, so the device can repeat it.
    pub whole: bool,
}

impl Lineup {
    /// How many songs one hold.
    pub const LIMIT: usize = UPCOMING_QUEUE_LIMIT + 1;

    /// How the device has to repeat a list that is `whole` or not.
    fn flag(&self, whole: bool) -> Repeat {
        match self.repeat {
            Repeat::All if !whole => Repeat::Off,
            repeat => repeat,
        }
    }
}

/// What the device was given.
struct Held {
    device: String,
    songs: Vec<QueuedTrack>,
    whole: bool,
    flag: Repeat,
    /// The song of `songs` the device is at.
    place: usize,
    /// When it was given. A report from before that says nothing about it.
    given: SystemTime,
    /// Until when the device has to report that it took the songs.
    due: Option<Instant>,
}

impl Held {
    /// Which of the songs the device reports. Spotify may play another release of a song under an
    /// id of its own, which the place in the list and the song behind it still give away.
    fn find(&self, state: &Snapshot) -> Option<usize> {
        let id = state.track.as_ref()?.id.as_str();
        let plays = |place: &usize| self.songs.get(*place).is_some_and(|song| song.id == id);
        if let Some(place) = state.index.filter(plays) {
            return Some(place);
        }
        let ahead = self.place..self.songs.len();
        ahead.chain((0..self.place).rev()).find(plays).or_else(|| {
            let place = state
                .index
                .filter(|place| state.context.is_none() && *place < self.songs.len())?;
            let next = state.upcoming.first().map(|song| song.id.as_str());
            (next == self.songs.get(place + 1).map(|song| song.id.as_str())).then_some(place)
        })
    }

    fn is_last(&self) -> bool {
        self.flag == Repeat::Off && self.place + 1 == self.songs.len()
    }

    /// The uids of what the device plays after the current song.
    fn rest(&self) -> impl Iterator<Item = &str> {
        let round = match self.flag {
            Repeat::All => &self.songs[..self.place],
            _ => &[],
        };
        self.songs[self.place + 1..]
            .iter()
            .chain(round)
            .map(|song| song.uid.as_str())
    }
}

/// Where a song is and whether it moves.
#[derive(Clone, Copy)]
struct Clock {
    at: Duration,
    since: Option<Instant>,
}

impl Clock {
    fn standing(at: Duration) -> Self {
        Self { at, since: None }
    }

    fn now(&self) -> Duration {
        self.at + self.since.map_or(Duration::ZERO, |since| since.elapsed())
    }
}

/// The song the queue asked for last.
struct Now {
    id: TrackId,
    /// Whether the listener wants it to sound.
    play: bool,
    /// Whether the queue was told that it sounds.
    told: bool,
}

struct State {
    link: Option<Arc<Connect>>,
    runtime: Option<tokio::runtime::Handle>,
    roster: Roster,
    watcher: Option<Arc<dyn DeviceWatcher>>,
    /// How many wait for the Spotify app to turn up.
    waiting: u32,
    following: bool,
    /// The device that plays the account, and what makes the engine for it.
    chosen: Option<(PlaybackDevice, Arc<dyn PlaybackFactory>)>,
    /// Counts engines, so one that was replaced cannot reach the device any more.
    engines: u64,
    events: Option<UnboundedSender<PlaybackEvent>>,
    lineup: Lineup,
    now: Option<Now>,
    held: Option<Held>,
    clock: Clock,
    /// How long the song lasts, or zero while that is unknown.
    length: Duration,
    /// How often the device got the same songs in a row without playing them.
    tries: u32,
    /// Whether the device last reported that it sounds.
    sounds: bool,
    /// Until when a report of the other play state is late.
    turning: Option<Instant>,
    /// Where a seek goes, and until when places far from it are late.
    seeking: Option<(Duration, Instant)>,
    /// Since when no device of the account plays.
    missing: Option<Instant>,
    /// When the device went on to another song that the queue has not followed to yet.
    ahead: Option<Instant>,
    /// The device that may go on with songs of its own after the last one it was given.
    trailing: Option<String>,
    /// The name of a device that stopped answering, until the queue asked for it.
    lost: Option<String>,
    /// Counts edits of the queue, so only the last of several goes out.
    edits: u64,
}

/// The devices of one account and what Sonora plays on them.
pub(crate) struct Network {
    state: Mutex<State>,
    /// Goes up with every report about the devices.
    reports: watch::Sender<u64>,
}

impl Network {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                link: None,
                runtime: None,
                roster: Roster::default(),
                watcher: None,
                waiting: 0,
                following: false,
                chosen: None,
                engines: 0,
                events: None,
                lineup: Lineup::default(),
                now: None,
                held: None,
                clock: Clock::standing(Duration::ZERO),
                length: Duration::ZERO,
                tries: 0,
                sounds: false,
                turning: None,
                seeking: None,
                missing: None,
                ahead: None,
                trailing: None,
                lost: None,
                edits: 0,
            }),
            reports: watch::Sender::new(0),
        })
    }

    fn held(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the device network of the account's session. A new session brings another one, which
    /// goes on where the last one was. It has to be called inside the runtime.
    pub fn attach(self: &Arc<Self>, link: Arc<Connect>) {
        let mut state = self.held();
        if state
            .link
            .as_ref()
            .is_some_and(|known| Arc::ptr_eq(known, &link))
        {
            return;
        }
        state.runtime = tokio::runtime::Handle::try_current().ok();
        state.following = false;
        if let (Some(events), Some(runtime)) = (link.events(), &state.runtime) {
            runtime.spawn(listen(Arc::downgrade(self), Arc::downgrade(&link), events));
        }
        state.link = Some(link);
        state.follow();
    }

    /// What starts the engine of the chosen device, or nothing while Sonora plays by itself.
    pub fn factory(&self) -> Option<Arc<dyn PlaybackFactory>> {
        self.held()
            .chosen
            .as_ref()
            .map(|(_, factory)| factory.clone())
    }

    /// The device the account plays on instead of Sonora.
    pub fn chosen(&self) -> Option<PlaybackDevice> {
        self.held()
            .chosen
            .as_ref()
            .map(|(device, _)| device.clone())
    }

    /// Has the account play on `device` from the next load on. The engine of another device is
    /// replaced then, which stops that one.
    pub fn choose(self: &Arc<Self>, device: PlaybackDevice) {
        let mut state = self.held();
        state.chosen = Some((device, Arc::new(Factory(self.clone()))));
        state.follow();
    }

    /// Forgets the device, for an account that signs out. An engine that still runs stops by itself.
    pub fn retire(&self) {
        let mut state = self.held();
        (state.chosen, state.watcher) = (None, None);
    }

    /// The device that stopped answering, once after it did.
    pub fn take_lost(&self) -> Option<String> {
        self.held().lost.take()
    }

    /// Tells what plays and what comes, after every change of the queue and before a song loads.
    pub fn line_up(self: &Arc<Self>, lineup: Lineup) {
        let mut state = self.held();
        if state.lineup != lineup {
            state.lineup = lineup;
            self.compare(&mut state);
        }
    }

    /// Sends the queue to the device again when it would play other songs than the queue has. Songs
    /// that only came behind the last one it knows wait until it is through, since a list that
    /// starts again is heard.
    fn compare(self: &Arc<Self>, state: &mut State) {
        let Some(held) = state.held.as_mut().filter(|held| held.due.is_none()) else {
            return;
        };
        let current = held.songs.get(held.place).map(|song| song.uid.as_str());
        if current.is_none() || state.lineup.songs.first().map(|song| song.uid.as_str()) != current
        {
            return;
        }
        let flag = state.lineup.flag(held.whole);
        if std::mem::replace(&mut held.flag, flag) != flag
            && let Some(link) = &state.link
        {
            link.send(Request::Control(held.device.clone(), Order::Repeat(flag)));
        }
        let mut wanted = state.lineup.songs[1..].iter().map(|song| song.uid.as_str());
        state.edits += 1;
        if held.rest().all(|uid| wanted.next() == Some(uid)) {
            return;
        }
        let edit = state.edits;
        self.later(state, EDITING, move |state| {
            if state.edits != edit || state.held.is_none() {
                return;
            }
            if state.now.as_ref().is_some_and(|now| now.play) {
                state.clock = Clock::standing(state.clock.now());
                state.begin();
            } else {
                // It is sent again once the listener plays on, when there is no sound to break.
                state.held = None;
            }
        });
    }

    /// Runs `act` after `wait` unless the engine was replaced meanwhile.
    fn later(
        self: &Arc<Self>,
        state: &State,
        wait: Duration,
        act: impl FnOnce(&mut State) + Send + 'static,
    ) {
        let Some(runtime) = &state.runtime else {
            return;
        };
        let (network, engine) = (self.clone(), state.engines);
        runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            let mut state = network.held();
            if state.engines == engine {
                act(&mut state);
            }
        });
    }

    fn take(self: &Arc<Self>, roster: Roster) {
        let mut state = self.held();
        let devices = |roster: &Roster| {
            roster
                .devices
                .iter()
                .map(PlaybackDevice::from)
                .collect::<Vec<_>>()
        };
        let news = devices(&roster);
        let changed = news != devices(&state.roster);
        state.roster = roster;
        if state.observe() == Seen::Ended {
            self.trail(&state);
        }
        self.compare(&mut state);
        let watcher = state.watcher.clone().filter(|_| changed);
        drop(state);
        self.reports.send_modify(|count| *count += 1);
        if let Some(watcher) = watcher {
            watcher.devices(news);
        }
    }

    /// Stops a device that went on by itself after its last song, unless the queue has another one
    /// for it by then.
    fn trail(self: &Arc<Self>, state: &State) {
        self.later(state, ANSWER, |state| state.cut_trail());
    }

    /// Waits until the Spotify app that was just opened is among the devices. `before` are the
    /// phones listed until then. The only one of them is taken once it had time to wake up.
    async fn arrival(&self, before: &[String]) -> Option<PlaybackDevice> {
        let mut reports = self.reports.subscribe();
        let opened = Instant::now();
        loop {
            let phones: Vec<PlaybackDevice> = {
                let state = self.held();
                state.phones().map(PlaybackDevice::from).collect()
            };
            if let Some(new) = phones.iter().find(|phone| !before.contains(&phone.id)) {
                return Some(new.clone());
            }
            let awake = opened.elapsed() >= WAKING;
            match phones.as_slice() {
                [only] if awake => return Some(only.clone()),
                _ if opened.elapsed() >= OPENING => return None,
                _ => {}
            }
            let wait = if awake { OPENING } else { WAKING }.saturating_sub(opened.elapsed());
            tokio::time::timeout(wait, reports.changed()).await.ok();
        }
    }
}

/// Hands what the device network reports to `network` for as long as `link` is its own.
async fn listen(network: Weak<Network>, link: Weak<Connect>, mut events: UnboundedReceiver<Event>) {
    while let Some(event) = events.recv().await {
        let Some(network) = network.upgrade() else {
            return;
        };
        let own = network
            .held()
            .link
            .as_ref()
            .is_some_and(|own| Weak::ptr_eq(&Arc::downgrade(own), &link));
        if !own {
            return;
        }
        if let Event::Roster(roster) = event {
            network.take(roster);
        }
    }
}

/// What a report came to.
#[derive(PartialEq, Eq)]
enum Seen {
    Nothing,
    /// The device is through with everything it was given.
    Ended,
}

impl State {
    fn tell(&self, event: PlaybackEvent) {
        if let Some(events) = &self.events {
            events.send(event).ok();
        }
    }

    fn control(&self, device: &str, order: Order) {
        if let Some(link) = &self.link {
            link.send(Request::Control(device.to_owned(), order));
        }
    }

    fn phones(&self) -> impl Iterator<Item = &Device> {
        self.roster
            .devices
            .iter()
            .filter(|device| device.kind == DeviceKind::Phone)
    }

    /// Follows the account's devices for as long as somebody needs them, without being one.
    fn follow(&mut self) {
        let wanted = self.watcher.is_some() || self.waiting > 0 || self.chosen.is_some();
        if wanted == self.following {
            return;
        }
        let Some(link) = &self.link else { return };
        self.following = wanted;
        link.send(Request::Mode(if wanted {
            Mode::Observe
        } else {
            Mode::Off
        }));
        if !wanted {
            self.roster = Roster::default();
        }
    }

    fn id(&self) -> Option<TrackId> {
        self.now.as_ref().map(|now| now.id.clone())
    }

    /// Where the song is, which is never past its end.
    fn position(&self) -> Duration {
        let at = self.clock.now();
        match self.length.is_zero() {
            true => at,
            false => at.min(self.length),
        }
    }

    /// Whether the song had nothing left to play by now.
    fn is_over(&self) -> bool {
        !self.length.is_zero() && self.clock.now() + NEAR_END >= self.length
    }

    /// Gives the device the queue from the current song on, which it plays from where the clock is.
    fn begin(&mut self) {
        let (Some(now), Some((device, _))) = (&mut self.now, &self.chosen) else {
            return;
        };
        now.told = false;
        let mut songs = self.lineup.songs.clone();
        let mut whole = self.lineup.whole;
        let id = now.id.to_string();
        if songs.first().is_none_or(|first| first.id != id) {
            (songs, whole) = (vec![QueuedTrack::new(id, false)], false);
        }
        let device = device.id.clone();
        let flag = self.lineup.flag(whole);
        // The device takes the songs by their ids alone.
        let bare = |song: &QueuedTrack| QueuedTrack::new(song.id.clone(), false);
        let state = Snapshot {
            track: songs.first().map(bare),
            upcoming: songs[1..].iter().map(bare).collect(),
            playing: true,
            position: self.clock.now(),
            shuffle: Some(Shuffle::Off),
            repeat: Some(flag),
            ..Default::default()
        };
        systemplayer::output(AppleOutput::Sounding);
        self.control(
            &device,
            Order::Start(Start {
                state: Arc::new(state),
                preserve_queue: true,
                restart: true,
            }),
        );
        self.clock = Clock::standing(self.clock.now());
        (self.sounds, self.turning, self.seeking) = (false, None, None);
        (self.missing, self.ahead, self.trailing) = (None, None, None);
        self.held = Some(Held {
            device,
            songs,
            whole,
            flag,
            place: 0,
            given: SystemTime::now(),
            due: Some(Instant::now() + PATIENCE),
        });
    }

    /// Takes in what the account plays and where.
    fn observe(&mut self) -> Seen {
        if self.now.is_none() {
            return Seen::Nothing;
        }
        let Some(held) = &mut self.held else {
            return Seen::Nothing;
        };
        let Some(elsewhere) = self.roster.elsewhere.clone() else {
            if held.due.is_none() {
                self.missing.get_or_insert_with(Instant::now);
            }
            return Seen::Nothing;
        };
        let (device, state) = (elsewhere.device, elsewhere.state);
        if state
            .stamp
            .is_some_and(|stamp| stamp + SAME_PLACE < held.given)
        {
            return Seen::Nothing;
        }
        let here = device.id == held.device;
        let found = held.find(&state);
        let found = match held.due {
            None => found,
            // The device answers once it plays the list from its start.
            Some(_)
                if here
                    && (found == Some(0) || state.context.is_none() && state.index == Some(0)) =>
            {
                held.due = None;
                self.turning = Some(Instant::now() + SETTLE);
                Some(0)
            }
            Some(_) => return Seen::Nothing,
        };
        let Some(place) = found else {
            if here && held.is_last() && self.is_over() {
                return self.finish();
            }
            self.let_go();
            return Seen::Nothing;
        };
        self.missing = None;
        if !here {
            // The listener moved the music to another device in one of Spotify's apps.
            held.device.clone_from(&device.id);
            if let Some((chosen, _)) = &mut self.chosen {
                *chosen = PlaybackDevice::from(&device);
            }
        }
        let live = state.live_position();
        let sounding = state.playing.then(Instant::now);
        if place != held.place {
            held.place = place;
            let uid = held.songs[place].uid.clone();
            self.clock = Clock {
                at: live,
                since: sounding,
            };
            (self.sounds, self.seeking, self.turning) = (state.playing, None, None);
            self.length = state.duration;
            self.ahead = Some(Instant::now());
            self.tell(PlaybackEvent::Commanded(Order::SelectQueue(uid)));
            return Seen::Nothing;
        }
        if self.ahead.is_some() {
            self.clock = Clock {
                at: live,
                since: sounding,
            };
            self.sounds = state.playing;
            return Seen::Nothing;
        }
        if !state.playing
            && held.is_last()
            && self.is_over()
            && self.now.as_ref().is_some_and(|now| now.play)
        {
            return self.finish();
        }
        self.follow_report(&state, live);
        Seen::Nothing
    }

    /// Takes in a report about the song the queue is at.
    fn follow_report(&mut self, state: &Snapshot, live: Duration) {
        let Some(now) = &mut self.now else { return };
        self.sounds = state.playing;
        let id = Some(now.id.clone());
        let mut events = Vec::new();
        if state.playing {
            self.tries = 0;
        }
        if !state.duration.is_zero() && state.duration != self.length {
            self.length = state.duration;
            events.push(PlaybackEvent::Length {
                id: id.clone(),
                duration: state.duration,
            });
        }
        let since = state.playing.then(Instant::now);
        let late = match self.seeking {
            Some((target, until)) => live.abs_diff(target) > SAME_PLACE && Instant::now() < until,
            None => false,
        };
        if late {
            self.clock.since = since;
        } else {
            self.clock = Clock { at: live, since };
            if self.seeking.take().is_some() {
                events.push(PlaybackEvent::Seeked {
                    id: id.clone(),
                    at: live,
                });
            }
        }
        if state.playing == now.play {
            self.turning = None;
            if now.play {
                if self.seeking.is_none() {
                    events.push(match std::mem::replace(&mut now.told, true) {
                        false => PlaybackEvent::Playing { id, at: live },
                        true => PlaybackEvent::Position { id, at: live },
                    });
                }
            } else {
                events.push(PlaybackEvent::Paused { id, at: live });
            }
        } else if self.turning.is_none() {
            // Somebody pressed a button in the app that plays.
            now.play = state.playing;
            now.told = false;
            let order = if state.playing {
                Order::Play
            } else {
                Order::Pause
            };
            events.push(PlaybackEvent::Commanded(order));
        }
        for event in events {
            self.tell(event);
        }
    }

    /// Ends the last song the device was given.
    fn finish(&mut self) -> Seen {
        let Some(now) = &mut self.now else {
            return Seen::Nothing;
        };
        now.play = false;
        let (id, length) = (Some(now.id.clone()), self.length);
        self.clock = Clock::standing(length);
        self.trailing = self.held.take().map(|held| held.device);
        // The queue takes a song that ends far from its end for one that broke off.
        self.tell(PlaybackEvent::Position {
            id: id.clone(),
            at: length,
        });
        self.tell(PlaybackEvent::Ended { id });
        Seen::Ended
    }

    /// Pauses a device that plays on after its last song.
    fn cut_trail(&mut self) {
        let Some(device) = self.trailing.take() else {
            return;
        };
        let sounds = |elsewhere: &music::connect::Elsewhere| {
            elsewhere.device.id == device && elsewhere.state.playing
        };
        if self.roster.elsewhere.as_ref().is_some_and(sounds) {
            self.control(&device, Order::Pause);
        }
        systemplayer::output(AppleOutput::Paused);
    }

    /// Leaves the device to whoever plays on it now. The next play takes it back.
    fn let_go(&mut self) {
        self.clock = Clock::standing(self.position());
        self.held = None;
        (self.missing, self.ahead) = (None, None);
        if let Some(now) = &mut self.now
            && std::mem::take(&mut now.play)
        {
            now.told = false;
            systemplayer::output(AppleOutput::Paused);
            self.tell(PlaybackEvent::Commanded(Order::Released));
        }
    }

    fn lose(&mut self, why: &str) {
        let name = self
            .chosen
            .as_ref()
            .map(|(device, _)| device.name.clone())
            .unwrap_or_default();
        log::warn!("connect: the device {why}");
        if self.now.as_ref().is_some_and(|now| now.play) {
            self.lost = Some(name);
        }
        self.let_go();
    }

    /// Counts the position on and notices what no report says.
    fn tick(&mut self) -> Seen {
        let time = Instant::now();
        if self
            .held
            .as_ref()
            .and_then(|held| held.due)
            .is_some_and(|due| time >= due)
        {
            self.lose("did not take the songs");
            return Seen::Nothing;
        }
        if self.missing.is_some_and(|since| since.elapsed() >= GRACE) {
            self.lose("is gone");
            return Seen::Nothing;
        }
        self.ahead.take_if(|since| since.elapsed() >= ANSWER);
        let Some(now) = &self.now else {
            return Seen::Nothing;
        };
        let play = now.play;
        if self.turning.take_if(|until| time >= *until).is_some() && play && !self.sounds {
            // A device that sat paused for long takes no more than a new list.
            self.tries += 1;
            match self.tries < TRIES {
                true => self.begin(),
                false => self.lose("stays silent"),
            }
            return Seen::Nothing;
        }
        let Some(held) = self.held.as_ref().filter(|held| held.due.is_none()) else {
            return Seen::Nothing;
        };
        if !play || !self.sounds || self.ahead.is_some() {
            return Seen::Nothing;
        }
        let ends = !self.length.is_zero() && self.clock.now() >= self.length;
        if held.is_last() && ends {
            return self.finish();
        }
        if now.told && self.seeking.is_none() {
            self.tell(PlaybackEvent::Position {
                id: self.id(),
                at: self.position(),
            });
        }
        Seen::Nothing
    }

    /// Takes the load of a song the device went on to by itself. Answers whether it did.
    fn join(&mut self, id: &TrackId, at: Duration) -> bool {
        if self.ahead.is_none() || !at.is_zero() {
            return false;
        }
        let Some(held) = &self.held else { return false };
        let Some(first) = self.lineup.songs.first().filter(|first| *id == *first.id) else {
            return false;
        };
        if held.songs[held.place].uid != first.uid {
            // The device is further on already, and the queue hears of that next.
            return held.songs.iter().any(|song| song.uid == first.uid);
        }
        self.ahead = None;
        self.now = Some(Now {
            id: id.clone(),
            play: self.sounds,
            told: self.sounds,
        });
        if !self.length.is_zero() {
            self.tell(PlaybackEvent::Length {
                id: Some(id.clone()),
                duration: self.length,
            });
        }
        self.tell(match self.sounds {
            true => PlaybackEvent::Playing {
                id: Some(id.clone()),
                at: self.clock.now(),
            },
            false => PlaybackEvent::Commanded(Order::Pause),
        });
        true
    }
}

struct Factory(Arc<Network>);

impl PlaybackFactory for Factory {
    fn start(&self, _config: PlaybackConfig) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
        let (events, incoming) = unbounded_channel();
        let mut state = self.0.held();
        state.engines += 1;
        state.runtime = tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| state.runtime.take());
        state.events = Some(events);
        (state.now, state.held, state.lost) = (None, None, None);
        let number = state.engines;
        if let Some(runtime) = &state.runtime {
            runtime.spawn(count(Arc::downgrade(&self.0), number));
        }
        drop(state);
        (
            Box::new(Remote {
                network: self.0.clone(),
                number,
            }),
            Box::new(Incoming(incoming)),
        )
    }

    fn downloads(&self) -> bool {
        false
    }
}

/// Ticks for the engine `number` until another one takes its place.
async fn count(network: Weak<Network>, number: u64) {
    loop {
        tokio::time::sleep(TICK).await;
        let Some(network) = network.upgrade() else {
            return;
        };
        let mut state = network.held();
        if state.engines != number || state.events.is_none() {
            return;
        }
        if state.tick() == Seen::Ended {
            network.trail(&state);
        }
    }
}

struct Incoming(UnboundedReceiver<PlaybackEvent>);

#[async_trait]
impl PlaybackEvents for Incoming {
    async fn next(&mut self) -> Option<PlaybackEvent> {
        self.0.recv().await
    }
}

/// The engine the queue holds while a device plays.
struct Remote {
    network: Arc<Network>,
    number: u64,
}

impl Remote {
    /// The shared state, unless a newer engine took over.
    fn state(&self) -> Option<MutexGuard<'_, State>> {
        let state = self.network.held();
        (state.engines == self.number).then_some(state)
    }

    fn open(&self, id: &TrackId, at: Duration, play: bool) -> Result<()> {
        id.require_provider()?;
        let Some(mut state) = self.state() else {
            return Ok(());
        };
        if play && state.join(id, at) {
            self.network.compare(&mut state);
            return Ok(());
        }
        state.now = Some(Now {
            id: id.clone(),
            play,
            told: false,
        });
        (state.clock, state.length, state.tries) = (Clock::standing(at), Duration::ZERO, 0);
        if play {
            state.tell(PlaybackEvent::Loading {
                id: Some(id.clone()),
                at,
            });
            state.begin();
        } else {
            state.held = None;
            state.tell(PlaybackEvent::Paused {
                id: Some(id.clone()),
                at,
            });
        }
        Ok(())
    }
}

impl Player for Remote {
    fn load(&self, track_id: &TrackId, at: Duration, _seamless: bool) -> Result<()> {
        self.open(track_id, at, true)
    }

    fn load_paused_at(&self, track_id: &TrackId, at: Duration) -> Result<()> {
        self.open(track_id, at, false)
    }

    /// The device has the next songs already.
    fn preload(&self, _track_id: &TrackId, _segue: bool) -> Result<()> {
        Ok(())
    }

    fn unline(&self) {}

    fn play(&self) {
        let Some(mut state) = self.state() else {
            return;
        };
        let Some(now) = &mut state.now else { return };
        now.play = true;
        now.told = false;
        let Some(device) = state.held.as_ref().map(|held| held.device.clone()) else {
            return state.begin();
        };
        systemplayer::output(AppleOutput::Sounding);
        if state.sounds && state.turning.is_none() {
            let event = PlaybackEvent::Playing {
                id: state.id(),
                at: state.position(),
            };
            if let Some(now) = &mut state.now {
                now.told = true;
            }
            return state.tell(event);
        }
        state.control(&device, Order::Play);
        state.turning = Some(Instant::now() + SETTLE);
    }

    fn pause(&self) {
        let Some(mut state) = self.state() else {
            return;
        };
        let at = state.position();
        state.clock = Clock::standing(at);
        let Some(now) = &mut state.now else { return };
        (now.play, now.told) = (false, false);
        if let Some(held) = &state.held
            && (state.sounds || state.turning.is_some() || held.due.is_some())
        {
            state.control(&held.device, Order::Pause);
            state.turning = Some(Instant::now() + SETTLE);
        }
        systemplayer::output(AppleOutput::Paused);
    }

    fn stop(&self) {
        let Some(mut state) = self.state() else {
            return;
        };
        state.cut_trail();
        // The drop that follows a stop comes late, when the output may be another engine's.
        let Some(now) = state.now.take() else { return };
        if let Some(held) = state.held.take()
            && now.play
        {
            state.control(&held.device, Order::Pause);
        }
        state.ahead = None;
        systemplayer::output(AppleOutput::Released);
    }

    fn seek(&self, position: Duration) {
        let Some(mut state) = self.state() else {
            return;
        };
        let since = state.clock.since.map(|_| Instant::now());
        state.clock = Clock {
            at: position,
            since,
        };
        let play = state.now.as_ref().is_some_and(|now| now.play);
        match state
            .held
            .as_ref()
            .map(|held| (held.device.clone(), held.due.is_some()))
        {
            Some((device, false)) => {
                state.control(&device, Order::Seek(position));
                state.seeking = Some((position, Instant::now() + SETTLE));
            }
            // The device is still fetching the songs for the old place.
            Some(_) if play => state.begin(),
            _ => state.tell(PlaybackEvent::Seeked {
                id: state.id(),
                at: position,
            }),
        }
    }

    /// The device has a volume of its own.
    fn set_gain(&self, _gain: f32) {}

    /// Takes every setting as done, since none of them reaches the device.
    fn retune(&self, _tuning: Tuning) -> bool {
        true
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.stop();
        if let Some(mut state) = self.state() {
            state.events = None;
        }
    }
}

#[uniffi::export]
impl Sonora {
    /// Tells `watcher` which devices of the account `provider` can play in place of Sonora, now and
    /// on every change until `leave_devices`. Answers whether the account has such devices at all.
    pub fn follow_devices(&self, provider: String, watcher: Arc<dyn DeviceWatcher>) -> bool {
        let _inside = self.runtime.enter();
        let Some(network) = self.accounts.network(&provider) else {
            return false;
        };
        let known = {
            let mut state = network.held();
            state.watcher = Some(watcher.clone());
            state.follow();
            state
                .roster
                .devices
                .iter()
                .map(PlaybackDevice::from)
                .collect()
        };
        watcher.devices(known);
        true
    }

    pub fn leave_devices(&self, provider: String) {
        let _inside = self.runtime.enter();
        if let Some(network) = self.accounts.network(&provider) {
            let mut state = network.held();
            state.watcher = None;
            state.follow();
        }
    }

    /// Plays the account `provider` on `device` from now on, the current song first.
    pub fn play_on(&self, provider: String, device: PlaybackDevice) {
        let _inside = self.runtime.enter();
        if let Some(network) = self.accounts.network(&provider) {
            network.choose(device);
            self.player.send(Command::Moved(provider));
        }
    }

    /// Waits for the Spotify app on this phone, which the app opens right after this call, and plays
    /// the account `provider` there. The music has to start while Spotify is in front, since iOS puts
    /// it to sleep soon after. Answers false when it did not turn up.
    pub async fn play_on_this_phone(&self, provider: String) -> Result<bool, CoreError> {
        let (accounts, player) = (self.accounts.clone(), self.player.clone());
        self.run(async move {
            let Some(network) = accounts.network(&provider) else {
                return Ok(false);
            };
            let before: Vec<String> = {
                let mut state = network.held();
                state.waiting += 1;
                state.follow();
                state.phones().map(|phone| phone.id.clone()).collect()
            };
            // Silence of its own keeps Sonora awake behind the other app.
            systemplayer::output(AppleOutput::Sounding);
            let found = network.arrival(&before).await;
            if let Some(device) = &found {
                network.choose(device.clone());
                player.send(Command::Moved(provider));
            } else if !systemplayer::plays() {
                systemplayer::output(AppleOutput::Released);
            }
            let mut state = network.held();
            state.waiting -= 1;
            state.follow();
            Ok(found.is_some())
        })
        .await
    }
}

#[cfg(test)]
mod tests;
