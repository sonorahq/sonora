//! Plays Apple Music with the player iOS keeps for apps, signed in with the phone's own Apple
//! account. It needs the listener's leave and a plan on that account, but no developer token, so
//! how the app was signed does not matter to it. What it cannot play goes to Apple's web player in
//! a hidden page (see `webplayer.rs`), which has the account the listener signed in with here.
//!
//! The system's player runs in a process of its own and keeps a queue. Here that queue is the
//! playing song and at most one after it. The buttons of the lock screen and of headphones act on
//! that queue and never reach the app, so this file works out from what the player does which button
//! was pressed and tells Sonora's queue.
//!
//! What sounds never passes through Sonora, so the equalizer and the normalisation do not reach it.

use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use async_trait::async_trait;
use music::{
    PlaybackConfig, PlaybackEvent, PlaybackEvents, PlaybackFactory, Player, TrackId, Tuning,
    Unplayable,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::Sonora;
use crate::player::Command;
use crate::webplayer::{self, AppleOutput, seconds};

/// How long a song may take to be heard before the page gets it.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long the player may go on reporting what it did before it was told otherwise.
const SETTLE: Duration = Duration::from_secs(2);
/// How far beside the place a seek leads to the player may be once it plays from there.
const ASIDE: Duration = Duration::from_millis(300);
/// How far a report may be from the count since the last one before the log notes it.
const DRIFT: Duration = Duration::from_millis(80);
/// How close to its end a song counts as played through. The player is looked at twice a second.
const NEAR_END: Duration = Duration::from_secs(3);
/// How far into a song the system's button for the previous one still goes back a song.
const STEPS_BACK: Duration = Duration::from_secs(4);
/// How long the queue gets to answer what the player did by itself.
const ANSWER: Duration = Duration::from_secs(2);
/// How many songs in a row may fail before the rest go to the page right away.
const STRIKES: u32 = 3;
/// What the ids of songs start with that only the listener's own library has.
const LIBRARY: &str = "i.";

/// A song as the system's player takes it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SystemSong {
    /// Names this one start or place in line. Reports carry it back.
    pub serial: u64,
    pub id: String,
    /// Whether `id` is one of the listener's library, as an upload has, and not of the catalogue.
    pub library: bool,
}

/// Whether the system's player may be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SystemPlayerStanding {
    Open,
    /// The listener was never asked, and the app is not on screen to ask.
    Later,
    /// The listener said no, or the phone's account has no plan that plays the catalogue.
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SystemPlayerState {
    Playing,
    Paused,
    /// Something else took the output, such as a call.
    Interrupted,
    Stopped,
}

/// What the system's player does at one moment.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct SystemPlayerReport {
    /// The song it is at, or nothing once its queue is empty.
    pub serial: Option<u64>,
    pub state: SystemPlayerState,
    /// Seconds into the song.
    pub at: f64,
    /// Seconds the song lasts, or zero while that is unknown.
    pub length: f64,
}

/// Why the system's player could not start a song.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SystemPlayerTrouble {
    Network,
    /// The account may not play at all.
    Account,
    /// Only this song, such as one the account's country does not have.
    Song,
}

/// The system's player for apps. The core calls it from its own threads and in order. Only
/// `output` has to be done by the time it returns.
#[uniffi::export(with_foreign)]
pub trait SystemPlayer: Send + Sync {
    /// Asks the listener for leave unless that happened before, and answers with
    /// `system_player_stands`.
    fn ask(&self);
    /// Plays `song` from `at` seconds in place of the whole queue.
    fn start(&self, song: SystemSong, at: f64);
    /// Puts `song` behind the playing one in place of what was there, or nothing.
    fn line(&self, song: Option<SystemSong>);
    /// Goes on to the song in line.
    fn advance(&self);
    fn play(&self);
    fn pause(&self);
    fn seek(&self, at: f64);
    /// Empties the queue.
    fn stop(&self);
    fn output(&self, needed: AppleOutput);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    Unasked,
    Asking,
    Open,
    Closed,
}

