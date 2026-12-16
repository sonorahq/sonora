//! Scrobbling
//!
//! One entity drives every service at once. [`Scrobbling`] holds a [`ScrobbleRow`] per service, follows
//! [`Playback`] and fans the same listen out to whichever rows are linked and turned on. The
//! provider the track came from hears about it too, so a server such as Navidrome keeps its own
//! play counts and now-playing list. A listen waits in a backlog until its service takes it, so
//! one made offline is sent once the service can be reached.

use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime};

use futures::future::join_all;
use gpui::{App, Context, Entity, SharedString, Task};
use music::connect::Collection;
use music::features::{PublicService, ServiceIds};
use music::{Cause, MediaKind, MusicApi, RecordingMbid, Report, Stream, Track, TrackId};
use scrobble::{self, Account, KeyRefused, Link, Play, Secret, Service, Source, SourceIds};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinHandle};

use storage::Database;

use crate::devices::collection_of;
use crate::playback::PlaybackEvent;
use crate::{
    AppSettings, Io, Library, LibraryEvent, Network, Outcome, Playback, PlaybackState, Reconnected,
    Reloaded, Session, Shelf, Toast, Toasts, join,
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
/// How close to its end a track has to have been last heard for leaving it to count as having
/// played through, since the position is only read on ticks.
const NEAR_END: Duration = Duration::from_secs(3);
/// How long a temporary failure holds the next favorite change back for one retry.
const FAVORITE_RETRY: Duration = Duration::from_secs(1);

/// One state report on its way to the provider that served the track.
type Reported = (Arc<dyn MusicApi>, String, Report, Duration);
/// One change of what a service shows as playing, on its way to that service's queue.
type Told = (Account, Now);

/// What a service should show as playing right now.
enum Now {
    /// This play, at this position.
    Playing(Box<Play>, Duration),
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
    /// Whether settings opt this service in to receiving favorite changes.
    forward_favorites: bool,
    state: ScrobbleState,
    /// Whether the current play has already gone to this service. Per row, so one service being
    /// down never costs another its listen.
    sent: bool,
    /// Whether the service refused the stored key on its last answer. Submissions go on, so the
    /// row recovers by itself once the key is accepted again.
    refused: bool,
    /// Whether the service was last told that something plays, so a pause, an end or a quit
    /// has a status to take back.
    shown: bool,
    /// The tasks that serve the service, started the first time it has an account.
    lines: Option<Lines>,
    /// One persistent worker per service so a re-enabled change waits for any in-flight request
    /// while disabled, opted-out or superseded changes are dropped. Never enters the listen backlog.
    favorites: Option<Favorites>,
    /// The account the sender was last handed, `None` while it holds the listens back.
    handed: Option<Account>,
}

/// The two queues a linked service is served through, each with a task behind it. Dropping them
/// lets both tasks finish what was queued and end.
struct Lines {
    /// The queue that tells this service what plays. See [`tell`].
    now: mpsc::UnboundedSender<Told>,
    /// Keeps this service's listens and sends them.
    submit: backlog::Sender,
}

/// One queued favorite change tagged with the generation and account that created it.
struct FavoriteChange {
    generation: u64,
    account: Account,
    play: Play,
    saved: bool,
}

/// One service's favorite changes, sent one at a time in order so an already started request
/// completes before a newer change runs and a retried like cannot undo a later unlike.
struct Favorites {
    sender: mpsc::UnboundedSender<FavoriteChange>,
    generation: watch::Sender<u64>,
}

impl Favorites {
    fn new(io: &Io, service: Arc<dyn Service>) -> Self {
        let (sender, mut queued) = mpsc::unbounded_channel::<FavoriteChange>();
        let (generation, mut current) = watch::channel(0u64);
        io.spawn(async move {
            while let Some(change) = queued.recv().await {
                if change.generation != *current.borrow_and_update() {
                    continue;
                }
                let mut answer = service
                    .favorite(&change.account, &change.play, change.saved)
                    .await;
                if answer.as_ref().is_err_and(scrobble::Temporary::in_error)
                    && wait_for_retry(&mut current, change.generation).await
                {
                    answer = service
                        .favorite(&change.account, &change.play, change.saved)
                        .await;
                }
                if let Err(error) = answer {
                    log::warn!(
                        "scrobble: cannot share favorite with {}: {error:#}",
                        service.id()
                    );
                }
            }
        });
        Self { sender, generation }
    }

    /// Discards queued changes and cancels any pending retry without aborting an in-flight call.
    fn clear(&self) {
        self.generation
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    /// Queues a favorite change under the active generation.
    fn send(&self, account: Account, play: Play, saved: bool) {
        let generation = *self.generation.borrow();
        self.sender
            .send(FavoriteChange {
                generation,
                account,
                play,
                saved,
            })
            .ok();
    }
}

impl Drop for Favorites {
    fn drop(&mut self) {
        self.clear();
    }
}

/// What a row needs to start its tasks once its service is linked.
struct Wiring {
    io: Io,
    backlog: Backlog,
    verdicts: mpsc::UnboundedSender<Verdict>,
}

impl ScrobbleRow {
    fn new(service: Arc<dyn Service>) -> Self {
        Self {
            service,
            account: Account::default(),
            enabled: true,
            forward_favorites: false,
            state: ScrobbleState::Off,
            sent: false,
            refused: false,
            shown: false,
            lines: None,
            favorites: None,
            handed: None,
        }
    }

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

    /// The stored account, which the link dialog fills its fields from.
    pub fn account(&self) -> &Account {
        &self.account
    }

    /// Whether listens go to this service right now.
    fn live(&self) -> bool {
        self.account.linked() && self.enabled
    }

    /// Whether favorite changes go to this service right now.
    fn forwards(&self) -> bool {
        self.live() && self.forward_favorites
    }

    /// Discard pending changes even when the listener relinks the same account.
    fn replace_account(&mut self, account: Account) {
        if let Some(favorites) = &self.favorites {
            favorites.clear();
        }
        self.account = account;
    }

    /// Keeps the worker running across toggles so a re-enabled change waits for any request
    /// already in flight, while disabling or opting out discards queued changes and retries.
    fn configure(&mut self, io: &Io, enabled: bool, forward_favorites: bool) {
        self.enabled = enabled;
        self.forward_favorites = forward_favorites;
        if self.forwards() {
            self.favorites
                .get_or_insert_with(|| Favorites::new(io, self.service.clone()));
        } else if let Some(favorites) = &self.favorites {
            favorites.clear();
        }
    }

    /// A library change has its own track, independent of the current play.
    fn favorite(&self, track: &Track, saved: bool) {
        if self.forwards()
            && let Some(queue) = &self.favorites
            && let Some(play) = played(track, SystemTime::now(), None)
        {
            queue.send(self.account.clone(), play, saved);
        }
    }

    /// Starts the tasks that serve this service once it has an account, so a service that was
    /// never linked costs no task at all. They outlive an unlink, so a quick relink queues behind
    /// what the unlink still sends rather than racing it.
    fn start(&mut self, wiring: &Wiring) {
        if self.lines.is_some() || !self.account.linked() {
            return;
        }
        let service = &self.service;
        self.lines = Some(Lines {
            now: tell(&wiring.io, service.clone(), wiring.verdicts.clone()),
            submit: backlog::Sender::new(
                &wiring.io,
                service.clone(),
                wiring.backlog.clone(),
                wiring.verdicts.clone(),
            ),
        });
    }

    /// Queues what the service should show as playing.
    fn tell(&mut self, now: Now) {
        let Some(lines) = &self.lines else {
            return;
        };
        self.shown = matches!(now, Now::Playing(..));
        lines.now.send((self.account.clone(), now)).ok();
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
        if let Some(lines) = &self.lines {
            lines.submit.ask(submit);
        }
    }
}

pub struct Scrobbling {
    playback: Entity<Playback>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    io: Io,
    rows: Vec<ScrobbleRow>,
    play: Option<Play>,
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
    /// The current track's length, which tells a track that played out from one left early.
    length: Duration,
    /// Why the current play began, and why the one before it ended, which is what the next
    /// play begins with.
    began: Cause,
    left: Cause,
    /// The collection the current play was queued from and whether shuffle was on, read when it
    /// began, since the queue may already point elsewhere by the time it ends.
    context: Option<Collection>,
    shuffle: bool,
    /// When the provider last heard a report, so the next [`BEAT`] counts from a start, a pause
    /// or a seek.
    told: Instant,
    /// The queue that sends state reports one at a time, started by the first report. A segue
    /// puts a stop and the next start back to back, and the start has to land last or the server
    /// forgets the new track.
    reports: Option<mpsc::UnboundedSender<Reported>>,
    /// What a row starts its tasks with once its service is linked.
    wiring: Wiring,
    /// Applies what the services' answers say about the stored key. `wiring` holds a sender, so
    /// it runs as long as this entity does.
    _hearing: Task<()>,
    link: Option<Task<()>>,
    waiting: Option<AbortHandle>,
}

impl Scrobbling {
    pub fn new(
        playback: Entity<Playback>,
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        library: &Entity<Library>,
        network: &Entity<Network>,
        database: Database,
        cx: &mut Context<Self>,
    ) -> Self {
        let io = Io::global(cx);
        // Hand-edited opt-outs must also cancel work already queued.
        cx.subscribe(&settings, |this, _, _: &Reloaded, cx| this.rebuild(cx))
            .detach();
        cx.subscribe(library, |this, _, event, _| {
            if let LibraryEvent::TrackFavoriteChanged(track, saved) = event {
                for row in &this.rows {
                    row.favorite(track, *saved);
                }
            }
        })
        .detach();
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
        cx.on_app_quit(|this, cx| this.quit(cx)).detach();

        let (verdicts, mut heard) = mpsc::unbounded_channel::<Verdict>();
        let hearing = cx.spawn(async move |this, cx| {
            while let Some(verdict) = heard.recv().await {
                let applied = this.update(cx, |this, cx| this.judged(verdict, cx));
                if applied.is_err() {
                    break;
                }
            }
        });

        let rows = scrobble::services()
            .into_iter()
            .map(ScrobbleRow::new)
            .collect();

        let mut scrobbling = Self {
            playback,
            session,
            settings,
            io: io.clone(),
            rows,
            play: None,
            current: None,
            started: SystemTime::now(),
            listened: Duration::ZERO,
            since: None,
            reported: false,
            position: Duration::ZERO,
            length: Duration::ZERO,
            began: Cause::Listener,
            left: Cause::Listener,
            context: None,
            shuffle: false,
            told: Instant::now(),
            reports: None,
            wiring: Wiring {
                io,
                backlog: Backlog::new(database),
                verdicts,
            },
            _hearing: hearing,
            link: None,
            waiting: None,
        };
        scrobbling.load();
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
                        this.rows[index].hide();
                        this.rows[index].replace_account(account);
                        this.rows[index].start(&this.wiring);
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
            if let Some(lines) = &row.lines {
                lines.submit.ask(Submit::Forget);
            }
            row.handed = None;
            row.replace_account(Account::default());
            row.refused = false;
        }
        self.settings.update(cx, |settings, cx| {
            settings.set_scrobbling(service, true, cx)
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

    /// Reads every service's account from the accounts folder.
    fn load(&mut self) {
        for row in &mut self.rows {
            row.replace_account(scrobble::load(row.id()));
            row.start(&self.wiring);
        }
    }

    /// Rereads which services are switched on and rebuilds each row's state. A row in the middle
    /// of a link keeps its state, so turning another service off cannot wipe the one the user is
    /// waiting on.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings.read(cx);

        for row in &mut self.rows {
            row.configure(
                &self.io,
                settings.scrobbling_on(row.id()),
                settings.forwards_favorites(row.id()),
            );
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
        // a station's song is only what its note says, so no service hears of it, and the song
        // it took over from stops showing as playing
        if self.playback.read(cx).listen_mode().live() {
            if self.current.is_some() {
                self.end(cx);
            }
            return;
        }
        let Some(track) = self.playback.read(cx).track().cloned() else {
            return;
        };
        let resumed = track.id.is_some() && self.current == track.id;
        if !resumed {
            if self.current.is_some() {
                self.stream(Cause::Skipped, cx);
            }
            let playback = self.playback.read(cx);
            self.context = playback.origin(cx).and_then(collection_of);
            self.shuffle = playback.shown_shuffle(cx);
            self.began = self.left;
            self.length = track.duration;
            self.current = track.id.clone();
            self.started = SystemTime::now();
            self.listened = Duration::ZERO;
            self.since = None;
            self.reported = false;
            for row in &mut self.rows {
                row.sent = false;
            }
        }
        self.play = played(&track, self.started, source(&track, self.session.read(cx)));
        self.position = self.playback.read(cx).position();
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
                    row.tell(Now::Playing(Box::new(play.clone()), self.position))
                }
                _ => row.hide(),
            }
        }
    }

    /// Reports a pause or a landed seek to the provider, for the track `begin` saw start. A
    /// pause takes the status back from the services, and a seek moves it to the new position.
    /// A track restored paused at launch was never reported, so it stays quiet until it plays.
    fn moved(&mut self, cx: &mut Context<Self>) {
        let playback = self.playback.read(cx);
        let id = playback.track().and_then(|track| track.id.as_ref());
        if self.current.is_none() || id != self.current.as_ref() {
            return;
        }
        let playing = *playback.state() == PlaybackState::Playing;
        self.position = playback.position();
        self.listening(playing);
        match playing {
            true => {
                self.report(Report::Playing, cx);
                self.show(cx);
            }
            false => {
                self.report(Report::Paused, cx);
                self.rows.iter_mut().for_each(ScrobbleRow::hide);
            }
        }
    }

    /// Tells the provider the track stopped where it was last heard, since `Playback` has
    /// already reset its position by the time the end arrives, and takes the status back from
    /// the services. The next track, if one follows, shows its own a moment later.
    fn end(&mut self, cx: &mut Context<Self>) {
        if self.current.is_some() {
            self.stream(Cause::Listener, cx);
        }
        self.report(Report::Stopped, cx);
        self.play = None;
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

    /// Hands the provider the current play as one finished stream. A play left within
    /// [`NEAR_END`] of its end counts as played out, whatever moved playback on. The cause is
    /// kept, since the next play begins with it. The returned task is the hand-over, for a quit
    /// to wait on.
    fn stream(&mut self, left: Cause, cx: &App) -> Option<JoinHandle<()>> {
        let finished = !self.length.is_zero() && self.position + NEAR_END >= self.length;
        self.left = match finished {
            true => Cause::Finished,
            false => left,
        };
        let (client, track_id) = self.provider(cx)?;
        let stream = Stream {
            track_id,
            context: self.context.clone(),
            started: self.started,
            ended: SystemTime::now(),
            played: self.time_listened(),
            began: self.began,
            stopped: self.left,
            shuffle: self.shuffle,
        };
        Some(self.io.spawn(async move {
            if let Err(error) = client.streamed(stream).await {
                log::warn!("scrobble: cannot hand the stream to its provider: {error:#}");
            }
        }))
    }

    /// How long the current play has actually played, the running stretch included.
    fn time_listened(&self) -> Duration {
        self.listened + self.since.map_or(Duration::ZERO, |since| since.elapsed())
    }

    /// Takes back every status still shown and hands the provider the play cut short, for the
    /// app to wait on as it quits. The wait is short, so a slow service keeps the track until its
    /// status runs out by itself.
    fn quit(&mut self, cx: &App) -> impl Future<Output = ()> + use<> {
        let streamed = match self.current.is_some() {
            true => self.stream(Cause::Listener, cx),
            false => None,
        };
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
            .chain(streamed)
            .collect();
        async move {
            join_all(stopping).await;
        }
    }

    /// Repeats the position to the provider every [`BEAT`] while the track plays, and submits
    /// the play to every service that has not had it yet, once it has played long enough.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.play.is_none() && self.current.is_none() {
            return;
        }
        let playback = self.playback.read(cx);
        let current = playback.track().and_then(|track| track.id.as_ref()) == self.current.as_ref();
        let playing = current && *playback.state() == PlaybackState::Playing;
        if current {
            self.position = playback.position();
        }
        self.listening(playing);
        if playing && self.told.elapsed() >= BEAT {
            self.report(Report::Progress, cx);
        }
        let played = self.time_listened();
        let threshold = self.settings.read(cx).scrobble_threshold();
        let Some(play) = self.play.as_ref() else {
            return;
        };
        if !playing || !play.earned(played, threshold) {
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

        let muted = self.muted(cx);
        for row in &mut self.rows {
            if muted || row.sent || !row.live() || !row.service.earned(play, played, threshold) {
                continue;
            }
            row.sent = true;
            if let Some(lines) = &row.lines {
                lines.submit.play(row.account.clone(), play.clone());
            }
        }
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
        self.reports
            .get_or_insert_with(|| send_reports(&self.io))
            .send((client, id, report, self.position))
            .ok();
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
fn played(track: &Track, at: SystemTime, source: Option<Source>) -> Option<Play> {
    let artist = track
        .artist_refs
        .first()
        .map(|artist| artist.name.clone())
        .unwrap_or_else(|| track.artists.to_string());
    if artist.is_empty() || track.name.is_empty() {
        return None;
    }

    let recording_mbid = track
        .id
        .as_ref()
        .is_some_and(TrackId::is_local)
        .then(|| {
            track
                .meta
                .recording_mbid
                .as_deref()
                .and_then(RecordingMbid::read)
                .map(String::from)
        })
        .flatten();

    Some(Play {
        artist,
        title: track.name.clone(),
        album: (!track.album.is_empty()).then(|| track.album.to_string()),
        duration: track.duration,
        at,
        isrc: track.meta.isrc.clone().filter(|isrc| !isrc.is_empty()),
        recording_mbid,
        artists: track
            .artist_refs
            .iter()
            .map(|artist| artist.name.clone())
            .filter(|name| !name.is_empty())
            .collect(),
        track_number: (track.track_number > 0).then_some(track.track_number),
        disc_number: (track.disc_number > 0).then_some(track.disc_number),
        source,
    })
}

/// Where `track` played, when it is a song of a public streaming service rather than a file or
/// a song of the listener's own server. A song with no public page, such as an upload to an
/// Apple Music library, counts as the listener's own.
fn source(track: &Track, session: &Session) -> Option<Source> {
    let id = track.id.as_ref()?.provider()?;
    let service = session
        .features_of(Shelf::Streaming)
        .get::<PublicService>()?;
    let client = session.client_of(Shelf::Streaming)?;
    let url = client.share_url(MediaKind::Track, id)?;
    let ids = match service.ids {
        ServiceIds::Page => SourceIds::None,
        ServiceIds::Spotify => SourceIds::Spotify {
            album: track
                .album_id
                .as_ref()
                .filter(|album| !album.is_empty())
                .and_then(|album| client.share_url(MediaKind::Album, album.as_str())),
            artists: track
                .artist_refs
                .iter()
                .filter_map(|artist| artist.id.as_ref())
                .filter_map(|artist| client.share_url(MediaKind::Artist, artist.as_str()))
                .collect(),
        },
        ServiceIds::YouTube => SourceIds::YouTube(id.to_owned()),
    };
    Some(Source {
        domain: service.domain.to_owned(),
        name: session.provider_name().unwrap_or_default().to_owned(),
        url,
        ids,
    })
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

/// Waits out [`FAVORITE_RETRY`] unless `generation` was superseded or dropped, in which case the
/// retry is skipped right away.
async fn wait_for_retry(current: &mut watch::Receiver<u64>, generation: u64) -> bool {
    if *current.borrow_and_update() != generation {
        return false;
    }
    let sleep = tokio::time::sleep(FAVORITE_RETRY);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            biased;
            changed = current.changed() => {
                if changed.is_err() || *current.borrow_and_update() != generation {
                    return false;
                }
            }
            () = &mut sleep => {
                return *current.borrow_and_update() == generation;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use tokio::sync::oneshot;

    const WAIT: Duration = Duration::from_secs(5);
    const SETTLE: Duration = Duration::from_millis(100);
    const PROMPT: Duration = Duration::from_millis(400);

    /// One `Service::favorite` call held open until the test lets it finish.
    struct FavoriteCall {
        session: String,
        title: String,
        recording_mbid: Option<String>,
        saved: bool,
        finish: oneshot::Sender<anyhow::Result<()>>,
    }

    /// Deterministic fake service that pauses each favorite call until the test releases it.
    struct Controlled {
        started: Sender<FavoriteCall>,
        completed: Sender<(String, String, bool)>,
    }

    #[async_trait::async_trait]
    impl Service for Controlled {
        fn id(&self) -> &'static str {
            "controlled"
        }

        fn link(&self) -> Link {
            Link::Token
        }

        async fn connect(&self, _: Secret) -> anyhow::Result<Account> {
            unreachable!()
        }

        async fn scrobble(&self, _: &Account, _: &[Play]) -> anyhow::Result<()> {
            panic!("a favorite must never submit a listen")
        }

        async fn favorite(
            &self,
            account: &Account,
            play: &Play,
            saved: bool,
        ) -> anyhow::Result<()> {
            let (finish, wait) = oneshot::channel();
            self.started
                .send(FavoriteCall {
                    session: account.session.clone(),
                    title: play.title.clone(),
                    recording_mbid: play.recording_mbid.clone(),
                    saved,
                    finish,
                })
                .ok();
            let Ok(result) = wait.await else {
                return Ok(());
            };
            self.completed
                .send((account.session.clone(), play.title.clone(), saved))
                .ok();
            result
        }
    }

    type Completed = Receiver<(String, String, bool)>;

    fn controlled_row() -> (ScrobbleRow, Receiver<FavoriteCall>, Completed) {
        let (started_tx, started_rx) = channel();
        let (completed_tx, completed_rx) = channel();
        let service = Controlled {
            started: started_tx,
            completed: completed_tx,
        };
        (
            ScrobbleRow::new(Arc::new(service)),
            started_rx,
            completed_rx,
        )
    }

    fn account(session: &str) -> Account {
        Account {
            session: session.into(),
            ..Account::default()
        }
    }

    /// Fails the first favorite and records every attempt, including its outcome.
    struct Fake {
        attempts: Sender<(String, u8, bool)>,
        fail: AtomicBool,
    }

    #[async_trait::async_trait]
    impl Service for Fake {
        fn id(&self) -> &'static str {
            "fake"
        }

        fn link(&self) -> Link {
            Link::Token
        }

        async fn connect(&self, _: Secret) -> anyhow::Result<Account> {
            unreachable!()
        }

        async fn scrobble(&self, _: &Account, _: &[Play]) -> anyhow::Result<()> {
            panic!("a favorite must never submit a listen")
        }

        async fn favorite(&self, _: &Account, play: &Play, saved: bool) -> anyhow::Result<()> {
            let failed = self.fail.swap(false, Ordering::SeqCst);
            self.attempts
                .send((play.title.clone(), u8::from(saved), !failed))
                .unwrap();
            if failed {
                return Err(scrobble::Temporary("offline".into()).into());
            }
            Ok(())
        }
    }

    fn fake_row() -> (ScrobbleRow, Receiver<(String, u8, bool)>) {
        let (attempts, received) = channel();
        let service = Fake {
            attempts,
            fail: AtomicBool::new(true),
        };
        (ScrobbleRow::new(Arc::new(service)), received)
    }

    fn track(name: &str) -> Track {
        Track {
            name: name.into(),
            artists: "Artist".into(),
            ..Track::default()
        }
    }

    #[test]
    fn only_live_opted_in_rows_forward_changes_and_retry_in_order() {
        let io = Io::new().unwrap();
        let (mut row, attempts) = fake_row();
        row.configure(&io, true, true);
        row.favorite(&track("unlinked"), true);
        row.replace_account(Account {
            session: "linked".into(),
            ..Account::default()
        });
        row.configure(&io, false, true);
        row.favorite(&track("disabled"), true);
        row.configure(&io, true, false);
        row.favorite(&track("not chosen"), true);

        row.configure(&io, true, true);
        row.favorite(&track("unplayed"), true);
        row.favorite(&track("unplayed"), false);
        for (score, delivered) in [(1, false), (1, true), (0, true)] {
            assert_eq!(
                attempts.recv_timeout(Duration::from_secs(5)).unwrap(),
                ("unplayed".into(), score, delivered)
            );
        }
    }

    #[test]
    fn disconnect_cancels_the_retry_and_queued_changes() {
        let io = Io::new().unwrap();
        let (mut row, attempts) = fake_row();
        row.replace_account(Account {
            session: "linked".into(),
            ..Account::default()
        });
        row.configure(&io, true, true);
        row.favorite(&track("song"), true);
        row.favorite(&track("song"), false);
        assert_eq!(
            attempts.recv_timeout(Duration::from_secs(5)).unwrap(),
            ("song".into(), 1, false)
        );
        row.replace_account(Account::default());
        assert_eq!(
            attempts.recv_timeout(FAVORITE_RETRY * 2),
            Err(RecvTimeoutError::Timeout)
        );
    }

    #[test]
    fn disable_and_reenable_keeps_in_flight_favorite_ordered_and_discards_old_queued_changes() {
        let io = Io::new().unwrap();
        let (mut row, started, completed) = controlled_row();
        row.replace_account(account("alice"));
        row.configure(&io, true, true);

        row.favorite(&track("song"), true);
        row.favorite(&track("queued"), true);
        let like = started.recv_timeout(WAIT).unwrap();
        assert_eq!(
            (like.session.as_str(), like.title.as_str(), like.saved),
            ("alice", "song", true)
        );

        row.configure(&io, false, true);
        row.favorite(&track("while-disabled"), true);
        row.configure(&io, true, true);
        row.favorite(&track("song"), false);

        assert!(
            !like.finish.is_closed(),
            "already started request must not be aborted"
        );
        assert!(
            matches!(started.recv_timeout(SETTLE), Err(RecvTimeoutError::Timeout)),
            "new unlike must wait until already started like completes"
        );

        like.finish.send(Ok(())).unwrap();
        assert_eq!(
            completed.recv_timeout(WAIT).unwrap(),
            ("alice".into(), "song".into(), true)
        );

        let unlike = started.recv_timeout(WAIT).unwrap();
        assert_eq!(
            (unlike.session.as_str(), unlike.title.as_str(), unlike.saved),
            ("alice", "song", false)
        );
        unlike.finish.send(Ok(())).unwrap();
        assert_eq!(
            completed.recv_timeout(WAIT).unwrap(),
            ("alice".into(), "song".into(), false)
        );
        assert!(matches!(
            started.recv_timeout(SETTLE),
            Err(RecvTimeoutError::Timeout)
        ));
    }

    #[tokio::test]
    async fn disconnect_interrupts_an_active_retry_wait() {
        let (generation, mut current) = watch::channel(1);
        let retry = wait_for_retry(&mut current, 1);
        tokio::pin!(retry);
        assert!(futures::poll!(&mut retry).is_pending());

        generation.send(2).unwrap();
        assert_eq!(futures::poll!(&mut retry), std::task::Poll::Ready(false));
    }

    #[test]
    fn disconnect_cancels_retry_promptly_and_prevents_cross_account_misdelivery() {
        let io = Io::new().unwrap();
        let (mut row, started, completed) = controlled_row();
        row.replace_account(account("alice"));
        row.configure(&io, true, true);

        row.favorite(&track("stale"), true);
        row.favorite(&track("queued"), false);
        let first = started.recv_timeout(WAIT).unwrap();
        assert_eq!(
            (first.session.as_str(), first.title.as_str(), first.saved),
            ("alice", "stale", true)
        );
        first
            .finish
            .send(Err(scrobble::Temporary("offline".into()).into()))
            .unwrap();
        assert_eq!(
            completed.recv_timeout(WAIT).unwrap(),
            ("alice".into(), "stale".into(), true)
        );

        row.replace_account(Account::default());
        row.favorite(&track("while-disconnected"), true);
        row.replace_account(account("bob"));
        row.configure(&io, true, true);
        row.favorite(&track("for-bob"), true);

        let next = started.recv_timeout(PROMPT).unwrap();
        assert_eq!(
            (next.session.as_str(), next.title.as_str(), next.saved),
            ("bob", "for-bob", true)
        );
        next.finish.send(Ok(())).unwrap();
        assert_eq!(
            completed.recv_timeout(WAIT).unwrap(),
            ("bob".into(), "for-bob".into(), true)
        );
        assert!(matches!(
            started.recv_timeout(SETTLE),
            Err(RecvTimeoutError::Timeout)
        ));
    }

    #[test]
    fn account_switch_keeps_in_flight_for_old_account_and_never_misdelivers() {
        let io = Io::new().unwrap();
        let (mut row, started, completed) = controlled_row();
        row.replace_account(account("alice"));
        row.configure(&io, true, true);

        row.favorite(&track("alice-in-flight"), true);
        row.favorite(&track("alice-queued"), true);
        let first = started.recv_timeout(WAIT).unwrap();
        assert_eq!(
            (first.session.as_str(), first.title.as_str(), first.saved),
            ("alice", "alice-in-flight", true)
        );

        row.replace_account(account("bob"));
        row.configure(&io, true, true);
        row.favorite(&track("bob-song"), true);

        assert!(
            !first.finish.is_closed(),
            "already started request must not be aborted"
        );
        assert!(
            matches!(started.recv_timeout(SETTLE), Err(RecvTimeoutError::Timeout)),
            "new account favorite must wait until previous in-flight request completes"
        );

        first
            .finish
            .send(Err(scrobble::Temporary("offline".into()).into()))
            .unwrap();
        assert_eq!(
            completed.recv_timeout(WAIT).unwrap(),
            ("alice".into(), "alice-in-flight".into(), true)
        );

        let bob = started.recv_timeout(PROMPT).unwrap();
        assert_eq!(
            (bob.session.as_str(), bob.title.as_str(), bob.saved),
            ("bob", "bob-song", true)
        );
        bob.finish.send(Ok(())).unwrap();
        assert_eq!(
            completed.recv_timeout(WAIT).unwrap(),
            ("bob".into(), "bob-song".into(), true)
        );
        assert!(matches!(
            started.recv_timeout(SETTLE),
            Err(RecvTimeoutError::Timeout)
        ));
    }

    #[test]
    fn opt_out_honors_setting_and_discards_queued_and_retried_changes() {
        let io = Io::new().unwrap();
        let (mut row, started, completed) = controlled_row();
        row.replace_account(account("alice"));
        row.configure(&io, true, false);
        row.favorite(&track("never-opted-in"), true);
        assert!(matches!(
            started.recv_timeout(SETTLE),
            Err(RecvTimeoutError::Timeout)
        ));

        row.configure(&io, true, true);
        row.favorite(&track("song"), true);
        row.favorite(&track("queued"), true);
        let like = started.recv_timeout(WAIT).unwrap();
        assert_eq!(
            (like.session.as_str(), like.title.as_str(), like.saved),
            ("alice", "song", true)
        );

        row.configure(&io, true, false);
        row.favorite(&track("while-opted-out"), true);
        assert!(
            !like.finish.is_closed(),
            "already started request must not be aborted"
        );

        like.finish
            .send(Err(scrobble::Temporary("offline".into()).into()))
            .unwrap();
        assert_eq!(
            completed.recv_timeout(WAIT).unwrap(),
            ("alice".into(), "song".into(), true)
        );

        row.configure(&io, true, true);
        row.favorite(&track("song"), false);
        let unlike = started.recv_timeout(PROMPT).unwrap();
        assert_eq!(
            (unlike.session.as_str(), unlike.title.as_str(), unlike.saved),
            ("alice", "song", false)
        );
        unlike.finish.send(Ok(())).unwrap();
        assert_eq!(
            completed.recv_timeout(WAIT).unwrap(),
            ("alice".into(), "song".into(), false)
        );
        assert!(matches!(
            started.recv_timeout(SETTLE),
            Err(RecvTimeoutError::Timeout)
        ));
    }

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

    #[test]
    fn favorite_forwards_valid_local_recording_mbid_without_disk_reads() {
        use music::TrackMeta;
        use std::path::PathBuf;

        let io = Io::new().unwrap();
        let (mut row, started, completed) = controlled_row();
        row.replace_account(account("alice"));
        row.configure(&io, true, true);

        let recording = "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2";
        let local_track = |name: &str, recording_mbid: Option<&str>| Track {
            id: Some(TrackId::Local(PathBuf::from(format!(
                "/nonexistent/library/{name}.flac"
            )))),
            name: name.into(),
            artists: "Artist".into(),
            meta: TrackMeta {
                recording_mbid: recording_mbid.map(str::to_owned),
                ..TrackMeta::default()
            }
            .into(),
            ..Track::default()
        };
        let provider_track = Track {
            id: Some(TrackId::Provider("provider-1".into())),
            name: "streaming".into(),
            artists: "Artist".into(),
            meta: TrackMeta {
                recording_mbid: Some(recording.into()),
                ..TrackMeta::default()
            }
            .into(),
            ..Track::default()
        };

        let cases = [
            (
                local_track("valid", Some("  CDD18D7D-5FC1-4EB1-A74E-0B4C7DB31CA2 ")),
                Some(recording),
            ),
            (local_track("missing", None), None),
            (local_track("invalid", Some("not-a-uuid")), None),
            (provider_track, None),
        ];

        for (item, expected) in cases {
            row.favorite(&item, true);
            let call = started.recv_timeout(WAIT).unwrap();
            assert_eq!(call.title, item.name);
            assert_eq!(call.recording_mbid.as_deref(), expected, "{}", item.name);
            call.finish.send(Ok(())).unwrap();
            assert_eq!(
                completed.recv_timeout(WAIT).unwrap(),
                ("alice".into(), item.name, true)
            );
        }
    }
}
