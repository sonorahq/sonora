//! The core's half of playing Apple Music. Apple's tracks are protected, and on the phone the only
//! players that may open them are Apple's. The app keeps a hidden web view on music.apple.com,
//! signed in with the listener's own session, and `webplayer.js` drives the MusicKit player that
//! page carries. This file turns that into a `music::Player` like any provider's, so the queue in
//! `player.rs` does not know the difference. The phone's own player comes first where it may play
//! (see `systemplayer.rs`), and the page takes what that one cannot.
//!
//! What sounds never passes through Sonora, so the equalizer and the normalisation do not reach it.

use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Result;
use music::{
    Encoding, Normalisation, PlaybackEvent, Player, TrackId, TrackSignal, Tuning, Unplayable,
};
use serde::Deserialize;
use tokio::sync::mpsc::UnboundedSender;

use crate::Sonora;
use crate::player::Command;

/// The page the web view stays on. It is one of the lighter ones of Apple's web player.
const PAGE: &str = "https://music.apple.com/us/search";
/// Where the account's cookie belongs.
const COOKIE_DOMAIN: &str = ".music.apple.com";
const COOKIE: &str = "media-user-token";
/// Where a plan that streams full songs is sold.
const UPGRADE: &str = "https://music.apple.com/subscribe";
/// How long a song may take to be heard, a page that has to open first included.
const PATIENCE: Duration = Duration::from_secs(45);
/// How long the page stays open after the queue moved to another provider.
const LINGER: Duration = Duration::from_secs(180);

/// The page Apple's web player runs in, and what makes it the listener's.
#[derive(Clone, uniffi::Record)]
pub struct WebPlayerPage {
    pub url: String,
    pub cookie: String,
    pub cookie_domain: String,
    /// The account's token. It never goes into a log.
    pub token: String,
    /// What runs before the page's own scripts on everything it loads.
    pub script: String,
}

/// What the phone's audio output is needed for by one of Apple's players, the page or the phone's own.
/// Both sound from a process of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AppleOutput {
    /// It is about to sound or does. The app has to stay awake and must not take the output.
    Sounding,
    /// It holds a paused song.
    Paused,
    /// It is done. The output is Sonora's own again by the time the call returns.
    Released,
}

/// The web view that plays Apple Music. The core calls it from its own threads and in order.
/// `open_page` and `run` may return before the page has done anything.
#[uniffi::export(with_foreign)]
pub trait WebPlayer: Send + Sync {
    /// Opens the page in a fresh web view, in place of any that is open.
    fn open_page(&self, page: WebPlayerPage);
    /// Runs a script in the open page.
    fn run(&self, script: String);
    fn output(&self, needed: AppleOutput);
    fn close_page(&self);
}

/// What the page reports. `serial` names the load a report is about.
#[derive(Debug, Deserialize)]
#[serde(tag = "what", rename_all = "lowercase")]
enum Report {
    Ready {
        authorized: bool,
        version: String,
    },
    Broken {
        message: String,
    },
    Playing {
        serial: u64,
        at: f64,
    },
    Paused {
        serial: u64,
        at: f64,
    },
    Waiting {
        serial: u64,
        at: f64,
    },
    Position {
        serial: u64,
        at: f64,
    },
    Seeked {
        serial: u64,
        at: f64,
    },
    Length {
        serial: u64,
        length: f64,
    },
    Bitrate {
        serial: u64,
        kbps: u32,
    },
    Ended {
        serial: u64,
    },
    Failed {
        serial: u64,
        reason: String,
        message: String,
    },
    Button {
        name: String,
        at: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Closed,
    Opening,
    /// Open without the account, which Apple no longer accepts. It would only play previews.
    Refused,
    Ready,
}

/// The song the queue asked for last.
struct Now {
    id: TrackId,
    serial: u64,
    at: Duration,
    /// Whether the listener wants it to sound.
    play: bool,
    /// Whether the open page was handed it.
    sent: bool,
    /// Whether it was heard since it was handed over.
    heard: bool,
}

struct State {
    app: Option<Arc<dyn WebPlayer>>,
    token: String,
    page: Page,
    /// Counts players, so one that was replaced cannot reach the page any more.
    players: u64,
    events: Option<UnboundedSender<PlaybackEvent>>,
    runtime: Option<tokio::runtime::Handle>,
    now: Option<Now>,
    serial: u64,
}

/// The one page and the player that uses it.
struct Bridge(Mutex<State>);

static BRIDGE: LazyLock<Arc<Bridge>> = LazyLock::new(|| Arc::new(Bridge::new()));

/// Makes the player for the account `token` stands for and opens its page. It reports to `events`.
pub(crate) fn player(token: &str, events: UnboundedSender<PlaybackEvent>) -> Remote {
    BRIDGE.player(token, events)
}

/// Opens the page ahead of a song of Apple Music that comes up after one of another provider.
pub(crate) fn warm() {
    BRIDGE.held().open();
}

/// Closes the page and forgets whose it was.
pub(crate) fn forget() {
    let mut state = BRIDGE.held();
    state.close();
    state.token.clear();
}

impl State {
    fn tell(&self, event: PlaybackEvent) {
        if let Some(events) = &self.events {
            events.send(event).ok();
        }
    }