/// The song the queue asked for last.
struct Now {
    id: TrackId,
    serial: u64,
    at: Duration,
    length: Duration,
    /// When `at` was true.
    seen: Instant,
    /// Whether the listener wants it to sound.
    play: bool,
    /// Whether the player holds it.
    sent: bool,
    /// Whether it was heard since the player got it.
    heard: bool,
    /// Whether the queue was told that it sounds.
    told: bool,
    /// The state the player was told to go to. Reports of another one are late until the moment.
    expects: Option<(SystemPlayerState, Instant)>,
    /// Since when something else has had the output.
    broken: Option<Instant>,
    seeking: Option<Seeking>,
}

/// A seek under way. For a moment the player still names the place it left, and then the new one
/// before anything is heard from there.
struct Seeking {
    target: Duration,
    since: Instant,
    /// The last place the player named that the seek could have led to.
    named: Option<Duration>,
}

impl Seeking {
    fn to(target: Duration) -> Self {
        Self {
            target,
            since: Instant::now(),
            named: None,
        }
    }

    /// Whether the song sounds from the new place, which it does once a place near that one moves on.
    /// After `SETTLE` any place counts.
    fn lands(&mut self, at: Duration) -> bool {
        let waited = self.since.elapsed();
        if waited >= SETTLE {
            return true;
        }
        if at + ASIDE < self.target || at > self.target + waited + ASIDE {
            return false;
        }
        self.named.replace(at).is_some_and(|before| at > before)
    }
}

impl Now {
    fn new(id: TrackId, serial: u64, at: Duration, play: bool) -> Self {
        Self {
            id,
            serial,
            at,
            length: Duration::ZERO,
            seen: Instant::now(),
            play,
            sent: false,
            heard: false,
            told: false,
            expects: None,
            broken: None,
            seeking: None,
        }
    }

    /// Whether the song had nothing left to play by now. The app may have slept since it last
    /// looked, so the time since then counts.
    fn over(&self) -> bool {
        self.length.is_zero() || self.at + self.seen.elapsed() + NEAR_END >= self.length
    }

    fn expect(&mut self, state: SystemPlayerState, patience: Duration) {
        self.expects = Some((state, Instant::now() + patience));
    }
}

/// The song behind the playing one.
struct Lined {
    id: TrackId,
    serial: u64,
    at: Duration,
    playing: bool,
}

struct State {
    app: Option<Arc<dyn SystemPlayer>>,
    standing: Standing,
    /// Whose page plays what the system's player cannot.
    token: String,
    page: Option<webplayer::Remote>,
    /// Whether the page has the current song.
    on_page: bool,
    /// Counts players, so one that was replaced cannot reach the system's any more.
    players: u64,
    events: Option<UnboundedSender<PlaybackEvent>>,
    runtime: Option<tokio::runtime::Handle>,
    now: Option<Now>,
    lined: Option<Lined>,
    /// The song that was in line once the player went on to it before the queue asked.
    ahead: Option<Lined>,
    serial: u64,
    strikes: u32,
}

/// The one system player and whoever uses it.
struct Bridge(Mutex<State>);

static BRIDGE: LazyLock<Arc<Bridge>> = LazyLock::new(|| Arc::new(Bridge::new()));

/// Makes players for an account whose page would sign in with `token`.
pub(crate) fn factory(token: String) -> Arc<dyn PlaybackFactory> {
    Arc::new(Factory {
        bridge: BRIDGE.clone(),
        token,
    })
}

/// Asks for leave to play, as right after a sign-in. An earlier no may have been taken back.
pub(crate) fn ask() {
    let mut state = BRIDGE.held();
    if state.standing == Standing::Closed {
        state.standing = Standing::Unasked;
        state.strikes = 0;
    }
    state.ask();
}

