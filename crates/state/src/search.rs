use std::collections::{HashMap, VecDeque, hash_map::Entry};
use std::mem::DropGuard;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, Entity, Task};
use logic::search::{
    Catalog, Hit, Kind, SearchRows, hit_name, linked_hit, rank_kept, salvaged, same_hit,
};
use music::link::{self, Linked};
use music::{Album, Found, ItemId, MusicApi, Playlist, RadioStation, Track, TrackId};
use tokio::task::AbortHandle;

use crate::{Io, Library, Network, RadioStations, Session, SessionEvent, Shelf, Sonora, join};

const DEBOUNCE: Duration = Duration::from_millis(250);
/// How many artists' portraits are remembered between searches.
const KEPT_PORTRAITS: usize = 512;

/// The search history, which keeps what the listener chose out of a search.
pub trait Picked: Sized {
    /// Files the hit at the top of the search history of the provider it belongs to. A hit
    /// without an id is not kept.
    fn remember(&self, cx: &mut App);
    /// Drops the hit from the search history.
    fn forget(&self, cx: &mut App);
    /// What the listener chose out of searches on the providers signed in now, newest first.
    fn recent(cx: &App) -> Vec<Self>;
}

impl Picked for Hit {
    fn remember(&self, cx: &mut App) {
        let sonora = Sonora::global(cx);
        let session = sonora.session.read(cx);
        let slug = match self {
            Hit::Song(track) => track.id.as_ref().and_then(|id| session.track_slug(id)),
            Hit::Artist(artist) => artist.id.as_ref().and_then(|id| session.slug_for(id)),
            Hit::Album(album) => session.slug_for(&album.id),
            Hit::Playlist(list) => session.slug_for(&list.id),
            Hit::Station(station) => session.slug_for(&station.id),
            Hit::Radio(_) | Hit::Account(_) => None,
        };
        let Some(slug) = slug else {
            return;
        };
        let hit = self.clone();
        sonora
            .settings
            .clone()
            .update(cx, |settings, cx| settings.remember_pick(slug, hit, cx));
    }

    fn forget(&self, cx: &mut App) {
        let key = self.key();
        Sonora::global(cx)
            .settings
            .clone()
            .update(cx, |settings, cx| settings.forget_pick(&key, cx));
    }

    fn recent(cx: &App) -> Vec<Hit> {
        let sonora = Sonora::global(cx);
        let slugs = sonora.session.read(cx).active_slugs();
        sonora.settings.read(cx).picks(&slugs)
    }
}

/// The portrait URLs and known misses for recent searches, in insertion order.
#[derive(Default)]
struct Portraits {
    urls: HashMap<String, String>,
    oldest_first: VecDeque<String>,
}

impl Portraits {
    /// Updates a portrait in place or evicts the oldest entry to make room for a new one.
    fn remember(&mut self, id: String, url: String) {
        match self.urls.entry(id) {
            Entry::Occupied(mut entry) => {
                entry.insert(url);
            }
            Entry::Vacant(entry) => {
                self.oldest_first.push_back(entry.key().clone());
                entry.insert(url);
                if self.oldest_first.len() > KEPT_PORTRAITS
                    && let Some(oldest) = self.oldest_first.pop_front()
                {
                    self.urls.remove(&oldest);
                }
            }
        }
    }

    fn clear(&mut self) {
        self.urls.clear();
        self.oldest_first.clear();
    }
}

/// A search against the provider and the library, ranked into hits as the answers land. The
/// search page holds two: one for the results of a submitted query and one that suggests hits
/// while the query is typed.
pub struct Search {
    query: String,
    served: Option<String>,
    /// The typed query or the linked item's name used to rank matching results.
    matching: String,
    /// The resolved item kept ahead of ordinary matches for the same name.
    linked: Option<Hit>,
    catalog: Catalog,
    portraits: Portraits,
    hits: Vec<Hit>,
    preview_hits: Option<Vec<Hit>>,
    /// Whether this search suggests hits while a query is typed: it asks the provider's quick
    /// search and ranks each kind in as it lands. The search page's own search asks for the whole
    /// answer, keeps its best match until all of it is in and shows the early kinds under it.
    suggesting: bool,
    loading: bool,
    error: Option<String>,
    session: Entity<Session>,
    library: Entity<Library>,
    stations: Entity<RadioStations>,
    io: Io,
    task: Option<Task<()>>,
    faces: Option<Task<()>>,
}

