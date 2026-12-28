//! Sonora Sessions: listening together across Sonora apps. Whatever anybody in a session plays,
//! pauses or seeks to plays the same way for everyone, each on a service of their own.
//!
//! The protocol, the clock, the link and the search for songs of other services are the desktop
//! app's, in `rooms`. This file does for the player task what the desktop's `state::listening` does
//! for its entities: it compares playback with the session after every command. What only a phone
//! has to deal with is a call that stops the music here alone, and a clock that stands while the
//! phone sleeps.

use std::collections::HashSet;
use std::future::Future;

use music::features::IsrcLookup;
use rooms::clock::Clock;
use rooms::link::{self, Heard, Link};
use rooms::matches::{self, Found, Localised, Matches, Wanted};
use rooms::room::{
    CHECK, CODE_LENGTH, DRIFT, Held, LATE, LOOKING, Mark, NUDGE, RETRIES, Room, apart, asked_for,
    ids, marked, outgoing, shareable, shared_upcoming, upcoming_ids,
};
use rooms::server;
use rooms::wire::{Capability, Carried, Member, Reason, Reply, Request, Shared, VERSION};
use tokio::task::AbortHandle;

use super::*;
use crate::{CoreError, Sonora};

/// How far the clock on the wall may run from the one that stands while the phone sleeps before the
/// server's clock is read anew.
const SLEPT: Duration = Duration::from_secs(1);
/// How many pings read it then.
const READINGS: usize = 3;
/// The most a seek may aim ahead of the session to make up for how long seeks take here.
const LONGEST_LEAD: Duration = Duration::from_secs(3);

/// How the listener stands with Sonora Sessions.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Enum)]
pub enum Together {
    /// In no session.
    #[default]
    Apart,
    /// A start or a join waits for the server.
    Joining,
    Here {
        session: SharedSession,
    },
}

/// The session the listener is in.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SharedSession {
    pub code: String,
    /// What the service it was started on is called.
    pub service: String,
    /// Whether somebody who listens on another service could join as well.
    pub any_service: bool,
    /// Whether leaving ends it for everyone.
    pub hosting: bool,
    pub reconnecting: bool,
    /// Everybody in it, the host first.
    pub members: Vec<SessionMember>,
    /// The song playback here is held for.
    pub wait: Option<SessionWait>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SessionMember {
    pub id: String,
    pub name: String,
    pub image: Option<String>,
    pub host: bool,
    pub you: bool,
    /// The service they listen on, by its name and by the slug all its accounts share.
    pub service: Option<String>,
    pub kind: Option<String>,
}

/// A song of the session that cannot play here for now. Only the host can move the session off it.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SessionWait {
    pub song: String,
    /// Whether it is still being looked for on the service here.
    pub looking: bool,
}

/// What the listener is told about a session.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum SessionNotice {
    /// Starting a session needs an account that is signed in.
    StartNeedsAccount,
    JoinNeedsAccount,
    NotFound,
    /// The session plays from a service the listener has no account for.
    NeedsService {
        service: String,
    },
    /// Its members listen on several services, which this version of the app does not know.
    Unsupported,
    Full,
    TooManyTries,
    TooManySessions,
    Unreachable,
    Failed,
    /// The connection did not come back.
    Lost,
    Ended,
    Left,
    Removed,
    /// The service here does not have the song.
    SongMissing {
        song: String,
    },
    SongNotLooked {
        song: String,
    },
    /// Only a copy without the explicit words is here.
    SongClean {
        song: String,
    },
    SongFailed {
        song: String,
    },
}

/// What came of a server the listener wants to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SessionServerAnswer {
    Saved,
    Empty,
    Malformed,
    /// No Sonora Sessions server answers there.
    Silent,
}

/// What the listener asks of a session.
pub(crate) enum Ask {
    Start,
    Join(String),
    Leave,
    Remove(String),
}

/// What work for the session brought. It comes back to the player as a command.
pub(crate) enum News {
    Heard(Heard),
    /// A lost connection is due to be tried again.
    Retry,
    /// Time to compare playback with the session.
    Check,
    /// What looking for songs on the account `here` found.
    Found {
        here: String,
        found: Vec<(Wanted, Found)>,
    },
    /// The copies of the songs asked for that the account here can read.
    Read {
        asked: Vec<TrackId>,
        read: HashMap<String, music::Track>,
    },
}

/// Work under way, which stops when this goes. News it sent before that carries its number and is
/// dropped.
struct Running {
    number: u64,
    stop: AbortHandle,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.abort();
    }
}

/// What the listener and the engine did to playback, counted, so the session can tell what changed
/// it. What is done for the session itself is not counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Acts {
    pub seeks: u64,
    /// Songs that played to their end.
    pub ends: u64,
    /// Songs that did not load.
    pub fails: u64,
    /// Songs the listener asked for.
    pub starts: u64,
}

/// Playback held for a song of the session that cannot play here. It lasts until the session moves
/// on, since playback let loose would take the listener through a queue of their own.
struct Hold {
    id: TrackId,
    /// The song as the session names it.
    song: String,
    waiting: Held,
    since: Instant,
    /// Whether the listener was told that the search takes too long.
    overdue: bool,
    /// `Acts::starts` when it began, which tells whether the host started another song.
    asked: u64,
}

