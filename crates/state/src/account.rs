use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use account::connect::{self, About, Companion, Login, There};
use account::{Browser, Member, News, Now, Order, Playing, Refusal, Told};
use gpui::{App, Context, Entity, EventEmitter, Task};
use music::connect::Snapshot;
use music::{Track, TrackId};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, watch};
use tokio::task::{JoinHandle, JoinSet};

use crate::history::HistoryEdited;
use crate::scrobble::PlayNews;
use crate::{
    AppSettings, History, Io, Library, LibraryEvent, Network, Outcome, Playback, Queue,
    Reconnected, Scrobbling, Session, Shelf, Toast, Toasts, join,
};

/// How long a sync that failed waits for another try, unless something asks for one before.
const AGAIN: Duration = Duration::from_secs(60);
/// How long a change waits for the ones that follow it, so a run of them goes out at once.
const SETTLE: Duration = Duration::from_millis(300);
/// How long a change of the favorites waits for the ones that follow it.
const LOVES_SETTLE: Duration = Duration::from_secs(10);
/// How long favorites that could not be sent wait for another try.
const LOVES_AGAIN: Duration = Duration::from_secs(10 * 60);
/// What other devices are told this one is.
const KIND: &str = "computer";

/// What the account tells of the listener's other devices, for [`crate::Devices`] to carry out.
pub(crate) enum AccountNews {
    /// Another device plays something else, or other ones are connected.
    Devices,
    /// Another device has this one do something.
    Order(Box<Order>),
    /// Another device has the music now, so this one lets go of it.
    Taken,
    /// Sonora Remote is back on here, so this app takes playback if it plays and lets go of it otherwise.
    Rejoined,
    /// An order did not reach the device with this id.
    Unreachable(i64),
}

/// How the history here stands next to the one the account holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountSync {
    Syncing,
    Synced,
    /// The server could not be reached. The changes wait for it.
    Waiting,
}

/// How far a sign-in has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SigningIn {
    /// The server is asked whether it lets an app sign in, or the sign-in is being saved.
    Connecting,
    /// The listener finishes in the browser.
    Browser,
}

/// What the account told of the listener's friends, for `Friends` to read them again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendNews {
    /// Someone became a friend, asked to be one or sent an invitation, or no longer does.
    Changed,
    /// A friend plays something else.
    Activity,
}

/// The connection of a sign-in, which ends when this is dropped.
struct Connection {
    /// Follows the account and passes on what plays here.
    _work: JoinSet<()>,
    /// Takes in what the account tells.
    _news: Task<()>,
}