/// Readies whichever player a song of Apple Music that comes up will play in.
pub(crate) fn warm() {
    let closed = {
        let mut state = BRIDGE.held();
        state.ask();
        state.app.is_none() || state.standing == Standing::Closed
    };
    if closed {
        webplayer::warm();
    }
}

/// Whether the system's player has the current song. It wants the next one early, since the lock
/// screen's button for it finds nothing else, and it tells Apple by itself what it plays.
pub(crate) fn plays() -> bool {
    BRIDGE.held().now.as_ref().is_some_and(|now| now.sent)
}

/// Lends the app's audio output to a player outside of it, as Apple's players get it.
pub(crate) fn output(needed: AppleOutput) {
    BRIDGE.held().app(|app| app.output(needed));
}

/// Empties the player and forgets whose page stands behind it.
pub(crate) fn forget() {
    let mut state = BRIDGE.held();
    state.leave();
    state.page = None;
    state.token.clear();
    drop(state);
    webplayer::forget();
}

struct Factory {
    bridge: Arc<Bridge>,
    token: String,
}

impl PlaybackFactory for Factory {
    fn start(&self, _config: PlaybackConfig) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
        let (events, incoming) = unbounded_channel();
        (
            Box::new(self.bridge.player(&self.token, events)),
            Box::new(Incoming(incoming)),
        )
    }

    fn downloads(&self) -> bool {
        false
    }
}

struct Incoming(UnboundedReceiver<PlaybackEvent>);

#[async_trait]
impl PlaybackEvents for Incoming {
    async fn next(&mut self) -> Option<PlaybackEvent> {
        self.0.recv().await
    }
}

impl State {
    fn tell(&self, event: PlaybackEvent) {
        if let Some(events) = &self.events {
            events.send(event).ok();
        }
    }

    fn app(&self, call: impl FnOnce(&dyn SystemPlayer)) {
        if let Some(app) = &self.app {
            call(app.as_ref());
        }
    }

    fn ask(&mut self) {
        if self.standing == Standing::Unasked && self.app.is_some() {
            self.standing = Standing::Asking;
            self.app(|app| app.ask());
        }
    }

    fn next_serial(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    /// Empties whichever player has the song and gives the output back.
    fn leave(&mut self) {
        if std::mem::take(&mut self.on_page)
            && let Some(page) = &self.page
        {
            page.stop();
        }
        self.lined = None;
        let ahead = self.ahead.take().is_some();
        if self.now.take().is_some_and(|now| now.sent || now.heard) || ahead {
            self.app(|app| app.stop());
            self.app(|app| app.output(AppleOutput::Released));
        }
    }

    /// Gives the wanted song to the page.
    fn turn_to_page(&mut self) {
        let Some(now) = &self.now else { return };
        let (id, at, play) = (now.id.clone(), now.at, now.play);
        self.leave();
        if self.page.is_none()
            && let Some(events) = &self.events
        {
            self.page = Some(webplayer::player(&self.token, events.clone()));
        }
        let Some(page) = &self.page else { return };
        self.on_page = true;
        let loaded = match play {
            true => page.load(&id, at, false),
            false => page.load_paused_at(&id, at),
        };
        if let Err(error) = loaded {
            log::warn!("apple: the page does not take {id}: {error:#}");
        }
    }

    /// Notes that the player holds nothing of the song any more.
    fn dropped(&mut self) {
        self.lined = None;
        if let Some(now) = &mut self.now {
            (now.sent, now.told, now.expects, now.seeking) = (false, false, None, None);
        }
    }
}

impl Bridge {
    fn new() -> Self {
        Self(Mutex::new(State {
            app: None,
            standing: Standing::Unasked,
            token: String::new(),
            page: None,
            on_page: false,
            players: 0,
            events: None,
            runtime: None,
            now: None,
            lined: None,
            ahead: None,
            serial: 0,
            strikes: 0,
        }))
    }

    fn held(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn player(self: &Arc<Self>, token: &str, events: UnboundedSender<PlaybackEvent>) -> Remote {
        let mut state = self.held();
        state.leave();
        state.page = None;
        state.players += 1;
        state.events = Some(events);
        state.runtime = tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| state.runtime.take());
        token.clone_into(&mut state.token);
        Remote {
            bridge: self.clone(),
            number: state.players,
        }
    }

