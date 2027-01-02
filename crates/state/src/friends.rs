use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use account::{Asked, Echo, Glance, Member, Person, Song};
use gpui::{Context, Entity, SharedString, Task};

use crate::{
    Account, FriendNews, Io, Listening, Network, Outcome, Reconnected, SongFinder, Toast, Toasts,
    join,
};

/// How often the friends are read again while their panel shows, since a song also ends without news.
const EVERY: Duration = Duration::from_secs(60);

/// How long the next read waits after news of what a friend plays. A friend who skips through songs, or
/// whose app reports without end, would otherwise have the list read back to back.
const PAUSE: Duration = Duration::from_secs(1);

/// How long the page of a friend is shown as it was read before it is read again.
const FRESH: Duration = Duration::from_secs(60);

/// How long the listener stops typing before suggestions are looked for.
const SETTLE: Duration = Duration::from_millis(140);

/// How reading the friends went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendsState {
    /// They were not read yet.
    Loading,
    Ready,
    /// They could not be read, and there is nothing older to show.
    Failed,
}

/// The page of a friend as it was read, and the read that goes on.
#[derive(Default)]
struct Page {
    glance: Option<Glance>,
    read: Option<Instant>,
    failed: bool,
    reading: Option<Task<()>>,
}

/// The friends of the listener's Sonora account, what they play, and inviting each other to a Sonora
/// Session. It holds nothing while no account is signed in.
pub struct Friends {
    account: Entity<Account>,
    listening: Entity<Listening>,
    /// Looks up what the friends play while the panel shows.
    finder: Entity<SongFinder>,
    io: Io,
    member: Option<Arc<Member>>,
    circle: account::Friends,
    /// What the friends played lately, the newest first, once it was read for the panel.
    feed: Option<Vec<Echo>>,
    state: FriendsState,
    reading: Option<Task<()>>,
    /// Whether something changed since the read under way began.
    again: bool,
    /// Whether the panel shows, which only then follows what friends play and what they played.
    wanted: bool,
    beat: Option<Task<()>>,
    /// Runs for [`PAUSE`] after news of what a friend plays had the friends read.
    pausing: Option<Task<()>>,
    /// Whether a friend went on to something else while [`Self::pausing`] ran.
    missed: bool,
    /// What is being asked of the server, by the friend it is about.
    changing: HashMap<String, Task<()>>,
    adding: Option<Task<()>>,
    /// The profiles last found for the name that is being typed.
    suggested: Vec<Person>,
    suggesting: Option<Task<()>>,
    /// The Fluent key of what went wrong with adding a friend.
    problem: Option<&'static str>,
    /// Counts the friends asked, so a field knows when to empty itself.
    added: usize,
    /// The session the listener is in.
    code: Option<String>,
    /// Those to invite once the session that is being started is up.
    waiting: Vec<String>,
    /// Those invited to the session in `code`.
    invited: HashSet<String>,
    /// Whether the dialog that invites friends to the session in `code` was opened.
    inviting: bool,
    /// The toasts of the invitations, by who sent them and when.
    told: HashMap<(String, i64), usize>,
    /// The toasts of the friend requests, by who sent them.
    requests: HashMap<String, usize>,
    /// The pages of the friends the listener looked at, by their name.
    pages: HashMap<String, Page>,
}