/// The listener's Sonora account, which no provider's sign-in touches. It signs the listener in
/// through the browser, keeps the history here and the one the account holds the same, tells the account
/// what plays and which songs are favorites, and goes on with what another device plays.
pub struct Account {
    history: Entity<History>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    library: Entity<Library>,
    session: Entity<Session>,
    io: Io,
    member: Option<Arc<Member>>,
    /// The Fluent key of what went wrong with the sign-in.
    problem: Option<&'static str>,
    /// Waits for the browser. Dropping it gives the sign-in up.
    signing: Option<(SigningIn, Task<()>)>,
    /// Saves a sign-in the server has granted, which can no longer be given up.
    entering: Option<Task<()>>,
    /// Asks for the name and the picture the account has now.
    renewing: Option<Task<()>>,
    /// Writes them down for the next launch. The file is not removed before this is done.
    keeping: Option<JoinHandle<()>>,
    sync: AccountSync,
    syncing: Option<Task<()>>,
    /// Whether something changed since the sync under way began.
    again: bool,
    /// Waits out [`SETTLE`] before a sync.
    settling: Option<Task<()>>,
    /// Waits before the favorites are looked at, or sends them.
    loving: Option<Task<()>>,
    /// The favorites the account was last told of, so unchanged ones are not compared again.
    loved: Vec<Weak<Vec<Track>>>,
    /// Whether a like may have been taken back that the account has not heard of.
    unloved: bool,
    connection: Option<Connection>,
    /// Has a connection that broke opened again at once.
    hurry: Arc<Notify>,
    /// What the account should show as playing and since when. Only the newest news matters.
    now: watch::Sender<Told>,
    /// The player here while this device has the music, with the account it is from.
    player: Option<(Arc<Snapshot>, Option<Login>)>,
    /// The song the lyrics on show are of, and the source they are from.
    lyrics: Option<(TrackId, &'static str)>,
    /// Whether this app takes part in Sonora Remote. Without it the account tells of no other device, and only friends see
    /// what plays here.
    remote: bool,
    /// Whether Sonora Remote was switched on and the account has not opened the connection for it yet.
    rejoining: bool,
    /// What another device plays, or paused last.
    there: Option<There>,
    /// The other devices that are connected.
    companions: Vec<Companion>,
    /// Whether the server has told which ones those are since the connection opened.
    told_devices: bool,
    /// What the other devices are told of this one. Only the newest matters.
    about: watch::Sender<About>,
    /// Takes the orders for them to the worker that passes them on.
    orders: UnboundedSender<(i64, Order)>,
    /// Who is signed in, for that worker.
    signed: watch::Sender<Option<Arc<Member>>>,
    /// Whether the server holds a connection open. One that cannot would take a paused song for one
    /// that plays, so it is only told that nothing does.
    live: bool,
    /// Whether the connection was opened anew and what plays elsewhere has not been told since.
    reopened: bool,
}

impl EventEmitter<AccountNews> for Account {}
/// The songs of `lists` as the account is told of them.
fn named(lists: &[Arc<Vec<Track>>]) -> Vec<account::Favorite> {
    let songs = lists.iter().flat_map(|list| list.iter());
    songs.filter_map(account::favorite).collect()
}

impl EventEmitter<FriendNews> for Account {}

impl Account {
    pub fn new(
        history: Entity<History>,
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        library: Entity<Library>,
        scrobbling: &Entity<Scrobbling>,
        network: &Entity<Network>,
        cx: &mut Context<Self>,
    ) -> Self {
        let io = Io::global(cx);
        cx.subscribe(&history, |this, _, _: &HistoryEdited, cx| this.settle(cx))
            .detach();
        cx.observe(&library, |this, _, cx| this.love_in(LOVES_SETTLE, cx))
            .detach();
        cx.subscribe(&library, |this, _, event, cx| {
            if let LibraryEvent::TrackFavoriteChanged(track, false) = event {
                this.unlove(track, cx);
            }
        })
        .detach();
        cx.subscribe(network, |this, _, _: &Reconnected, cx| {
            this.hurry.notify_one();
            this.sync(cx);
            this.loving = None;
            this.love_in(LOVES_SETTLE, cx);
        })
        .detach();
        // the play is in the history by now, which is the one another device goes on with
        cx.subscribe(scrobbling, |this, _, news, cx| {
            if matches!(news, PlayNews::Playing) {
                this.tell_again(cx);
            }
        })
        .detach();

        let (orders, asked) = unbounded_channel();
        let (signed, member) = watch::channel(None);
        let (failed, mut unreachable) = unbounded_channel();
        io.spawn(account::pass_orders(
            asked,
            move || member.borrow().clone(),
            move |device| {
                failed.send(device).ok();
            },
        ));
        cx.spawn(async move |this, cx| {
            while let Some(device) = unreachable.recv().await {
                let told = this.update(cx, |_, cx| cx.emit(AccountNews::Unreachable(device)));
                if told.is_err() {
                    return;
                }
            }
        })
        .detach();
        let restored = io.spawn_blocking(account::restore);
        cx.spawn(async move |this, cx| {
            let Ok(Some(member)) = restored.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.enter(member, cx);
                this.renew(cx);
            })
            .ok();
        })
        .detach();
        Self {
            session: history.read(cx).session(),
            history,
            playback,
            queue,
            library,
            io,
            member: None,
            problem: None,
            signing: None,
            entering: None,
            renewing: None,
            keeping: None,
            sync: AccountSync::Synced,
            syncing: None,
            again: false,
            settling: None,
            loving: None,
            loved: Vec::new(),
            unloved: false,
            connection: None,
            hurry: Arc::default(),
            now: watch::Sender::new((Now::Over, Instant::now())),
            player: None,
            lyrics: None,
            remote: true,
            rejoining: false,
            there: None,
            companions: Vec::new(),
            told_devices: false,
            about: watch::channel(About::default()).0,
            orders,
            signed,
            live: false,
            reopened: false,
        }
    }

    /// Tells the account what this device plays or paused, `None` once it has no music any more. `login` is
    /// the account the song is from, which only a song of a provider has.
    pub(crate) fn tell(
        &mut self,
        player: Option<(Arc<Snapshot>, Option<Login>)>,
        cx: &mut Context<Self>,
    ) {
        self.player = player;
        let now = match &self.player {
            Some(_) => self.current(cx),
            None => Now::Over,
        };
        self.now.send_replace((now, Instant::now()));
    }

    /// Takes in which source the lyrics on show are from, so the other devices show the same.
    pub(crate) fn shows_lyrics(&mut self, lyrics: Option<(TrackId, &'static str)>, cx: &App) {
        if self.lyrics == lyrics {
            return;
        }
        self.lyrics = lyrics;
        let Some((player, _)) = &self.player else {
            return;
        };
        let told = player.track.as_ref().map(|row| row.id.as_str());
        let track = self.playback.read(cx).track();
        // a new song is told with its lyrics once the queue has it too, and a pause told again would
        // count as later than one on another device since
        if player.playing && told == track.and_then(|track| track.provider_id()) {
            self.tell_again(cx);
        }
    }

    /// The source of the lyrics another device shows for the song, once it told of one.
    pub(crate) fn lyrics_there(&self, song: &TrackId) -> Option<&str> {
        let there = self.there.as_ref()?;
        let track = there.state.track.as_ref()?;
        (song.provider()? == track.id).then_some(there.lyrics.as_deref()?)
    }

    /// Tells the account anew what plays here, when it may have forgotten it or there is more to tell.
    fn tell_again(&self, cx: &App) {
        if self.player.is_some() {
            self.now.send_replace((self.current(cx), Instant::now()));
        }
    }

    /// What the account is told of the current song and what is around it.
    fn current(&self, cx: &App) -> Now {
        let Some((player, login)) = &self.player else {
            return Now::Over;
        };
        let session = self.session.read(cx);
        let playback = self.playback.read(cx);
        let Some((track, id, provider)) = playback.track().and_then(|track| {
            let id = track.id.as_ref()?;
            Some((track, id, session.track_slug(id)?))
        }) else {
            return Now::Over;
        };
        let queue = self.queue.read(cx);
        let next = queue.upcoming().filter(|track| track.playable);
        let next = next.filter_map(|track| {
            let provider = session.track_slug(track.id.as_ref()?)?;
            Some(account::song(provider, track))
        });
        let lyrics = self.lyrics.as_ref().filter(|(of, _)| of == id);
        let lyrics = lyrics.map(|(_, source)| (*source).to_owned());
        let playing = Box::new(Playing {
            began: self.history.read(cx).began(id),
            song: Some(account::song(provider, track)),
            position_ms: playback.live_position().as_millis() as u64,
            next: next.take(account::MOST_NEXT).collect(),
            paused: !player.playing,
            shuffle: queue.shuffle(),
            repeat: connect::repeat_there(queue.repeat()),
            volume: Some(connect::percent(player.volume)),
            details: login
                .clone()
                .and_then(|login| connect::details(Some(login), lyrics, player)),
        });
        let now = match (player.playing, self.live) {
            (true, _) => Now::Playing(playing),
            (false, true) => Now::Paused(playing),
            (false, false) => Now::Over,
        };
        match self.remote {
            true => now,
            false => now.for_friends(),
        }
    }

    /// Has the other devices pause, since the music plays here now. Without Sonora Remote they play on.
    pub(crate) fn take(&self) {
        let Some(member) = self.member.clone().filter(|_| self.remote) else {
            return;
        };
        self.io.spawn(async move {
            if let Err(error) = account::take(&member).await {
                log::warn!("account: cannot pause the other devices: {error:#}");
            }
        });
    }

    /// The listener's other connected devices with Sonora.
    pub(crate) fn companions(&self) -> &[Companion] {
        &self.companions
    }

    /// Whether [`Self::companions`] is what the server says now, so a device missing from it is gone.
    pub(crate) fn knows_devices(&self) -> bool {
        self.told_devices
    }

    /// What another device plays, or what it paused after every other one. The device may be gone by now.
    pub(crate) fn there(&self) -> Option<&There> {
        self.there.as_ref()
    }

    /// Takes the orders for other devices, each with the id of its device.
    pub(crate) fn orders(&self) -> UnboundedSender<(i64, Order)> {
        self.orders.clone()
    }

    /// Tells the other devices about this one, now and after every new connection.
    pub(crate) fn introduce(&self, about: About) {
        self.about.send_if_modified(|known| {
            let changed = *known != about;
            *known = about;
            // a connection that opens tells it by itself
            changed && self.live
        });
    }

    /// Has the song `id` count as the play that `began` on another device, once it goes on here.
    pub(crate) fn goes_on(&self, id: TrackId, began: i64, cx: &mut Context<Self>) {
        self.history
            .update(cx, |history, _| history.goes_on(id, began));
    }

    /// When the latest play of the song `id` made here began.
    pub(crate) fn began(&self, id: &TrackId, cx: &App) -> Option<i64> {
        self.history.read(cx).began(id)
    }

    /// Who is signed in here.
    pub fn member(&self) -> Option<&Member> {
        self.member.as_deref()
    }

    /// [`Self::member`] for work that outlives a borrow.
    pub(crate) fn signed_in(&self) -> Option<Arc<Member>> {
        self.member.clone()
    }

    pub fn synced(&self) -> AccountSync {
        self.sync
    }

    pub fn problem(&self) -> Option<&'static str> {
        self.problem
    }

    /// The sign-in under way.
    pub fn signing(&self) -> Option<SigningIn> {
        match self.entering {
            Some(_) => Some(SigningIn::Connecting),
            None => self.signing.as_ref().map(|(stage, _)| *stage),
        }
    }

    /// Opens the browser to sign in there and waits until the listener has finished. No `server` means the
    /// official one. Everything the history here holds goes to the account.
    pub fn sign_in(&mut self, server: Option<&str>, cx: &mut Context<Self>) {
        if self.entering.is_some() {
            return;
        }
        let server = match server {
            None => account::OFFICIAL.to_owned(),
            Some(typed) if typed.trim().is_empty() => {
                return self.fail("settings-account-no-server", cx);
            }
            Some(typed) => match account::address(typed) {
                Some(server) => server,
                None => return self.fail("settings-account-bad-address", cx),
            },
        };
        self.problem = None;
        let io = self.io.clone();
        let work = cx.spawn(async move |this, cx| {
            let begun = join(io.spawn(async move { Browser::begin(&server).await })).await;
            let entered = match begun {
                Ok(browser) => {
                    let opened = this.update(cx, |this, cx| {
                        if let Some((stage, _)) = &mut this.signing {
                            *stage = SigningIn::Browser;
                        }
                        cx.open_url(&browser.address());
                        cx.notify();
                    });
                    if opened.is_err() {
                        return;
                    }
                    // dropped with this task, the set ends the wait and closes the port
                    let mut waiting = JoinSet::new();
                    waiting.spawn_on(browser.finish(), &io.handle());
                    match waiting.join_next().await {
                        Some(Ok(entered)) => entered,
                        _ => return,
                    }
                }
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                this.signing = None;
                match entered {
                    Ok(member) => this.admit(member, cx),
                    Err(error) => this.refused(&error, cx),
                }
            })
            .ok();
        });
        self.signing = Some((SigningIn::Connecting, work));
        cx.notify();
    }

    /// Notes a granted sign-in for the next launch and has the history follow the account. When that cannot be
    /// written the sign-in is given back to the server.
    fn admit(&mut self, member: Member, cx: &mut Context<Self>) {
        let store = self.history.read(cx).store();
        let kept = member.clone();
        let saved = self.io.spawn_blocking(move || {
            account::keep(&kept)?;
            store.join().inspect_err(|_| account::forget())
        });
        self.entering = Some(cx.spawn(async move |this, cx| {
            let saved = join(saved).await;
            this.update(cx, |this, cx| {
                this.entering = None;
                match saved {
                    Ok(()) => this.enter(member, cx),
                    Err(error) => {
                        log::warn!("account: cannot save the sign-in: {error:#}");
                        this.end(Arc::new(member));
                        this.fail("settings-account-unsaved", cx);
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Ends the sign-in of `member` on the server.
    fn end(&self, member: Arc<Member>) {
        self.io.spawn(async move {
            if let Err(error) = account::leave(&member).await {
                log::warn!("account: cannot end the sign-in on the server: {error:#}");
            }
        });
    }

    /// Drops a sign-in that the listener has not finished yet.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.signing = None;
        self.problem = None;
        cx.notify();
    }

    /// Takes over the name and the picture the listener has on the web by now.
    fn renew(&mut self, cx: &mut Context<Self>) {
        let Some(member) = self.member.clone() else {
            return;
        };
        let asked = member.clone();
        self.renewing = Some(self.io.load(
            async move { account::refresh(&asked).await },
            move |this: &mut Self, fresh, cx| {
                let same = this
                    .member
                    .as_ref()
                    .is_some_and(|held| Arc::ptr_eq(held, &member));
                match fresh {
                    Ok(fresh) if same && fresh != *member => {
                        let fresh = Arc::new(fresh);
                        let kept = fresh.clone();
                        this.keeping = Some(this.io.spawn_blocking(move || {
                            if let Err(error) = account::keep(&kept) {
                                log::warn!("account: cannot save the profile: {error:#}");
                            }
                        }));
                        this.member = Some(fresh);
                        cx.notify();
                    }
                    Ok(_) => {}
                    Err(error) => log::debug!("account: cannot read the profile: {error:#}"),
                }
            },
            cx,
        ));
    }

    /// Signs this device out. What it played stays here and with the account, and what other devices
    /// played leaves the history here.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        let Some(member) = self.member.clone() else {
            return;
        };
        self.end(member);
        self.part(cx);
    }

    fn enter(&mut self, member: Member, cx: &mut Context<Self>) {
        let member = Arc::new(member);
        self.member = Some(member.clone());
        self.signed.send_replace(Some(member.clone()));
        self.history
            .update(cx, |history, cx| history.follow_account(true, cx));
        self.sync(cx);
        // the last run may have ended before a like that was taken back was sent
        self.unloved = true;
        self.love_in(LOVES_SETTLE, cx);
        self.connect(member, cx);
        cx.notify();
    }

    /// Switches Sonora Remote as `settings` say, now and after every change of them.
    pub(crate) fn follow_settings(
        &mut self,
        settings: &Entity<AppSettings>,
        cx: &mut Context<Self>,
    ) {
        cx.observe(settings, |this, settings, cx| {
            this.share_playback(settings.read(cx).sonora_remote(), cx);
        })
        .detach();
        self.share_playback(settings.read(cx).sonora_remote(), cx);
    }

    /// Switches Sonora Remote. The account keeps the history in step and tells of friends either way.
    fn share_playback(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.remote == on {
            return;
        }
        self.remote = on;
        let Some(member) = self.member.clone() else {
            return;
        };
        self.connection = None;
        self.forget_devices(cx);
        self.rejoining = on;
        self.connect(member, cx);
    }

    /// Opens the connection of `member` in place of the one before.
    fn connect(&mut self, member: Arc<Member>, cx: &mut Context<Self>) {
        let (heard, news) = unbounded_channel();
        let mut work = JoinSet::new();
        let (own, hurry, remote) = (member.clone(), self.hurry.clone(), self.remote);
        let follow = async move {
            account::follow(&own, KIND, remote, false, &hurry, |news| {
                heard.send(news).ok();
            })
            .await;
        };
        work.spawn_on(follow, &self.io.handle());
        let (own, mut about) = (member.clone(), self.about.subscribe());
        let introduce = async move {
            while about.changed().await.is_ok() {
                let known = about.borrow_and_update().clone();
                if let Err(error) = account::introduce(&own, &known).await {
                    log::warn!("account: cannot tell of this device: {error:#}");
                }
            }
        };
        // the accounts and the session of this device are only for the listener's other devices
        if remote {
            work.spawn_on(introduce, &self.io.handle());
        }
        let now = self.now.subscribe();
        let tell = account::pass_on(now, move || Some(member.clone()));
        work.spawn_on(tell, &self.io.handle());
        self.connection = Some(Connection {
            _work: work,
            _news: self.listen(news, cx),
        });
    }

    /// Forgets what the connection before told of the other devices.
    fn forget_devices(&mut self, cx: &mut Context<Self>) {
        self.there = None;
        self.companions.clear();
        self.told_devices = false;
        (self.live, self.rejoining) = (false, false);
        cx.emit(AccountNews::Devices);
    }

    /// Takes in what the account tells until the device is signed out.
    fn listen(&self, mut news: UnboundedReceiver<News>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Some(news) = news.recv().await {
                if this.update(cx, |this, cx| this.hear(news, cx)).is_err() {
                    return;
                }
            }
            // the sync finds out by itself that the sign-in ended
            this.update(cx, |this, cx| this.sync(cx)).ok();
        })
    }

    fn hear(&mut self, news: News, cx: &mut Context<Self>) {
        match news {
            News::Open => {
                self.told_devices = false;
                self.sync(cx);
                self.reopened = std::mem::replace(&mut self.live, true);
                self.about.send_modify(|_| {});
                if std::mem::take(&mut self.rejoining) {
                    // it tells what plays here, and nothing of a song that only waits
                    cx.emit(AccountNews::Rejoined);
                } else if !self.reopened {
                    // the account may still show what played here before the app was closed
                    self.now.send_replace((self.current(cx), Instant::now()));
                }
                cx.emit(FriendNews::Changed);
            }
            News::History => self.sync(cx),
            News::Elsewhere(found) => {
                self.there = found.map(|found| There::new(&found));
                let plays = |player: &Snapshot| player.playing;
                let here = self.player.as_ref();
                // a pause told again would count as later than one on another device since
                if std::mem::take(&mut self.reopened)
                    && here.is_some_and(|(player, _)| plays(player))
                {
                    // both went on by themselves while the connection was lost, and the one that comes
                    // back gives way
                    match self.there.as_ref().is_some_and(|there| plays(&there.state)) {
                        true => cx.emit(AccountNews::Taken),
                        false => self.tell_again(cx),
                    }
                }
                cx.emit(AccountNews::Devices);
            }
            News::Devices(devices) => {
                self.companions = devices.iter().map(Companion::new).collect();
                self.told_devices = true;
                cx.emit(AccountNews::Devices);
            }
            News::Order(order) => cx.emit(AccountNews::Order(order)),
            News::Taken => cx.emit(AccountNews::Taken),
            News::Friends => cx.emit(FriendNews::Changed),
            News::Activity => cx.emit(FriendNews::Activity),
        }
    }

    /// Forgets the sign-in here and takes the account's plays out of the history.
    fn part(&mut self, cx: &mut Context<Self>) {
        self.member = None;
        self.signed.send_replace(None);
        self.renewing = None;
        self.connection = None;
        self.forget_devices(cx);
        self.settling = None;
        self.loving = None;
        self.loved.clear();
        self.syncing = None;
        self.again = false;
        self.sync = AccountSync::Synced;
        let store = self.history.read(cx).store();
        let keeping = self.keeping.take();
        let left = self.io.spawn(async move {
            if let Some(keeping) = keeping {
                keeping.await.ok();
            }
            tokio::task::spawn_blocking(move || {
                account::forget();
                store.leave()
            })
            .await?
        });
        let history = self.history.clone();
        cx.spawn(async move |_, cx| {
            if let Err(error) = join(left).await {
                log::warn!("account: cannot leave the account: {error:#}");
            }
            history.update(cx, |history, cx| history.follow_account(false, cx));
        })
        .detach();
        cx.notify();
    }

    /// Syncs once the changes stop coming.
    fn settle(&mut self, cx: &mut Context<Self>) {
        self.sync_in(SETTLE, cx);
    }

    /// Syncs after `wait`, unless another one is asked for meanwhile.
    fn sync_in(&mut self, wait: Duration, cx: &mut Context<Self>) {
        if self.member.is_none() {
            return;
        }
        self.settling = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.settling = None;
                this.sync(cx);
            })
            .ok();
        }));
    }

    /// Hands over what changed here and takes in what changed elsewhere. A change that comes while
    /// a sync is under way makes another one follow it.
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(member) = self.member.clone() else {
            return;
        };
        if self.syncing.is_some() {
            self.again = true;
            return;
        }
        if self.sync == AccountSync::Waiting {
            self.sync = AccountSync::Syncing;
            cx.notify();
        }
        let store = self.history.read(cx).store();
        self.syncing = Some(self.io.load(
            async move { account::sync(&member, &store).await },
            |this: &mut Self, synced, cx| {
                this.syncing = None;
                let changed = match synced {
                    Ok(changed) => changed,
                    Err(error) => return this.missed(&error, cx),
                };
                if this.sync != AccountSync::Synced {
                    this.sync = AccountSync::Synced;
                    cx.notify();
                }
                if changed {
                    this.history.update(cx, |history, cx| history.reread(cx));
                }
                if std::mem::take(&mut this.again) {
                    this.sync(cx);
                }
            },
            cx,
        ));
    }

    /// Looks at the favorites after `wait`, unless that is due already.
    fn love_in(&mut self, wait: Duration, cx: &mut Context<Self>) {
        if self.member.is_none() || self.loving.is_some() {
            return;
        }
        self.loving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.loving = None;
                this.love(cx);
            })
            .ok();
        }));
    }

    /// Tells the account of the favorite songs it has not heard of, the first time all of them, and of
    /// the likes that were taken back. The provider has to have listed the favorites, so the ones added
    /// in its own app go along.
    fn love(&mut self, cx: &mut Context<Self>) {
        let Some(member) = self.member.clone() else {
            return;
        };
        let lists = self.favorites(cx);
        let news: Vec<_> = lists
            .iter()
            .filter(|list| {
                let told = self.loved.iter().filter_map(Weak::upgrade);
                !told.into_iter().any(|told| Arc::ptr_eq(&told, list))
            })
            .cloned()
            .collect();
        if news.is_empty() && !self.unloved {
            return;
        }
        self.unloved = false;
        let store = self.history.read(cx).store();
        let sent = lists.iter().map(Arc::downgrade).collect();
        self.loving = Some(self.io.load(
            async move {
                let songs = named(&news);
                drop(news);
                account::love(&member, &store, songs).await
            },
            move |this: &mut Self, told, cx| {
                this.loving = None;
                match told {
                    Ok(()) => {
                        this.loved = sent;
                        // what changed meanwhile
                        this.love(cx);
                    }
                    Err(error) => {
                        log::warn!("account: cannot send the favorites: {error:#}");
                        this.unloved = true;
                        this.love_in(LOVES_AGAIN, cx);
                    }
                }
            },
            cx,
        ));
    }

    /// Notes that the listener took back the like of `track` and tells the account soon. It is noted
    /// first, so it is not lost while the account cannot be reached.
    fn unlove(&mut self, track: &Track, cx: &mut Context<Self>) {
        let Some(song) = account::favorite(track).filter(|_| self.member.is_some()) else {
            return;
        };
        let store = self.history.read(cx).store();
        let library = self.library.read(cx);
        let left: Vec<_> = [Shelf::Streaming, Shelf::Local]
            .into_iter()
            .filter_map(|shelf| library.whole_favorites(shelf))
            .collect();
        let noted = self.io.load(
            async move { store.unloved(&song, &named(&left)) },
            |this: &mut Self, noted, cx| match noted {
                Ok(()) => {
                    this.unloved = true;
                    this.love_in(LOVES_SETTLE, cx);
                }
                Err(error) => {
                    log::warn!("account: cannot note a like that was taken back: {error:#}");
                }
            },
            cx,
        );
        noted.detach();
    }

    /// The favorite songs of the streaming provider and of the files, where they are known in full.
    fn favorites(&self, cx: &App) -> Vec<Arc<Vec<Track>>> {
        let library = self.library.read(cx);
        [Shelf::Streaming, Shelf::Local]
            .into_iter()
            .filter_map(|shelf| library.confirmed_favorites(shelf))
            .collect()
    }

    /// Takes in a sync that failed. The changes stay noted and go out with the next one.
    fn missed(&mut self, error: &anyhow::Error, cx: &mut Context<Self>) {
        self.again = false;
        if Refusal::of(error) == Some(Refusal::SignedOut) {
            Toasts::post(Toast::new(Outcome::Warning, "toast-account-signed-out"), cx);
            return self.part(cx);
        }
        log::warn!("account: cannot sync the history: {error:#}");
        self.sync = AccountSync::Waiting;
        self.sync_in(AGAIN, cx);
        cx.notify();
    }

    fn refused(&mut self, error: &anyhow::Error, cx: &mut Context<Self>) {
        log::warn!("account: cannot sign in: {error:#}");
        let problem = match Refusal::of(error) {
            Some(Refusal::NotAServer) => "settings-account-bad-server",
            Some(Refusal::Expired) => "settings-account-expired",
            Some(Refusal::Busy) => "settings-account-busy",
            _ => "settings-account-unreachable",
        };
        self.fail(problem, cx);
    }

    fn fail(&mut self, problem: &'static str, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }
}
