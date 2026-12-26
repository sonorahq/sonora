use std::collections::HashSet;
use std::mem::DropGuard;
use std::rc::Rc;
use std::sync::Arc;

use archive::editors::{editors_key, remember, remembered};
use futures::{StreamExt as _, stream};
use gpui::{App, Context, Entity, Task};
use logic::home::{
    ADDED_LIMIT, RECENT_LIMIT, RETRIES, blank, composed, editors_shelf, library_mix, played_shelf,
    pruned, quick_picks,
};
use music::features::{AiMarks, EditorsPicks, Radio, SmartPlaylists, Stations};
use music::{Album, GenreItem, GenreSection, HomeFeed, MusicApi, Playlist, SectionLink, Track};
use tokio::task::AbortHandle;

use crate::releases::account;
use crate::{
    AppSettings, History, Io, Library, LibraryPart, LibraryState, Network, Reconnected, Releases,
    Session, SessionEvent, Shelf, join,
};

const STATIONS_TITLE: &str = "home-stations";
const RULE_READS: usize = 4;

/// The smart playlists for the active provider, from the first request until refresh.
#[derive(Default)]
enum SmartRead {
    #[default]
    Unread,
    Reading {
        _abort: DropGuard<AbortHandle, fn(AbortHandle)>,
        _task: Task<()>,
    },
    Ready(Vec<Playlist>),
}

impl SmartRead {
    /// Cancels the provider request as soon as Home drops the accompanying task.
    fn reading(task: Task<()>, request: AbortHandle) -> Self {
        Self::Reading {
            _abort: DropGuard::new(request, |handle| handle.abort()),
            _task: task,
        }
    }
}

/// The independent shelf requests and the feed error retained while a load can still fill Home.
#[derive(Default)]
struct ShelfLoads {
    feed_pending: bool,
    smart: SmartRead,
    feed_error: Option<String>,
}

impl ShelfLoads {
    fn pending(&self) -> bool {
        self.feed_pending || matches!(self.smart, SmartRead::Reading { .. })
    }

    /// Drops a pending request while keeping a completed shelf for this account.
    fn cancel_smart(&mut self) {
        if matches!(self.smart, SmartRead::Reading { .. }) {
            self.smart = SmartRead::Unread;
        }
    }

    /// A failed feed only replaces Home when every pending source has settled and it is empty.
    fn error(&self, mixing: bool, has_content: bool) -> Option<&str> {
        match self.pending() || mixing || has_content {
            true => None,
            false => self.feed_error.as_deref(),
        }
    }
}

pub struct Home {
    library: Entity<Library>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    io: Io,
    /// What the provider listed as played lately, as it came.
    recent: Rc<Vec<GenreItem>>,
    /// What follows the recent items: the provider's Quick picks, or a mix of the library when the
    /// provider has none.
    picks: Rc<Vec<GenreItem>>,
    /// `recent` and then `picks`, up to `PICKS_LIMIT`, which is what the page draws as Quick
    /// picks.
    quick_picks: Rc<Vec<GenreItem>>,
    /// Mixes picks from the library and the radio of its songs.
    mixing: Option<Task<()>>,
    /// The provider's shelves, as its feed listed them.
    sections: Rc<Vec<GenreSection>>,
    loads: ShelfLoads,
    /// Whether the current provider can play the stations listed in its feed.
    plays_stations: bool,
    /// The shelves every page opens with, then the rest of `sections`, which is what the page draws.
    page: Rc<Vec<GenreSection>>,
    /// What the history lists as played lately.
    played: Option<GenreSection>,
    releases: Entity<Releases>,
    /// The newest releases last put on the page, to tell when the feed of them lists others.
    released: Rc<Vec<Album>>,
    /// The shelf of editors' picks: the stored one until the provider's page of them answers.
    editors: Option<GenreSection>,
    cache: storage::Cache,
    /// Reads the editors' picks.
    picking: Option<Task<()>>,
    /// Whether the last read of the editors' picks failed, so the next load reads them again.
    unpicked: bool,
    /// How many fetches have ended with no feed at all since the last sign-in.
    failures: usize,
    /// Whether the home page is on screen. While it is, a lot may add to the page but never
    /// change what is already drawn, so nothing jumps under the user's eyes.
    visible: bool,
    /// The last lot that would have changed something on screen, kept whole for the moment
    /// the page is out of sight.
    pending: Option<HomeFeed>,
    task: Option<Task<()>>,
    naming: Option<Task<()>>,
}