    fn output(&self, needed: AppleOutput) {
        if let Some(app) = &self.app {
            app.output(needed);
        }
    }

    /// Calls the page's player, which only a ready page has.
    fn call(&self, call: &str) {
        if let (Page::Ready, Some(app)) = (self.page, &self.app) {
            app.run(format!("window.sonoraPlayer.{call}; null"));
        }
    }

    fn open(&mut self) {
        let Some(app) = self.app.clone() else { return };
        if self.page != Page::Closed || self.token.is_empty() {
            return;
        }
        log::info!("apple: opening the web player");
        self.page = Page::Opening;
        app.open_page(WebPlayerPage {
            url: PAGE.to_owned(),
            cookie: COOKIE.to_owned(),
            cookie_domain: COOKIE_DOMAIN.to_owned(),
            token: self.token.clone(),
            script: include_str!("webplayer.js").to_owned(),
        });
    }

    fn close(&mut self) {
        if self.page == Page::Closed {
            return;
        }
        self.page = Page::Closed;
        if let Some(now) = &mut self.now {
            now.sent = false;
        }
        if let Some(app) = &self.app {
            app.close_page();
        }
    }

    /// Hands the wanted song to the page, once it is ready for one.
    fn hand_over(&mut self, seamless: bool) {
        if self.page != Page::Ready {
            return;
        }
        let Some(now) = &mut self.now else { return };
        now.sent = true;
        now.heard = false;
        let call = format!(
            "load({}, {}, {}, {}, {seamless})",
            now.serial,
            quoted(&now.id),
            now.at.as_secs_f64(),
            now.play,
        );
        self.call(&call);
    }

    /// Gives up on the wanted song. It stays the wanted one, so a tap on play tries it again.
    fn drop_song(&mut self, event: PlaybackEvent) {
        if let Some(now) = &mut self.now {
            (now.play, now.sent, now.heard) = (false, false, false);
        }
        self.output(AppleOutput::Paused);
        self.tell(event);
    }

    /// The song `serial` names, when it is still the one the page was handed last.
    fn wanted(&mut self, serial: u64) -> Option<&mut Now> {
        self.now
            .as_mut()
            .filter(|now| now.sent && now.serial == serial)
    }
}

impl Bridge {
    fn new() -> Self {
        Self(Mutex::new(State {
            app: None,
            token: String::new(),
            page: Page::Closed,
            players: 0,
            events: None,
            runtime: None,
            now: None,
            serial: 0,
        }))
    }

    fn held(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes the player that has the page from now on. The one before it no longer reaches it.
    fn player(self: &Arc<Self>, token: &str, events: UnboundedSender<PlaybackEvent>) -> Remote {
        let mut state = self.held();
        state.players += 1;
        state.events = Some(events);
        state.runtime = tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| state.runtime.take());
        state.now = None;
        if state.token != token {
            state.close();
            state.token = token.to_owned();
        }
        state.open();
        Remote {
            bridge: self.clone(),
            number: state.players,
        }
    }

    /// Starts `id`, or leaves it paused, in place of whatever the page plays.
    fn load(
        self: &Arc<Self>,
        state: &mut State,
        id: &TrackId,
        at: Duration,
        play: bool,
        seamless: bool,
    ) {
        state.serial += 1;
        let serial = state.serial;
        state.now = Some(Now {
            id: id.clone(),
            serial,
            at,
            play,
            sent: false,
            heard: false,
        });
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
        self.start(state, seamless);
    }