impl Search {
    pub fn new(
        session: Entity<Session>,
        library: Entity<Library>,
        stations: Entity<RadioStations>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedOut => {
                this.forget_results();
                cx.notify();
            }
            SessionEvent::SignedIn => {
                let pending = this.query.clone();
                this.query.clear();
                this.ask(&pending, cx);
            }
            SessionEvent::LocalChanged if this.session.read(cx).local_only() => {
                let pending = this.query.clone();
                this.forget_results();
                this.ask(&pending, cx);
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();

        cx.observe(&library, |this, _, cx| this.rank(cx)).detach();
        cx.observe(&stations, |this, _, cx| this.rank(cx)).detach();

        Self {
            query: String::new(),
            served: None,
            matching: String::new(),
            linked: None,
            catalog: Catalog::default(),
            portraits: Portraits::default(),
            hits: Vec::new(),
            preview_hits: None,
            suggesting: true,
            loading: false,
            error: None,
            session,
            library,
            stations,
            io,
            task: None,
            faces: None,
        }
    }

    /// Makes this the search page's own search, which asks for the whole answer and holds its best
    /// match until that is in, while [`shown`](Self::shown) gives the kinds as they land.
    pub fn whole(mut self) -> Self {
        self.suggesting = false;
        self
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// The resolved item name used to search for matches to a pasted link.
    pub fn linked_query(&self) -> Option<&str> {
        self.linked.as_ref().map(|_| self.matching.as_str())
    }

    /// The name to search by in place of the link, or `None` when only the link finds what it
    /// points at.
    pub fn linked_name(&self) -> Option<&str> {
        self.linked_query()
            .filter(|_| !matches!(self.linked, Some(Hit::Account(_))))
    }

    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    /// The hits the search page shows, with the kinds that landed early while the rest of the
    /// answer is on its way. The best match is among them.
    pub fn shown(&self) -> &[Hit] {
        self.preview_hits.as_deref().unwrap_or(&self.hits)
    }

    /// Whether `hit` is the best match, which stands apart from the others.
    pub fn is_best(&self, hit: &Hit) -> bool {
        self.best().is_some_and(|best| same_hit(hit, best))
    }

    pub fn of(&self, kind: Kind) -> impl Iterator<Item = &Hit> {
        self.hits.iter().filter(move |hit| hit.kind() == kind)
    }

    pub fn best(&self) -> Option<&Hit> {
        self.hits.first()
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn forget_results(&mut self) {
        self.task = None;
        self.faces = None;
        self.query.clear();
        self.served = None;
        self.matching.clear();
        self.linked = None;
        self.catalog.clear();
        self.portraits.clear();
        self.hits.clear();
        self.preview_hits = None;
        self.loading = false;
        self.error = None;
    }

    /// Asks `query` like [`ask`](Self::ask), starting from what `suggested` already found for it
    /// in full, so a submitted query shows the suggested hits at once while the whole answer
    /// loads.
    pub fn ask_after(&mut self, query: &str, suggested: &Entity<Search>, cx: &mut Context<Self>) {
        let query = query.trim();
        let them = suggested.read(cx);
        if self.query != query && them.served.as_deref() == Some(query) && them.linked.is_none() {
            self.catalog = them.catalog.clone();
        }
        self.ask(query, cx);
    }

    /// Debounces text searches and resolves active-provider links into metadata and name searches.
    /// Changing the query cancels pending work and signing out clears the results.
    pub fn ask(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim().to_owned();
        let answered = self.loading || self.served.as_deref() == Some(query.as_str());
        if query == self.query && answered {
            return;
        }
        self.query = query.clone();
        self.preview_hits = None;
        self.matching = query.clone();
        self.linked = None;
        self.error = None;
        self.task = None;
        let linked = self.session.read(cx).read_link(&query);
        if linked.is_some() {
            self.matching.clear();
            self.catalog.clear();
            self.faces = None;
            self.portraits.clear();
        }

        if query.is_empty() {
            self.task = None;
            self.catalog.clear();
            self.served = Some(String::new());
            self.loading = false;
            self.rank(cx);
            return;
        }

        self.rank(cx);

        let Some(client) = self.session.read(cx).browsing_client() else {
            self.loading = false;
            cx.notify();
            return;
        };
        // an offline run searches the local files, which say nothing about the network
        let local = self.session.read(cx).local_only();
        let features = self.session.read(cx).features_of(Shelf::Streaming).clone();

        if let Some((slug, _)) = &linked
            && self.session.read(cx).provider_slug() != Some(*slug)
        {
            self.loading = false;
            cx.notify();
            return;
        }
        self.loading = true;
        cx.notify();

        let io = self.io.clone();
        let suggesting = self.suggesting;
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;

            let mut asked = query.clone();
            if let Some((slug, mut linked)) = linked {
                if linked == Linked::Short {
                    let address = query.clone();
                    let followed =
                        join(io.spawn(async move { Ok(link::follow(&address).await) })).await;
                    let resolved = this
                        .update(cx, |this, cx| {
                            let followed = followed.ok().flatten()?;
                            let session = this.session.read(cx);
                            std::iter::once(followed.address.as_str())
                                .chain(link::addresses(&followed.page))
                                .find_map(|address| {
                                    let (owner, linked) = session.read_link(address)?;
                                    (owner == slug && linked != Linked::Short).then_some(linked)
                                })
                        })
                        .ok()
                        .flatten();
                    linked = resolved.unwrap_or(Linked::Short);
                }
                let api = client.clone();
                let found = join(
                    io.spawn(async move { linked_hit(api.as_ref(), &features, linked).await }),
                )
                .await;
                let Ok(hit) = found else {
                    this.update(cx, |this, cx| {
                        if this.query == query {
                            this.loading = false;
                            cx.notify();
                        }
                    })
                    .ok();
                    return;
                };
                asked = hit_name(&hit).to_owned();
                this.update(cx, |this, cx| {
                    if this.query == query {
                        this.matching = asked.clone();
                        this.linked = Some(hit);
                        this.rank(cx);
                    }
                })
                .ok();
            }

            let (preview, mut updates) = tokio::sync::mpsc::channel(4);
            let request = io.spawn(async move {
                match suggesting {
                    true => client.suggest(&asked, preview).await,
                    false => client.search_with_preview(&asked, preview).await,
                }
            });
            let _abort =
                DropGuard::new(request.abort_handle(), |handle: AbortHandle| handle.abort());
            let mut pending = None;
            while let Some(part) = updates.recv().await {
                let current = this.update(cx, |this, cx| {
                    if this.query != query {
                        return false;
                    }
                    // suggestions show a quick kind at once rather than wait on the slowest
                    if this.suggesting {
                        this.catalog.put(part);
                        this.rank(cx);
                        return true;
                    }
                    let pending = pending.get_or_insert_with(|| this.catalog.clone());
                    pending.put(part);
                    let mut hits = this.ranked(pending, cx);
                    if let Some(linked) = &this.linked {
                        hits.retain(|hit| !same_hit(hit, linked));
                        hits.insert(0, linked.clone());
                    }
                    this.preview_hits = Some(hits);
                    cx.notify();
                    true
                });
                if !current.unwrap_or(false) {
                    return;
                }
            }
            let found = request
                .await
                .unwrap_or_else(|error| Found::failed(error.into()));

            this.update(cx, |this, cx| {
                if this.query != query {
                    return;
                }
                this.loading = false;
                this.preview_hits = None;

                // a part that failed keeps what it showed before, so a refused request
                // never blanks the page; the query counts as served only once every part
                // answered, so asking it again fetches the rest
                let mut trouble = Vec::new();
                let Catalog {
                    tracks,
                    albums: kept_albums,
                    playlists: kept_playlists,
                    artists: kept_artists,
                    ..
                } = std::mem::take(&mut this.catalog);
                this.catalog = Catalog {
                    tracks: salvaged(found.tracks, tracks, &mut trouble),
                    albums: salvaged(found.albums, kept_albums, &mut trouble),
                    playlists: salvaged(found.playlists, kept_playlists, &mut trouble),
                    artists: salvaged(found.artists, kept_artists, &mut trouble),
                    // a kind kept from before has no place in the new ranking
                    mixed: found.mixed.filter(|_| trouble.is_empty()),
                };
                match trouble.first() {
                    Some(reason) if !local => Network::failed(reason, cx),
                    Some(_) => {}
                    None => {
                        if !local {
                            Network::reached(cx);
                        }
                        this.served = Some(query);
                    }
                }
                trouble.dedup();
                // what a link points at stands even when nothing else could be found
                let bare = this.catalog.is_empty() && this.linked.is_none();
                this.error = (!trouble.is_empty() && bare).then(|| trouble.join(" · "));
                this.rank(cx);
            })
            .ok();
        }));
    }