impl Home {
    pub fn new(
        library: Entity<Library>,
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        releases: Entity<Releases>,
        history: Entity<History>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn => this.reload(cx),
            SessionEvent::SignedOut => {
                this.clear();
                cx.notify();
            }
            SessionEvent::LocalChanged => {
                if this.is_local(cx) {
                    this.reload(cx);
                }
            }
            // A mix still on its way may be asking the radio, so it is made again without it.
            SessionEvent::WentOffline => {
                this.loads.cancel_smart();
                this.mixing = None;
                this.mix(cx);
                cx.notify();
            }
            SessionEvent::Reconnected => {
                this.loads.cancel_smart();
                this.read_smart(cx);
            }
        })
        .detach();

        // The provider session may stay signed in while the connection is down.
        cx.subscribe(&Network::global(cx), |this, _, _: &Reconnected, cx| {
            this.read_smart(cx);
        })
        .detach();

        cx.observe(&library, |this, _, cx| this.mix(cx)).detach();
        cx.observe(&releases, |this, releases, cx| {
            let latest = releases.read(cx).latest();
            if Rc::ptr_eq(&latest, &this.released) {
                return;
            }
            this.released = latest;
            this.compose();
            cx.notify();
        })
        .detach();
        cx.observe(&history, |this, history, cx| {
            let played = played_shelf(history.read(cx).tracks());
            if played == this.played {
                return;
            }
            this.played = played;
            let before = this.page.clone();
            this.compose();
            // A page in view keeps its shelf as songs change, and a notice would close its menus.
            if this.page != before {
                cx.notify();
            }
        })
        .detach();
        // A restore that ends offline sends no event of its own, and Quick picks wait for it.
        cx.observe(&session, |this, _, cx| {
            this.mix(cx);
            cx.notify();
        })
        .detach();

        let played = played_shelf(history.read(cx).tracks());
        let mut home = Self {
            library,
            session,
            settings,
            io,
            recent: Rc::new(Vec::new()),
            picks: Rc::new(Vec::new()),
            quick_picks: Rc::new(Vec::new()),
            mixing: None,
            sections: Rc::new(Vec::new()),
            loads: ShelfLoads::default(),
            plays_stations: false,
            page: Rc::new(Vec::new()),
            played,
            releases,
            released: Rc::new(Vec::new()),
            editors: None,
            cache: storage::Cache::standard(),
            picking: None,
            unpicked: false,
            failures: 0,
            visible: false,
            pending: None,
            task: None,
            naming: None,
        };
        home.feed(cx);
        home
    }

    /// The shelves the page draws, with Stations first when the provider offers any.
    pub fn sections(&self) -> Rc<Vec<GenreSection>> {
        self.page.clone()
    }

    /// Whether either source of Home shelves is still on its way.
    pub fn is_feeding(&self) -> bool {
        self.loads.pending()
    }

    /// Why the page is empty, when the feed failed rather than came back empty. Nothing while
    /// a fetch or a mix of the library is in flight or the page has anything to draw, Quick picks
    /// mixed from the library included, so the failure only shows where there is nothing else.
    pub fn error(&self) -> Option<&str> {
        self.loads.error(
            self.mixing.is_some(),
            !self.page.is_empty() || !self.quick_picks.is_empty(),
        )
    }

    /// Asks for the feed again after a failure, with the pauses between tries started over.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.failures = 0;
        self.task = None;
        self.feed(cx);
    }

    fn client(&self, cx: &App) -> Option<Arc<dyn MusicApi>> {
        self.session.read(cx).browsing_client()
    }

    fn shelf(&self, cx: &App) -> Shelf {
        self.session.read(cx).primary_shelf()
    }

    pub fn is_local(&self, cx: &App) -> bool {
        self.shelf(cx) == Shelf::Local
    }

    fn clear(&mut self) {
        self.task = None;
        self.naming = None;
        self.mixing = None;
        self.picking = None;
        self.unpicked = false;
        self.recent = Rc::new(Vec::new());
        self.picks = Rc::new(Vec::new());
        self.quick_picks = Rc::new(Vec::new());
        self.sections = Rc::new(Vec::new());
        self.loads = ShelfLoads::default();
        self.plays_stations = false;
        self.page = Rc::new(Vec::new());
        self.editors = None;
        self.failures = 0;
        self.pending = None;
    }

    /// Drops the feed and asks the provider for it again, showing the loading shelves meanwhile.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.clear();
        self.feed(cx);
        cx.notify();
    }

    /// Fetches the feed again and refreshes the library it mixes Quick picks from. Local folders
    /// are rescanned first, so files added outside Sonora appear too.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let shelf = self.shelf(cx);
        self.library.update(cx, |library, cx| match shelf.local() {
            true => library.reload(shelf, cx),
            false => library.refresh(shelf, cx),
        });
        self.reload(cx);
    }

    pub fn feed(&mut self, cx: &mut Context<Self>) {
        if self.loads.feed_pending || !self.sections.is_empty() {
            return;
        }
        let Some(client) = self.client(cx) else {
            return;
        };

        self.loads.feed_pending = true;
        self.loads.feed_error = None;
        let features = self.session.read(cx).features_of(self.shelf(cx));
        self.plays_stations = features.has::<dyn Stations>();
        self.read_smart(cx);
        self.pick(cx);
        self.released = self.releases.update(cx, |releases, cx| {
            releases.peek(cx);
            releases.latest()
        });
        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let opened = join(io.spawn(async move { client.home_paged().await })).await;
            let mut feed = match opened {
                Ok(feed) => feed,
                Err(error) => {
                    log::warn!("home: cannot load the feed: {error:#}");
                    this.update(cx, |this, cx| {
                        this.loads.feed_error = Some(crate::blamed(&error, cx));
                        this.fed(cx);
                    })
                    .ok();
                    return;
                }
            };

            // Every lot is the whole feed so far, so each one replaces the last on the page.
            while let Some(lot) = feed.recv().await {
                let landed = this.update(cx, |this, cx| {
                    match lot {
                        Ok(feed) => this.land(feed, cx),
                        Err(error) => {
                            log::warn!("home: cannot load the feed: {error:#}");
                            this.loads.feed_error = Some(crate::blamed(&error, cx));
                        }
                    }
                    cx.notify();
                });
                if landed.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| this.fed(cx)).ok();
        }));
    }

    /// Puts a lot on the page. With the page in view only what is missing lands: a shelf
    /// already drawn keeps its rows even when the lot has other ones for it, Quick picks may
    /// only grow at their end, and the lot is kept whole to land once the page is out of
    /// sight. Out of sight, the lot lands as it is.
    fn land(&mut self, feed: HomeFeed, cx: &mut Context<Self>) {
        self.loads.feed_error = None;
        Network::reached(cx);
        if !self.visible {
            self.pending = None;
            self.take(feed, cx);
            return;
        }

        let mut held = false;
        let mut sections = pruned(&feed.sections);
        for section in &mut sections {
            let shown = self
                .sections
                .iter()
                .find(|shown| shown.title == section.title);
            if let Some(shown) = shown.filter(|shown| shown.items != section.items) {
                *section = shown.clone();
                held = true;
            }
        }
        let grown = feed.listen_again.starts_with(&self.recent);
        let listen_again = match grown {
            true => feed.listen_again.clone(),
            false => self.recent.as_ref().clone(),
        };
        let quick_picks = feed
            .quick_picks
            .clone()
            .filter(|picks| items(picks).starts_with(&self.picks));
        held |= !grown || (feed.quick_picks.is_some() && quick_picks.is_none());

        self.pending = held.then_some(feed);
        self.take(
            HomeFeed {
                listen_again,
                quick_picks,
                sections,
            },
            cx,
        );
    }

    /// Puts a lot on the page as it is.
    fn take(&mut self, feed: HomeFeed, cx: &mut Context<Self>) {
        let mut recent = feed.listen_again;
        recent.truncate(RECENT_LIMIT);
        self.recent = Rc::new(recent);
        if let Some(quick_picks) = feed.quick_picks {
            self.picks = Rc::new(items(&quick_picks));
        }
        self.merge();
        self.sections = Rc::new(pruned(&feed.sections));
        self.compose();
        self.name_playlists(feed.sections, cx);
    }

    /// Reads a snapshot of smart playlists independently of the feed. Refreshing Home takes
    /// another snapshot, since a general playlist edit need not affect Stations.
    fn read_smart(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.loads.smart, SmartRead::Unread) || Network::offline(cx) {
            return;
        }
        let Some(client) = self.client(cx) else {
            return;
        };
        let features = self.session.read(cx).features_of(self.shelf(cx));
        let Some(smart) = features.get::<dyn SmartPlaylists>() else {
            return;
        };
        let request = self.io.spawn(async move {
            Ok(smart_playlists(client.playlists().await?, smart.as_ref()).await)
        });
        let abort = request.abort_handle();
        let task = cx.spawn(async move |this, cx| {
            let listed = join(request).await;
            this.update(cx, |this, cx| {
                if Network::offline(cx) {
                    this.loads.cancel_smart();
                    cx.notify();
                    return;
                }
                match listed {
                    Ok(playlists) => {
                        this.loads.smart = SmartRead::Ready(playlists);
                        this.compose();
                    }
                    Err(error) => {
                        this.loads.smart = SmartRead::Unread;
                        crate::noted(&error, cx);
                        log::warn!("home: cannot load smart playlists: {error:#}");
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.loads.smart = SmartRead::reading(task, abort);
        cx.notify();
    }

    /// Reads the editors' picks for a shelf of them, where the provider has such a page: the
    /// ones stored by an earlier run at once, then the provider's, which take their place and
    /// are stored for the next run.
    fn pick(&mut self, cx: &mut Context<Self>) {
        if self.picking.is_some() && !self.unpicked {
            return;
        }
        let session = self.session.read(cx);
        if session.local_only() {
            return;
        }
        let picks = session
            .features_of(Shelf::Streaming)
            .get::<dyn EditorsPicks>();
        let (Some(picks), Some(slug), Some(account)) =
            (picks, session.provider_slug(), account(session))
        else {
            return;
        };
        let key = editors_key(slug, &account);
        self.unpicked = false;

        let io = self.io.clone();
        let cache = self.cache.clone();
        self.picking = Some(cx.spawn(async move |this, cx| {
            let stored = {
                let cache = cache.clone();
                let key = key.clone();
                io.spawn_blocking(move || remembered(&cache, &key)).await
            };
            if let Ok(Some(shelf)) = stored {
                let kept = this.update(cx, |this, cx| {
                    this.editors = Some(shelf);
                    this.compose();
                    cx.notify();
                });
                if kept.is_err() {
                    return;
                }
            }

            let read = join(io.spawn(async move { picks.editors_picks().await })).await;
            let shelf = match read {
                Ok(detail) => editors_shelf(detail),
                Err(error) => {
                    log::warn!("home: cannot load the editors' picks: {error:#}");
                    this.update(cx, |this, _| this.unpicked = true).ok();
                    return;
                }
            };
            if let Some(shelf) = shelf.clone() {
                io.spawn_blocking(move || remember(&cache, &key, shelf))
                    .await
                    .ok();
            }
            this.update(cx, |this, cx| {
                this.editors = shelf;
                this.compose();
                cx.notify();
            })
            .ok();
        }));
    }

    /// Rebuilds what the page draws: what was played lately, the new releases and the editors'
    /// picks, then the provider's shelves of anything else. With the page in view a shelf already
    /// drawn stays where it is with the cards it has, and one that only arrives now goes to the
    /// end, so nothing moves under the listener's eyes, and one whose cards are gone stays as it
    /// was drawn. Stations can append new cards while visible. Out of sight each shelf goes to
    /// its place at the top. While the feed is still on its way and has brought no shelf yet,
    /// the added ones wait for it rather than be pushed aside when it lands.
    fn compose(&mut self) {
        let smart = match &self.loads.smart {
            SmartRead::Ready(playlists) => playlists.as_slice(),
            _ => &[],
        };
        let drawn = (self.visible && !self.page.is_empty()).then(|| self.page.as_slice());
        let shown = drawn.and_then(|page| {
            page.iter()
                .enumerate()
                .find(|(_, section)| section.title == STATIONS_TITLE)
        });
        // The other shelves' positions are relative to each other when composed without Stations.
        let other_drawn = shown.map(|(at, _)| {
            let mut page = self.page.as_ref().clone();
            page.remove(at);
            page
        });
        let mut page =
            match self.sections.is_empty() && (self.loads.feed_pending || self.recent.is_empty()) {
                true => Vec::new(),
                false => composed(
                    &self.sections,
                    self.played.as_ref(),
                    &self.released,
                    self.editors.as_ref(),
                    other_drawn
                        .as_deref()
                        .or(drawn)
                        .filter(|page| !page.is_empty()),
                ),
            };
        // A held lot can still contribute new station cards without changing its drawn shelves.
        let (recent, sections) = match &self.pending {
            Some(feed) => (
                &feed.listen_again[..feed.listen_again.len().min(RECENT_LIMIT)],
                feed.sections.as_slice(),
            ),
            None => (self.recent.as_slice(), self.sections.as_slice()),
        };
        let stations = stations_shelf(self.plays_stations, recent, sections, smart);
        if let Some((at, shelf)) = shown {
            page.insert(at.min(page.len()), extend_drawn_stations(shelf, stations));
        } else if let Some(shelf) = stations {
            let at = match drawn {
                Some(_) => page.len(),
                None => 0,
            };
            page.insert(at, shelf);
        }
        self.page = Rc::new(page);
    }

    /// Rebuilds what the page draws as Quick picks: the recent items, then the picks that are
    /// not among them already, up to `PICKS_LIMIT`.
    fn merge(&mut self) {
        self.quick_picks = Rc::new(quick_picks(&self.recent, &self.picks));
    }

    /// Tells the feed whether the home page is on screen. Leaving it lands whatever was held
    /// back while it was, so the page comes back changed rather than changing in view.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        if visible {
            return;
        }
        match self.pending.take() {
            Some(pending) => self.take(pending, cx),
            None => self.compose(),
        }
        cx.notify();
    }

    /// The end of a fetch. One that brought nothing is tried again after a `RETRIES` pause,
    /// since a provider's home is the kind of call that fails for a moment and then works.
    fn fed(&mut self, cx: &mut Context<Self>) {
        self.loads.feed_pending = false;
        self.compose();
        self.mix(cx);
        if self.sections.is_empty() && self.recent.is_empty() {
            if let Some(&after) = RETRIES.get(self.failures) {
                self.failures += 1;
                self.task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(after).await;
                    this.update(cx, |this, cx| this.feed(cx)).ok();
                }));
            }
        } else {
            self.failures = 0;
        }
        // A feed with no shelf of new releases of its own gets one from the followed artists'
        // feed, which is then read again once it is half a day old.
        let arrived = !self.sections.is_empty() || !self.recent.is_empty();
        let lacking = arrived
            && !self
                .sections
                .iter()
                .any(|section| section.more == Some(SectionLink::Releases));
        if lacking {
            self.releases
                .update(cx, |releases, cx| releases.freshen(cx));
        }
        cx.notify();
    }

    fn name_playlists(&mut self, sections: Vec<GenreSection>, cx: &mut Context<Self>) {
        if !sections
            .iter()
            .any(|section| section.items.iter().any(blank))
        {
            return;
        }
        let Some(client) = self.client(cx) else {
            return;
        };

        let io = self.io.clone();
        self.naming = Some(cx.spawn(async move |this, cx| {
            let named = io
                .spawn(async move { client.name_home_playlists(sections).await })
                .await;
            let Ok(named) = named else {
                return;
            };

            this.update(cx, |this, cx| {
                this.sections = Rc::new(named);
                this.compose();
                cx.notify();
            })
            .ok();
        }));
    }

    /// What the page draws as Quick picks: what the provider listed as played lately, mixed,
    /// tracks beside albums, playlists and artists in the provider's own order, and after
    /// them the provider's picks, up to `PICKS_LIMIT` rows in all.
    pub fn quick_picks(&self) -> Rc<Vec<GenreItem>> {
        self.quick_picks.clone()
    }

    /// Whether Quick picks are still on their way: the account is still being restored, the
    /// feed is in flight and nothing of it has landed yet, or the library the picks would
    /// otherwise be mixed from is on its way, or the mix itself.
    pub fn is_loading(&self, cx: &App) -> bool {
        let shelf = self.shelf(cx);
        let library = self.library.read(cx);
        self.session.read(cx).is_pending()
            || (self.loads.feed_pending && self.quick_picks.is_empty())
            || library.waiting(shelf, LibraryPart::Tracks, cx)
            || (self.quick_picks.is_empty()
                && (self.mixing.is_some() || library.waiting(shelf, LibraryPart::Albums, cx)))
    }

    /// Mixes picks from the library, but only in place of a provider's that never came: not
    /// while the account is still being restored or the feed is in flight, and never over picks
    /// already there. The songs and albums of the library have to be in, since the mix is made
    /// once. A signed-out run has no feed, so it mixes as soon as the library is ready.
    fn mix(&mut self, cx: &mut Context<Self>) {
        if self.loads.feed_pending
            || self.mixing.is_some()
            || !self.picks.is_empty()
            || self.session.read(cx).is_pending()
        {
            return;
        }
        let shelf = self.shelf(cx);
        let library = self.library.read(cx);
        let LibraryState::Ready(ready) = library.state(shelf) else {
            return;
        };
        let (songs, albums) = (ready.tracks.share(), ready.albums.share());
        let waiting = [LibraryPart::Tracks, LibraryPart::Albums]
            .into_iter()
            .any(|part| library.waiting(shelf, part, cx));
        if waiting || (songs.is_empty() && albums.is_empty()) {
            return;
        }

        let features = self.session.read(cx).features_of(shelf);
        let radio = match Network::lost(cx) {
            true => None,
            false => features.get::<dyn Radio>(),
        };
        let marks = match self.settings.read(cx).skip_ai_music() {
            true => features.get::<dyn AiMarks>(),
            false => None,
        };
        let mix = async move { Ok(library_mix(&songs, &albums, radio.as_deref(), marks).await) };
        self.mixing = Some(self.io.load(
            mix,
            |this: &mut Self, mixed, cx| {
                this.mixing = None;
                match mixed {
                    Ok(mixed) if this.picks.is_empty() => {
                        this.picks = Rc::new(mixed);
                        this.merge();
                    }
                    Ok(_) => {}
                    Err(error) => log::warn!("home: cannot mix the library: {error:#}"),
                }
                cx.notify();
            },
            cx,
        ));
    }
}