    /// Hands the wanted song over, opening the page when there is none.
    fn start(self: &Arc<Self>, state: &mut State, seamless: bool) {
        let Some(now) = &state.now else { return };
        let (serial, play) = (now.serial, now.play);
        if state.page == Page::Refused {
            return state.drop_song(PlaybackEvent::Gated);
        }
        if play {
            state.output(AppleOutput::Sounding);
            self.watch(state, serial);
        }
        state.open();
        state.hand_over(seamless);
    }

    /// Reports a song that is still silent after [`PATIENCE`] and closes the page that failed it,
    /// so the next song gets a fresh one.
    fn watch(self: &Arc<Self>, state: &State, serial: u64) {
        let Some(runtime) = &state.runtime else {
            return;
        };
        let bridge = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(PATIENCE).await;
            let mut state = bridge.held();
            let page = state.page;
            let silent = |now: &&Now| now.serial == serial && now.play && !now.heard;
            let Some(id) = state.now.as_ref().filter(silent).map(|now| now.id.clone()) else {
                return;
            };
            log::warn!(
                "apple: {id} was not heard in {} s, the page is {page:?}",
                PATIENCE.as_secs()
            );
            state.close();
            state.drop_song(PlaybackEvent::Unavailable {
                id: Some(id),
                cause: Unplayable::TimedOut,
            });
        });
    }

    /// Takes in one report of the page and answers what a button on the lock screen asks for.
    fn heard(&self, message: &str) -> Option<Command> {
        let report = match serde_json::from_str(message) {
            Ok(report) => report,
            Err(error) => {
                log::warn!("apple: the page reported something unreadable: {error}");
                return None;
            }
        };
        let mut state = self.held();
        match report {
            Report::Ready {
                authorized,
                version,
            } => {
                log::info!(
                    "apple: the web player is ready, musickit {version}, signed in: {authorized}"
                );
                if !authorized {
                    state.page = Page::Refused;
                    if state.now.as_ref().is_some_and(|now| now.play) {
                        state.drop_song(PlaybackEvent::Gated);
                    }
                    return None;
                }
                state.page = Page::Ready;
                state.hand_over(false);
            }
            Report::Broken { message } => {
                log::warn!("apple: the web player did not start: {message}");
                state.close();
                if let Some(id) = state
                    .now
                    .as_ref()
                    .filter(|now| now.play)
                    .map(|now| now.id.clone())
                {
                    state.drop_song(PlaybackEvent::Unavailable {
                        id: Some(id),
                        cause: Unplayable::Failed,
                    });
                }
            }
            Report::Playing { serial, at } => {
                let at = seconds(at);
                let now = state.wanted(serial)?;
                (now.at, now.heard) = (at, true);
                let id = Some(now.id.clone());
                state.tell(PlaybackEvent::Playing { id, at });
            }
            Report::Paused { serial, at } => {
                let at = seconds(at);
                let now = state.wanted(serial)?;
                now.at = at;
                let id = Some(now.id.clone());
                state.tell(PlaybackEvent::Paused { id, at });
            }
            Report::Waiting { serial, at } => {
                let id = Some(state.wanted(serial)?.id.clone());
                state.tell(PlaybackEvent::Loading {
                    id,
                    at: seconds(at),
                });
            }
            Report::Position { serial, at } => {
                let at = seconds(at);
                let now = state.wanted(serial)?;
                now.at = at;
                let id = Some(now.id.clone());
                state.tell(PlaybackEvent::Position { id, at });
            }
            Report::Seeked { serial, at } => {
                let at = seconds(at);
                let now = state.wanted(serial)?;
                now.at = at;
                let id = Some(now.id.clone());
                state.tell(PlaybackEvent::Seeked { id, at });
            }
            Report::Length { serial, length } => {
                let id = Some(state.wanted(serial)?.id.clone());
                state.tell(PlaybackEvent::Length {
                    id,
                    duration: seconds(length),
                });
            }
            Report::Bitrate { serial, kbps } => {
                let id = state.wanted(serial)?.id.clone();
                let track = TrackSignal {
                    encoding: Some(Encoding::Aac { kbps }),
                    rate: 44_100,
                    channels: 2,
                    normalisation: Normalisation::Off,
                    direct: true,
                    converted: None,
                };
                state.tell(PlaybackEvent::Signal { id, track });
            }
            Report::Ended { serial } => {
                let id = Some(state.wanted(serial)?.id.clone());
                state.tell(PlaybackEvent::Ended { id });
            }
            Report::Failed {
                serial,
                reason,
                message,
            } => {
                let id = state.wanted(serial)?.id.clone();
                log::warn!("apple: {id} did not play: {reason}: {message}");
                state.drop_song(refusal(&reason, id));
            }
            Report::Button { name, at } => {
                return match name.as_str() {
                    "play" => Some(Command::Resume),
                    "pause" => Some(Command::Pause),
                    "nexttrack" => Some(Command::Next),
                    "previoustrack" => Some(Command::Previous),
                    "seekto" => Some(Command::Seek(seconds(at))),
                    _ => None,
                };
            }
        }
        None
    }

    /// Notes that the page is gone. A song that was sounding goes on in a new page from where it
    /// was, once. A song that never sounded there is given up.
    fn lost(self: &Arc<Self>, why: &str) {
        let mut state = self.held();
        log::warn!("apple: the web player is gone: {why}");
        state.page = Page::Closed;
        let Some(now) = &mut state.now else { return };
        now.sent = false;
        match (now.play, now.heard) {
            (true, true) => self.start(&mut state, false),
            (true, false) => {
                let id = now.id.clone();
                state.drop_song(PlaybackEvent::Unavailable {
                    id: Some(id),
                    cause: Unplayable::TimedOut,
                });
            }
            // a paused song waits for the listener
            (false, _) => {}
        }
    }
}