    /// Runs `act` with the state after `wait`.
    fn later(
        self: &Arc<Self>,
        state: &State,
        wait: Duration,
        act: impl FnOnce(&Arc<Self>, &mut State) + Send + 'static,
    ) {
        let Some(runtime) = &state.runtime else {
            return;
        };
        let bridge = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            act(&bridge, &mut bridge.held());
        });
    }

    fn load(self: &Arc<Self>, state: &mut State, id: &TrackId, at: Duration, play: bool) {
        if play && self.join(state, id, at) {
            return;
        }
        state.tell(match play {
            true => PlaybackEvent::Loading {
                id: Some(id.clone()),
                at,
            },
            false => PlaybackEvent::Paused {
                id: Some(id.clone()),
                at,
            },
        });
        if std::mem::take(&mut state.on_page)
            && let Some(page) = &state.page
        {
            page.stop();
        }
        let held = state.now.as_ref().is_some_and(|now| now.sent) || state.ahead.is_some();
        if held && !play {
            state.app(|app| app.pause());
        }
        (state.lined, state.ahead) = (None, None);
        let serial = state.next_serial();
        state.now = Some(Now::new(id.clone(), serial, at, play));
        // A song that only waits stays here until the listener plays it, so that nobody is asked
        // for leave at the start of the app.
        if play {
            self.start(state);
        }
    }

    /// Takes the load of a song the player is at already or has in line without a new queue, which
    /// would break the sound. Answers whether it could.
    fn join(self: &Arc<Self>, state: &mut State, id: &TrackId, at: Duration) -> bool {
        let opening = at < SETTLE;
        if let Some(ahead) = state.ahead.take_if(|ahead| opening && ahead.id == *id) {
            let mut now = Now::new(ahead.id, ahead.serial, ahead.at, true);
            now.sent = true;
            now.heard = true;
            now.told = ahead.playing;
            let id = Some(now.id.clone());
            if ahead.playing {
                state.tell(PlaybackEvent::Playing { id, at: now.at });
            } else {
                now.expect(SystemPlayerState::Playing, SETTLE);
                state.tell(PlaybackEvent::Loading { id, at: now.at });
                state.app(|app| app.output(AppleOutput::Sounding));
                state.app(|app| app.play());
            }
            state.now = Some(now);
            return true;
        }
        if state.on_page
            || state.ahead.is_some()
            || !state.now.as_ref().is_some_and(|now| now.sent && now.heard)
        {
            return false;
        }
        if let Some(lined) = state.lined.take_if(|lined| opening && lined.id == *id) {
            let mut now = Now::new(lined.id, lined.serial, Duration::ZERO, true);
            now.sent = true;
            now.expect(SystemPlayerState::Playing, PATIENCE);
            state.tell(PlaybackEvent::Loading {
                id: Some(now.id.clone()),
                at: Duration::ZERO,
            });
            state.app(|app| app.output(AppleOutput::Sounding));
            state.app(|app| app.advance());
            self.watch(state, now.serial);
            state.now = Some(now);
            return true;
        }
        // The lock screen let a song go on that the queue takes for one to load again.
        if let Some(now) = &mut state.now
            && now.id == *id
            && now.play
            && !now.told
            && now.expects.is_none()
            && now.at.abs_diff(at) < SETTLE
        {
            now.told = true;
            let event = PlaybackEvent::Playing {
                id: Some(id.clone()),
                at: now.at,
            };
            state.tell(event);
            return true;
        }
        false
    }

    /// Hands the wanted song to the system's player, asking for leave first, or to the page.
    fn start(self: &Arc<Self>, state: &mut State) {
        if state.app.is_none() || state.standing == Standing::Closed {
            return state.turn_to_page();
        }
        state.ask();
        if state.standing != Standing::Open {
            return;
        }
        let Some(now) = &mut state.now else { return };
        (now.sent, now.heard, now.told, now.seeking) = (true, false, false, None);
        now.expect(SystemPlayerState::Playing, PATIENCE);
        let (serial, at) = (now.serial, now.at);
        let song = song(&now.id, serial);
        state.app(|app| app.output(AppleOutput::Sounding));
        state.app(|app| app.start(song, at.as_secs_f64()));
        self.watch(state, serial);
    }

    /// Gives a song that is still silent after [`PATIENCE`] to the page.
    fn watch(self: &Arc<Self>, state: &State, serial: u64) {
        self.later(state, PATIENCE, move |_, state| {
            let silent = |now: &Now| now.serial == serial && now.play && now.sent && !now.heard;
            if state.now.as_ref().is_some_and(silent) {
                log::warn!(
                    "apple: the phone's player stayed silent for {} s",
                    PATIENCE.as_secs()
                );
                state.strike();
                state.turn_to_page();
            }
        });
    }

    /// Plays the song on from where it was when the queue had no other answer to a button that
    /// made the player drop it, such as the one for the next song at the end of the queue.
    fn restore(self: &Arc<Self>, state: &State) {
        let Some(serial) = state.now.as_ref().map(|now| now.serial) else {
            return;
        };
        self.later(state, ANSWER, move |bridge, state| {
            if state
                .now
                .as_ref()
                .is_some_and(|now| now.serial == serial && now.play && !now.sent)
            {
                bridge.start(state);
            }
        });
    }

    fn stands(self: &Arc<Self>, standing: SystemPlayerStanding) {
        let mut state = self.held();
        log::info!("apple: the phone's player stands {standing:?}");
        let waits = state.now.as_ref().is_some_and(|now| now.play && !now.sent) && !state.on_page;
        state.standing = match standing {
            SystemPlayerStanding::Open => Standing::Open,
            SystemPlayerStanding::Later => Standing::Unasked,
            SystemPlayerStanding::Closed => Standing::Closed,
        };
        match state.standing {
            _ if !waits => {}
            Standing::Open => self.start(&mut state),
            _ => state.turn_to_page(),
        }
    }

    fn failed(&self, serial: u64, trouble: SystemPlayerTrouble, why: &str) {
        let mut state = self.held();
        let Some(now) = state
            .now
            .as_mut()
            .filter(|now| now.sent && now.serial == serial)
        else {
            return;
        };
        log::warn!(
            "apple: the phone's player cannot start {}: {trouble:?}: {why}",
            now.id
        );
        match trouble {
            SystemPlayerTrouble::Network => {
                now.play = false;
                let id = Some(now.id.clone());
                state.dropped();
                state.app(|app| app.output(AppleOutput::Paused));
                state.tell(PlaybackEvent::Unavailable {
                    id,
                    cause: Unplayable::TimedOut,
                });
            }
            SystemPlayerTrouble::Account => {
                state.standing = Standing::Closed;
                state.turn_to_page();
            }
            SystemPlayerTrouble::Song => {
                state.strike();
                state.turn_to_page();
            }
        }
    }

    /// Takes in what the player does and answers what a button outside the app asked for.
    fn said(self: &Arc<Self>, report: SystemPlayerReport) -> Option<Command> {
        let mut state = self.held();
        let state = &mut *state;
        let at = seconds(report.at);
        if let Some(ahead) = &mut state.ahead {
            if report.serial == Some(ahead.serial) {
                (ahead.at, ahead.playing) = (at, report.state == SystemPlayerState::Playing);
            }
            return None;
        }
        let now = state.now.as_mut().filter(|now| now.sent)?;
        if let Some(serial) = report.serial
            && serial != now.serial
        {
            return match state.lined.take_if(|lined| lined.serial == serial) {
                Some(lined) => self.went_on(
                    state,
                    Lined {
                        at,
                        playing: report.state == SystemPlayerState::Playing,
                        ..lined
                    },
                ),
                None if serial > now.serial => self.came_too_late(state),
                // A song before this one. Right after a start it is only a late report.
                None if now.heard && now.expects.is_none() => {
                    state.dropped();
                    self.restore(state);
                    Some(Command::StepBack)
                }
                None => None,
            };
        }
        if let Some((wanted, until)) = now.expects {
            if report.state != wanted && Instant::now() < until {
                return None;
            }
            now.expects = None;
        }
        if report.state == SystemPlayerState::Playing {
            return state.sounds(at, seconds(report.length));
        }
        if !now.heard {
            return None;
        }
        if !now.play {
            if let Some(Seeking { target, .. }) = now
                .seeking
                .take_if(|seek| seek.target.abs_diff(at) < SETTLE)
            {
                now.at = target;
                let event = PlaybackEvent::Seeked {
                    id: Some(now.id.clone()),
                    at: target,
                };
                state.tell(event);
            } else if std::mem::take(&mut now.told) {
                now.at = at;
                let event = PlaybackEvent::Paused {
                    id: Some(now.id.clone()),
                    at,
                };
                state.tell(event);
            }
            return None;
        }
        // The app hears of a call by itself, pauses and goes on after it. This is for what it does
        // not hear of, such as another app that plays.
        if report.state == SystemPlayerState::Interrupted
            && now.broken.get_or_insert_with(Instant::now).elapsed() < SETTLE
        {
            return None;
        }
        self.fell_silent(state, report, at)
    }

    /// The player went on to the song in line, because the one before it ended or because a button
    /// asked for the next one.
    fn went_on(self: &Arc<Self>, state: &mut State, lined: Lined) -> Option<Command> {
        let now = state.now.as_ref()?;
        let (over, id, serial) = (now.over(), now.id.clone(), lined.serial);
        state.ahead = Some(lined);
        // A queue that decides otherwise must not leave the song sounding.
        self.later(state, ANSWER, move |_, state| {
            if state
                .ahead
                .take_if(|ahead| ahead.serial == serial)
                .is_some()
            {
                state.app(|app| app.pause());
                state.dropped();
            }
        });
        if !over {
            return Some(Command::Next);
        }
        state.tell(PlaybackEvent::Ended { id: Some(id) });
        None
    }

    /// The player went on to a song that was taken out of line, before it heard of that. The song
    /// is silenced and the queue says what comes instead.
    fn came_too_late(self: &Arc<Self>, state: &mut State) -> Option<Command> {
        let now = state.now.as_mut()?;
        let (over, id) = (now.over(), now.id.clone());
        now.play &= !over;
        state.app(|app| app.pause());
        state.dropped();
        if over {
            state.tell(PlaybackEvent::Ended { id: Some(id) });
            return None;
        }
        self.restore(state);
        Some(Command::Next)
    }

    /// The player stopped sounding without being told to. At the end of its queue the button for
    /// the next song leaves it paused at the start, and the one for the previous song stops it.
    fn fell_silent(
        self: &Arc<Self>,
        state: &mut State,
        report: SystemPlayerReport,
        at: Duration,
    ) -> Option<Command> {
        let now = state.now.as_mut()?;
        let stopped = report.state == SystemPlayerState::Stopped || report.serial.is_none();
        let rewound = stopped || at + Duration::from_secs(1) < now.at;
        let finished = !now.length.is_zero() && at + Duration::from_millis(500) >= now.length;
        if report.state != SystemPlayerState::Interrupted && (rewound && now.over() || finished) {
            now.play = false;
            let id = Some(now.id.clone());
            state.dropped();
            state.tell(PlaybackEvent::Ended { id });
            return None;
        }
        let asked = match report.state {
            SystemPlayerState::Interrupted => Command::Pause,
            _ if stopped && now.at < STEPS_BACK => Command::Previous,
            _ if stopped => Command::Pause,
            _ if rewound => Command::Next,
            _ => Command::Pause,
        };
        if matches!(asked, Command::Pause) {
            (now.play, now.told) = (false, false);
            if stopped {
                state.dropped();
            } else {
                (now.at, now.seen) = (at, Instant::now());
            }
        } else {
            state.dropped();
            self.restore(state);
        }
        Some(asked)
    }
}