#[derive(Default)]
pub(super) struct Listening {
    room: Option<Room>,
    link: Option<Link>,
    hearing: Option<Running>,
    /// Whether a start or a join waits for the server's answer.
    asking: bool,
    retry: Option<Running>,
    retries: u32,
    /// The session's playback as last heard or sent.
    shared: Option<Shared>,
    /// A state playback has yet to be brought in step with.
    waiting: Option<Shared>,
    /// Playback and `Deck::acts` when they were last shared or brought in step.
    baseline: Option<Mark>,
    seen: Acts,
    /// Whether a song this app moved the session to is loading. The session hears it as paused until
    /// it sounds.
    starting: bool,
    /// Whether playback was loading when last looked at.
    loading: bool,
    /// Since when the session's next song waits for the one here to play out.
    deferred: Option<Instant>,
    /// The last state sent, and the last of those the server echoed. What others sent in between is
    /// older than ours.
    sent: u64,
    echoed: u64,
    clock: Clock,
    /// Whether the clock was read since the link opened or the phone woke. No place in a song means
    /// anything before that.
    timed: bool,
    /// The same moment by the clock that stands while the phone sleeps and by the one on the wall.
    awake: Option<(Instant, SystemTime)>,
    checking: Option<Running>,
    /// The session's songs as the account here reads them, for a service whose covers are private.
    /// Nothing marks a song it could not read.
    own: HashMap<TrackId, Option<music::Track>>,
    reading: Option<Running>,
    /// The session's songs of other services as found here.
    matches: Matches,
    finding: Option<Running>,
    hold: Option<Hold>,
    /// The songs the listener was told about, once each.
    told: Option<TrackId>,
    cleaned: Option<TrackId>,
    /// The songs that failed to load here, which are not loaded again.
    unplayable: HashSet<TrackId>,
    /// The account that plays, and whose it is.
    account: Option<(String, Option<String>)>,
    /// Whether the pages are on their way to the session's own service.
    following: bool,
    /// Whether something other than the listener stopped the music here, such as a call. The others
    /// play on, and this app takes the session up again with the next play.
    aside: bool,
    /// How late sound comes after a seek here, and whether the last seek is yet to tell.
    lead: Duration,
    led: bool,
    /// Counts the work started.
    serial: u64,
    said: Together,
}

impl Listening {
    /// Drops the session and all that was kept about it.
    fn reset(&mut self) {
        *self = Self {
            serial: self.serial,
            said: std::mem::take(&mut self.said),
            ..Self::default()
        };
    }

    /// Forgets what an account found and read, for another one.
    fn forget_songs(&mut self) {
        self.own.clear();
        self.reading = None;
        self.matches.clear();
        self.finding = None;
        self.hold = None;
        self.told = None;
        self.cleaned = None;
        self.unplayable.clear();
    }

    /// Has the session played from its state again, as after the queue was emptied under it. Nothing
    /// of the empty queue is shared.
    pub(super) fn restart(&mut self) {
        if self.room.is_some() {
            self.waiting = self.waiting.take().or_else(|| self.shared.clone());
            self.baseline = None;
            self.starting = false;
        }
    }

    /// Stays in the session without playing along until the listener presses play.
    pub(super) fn step_aside(&mut self) {
        self.aside = self.room.is_some();
    }

    pub(super) fn is_aside(&self) -> bool {
        self.aside
    }

    fn hosting(&self) -> bool {
        self.room.as_ref().is_some_and(Room::hosting)
    }

    /// The end of the code for the log, so the logs of two members can be read side by side.
    fn tag(&self) -> &str {
        self.room.as_ref().map_or("?", Room::tag)
    }

    fn send(&self, request: Request) {
        if let Some(link) = &self.link {
            link.send(request);
        }
    }

    /// Where the session's song is now. It may be past the end of the song.
    fn place(&self, state: &Shared) -> Duration {
        let passed = if state.playing {
            self.clock.now().saturating_sub(state.at)
        } else {
            0
        };
        Duration::from_millis(state.position + passed)
    }

    /// Whether the session's song is over by now.
    fn past_end(&self, state: &Shared) -> bool {
        let length = state.track.as_ref().map(|track| track.duration);
        length.is_some_and(|length| !length.is_zero() && self.place(state) >= length)
    }

    /// Reads the server's clock anew when the phone slept, since the clock it is measured against
    /// stood meanwhile.
    fn mind_sleep(&mut self) {
        let now = (Instant::now(), SystemTime::now());
        let Some((was, wall)) = self.awake.replace(now) else {
            return;
        };
        let stood = wall
            .elapsed()
            .unwrap_or_default()
            .saturating_sub(was.elapsed());
        if stood > SLEPT && self.link.is_some() {
            log::info!("listening {}: the phone slept for {stood:?}", self.tag());
            self.clock.clear();
            self.timed = false;
            for _ in 0..READINGS {
                self.send(Request::Ping { t: link::now() });
            }
        }
    }
}