/// Text or an id as JavaScript spells it.
fn quoted(id: &TrackId) -> String {
    serde_json::Value::String(id.to_string()).to_string()
}

pub(crate) fn seconds(at: f64) -> Duration {
    Duration::try_from_secs_f64(at).unwrap_or_default()
}

/// What MusicKit's word for a failure means for the queue.
fn refusal(reason: &str, id: TrackId) -> PlaybackEvent {
    let id = Some(id);
    match reason {
        "SUBSCRIPTION_ERROR" => PlaybackEvent::Unsubscribed { upgrade: UPGRADE },
        "AUTHORIZATION_ERROR" | "UNAUTHORIZED_ERROR" | "TOKEN_EXPIRED" | "AGE_GATE" => {
            PlaybackEvent::Gated
        }
        // the account already plays on as many devices as its plan allows
        "DEVICE_LIMIT" | "STREAM_UPSELL" | "OUTPUT_RESTRICTED" => PlaybackEvent::Refused,
        "QUOTA_EXCEEDED" | "SERVICE_UNAVAILABLE" => PlaybackEvent::Throttled { id },
        "NETWORK_ERROR" | "BUFFER_STALLED_ERROR" => PlaybackEvent::Unavailable {
            id,
            cause: Unplayable::TimedOut,
        },
        _ => PlaybackEvent::Unavailable {
            id,
            cause: Unplayable::Failed,
        },
    }
}

/// The player that drives the page.
pub(crate) struct Remote {
    bridge: Arc<Bridge>,
    number: u64,
}

impl Remote {
    /// The shared state, unless a newer player took the page over.
    fn state(&self) -> Option<MutexGuard<'_, State>> {
        let state = self.bridge.held();
        (state.players == self.number).then_some(state)
    }
}

impl Player for Remote {
    fn load(&self, track_id: &TrackId, at: Duration, seamless: bool) -> Result<()> {
        track_id.require_provider()?;
        if let Some(mut state) = self.state() {
            self.bridge.load(&mut state, track_id, at, true, seamless);
        }
        Ok(())
    }

    fn load_paused_at(&self, track_id: &TrackId, at: Duration) -> Result<()> {
        track_id.require_provider()?;
        if let Some(mut state) = self.state() {
            self.bridge.load(&mut state, track_id, at, false, false);
        }
        Ok(())
    }

    /// Queues the next song behind the current one in the page. MusicKit fetches it from there on
    /// and goes on to it by itself, which matters with the screen locked: a page in the background
    /// that fell silent may not start again.
    fn preload(&self, track_id: &TrackId, segue: bool) -> Result<()> {
        let id = track_id.require_provider()?;
        if segue
            && let Some(state) = self.state()
            && state.now.as_ref().is_some_and(|now| now.sent)
        {
            state.call(&format!(
                "line({})",
                serde_json::Value::String(id.to_owned())
            ));
        }
        Ok(())
    }