fn items(tracks: &[Track]) -> Vec<GenreItem> {
    tracks.iter().cloned().map(GenreItem::Track).collect()
}

/// Updates a visible Stations shelf by appending new cards without moving or replacing any.
fn extend_drawn_stations(shown: &GenreSection, fresh: Option<GenreSection>) -> GenreSection {
    let mut shelf = shown.clone();
    if let Some(fresh) = fresh {
        for item in fresh.items {
            if shelf.items.len() >= ADDED_LIMIT {
                break;
            }
            let shown = shelf.items.iter().any(|card| match (card, &item) {
                (GenreItem::Station(card), GenreItem::Station(item)) => card.id == item.id,
                (GenreItem::Playlist(card), GenreItem::Playlist(item)) => card.id == item.id,
                _ => false,
            });
            if !shown {
                shelf.items.push(item);
            }
        }
    }
    shelf
}

/// Read-only is also used for ordinary playlists that the user cannot edit. Ask the rules API
/// before showing one, keeping the listing order and limiting the number of concurrent reads.
async fn smart_playlists(playlists: Vec<Playlist>, smart: &dyn SmartPlaylists) -> Vec<Playlist> {
    let mut seen = HashSet::new();
    let candidates = playlists
        .into_iter()
        .filter(|playlist| playlist.read_only && !playlist.name.is_empty())
        .filter(|playlist| seen.insert(playlist.id.clone()));
    stream::iter(candidates)
        .map(|playlist| async move {
            let detail = smart.smart_playlist(playlist.id.as_str()).await.ok()?;
            detail.rules.is_some().then_some(playlist)
        })
        .buffered(RULE_READS)
        .filter_map(std::future::ready)
        .take(ADDED_LIMIT)
        .collect()
        .await
}

