//! Scrobbling
//!
//! One entity drives every service at once. [`Scrobbling`] holds a [`ScrobbleRow`] per service, follows
//! [`Playback`] and fans the same listen out to whichever rows are linked and turned on. The
//! provider the track came from hears about it too, so a server such as Navidrome keeps its own
//! play counts and now-playing list. A listen waits in a backlog until its service takes it, so
//! one made offline is sent once the service can be reached.

use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context as _;
use futures::future::join_all;
use gpui::{App, Context, Entity, SharedString, Task};
use logic::live::ListenMode;
use music::{MediaKind, MusicApi, Report, Track, TrackId, TrackSignal};
use rusqlite::OptionalExtension as _;
use scrobble::{self, Account, Audio, Details, KeyRefused, Link, Play, Provider, Secret, Service};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use storage::Database;

use crate::playback::{PlaybackEvent, SoloistPlay};
use crate::{
    AppSettings, Io, Network, Outcome, Outputs, Playback, PlaybackState, Reconnected, Session,
    Toast, Toasts, join,
};
use backlog::{Backlog, Submit};

mod backlog;

/// What the settings row says when a link did not go through. The failure itself is in the log.
const FAILED: &str = "settings-scrobble-failed";
/// What the settings row says when the service refused the API key while linking.
const KEY_REFUSED: &str = "settings-scrobble-key-refused";
/// How often a playing track's position is repeated to its provider, as Plex's own players do,
/// so the server's playhead moves between a start, a pause, a seek and a stop.
const BEAT: Duration = Duration::from_secs(10);
/// How far Soloist's clock has to move from where it should be before it reads as a seek.
const JUMP: Duration = Duration::from_secs(2);
/// The `app_state` key of the id this install sends as its `machine_id`.
const MACHINE_KEY: &str = "scrobble_machine_id";
/// The server kind a Navidrome reports through `MusicApi::server_kind`.
const NAVIDROME: &str = "navidrome";

/// One state report on its way to the provider that served the track.
type Reported = (Arc<dyn MusicApi>, String, Report, Duration);
/// One change of what a service shows as playing, on its way to that service's queue.
type Told = (Account, Now);

/// What a service should show as playing right now.
enum Now {
    /// This play, at this position.
    Playing(Play, Duration),
    /// This play, held at this position, for a service that hears the details of a play.
    Paused(Play, Duration),
    /// Nothing, after a pause or the end of playback.
    Stopped,
}

/// Whether one answer from a service refused the API key. It carries the session it was sent
/// with, so an answer that arrives after the account was replaced is dropped.
struct Verdict {
    service: &'static str,
    session: String,
    refused: bool,
}

/// One service's link as the settings screen sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScrobbleState {
    Off,
    Linking,
    On(SharedString),
    /// Linked, but the service refuses the stored API key, so no listen gets through until the
    /// key's owner fixes it upstream. Last.fm does this to keys whose owner has no Pro.
    Refused,
    Failed(&'static str),
}

/// A service, its link and the sender that link produced.
pub struct ScrobbleRow {
    service: Arc<dyn Service>,
    /// The account stored in the accounts folder, blank when the service was never linked.
    account: Account,
    /// Whether settings leave this service switched on.
    enabled: bool,
    /// Whether the user asked this service to hear the playback details of each listen.
    details: bool,
    state: ScrobbleState,
    /// Whether the current play has already gone to this service. Per row, so one service being
    /// down never costs another its listen.
    sent: bool,
    /// Whether the service refused the stored key on its last answer. Submissions go on, so the
    /// row recovers by itself once the key is accepted again.
    refused: bool,
    /// The queue that tells this service what plays. See [`tell`].
    now: mpsc::UnboundedSender<Told>,
    /// Whether the service was last told that something plays, so a pause, an end or a quit
    /// has a status to take back.
    shown: bool,
    /// Keeps this service's listens and sends them.
    submit: backlog::Sender,
    /// The account the sender was last handed, `None` while it holds the listens back.
    handed: Option<Account>,
}

