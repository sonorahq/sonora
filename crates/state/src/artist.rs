use std::collections::HashSet;
use std::sync::Arc;

use archive::catalog::{CatalogSource, album_release_ended};
use gpui::{Context, Entity, EventEmitter, Task};
use logic::discography::{Advances, Reach};
use music::{
    Album, Artist, ArtistCatalogue, ItemId, MediaKind, Pages, Playlist, SavedArtist, Track,
    editions,
};
use tokio::task::AbortHandle;

use crate::{Io, Library, LibraryEvent, Session, SessionEvent, Shelf, join};

/// Signals that a local artist no longer has a page after the library changes.
pub enum ArtistDetailEvent {
    Gone(ItemId),
}

pub struct ArtistDetail {
    id: Option<ItemId>,
    artist: Option<Arc<Artist>>,
    appears_on: Vec<Album>,
    loading: bool,
    error: Option<String>,
    session: Entity<Session>,
    io: Io,
    task: Option<Task<()>>,
    request: Option<AbortHandle>,
    filling: bool,
    fill: Option<Task<()>>,
    filling_request: Option<AbortHandle>,
    /// The quiet reload of the page once the countdown of its upcoming release ends.
    release: Option<Task<()>>,
    /// The playlists the artist put together, filled in behind the overview.
    playlists: Vec<Playlist>,
    /// The artists the provider lists as similar, and the read that brings them.
    similar: Arc<Vec<SavedArtist>>,
    similar_task: Option<Task<()>>,
    /// The rest of the releases, where the provider hands them out a page at a time, while it
    /// may have more of them, and whether a page is on its way. It is taken while one is read.
    releases: Option<Pages<Album>>,
    more: bool,
    reading: bool,
    releases_task: Option<Task<()>>,
    /// How far down the releases the pages read so far have come.
    reach: Reach,
    /// The releases that are another version of one the page shows, which their pages lead to.
    repeats: HashSet<ItemId>,
    /// The releases that only gave out songs of a later one, and the read of the track list that
    /// tells more of them.
    advances: Advances,
    advances_task: Option<Task<()>>,
}

impl EventEmitter<ArtistDetailEvent> for ArtistDetail {}

impl ArtistDetail {
    pub fn new(
        session: Entity<Session>,
        library: Entity<Library>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn => {
                if let Some(id) = this.id.clone().filter(|id| !id.is_local()) {
                    this.clear();
                    this.open(&id, cx);
                }
            }
            SessionEvent::SignedOut => {
                if !this.id.as_ref().is_some_and(ItemId::is_local) {
                    this.clear();
                    cx.notify();
                }
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline => {}
            SessionEvent::LocalChanged => {
                if let Some(id) = this.id.clone().filter(ItemId::is_local) {
                    this.clear();
                    this.open(&id, cx);
                }
            }
        })
        .detach();

        cx.subscribe(&library, |this, _, event, cx| {
            let LibraryEvent::TracksHidden(ids) = event else {
                return;
            };
            let Some(artist) = this.artist.as_mut() else {
                return;
            };
            let before = artist.top_tracks.len();
            Arc::make_mut(artist)
                .top_tracks
                .retain(|track| !track.id.as_ref().is_some_and(|id| ids.contains(id)));
            if artist.top_tracks.len() != before {
                cx.notify();
            }
        })
        .detach();