    /// Fetches the portraits of the artist hits that have none, each from the client of the
    /// shelf its id belongs to, since a provider refuses a batch holding another's ids.
    fn fetch_portraits(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<ItemId> = self
            .hits
            .iter()
            .filter_map(|hit| match hit {
                Hit::Artist(artist) if artist.cover.is_none() => artist.id.clone(),
                Hit::Artist(_) => None,
                Hit::Song(_)
                | Hit::Album(_)
                | Hit::Playlist(_)
                | Hit::Radio(_)
                | Hit::Station(_)
                | Hit::Account(_) => None,
            })
            .filter(|id| !self.portraits.urls.contains_key(id.as_str()))
            .collect();

        if wanted.is_empty() {
            return;
        }

        let session = self.session.read(cx);
        let batches: Vec<(Arc<dyn MusicApi>, Vec<String>)> = [Shelf::Streaming, Shelf::Local]
            .into_iter()
            .filter_map(|shelf| {
                let ids: Vec<String> = wanted
                    .iter()
                    .filter(|id| Shelf::of(id) == shelf)
                    .map(ItemId::to_string)
                    .collect();
                let client = session.client_of(shelf).filter(|_| !ids.is_empty())?;
                Some((client, ids))
            })
            .collect();

        let io = self.io.clone();
        self.faces = Some(cx.spawn(async move |this, cx| {
            let mut answered = Vec::new();
            for (client, wanted) in batches {
                let asked = wanted.clone();
                let found = join(io.spawn(async move { client.artist_images(wanted).await })).await;
                if let Ok(found) = found {
                    answered.push((asked, found));
                }
            }
            if answered.is_empty() {
                return;
            }

            this.update(cx, |this, cx| {
                for (asked, found) in answered {
                    for id in asked {
                        if !found.contains_key(&id) && !this.portraits.urls.contains_key(&id) {
                            this.portraits.remember(id, String::new());
                        }
                    }
                    for (id, url) in found {
                        this.portraits.remember(id, url);
                    }
                }
                this.rank(cx);
            })
            .ok();
        }));
    }