impl State {
    /// Counts a song the player could not start. After a few in a row the page gets the rest.
    fn strike(&mut self) {
        self.strikes += 1;
        if self.strikes >= STRIKES {
            log::warn!(
                "apple: {} songs in a row failed in the phone's player, the page takes over",
                self.strikes
            );
            self.standing = Standing::Closed;
        }
    }

    fn sounds(&mut self, at: Duration, length: Duration) -> Option<Command> {
        let now = self.now.as_mut()?;
        if !now.play {
            (now.play, now.at, now.seen) = (true, at, Instant::now());
            return Some(Command::Resume);
        }
        let id = Some(now.id.clone());
        let mut events = Vec::new();
        if !length.is_zero() && length != now.length {
            now.length = length;
            events.push(PlaybackEvent::Length {
                id: id.clone(),
                duration: length,
            });
        }
        if let Some(seek) = now.seeking.take_if(|seek| seek.lands(at)) {
            log::info!(
                "apple: a seek landed after {} ms, {:+} ms from its place",
                seek.since.elapsed().as_millis(),
                at.as_millis() as i64 - seek.target.as_millis() as i64
            );
            (now.at, now.seen) = (at, Instant::now());
            events.push(PlaybackEvent::Seeked { id: id.clone(), at });
        }
        if now.seeking.is_none() {
            let due = now.at + now.seen.elapsed();
            if now.told && at.abs_diff(due) > DRIFT {
                log::info!(
                    "apple: the player is {:+} ms off the count",
                    at.as_millis() as i64 - due.as_millis() as i64
                );
            }
            (now.at, now.seen) = (at, Instant::now());
            (now.heard, now.broken) = (true, None);
            self.strikes = 0;
            events.push(match std::mem::replace(&mut now.told, true) {
                false => PlaybackEvent::Playing { id, at },
                true => PlaybackEvent::Position { id, at },
            });
        }
        for event in events {
            self.tell(event);
        }
        None
    }
}