impl ScrobbleRow {
    pub fn id(&self) -> &'static str {
        self.service.id()
    }

    pub fn link(&self) -> Link {
        self.service.link()
    }

    pub fn signup(&self) -> Option<&'static str> {
        self.service.signup()
    }

    pub fn state(&self) -> &ScrobbleState {
        &self.state
    }

    pub fn linked(&self) -> bool {
        matches!(self.state, ScrobbleState::On(_) | ScrobbleState::Refused)
    }

    pub fn linking(&self) -> bool {
        matches!(self.state, ScrobbleState::Linking)
    }

    /// Whether listens are being submitted. A linked service the user switched off stays linked.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether the service can hear the playback details of each listen, so settings offer the
    /// switch for them.
    pub fn takes_details(&self) -> bool {
        self.service.takes_details()
    }

    /// Whether the service hears the playback details of each listen.
    pub fn details(&self) -> bool {
        self.details
    }

    /// The stored account, which the link dialog fills its fields from.
    pub fn account(&self) -> &Account {
        &self.account
    }

    /// Whether listens go to this service right now.
    fn live(&self) -> bool {
        self.account.linked() && self.enabled
    }

    /// Queues what the service should show as playing.
    fn tell(&mut self, now: Now) {
        self.shown = matches!(now, Now::Playing(..) | Now::Paused(..));
        self.now.send((self.account.clone(), now)).ok();
    }

    /// The play as this service hears it: with `details` when the user asked for them, and
    /// without any otherwise.
    fn spell(&self, play: &Play, details: &Details) -> Play {
        let mut play = play.clone();
        play.details = (self.details && self.service.takes_details()).then(|| details.clone());
        play
    }

    /// Takes back a status this service still shows.
    fn hide(&mut self) {
        if self.shown {
            self.tell(Now::Stopped);
        }
    }

    /// Hands the sender the account while the service is live, or holds the listens back while
    /// it is not. The sender hears only a change, unless `again` asks it to try what waits now.
    fn hand(&mut self, again: bool) {
        let account = self.live().then(|| self.account.clone());
        if !again && account == self.handed {
            return;
        }
        self.handed = account.clone();
        let submit = match account {
            Some(account) => Submit::Account(account),
            None => Submit::Hold,
        };
        self.submit.ask(submit);
    }
}

pub struct Scrobbling {
    playback: Entity<Playback>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    outputs: Entity<Outputs>,
    io: Io,
    rows: Vec<ScrobbleRow>,
    play: Option<Play>,
    /// What only the player knows about the current play, which only the services the user
    /// asked for hear. The sound part is filled once the engine has opened the track.
    details: Details,
    /// The id this install sends as `machine_id`, made once and kept in `app_state`. Empty
    /// until it has been read.
    machine: String,
    current: Option<TrackId>,
    started: SystemTime,
    /// How long the current play has played in the stretches that already ended. Seeks add
    /// nothing, so skipping ahead never earns a listen.
    listened: Duration,
    /// When the stretch playing right now began, `None` while paused or loading.
    since: Option<Instant>,
    /// Whether the current play has already gone to the provider it came from.
    reported: bool,
    /// Where the current track was last heard, for the report that says it stopped.
    position: Duration,
    /// When the provider last heard a report, so the next [`BEAT`] counts from a start, a pause
    /// or a seek.
    told: Instant,
    /// What Soloist played when this entity last looked, and when that was.
    soloist: Option<(SoloistPlay, Instant)>,
    /// The queue that sends state reports one at a time. A segue puts a stop and the next start
    /// back to back, and the start has to land last or the server forgets the new track.
    reports: mpsc::UnboundedSender<Reported>,
    /// Applies what the services' answers say about the stored key. The row tasks hold the
    /// senders, so it runs as long as they do.
    _hearing: Task<()>,
    /// Reads the machine id, or makes and keeps one on the first run.
    _machine: Task<()>,
    link: Option<Task<()>>,
    waiting: Option<AbortHandle>,
}

impl Scrobbling {
    pub fn new(
        playback: Entity<Playback>,
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        outputs: Entity<Outputs>,
        network: &Entity<Network>,
        database: Database,
        cx: &mut Context<Self>,
    ) -> Self {
        let io = Io::global(cx);
        // the network coming back is the likeliest moment for waiting listens to get through
        cx.subscribe(network, |this, _, _: &Reconnected, _| {
            this.rows.iter_mut().for_each(|row| row.hand(true))
        })
        .detach();
        cx.subscribe(&playback, |this, _, event, cx| match event {
            PlaybackEvent::StartedPlayback => this.begin(cx),
            PlaybackEvent::EndedPlayback => this.end(cx),
            PlaybackEvent::Paused | PlaybackEvent::Seeked => this.moved(cx),
        })
        .detach();
        cx.observe(&playback, |this, _, cx| this.tick(cx)).detach();
        // whether a play has earned its listen is checked on every position report
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.tick(cx)).detach();
        cx.on_app_quit(|this, _| this.quit()).detach();

        let (verdicts, mut heard) = mpsc::unbounded_channel::<Verdict>();
        let hearing = cx.spawn(async move |this, cx| {
            while let Some(verdict) = heard.recv().await {
                let applied = this.update(cx, |this, cx| this.judged(verdict, cx));
                if applied.is_err() {
                    break;
                }
            }
        });