impl Friends {
    pub fn new(
        account: Entity<Account>,
        listening: Entity<Listening>,
        finder: Entity<SongFinder>,
        network: &Entity<Network>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&account, |this, _, cx| this.on_account(cx))
            .detach();
        cx.subscribe(&account, |this, _, news: &FriendNews, cx| match news {
            FriendNews::Changed => this.read(cx),
            FriendNews::Activity => this.glance(cx),
        })
        .detach();
        cx.subscribe(network, |this, _, _: &Reconnected, cx| this.read(cx))
            .detach();
        cx.observe(&listening, |this, _, cx| this.on_listening(cx))
            .detach();
        Self {
            account,
            listening,
            finder,
            io,
            member: None,
            circle: account::Friends::default(),
            feed: None,
            state: FriendsState::Loading,
            reading: None,
            again: false,
            wanted: false,
            beat: None,
            pausing: None,
            missed: false,
            changing: HashMap::new(),
            adding: None,
            suggested: Vec::new(),
            suggesting: None,
            problem: None,
            added: 0,
            code: None,
            waiting: Vec::new(),
            invited: HashSet::new(),
            inviting: false,
            told: HashMap::new(),
            requests: HashMap::new(),
            pages: HashMap::new(),
        }
    }

    /// The account whose friends these are.
    pub fn member(&self) -> Option<&Member> {
        self.member.as_deref()
    }

    pub fn state(&self) -> FriendsState {
        self.state
    }

    /// The friends, the requests and the invitations as last read.
    pub fn circle(&self) -> &account::Friends {
        &self.circle
    }

    /// Whether a request or an invitation waits for the listener.
    pub fn awaited(&self) -> bool {
        !self.circle.asking.is_empty() || !self.circle.invites.is_empty()
    }

    /// Whether something is being asked of the server about `name`.
    pub fn changing(&self, name: &str) -> bool {
        self.changing.contains_key(name) || self.waiting.iter().any(|waiting| waiting == name)
    }

    /// Whether `name` was invited to the session the listener is in.
    pub fn invited(&self, name: &str) -> bool {
        self.invited.contains(name)
    }

    /// The friends who can be invited to a session, which takes a Sonora app of their own. Whoever
    /// an older server says nothing about can be.
    pub fn invitable(&self) -> impl Iterator<Item = &Person> {
        let friends = self.circle.friends.iter();
        let friends = friends.filter(|friend| friend.app != Some(false));
        friends.map(|friend| &friend.person)
    }

    /// Whether the friend called `name` is one of [`Self::invitable`].
    pub fn can_invite(&self, name: &str) -> bool {
        self.invitable().any(|person| person.name == name)
    }

    /// Whether the dialog that invites friends to the session is open. It needs an account and a session.
    pub fn invite_shown(&self) -> bool {
        self.inviting && self.member.is_some() && self.code.is_some()
    }

    /// Opens or closes the dialog that invites friends to the session. Opening it reads the friends
    /// again.
    pub fn show_invite(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.inviting = shown;
        if shown {
            self.read(cx);
        }
        cx.notify();
    }

    /// What the page of the friend called `name` shows, once it was read.
    pub fn page(&self, name: &str) -> Option<&Glance> {
        self.pages.get(name)?.glance.as_ref()
    }

    /// Whether the page of the friend called `name` could not be read and there is nothing older.
    pub fn page_failed(&self, name: &str) -> bool {
        let page = self.pages.get(name);
        page.is_some_and(|page| page.failed && page.glance.is_none())
    }

    /// What the friends with a public profile played lately, the newest first. It is `None` until it was
    /// read, which waits for the panel to show.
    pub fn feed(&self) -> Option<&[Echo]> {
        self.feed.as_deref()
    }

    /// Reads the page of `person` unless it was read a moment ago. Nobody can read a private one.
    pub fn look_at(&mut self, person: &Person, cx: &mut Context<Self>) {
        let Some(member) = self.member.clone().filter(|_| person.open) else {
            return;
        };
        let page = self.pages.entry(person.name.clone()).or_default();
        let fresh = page.read.is_some_and(|read| read.elapsed() < FRESH);
        if fresh || page.reading.is_some() {
            return;
        }
        page.failed = false;
        let name = person.name.clone();
        let asked = name.clone();
        page.reading = Some(self.io.load(
            async move { account::glance(&member, &asked).await },
            move |this: &mut Self, read, cx| {
                let page = this.pages.entry(name).or_default();
                page.reading = None;
                match read {
                    Ok(mut glance) => {
                        glance
                            .recent
                            .iter_mut()
                            .for_each(|past| vet(&mut past.song));
                        page.glance = Some(glance);
                        page.read = Some(Instant::now());
                    }
                    Err(error) => {
                        log::warn!("friends: cannot read a profile: {error:#}");
                        page.failed = true;
                    }
                }
                cx.notify();
            },
            cx,
        ));
        cx.notify();
    }

    /// Whether a request is on its way.
    pub fn adding(&self) -> bool {
        self.adding.is_some()
    }

    pub fn problem(&self) -> Option<&'static str> {
        self.problem
    }

    /// How many requests went through since the app started.
    pub fn added(&self) -> usize {
        self.added
    }

    /// Says whether the panel shows.
    pub fn want(&mut self, wanted: bool, cx: &mut Context<Self>) {
        if self.wanted == wanted {
            return;
        }
        self.wanted = wanted;
        self.beat = wanted.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(EVERY).await;
                    if this.update(cx, |this, cx| this.read(cx)).is_err() {
                        return;
                    }
                }
            })
        });
        self.look_up(cx);
        if wanted {
            self.read(cx);
        }
    }

    /// Has the songs of the friends found on the listener's provider while the panel shows.
    fn look_up(&self, cx: &mut Context<Self>) {
        let playing = self.circle.friends.iter().filter(|_| self.wanted);
        let songs = playing
            .filter_map(|friend| account::song_ref(&friend.now.as_ref()?.song))
            .collect();
        self.finder
            .update(cx, |finder, cx| finder.follow(songs, cx));
    }

    /// Drops what went wrong with the last request, as the listener types on or leaves.
    pub fn retype(&mut self, cx: &mut Context<Self>) {
        if self.problem.take().is_some() {
            cx.notify();
        }
    }

    /// Public profiles whose name begins with the one in `typed`, among those last found.
    pub fn suggested<'a>(&'a self, typed: &'a str) -> impl Iterator<Item = &'a Person> {
        let name = account::named(typed);
        self.suggested.iter().filter(move |person| {
            let start = person.name.get(..name.len());
            !name.is_empty() && start.is_some_and(|start| start.eq_ignore_ascii_case(name))
        })
    }

    /// Looks for profiles whose name begins with the one in `typed`, once the listener stops typing.
    /// Those found before stay until then.
    pub fn suggest(&mut self, typed: &str, cx: &mut Context<Self>) {
        let name = account::named(typed).to_owned();
        let Some(member) = self.member.clone().filter(|_| !name.is_empty()) else {
            self.suggested.clear();
            self.suggesting = None;
            return cx.notify();
        };
        let io = self.io.clone();
        self.suggesting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let find = async move { account::suggest(&member, &name).await };
            let found = join(io.spawn(find)).await;
            this.update(cx, |this, cx| {
                // a name can be typed out without them
                this.suggested = found.unwrap_or_else(|error| {
                    log::debug!("friends: cannot suggest anyone: {error:#}");
                    Vec::new()
                });
                cx.notify();
            })
            .ok();
        }));
    }

    /// Asks whoever `typed` names to be a friend: a name, or the address of their page.
    pub fn add(&mut self, typed: &str, cx: &mut Context<Self>) {
        let name = account::named(typed).to_owned();
        let Some(member) = self.member.clone() else {
            return;
        };
        if name.is_empty() || self.adding.is_some() {
            return;
        }
        let is = |other: &str| name.eq_ignore_ascii_case(other);
        let mut friends = self.circle.friends.iter();
        let problem = match is(&member.name) {
            true => Some("friends-add-self"),
            false => friends
                .any(|friend| is(&friend.person.name))
                .then_some("friends-already"),
        };
        if problem.is_some() {
            self.problem = problem;
            return cx.notify();
        }
        self.problem = None;
        let asked = name.clone();
        self.adding = Some(self.io.load(
            async move { account::befriend(&member, &asked).await },
            move |this: &mut Self, asked, cx| {
                this.adding = None;
                match asked {
                    // the field keeps the name, for the listener to correct it
                    Ok(Asked::Unknown) => this.problem = Some("friends-unknown"),
                    Ok(asked) => {
                        this.added += 1;
                        let key = match asked {
                            Asked::Friends => "toast-friend-added",
                            _ => "toast-friend-asked",
                        };
                        Toasts::about(Outcome::Done, key, name, cx);
                        this.read(cx);
                    }
                    Err(error) => {
                        log::warn!("friends: cannot ask for a friend: {error:#}");
                        this.problem = Some("friends-add-failed");
                    }
                }
                cx.notify();
            },
            cx,
        ));
        cx.notify();
    }

    /// Accepts what `name` asked.
    pub fn accept(&mut self, name: &str, cx: &mut Context<Self>) {
        self.change(
            name,
            |member, name| async move { account::befriend(&member, &name).await.map(|_| ()) },
            |_, _, _| {},
            cx,
        );
    }

    /// Ends the friendship with `name`, turns down what they asked or takes back what was asked of them.
    pub fn remove(&mut self, name: &str, cx: &mut Context<Self>) {
        self.change(
            name,
            |member, name| async move { account::unfriend(&member, &name).await },
            |_, _, _| {},
            cx,
        );
    }

    /// Invites `name` to the session the listener is in, or starts one for it.
    pub fn invite(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.changing(name) || self.invited(name) {
            return;
        }
        if let Some(code) = self.code.clone() {
            return self.send(name, code, cx);
        }
        self.waiting.push(name.to_owned());
        // the friend is told the code, so it need not come up for the listener to read out
        self.listening.update(cx, |listening, cx| {
            if !listening.asking() {
                listening.start(cx);
                listening.show_code(false, cx);
            }
        });
        self.on_listening(cx);
        cx.notify();
    }

    fn send(&mut self, name: &str, code: String, cx: &mut Context<Self>) {
        let sent = code.clone();
        self.change(
            name,
            |member, name| async move { account::invite(&member, &name, &sent).await },
            move |this, name, cx| {
                if this.code.as_ref() == Some(&code) {
                    this.invited.insert(name.to_owned());
                }
                Toasts::about(Outcome::Done, "toast-friend-invited", name.to_owned(), cx);
            },
            cx,
        );
    }

    /// Joins the session `name` invited the listener to. The invitation stays while no streaming
    /// provider is signed in to play it on.
    pub fn join(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(invite) = (self.circle.invites.iter()).find(|invite| invite.person.name == name)
        else {
            return;
        };
        let code = invite.code.clone();
        let ready = self.listening.read(cx).available(cx);
        self.listening
            .update(cx, |listening, cx| listening.join(&code, cx));
        if ready {
            self.dismiss(name, cx);
        }
    }

    /// Forgets the invitation of `name`.
    pub fn dismiss(&mut self, name: &str, cx: &mut Context<Self>) {
        self.change(
            name,
            |member, name| async move { account::dismiss(&member, &name).await },
            |this, name, cx| {
                (this.circle.invites).retain(|invite| invite.person.name != name);
                this.tell(cx);
            },
            cx,
        );
    }

    /// Asks something of the server about `name`, runs `done` once it went through and reads the friends
    /// again. Nothing happens while something else is asked about them.
    fn change<F: Future<Output = anyhow::Result<()>> + Send + 'static>(
        &mut self,
        name: &str,
        ask: impl FnOnce(Arc<Member>, String) -> F,
        done: impl FnOnce(&mut Self, &str, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(member) = self.member.clone() else {
            return;
        };
        if self.changing.contains_key(name) {
            return;
        }
        let name = name.to_owned();
        let task = self.io.load(
            ask(member, name.clone()),
            {
                let name = name.clone();
                move |this: &mut Self, asked, cx| {
                    match asked {
                        Ok(()) => done(this, &name, cx),
                        Err(error) => {
                            log::warn!("friends: cannot change a friend: {error:#}");
                            Toasts::show(Outcome::Failed, "toast-friend-failed", cx);
                        }
                    }
                    this.changing.remove(&name);
                    this.read(cx);
                    cx.notify();
                }
            },
            cx,
        );
        self.changing.insert(name, task);
        cx.notify();
    }

    /// Reads what the friends play while the panel shows, at most once every [`PAUSE`].
    fn glance(&mut self, cx: &mut Context<Self>) {
        if !self.wanted {
            return;
        }
        if self.pausing.is_some() {
            self.missed = true;
            return;
        }
        self.read(cx);
        self.pausing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |this, cx| {
                this.pausing = None;
                if std::mem::take(&mut this.missed) {
                    this.glance(cx);
                }
            })
            .ok();
        }));
    }

    /// Reads the friends, and what they played while the panel shows. A change that comes while they are being read has them read once more.
    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(member) = self.member.clone() else {
            return;
        };
        if self.reading.is_some() {
            self.again = true;
            return;
        }
        let wanted = self.wanted;
        self.reading = Some(self.io.load(
            async move {
                let feed = async {
                    match wanted {
                        true => account::feed(&member).await.map(Some),
                        false => Ok(None),
                    }
                };
                let (circle, feed) = tokio::join!(account::friends(&member), feed);
                circle.map(|circle| (circle, feed))
            },
            |this: &mut Self, read, cx| {
                this.reading = None;
                match read {
                    Ok((circle, feed)) => {
                        this.take_in(circle, cx);
                        match feed {
                            Ok(Some(mut feed)) => {
                                feed.iter_mut().for_each(|echo| vet(&mut echo.past.song));
                                this.feed = Some(feed);
                            }
                            Ok(None) => {}
                            // an older server does not have it
                            Err(error) => log::debug!("friends: cannot read the feed: {error:#}"),
                        }
                    }
                    Err(error) => {
                        log::warn!("friends: cannot read them: {error:#}");
                        if this.state == FriendsState::Loading {
                            this.state = FriendsState::Failed;
                        }
                    }
                }
                cx.notify();
                if std::mem::take(&mut this.again) {
                    this.read(cx);
                }
            },
            cx,
        ));
    }

    fn take_in(&mut self, mut circle: account::Friends, cx: &mut Context<Self>) {
        let playing = circle.friends.iter_mut().filter_map(|it| it.now.as_mut());
        playing.for_each(|heard| vet(&mut heard.song));
        let before = std::mem::replace(&mut self.circle, circle);
        self.close_requests(cx);
        // the dot on the icon stands for the requests that came before the app started
        if self.state == FriendsState::Ready {
            for person in &self.circle.asking {
                if before.asking.iter().all(|known| known.name != person.name) {
                    let (friends, name) = (cx.weak_entity(), person.name.clone());
                    let toast = Toast::new(Outcome::Info, "toast-friend-request")
                        .name(name.clone())
                        .action("friends-accept", move |cx| {
                            friends
                                .update(cx, |friends, cx| friends.accept(&name, cx))
                                .ok();
                        });
                    let toast = Toasts::post(toast, cx);
                    self.requests.insert(person.name.clone(), toast);
                }
            }
        }
        self.state = FriendsState::Ready;
        self.tell(cx);
        self.look_up(cx);
    }

    /// Takes down the toasts of the friend requests that are gone, so none of them answers for another
    /// account.
    fn close_requests(&mut self, cx: &mut Context<Self>) {
        let asking = &self.circle.asking;
        self.requests.retain(|name, toast| {
            let stays = asking.iter().any(|person| person.name == *name);
            if !stays {
                Toasts::close(*toast, cx);
            }
            stays
        });
    }

    /// Shows a toast for every new invitation and takes down those of the ones that are gone.
    fn tell(&mut self, cx: &mut Context<Self>) {
        let current: HashSet<(String, i64)> = (self.circle.invites.iter())
            .map(|invite| (invite.person.name.clone(), invite.at))
            .collect();
        self.told.retain(|invite, toast| {
            let stays = current.contains(invite);
            if !stays {
                Toasts::close(*toast, cx);
            }
            stays
        });
        for invite in current {
            if self.told.contains_key(&invite) {
                continue;
            }
            let (friends, name) = (cx.weak_entity(), invite.0.clone());
            let toast = Toast::new(Outcome::Info, "toast-friend-invite")
                .name(SharedString::from(name.clone()))
                .action("devices-session-join-confirm", move |cx| {
                    friends
                        .update(cx, |friends, cx| friends.join(&name, cx))
                        .ok();
                })
                .lasting();
            let toast = Toasts::post(toast, cx);
            self.told.insert(invite, toast);
        }
    }

    /// Takes in who is signed in to the account now.
    fn on_account(&mut self, cx: &mut Context<Self>) {
        let member = self.account.read(cx).signed_in();
        if member == self.member {
            return;
        }
        self.member = member;
        self.circle = account::Friends::default();
        self.feed = None;
        self.state = FriendsState::Loading;
        self.reading = None;
        self.again = false;
        self.pausing = None;
        self.missed = false;
        self.changing.clear();
        self.adding = None;
        self.suggested.clear();
        self.suggesting = None;
        self.problem = None;
        self.waiting.clear();
        self.invited.clear();
        self.inviting = false;
        self.pages.clear();
        self.close_requests(cx);
        self.tell(cx);
        self.look_up(cx);
        self.read(cx);
        cx.notify();
    }

    /// Takes in the session the listener is in now, and invites whoever waited for it to start.
    fn on_listening(&mut self, cx: &mut Context<Self>) {
        let listening = self.listening.read(cx);
        let code = listening.room().map(|room| room.code.clone());
        let asking = listening.asking();
        if code != self.code {
            self.code = code.clone();
            self.invited.clear();
            self.inviting = false;
            cx.notify();
        }
        match code {
            Some(code) => {
                for name in std::mem::take(&mut self.waiting) {
                    self.send(&name, code.clone(), cx);
                }
            }
            // the session did not start, so nobody is invited to the next one by surprise
            None if !asking && !self.waiting.is_empty() => {
                self.waiting.clear();
                cx.notify();
            }
            None => {}
        }
    }
}

/// Leaves out the cover of `song` when it is no address on the web. The server names it, and it could
/// have this app open a file or a share on the network.
fn vet(song: &mut Song) {
    song.cover.take_if(|cover| !music::picture::is_web(cover));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_friends_cover_never_names_a_file() {
        let vetted = |cover: &str| {
            let mut song = Song {
                cover: Some(cover.to_owned()),
                ..Song::default()
            };
            vet(&mut song);
            song.cover
        };
        for cover in [
            "file:///etc/hostname",
            "file:////host/share/a.png",
            r"\\host\share\a.png",
            "/etc/hostname",
            "icons/user.svg",
            "",
        ] {
            assert_eq!(vetted(cover), None, "{cover}");
        }
        let cover = "https://i.scdn.co/image/ab67616d0000b273";
        assert_eq!(vetted(cover).as_deref(), Some(cover));
    }
}