fn song(id: &TrackId, serial: u64) -> SystemSong {
    let id = id.to_string();
    SystemSong {
        serial,
        library: id.starts_with(LIBRARY),
        id,
    }
}

/// The player the queue holds.
struct Remote {
    bridge: Arc<Bridge>,
    number: u64,
}

impl Remote {
    /// The shared state, unless a newer player took over.
    fn state(&self) -> Option<MutexGuard<'_, State>> {
        let state = self.bridge.held();
        (state.players == self.number).then_some(state)
    }

    /// Lets the page do `act` when it has the song. Gives the state back otherwise.
    fn unless_on_page(
        &self,
        act: impl FnOnce(&webplayer::Remote),
    ) -> Option<MutexGuard<'_, State>> {
        let state = self.state()?;
        if !state.on_page {
            return Some(state);
        }
        if let Some(page) = &state.page {
            act(page);
        }
        None
    }
}

impl Player for Remote {
    fn load(&self, track_id: &TrackId, at: Duration, seamless: bool) -> Result<()> {
        track_id.require_provider()?;
        let Some(mut state) = self.state() else {
            return Ok(());
        };
        // The page joins songs by itself, so it keeps them while the system's player is no choice.
        if state.on_page
            && state.standing == Standing::Closed
            && let Some(page) = &state.page
        {
            return page.load(track_id, at, seamless);
        }
        self.bridge.load(&mut state, track_id, at, true);
        Ok(())
    }

