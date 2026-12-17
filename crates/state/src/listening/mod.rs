//! Sonora Session: listening together across Sonora apps through the session server. One listener
//! starts a session and shares its six-digit code, others join with it, and whatever anyone in
//! the session plays, pauses or seeks to plays the same way for everyone. Each member plays it on
//! the provider signed in there, finding the others' songs on it, and local files are never
//! shared. A server or host that cannot do that keeps every member on the session's provider.

mod link;
mod matches;
mod server;
mod wire;

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use gpui::{App, Context, Entity, SharedString, Task};
use music::features::IsrcLookup;
use music::{Track, TrackId, TrackMeta};
use tokio::sync::mpsc::UnboundedReceiver;

pub use wire::{Capability, Member};

use crate::{
    AppSettings, Io, Outcome, Playback, Queue, Session, SessionEvent, SessionState, Toasts,
};
use link::{Heard, Link};
use matches::{Found, Localised, Matches, Wanted};
use wire::{Carried, Reason, Reply, Request, Shared, VERSION};

/// How many digits a session code has.
pub const CODE_LENGTH: usize = 6;
/// How many upcoming tracks are shared. The server keeps no more than this either.
const UPCOMING: usize = 100;
/// How many of the collection's upcoming tracks are shared after the ones queued by hand. The
/// rest follow as playback reaches them, so starting a song from a big library does not hand the
/// session all of it.
const WINDOW: usize = 20;
/// How far playback here may stray from the session's before it is moved back in step.
const DRIFT: Duration = Duration::from_millis(250);
/// How far it may stray when the session pauses or resumes, or a track here has just loaded,
/// which is when a seek goes unheard or nearly so.
const NUDGE: Duration = Duration::from_millis(80);
/// How near its end the track here may be for the session's move to the next one to wait for
/// it to play out here, rather than cut it short with a load. It is also how long that wait may
/// last.
const LATE: Duration = Duration::from_secs(5);
/// How often playback here is compared with the session's.
const CHECK: Duration = Duration::from_secs(2);
/// How many readings of the server's clock are kept. The one that took the shortest round trip
/// is trusted.
const SAMPLES: usize = 8;
/// How many times a dropped connection is tried again before the session is given up.
const RETRIES: u32 = 8;
/// How long the session's song may be looked for here before the listener is told that nothing
/// came of it. A lookup of its own gives up far sooner, so reaching this means no lookup
/// answered at all.
const LOOKING: Duration = Duration::from_secs(30);

/// The session the listener is in, as the server last described it.
#[derive(Clone, Debug)]
pub struct Room {
    pub code: String,
    /// The slug of the provider the session was started on.
    pub provider: String,
    pub members: Vec<Member>,
    /// What the session asks of every member by now. A member joining on another provider adds
    /// [`Capability::CrossProvider`] to it, and nothing ever takes one away.
    needs: Vec<Capability>,
    /// The id the server knows this app by.
    you: String,
}

impl Room {
    /// Whether the session's members each play from their own provider, finding the others'
    /// songs on it. Otherwise every member plays from `provider` for now.
    pub fn cross_provider(&self) -> bool {
        self.needs.contains(&Capability::CrossProvider)
    }

    /// Whether someone listening on another service could join as they are. They could once
    /// every app in the session finds the others' songs on its own service, which an app or a
    /// server too old to say does not.
    pub fn takes_any_provider(&self) -> bool {
        self.members
            .iter()
            .all(|member| member.can(Capability::CrossProvider))
    }

    /// Whether this app hosts the session, so leaving it ends it for everyone.
    pub fn hosting(&self) -> bool {
        self.members
            .iter()
            .any(|member| member.host && member.id == self.you)
    }

    pub fn host(&self) -> Option<&Member> {
        self.members.iter().find(|member| member.host)
    }

    pub fn is_you(&self, member: &Member) -> bool {
        member.id == self.you
    }
}

/// What playback here looked like when it was last shared or brought in step, so a change made
/// here can be told apart from one the session made.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Mark {
    track: Option<TrackId>,
    playing: bool,
    /// The shared upcoming tracks, and whether each was queued by hand.
    upcoming: Vec<(TrackId, bool)>,
}

/// What playback here is held for, which the controls say while they are off.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// The song is still being looked for on this service, which is worth saying, since a
    /// lookup that answers nothing would otherwise read as a dead button.
    Looking,
    /// Nothing more will come of it here: this service does not have the song, it could not be
    /// looked for, or it would not load. The hold lasts until the session moves on.
    MovingOn,
}

/// Playback here held for a song of the session that cannot play on this provider. The hold
/// stands until the session moves on, since nothing here is shared meanwhile, so playback let
/// loose would take the listener through their own queue, away from everyone else.
struct Hold {
    /// Whichever id the song goes under here.
    id: TrackId,
    /// The song as the session names it, for what the listener is told.
    song: SharedString,
    /// What the hold waits for, which the controls say.
    waiting: Held,
    /// When the hold began, so a lookup that never answers is noticed rather than left as a
    /// silent hold.
    since: Instant,
    /// Whether the listener was told the lookup is overdue, so they hear it once.
    overdue: bool,
    /// `Playback::starts` when the hold began, so the listener starting another song here is
    /// told apart from this app holding playback.
    asked: u64,
}

/// The listener's Sonora Session: the link to the server, the room it reports, and the work of
/// keeping playback here and in the session the same.
pub struct Listening {
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    session: Entity<Session>,
    io: Io,
    room: Option<Room>,
    link: Option<Link>,
    /// The start or join the link opened with, sent again over a new link should the proxy
    /// change before the server answers it.
    first: Option<Request>,
    hearing: Option<Task<()>>,
    /// Whether a start or join is waiting for the server's answer.
    asking: bool,
    /// The wait before a dropped connection is tried again.
    retry: Option<Task<()>>,
    retries: u32,
    /// The session's playback as last heard or sent.
    shared: Option<Shared>,
    /// A state to bring playback in step with once the session's provider is signed in here.
    waiting: Option<Shared>,
    baseline: Option<Mark>,
    /// `Playback::seeks` when playback was last shared or brought in step.
    seeks: u64,
    /// `Playback::ends` then, so a track playing out is told apart from the listener moving on.
    ends: u64,
    /// `Playback::fails` then, so a track that failed to load here is told apart from the
    /// listener moving on.
    fails: u64,
    /// Whether a track this app moved the session to is loading. The session hears it as paused
    /// until it plays here, and then where it is heard from.
    starting: bool,
    /// Whether playback was loading when last looked at, so a load finishing is noticed.
    loading: bool,
    /// Since when the session's next track waits for the one here to play out.
    deferred: Option<Instant>,
    /// The last state this app sent, and the last of its own the server echoed. States from
    /// others that arrive in between are older than one of ours and are passed over.
    sent: u64,
    echoed: u64,
    /// Round trips and clock offsets of the latest pings, in milliseconds.
    clock: VecDeque<(u64, i64)>,
    /// Whether the clock read off the server went to the log, which it does once a session, so
    /// a member heard out of step can be told from one whose clock is off.
    clocked: bool,
    /// Compares playback here with the session's every few seconds while in one.
    checking: Option<Task<()>>,
    code_shown: bool,
    join_shown: bool,
    settings: Entity<AppSettings>,
    http: net::Http,
    /// The health check of a server the listener asked to save.
    saving: Option<Task<()>>,
    /// This app's own copies of session tracks from a provider whose artwork is private, read by
    /// id so their covers load with this account. `None` marks a track that could not be read.
    own: HashMap<TrackId, Option<Track>>,
    /// The read of those copies under way. Only a current track still being read holds
    /// playback back, and the queue picks up the rest as they arrive.
    reading: Option<Task<()>>,
    /// Whether the last save was turned down. It stays so until a save goes through.
    rejected: bool,
    /// The session's songs from other providers, as found on the one here.
    matches: Matches,
    /// The lookup of those songs under way.
    finding: Option<Task<()>>,
    /// The hold on playback while the session's song cannot play here.
    hold: Option<Hold>,
    /// The song the listener was told the session plays and this app cannot, so they hear it
    /// once.
    told: Option<TrackId>,
    /// The song the listener was told plays here as a clean copy, so they hear that once too.
    cleaned: Option<TrackId>,
    /// The session's songs that failed to load here. They are not loaded again, so a failure of
    /// this app's own, such as a region or a tier, never takes the song from the others.
    unplayable: HashSet<TrackId>,
}