/// Collects distinct playable stations from the feed, followed by the verified smart playlists.
/// The two keep their own card types and playback behavior.
fn stations_shelf(
    plays_stations: bool,
    recent: &[GenreItem],
    sections: &[GenreSection],
    smart: &[Playlist],
) -> Option<GenreSection> {
    let mut seen = HashSet::new();
    let stations = sections
        .iter()
        .flat_map(|section| &section.items)
        .chain(recent)
        .filter(|item| {
            plays_stations
                && matches!(item, GenreItem::Station(station) if seen.insert(station.id.clone()))
        })
        .cloned();
    let items: Vec<_> = stations
        .chain(smart.iter().cloned().map(GenreItem::Playlist))
        .take(ADDED_LIMIT)
        .collect();
    (!items.is_empty()).then(|| GenreSection {
        title: STATIONS_TITLE.to_owned(),
        items,
        more: None,
    })
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use music::smart::{SmartPlaylist, SmartPlaylistUpdate, SmartRules};
    use music::{ItemId, Station};

    use super::*;

    #[tokio::test]
    async fn a_failed_feed_waits_for_smart_playlists_before_replacing_home() {
        let request = tokio::spawn(std::future::pending::<()>());
        let mut loads = ShelfLoads {
            feed_error: Some("the feed failed".into()),
            smart: SmartRead::reading(Task::ready(()), request.abort_handle()),
            ..ShelfLoads::default()
        };

        assert!(loads.pending());
        assert_eq!(loads.error(false, false), None);

        loads.smart = SmartRead::Ready(Vec::new());
        assert!(!loads.pending());
        assert_eq!(loads.error(false, false), Some("the feed failed"));
        assert_eq!(loads.error(false, true), None);

        loads.smart = SmartRead::Unread;
        assert!(!loads.pending());
        assert_eq!(loads.error(false, false), Some("the feed failed"));
    }

    #[tokio::test]
    async fn going_offline_aborts_the_provider_read_but_keeps_completed_stations() {
        let (started, running) = tokio::sync::oneshot::channel();
        let request = tokio::spawn(async move {
            started.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        running.await.unwrap();
        let mut loads = ShelfLoads {
            smart: SmartRead::reading(Task::ready(()), request.abort_handle()),
            ..ShelfLoads::default()
        };

        loads.cancel_smart();
        assert!(request.await.unwrap_err().is_cancelled());
        assert!(matches!(loads.smart, SmartRead::Unread));

        loads.smart = SmartRead::Ready(vec![playlist("smart", true)]);
        loads.cancel_smart();
        assert!(matches!(loads.smart, SmartRead::Ready(rows) if rows.len() == 1));
    }

    fn playlist(id: &str, read_only: bool) -> Playlist {
        Playlist {
            id: ItemId::provider(id),
            name: id.to_owned(),
            read_only,
            ..Playlist::default()
        }
    }

    fn station(id: &str) -> GenreItem {
        GenreItem::Station(Station {
            id: ItemId::provider(id),
            name: id.to_owned(),
            cover: None,
        })
    }

    #[test]
    fn the_shelf_keeps_item_types_and_deduplicates_stations_from_the_feed() {
        let personal = station("personal");
        let recent = [personal.clone(), station("recent")];
        let sections = [GenreSection {
            items: vec![
                GenreItem::Playlist(playlist("ordinary", false)),
                personal.clone(),
            ],
            ..GenreSection::default()
        }];
        let smart = playlist("from rules", true);
        let shelf = stations_shelf(true, &recent, &sections, std::slice::from_ref(&smart)).unwrap();
        assert_eq!(
            shelf.items,
            [personal, station("recent"), GenreItem::Playlist(smart)]
        );
        assert!(stations_shelf(false, &recent, &sections, &[]).is_none());
        assert!(stations_shelf(true, &[], &[], &[]).is_none());
    }

    #[test]
    fn late_station_sources_only_append_new_cards_to_the_visible_shelf() {
        let native = station("shared id");
        let smart = playlist("shared id", true);
        let playlist_card = GenreItem::Playlist(smart.clone());
        let mut renamed = smart.clone();
        renamed.name = "a changed name".to_owned();
        let fresh = stations_shelf(
            true,
            std::slice::from_ref(&native),
            &[],
            std::slice::from_ref(&renamed),
        );

        let first = stations_shelf(false, &[], &[], std::slice::from_ref(&smart)).unwrap();
        assert_eq!(
            extend_drawn_stations(&first, fresh.clone()).items,
            [playlist_card, native.clone()],
        );

        let first = stations_shelf(true, std::slice::from_ref(&native), &[], &[]).unwrap();
        assert_eq!(
            extend_drawn_stations(&first, fresh).items,
            [native.clone(), GenreItem::Playlist(renamed)],
        );

        let playlists: Vec<_> = (0..ADDED_LIMIT)
            .map(|index| playlist(&format!("playlist {index}"), true))
            .collect();
        let fresh = stations_shelf(false, &[], &[], &playlists);
        let full = extend_drawn_stations(&first, fresh);
        assert_eq!(full.items.len(), ADDED_LIMIT);
        assert_eq!(full.items[0], native);
        assert_eq!(
            full.items.last(),
            Some(&GenreItem::Playlist(playlists[ADDED_LIMIT - 2].clone()))
        );
    }

    struct Rules;

    #[async_trait]
    impl SmartPlaylists for Rules {
        async fn smart_playlist(&self, id: &str) -> anyhow::Result<SmartPlaylist> {
            let rules = match id {
                "plain" => None,
                "unavailable" => anyhow::bail!("the server did not answer"),
                "smart" => Some(SmartRules::default()),
                _ => panic!("unexpected rules lookup: {id}"),
            };
            Ok(SmartPlaylist {
                rules,
                synced: id == "smart",
                ..SmartPlaylist::default()
            })
        }

        async fn create_smart_playlist(&self, _: &str, _: &SmartRules) -> anyhow::Result<String> {
            unreachable!();
        }

        async fn update_smart_playlist(
            &self,
            _: &str,
            _: SmartPlaylistUpdate,
        ) -> anyhow::Result<SmartPlaylist> {
            unreachable!();
        }
    }

    #[tokio::test]
    async fn a_read_only_playlist_needs_rules_to_appear() {
        let smart = playlist("smart", true);
        let candidates = vec![
            playlist("manual", false),
            playlist("plain", true),
            playlist("unavailable", true),
            smart.clone(),
            smart.clone(),
        ];
        assert_eq!(smart_playlists(candidates, &Rules).await, [smart]);
    }
}