        Self {
            id: None,
            artist: None,
            appears_on: Vec::new(),
            loading: false,
            error: None,
            session,
            io,
            task: None,
            request: None,
            filling: false,
            fill: None,
            filling_request: None,
            release: None,
            playlists: Vec::new(),
            similar: Arc::default(),
            similar_task: None,
            releases: None,
            more: false,
            reading: false,
            releases_task: None,
            reach: Reach::default(),
            repeats: HashSet::new(),
            advances: Advances::default(),
            advances_task: None,
        }
    }

    /// The playlists the artist put together.
    pub fn playlists(&self) -> &[Playlist] {
        &self.playlists
    }

    /// The artists the provider lists as similar, empty until they arrive.
    pub fn similar(&self) -> &[SavedArtist] {
        &self.similar
    }

    /// Whether the provider may have releases the page has not read yet.
    pub fn has_more_releases(&self) -> bool {
        self.more
    }

    /// Reads the next page of the releases, unless one is on its way or none is left.
    pub fn more_releases(&mut self, cx: &mut Context<Self>) {
        if self.reading {
            return;
        }
        let Some(mut pages) = self.releases.take() else {
            return;
        };
        self.reading = true;
        let id = self.id.clone();
        let read = self.io.spawn(async move {
            let page = pages.recv().await;
            (pages, page)
        });
        self.releases_task = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                if this.id != id {
                    return;
                }
                this.reading = false;
                match read {
                    Ok((pages, Some(Ok(page)))) => {
                        this.add_releases(page.items);
                        this.releases = Some(pages);
                        this.find_advances(cx);
                    }
                    Ok((_, Some(Err(error)))) => {
                        log::warn!("artist: cannot read more releases: {error:#}");
                        this.more = false;
                    }
                    Ok((_, None)) => this.more = false,
                    Err(error) => {
                        log::warn!("artist: the releases read stopped: {error}");
                        this.more = false;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Asks the provider for the releases it hands out a page at a time, once the catalogue is
    /// in, and reads the first of them.
    fn open_releases(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        let Some(client) = self.session.read(cx).client_of(Shelf::of(id)) else {
            return;
        };
        self.more = true;
        self.reading = true;
        let held = id.clone();
        let asked = id.as_str().to_owned();
        let read = self.io.spawn(async move {
            let Some(mut pages) = client.artist_releases(&asked).await? else {
                return Ok(None);
            };
            let first = pages.recv().await.transpose()?;
            Ok(Some((pages, first)))
        });
        self.releases_task = Some(cx.spawn(async move |this, cx| {
            let opened = join(read).await;
            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&held) {
                    return;
                }
                this.reading = false;
                match opened {
                    Ok(Some((pages, Some(first)))) => {
                        this.add_releases(first.items);
                        this.releases = Some(pages);
                    }
                    Ok(_) => this.more = false,
                    Err(error) => {
                        log::warn!("artist: cannot read the releases: {error:#}");
                        this.more = false;
                    }
                }
                this.find_advances(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Puts a page of releases among the ones the page has, newest first.
    fn add_releases(&mut self, releases: Vec<Album>) {
        let Some(artist) = self.artist.as_mut() else {
            return;
        };
        self.reach
            .admit(&mut Arc::make_mut(artist).albums, releases);
        self.repeats = editions::repeats(self.albums());
    }

    pub fn artist(&self) -> Option<&Artist> {
        self.artist.as_deref()
    }

    pub fn id(&self) -> Option<&ItemId> {
        self.id.as_ref()
    }

    pub fn tracks(&self) -> &[Track] {
        self.artist
            .as_ref()
            .map(|artist| artist.top_tracks.as_slice())
            .unwrap_or_default()
    }

    pub fn albums(&self) -> &[Album] {
        self.artist
            .as_ref()
            .map(|artist| artist.albums.as_slice())
            .unwrap_or_default()
    }

    /// The releases a list that mixes singles with the rest can show: every one of them, or while
    /// more pages of singles may come, only those no later page would push down.
    pub fn settled_albums(&self) -> &[Album] {
        let albums = self.albums();
        match self.more {
            true => &albums[..self.reach.settled(albums)],
            false => albums,
        }
    }

    /// Whether the release `id` is another version of one the page shows, such as a deluxe edition.
    pub fn is_repeat(&self, id: &ItemId) -> bool {
        self.repeats.contains(id)
    }

    /// Whether the release `id` only gave out songs of a later one ahead of it, as far as the
    /// track lists read so far tell.
    pub fn is_advance(&self, id: &ItemId) -> bool {
        self.advances.holds(id)
    }

    /// Reads the track lists that tell which releases are advance singles, one at a time and
    /// newest first, unless one is on its way already. The page stays as it is where a list
    /// cannot be read. Local music has no separate listing of singles they could be found in.
    fn find_advances(&mut self, cx: &mut Context<Self>) {
        if self.advances_task.is_some() {
            return;
        }
        let Some(held) = self.id.clone().filter(|id| !id.is_local()) else {
            return;
        };
        let Some(catalog) = self
            .session
            .read(cx)
            .catalog(Shelf::of(&held))
            .filter(|catalog| catalog.reads_ahead(MediaKind::Album))
        else {
            return;
        };
        let Some(id) = self.advances.next(self.albums()) else {
            return;
        };
        let read = self.io.spawn({
            let id = id.clone();
            async move { catalog.album(id.as_str()).await }
        });
        self.advances_task = Some(cx.spawn(async move |this, cx| {
            let read = join(read).await;
            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&held) {
                    return;
                }
                this.advances_task = None;
                let Some(artist) = this.artist.clone() else {
                    return;
                };
                let tracks = match &read {
                    Ok(detail) => detail.tracks.as_slice(),
                    Err(error) => {
                        log::warn!("artist: cannot read the songs of a release: {error:#}");
                        &[]
                    }
                };
                this.advances.read(&artist.albums, &id, tracks);
                this.find_advances(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// What the artist guests on, filled in behind the overview.
    pub fn appears_on(&self) -> &[Album] {
        &self.appears_on
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// Whether the discography and the deeper popular tracks are still on their way, after
    /// the overview has already put the page up.
    pub fn is_filling(&self) -> bool {
        self.filling
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn open(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        if self.id.as_ref() == Some(id) && (self.loading || self.artist.is_some()) {
            return;
        }

        self.clear();
        self.id = Some(id.clone());

        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(id)) else {
            if id.is_local() {
                // No local library exists at all, so the page can never come.
                self.clear();
                cx.emit(ArtistDetailEvent::Gone(id.to_owned()));
            }
            cx.notify();
            return;
        };
        if let Some(artist) = catalog.peek_artist(id.as_str()) {
            self.repeats = editions::repeats(&artist.albums);
            self.artist = Some(artist);
            let id = id.to_owned();
            self.fill(&id, cx);
            cx.notify();
            return;
        }
        self.load(id.to_owned(), false, cx);
    }

    /// Drops the page and fetches it again from the provider, past the catalog cache, so it
    /// shows its loading state until the new overview lands.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else {
            return;
        };
        self.clear();
        self.id = Some(id.clone());
        self.load(id, true, cx);
    }

    /// Fetches the artist again once the countdown of their upcoming release has ended, so the
    /// release joins the discography. The page keeps what it shows until the new overview and
    /// discography have both landed, and never goes back to its loading state.
    pub fn reload_released(&mut self, cx: &mut Context<Self>) {
        let Some(artist) = self.artist.as_mut().filter(|artist| {
            artist
                .upcoming_release
                .as_ref()
                .is_some_and(|release| album_release_ended(Some(release.release_at)))
        }) else {
            return;
        };
        Arc::make_mut(artist).upcoming_release = None;
        cx.notify();
        let Some(id) = self.id.clone() else {
            return;
        };
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
            return;
        };
        let request = self.io.spawn({
            let id = id.clone();
            async move {
                catalog.invalidate_artist(id.as_str()).await;
                let artist = catalog.artist(id.as_str()).await?;
                // Nobody reads the batches, since the page swaps in only the finished discography.
                let (preview, _) = tokio::sync::mpsc::channel(1);
                let catalogue = catalog
                    .artist_catalogue(id.as_str(), &artist.top_tracks, preview)
                    .await;
                anyhow::Ok((artist, catalogue))
            }
        });
        self.release = Some(cx.spawn(async move |this, cx| {
            let loaded = join(request).await;

            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }
                match loaded {
                    Ok((artist, catalogue)) => {
                        this.repeats = editions::repeats(&artist.albums);
                        this.artist = Some(artist);
                        match catalogue {
                            Ok(catalogue) => this.absorb(&catalogue),
                            Err(error) => log::warn!("artist: cannot fill the page: {error:#}"),
                        }
                    }
                    Err(error) => log::warn!("artist: cannot reload a release: {error:#}"),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Fetches the artist's overview and fills the rest of the page once it lands. A `fresh`
    /// load drops the cached artist first, so the provider is asked again.
    fn load(&mut self, id: ItemId, fresh: bool, cx: &mut Context<Self>) {
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
            cx.notify();
            return;
        };

        self.loading = true;
        cx.notify();

        let local = id
            .is_local()
            .then(|| self.session.read(cx).local_client())
            .flatten();
        let request = self.io.spawn({
            let id = id.clone();
            async move {
                if let Some(client) = local
                    && !client
                        .all_artists()
                        .await?
                        .iter()
                        .any(|artist| artist.id == id)
                {
                    return Ok(None);
                }
                if fresh {
                    catalog.invalidate_artist(id.as_str()).await;
                }
                catalog.artist(id.as_str()).await.map(Some)
            }
        });
        self.request = Some(request.abort_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let loaded = join(request).await;

            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }

                this.loading = false;
                this.request = None;
                match crate::settled(loaded, cx) {
                    Ok(Some(artist)) => {
                        this.repeats = editions::repeats(&artist.albums);
                        this.artist = Some(artist);
                        this.fill(&id, cx);
                    }
                    Ok(None) => {
                        this.clear();
                        cx.emit(ArtistDetailEvent::Gone(id));
                    }
                    Err(reason) => this.error = Some(reason),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Asks the provider for the rest of the page once its overview is up: the whole
    /// discography and the popular tracks only the discography can rank. A provider that
    /// answers everything in `artist` has nothing to add here and the page stays as it is.
    fn fill(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        let Some(artist) = self.artist.clone() else {
            return;
        };
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(id)) else {
            return;
        };
        self.find_similar(id, &catalog, cx);
        if let Some(catalogue) = catalog.peek_artist_catalogue(id.as_str()) {
            self.absorb(&catalogue);
            self.open_releases(id, cx);
            return;
        }

        self.filling = true;
        let id = id.to_owned();
        let (preview, mut batches) = tokio::sync::mpsc::channel(1);
        let request = self.io.spawn({
            let id = id.clone();
            let known = artist.top_tracks.clone();
            async move { catalog.artist_catalogue(id.as_str(), &known, preview).await }
        });
        self.filling_request = Some(request.abort_handle());
        self.fill = Some(cx.spawn(async move |this, cx| {
            while let Some(batch) = batches.recv().await {
                if this
                    .update(cx, |this, cx| {
                        if this.id.as_ref() == Some(&id) {
                            this.absorb(&batch);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let filled = join(request).await;

            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }

                this.filling = false;
                this.filling_request = None;
                match filled {
                    Ok(catalogue) => this.absorb(&catalogue),
                    Err(error) => log::warn!("artist: cannot fill the page: {error:#}"),
                }
                // the releases read a page at a time follow the catalogue, which would
                // otherwise put its own list over them
                this.open_releases(&id, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Asks for the similar artists beside the catalogue, so neither waits for the other. The page
    /// goes without them where they cannot be read.
    fn find_similar(&mut self, id: &ItemId, catalog: &Arc<CatalogSource>, cx: &mut Context<Self>) {
        if let Some(similar) = catalog.peek_similar_artists(id.as_str()) {
            self.similar = similar;
            return;
        }
        let id = id.to_owned();
        let read = self.io.spawn({
            let (id, catalog) = (id.clone(), catalog.clone());
            async move { catalog.similar_artists(id.as_str()).await }
        });
        self.similar_task = Some(cx.spawn(async move |this, cx| {
            let read = join(read).await;
            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }
                match read {
                    Ok(similar) => this.similar = similar,
                    Err(error) => log::warn!("artist: cannot read similar artists: {error:#}"),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Puts the catalogue over the overview. Every list replaces what the overview carried,
    /// and an empty one leaves that part of the page alone.
    fn absorb(&mut self, catalogue: &ArtistCatalogue) {
        let Some(artist) = self.artist.as_mut() else {
            return;
        };
        if catalogue.is_empty() {
            return;
        }
        let artist = Arc::make_mut(artist);
        if !catalogue.albums.is_empty() {
            artist.albums = catalogue.albums.clone();
        }
        if !catalogue.top_tracks.is_empty() {
            artist.top_tracks = catalogue.top_tracks.clone();
        }
        if !catalogue.appears_on.is_empty() {
            self.appears_on = editions::distinct(catalogue.appears_on.clone());
        }
        if !catalogue.playlists.is_empty() {
            self.playlists = catalogue.playlists.clone();
        }
        self.repeats = editions::repeats(self.albums());
    }

    fn clear(&mut self) {
        self.task = None;
        self.fill = None;
        self.release = None;
        for request in [self.request.take(), self.filling_request.take()]
            .into_iter()
            .flatten()
        {
            request.abort();
        }
        self.id = None;
        self.artist = None;
        self.appears_on.clear();
        self.playlists.clear();
        self.similar = Arc::default();
        self.similar_task = None;
        self.releases = None;
        self.more = false;
        self.reading = false;
        self.releases_task = None;
        self.reach = Reach::default();
        self.repeats.clear();
        self.advances = Advances::default();
        self.advances_task = None;
        self.loading = false;
        self.filling = false;
        self.error = None;
    }
}