        let reading = io.spawn({
            let database = database.clone();
            async move {
                tokio::task::spawn_blocking(move || machine_id(&database))
                    .await
                    .context("cannot read the machine id")?
            }
        });
        let machine = cx.spawn(async move |this, cx| {
            let machine = match join(reading).await {
                Ok(machine) => machine,
                Err(error) => {
                    log::warn!("scrobble: cannot read the machine id: {error:#}");
                    return;
                }
            };
            this.update(cx, |this, _| {
                this.details.machine.clone_from(&machine);
                this.machine = machine;
            })
            .ok();
        });

        let backlog = Backlog::new(database);
        let rows = scrobble::services()
            .into_iter()
            .map(|service| ScrobbleRow {
                now: tell(&io, service.clone(), verdicts.clone()),
                submit: backlog::Sender::new(
                    &io,
                    service.clone(),
                    backlog.clone(),
                    verdicts.clone(),
                ),
                handed: None,
                service,
                account: Account::default(),
                enabled: true,
                details: false,
                state: ScrobbleState::Off,
                sent: false,
                refused: false,
                shown: false,
            })
            .collect();

        let mut scrobbling = Self {
            playback,
            session,
            settings,
            outputs,
            io: io.clone(),
            rows,
            play: None,
            details: Details::default(),
            machine: String::new(),
            current: None,
            started: SystemTime::now(),
            listened: Duration::ZERO,
            since: None,
            reported: false,
            position: Duration::ZERO,
            told: Instant::now(),
            soloist: None,
            reports: send_reports(&io),
            _hearing: hearing,
            _machine: machine,
            link: None,
            waiting: None,
        };
        scrobbling.load(cx);
        scrobbling.rebuild(cx);
        scrobbling
    }

    pub fn rows(&self) -> &[ScrobbleRow] {
        &self.rows
    }

    /// One service's stored account, blank when it was never linked.
    pub fn account(&self, service: &str) -> Account {
        self.rows
            .iter()
            .find(|row| row.id() == service)
            .map(|row| row.account.clone())
            .unwrap_or_default()
    }

    /// Turns the playback details on or off for one service, and tells it what plays again so
    /// its now-playing report follows at once. A paused play stays held only where the details
    /// still go, so turning them off takes the paused status back.
    pub fn set_details(&mut self, service: &str, enabled: bool, cx: &mut Context<Self>) {
        self.settings.update(cx, |settings, cx| {
            settings.set_scrobbling_details(service, enabled, cx)
        });
        self.rebuild(cx);
        if self.play.is_none() {
            return;
        }
        match self.since.is_some() {
            true => self.show(cx),
            false => self.hold(cx),
        }
    }

    /// Turns submissions to one service on or off. The link survives either way, and a service
    /// switched off stops showing the current track.
    pub fn set_enabled(&mut self, service: &str, enabled: bool, cx: &mut Context<Self>) {
        if !enabled && let Some(row) = self.rows.iter_mut().find(|row| row.id() == service) {
            row.hide();
        }
        self.settings.update(cx, |settings, cx| {
            settings.set_scrobbling(service, enabled, cx)
        });
        self.rebuild(cx);
    }

    /// Runs one service's link. A `Link::Browser` or `Link::Keys` service opens the browser from
    /// inside the task, so the row sits in `Linking` until the user comes back or the wait ends.
    pub fn connect(&mut self, service: &str, secret: Secret, cx: &mut Context<Self>) {
        let Some(index) = self.rows.iter().position(|row| row.id() == service) else {
            return;
        };

        self.stop();
        let service = self.rows[index].service.clone();
        self.rows[index].state = ScrobbleState::Linking;
        cx.notify();

        let connecting = self.io.spawn(async move {
            let account = service.connect(secret).await?;
            scrobble::store(service.id(), &account)?;
            anyhow::Ok(account)
        });
        self.waiting = Some(connecting.abort_handle());

        self.link = Some(cx.spawn(async move |this, cx| {
            let linked = join(connecting).await;

            this.update(cx, |this, cx| {
                this.link = None;
                this.waiting = None;
                match linked {
                    Ok(account) => {
                        let id = this.rows[index].id();
                        // the details were agreed for the account linked before, so another
                        // user or server is asked again, while a fresh token for the same one
                        // keeps them
                        let before = &this.rows[index].account;
                        if before.server != account.server || before.name != account.name {
                            this.settings.update(cx, |settings, cx| {
                                settings.set_scrobbling_details(id, false, cx)
                            });
                        }
                        this.rows[index].hide();
                        this.rows[index].account = account;
                        this.rows[index].state = ScrobbleState::Off;
                        this.rows[index].refused = false;
                        this.settings
                            .update(cx, |settings, cx| settings.set_scrobbling(id, true, cx));
                        this.rebuild(cx);
                    }
                    Err(error) => {
                        log::warn!("scrobble: cannot link {}: {error:#}", this.rows[index].id());
                        this.rows[index].state =
                            ScrobbleState::Failed(match KeyRefused::in_error(&error) {
                                true => KEY_REFUSED,
                                false => FAILED,
                            });
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Forgets one service's account and the listens still waiting for it, taking back its status
    /// first while the account can still sign the request. A link still running is dropped first.
    pub fn disconnect(&mut self, service: &str, cx: &mut Context<Self>) {
        self.stop();
        scrobble::forget(service);
        if let Some(row) = self.rows.iter_mut().find(|row| row.id() == service) {
            row.hide();
            row.submit.ask(Submit::Forget);
            row.handed = None;
            row.account = Account::default();
            row.refused = false;
        }
        self.settings.update(cx, |settings, cx| {
            settings.set_scrobbling(service, true, cx);
            // the details were agreed for this account, so the next one is asked again
            settings.set_scrobbling_details(service, false, cx);
        });
        self.rebuild(cx);
    }

    /// Gives up on a link that is still waiting, so the user is not stuck watching a browser tab
    /// they already closed. The row falls back to whatever is stored for it.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.stop();
        for row in &mut self.rows {
            if row.linking() {
                row.state = ScrobbleState::Off;
            }
        }
        self.rebuild(cx);
    }

    /// Drops the running link and its task. The task owns the callback listener, so this frees
    /// the port too.
    fn stop(&mut self) {
        self.link = None;
        if let Some(waiting) = self.waiting.take() {
            waiting.abort();
        }
    }

    /// Reads every service's account from the accounts folder, first moving the ones an older
    /// Sonora left in `settings.json` there. An account that cannot move stays in settings for
    /// the next launch to try again, and its service reads as unlinked until then.
    // TODO(0.52.0): drop the move out of settings.json and only read the accounts.
    fn load(&mut self, cx: &mut Context<Self>) {
        let legacy = self.settings.read(cx).legacy_scrobbling().clone();
        let mut moved = Vec::new();
        for (service, old) in legacy {
            match scrobble::store(&service, &old.account) {
                Ok(()) => {
                    log::info!("scrobble: moved the {service} account out of settings.json");
                    moved.push((service, old.enabled));
                }
                Err(error) => log::warn!(
                    "scrobble: cannot move the {service} account out of settings.json: {error:#}"
                ),
            }
        }
        self.settings.update(cx, |settings, cx| {
            settings.forget_legacy_scrobbling(&moved, cx)
        });

        for row in &mut self.rows {
            row.account = scrobble::load(row.id());
        }
    }

    /// Rereads which services are switched on and rebuilds each row's state. A row in the middle
    /// of a link keeps its state, so turning another service off cannot wipe the one the user is
    /// waiting on.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings.read(cx);

        for row in &mut self.rows {
            row.enabled = settings.scrobbling_on(row.id());
            row.details = settings.scrobbling_details(row.id());
            row.hand(false);
            if row.linking() {
                continue;
            }
            row.state = match (row.account.linked(), row.refused) {
                (true, true) => ScrobbleState::Refused,
                (true, false) => ScrobbleState::On(SharedString::from(row.account.name.clone())),
                (false, _) => ScrobbleState::Off,
            };
        }
        cx.notify();
    }

    /// Applies what a service said about the stored key. The first refusal in a run of them
    /// posts a toast, since a listener rarely looks at the settings row while music plays.
    fn judged(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        let Verdict {
            service,
            session,
            refused,
        } = verdict;
        let Some(row) = self.rows.iter_mut().find(|row| row.id() == service) else {
            return;
        };
        if row.refused == refused || !row.account.linked() || row.account.session != session {
            return;
        }
        row.refused = refused;
        if refused {
            log::warn!("scrobble: {service} refuses the stored api key");
            let name = i18n::lookup(&format!("settings-{service}"), None);
            Toasts::post(
                Toast::new(Outcome::Warning, "toast-scrobble-key-refused")
                    .name(name)
                    .note("toast-scrobble-key-refused-note"),
                cx,
            );
        }
        self.rebuild(cx);
    }

    /// Starts a play and reports it to every live service. A pause and resume of the same track
    /// keeps the original start time, so the listen is timed from when it really began.
    fn begin(&mut self, cx: &mut Context<Self>) {
        let playback = self.playback.read(cx);
        let (track, position) = match playback.soloist(cx) {
            Some(soloist) => (playback.shown_track(cx), soloist.position),
            None => (playback.track().cloned(), playback.position()),
        };
        // a station's song is only what its note says, so no service hears of it, and the song
        // it took over from stops showing as playing
        if ListenMode::of(track.as_ref()).live() {
            if self.current.is_some() {
                self.end(cx);
            }
            return;
        }
        let Some(track) = track else {
            return;
        };
        let resumed = track.id.is_some() && self.current == track.id;
        if !resumed {
            self.current = track.id.clone();
            self.started = SystemTime::now();
            self.listened = Duration::ZERO;
            self.since = None;
            self.reported = false;
            for row in &mut self.rows {
                row.sent = false;
            }
        }
        self.play = played(&track, self.started).map(|play| Play {
            provider: self.provider_of(&track, cx),
            ..play
        });
        self.details = self.describe(&track, cx);
        self.position = position;
        self.listening(true);
        self.report(Report::Playing, cx);
        self.show(cx);
    }

    /// Tells every live service that the current play is playing from the last position heard.
    /// A service that should not hear it takes back whatever it still shows.
    fn show(&mut self, cx: &App) {
        let muted = self.muted(cx);
        for row in &mut self.rows {
            match (&self.play, muted || !row.live()) {
                (Some(play), false) => {
                    let play = row.spell(play, &self.details);
                    row.tell(Now::Playing(play, self.position))
                }
                _ => row.hide(),
            }
        }
    }

    /// Holds the current play at the last position heard on the services that hear its details,
    /// and takes it back from the rest.
    fn hold(&mut self, cx: &App) {
        let muted = self.muted(cx);
        for row in &mut self.rows {
            match (&self.play, muted || !row.live() || !row.details) {
                (Some(play), false) if row.shown && row.service.takes_details() => {
                    let play = row.spell(play, &self.details);
                    row.tell(Now::Paused(play, self.position))
                }
                _ => row.hide(),
            }
        }
    }

    /// What only the player knows about `track` as it starts: the install, why the track came
    /// up and which Navidrome song it is. The sound is filled in by [`Self::hear`] once the
    /// engine has opened it.
    fn describe(&self, track: &Track, cx: &App) -> Details {
        let playback = self.playback.read(cx);
        let navidrome = track
            .id
            .as_ref()
            .and_then(TrackId::provider)
            .filter(|_| {
                self.session
                    .read(cx)
                    .client()
                    .is_some_and(|client| client.server_kind() == Some(NAVIDROME))
            })
            .map(str::to_owned);
        let mut details = Details {
            machine: self.machine.clone(),
            shuffle: self.settings.read(cx).shuffle(),
            queue: playback
                .origin(cx)
                .and_then(|origin| origin.name.as_ref())
                .map(|name| name.to_string())
                .filter(|name| !name.is_empty()),
            navidrome,
            ..Details::default()
        };
        self.hear(&mut details, cx);
        details
    }

    /// Fills in what Sonora's engine reported about the current track's sound, once, and the
    /// device it plays on right now, which can change while the track plays. Nothing is filled
    /// while no engine of Sonora's plays it, and no device when the engine plays to the system's
    /// output by itself. Whether anything changed comes back.
    fn hear(&self, details: &mut Details, cx: &App) -> bool {
        let playback = self.playback.read(cx);
        let Some(Some(signal)) = playback.track_signal() else {
            return false;
        };
        let output = (!signal.direct)
            .then(|| {
                self.outputs
                    .read(cx)
                    .current()
                    .map(|device| device.name.clone())
            })
            .flatten()
            .filter(|name| !name.is_empty());
        let heard = details.audio.is_none();
        if heard {
            details.audio = Some(audio(signal));
        }
        let moved = details.output != output;
        details.output = output;
        heard || moved
    }

    /// The service `track` plays from: its domain, name and public link for a streaming service,
    /// and only its name for a server the user runs, whose address stays private. A file of the
    /// music folder has none.
    fn provider_of(&self, track: &Track, cx: &App) -> Option<Provider> {
        let id = track.id.as_ref()?.provider()?;
        let session = self.session.read(cx);
        let slug = session.provider_slug()?;
        let client = session.client();
        let domain = match music::credentials::kind(slug) {
            "spotify" => Some("spotify.com"),
            "tidal" => Some("tidal.com"),
            "deezer" => Some("deezer.com"),
            "apple" => Some("music.apple.com"),
            "youtube" => Some("music.youtube.com"),
            _ => None,
        };
        let name = match client.as_ref().and_then(|client| client.server_kind()) {
            Some(NAVIDROME) => "Navidrome",
            _ => session.provider_name()?,
        };
        let url = domain
            .and(client)
            .and_then(|client| client.share_url(MediaKind::Track, id));
        Some(Provider {
            domain: domain.map(str::to_owned),
            name: name.to_owned(),
            url,
        })
    }

    /// Reports a pause or a landed seek to the provider, for the track `begin` saw start. A
    /// pause takes the status back from the services, and a seek moves it to the new position.
    /// A track restored paused at launch was never reported, so it stays quiet until it plays.
    fn moved(&mut self, cx: &mut Context<Self>) {
        let (current, playing, position) = self.hearing(cx);
        if self.current.is_none() || !current {
            return;
        }
        self.position = position;
        self.listening(playing);
        match playing {
            true => {
                self.report(Report::Playing, cx);
                self.show(cx);
            }
            false => {
                self.report(Report::Paused, cx);
                self.hold(cx);
            }
        }
    }

    /// Tells the provider the track stopped where it was last heard, since `Playback` has
    /// already reset its position by the time the end arrives, and takes the status back from
    /// the services. The next track, if one follows, shows its own a moment later.
    fn end(&mut self, cx: &mut Context<Self>) {
        self.report(Report::Stopped, cx);
        self.play = None;
        self.details = Details::default();
        self.current = None;
        self.reported = false;
        self.listened = Duration::ZERO;
        self.since = None;
        for row in &mut self.rows {
            row.sent = false;
            row.hide();
        }
    }

    /// Opens or closes the stretch of listening as playback starts or stops moving.
    fn listening(&mut self, playing: bool) {
        match (playing, self.since) {
            (true, None) => self.since = Some(Instant::now()),
            (false, Some(since)) => {
                self.listened += since.elapsed();
                self.since = None;
            }
            _ => {}
        }
    }

    /// How long the current play has actually played, the running stretch included.
    fn time_listened(&self) -> Duration {
        self.listened + self.since.map_or(Duration::ZERO, |since| since.elapsed())
    }

    /// Takes back every status still shown, for the app to wait on as it quits. The wait is
    /// short, so a slow service keeps the track until its status runs out by itself.
    fn quit(&mut self) -> impl Future<Output = ()> + use<> {
        let io = &self.io;
        let stopping: Vec<_> = self
            .rows
            .iter_mut()
            .filter(|row| row.shown)
            .map(|row| {
                row.shown = false;
                let (service, account) = (row.service.clone(), row.account.clone());
                io.spawn(async move {
                    if let Err(error) = service.stopped(&account).await {
                        log::warn!(
                            "scrobble: cannot take the status back from {}: {error:#}",
                            service.id()
                        );
                    }
                })
            })
            .collect();
        async move {
            join_all(stopping).await;
        }
    }

    /// Repeats the position to the provider every [`BEAT`] while the track plays, and submits
    /// the play to every service that has not had it yet, once it has played long enough.
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.follow(cx);
        if self.play.is_none() && self.current.is_none() {
            return;
        }
        let (current, playing, position) = self.hearing(cx);
        let playing = current && playing;
        if current {
            self.position = position;
        }
        self.listening(playing);
        if playing && self.told.elapsed() >= BEAT {
            self.report(Report::Progress, cx);
        }
        // the engine reports the sound a moment after the track starts, and the user can move
        // it to another device, so a service that hears the details is told again of either
        let muted = self.muted(cx);
        let mut details = std::mem::take(&mut self.details);
        let heard = self.play.is_some() && self.hear(&mut details, cx);
        self.details = details;
        if heard
            && playing
            && !muted
            && let Some(play) = self.play.as_ref()
        {
            for row in self.rows.iter_mut().filter(|row| row.shown && row.details) {
                let play = row.spell(play, &self.details);
                row.tell(Now::Playing(play, self.position));
            }
        }
        let played = self.time_listened();
        let Some(play) = self.play.as_ref() else {
            return;
        };
        if !playing || !play.earned(played) {
            return;
        }

        if !self.reported
            && let Some((client, id)) = self.provider(cx)
        {
            self.reported = true;
            let at = play.at;
            self.io.spawn(async move {
                if let Err(error) = client.played(&id, at).await {
                    log::warn!("scrobble: cannot submit the track to its provider: {error:#}");
                }
            });
        }

        for row in &mut self.rows {
            if muted || row.sent || !row.live() || !row.service.earned(play, played) {
                continue;
            }
            row.sent = true;
            row.submit
                .play(row.account.clone(), row.spell(play, &self.details));
        }
    }

    /// Follows Soloist, which plays outside the engine and so reaches this entity only as
    /// redraws. A new song ends the play before it and begins its own once it plays and its
    /// details are read in. A change of play state or a jump of the clock is a pause or a seek.
    /// Soloist letting go ends the play, or hands it to the engine when that holds the same song.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let playback = self.playback.read(cx);
        let now = playback.soloist(cx);
        let engine = playback.track().and_then(|track| track.id.as_ref()) == self.current.as_ref();
        let seen = now.clone().map(|play| (play, Instant::now()));
        let before = std::mem::replace(&mut self.soloist, seen);
        let Some(now) = now else {
            match (before.is_some(), engine) {
                (true, true) => self.moved(cx),
                (true, false) => self.end(cx),
                (false, _) => {}
            }
            return;
        };
        let before = before.filter(|(play, _)| play.id == now.id);
        if before.is_none() && self.current.is_some() {
            self.end(cx);
        }
        if self.current.is_none() {
            if now.playing {
                self.begin(cx);
            }
            return;
        }
        let Some((before, at)) = before else {
            return;
        };
        let expected = match before.playing {
            true => before.position + at.elapsed(),
            false => before.position,
        };
        if before.playing != now.playing || now.position.abs_diff(expected) > JUMP {
            self.moved(cx);
        }
    }

    /// Whether the play `begin` saw start is still what plays, whether it is moving and where it
    /// is, from Soloist while it has playback and from the engine otherwise. `follow` ends a play
    /// as soon as Soloist moves to another song, so any play still running is Soloist's.
    fn hearing(&self, cx: &App) -> (bool, bool, Duration) {
        let playback = self.playback.read(cx);
        if let Some(soloist) = playback.soloist(cx) {
            return (self.current.is_some(), soloist.playing, soloist.position);
        }
        let current = playback.track().and_then(|track| track.id.as_ref()) == self.current.as_ref();
        let playing = *playback.state() == PlaybackState::Playing;
        (current, playing, playback.position())
    }

    /// Whether the current track came from the active provider and the user asked to keep that
    /// provider's plays out of the linked services, usually because it scrobbles them on its own.
    /// Local files always go through, and the provider itself still hears the play.
    fn muted(&self, cx: &App) -> bool {
        let Some(id) = self.current.as_ref() else {
            return false;
        };
        let Some(provider) = self.session.read(cx).provider_slug() else {
            return false;
        };
        !id.is_local() && !self.settings.read(cx).scrobbles(provider)
    }

    /// Sends the provider the current track's state at the last position heard.
    fn report(&mut self, report: Report, cx: &App) {
        self.told = Instant::now();
        let Some((client, id)) = self.provider(cx) else {
            return;
        };
        self.reports.send((client, id, report, self.position)).ok();
    }

    /// The client that serves the current track, and the track's id on it. Local files go to
    /// the local client, which keeps no record and ignores the report. A radio station belongs
    /// to no provider, so none hears of it.
    fn provider(&self, cx: &App) -> Option<(Arc<dyn MusicApi>, String)> {
        let id = self.current.as_ref().filter(|id| !id.is_station())?;
        let session = self.session.read(cx);
        let client = match id.is_local() {
            true => session.local_client(),
            false => session.client(),
        }?;
        Some((client, id.to_string()))
    }
}

/// Tells the entity whether a service took the key, from the answer to one submission. Any other
/// failure says nothing about the key, so it sends nothing.
fn judge(
    verdicts: &mpsc::UnboundedSender<Verdict>,
    service: &'static str,
    account: &Account,
    answer: &anyhow::Result<()>,
) {
    let refused = match answer {
        Ok(()) => false,
        Err(error) if KeyRefused::in_error(error) => true,
        Err(_) => return,
    };
    let session = account.session.clone();
    verdicts
        .send(Verdict {
            service,
            session,
            refused,
        })
        .ok();
}

/// Turns a track into a listen. A track with no artist or no title is not submittable anywhere.
fn played(track: &Track, at: SystemTime) -> Option<Play> {
    let artist = track
        .artist_refs
        .first()
        .map(|artist| artist.name.clone())
        .unwrap_or_else(|| track.artists.clone());
    if artist.is_empty() || track.name.is_empty() {
        return None;
    }

    Some(Play {
        artist,
        title: track.name.clone(),
        album: Some(track.album.clone()).filter(|album| !album.is_empty()),
        duration: track.duration,
        at,
        isrc: track.isrc.clone().filter(|isrc| !isrc.is_empty()),
        track_number: Some(track.track_number).filter(|number| *number > 0),
        provider: None,
        details: None,
    })
}

/// What a track's sound was, from what the engine reported. The file's figures stand for a
/// stream that is the file, and only what its encoding says of itself for one a server
/// converted, since the rate and channels Sonora decodes are then the conversion's.
fn audio(signal: &TrackSignal) -> Audio {
    match signal.converted_from {
        Some(file) => Audio {
            source: Some(file),
            rate: None,
            channels: None,
            delivered: signal.encoding,
        },
        None => Audio {
            source: signal.encoding,
            rate: Some(signal.rate),
            channels: Some(signal.channels),
            delivered: None,
        },
    }
}

/// The id this install sends as its `machine_id`, made the first time it is asked for and kept
/// in `app_state` from then on. It is random, so it names no machine and no person.
fn machine_id(database: &Database) -> anyhow::Result<String> {
    let connection = database.open()?;
    let kept: Option<String> = connection
        .query_row(
            "SELECT value FROM app_state WHERE key = ?1",
            [MACHINE_KEY],
            |row| row.get(0),
        )
        .optional()
        .context("cannot read the machine id")?;
    if let Some(kept) = kept.filter(|kept| !kept.is_empty()) {
        return Ok(kept);
    }
    let made = format!(
        "sonora:{:016x}{:016x}",
        fastrand::u64(..),
        fastrand::u64(..)
    );
    connection
        .execute(
            "INSERT INTO app_state (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO NOTHING",
            [MACHINE_KEY, made.as_str()],
        )
        .context("cannot keep the machine id")?;
    // another writer may have kept one first, and that one wins
    connection
        .query_row(
            "SELECT value FROM app_state WHERE key = ?1",
            [MACHINE_KEY],
            |row| row.get(0),
        )
        .context("cannot read the machine id back")
}

/// Starts the task that sends state reports in the order they were queued. Before each one goes
/// out, a progress report that a newer one already overtook is dropped, so a slow server never
/// holds a pause or a stop behind positions that are out of date. It ends when the entity drops
/// its sender.
fn send_reports(io: &Io) -> mpsc::UnboundedSender<Reported> {
    let (sender, mut queued) = mpsc::unbounded_channel::<Reported>();
    io.spawn(async move {
        let mut pending = VecDeque::new();
        while let Some(first) = queued.recv().await {
            pending.push_back(first);
            loop {
                while let Ok(next) = queued.try_recv() {
                    pending.push_back(next);
                }
                drop_overtaken(&mut pending, |(_, _, report, _)| *report);
                let Some((client, id, report, position)) = pending.pop_front() else {
                    break;
                };
                if let Err(error) = client.report(&id, report, position).await {
                    log::warn!("scrobble: cannot report the track to its provider: {error:#}");
                }
            }
        }
    });
    sender
}

/// Drops every progress report that is not the last in `batch`, since a later report carries a
/// newer position. Starts, pauses and stops stay, in their order.
fn drop_overtaken<T>(batch: &mut VecDeque<T>, report: impl Fn(&T) -> Report) {
    let last = batch.len().saturating_sub(1);
    let mut index = 0;
    batch.retain(|item| {
        let keep = index == last || report(item) != Report::Progress;
        index += 1;
        keep
    });
}

/// Starts the task that tells one service what plays, one call at a time and in the order they
/// were queued, so a late answer can never bring back a status already taken back. Changes that
/// pile up behind a slow call collapse into the newest. It ends when the row drops its sender.
fn tell(
    io: &Io,
    service: Arc<dyn Service>,
    verdicts: mpsc::UnboundedSender<Verdict>,
) -> mpsc::UnboundedSender<Told> {
    let (sender, mut queued) = mpsc::unbounded_channel::<Told>();
    io.spawn(async move {
        while let Some(mut told) = queued.recv().await {
            while let Ok(newer) = queued.try_recv() {
                told = newer;
            }
            let (account, now) = told;
            let answer = match &now {
                Now::Playing(play, position) => {
                    service.now_playing(&account, play, *position).await
                }
                Now::Paused(play, position) => service.paused(&account, play, *position).await,
                Now::Stopped => service.stopped(&account).await,
            };
            if let Err(error) = &answer {
                log::warn!(
                    "scrobble: cannot tell {} what is playing: {error:#}",
                    service.id()
                );
            }
            judge(&verdicts, service.id(), &account, &answer);
        }
    });
    sender
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overtaken_progress_is_dropped() {
        use Report::*;
        let mut batch = VecDeque::from([Playing, Progress, Progress, Paused, Playing, Progress]);
        drop_overtaken(&mut batch, |report| *report);
        assert_eq!(batch, [Playing, Paused, Playing, Progress]);

        let mut batch = VecDeque::from([Progress, Progress, Stopped]);
        drop_overtaken(&mut batch, |report| *report);
        assert_eq!(batch, [Stopped]);

        let mut batch = VecDeque::from([Progress]);
        drop_overtaken(&mut batch, |report| *report);
        assert_eq!(batch, [Progress]);
    }
}