    fn rank(&mut self, cx: &mut Context<Self>) {
        let query = self.matching.trim();
        if query.is_empty() {
            self.hits.clear();
            cx.notify();
            return;
        }

        self.hits = self.ranked(&self.catalog, cx);
        if let Some(linked) = &self.linked {
            self.hits.retain(|hit| !same_hit(hit, linked));
            self.hits.insert(0, linked.clone());
        }
        self.fetch_portraits(cx);
        cx.notify();
    }

    /// Ranks `catalog` against the library and the radio stations. A streaming run reaches the
    /// local files too, so a local song turns up beside the provider's.
    fn ranked(&self, catalog: &Catalog, cx: &Context<Self>) -> Vec<Hit> {
        let held = self.library.read(cx);
        let local_only = self.session.read(cx).local_only();
        let shelves = match local_only {
            true => vec![held.state(Shelf::Local)],
            false => vec![held.state(Shelf::Streaming), held.state(Shelf::Local)],
        };
        let tracks: Vec<&[Track]> = shelves.iter().map(|state| state.tracks()).collect();
        let albums: Vec<&[Album]> = shelves.iter().map(|state| state.albums()).collect();
        let playlists: Vec<&[Playlist]> = shelves.iter().map(|state| state.playlists()).collect();
        let stations = self.stations.read(cx).stations();
        let stations: Vec<&RadioStation> = stations.iter().map(|listed| &listed.station).collect();
        let kept = |id: &TrackId| {
            (!local_only || Shelf::of_track(id) == Shelf::Local) && held.track_in_library(id)
        };
        rank_kept(
            SearchRows {
                tracks: &tracks,
                albums: &albums,
                playlists: &playlists,
            },
            &kept,
            &stations,
            catalog,
            &self.portraits.urls,
            self.matching.trim(),
        )
    }
}