    fn unline(&self) {
        if let Some(state) = self.state() {
            state.call("unline()");
        }
    }

    fn play(&self) {
        let Some(mut state) = self.state() else {
            return;
        };
        let Some(now) = &mut state.now else { return };
        now.play = true;
        match now.sent {
            true => {
                state.output(AppleOutput::Sounding);
                state.call("play()");
            }
            false => self.bridge.start(&mut state, false),
        }
    }

    fn pause(&self) {
        let Some(mut state) = self.state() else {
            return;
        };
        let Some(now) = &mut state.now else { return };
        now.play = false;
        state.call("pause()");
        state.output(AppleOutput::Paused);
    }

    fn stop(&self) {
        let Some(mut state) = self.state() else {
            return;
        };
        state.now = None;
        state.call("stop()");
        state.output(AppleOutput::Released);
    }

    fn seek(&self, position: Duration) {
        let Some(mut state) = self.state() else {
            return;
        };
        let Some(now) = &mut state.now else { return };
        now.at = position;
        match now.sent {
            true => state.call(&format!("seek({})", position.as_secs_f64())),
            false => {
                let id = Some(now.id.clone());
                state.tell(PlaybackEvent::Seeked { id, at: position });
            }
        }
    }

    /// The phone's own volume is the only one a web page has on iOS.
    fn set_gain(&self, _gain: f32) {}

    /// Takes every setting as done, since none of them reaches the page.
    fn retune(&self, _tuning: Tuning) -> bool {
        true
    }
}

impl Drop for Remote {
    /// Leaves the page open for a while, so a queue that comes back to Apple Music does not wait
    /// for it to load again.
    fn drop(&mut self) {
        self.stop();
        let Some(state) = self.state() else { return };
        let (Some(runtime), number, bridge) =
            (state.runtime.clone(), self.number, self.bridge.clone())
        else {
            return;
        };
        drop(state);
        runtime.spawn(async move {
            tokio::time::sleep(LINGER).await;
            let mut state = bridge.held();
            if state.players == number {
                state.close();
            }
        });
    }
}

#[uniffi::export]
impl Sonora {
    /// Names the web view that plays Apple Music. The app calls it once, before anything plays.
    pub fn attach_web_player(&self, player: Arc<dyn WebPlayer>) {
        BRIDGE.held().app = Some(player);
    }

    /// Takes in what the page posted to its `sonora` message handler.
    pub fn web_player_said(&self, message: String) {
        if let Some(command) = BRIDGE.heard(&message) {
            self.player.send(command);
        }
    }