    fn load_paused_at(&self, track_id: &TrackId, at: Duration) -> Result<()> {
        track_id.require_provider()?;
        if let Some(mut state) = self.state() {
            self.bridge.load(&mut state, track_id, at, false);
        }
        Ok(())
    }

    /// Queues the next song behind the current one, which the player then joins without a gap,
    /// also while the phone is locked.
    fn preload(&self, track_id: &TrackId, segue: bool) -> Result<()> {
        track_id.require_provider()?;
        let mut answer = Ok(());
        let Some(mut state) = self.unless_on_page(|page| answer = page.preload(track_id, segue))
        else {
            return answer;
        };
        if segue && state.now.as_ref().is_some_and(|now| now.sent && now.heard) {
            let serial = state.next_serial();
            state.lined = Some(Lined {
                id: track_id.clone(),
                serial,
                at: Duration::ZERO,
                playing: false,
            });
            state.app(|app| app.line(Some(song(track_id, serial))));
        }
        Ok(())
    }

    fn unline(&self) {
        if let Some(mut state) = self.unless_on_page(|page| page.unline())
            && state.lined.take().is_some()
        {
            state.app(|app| app.line(None));
        }
    }

    fn play(&self) {
        let Some(mut state) = self.unless_on_page(|page| page.play()) else {
            return;
        };
        let Some(now) = &mut state.now else { return };
        now.play = true;
        now.told = false;
        if !now.sent {
            return self.bridge.start(&mut state);
        }
        now.expect(SystemPlayerState::Playing, SETTLE);
        state.app(|app| app.output(AppleOutput::Sounding));
        state.app(|app| app.play());
    }