impl Deck {
    /// Starts work for the session. It gets a number for its news and the way back to the player.
    fn errand<F>(&mut self, work: impl FnOnce(u64, UnboundedSender<Command>) -> F) -> Running
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.listening.serial += 1;
        let number = self.listening.serial;
        let stop = tokio::spawn(work(number, self.commands.clone())).abort_handle();
        Running { number, stop }
    }

    fn say(&self, notice: SessionNotice) {
        self.listener.session_notice(notice);
    }

    /// Changes playback for the session, which is not to hear of it as the listener's doing.
    fn locally(&mut self, act: impl FnOnce(&mut Self)) {
        self.for_session = true;
        act(self);
        self.for_session = false;
    }

    /// The account the pages show, while it can play.
    fn account_here(&self) -> Option<String> {
        self.accounts
            .shown()
            .filter(|slug| self.accounts.signed(slug).is_ok())
    }

    fn public_art(&self, slug: &str) -> bool {
        self.accounts
            .provider(slug)
            .is_ok_and(|provider| provider.public_art())
    }

    fn service(&self, slug: &str) -> String {
        self.accounts
            .provider(slug)
            .map_or_else(|_| slug.to_owned(), |provider| provider.name().to_owned())
    }

    pub(super) fn ask_session(&mut self, ask: Ask) {
        match ask {
            Ask::Start => self.start_session(),
            Ask::Join(code) => self.join_session(&code),
            Ask::Leave => self.leave_session(),
            Ask::Remove(member) => {
                if self.listening.hosting() {
                    self.listening.send(Request::Kick { member });
                }
            }
        }
    }

    fn start_session(&mut self) {
        if self.listening.room.is_some() || self.listening.asking {
            return;
        }
        let Some(provider) = self.account_here() else {
            return self.say(SessionNotice::StartNeedsAccount);
        };
        let (name, image) = self.me(&provider);
        let features = Capability::supported();
        self.connect(Request::Create {
            version: VERSION,
            name,
            image,
            provider,
            features,
        });
    }

    fn join_session(&mut self, code: &str) {
        let code: String = code.chars().filter(char::is_ascii_digit).collect();
        let same = self
            .listening
            .room
            .as_ref()
            .is_some_and(|room| room.code == code);
        if code.len() != CODE_LENGTH || self.listening.asking || same {
            return;
        }
        // Without an account there is nothing to play the session on.
        let Some(request) = self.join_request(code) else {
            return self.say(SessionNotice::JoinNeedsAccount);
        };
        if self.listening.room.is_some() {
            self.leave_session();
        }
        self.connect(request);
    }

    /// Leaves the session, which ends it for everyone when this app hosts it.
    fn leave_session(&mut self) {
        if self.listening.room.is_none() {
            return self.listening.reset();
        }
        let notice = if self.listening.hosting() {
            SessionNotice::Ended
        } else {
            SessionNotice::Left
        };
        log::info!("listening {}: leaving", self.listening.tag());
        self.listening.send(Request::Leave);
        self.listening.reset();
        self.say(notice);
    }

    /// The listener's name and picture as the others see them. A picture on a server of the
    /// listener's own carries its credentials and stays here.
    fn me(&self, slug: &str) -> (String, Option<String>) {
        let Ok(signed) = self.accounts.signed(slug) else {
            return Default::default();
        };
        (
            signed.person.clone(),
            signed
                .account
                .avatar
                .clone()
                .filter(|_| self.public_art(slug)),
        )
    }

    fn join_request(&self, code: String) -> Option<Request> {
        let here = self.account_here()?;
        let accounts = self.accounts.accounts().into_iter();
        let mut providers: Vec<String> = accounts
            .filter(|account| account.authenticated)
            .map(|account| account.slug)
            .collect();
        // A guest session counts while it is the one on show.
        if !providers.contains(&here) {
            providers.push(here.clone());
        }
        let (name, image) = self.me(&here);
        let features = Capability::supported();
        Some(Request::Join {
            version: VERSION,
            code,
            name,
            image,
            providers,
            provider: Some(here),
            features,
        })
    }

    fn connect(&mut self, first: Request) {
        let url = std::env::var(server::VARIABLE)
            .unwrap_or_else(|_| self.accounts.settings.session_server());
        let (link, mut heard) = Link::open(&tokio::runtime::Handle::current(), url, first);
        self.listening.link = Some(link);
        self.listening.asking = true;
        self.listening.clock.clear();
        self.listening.timed = false;
        self.listening.hearing = Some(self.errand(|number, commands| async move {
            while let Some(heard) = heard.recv().await {
                if commands
                    .send(Command::News(number, News::Heard(heard)))
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    pub(super) fn hear(&mut self, number: u64, news: News) {
        let session = &mut self.listening;
        let running = match &news {
            News::Heard(_) => &session.hearing,
            News::Retry => &session.retry,
            News::Check => &session.checking,
            News::Found { .. } => &session.finding,
            News::Read { .. } => &session.reading,
        };
        if running
            .as_ref()
            .is_none_or(|running| running.number != number)
        {
            return;
        }
        match news {
            News::Heard(Heard::Reply(reply)) => self.answered(*reply),
            News::Heard(Heard::Lost) => self.lost_session(),
            News::Retry => {
                self.listening.retry = None;
                self.reconnect();
            }
            News::Check => {
                self.listening.mind_sleep();
                self.carry_session_on();
                self.note_overdue();
                self.realign(DRIFT);
            }
            News::Found { here, found } => {
                self.listening.finding = None;
                self.take_found(&here, found);
            }
            News::Read { asked, read } => {
                self.listening.reading = None;
                self.take_read(asked, read);
            }
        }
    }

    fn answered(&mut self, reply: Reply) {
        match reply {
            Reply::Joined {
                code,
                provider,
                needs,
                you,
                members,
                state,
            } => {
                log::info!(
                    "listening {}: in a session of {} on {provider}",
                    rooms::room::tag(&code),
                    members.len()
                );
                let acts = self.acts;
                let session = &mut self.listening;
                session.asking = false;
                session.retries = 0;
                session.room = Some(Room {
                    code,
                    provider,
                    members,
                    needs: asked_for(&needs),
                    you,
                });
                session.echoed = session.sent;
                session.baseline = None;
                session.shared = state.clone();
                session.waiting = state.filter(|state| state.track.is_some());
                session.seen = acts;
                session.starting = false;
                session.awake = Some((Instant::now(), SystemTime::now()));
                self.follow_service();
                self.listening.checking = Some(self.errand(|number, commands| async move {
                    loop {
                        tokio::time::sleep(CHECK).await;
                        if commands.send(Command::News(number, News::Check)).is_err() {
                            return;
                        }
                    }
                }));
            }
            Reply::Members { members, needs } => self.note_members(members, &needs),
            Reply::State { state, by, seq } => {
                let session = &mut self.listening;
                let Some(room) = &session.room else { return };
                if by == room.you {
                    session.echoed = session.echoed.max(seq);
                    session.shared = Some(state);
                } else if session.echoed < session.sent {
                    log::debug!("listening: passing over a state older than our own");
                } else {
                    log::info!(
                        "listening {}: {by} shared {} as state {seq}, playing {}, at {} ms",
                        session.tag(),
                        state
                            .track
                            .as_ref()
                            .map_or("nothing", |carried| &carried.name),
                        state.playing,
                        state.position
                    );
                    session.shared = Some(state.clone());
                    session.waiting = Some(state);
                }
            }
            Reply::Pong { t, now } => {
                self.listening.clock.sample(t, now);
                self.listening.timed = true;
            }
            Reply::Ended => {
                self.listening.reset();
                self.say(SessionNotice::Ended);
            }
            Reply::Kicked => {
                self.listening.reset();
                self.say(SessionNotice::Removed);
            }
            Reply::Error { reason, provider } => self.refused(reason, provider),
        }
    }

    /// Says why the server turned a start or a join down. The session goes on after a refusal of
    /// anything else.
    fn refused(&mut self, reason: Reason, provider: Option<String>) {
        log::warn!(
            "listening {}: the server refused: {reason:?}",
            self.listening.tag()
        );
        if !self.listening.asking {
            return;
        }
        let rejoining = self.listening.room.is_some();
        self.listening.reset();
        self.say(match reason {
            Reason::NotFound if rejoining => SessionNotice::Ended,
            Reason::NotFound => SessionNotice::NotFound,
            Reason::Full => SessionNotice::Full,
            Reason::RateLimited => SessionNotice::TooManyTries,
            Reason::TooMany => SessionNotice::TooManySessions,
            Reason::Provider => SessionNotice::NeedsService {
                service: self.service(&provider.unwrap_or_default()),
            },
            Reason::Unsupported => SessionNotice::Unsupported,
            Reason::Busy | Reason::Version | Reason::Invalid | Reason::Unknown => {
                SessionNotice::Failed
            }
        });
    }

    /// Tries a connection that went again, a little later each time, or gives the session up.
    fn lost_session(&mut self) {
        let session = &mut self.listening;
        (session.link, session.hearing, session.asking) = (None, None, false);
        if session.room.is_none() {
            session.reset();
            return self.say(SessionNotice::Unreachable);
        }
        if session.retries >= RETRIES {
            session.reset();
            return self.say(SessionNotice::Lost);
        }
        let wait = Duration::from_secs(1 << session.retries.min(4));
        session.retries += 1;
        log::info!(
            "listening {}: the connection is gone, trying again in {wait:?}",
            session.tag()
        );
        self.listening.retry = Some(self.errand(|number, commands| async move {
            tokio::time::sleep(wait).await;
            commands.send(Command::News(number, News::Retry)).ok();
        }));
    }

    fn reconnect(&mut self) {
        let Some(code) = self.listening.room.as_ref().map(|room| room.code.clone()) else {
            return;
        };
        match self.join_request(code) {
            Some(request) => self.connect(request),
            // The account may be out of reach for the same reason the server is.
            None => self.lost_session(),
        }
    }

    /// Looks after the session at once, since the app came to the front or the network came back.
    pub(super) fn wake_session(&mut self) {
        self.listening.mind_sleep();
        if self.listening.retry.take().is_some() {
            self.listening.retries = 0;
            self.reconnect();
        }
    }

    fn note_members(&mut self, members: Vec<Member>, needs: &[String]) {
        let Some(room) = &mut self.listening.room else {
            return;
        };
        log::info!("listening {}: {} members", room.tag(), members.len());
        room.members = members;
        room.needs = asked_for(needs);
    }

    /// Asks for the pages to go to the session's service when it cannot be played on the one here. The
    /// server let this app in knowing that it has an account there.
    fn follow_service(&mut self) {
        let here = self.accounts.shown();
        self.listening.account = here
            .as_ref()
            .map(|slug| (slug.clone(), self.accounts.scope(slug)));
        let Some(room) = self
            .listening
            .room
            .as_ref()
            .filter(|room| !room.cross_provider())
        else {
            return;
        };
        if here.as_ref() != Some(&room.provider) {
            log::info!("listening {}: going over to {}", room.tag(), room.provider);
            let provider = room.provider.clone();
            self.listening.following = true;
            self.listener.session_follows(provider);
        }
    }

    /// Follows the account on show. The session goes on with another one where its members listen on
    /// several services, and is left otherwise.
    fn follow_account(&mut self) {
        let Some(room) = &self.listening.room else {
            return;
        };
        let mixed = room.cross_provider();
        let here = self.accounts.shown().filter(|slug| self.accounts.has(slug));
        let Some(here) = here else {
            return self.leave_session();
        };
        let account = Some((here.clone(), self.accounts.scope(&here)));
        let changed = account != self.listening.account;
        let ours = mixed || here == room.provider;
        if ours {
            self.listening.following = false;
        } else if changed || !self.listening.following {
            return self.leave_session();
        }
        if !changed {
            return;
        }
        self.listening.account = account;
        // What the account before found and read must not play under this one.
        self.listening.forget_songs();
        self.listening.restart();
        if mixed {
            self.listening.send(Request::Provider { provider: here });
        }
    }

    /// Compares playback with the session after a command and brings the one that is behind in step.
    pub(super) fn keep_together(&mut self) {
        let loading = self.status == Status::Loading;
        let loaded = std::mem::replace(&mut self.listening.loading, loading) && !loading;
        if self.listening.room.is_none() {
            return;
        }
        self.follow_account();
        if self.listening.waiting.is_some() {
            self.catch_up();
        }
        self.publish();
        if loaded {
            self.realign(NUDGE);
        }
    }

    /// Takes the session up again after the listener pressed play. With `resumes` it is the session's
    /// song they want to hear, and otherwise one of their own, which the session plays next.
    pub(super) fn come_back(&mut self, resumes: bool) {
        self.listening.aside = false;
        match resumes {
            true => self.listening.restart(),
            false => self.listening.waiting = None,
        }
    }

    /// The session's service and the account here, while the session can play on it.
    fn services(&self) -> Option<(String, String)> {
        let room = self.listening.room.as_ref()?;
        let here = self.account_here()?;
        (room.cross_provider() || here == room.provider).then(|| (room.provider.clone(), here))
    }

    /// Brings playback in step with the state that waits, once that can play here. Songs of other
    /// services are looked for first, and the state waits for the one playing.
    fn catch_up(&mut self) {
        if !self.listening.timed || self.listening.aside {
            return;
        }
        let Some((session, here)) = self.services() else {
            return;
        };
        let Some(state) = self.listening.waiting.take() else {
            return;
        };
        self.look_for(&state);
        let wanted = state.track.as_ref().map(|carried| carried.track.clone());
        if self.took_over() {
            log::info!(
                "listening {}: the host moved on from a song that cannot play here",
                self.listening.tag()
            );
            (self.listening.hold, self.listening.told) = (None, None);
            return self.share_here("skip");
        }
        let localised = self.listening.matches.localise(&state, &session, &here);
        let (track, waiting) = match localised {
            Localised::Ready(local) => return self.follow_local(local, state, wanted, &here),
            Localised::Pending(track) => (track, Held::Looking),
            Localised::Missing(track) => {
                self.tell_once(&track, |song| SessionNotice::SongMissing { song });
                (track, Held::MovingOn)
            }
            Localised::Unchecked(track) => {
                self.tell_once(&track, |song| SessionNotice::SongNotLooked { song });
                (track, Held::MovingOn)
            }
        };
        self.stop_for(&track, waiting);
        self.listening.waiting = Some(state);
    }

    /// Plays `local`, which is `state` in songs of the account here.
    fn follow_local(
        &mut self,
        local: Shared,
        state: Shared,
        wanted: Option<music::Track>,
        here: &str,
    ) {
        let id = local.track.as_ref().and_then(|track| track.id.clone());
        if let (Some(id), Some(track)) = (&id, &local.track)
            && self.listening.unplayable.contains(id)
        {
            self.stop_for(&track.track, Held::MovingOn);
            self.listening.waiting = Some(state);
            return;
        }
        (self.listening.hold, self.listening.told) = (None, None);
        if let (Some(wanted), Some(playing)) = (&wanted, &local.track) {
            self.tell_clean(wanted, playing);
        }
        let public = self.public_art(here);
        if !public {
            self.read_own(&local, here);
            let unread = |id: &TrackId| !id.plays_locally() && !self.listening.own.contains_key(id);
            // A song that plays here already needs no copy first.
            if id
                .as_ref()
                .is_some_and(|id| self.current_id().as_ref() != Some(id) && unread(id))
            {
                self.listening.waiting = Some(state);
                return;
            }
        }
        let local = self.with_own(local, public);
        self.play_along(local, here);
    }

    /// Whether the host started another song while the session's own was held back. Nobody else may
    /// take the others off a song they have.
    fn took_over(&self) -> bool {
        self.listening.hosting()
            && self
                .listening
                .hold
                .as_ref()
                .is_some_and(|hold| hold.asked != self.acts.starts)
    }

    /// Holds playback while the session plays a song that cannot play here.
    fn stop_for(&mut self, track: &music::Track, waiting: Held) {
        let Some(id) = track.id.clone() else { return };
        match &mut self.listening.hold {
            Some(hold) if hold.id == id => hold.waiting = waiting,
            hold => {
                *hold = Some(Hold {
                    id,
                    song: track.name.clone(),
                    waiting,
                    since: Instant::now(),
                    overdue: false,
                    asked: self.acts.starts,
                });
                log::info!(
                    "listening {}: {} cannot play here for now",
                    self.listening.tag(),
                    track.name
                );
            }
        }
        self.pause_here();
    }

    /// Tells the listener that a search takes far longer than one may, so they are not left with a
    /// player that does nothing.
    fn note_overdue(&mut self) {
        let Some(hold) = &mut self.listening.hold else {
            return;
        };
        if hold.overdue || hold.waiting != Held::Looking || hold.since.elapsed() < LOOKING {
            return;
        }
        hold.overdue = true;
        let song = hold.song.clone();
        log::warn!("listening: nothing answers for {song}");
        self.say(SessionNotice::SongNotLooked { song });
    }

    fn pause_here(&mut self) {
        if self.wants_play {
            self.locally(Self::pause);
        }
    }

    fn tell_once(&mut self, track: &music::Track, notice: impl FnOnce(String) -> SessionNotice) {
        if track.id.is_some() && self.listening.told != track.id {
            self.listening.told = track.id.clone();
            self.say(notice(track.name.clone()));
        }
    }

    /// Says once that only a clean copy of an explicit song is here.
    fn tell_clean(&mut self, wanted: &music::Track, playing: &Carried) {
        if wanted.explicit
            && !playing.explicit
            && playing.id.is_some()
            && self.listening.cleaned != playing.id
        {
            self.listening.cleaned = playing.id.clone();
            self.say(SessionNotice::SongClean {
                song: wanted.name.clone(),
            });
        }
    }

    /// Looks for a few of the songs of `state` that are of other services, unless that is under way.
    fn look_for(&mut self, state: &Shared) {
        if self.listening.finding.is_some() {
            return;
        }
        let Some((session, here)) = self.services() else {
            return;
        };
        let Ok(signed) = self.accounts.signed(&here) else {
            return;
        };
        let wanted = self.listening.matches.wanted(state, &session, &here);
        if wanted.is_empty() {
            return;
        }
        let isrc = signed.features.get::<dyn IsrcLookup>();
        let api = signed.api.clone();
        self.listening.finding = Some(self.errand(|number, commands| async move {
            let found = matches::find(wanted, api, isrc).await;
            commands
                .send(Command::News(number, News::Found { here, found }))
                .ok();
        }));
    }

    fn take_found(&mut self, here: &str, found: Vec<(Wanted, Found)>) {
        if self.services().is_none_or(|(_, now)| now != here) {
            return;
        }
        let mut fresh = false;
        for (wanted, found) in found {
            let name = &wanted.song().name;
            match &found {
                Found::Here(hit) => {
                    log::info!(
                        "listening: {name} plays here as {}, vouched for by {}",
                        hit.track.name,
                        hit.proof
                    );
                    if let Some(id) = &hit.track.id {
                        // This account found it, so it needs no copy of its own.
                        self.listening
                            .own
                            .insert(id.clone(), Some(hit.track.clone()));
                        fresh = true;
                    }
                }
                Found::Missing => log::info!("listening: {name} is not on {here}"),
                Found::Failed => log::info!("listening: looking for {name} on {here} failed"),
            }
            self.listening.matches.record(wanted, found);
        }
        let Some(shared) = self.listening.shared.clone() else {
            return;
        };
        // The coming songs just found join the queue, unless this app starts a song of its own that the
        // session has not heard yet.
        let busy = self.listening.starting || self.status == Status::Loading;
        if fresh && self.listening.waiting.is_none() && !busy {
            self.listening.waiting = Some(shared.clone());
        }
        self.look_for(&shared);
    }

    /// Reads the songs of `state` with the account here, whose service keeps its covers private.
    fn read_own(&mut self, state: &Shared, here: &str) {
        if self.listening.reading.is_some() {
            return;
        }
        let Ok(signed) = self.accounts.signed(here) else {
            return;
        };
        let mut seen = HashSet::new();
        let asked: Vec<TrackId> = state
            .track
            .iter()
            .chain(&state.upcoming)
            .filter_map(|track| track.id.clone())
            .filter(|id| {
                !id.plays_locally()
                    && !self.listening.own.contains_key(id)
                    && seen.insert(id.clone())
            })
            .collect();
        if asked.is_empty() {
            return;
        }
        let api = signed.api.clone();
        self.listening.reading = Some(self.errand(|number, commands| async move {
            let ids: Vec<String> = asked.iter().map(TrackId::to_string).collect();
            let read = caught(async { api.tracks_by_id(&ids).await })
                .await
                .unwrap_or_else(|error| {
                    log::warn!("listening: cannot read the session's songs: {error:#}");
                    HashMap::new()
                });
            commands
                .send(Command::News(number, News::Read { asked, read }))
                .ok();
        }));
    }

    fn take_read(&mut self, asked: Vec<TrackId>, mut read: HashMap<String, music::Track>) {
        for id in asked {
            let track = read.remove(&id.to_string());
            self.listening.own.insert(id, track);
        }
        let own = &self.listening.own;
        self.order
            .refresh(|id| own.get(id).and_then(Option::as_ref));
        if let (Some(shared), Some((_, here))) = (self.listening.shared.clone(), self.services()) {
            self.read_own(&shared, &here);
        }
    }

    /// `state` with the copies the account here read. Without them a song of a service that keeps its
    /// covers private shows none, rather than whatever address another member sent.
    fn with_own(&self, mut state: Shared, public: bool) -> Shared {
        let own = |carried: Carried| match carried
            .id
            .as_ref()
            .and_then(|id| self.listening.own.get(id))
        {
            Some(Some(copy)) => Carried {
                track: copy.clone(),
                ..carried
            },
            _ if !public => Carried {
                track: music::Track {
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

    /// Plays what `state` says from where the session is now. Only what differs is touched, so a
    /// pause does not load the song again.
    fn play_along(&mut self, state: Shared, here: &str) {
        let Some(track) = state.track.as_ref().map(|carried| carried.track.clone()) else {
            return;
        };
        let Some(id) = track.id.clone() else { return };
        if state.playing && self.finishing(&id) {
            self.listening.waiting = Some(state);
            return;
        }
        // The copy here is shorter than the one shared, so there is nothing left of it to play.
        if state.playing && self.listening.past_end(&state) {
            self.pause_here();
            self.listening.waiting = Some(state);
            return;
        }
        self.listening.deferred = None;
        let at = self.listening.place(&state);
        let at = if track.duration.is_zero() {
            at
        } else {
            at.min(track.duration)
        };
        let next = state.upcoming_marked();
        self.locally(|deck| {
            if deck.current_id().as_ref() != Some(&id) {
                log::info!(
                    "listening {}: playing {id} from {at:?}",
                    deck.listening.tag()
                );
                if deck.order.shuffle() {
                    deck.order.set_shuffle(false);
                }
                // The queue moves on to a song it has, so the rest of it stays.
                let track = match deck.order.upcoming_index(&id) {
                    Some(index) => deck.order.select(QueuePosition::Upcoming(index)),
                    None => deck.queue_up(here.to_owned(), vec![track], 0, None),
                };
                if let Some(track) = track {
                    deck.load_at(&track, at, Start::Chosen);
                }
                if !state.playing {
                    deck.pause();
                }
                return deck.share_queue(next, here);
            }
            if ids(&next) != upcoming_ids(&deck.order) {
                deck.share_queue(next, here);
            }
            let toggled = state.playing != deck.wants_play;
            if toggled && !state.playing {
                deck.pause();
            }
            // Nobody hears a seek while the song starts or stands, so it lands on the exact spot then.
            let tolerance = if toggled || !state.playing {
                NUDGE
            } else {
                DRIFT
            };
            if deck.status != Status::Loading && apart(deck.now(), at) > tolerance {
                deck.seek_along(at);
            }
            if toggled && state.playing {
                deck.resume();
            }
        });
        self.in_step();
        self.listening.starting = false;
    }

    /// Takes the session's coming songs into the queue.
    fn share_queue(&mut self, next: Vec<(music::Track, bool)>, here: &str) {
        let count = next.len();
        self.order.share_upcoming(next);
        let uids: Vec<String> = self
            .order
            .upcoming_uids()
            .take(count)
            .map(str::to_owned)
            .collect();
        for uid in uids {
            match self.slug.as_deref() == Some(here) {
                true => self.guests.remove(&uid),
                false => self.guests.insert(uid, here.to_owned()),
            };
        }
        self.relined();
    }

    fn seek_along(&mut self, at: Duration) {
        self.seek(at);
        self.listener.progress(millis(at), millis(self.duration));
    }

    /// Whether the session moved on to `id` while the song before it still plays out here. It is left
    /// to end by itself, for no longer than `LATE`.
    fn finishing(&mut self, id: &TrackId) -> bool {
        let next = self
            .order
            .chosen_upcoming()
            .next()
            .and_then(|track| track.id.as_ref());
        let near = !self.duration.is_zero() && self.duration.saturating_sub(self.now()) < LATE;
        if next != Some(id) || !near || self.status != Status::Playing {
            return false;
        }
        self.listening
            .deferred
            .get_or_insert_with(Instant::now)
            .elapsed()
            < LATE
    }

    /// Tells the session what the listener changed here.
    fn publish(&mut self) {
        let session = &self.listening;
        // A state that still waits is about a song that is not here, which must not go back as ours.
        if session.asking || session.waiting.is_some() || session.link.is_none() || session.aside {
            return;
        }
        if self.services().is_none() {
            return;
        }
        let mark = self.session_mark();
        let loading = self.status == Status::Loading;
        // A song that did not load here is this phone's own trouble. The session stays on it.
        if self.acts.fails != session.seen.fails {
            self.listening.seen.fails = self.acts.fails;
            return self.stay_on();
        }
        // Every member moves on by itself at the end of a song, and the host says where that led.
        if self.acts.ends != session.seen.ends {
            return match session.hosting() {
                true => self.advance_session(),
                false if !loading => self.in_step(),
                false => {}
            };
        }
        let started = session.starting && !loading;
        let same =
            session.baseline.as_ref() == Some(&mark) && self.acts.seeks == session.seen.seeks;
        if same && !started {
            return;
        }
        let reason = match &session.baseline {
            _ if started => "load",
            None => "first state",
            Some(before) if before.track != mark.track => "song",
            Some(before) if before.playing != mark.playing => "play or pause",
            Some(before) if before.upcoming != mark.upcoming => "queue",
            Some(_) => "seek",
        };
        self.share_here(reason);
    }

    fn share_here(&mut self, reason: &str) {
        let mut state = self.snapshot();
        let loading = self.status == Status::Loading;
        // The others load the song paused and play once this app says that it does.
        self.listening.starting = loading && state.playing;
        state.playing &= !loading;
        self.share(state, reason);
    }

    /// Tells the session that it plays `state` now. `reason` is for the log.
    fn share(&mut self, state: Shared, reason: &str) {
        let session = &mut self.listening;
        if session.link.is_none() {
            return;
        }
        // The server stamps the state when it arrives, by when the song has gone on that far.
        let lead = if state.playing {
            session.clock.one_way()
        } else {
            0
        };
        session.sent += 1;
        log::info!(
            "listening {}: sharing {} for its {reason}, playing {}, at {} ms",
            session.tag(),
            state
                .track
                .as_ref()
                .map_or("nothing", |carried| &carried.name),
            state.playing,
            state.position
        );
        let sent = Shared {
            position: state.position + lead,
            ..state.clone()
        };
        session.send(Request::State {
            state: Box::new(sent),
            seq: session.sent,
        });
        session.shared = Some(Shared {
            at: session.clock.now(),
            ..state
        });
        self.in_step();
    }

    /// Takes playback here as what the session plays, so a later change is told apart from it.
    fn in_step(&mut self) {
        self.listening.seen = self.acts;
        self.listening.baseline = Some(self.session_mark());
    }

    /// Keeps the session on its song after that did not load here, and waits for the next one. A song
    /// of the listener's own goes to the session as usual.
    fn stay_on(&mut self) {
        let Some((session, here)) = self.services() else {
            return;
        };
        let (Some(shared), Some(failed)) = (self.listening.shared.clone(), self.failed.clone())
        else {
            return;
        };
        let Some(carried) = &shared.track else { return };
        if self
            .listening
            .matches
            .here_id(carried, &session, &here)
            .as_ref()
            != Some(&failed)
        {
            return;
        }
        log::info!(
            "listening {}: {} did not load here, staying on it",
            self.listening.tag(),
            carried.name
        );
        self.listening.unplayable.insert(failed);
        let track = carried.track.clone();
        self.stop_for(&track, Held::MovingOn);
        self.tell_once(&track, |song| SessionNotice::SongFailed { song });
        self.listening.waiting = Some(shared);
    }

    /// Moves the session on to the next song of its own queue, which only the host does. That may be
    /// one this service lacks, and the host then waits like anybody else.
    fn advance_session(&mut self) {
        let Some((session, here)) = self.services() else {
            return;
        };
        let Some(shared) = self
            .listening
            .shared
            .clone()
            .filter(|shared| !shared.upcoming.is_empty())
        else {
            return self.share_here("end");
        };
        let mut upcoming = shared.upcoming;
        let track = Some(upcoming.remove(0));
        let queued = shared
            .queued
            .iter()
            .filter_map(|index| index.checked_sub(1))
            .collect();
        let mut state = Shared {
            track,
            upcoming,
            queued,
            playing: true,
            position: 0,
            at: 0,
        };
        // The collection here reaches past what the session knows of it.
        let (_, sent) = self.carried(Some(&state));
        let (upcoming, queued) = self
            .listening
            .matches
            .with_tail(&sent, &state, &session, &here)
            .into_iter()
            .unzip::<_, _, Vec<_>, Vec<_>>();
        state.upcoming = upcoming;
        state.queued = marked(queued);
        self.listening.starting = false;
        self.share(state, "end");
        self.listening.waiting = self.listening.shared.clone();
        self.catch_up();
    }

    /// Moves the session on when its song is over and nothing here will say so: a host who lacks the
    /// song or whose copy was shorter hears no end of its own.
    fn carry_session_on(&mut self) {
        let session = &self.listening;
        if !session.hosting() || session.asking || !session.timed || self.services().is_none() {
            return;
        }
        let over = session
            .shared
            .as_ref()
            .is_some_and(|shared| shared.playing && session.past_end(shared));
        if over && !self.playing_along() {
            log::info!(
                "listening {}: the song is over, moving the session on",
                session.tag()
            );
            self.advance_session();
        }
    }

    /// Whether the session's song plays here, so its end is heard here too.
    fn playing_along(&self) -> bool {
        let Some((session, here)) = self.services() else {
            return false;
        };
        let carried = self
            .listening
            .shared
            .as_ref()
            .and_then(|shared| shared.track.as_ref());
        let playing =
            carried.and_then(|carried| self.listening.matches.here_id(carried, &session, &here));
        playing.is_some() && playing == self.current_id() && self.wants_play
    }

    fn session_mark(&self) -> Mark {
        Mark {
            track: self.current_id().filter(|id| !id.is_private()),
            playing: self.wants_play,
            upcoming: upcoming_ids(&self.order),
        }
    }

    /// Playback here as the session sees it.
    fn snapshot(&self) -> Shared {
        let shared = self.listening.shared.as_ref();
        let (track, sent) = self.carried(shared);
        let (session, here) = self.services().unwrap_or_default();
        let sent = match shared {
            Some(shared) => self
                .listening
                .matches
                .keep_unfound(sent, shared, &session, &here),
            None => sent,
        };
        let (upcoming, queued) = sent.into_iter().unzip::<_, _, Vec<_>, Vec<_>>();
        Shared {
            track,
            upcoming,
            queued: marked(queued),
            playing: self.wants_play,
            position: millis(self.now()),
            at: 0,
        }
    }

    /// What plays and what is queued here, each as the session's own copy where it has one. A song the
    /// session does not carry goes as one of the account it belongs to.
    fn carried(&self, shared: Option<&Shared>) -> (Option<Carried>, Vec<(Carried, bool)>) {
        let (session, here) = self.services().unwrap_or_default();
        let mut pairing = self.listening.matches.pairing(shared, &session, &here);
        let coming = self.order.upcoming_uids().zip(self.order.upcoming());
        let songs = self
            .order
            .current_uid()
            .zip(self.order.current())
            .into_iter()
            .chain(coming)
            .filter_map(|(uid, track)| Some((track.id.as_ref()?, self.owner(uid))));
        let owners = owners(songs, |slug| self.public_art(slug));
        let mut carried = |track: &music::Track| {
            if let Some(carried) = track.id.as_ref().and_then(|id| pairing.take(id)) {
                return carried;
            }
            let known = track.id.as_ref().and_then(|id| owners.get(id)).copied();
            let (owner, public) = known.unwrap_or_else(|| (&here, self.public_art(&here)));
            Carried::new(outgoing(track, public), owner)
        };
        let track = self
            .order
            .current()
            .filter(|track| shareable(track))
            .map(&mut carried);
        let upcoming = shared_upcoming(&self.order)
            .into_iter()
            .map(|(track, queued)| (carried(&track), queued))
            .collect();
        (track, upcoming)
    }

    /// Brings playback back in step when it strayed further than `tolerance`, as after a stall.
    fn realign(&mut self, tolerance: Duration) {
        let session = &self.listening;
        if session.asking || session.waiting.is_some() || !session.timed || session.aside {
            return;
        }
        let (Some(state), Some((home, here))) = (&session.shared, self.services()) else {
            return;
        };
        let song = state
            .track
            .as_ref()
            .and_then(|carried| session.matches.here_id(carried, &home, &here));
        if song.is_none() || song != self.current_id() {
            return;
        }
        let still = self.status == Status::Loading || self.seeking.is_some();
        if still || self.wants_play != state.playing || session.past_end(state) {
            return;
        }
        let at = session.place(state);
        if !self.duration.is_zero() && at >= self.duration {
            // The copy here is over. A seek off its end would start the listener's own queue.
            self.pause_here();
            return self.in_step();
        }
        let here = self.now();
        let session = &mut self.listening;
        // Sound comes a while after a seek, and the next one aims that much further.
        if std::mem::take(&mut session.led) {
            session.lead = match at >= here {
                true => session.lead + (at - here),
                false => session.lead.saturating_sub(here - at),
            }
            .min(LONGEST_LEAD);
        }
        if apart(here, at) <= tolerance {
            return;
        }
        // A seek of a song that stands is not heard, so it costs nothing.
        let playing = self.status == Status::Playing;
        let session = &mut self.listening;
        session.led = playing;
        let aim = if playing { at + session.lead } else { at };
        let aim = if self.duration.is_zero() {
            aim
        } else {
            aim.min(self.duration)
        };
        log::debug!(
            "listening {}: {:?} out of step, going to {aim:?}",
            self.listening.tag(),
            apart(here, at)
        );
        self.locally(|deck| deck.seek_along(aim));
    }

    /// Tells the app how it stands with the session when that changed.
    pub(super) fn tell_session(&mut self) {
        let session = &self.listening;
        let together = match &session.room {
            None if session.asking => Together::Joining,
            None => Together::Apart,
            Some(room) => {
                let mut members: Vec<SessionMember> = room
                    .members
                    .iter()
                    .map(|member| SessionMember {
                        id: member.id.clone(),
                        name: member.name.clone(),
                        image: member.image.clone(),
                        host: member.host,
                        you: room.is_you(member),
                        service: member.provider.as_deref().map(|slug| self.service(slug)),
                        kind: member
                            .provider
                            .as_deref()
                            .map(|slug| music::credentials::kind(slug).to_owned()),
                    })
                    .collect();
                members.sort_by_key(|member| !member.host);
                Together::Here {
                    session: SharedSession {
                        code: room.code.clone(),
                        service: self.service(&room.provider),
                        any_service: room.takes_any_provider(),
                        hosting: room.hosting(),
                        reconnecting: session.retry.is_some() || session.asking,
                        members,
                        wait: session.hold.as_ref().map(|hold| SessionWait {
                            song: hold.song.clone(),
                            looking: hold.waiting == Held::Looking,
                        }),
                    },
                }
            }
        };
        if self.listening.said != together {
            self.listening.said = together.clone();
            self.listener.session(together);
        }
    }
}

/// The account each song belongs to and whether its cover may leave the phone. Two services can give
/// different songs one id, so such a cover may only when it is public on both.
pub(super) fn owners<'a>(
    songs: impl Iterator<Item = (&'a TrackId, &'a str)>,
    public: impl Fn(&str) -> bool,
) -> HashMap<&'a TrackId, (&'a str, bool)> {
    let mut owners: HashMap<&TrackId, (&str, bool)> = HashMap::new();
    for (id, slug) in songs {
        let public = public(slug);
        owners
            .entry(id)
            .and_modify(|(_, known)| *known &= public)
            .or_insert((slug, public));
    }
    owners
}

#[uniffi::export]
impl Sonora {
    /// Starts a session on the account on show. Its code comes through the listener.
    pub fn start_session(&self) {
        self.player.send(Command::Session(Ask::Start));
    }

    /// Joins the session a six-digit code names, leaving the one the listener is in.
    pub fn join_session(&self, code: String) {
        self.player.send(Command::Session(Ask::Join(code)));
    }

    /// Leaves the session, or gives up a start or a join. A host ends it for everyone.
    pub fn leave_session(&self) {
        self.player.send(Command::Session(Ask::Leave));
    }

    /// Sends a member out of the session. Only the host can.
    pub fn remove_from_session(&self, member: String) {
        self.player.send(Command::Session(Ask::Remove(member)));
    }

    /// Pauses because something else took the sound, such as a call or headphones that came off. In a
    /// session the others play on, and the next play takes it up where it is by then.
    pub fn stand_aside(&self) -> Playback {
        self.player.tap(Command::Aside)
    }

    pub fn set_official_session_server(&self, on: bool) {
        self.accounts.settings.set_official_sessions(on);
    }

    /// Keeps `address` as the server sessions go through once a Sonora Sessions server answers there.
    pub async fn save_session_server(
        &self,
        address: String,
    ) -> Result<SessionServerAnswer, CoreError> {
        let address = address.trim().to_owned();
        if address.is_empty() {
            return Ok(SessionServerAnswer::Empty);
        }
        let Some(socket) = server::socket(&address) else {
            return Ok(SessionServerAnswer::Malformed);
        };
        let settings = self.accounts.settings.clone();
        self.run(async move {
            if let Err(error) = server::check(music::tls::client(), socket).await {
                log::info!("listening: no server at the address given: {error:#}");
                return Ok(SessionServerAnswer::Silent);
            }
            settings.set_session_server(address);
            Ok(SessionServerAnswer::Saved)
        })
        .await
    }
}