impl Listening {
    pub fn new(
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |this, _, cx| this.on_playback(cx))
            .detach();
        // the session hears the position and is kept in step with it
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.on_playback(cx))
            .detach();
        cx.observe(&queue, |this, _, cx| this.publish(cx)).detach();
        cx.subscribe(&session, |this, _, event, cx| this.on_session(event, cx))
            .detach();
        Self {
            playback,
            queue,
            session,
            io,
            room: None,
            link: None,
            first: None,
            hearing: None,
            asking: false,
            retry: None,
            retries: 0,
            shared: None,
            waiting: None,
            baseline: None,
            seeks: 0,
            ends: 0,
            fails: 0,
            starting: false,
            loading: false,
            deferred: None,
            sent: 0,
            echoed: 0,
            clock: VecDeque::new(),
            clocked: false,
            checking: None,
            code_shown: false,
            join_shown: false,
            settings,
            http: music::tls::client(),
            saving: None,
            rejected: false,
            own: HashMap::new(),
            reading: None,
            matches: Matches::default(),
            finding: None,
            hold: None,
            told: None,
            cleaned: None,
            unplayable: HashSet::new(),
        }
    }

    /// Whether a session can be started or joined: a streaming provider is signed in.
    pub fn available(&self, cx: &App) -> bool {
        self.session.read(cx).client().is_some()
    }

    /// The session the listener is in.
    pub fn room(&self) -> Option<&Room> {
        self.room.as_ref()
    }

    /// Whether a start or join is on its way.
    pub fn asking(&self) -> bool {
        self.asking && self.room.is_none()
    }

    /// Whether the connection dropped and is being made again.
    pub fn reconnecting(&self) -> bool {
        self.room.is_some() && (self.retry.is_some() || self.asking)
    }

    /// Starts a session on the current provider. Its code shows once the server hands it out.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.room.is_some() || self.asking {
            return;
        }
        let session = self.session.read(cx);
        let Some(provider) = session
            .provider_slug()
            .filter(|_| session.client().is_some())
        else {
            return Toasts::show(Outcome::Info, "toast-session-needs-provider", cx);
        };
        let (name, image) = self.me(cx);
        self.code_shown = true;
        self.connect(
            Request::Create {
                version: VERSION,
                name,
                image,
                provider: provider.to_owned(),
                features: Capability::supported(),
            },
            cx,
        );
    }

    /// Joins the session `code` names. The server checks that this app can listen to it: on the
    /// provider signed in here where every member finds the others' songs on their own, else on
    /// the session's, which the app switches to.
    pub fn join(&mut self, code: &str, cx: &mut Context<Self>) {
        let code: String = code.chars().filter(char::is_ascii_digit).collect();
        if code.len() != CODE_LENGTH || self.asking {
            return;
        }
        if self.room.as_ref().is_some_and(|room| room.code == code) {
            return;
        }
        // a listener signed in nowhere has nothing to play the session on, and would sit in it
        // hearing none of it
        let session = self.session.read(cx);
        if session.client().is_none() || session.provider_slug().is_none() {
            return Toasts::show(Outcome::Info, "toast-session-join-needs-provider", cx);
        }
        if self.room.is_some() {
            self.leave(cx);
        }
        let request = self.join_request(code, cx);
        self.connect(request, cx);
    }

    /// Leaves the session, which ends it for everyone when this app hosts it.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        let Some(room) = self.room.as_ref() else {
            if self.asking {
                self.reset(cx);
            }
            return;
        };
        let key = match room.hosting() {
            true => "toast-session-ended",
            false => "toast-session-left",
        };
        log::info!(
            "listening {}: {}",
            room.code,
            match room.hosting() {
                true => "ending the session",
                false => "leaving the session",
            }
        );
        if let Some(link) = &self.link {
            link.send(Request::Leave);
        }
        self.reset(cx);
        Toasts::show(Outcome::Done, key, cx);
    }

    /// Removes the member `id` from the session this app hosts. The server ignores it from anyone
    /// who does not host.
    pub fn kick(&self, id: &str) {
        let hosting = self.room.as_ref().is_some_and(Room::hosting);
        if let (true, Some(link)) = (hosting, &self.link) {
            log::info!(
                "listening {}: removing {} from the session",
                self.tag(),
                self.named(id)
            );
            link.send(Request::Kick {
                member: id.to_owned(),
            });
        }
    }

    /// Whether the code of the session this app is in is on show.
    pub fn code_shown(&self) -> bool {
        self.code_shown && self.room.is_some()
    }

    pub fn show_code(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.code_shown = shown;
        cx.notify();
    }

    /// Whether the dialog that takes a code to join is open.
    pub fn join_shown(&self) -> bool {
        self.join_shown
    }

    pub fn show_join(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.join_shown = shown;
        cx.notify();
    }

    /// The listener's name and picture, as the others in the session see them. A self-hosted
    /// server's picture url carries its credentials, so it is left out.
    fn me(&self, cx: &App) -> (String, Option<String>) {
        let session = self.session.read(cx);
        match session.state() {
            SessionState::SignedIn(profile) => (
                profile.display_name.clone(),
                profile.avatar.clone().filter(|_| session.public_art()),
            ),
            _ => (String::new(), None),
        }
    }

    fn join_request(&self, code: String, cx: &App) -> Request {
        let session = self.session.read(cx);
        let mut providers: Vec<String> = session
            .connected()
            .map(|info| info.slug.to_owned())
            .collect();
        // a guest session plays without an account stored, and counts while it is current
        if let Some(current) = session
            .provider_slug()
            .filter(|_| session.client().is_some())
            && !providers.iter().any(|slug| slug == current)
        {
            providers.push(current.to_owned());
        }
        let provider = session
            .provider_slug()
            .filter(|_| session.client().is_some())
            .map(str::to_owned);
        let (name, image) = self.me(cx);
        Request::Join {
            version: VERSION,
            code,
            name,
            image,
            providers,
            provider,
            features: Capability::supported(),
        }
    }

    /// Whether the last save of the listener's own server was turned down, which lasts until
    /// one goes through.
    pub fn rejected(&self) -> bool {
        self.rejected
    }

    /// Whether a server the listener asked to save is being checked.
    pub fn saving(&self) -> bool {
        self.saving.is_some()
    }

    /// The server sessions go through: the one `SONORA_SESSION_SERVER` names, else the
    /// listener's own when they turned the official one off and gave an address that reads,
    /// else the official one.
    fn server(&self, cx: &App) -> String {
        if let Ok(forced) = std::env::var(server::VARIABLE) {
            return forced;
        }
        let settings = self.settings.read(cx);
        if settings.sessions_official() {
            return server::OFFICIAL.to_owned();
        }
        server::socket(settings.sessions_server())
            .map_or_else(|| server::OFFICIAL.to_owned(), |url| url.to_string())
    }

    fn reject(&mut self, cx: &mut Context<Self>) {
        self.rejected = true;
        cx.notify();
    }

    /// Checks the server at `typed` and keeps it as the listener's own once it answers its health
    /// check. A toast says how it went, so an address that does not lead to a Sonora Sessions
    /// server is never saved.
    pub fn save_server(&mut self, typed: &str, cx: &mut Context<Self>) {
        let typed = typed.trim().to_owned();
        if typed.is_empty() {
            self.reject(cx);
            return Toasts::show(Outcome::Info, "toast-sessions-server-empty", cx);
        }
        let Some(socket) = server::socket(&typed) else {
            self.reject(cx);
            return Toasts::show(Outcome::Failed, "toast-sessions-server-malformed", cx);
        };
        let http = self.http.clone();
        let io = self.io.clone();
        self.saving = Some(cx.spawn(async move |this, cx| {
            let found = io.spawn(server::check(http, socket.clone())).await;
            this.update(cx, |this, cx| {
                this.saving = None;
                match found {
                    Ok(Ok(())) => {
                        this.rejected = false;
                        this.settings
                            .update(cx, |settings, cx| settings.set_sessions_server(typed, cx));
                        Toasts::show(Outcome::Done, "toast-sessions-server-saved", cx);
                    }
                    Ok(Err(error)) => {
                        log::info!("listening: {socket} did not pass its health check: {error:#}");
                        this.rejected = true;
                        Toasts::show(Outcome::Failed, "toast-sessions-server-silent", cx);
                    }
                    Err(_) => {
                        this.rejected = true;
                        Toasts::show(Outcome::Failed, "toast-sessions-server-silent", cx)
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn connect(&mut self, first: Request, cx: &mut Context<Self>) {
        let url = self.server(cx);
        self.first = Some(first.clone());
        let (link, heard) = Link::open(&self.io, url, first);
        self.link = Some(link);
        self.asking = true;
        self.hearing = Some(self.listen(heard, cx));
        cx.notify();
    }

    fn listen(&mut self, mut heard: UnboundedReceiver<Heard>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Some(first) = heard.recv().await {
                let lost = this.update(cx, |this, cx| {
                    let mut lost = false;
                    for one in
                        std::iter::once(first).chain(std::iter::from_fn(|| heard.try_recv().ok()))
                    {
                        match one {
                            Heard::Reply(reply) => this.on_reply(*reply, cx),
                            Heard::Lost => lost = true,
                        }
                    }
                    if lost {
                        this.lost(cx);
                    }
                    lost
                });
                if !matches!(lost, Ok(false)) {
                    break;
                }
            }
        })
    }

    fn on_reply(&mut self, reply: Reply, cx: &mut Context<Self>) {
        match reply {
            Reply::Joined {
                code,
                provider,
                needs,
                you,
                members,
                state,
            } => {
                let first = self.room.is_none();
                self.asking = false;
                self.retries = 0;
                self.retry = None;
                self.room = Some(Room {
                    code,
                    provider,
                    members,
                    needs: asked_for(&needs),
                    you,
                });
                self.echoed = self.sent;
                self.baseline = None;
                self.shared = state.clone();
                let playback = self.playback.read(cx);
                (self.seeks, self.ends, self.fails) =
                    (playback.seeks(), playback.ends(), playback.fails());
                self.starting = false;
                self.follow_provider(cx);
                match state.filter(|state| state.track.is_some()) {
                    Some(state) => {
                        self.waiting = Some(state);
                        self.catch_up(cx);
                    }
                    None => self.publish(cx),
                }
                self.checking = Some(self.check_every(cx));
                if first {
                    self.note_joined();
                }
            }
            Reply::Members { members, needs } => self.note_members(members, needs),
            Reply::State { state, by, seq } => {
                let Some(room) = &self.room else {
                    return;
                };
                if by == room.you {
                    self.echoed = self.echoed.max(seq);
                    self.shared = Some(state);
                    return;
                }
                if self.echoed < self.sent {
                    log::debug!("listening: passing over a state older than our own");
                    return;
                }
                log::info!(
                    "listening {}: {} shared {} as its state {seq}, playing {}, at {} ms",
                    self.tag(),
                    self.named(&by),
                    state
                        .track
                        .as_ref()
                        .map_or("nothing", |carried| carried.name.as_str()),
                    state.playing,
                    state.position
                );
                self.shared = Some(state.clone());
                self.waiting = Some(state);
                self.catch_up(cx);
            }
            Reply::Pong { t, now } => self.sample(t, now),
            Reply::Ended => {
                log::info!("listening {}: the host ended the session", self.tag());
                self.reset(cx);
                Toasts::show(Outcome::Info, "toast-session-ended", cx);
            }
            Reply::Kicked => {
                log::info!(
                    "listening {}: the host removed us from the session",
                    self.tag()
                );
                self.reset(cx);
                Toasts::show(Outcome::Info, "toast-session-kicked", cx);
            }
            Reply::Error { reason, provider } => self.refused(reason, provider, cx),
        }
        cx.notify();
    }

    /// Says why the server turned down a start or join. A refusal of anything else only goes to
    /// the log, since the session carries on.
    fn refused(&mut self, reason: Reason, provider: Option<String>, cx: &mut Context<Self>) {
        if !self.asking {
            log::warn!(
                "listening {}: the server refused a request: {reason:?}",
                self.tag()
            );
            return;
        }
        let rejoining = self.room.is_some();
        self.reset(cx);
        let key = match reason {
            Reason::NotFound if rejoining => "toast-session-ended",
            Reason::NotFound => "toast-session-not-found",
            Reason::Full => "toast-session-full",
            Reason::RateLimited => "toast-session-rate-limited",
            Reason::TooMany => "toast-session-too-many",
            Reason::Provider => {
                let slug = provider.unwrap_or_default();
                let name = self
                    .session
                    .read(cx)
                    .account(&slug)
                    .map_or_else(|| slug.clone(), |(name, _)| name.to_owned());
                return Toasts::about(Outcome::Failed, "toast-session-provider", name, cx);
            }
            Reason::Unsupported => "toast-session-unsupported",
            Reason::Busy | Reason::Version | Reason::Invalid | Reason::Unknown => {
                "toast-session-failed"
            }
        };
        Toasts::show(Outcome::Failed, key, cx);
    }

    /// Tries a dropped connection again, a little later each time, or gives up on it.
    fn lost(&mut self, cx: &mut Context<Self>) {
        self.link = None;
        self.hearing = None;
        let Some(code) = self.room.as_ref().map(|room| room.code.clone()) else {
            if self.asking {
                self.reset(cx);
                Toasts::show(Outcome::Failed, "toast-session-unreachable", cx);
            }
            return;
        };
        if self.retries >= RETRIES {
            self.reset(cx);
            return Toasts::show(Outcome::Failed, "toast-session-lost", cx);
        }
        let wait = Duration::from_secs(1 << self.retries.min(4));
        self.retries += 1;
        self.asking = false;
        log::info!(
            "listening {}: connection lost, trying again in {wait:?}",
            self.tag()
        );
        self.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.retry = None;
                if this.room.is_some() {
                    let request = this.join_request(code, cx);
                    this.connect(request, cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Joins the session again over a link opened the new way, once the proxy changes, so the
    /// sessions server no longer hears this app the old way. A start or join still waiting for
    /// the server's answer is sent again the new way, and a link lost and waiting to try again
    /// opens the new way already.
    pub(crate) fn reroute(&mut self, cx: &mut Context<Self>) {
        if self.link.is_none() {
            return;
        }
        let request = match (&self.room, &self.first) {
            (Some(room), _) => self.join_request(room.code.clone(), cx),
            (None, Some(first)) if self.asking => first.clone(),
            (None, _) => return,
        };
        log::info!("listening: the proxy changed, so the session is joined again the new way");
        self.connect(request, cx);
    }

    /// Drops the session and everything kept about it.
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.room = None;
        self.link = None;
        self.hearing = None;
        self.asking = false;
        self.retry = None;
        self.retries = 0;
        self.shared = None;
        self.waiting = None;
        self.baseline = None;
        self.checking = None;
        self.starting = false;
        self.deferred = None;
        self.code_shown = false;
        self.own.clear();
        self.reading = None;
        self.matches.clear();
        self.finding = None;
        self.hold = None;
        self.told = None;
        self.cleaned = None;
        self.unplayable.clear();
        self.clocked = false;
        cx.notify();
    }

    /// Follows playback here: a state waiting for its track to come up, a change to share, and a
    /// track that just loaded, which is brought in step while a seek still costs nothing heard.
    fn on_playback(&mut self, cx: &mut Context<Self>) {
        let loading = self.playback.read(cx).is_loading();
        let loaded = std::mem::replace(&mut self.loading, loading) && !loading;
        if self.waiting.is_some() {
            self.catch_up(cx);
        }
        self.publish(cx);
        if loaded {
            self.realign(NUDGE, cx);
        }
    }

    /// Leaves the session when the listener signs out or moves to a provider the session cannot
    /// play from, and brings playback in step once one it can is signed in.
    fn on_session(&mut self, event: &SessionEvent, cx: &mut Context<Self>) {
        let Some(room) = self.room.as_ref() else {
            return;
        };
        let mixed = room.cross_provider();
        let session = self.session.read(cx);
        let ours = mixed || session.provider_slug() == Some(room.provider.as_str());
        let gone = !session.is_pending() && (!ours || session.client().is_none());
        match event {
            SessionEvent::SignedIn if ours => {
                // copies read and songs found by the account signed in before must not play
                // under this one
                self.own.clear();
                self.reading = None;
                self.matches.clear();
                self.finding = None;
                self.hold = None;
                self.told = None;
                self.cleaned = None;
                self.unplayable.clear();
                // what plays here is another provider's now, so the session is played anew and
                // the others see where this app listens
                if mixed {
                    if self.waiting.is_none() {
                        self.waiting = self.shared.clone();
                    }
                    let here = self.session.read(cx).provider_slug();
                    if let (Some(link), Some(provider)) = (&self.link, here) {
                        link.send(Request::Provider {
                            provider: provider.to_owned(),
                        });
                    }
                }
                self.catch_up(cx);
            }
            SessionEvent::Reconnected if ours => self.catch_up(cx),
            _ if gone => self.leave(cx),
            _ => {}
        }
    }

    /// Switches to the session's provider when another one is current here and the session
    /// cannot play on it. The server already checked that this app has an account for it.
    fn follow_provider(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self
            .room
            .as_ref()
            .filter(|room| !room.cross_provider())
            .map(|room| room.provider.clone())
        else {
            return;
        };
        if self.session.read(cx).provider_slug() == Some(provider.as_str()) {
            return;
        }
        log::info!(
            "listening {}: switching to {provider} for the session",
            self.tag()
        );
        self.session
            .update(cx, |session, cx| session.switch(&provider, cx));
    }

    /// Whether the session can play on the provider signed in here: any provider when each
    /// member plays from its own, else the session's.
    fn ready(&self, cx: &App) -> bool {
        let Some(room) = &self.room else {
            return false;
        };
        let session = self.session.read(cx);
        (room.cross_provider() || session.provider_slug() == Some(room.provider.as_str()))
            && matches!(session.state(), SessionState::SignedIn(_))
    }

    /// The code of the session, for the log, so the logs of two members can be read side by
    /// side. A session not joined yet has none.
    fn tag(&self) -> &str {
        self.room.as_ref().map_or("?", |room| room.code.as_str())
    }

    /// The name the session gives the member `id`, for the log.
    fn named(&self, id: &str) -> &str {
        self.room
            .as_ref()
            .and_then(|room| room.members.iter().find(|member| member.id == id))
            .map_or("someone", |member| member.name.as_str())
    }

    /// Says in the log what session this app just joined, since every line after it is read
    /// against that. A session that does not match songs across providers is worth a warning:
    /// the server or the host is an older one, so every member plays from the session's own
    /// provider instead of its own.
    fn note_joined(&self) {
        let Some(room) = &self.room else {
            return;
        };
        log::info!(
            "listening {}: joined a session of {} on {} as {}, protocol v{VERSION}",
            room.code,
            room.members.len(),
            room.provider,
            match room.hosting() {
                true => "the host",
                false => "a member",
            }
        );
        if !room.cross_provider() {
            log::info!(
                "listening {}: every member plays from {} for now",
                room.code,
                room.provider
            );
        }
    }

    /// Keeps the session's members and what it asks of them, and says in the log who came and
    /// went and who hosts, since what a member does is read against the list.
    fn note_members(&mut self, members: Vec<Member>, needs: Vec<String>) {
        let Some(room) = self.room.as_mut() else {
            return;
        };
        let before = room.members.clone();
        let mixed = room.cross_provider();
        room.members = members;
        room.needs = asked_for(&needs);
        if room.cross_provider() && !mixed {
            log::info!(
                "listening {}: the session spans several providers now",
                room.code
            );
        }
        let name = |member: &Member| member.name.clone();
        let code = room.code.clone();
        let joined: Vec<String> = room
            .members
            .iter()
            .filter(|member| !before.iter().any(|was| was.id == member.id))
            .map(name)
            .collect();
        let left: Vec<String> = before
            .iter()
            .filter(|was| !room.members.iter().any(|member| member.id == was.id))
            .map(name)
            .collect();
        let hosted = before.iter().find(|member| member.host).map(name);
        let hosts = room.host().map(name);
        if !joined.is_empty() {
            log::info!("listening {code}: {} joined", joined.join(", "));
        }
        if !left.is_empty() {
            log::info!("listening {code}: {} left", left.join(", "));
        }
        if hosts != hosted
            && let Some(host) = &hosts
        {
            log::info!("listening {code}: {host} hosts the session now");
        }
    }

    /// Says in the log what looking for one of the session's songs came back with, and how sure
    /// the match is, so a member hearing another recording, or none, can be read off the log.
    fn note_found(&self, wanted: &Wanted, found: &Found, here: &str) {
        let song = wanted.song();
        let code = self.tag();
        match found {
            Found::Here(hit) => {
                let drift = match hit.drift {
                    Some(drift) => format!("{} ms apart", drift.as_millis()),
                    None => "of unknown length".to_owned(),
                };
                let score = match hit.score {
                    Some(score) => format!(", score {score}"),
                    None => String::new(),
                };
                log::info!(
                    "listening {code}: {} by {} plays here as {} from {}, vouched for by {}, {drift}{score}",
                    song.name,
                    song.artists,
                    hit.track.name,
                    hit.track.album,
                    hit.proof
                );
                if song.explicit != hit.track.explicit {
                    let copy = match hit.track.explicit {
                        true => "an explicit",
                        false => "a clean",
                    };
                    log::warn!(
                        "listening {code}: only {copy} copy of {} is on {here}",
                        song.name
                    );
                }
            }
            Found::Missing => log::info!("listening {code}: {} is not on {here}", song.name),
            Found::Failed => log::info!(
                "listening {code}: looking for {} on {here} failed, trying it again",
                song.name
            ),
        }
    }

    /// The slugs of the session's provider and of the one signed in here.
    fn providers(&self, cx: &App) -> Option<(String, &'static str)> {
        let room = self.room.as_ref()?;
        let here = self.session.read(cx).provider_slug()?;
        Some((room.provider.clone(), here))
    }

    /// Brings playback in step with the state waiting for it, once that can play here. Songs of
    /// other providers are looked for here first, and the state waits for the one playing.
    fn catch_up(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let Some((session, here)) = self.providers(cx) else {
            return;
        };
        let Some(state) = self.waiting.take() else {
            return;
        };
        self.find(&state, cx);
        // the song as the session shares it, to hold what plays here against
        let wanted = state.track.as_ref().map(|carried| carried.track.clone());
        // the listener hosting the session started another song here while the session's own was
        // held back, so that song is what the session plays now, as any song the host moves on to
        // is. Only the host can, so no member ever takes the others off a song they do have.
        if self.took_over(cx) {
            log::info!(
                "listening {}: the host moved on from a song it cannot play",
                self.tag()
            );
            self.hold = None;
            self.told = None;
            cx.notify();
            return self.share_here("skip", cx);
        }
        let state = match self.matches.localise(&state, &session, here) {
            Localised::Ready(local) => local,
            Localised::Pending(track) => {
                self.stop_for(&track, Held::Looking, cx);
                self.note_overdue(&track, cx);
                self.waiting = Some(state);
                return;
            }
            Localised::Missing(track) => {
                self.stop_for(&track, Held::MovingOn, cx);
                self.tell_about(&track, Outcome::Info, "toast-session-not-here", cx);
                self.waiting = Some(state);
                return;
            }
            Localised::Unchecked(track) => {
                self.stop_for(&track, Held::MovingOn, cx);
                self.tell_about(&track, Outcome::Warning, "toast-session-lookup-failed", cx);
                self.waiting = Some(state);
                return;
            }
        };
        // a song that failed to load here is not loaded again: the session stays on it, and
        // this app waits for the next one
        let failed = state.track.as_ref().filter(|carried| {
            carried
                .id
                .as_ref()
                .is_some_and(|id| self.unplayable.contains(id))
        });
        if let Some(track) = failed.map(|carried| carried.track.clone()) {
            self.stop_for(&track, Held::MovingOn, cx);
            self.waiting = Some(state);
            return;
        }
        self.hold = None;
        self.told = None;
        cx.notify();
        if let (Some(wanted), Some(playing)) = (&wanted, &state.track) {
            self.tell_clean(wanted, playing, cx);
        }
        self.read_own(&state, cx);
        // a track that plays here already, as one this app started does, needs no copy first
        let current = state.track.as_ref().and_then(|track| track.id.as_ref());
        let here = self
            .queue
            .read(cx)
            .current()
            .and_then(|track| track.id.clone());
        if current.is_some_and(|id| here.as_ref() != Some(id) && self.unread(id, cx)) {
            self.waiting = Some(state);
            return;
        }
        let private = !self.session.read(cx).public_art();
        let state = self.with_own(state, private);
        self.apply(state, cx);
    }

    /// Whether the listener hosting the session asked for another song here while the session's
    /// own was held back. Starting a song counts and pressing play again does not, and whatever
    /// this app starts by itself is counted in before the hold begins, so a song that failed to
    /// load here is never read as the host moving on.
    fn took_over(&self, cx: &App) -> bool {
        self.hold
            .as_ref()
            .is_some_and(|hold| self.playback.read(cx).starts() != hold.asked)
            && self.room.as_ref().is_some_and(Room::hosting)
    }

    /// Holds playback here while the session plays `track`, which cannot play here for now, and
    /// says through the controls what it is `waiting` for. Only the listener hosting the session
    /// can move it off such a song, by starting another one here. A hold is logged once, and so
    /// is a change in what it waits for.
    fn stop_for(&mut self, track: &Track, waiting: Held, cx: &mut Context<Self>) {
        let Some(id) = track.id.clone() else {
            return;
        };
        match self.hold.as_mut() {
            Some(hold) if hold.id == id => {
                if hold.waiting != waiting {
                    hold.waiting = waiting;
                    // the controls go dim with the hold, which a pause alone would not say
                    cx.notify();
                }
            }
            _ => {
                log::info!(
                    "listening {}: {} cannot play here, holding playback for it",
                    self.tag(),
                    track.name
                );
                self.hold = Some(Hold {
                    id,
                    song: track.name.clone().into(),
                    waiting,
                    since: Instant::now(),
                    overdue: false,
                    asked: self.playback.read(cx).starts(),
                });
                cx.notify();
            }
        }
        self.pause_here(cx);
    }

    /// Says that the song has been looked for far longer than a lookup may take, so the
    /// listener is not left at dim controls with nothing said. Reaching this means no lookup
    /// answered for the song at all, and the log says which of the two reasons it was: a
    /// lookup still in flight, or none ever sent out for it.
    fn note_overdue(&mut self, track: &Track, cx: &mut Context<Self>) {
        let Some(hold) = self.hold.as_mut() else {
            return;
        };
        let waited = hold.since.elapsed();
        if hold.overdue || waited < LOOKING {
            return;
        }
        hold.overdue = true;
        let looking = self.finding.is_some();
        let signed_in = self.session.read(cx).client().is_some();
        log::warn!(
            "listening {}: {} has been looked for {waited:?} with no answer, \
             a lookup is {}, this service is {}",
            self.tag(),
            track.name,
            match looking {
                true => "still out",
                false => "not out at all",
            },
            match signed_in {
                true => "signed in",
                false => "signed out",
            }
        );
        self.tell_about(track, Outcome::Warning, "toast-session-lookup-failed", cx);
    }

    /// The session's song playback here is held for, and what the hold waits for. The controls
    /// go dim and say as much.
    pub fn held(&self) -> Option<(&SharedString, Held)> {
        self.hold.as_ref().map(|hold| (&hold.song, hold.waiting))
    }

    /// Whether moving to another song here is held too. Only the listener hosting the session
    /// can move it off a song this service does not have, so for everyone else the whole
    /// transport waits.
    pub fn held_from_moving_on(&self) -> bool {
        self.hold.is_some() && !self.room.as_ref().is_some_and(Room::hosting)
    }

    /// Stops playback here as this app's own doing rather than the listener's, so the pause is
    /// never shared with the session.
    fn pause_here(&mut self, cx: &mut Context<Self>) {
        if !self.playback.read(cx).wants_playing() {
            return;
        }
        self.playback.update(cx, |playback, cx| {
            playback.locally(cx, |playback, cx| playback.pause(cx))
        });
    }

    /// Tells the listener once what keeps the session's song from playing here, so a song the
    /// session stays on does not say the same thing over and over.
    fn tell_about(
        &mut self,
        track: &Track,
        outcome: Outcome,
        key: &'static str,
        cx: &mut Context<Self>,
    ) {
        if track.id.is_none() || self.told == track.id {
            return;
        }
        self.told = track.id.clone();
        Toasts::about(outcome, key, track.name.clone(), cx);
    }

    /// Tells the listener once that the session shares the explicit copy of the song and only a
    /// clean one is here, so the words they hear are muted while the others' are not.
    fn tell_clean(&mut self, wanted: &Track, playing: &Carried, cx: &mut Context<Self>) {
        if !wanted.explicit || playing.explicit || playing.id.is_none() {
            return;
        }
        if self.cleaned == playing.id {
            return;
        }
        self.cleaned = playing.id.clone();
        Toasts::about(
            Outcome::Warning,
            "toast-session-clean-only",
            wanted.name.clone(),
            cx,
        );
    }

    /// Looks for the songs of `state` from other providers on the one here, a few at a time,
    /// unless a lookup is under way. Each batch found brings playback in step again, so the queue
    /// here grows as the songs turn up.
    fn find(&mut self, state: &Shared, cx: &mut Context<Self>) {
        if self.finding.is_some() {
            return;
        }
        let Some((session, here)) = self.providers(cx) else {
            return;
        };
        let wanted = self.matches.wanted(state, &session, here);
        if wanted.is_empty() {
            return;
        }
        let provider = self.session.read(cx);
        let Some(api) = provider.client() else {
            return;
        };
        let isrc = provider
            .features_of(crate::Shelf::Streaming)
            .get::<dyn IsrcLookup>();
        self.finding = Some(self.io.load(
            async move { Ok(matches::find(wanted, api, isrc).await) },
            move |this: &mut Self, found, cx| {
                this.finding = None;
                // a lookup for a provider signed out since has nothing to say about this one
                if this.providers(cx).map(|(_, now)| now) != Some(here) {
                    return;
                }
                let mut fresh = false;
                for (wanted, found) in found.unwrap_or_default() {
                    this.note_found(&wanted, &found, here);
                    if let Found::Here(hit) = &found
                        && let Some(id) = &hit.track.id
                    {
                        // found with this account, so it needs no copy of its own
                        this.own.insert(id.clone(), Some(hit.track.clone()));
                        fresh = true;
                    }
                    this.matches.record(wanted, found);
                }
                let Some(shared) = this.shared.clone() else {
                    return;
                };
                // the session's upcoming songs just found join the queue here, unless this app
                // is starting a track of its own the session has not heard play yet
                let busy = this.starting || this.playback.read(cx).is_loading();
                if fresh && this.waiting.is_none() && !busy {
                    this.waiting = Some(shared.clone());
                }
                this.find(&shared, cx);
                this.catch_up(cx);
            },
            cx,
        ));
    }

    /// Whether this app still needs its own copy of track `id`. Only a provider whose artwork
    /// is private needs one, since the session never carries such a cover. A radio station is
    /// no provider's, so there is nothing to read.
    fn unread(&self, id: &TrackId, cx: &App) -> bool {
        !id.plays_locally() && !self.own.contains_key(id) && !self.session.read(cx).public_art()
    }

    /// Reads the tracks of `state` this app has no copy of with its own account, unless a read
    /// is under way. Once read, they replace the session's copies in the queue and playback is
    /// brought in step. A track that cannot be read is remembered as such, so it is not asked
    /// for again.
    fn read_own(&mut self, state: &Shared, cx: &mut Context<Self>) {
        if self.reading.is_some() {
            return;
        }
        let mut seen = HashSet::new();
        let asked: Vec<TrackId> = state
            .track
            .iter()
            .chain(&state.upcoming)
            .filter_map(|track| track.id.clone())
            .filter(|id| self.unread(id, cx) && seen.insert(id.clone()))
            .collect();
        if asked.is_empty() {
            return;
        }
        let Some(client) = self.session.read(cx).client() else {
            return;
        };
        let ids: Vec<String> = asked.iter().map(TrackId::to_string).collect();
        self.reading = Some(self.io.load(
            async move { client.tracks_by_id(&ids).await },
            move |this: &mut Self, read, cx| {
                this.reading = None;
                let mut read = read.unwrap_or_else(|error| {
                    log::warn!("listening: cannot read the session's tracks: {error:#}");
                    HashMap::new()
                });
                for id in asked {
                    let track = read.remove(&id.to_string());
                    this.own.insert(id, track);
                }
                let own = &this.own;
                this.queue.update(cx, |queue, cx| {
                    queue.refresh(|id| own.get(id).and_then(Option::as_ref), cx)
                });
                // playback keeps a copy of its track, which may have moved on to one just read
                let playing = this
                    .playback
                    .read(cx)
                    .track()
                    .and_then(|track| track.id.clone());
                if let Some(Some(copy)) = playing.and_then(|id| this.own.get(&id)).cloned() {
                    this.playback
                        .update(cx, |playback, cx| playback.refresh_track(&copy, cx));
                }
                if let Some(shared) = this.shared.clone() {
                    this.read_own(&shared, cx);
                }
                this.catch_up(cx);
            },
            cx,
        ));
    }

    /// `state` with this app's own copy of each track it read. When the provider's artwork is
    /// `private`, any other track shows no cover rather than whatever url another member sent.
    fn with_own(&self, mut state: Shared, private: bool) -> Shared {
        let own = |carried: Carried| match carried.id.as_ref().and_then(|id| self.own.get(id)) {
            Some(Some(copy)) => Carried {
                track: copy.clone(),
                ..carried
            },
            _ if private => Carried {
                track: Track {
                    cover: None,
                    ..carried.track
                },
                ..carried
            },
            _ => carried,
        };
        state.track = state.track.map(own);
        state.upcoming = state.upcoming.into_iter().map(own).collect();
        state
    }

    /// Plays what `state` says, from where the session is now. Only what differs is touched, so
    /// a pause from another member does not reload the track here.
    fn apply(&mut self, state: Shared, cx: &mut Context<Self>) {
        let Some(track) = state.track.clone().map(|carried| carried.track) else {
            return;
        };
        let Some(id) = track.id.clone() else {
            return;
        };
        if state.playing && self.finishing(&id, cx) {
            self.waiting = Some(state);
            return;
        }
        // the copy here is shorter than the one shared, and the session is already past its
        // end: there is nothing left to play, so it waits paused for the next song
        if state.playing && self.past_end(&state) {
            log::info!(
                "listening {}: the copy of {} here is over, waiting for the session",
                self.tag(),
                track.name
            );
            self.pause_here(cx);
            self.waiting = Some(state);
            return;
        }
        self.deferred = None;
        let at = self.expected(&state);
        let queue = self.queue.clone();
        let current = queue.read(cx).current().and_then(|track| track.id.clone());
        let next = state.upcoming_marked();
        let upcoming = ids(&next);
        let shown = upcoming_ids(queue.read(cx));
        let playing = state.playing;
        let code = self.tag().to_owned();
        self.playback.update(cx, |playback, cx| {
            playback.locally(cx, |playback, cx| {
                if current.as_ref() != Some(&id) {
                    log::info!("listening {code}: playing {id} from {at:?} for the session");
                    if queue.read(cx).shuffle() {
                        queue.update(cx, |queue, cx| queue.set_shuffle(false, cx));
                    }
                    // a track this queue already has is moved on to, so the rest of it stays
                    match queue.read(cx).upcoming_index(&id) {
                        Some(index) => playback.play_upcoming_at(index, at, cx),
                        None => playback.start_at(vec![track], 0, None, at, cx),
                    }
                    if !playing {
                        playback.pause(cx);
                    }
                    queue.update(cx, |queue, cx| queue.share_upcoming(next, cx));
                    return;
                }
                if upcoming != shown {
                    queue.update(cx, |queue, cx| queue.share_upcoming(next, cx));
                }
                let toggled = playing != playback.wants_playing();
                match (playing, toggled) {
                    (true, true) => playback.resume(cx),
                    (false, true) => playback.pause(cx),
                    _ => {}
                }
                // a pause or resume lands on the exact spot, where a seek costs nothing heard
                let tolerance = match toggled || !playing {
                    true => NUDGE,
                    false => DRIFT,
                };
                if !playback.is_loading() && apart(playback.live_position(), at) > tolerance {
                    playback.seek(at, cx);
                }
            })
        });
        self.baseline = Some(self.mark(cx));
        self.seeks = self.playback.read(cx).seeks();
        self.ends = self.playback.read(cx).ends();
        self.starting = false;
    }

    /// Whether the session has moved on to `id` while the track before it still plays out here,
    /// so it is left to end on its own, the way it does gaplessly, rather than cut short by a
    /// load. That waits no longer than `LATE`, in case the track here has stalled.
    fn finishing(&mut self, id: &TrackId, cx: &App) -> bool {
        let queue = self.queue.read(cx);
        let playback = self.playback.read(cx);
        let next = queue
            .chosen_upcoming()
            .next()
            .and_then(|track| track.id.as_ref());
        let Some(total) = queue.current().map(|track| track.duration) else {
            return false;
        };
        let near = !total.is_zero() && total.saturating_sub(playback.live_position()) < LATE;
        if next != Some(id) || !near || !playback.wants_playing() || playback.is_loading() {
            return false;
        }
        let since = *self.deferred.get_or_insert_with(Instant::now);
        since.elapsed() < LATE
    }

    /// Tells the session what plays here when the listener changed it: another track, play or
    /// pause, a seek, or the queue.
    fn publish(&mut self, cx: &mut Context<Self>) {
        // a state still waiting covers a track not found here, which must not go back as ours
        if self.room.is_none() || self.asking || self.waiting.is_some() || !self.ready(cx) {
            return;
        }
        if self.link.is_none() {
            return;
        }
        let mark = self.mark(cx);
        let playback = self.playback.read(cx);
        let (seeks, ends, fails) = (playback.seeks(), playback.ends(), playback.fails());
        let loading = playback.is_loading();
        let hosting = self.room.as_ref().is_some_and(Room::hosting);
        // a track that failed to load here is this app's own trouble, not the session's: the
        // session stays on the song, and this app waits for the next one
        if fails != self.fails {
            self.fails = fails;
            self.give_up(cx);
            return;
        }
        // a track playing out moves every member on by itself, and the host says where that
        // landed, so the members do not each pull the others to their own idea of it
        if ends != self.ends {
            match hosting {
                // the session has a next track of its own, which the queue here may lack
                true => self.advance_session(cx),
                false if !loading => self.settle(cx),
                false => {}
            }
            return;
        }
        let started = self.starting && !loading;
        let same = self.baseline.as_ref() == Some(&mark) && seeks == self.seeks;
        // the next track is heard only once it loads, and that is the moment worth sharing
        if same && !started {
            return;
        }
        let reason = match &self.baseline {
            _ if started => "load",
            None => "first state",
            Some(baseline) if baseline.track != mark.track => "track",
            Some(baseline) if baseline.playing != mark.playing => "play or pause",
            Some(baseline) if baseline.upcoming != mark.upcoming => "queue",
            Some(_) => "seek",
        };
        self.share_here(reason, cx);
    }

    /// Shares what plays here now.
    fn share_here(&mut self, reason: &str, cx: &mut Context<Self>) {
        let mut state = self.snapshot(cx);
        let loading = self.playback.read(cx).is_loading();
        // nothing plays while the track loads here, so the others load it paused and play once
        // this app says it does
        self.starting = loading && state.playing;
        state.playing &= !loading;
        self.share(state, reason, cx);
    }

    /// Tells the session that `state` is what it plays now, and keeps it as such. `reason` only
    /// goes to the log.
    fn share(&mut self, state: Shared, reason: &str, cx: &mut Context<Self>) {
        let Some(link) = &self.link else {
            return;
        };
        // the server stamps the state as it arrives, by when the track has moved on that far
        let lead = match state.playing {
            true => self.one_way(),
            false => 0,
        };
        self.sent += 1;
        log::debug!(
            "listening {}: sharing {:?} for its {reason}, playing {}, at {} ms",
            self.tag(),
            state.track.as_ref().and_then(|carried| carried.id.as_ref()),
            state.playing,
            state.position
        );
        link.send(Request::State {
            state: Box::new(Shared {
                position: state.position + lead,
                ..state.clone()
            }),
            seq: self.sent,
        });
        self.shared = Some(Shared {
            at: self.server_now(),
            ..state
        });
        self.settle(cx);
    }

    /// Takes playback here as what the session plays, so a change made here later is told apart
    /// from one the session made.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let playback = self.playback.read(cx);
        (self.seeks, self.ends, self.fails) = (playback.seeks(), playback.ends(), playback.fails());
        self.baseline = Some(self.mark(cx));
    }

    /// Keeps the session on the song that failed to load here, and waits for the next one. The
    /// song is not loaded again, so a failure of this app's own, such as a region, a tier or a
    /// network, never skips it for everyone else. Anything else that failed is the listener's
    /// own business and goes back to the session as usual.
    fn give_up(&mut self, cx: &mut Context<Self>) {
        let Some((session, here)) = self.providers(cx) else {
            return;
        };
        let (Some(shared), Some(failed)) = (
            self.shared.clone(),
            self.playback.read(cx).given_up().cloned(),
        ) else {
            return;
        };
        let Some(carried) = shared.track.clone() else {
            return;
        };
        if self.matches.here_id(&carried, &session, here) != Some(failed.clone()) {
            return;
        }
        log::info!(
            "listening {}: {} did not load here, staying on it",
            self.tag(),
            carried.name
        );
        self.unplayable.insert(failed);
        self.stop_for(&carried.track, Held::MovingOn, cx);
        self.tell_about(
            &carried.track,
            Outcome::Info,
            "toast-session-track-failed",
            cx,
        );
        self.waiting = Some(shared);
    }

    /// Moves the session on to the next track of its own queue, which the host announces when
    /// the track the session plays is over. The session keeps the songs this provider does not
    /// have, so that track may be one this app cannot play, and the host then follows the
    /// session as any other member does. What plays on here carries the session on once its own
    /// queue runs out.
    fn advance_session(&mut self, cx: &mut Context<Self>) {
        let Some((session, here)) = self.providers(cx) else {
            return;
        };
        // the session has nothing of its own to move on to, so what plays here is what it plays
        let Some(shared) = self.shared.clone() else {
            return self.share_here("end", cx);
        };
        let mut upcoming = shared.upcoming;
        let Some(track) = (!upcoming.is_empty()).then(|| upcoming.remove(0)) else {
            return self.share_here("end", cx);
        };
        let queued = shared
            .queued
            .iter()
            .filter_map(|index| index.checked_sub(1))
            .collect();
        let mut state = Shared {
            track: Some(track),
            upcoming,
            queued,
            playing: true,
            position: 0,
            at: 0,
        };
        // the collection here reaches past what the session knows of it, and those songs play
        // on after the session's own
        let (_, sent) = self.carried(Some(&state), cx);
        let (upcoming, queued) = self
            .matches
            .with_tail(&sent, &state, &session, here)
            .into_iter()
            .unzip::<_, _, Vec<_>, Vec<_>>();
        state.upcoming = upcoming;
        state.queued = marked(queued);
        self.starting = false;
        self.share(state, "end", cx);
        self.waiting = self.shared.clone();
        self.catch_up(cx);
    }

    /// Moves the session on when its track is over and nothing here will announce it: a host
    /// whose song is not on this provider, or whose copy of it already played out, hears no end
    /// of its own, and the members never announce one, so the session would otherwise stand
    /// still. A host still playing the song announces its end itself, however long its copy is.
    fn carry_on(&mut self, cx: &mut Context<Self>) {
        let hosting = self.room.as_ref().is_some_and(Room::hosting);
        if !hosting || self.asking || !self.ready(cx) {
            return;
        }
        let Some(shared) = self.shared.as_ref() else {
            return;
        };
        if !shared.playing || !self.past_end(shared) || self.playing_along(cx) {
            return;
        }
        log::info!(
            "listening {}: the session's song is over here, moving it on",
            self.tag()
        );
        self.advance_session(cx);
    }

    /// Whether the session's song is the one playing here, so its end is heard here too.
    fn playing_along(&self, cx: &App) -> bool {
        let (Some(state), Some((session, here))) = (&self.shared, self.providers(cx)) else {
            return false;
        };
        let playing = state
            .track
            .as_ref()
            .and_then(|carried| self.matches.here_id(carried, &session, here));
        let current = self
            .queue
            .read(cx)
            .current()
            .and_then(|track| track.id.clone());
        playing.is_some() && playing == current && self.playback.read(cx).wants_playing()
    }

    fn mark(&self, cx: &App) -> Mark {
        let queue = self.queue.read(cx);
        Mark {
            track: queue
                .current()
                .and_then(|track| track.id.clone())
                .filter(|id| !id.is_local()),
            playing: self.playback.read(cx).wants_playing(),
            upcoming: upcoming_ids(queue),
        }
    }

    /// Playback here as the session sees it. A local file stands for nothing shared, and a song
    /// found here for another provider's goes as the track the session carries it as.
    fn snapshot(&self, cx: &App) -> Shared {
        let (track, sent) = self.carried(self.shared.as_ref(), cx);
        let (session, here) = self.providers(cx).unwrap_or_default();
        let sent = match &self.shared {
            Some(shared) => self.matches.keep_unfound(sent, shared, &session, here),
            None => sent,
        };
        let (upcoming, queued) = sent.into_iter().unzip::<_, _, Vec<_>, Vec<_>>();
        let playback = self.playback.read(cx);
        Shared {
            track,
            upcoming,
            queued: marked(queued),
            playing: playback.wants_playing(),
            position: playback.live_position().as_millis() as u64,
            at: 0,
        }
    }

    /// What plays here and what is queued here, each as the session's own copy of it where the
    /// session has one. The tracks are paired with `shared` in play order, the one playing
    /// first, so two of the session's songs that were found here as the same track still go
    /// back as themselves. A track the session does not carry goes as this provider's own.
    fn carried(
        &self,
        shared: Option<&Shared>,
        cx: &App,
    ) -> (Option<Carried>, Vec<(Carried, bool)>) {
        let queue = self.queue.read(cx);
        let (session, here) = self.providers(cx).unwrap_or_default();
        let public_art = self.session.read(cx).public_art();
        let mut pairing = self.matches.pairing(shared, &session, here);
        let mut carried = |track: &Track| match track.id.as_ref().and_then(|id| pairing.take(id)) {
            Some(carried) => carried,
            None => Carried::new(outgoing(track, public_art), here),
        };
        let track = queue
            .current()
            .filter(|track| shareable(track))
            .map(&mut carried);
        let upcoming = shared_upcoming(queue)
            .into_iter()
            .map(|(track, queued)| (carried(&track), queued))
            .collect();
        (track, upcoming)
    }

    /// Compares playback here with the session's every `CHECK`. A state held back for the track
    /// here to play out is tried again first, so a track that stalled and stopped notifying
    /// cannot hold it past `LATE`.
    fn check_every(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK).await;
                let alive = this.update(cx, |this, cx| {
                    this.carry_on(cx);
                    match this.waiting.is_some() {
                        true => this.catch_up(cx),
                        false => this.realign(DRIFT, cx),
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
    }

    /// Moves playback back in step with the session when it strayed further than `tolerance`, as
    /// after a stall while the track buffered here.
    fn realign(&mut self, tolerance: Duration, cx: &mut Context<Self>) {
        if self.asking || self.waiting.is_some() || !self.ready(cx) {
            return;
        }
        let (Some(state), Some((session, here))) = (&self.shared, self.providers(cx)) else {
            return;
        };
        let Some(id) = state
            .track
            .as_ref()
            .and_then(|carried| self.matches.here_id(carried, &session, here))
        else {
            return;
        };
        let current = self.queue.read(cx).current();
        let playing = current.and_then(|track| track.id.as_ref()) == Some(&id);
        let total = current
            .map(|track| track.duration)
            .filter(|total| !total.is_zero());
        let playback = self.playback.read(cx);
        if !playing || playback.is_loading() || playback.wants_playing() != state.playing {
            return;
        }
        // a session state from before its track played out says nothing of where it is now
        if self.past_end(state) {
            return;
        }
        let at = self.unclamped(state);
        // the copy here may be shorter than the one shared, and seeking off its end would
        // leave this app to play on through its own queue
        if total.is_some_and(|total| at >= total) {
            log::info!(
                "listening {}: the copy here is over, waiting for the session to move on",
                self.tag()
            );
            self.pause_here(cx);
            return self.settle(cx);
        }
        let drift = apart(playback.live_position(), at);
        if drift <= tolerance {
            return;
        }
        log::debug!(
            "listening {}: {drift:?} out of step, seeking to {at:?}",
            self.tag()
        );
        self.playback.update(cx, |playback, cx| {
            playback.locally(cx, |playback, cx| playback.seek(at, cx))
        });
        self.seeks = self.playback.read(cx).seeks();
    }

    /// Where the session's track is now, going by when the server took `state`. It never runs
    /// past the end of the track `state` carries, which is the copy playing here once the state
    /// was localised.
    fn expected(&self, state: &Shared) -> Duration {
        let at = self.unclamped(state);
        match state.track.as_ref().map(|track| track.duration) {
            Some(total) if !total.is_zero() => at.min(total),
            _ => at,
        }
    }

    fn unclamped(&self, state: &Shared) -> Duration {
        let mut at = state.position;
        if state.playing {
            at += self.server_now().saturating_sub(state.at);
        }
        Duration::from_millis(at)
    }

    /// Whether `state`'s track would have played out by now, so the session has moved past it.
    fn past_end(&self, state: &Shared) -> bool {
        state
            .track
            .as_ref()
            .map(|track| track.duration)
            .is_some_and(|total| !total.is_zero() && self.unclamped(state) >= total)
    }

    /// Half the round trip of the clock reading that is trusted: how long a message takes to
    /// reach the server, in milliseconds.
    fn one_way(&self) -> u64 {
        self.clock.iter().map(|(trip, _)| *trip).min().unwrap_or(0) / 2
    }

    /// Notes a reading of the server's clock taken by a ping sent at `t`.
    fn sample(&mut self, t: u64, now: u64) {
        let here = link::now();
        let trip = here.saturating_sub(t);
        let offset = now as i64 + (trip / 2) as i64 - here as i64;
        self.clock.push_back((trip, offset));
        if self.clock.len() > SAMPLES {
            self.clock.pop_front();
        }
        // the reading playback is kept in step by, once a session: a member heard out of step
        // is told from one whose clock is off by how far this strays from the others'
        if !self.clocked && self.clock.len() >= SAMPLES {
            self.clocked = true;
            let (trip, offset) = self
                .clock
                .iter()
                .min_by_key(|(trip, _)| *trip)
                .copied()
                .unwrap_or_default();
            log::info!(
                "listening {}: the server's clock reads {offset} ms off this one, round trip {trip} ms",
                self.tag()
            );
        }
    }

    /// The server's clock now, going by the reading with the shortest round trip.
    fn server_now(&self) -> u64 {
        let offset = self
            .clock
            .iter()
            .min_by_key(|(trip, _)| *trip)
            .map_or(0, |(_, offset)| *offset);
        link::now().saturating_add_signed(offset)
    }
}

/// Whether a track means anything to the other members, which a file on this disk does not.
/// The capabilities of `needs` this app knows. The server only lets this app into a session
/// whose needs it listed, so a name left out here is one the server passed on from a client
/// newer than this one, and no rule of this session.
fn asked_for(needs: &[String]) -> Vec<Capability> {
    needs
        .iter()
        .filter_map(|name| match Capability::read(name) {
            Some(feature) => Some(feature),
            None => {
                log::warn!(
                    "listening: the session asks for {name}, which this app knows nothing of"
                );
                None
            }
        })
        .collect()
}

fn shareable(track: &Track) -> bool {
    track.id.as_ref().is_some_and(|id| !id.is_local())
}

/// What the session is told of `track`: the fields that let the other members find and show it,
/// so a field added to `Track` later never reaches the server unseen. The cover goes only when
/// it is public, since a self-hosted server's carries the credentials that fetch it.
fn outgoing(track: &Track, public_art: bool) -> Track {
    Track {
        id: track.id.clone(),
        name: track.name.clone(),
        playable: track.playable,
        artists: track.artists.clone(),
        artist_refs: track.artist_refs.clone(),
        album: track.album.clone(),
        album_artist: track.album_artist.clone(),
        album_id: track.album_id.clone(),
        cover: track.cover.clone().filter(|_| public_art),
        duration: track.duration,
        explicit: track.explicit,
        meta: TrackMeta {
            isrc: track.meta.isrc.clone(),
            ..TrackMeta::default()
        }
        .into(),
        ..Track::default()
    }
}

/// The upcoming tracks of `queue` a session sees: those queued by hand and the next `WINDOW` of
/// the collection's, no more than `UPCOMING` in all, each with whether it was queued by hand.
fn shared_upcoming(queue: &Queue) -> Vec<(Track, bool)> {
    queue
        .shared_upcoming(WINDOW)
        .take(UPCOMING)
        .map(|(track, queued)| (track.clone(), queued))
        .collect()
}

/// The ids of what [`shared_upcoming`] lists, read from the queue without copying a track. A
/// mark is taken on every position report while in a session, and needs only these.
fn upcoming_ids(queue: &Queue) -> Vec<(TrackId, bool)> {
    queue
        .shared_upcoming(WINDOW)
        .take(UPCOMING)
        .filter_map(|(track, queued)| Some((track.id.clone()?, queued)))
        .collect()
}

/// Which of the upcoming tracks were queued by hand, by index, the way a state carries it.
fn marked(queued: Vec<bool>) -> Vec<usize> {
    queued
        .into_iter()
        .enumerate()
        .filter_map(|(index, queued)| queued.then_some(index))
        .collect()
}

/// The ids of `tracks`, and whether each was queued by hand.
fn ids(tracks: &[(Track, bool)]) -> Vec<(TrackId, bool)> {
    tracks
        .iter()
        .filter_map(|(track, queued)| Some((track.id.clone()?, *queued)))
        .collect()
}

fn apart(a: Duration, b: Duration) -> Duration {
    a.abs_diff(b)
}