    fn pause(&self) {
        let Some(mut state) = self.unless_on_page(|page| page.pause()) else {
            return;
        };
        if let Some(ahead) = &mut state.ahead {
            ahead.playing = false;
        }
        let Some(now) = &mut state.now else { return };
        now.play = false;
        if now.sent {
            now.expect(SystemPlayerState::Paused, SETTLE);
            state.app(|app| app.pause());
        }
        state.app(|app| app.output(AppleOutput::Paused));
    }

    fn stop(&self) {
        if let Some(mut state) = self.state() {
            state.leave();
        }
    }

    fn seek(&self, position: Duration) {
        let Some(mut state) = self.unless_on_page(|page| page.seek(position)) else {
            return;
        };
        let Some(now) = &mut state.now else { return };
        (now.at, now.seen) = (position, Instant::now());
        if now.sent && now.heard {
            now.seeking = Some(Seeking::to(position));
            state.app(|app| app.seek(position.as_secs_f64()));
        } else {
            let again = now.sent || now.play;
            let id = Some(now.id.clone());
            state.tell(PlaybackEvent::Seeked { id, at: position });
            // The player is still fetching the song for the old place, or a button made it drop it.
            if again {
                self.bridge.start(&mut state);
            }
        }
    }

    /// The phone's own volume is the only one the system's player has.
    fn set_gain(&self, _gain: f32) {}

    /// Takes every setting as done, since none of them reaches the player.
    fn retune(&self, _tuning: Tuning) -> bool {
        true
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.stop();
        // The page's own drop waits a while before it closes, and has a lock of its own.
        let page = self.state().and_then(|mut state| state.page.take());
        drop(page);
    }
}

#[uniffi::export]
impl Sonora {
    /// Names the system's player. The app calls it once, before anything plays.
    pub fn attach_system_player(&self, player: Arc<dyn SystemPlayer>) {
        BRIDGE.held().app = Some(player);
    }

    /// Answers `SystemPlayer.ask`.
    pub fn system_player_stands(&self, standing: SystemPlayerStanding) {
        BRIDGE.stands(standing);
    }

    /// Takes in what the system's player does. The app calls it on every change and twice a second
    /// while something sounds.
    pub fn system_player_said(&self, report: SystemPlayerReport) {
        if let Some(command) = BRIDGE.said(report) {
            self.player.send(command);
        }
    }

    /// Records that the start of the song `serial` names failed.
    pub fn system_player_failed(&self, serial: u64, trouble: SystemPlayerTrouble, why: String) {
        BRIDGE.failed(serial, trouble, &why);
    }
}

#[cfg(test)]
mod tests;