    /// Records that the page could not load or its process died. Not for a page the core closed.
    pub fn web_player_lost(&self, why: String) {
        BRIDGE.lost(&why);
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use super::*;

    /// A web view that only notes what it was asked.
    #[derive(Default)]
    struct Paper(Mutex<Vec<String>>);

    impl Paper {
        fn note(&self, line: String) {
            self.0.lock().unwrap().push(line);
        }

        fn read(&self) -> Vec<String> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    impl WebPlayer for Paper {
        fn open_page(&self, page: WebPlayerPage) {
            self.note(format!("open {}", page.token));
        }

        fn run(&self, script: String) {
            let call = script
                .trim_start_matches("window.sonoraPlayer.")
                .trim_end_matches("; null");
            self.note(call.to_owned());
        }

        fn output(&self, needed: AppleOutput) {
            self.note(format!("{needed:?}"));
        }

        fn close_page(&self) {
            self.note("close".into());
        }
    }

    const READY: &str = r#"{"what":"ready","authorized":true,"version":"3"}"#;
    const START: Duration = Duration::ZERO;

    struct Table {
        bridge: Arc<Bridge>,
        paper: Arc<Paper>,
        player: Box<dyn Player>,
        events: UnboundedReceiver<PlaybackEvent>,
    }

    impl Table {
        fn new() -> Self {
            let paper = Arc::new(Paper::default());
            let bridge = Arc::new(Bridge::new());
            bridge.held().app = Some(paper.clone());
            let (sender, events) = unbounded_channel();
            let player = Box::new(bridge.player("token", sender));
            Self {
                bridge,
                paper,
                player,
                events,
            }
        }

        fn events(&mut self) -> Vec<PlaybackEvent> {
            let mut heard = Vec::new();
            while let Ok(event) = self.events.try_recv() {
                heard.push(event);
            }
            heard
        }
    }

    fn song(id: &str) -> TrackId {
        TrackId::from(id)
    }

    #[tokio::test]
    async fn a_song_waits_for_the_page_and_starts_where_a_seek_left_it() {
        let mut table = Table::new();
        table.player.load(&song("1"), START, false).unwrap();
        table.player.seek(Duration::from_secs(30));
        assert_eq!(table.paper.read(), ["open token", "Sounding"]);
        assert!(table.bridge.heard(READY).is_none());
        assert_eq!(table.paper.read(), [r#"load(1, "1", 30, true, false)"#]);
        table
            .bridge
            .heard(r#"{"what":"playing","serial":1,"at":30.5}"#);
        let at = Duration::from_secs_f64(30.5);
        assert_eq!(
            table.events().last(),
            Some(&PlaybackEvent::Playing {
                id: Some(song("1")),
                at
            })
        );
    }

    #[tokio::test]
    async fn a_report_about_a_song_already_left_is_dropped() {
        let mut table = Table::new();
        table.bridge.heard(READY);
        table.player.load(&song("1"), START, false).unwrap();
        table.player.load(&song("2"), START, false).unwrap();
        table.events();
        table.bridge.heard(r#"{"what":"ended","serial":1}"#);
        assert!(table.events().is_empty());
    }

    #[tokio::test]
    async fn a_page_that_dies_is_opened_again_once() {
        let mut table = Table::new();
        table.bridge.heard(READY);
        table.player.load(&song("1"), START, false).unwrap();
        table
            .bridge
            .heard(r#"{"what":"position","serial":1,"at":12}"#);
        table
            .bridge
            .heard(r#"{"what":"playing","serial":1,"at":12}"#);
        table.paper.read();
        table.events();

        table.bridge.lost("gone");
        table.bridge.heard(READY);
        assert_eq!(
            table.paper.read(),
            ["Sounding", "open token", r#"load(1, "1", 12, true, false)"#]
        );
        table.bridge.lost("gone");
        let event = PlaybackEvent::Unavailable {
            id: Some(song("1")),
            cause: Unplayable::TimedOut,
        };
        assert_eq!(table.events(), [event]);
    }

    #[tokio::test]
    async fn a_song_that_failed_starts_over_on_play() {
        let mut table = Table::new();
        table.bridge.heard(READY);
        table.player.load(&song("1"), START, false).unwrap();
        table
            .bridge
            .heard(r#"{"what":"failed","serial":1,"reason":"SUBSCRIPTION_ERROR","message":""}"#);
        assert_eq!(
            table.events().last(),
            Some(&PlaybackEvent::Unsubscribed { upgrade: UPGRADE })
        );
        table.paper.read();
        table.player.play();
        assert_eq!(
            table.paper.read(),
            ["Sounding", r#"load(1, "1", 0, true, false)"#]
        );
    }

    #[tokio::test]
    async fn an_account_apple_refuses_is_reported_instead_of_playing_previews() {
        let mut table = Table::new();
        table.player.load(&song("1"), START, false).unwrap();
        table
            .bridge
            .heard(r#"{"what":"ready","authorized":false,"version":"3"}"#);
        assert_eq!(table.events().last(), Some(&PlaybackEvent::Gated));
        table.player.load(&song("2"), START, false).unwrap();
        assert_eq!(table.events().last(), Some(&PlaybackEvent::Gated));
    }

    #[tokio::test]
    async fn a_replaced_player_no_longer_reaches_the_page() {
        let mut table = Table::new();
        table.bridge.heard(READY);
        let player: Box<dyn Player> = Box::new(table.bridge.player("token", unbounded_channel().0));
        player.load(&song("2"), START, false).unwrap();
        table.paper.read();
        table.player.pause();
        drop(std::mem::replace(&mut table.player, player));
        assert!(table.paper.read().is_empty());
    }

    #[test]
    fn the_lock_screen_talks_to_the_queue() {
        let bridge = Bridge::new();
        let button =
            |name: &str| bridge.heard(&format!(r#"{{"what":"button","name":"{name}","at":5}}"#));
        assert!(matches!(button("nexttrack"), Some(Command::Next)));
        assert!(
            matches!(button("seekto"), Some(Command::Seek(at)) if at == Duration::from_secs(5))
        );
        assert!(button("hangup").is_none());
    }
}
