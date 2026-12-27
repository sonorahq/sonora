//! Every song of one artist, for the page that lists them all.

use std::sync::Arc;

use gpui::{App, Context, Entity, Task};
use logic::library::Shelf;
use music::{Artist, ItemId, Track, TrackId};
use tokio::task::AbortHandle;

use crate::{Io, Library, LibraryEvent, Session, SessionEvent};

/// The songs of the artist whose list is open. The popular ones stand there as soon as the
/// artist is known, and the rest join them once every release has been read. The listener's
/// favorites by the artist are always among them.
pub struct ArtistSongs {
    id: Option<ItemId>,
    artist: Option<Arc<Artist>>,
    /// The songs as the provider lists them, before the favorites are put among them.
    listed: Arc<Vec<Track>>,
    /// The songs the page shows.
    songs: Vec<Track>,
    /// The favorites that are among `songs`.
    favorites: Vec<TrackId>,
    loading: bool,
    /// Whether the songs are asked for while the account they come from is not back yet.
    waiting: bool,
    error: Option<String>,
    session: Entity<Session>,
    library: Entity<Library>,
    io: Io,
    task: Option<Task<()>>,
    /// The read under way. The one of all the songs can take a request for each album, so it stops
    /// when another artist is opened.
    request: Option<AbortHandle>,
}

impl ArtistSongs {
    pub fn new(
        session: Entity<Session>,
        library: Entity<Library>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| {
            let local = this.id.as_ref().is_some_and(ItemId::is_local);
            match event {
                SessionEvent::SignedIn if !local => this.reopen(cx),
                SessionEvent::LocalChanged if local => this.reopen(cx),
                SessionEvent::SignedOut if !local => {
                    // the page may still be open, so the next sign-in reads it again
                    let id = this.id.take();
                    this.clear();
                    this.waiting = id.is_some();
                    this.id = id;
                    cx.notify();
                }
                // the songs up stay, and the page reads the rest once it opens online again
                SessionEvent::WentOffline if !local && this.loading => {
                    this.stop();
                    this.waiting = true;
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();
        cx.observe(&library, |this, _, cx| {
            if this.favored(cx) != this.favorites {
                this.mix(cx);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&library, |this, _, event, cx| {
            if matches!(event, LibraryEvent::TracksHidden(_)) {
                this.mix(cx);
                cx.notify();
            }
        })
        .detach();

        Self {
            id: None,
            artist: None,
            listed: Arc::default(),
            songs: Vec::new(),
            favorites: Vec::new(),
            loading: false,
            waiting: false,
            error: None,
            session,
            library,
            io,
            task: None,
            request: None,
        }
    }

    pub fn id(&self) -> Option<&ItemId> {
        self.id.as_ref()
    }

    /// The artist, or `None` until their page has been read.
    pub fn artist(&self) -> Option<&Artist> {
        self.artist.as_deref()
    }

    /// The songs known so far, popular ones first.
    pub fn songs(&self) -> &[Track] {
        &self.songs
    }

    /// Whether the listener has a favorite by the artist.
    pub fn has_favorites(&self) -> bool {
        !self.favorites.is_empty()
    }

    /// Whether more songs may be on their way.
    pub fn is_loading(&self) -> bool {
        self.loading || self.waiting
    }

    /// Why the songs could not all be read. The ones known before that stay.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Lists the songs of the artist `id`, unless they are up already. One that failed is tried
    /// again.
    pub fn open(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        if self.id.as_ref() == Some(id) && self.error.is_none() && !self.waiting {
            return;
        }
        self.clear();
        self.id = Some(id.clone());
        self.load(false, cx);
    }

    /// Drops the songs and reads them again from the provider, past the catalog cache.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.take() else {
            return;
        };
        self.clear();
        self.id = Some(id);
        self.load(true, cx);
    }

    fn reopen(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.id.take() {
            self.open(&id, cx);
        }
    }

    /// Reads the artist and then every song of theirs. A `fresh` load drops what the catalog holds
    /// of the artist first.
    fn load(&mut self, fresh: bool, cx: &mut Context<Self>) {
        cx.notify();
        let Some(id) = self.id.clone() else {
            return;
        };
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
            // the sign-in or the scan that brings the catalog opens the page again
            self.waiting = true;
            self.mix(cx);
            return;
        };
        self.loading = true;
        if !fresh {
            self.artist = catalog.peek_artist(id.as_str());
            if let Some((songs, _)) = catalog.peek_artist_songs(id.as_str()) {
                self.listed = Arc::new(songs);
            }
        }
        // the favorites come from the library, whatever becomes of the read
        self.mix(cx);
        let head = self.io.spawn({
            let (catalog, id) = (catalog.clone(), id.clone());
            async move {
                if fresh {
                    catalog.invalidate_artist(id.as_str()).await;
                }
                let artist = catalog.artist(id.as_str()).await?;
                anyhow::Ok((artist, catalog.peek_artist_songs(id.as_str())))
            }
        });
        self.request = Some(head.abort_handle());
        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let head = crate::join(head).await;
            let shown = this.update(cx, |this, cx| match crate::settled(head, cx) {
                Ok((artist, known)) => {
                    this.artist = Some(artist);
                    if let Some((songs, _)) = known {
                        this.listed = Arc::new(songs);
                    }
                    this.mix(cx);
                    cx.notify();
                    true
                }
                Err(reason) => {
                    this.fail(reason, cx);
                    false
                }
            });
            if !matches!(shown, Ok(true)) {
                return;
            }
            let whole = io.spawn(async move { catalog.artist_songs(id.as_str()).await });
            let request = whole.abort_handle();
            this.update(cx, |this, _| this.request = Some(request)).ok();
            let whole = crate::join(whole).await;
            this.update(cx, |this, cx| match crate::settled(whole, cx) {
                Ok(songs) => {
                    this.loading = false;
                    this.listed = songs;
                    this.mix(cx);
                    cx.notify();
                }
                Err(reason) => this.fail(reason, cx),
            })
            .ok();
        }));
    }

    fn fail(&mut self, reason: String, cx: &mut Context<Self>) {
        self.loading = false;
        self.error = Some(reason);
        cx.notify();
    }

    /// The listener's favorites by the artist, by id.
    fn favored(&self, cx: &App) -> Vec<TrackId> {
        let Some(id) = &self.id else {
            return Vec::new();
        };
        let favorites = self.library.read(cx).favorites_by_artist(id);
        favorites.filter_map(|track| track.id.clone()).collect()
    }

    /// Puts the favorites among the songs the provider listed, without the files deleted here.
    fn mix(&mut self, cx: &App) {
        let Some(id) = &self.id else {
            return;
        };
        let library = self.library.read(cx);
        let hidden = |track: &Track| {
            let id = track.id.as_ref();
            id.is_some_and(|id| library.local_track_hidden(id))
        };
        let favorites = library.favorites_by_artist(id);
        self.songs = music::with_favorites(self.listed.to_vec(), favorites);
        self.songs.retain(|track| !hidden(track));
        self.favorites = self.favored(cx);
    }

    fn stop(&mut self) {
        self.task = None;
        if let Some(request) = self.request.take() {
            request.abort();
        }
        self.loading = false;
    }

    fn clear(&mut self) {
        self.stop();
        self.id = None;
        self.artist = None;
        self.listed = Arc::default();
        self.songs.clear();
        self.favorites.clear();
        self.waiting = false;
        self.error = None;
    }
}
