//! Every song of one artist, for the page that lists them all.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{App, Context, Entity, Task};
use logic::library::Shelf;
use music::{Artist, ItemId, Track, TrackId, editions};
use tokio::task::AbortHandle;

use crate::{Io, Library, LibraryEvent, Session, SessionEvent, mosaic};

/// How many covers the picture of the list may choose from. Some of them show the same picture.
const COVERS: usize = 12;

/// The songs of the artist whose list is open, newest release first. They come all at once when
/// every release has been read, since songs that came in one by one would push the rest around. A
/// list narrowed down to the listener's favorites has those from the start.
pub struct ArtistSongs {
    id: Option<ItemId>,
    artist: Option<Arc<Artist>>,
    /// The songs as the provider lists them, before the favorites are put among them, once they
    /// are read.
    listed: Option<Arc<Vec<Track>>>,
    /// The songs the page shows.
    songs: Vec<Track>,
    /// The favorites that are among `songs`.
    favorites: Vec<TrackId>,
    /// Whether the page shows the favorites alone.
    narrowed: bool,
    /// The picture of the list, a mosaic of the covers in it.
    cover: Option<String>,
    /// What `cover` is made of, or is being made of.
    pictured: Option<Pictured>,
    painting: Option<Task<()>>,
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

/// What the picture of a list is made of.
#[derive(PartialEq)]
struct Pictured {
    favorites: bool,
    covers: Vec<String>,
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
            listed: None,
            songs: Vec::new(),
            favorites: Vec::new(),
            narrowed: false,
            cover: None,
            pictured: None,
            painting: None,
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

    /// The songs of the list, none while they are still being read.
    pub fn songs(&self) -> &[Track] {
        &self.songs
    }

    /// The picture of the list, or `None` while its covers are not known or there are none.
    pub fn cover(&self) -> Option<&str> {
        self.cover.as_deref()
    }

    /// Whether [`Self::cover`] may still get a picture.
    pub fn is_painting(&self) -> bool {
        self.cover.is_none() && (self.painting.is_some() || self.is_loading())
    }

    /// Narrows the list down to the favorites, which it has at once, or widens it again. The page
    /// filters the rows itself and says so here.
    pub fn narrow(&mut self, favorites: bool, cx: &mut Context<Self>) {
        if self.narrowed != favorites {
            self.narrowed = favorites;
            self.mix(cx);
            cx.notify();
        }
    }

    /// Whether the listener has a favorite by the artist.
    pub fn has_favorites(&self) -> bool {
        !self.favorites.is_empty()
    }

    /// Whether the songs of the list are still on their way.
    pub fn is_loading(&self) -> bool {
        self.waiting || (self.loading && !self.is_listed())
    }

    /// Whether a read is under way, which can go on behind a list that is up.
    pub fn is_reading(&self) -> bool {
        self.loading || self.waiting
    }

    /// Whether the list can stand as it is. The favorites wait for the artist alone, whose releases
    /// date them, and stand without those once the artist cannot be read.
    fn is_listed(&self) -> bool {
        self.listed.is_some() || (self.narrowed && (self.artist.is_some() || !self.loading))
    }

    /// Why the songs could not be read.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Lists the songs of the artist `id`, or the `favorites` among them, unless they are up
    /// already. One that failed is tried again.
    pub fn open(&mut self, id: &ItemId, favorites: bool, cx: &mut Context<Self>) {
        if self.id.as_ref() == Some(id) && self.error.is_none() && !self.waiting {
            self.narrow(favorites, cx);
            return;
        }
        self.clear();
        self.narrowed = favorites;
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
            self.open(&id, self.narrowed, cx);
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
            if let Some(songs) = catalog.peek_artist_songs(id.as_str()) {
                self.listed = Some(songs);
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
                catalog.artist(id.as_str()).await
            }
        });
        self.request = Some(head.abort_handle());
        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let head = crate::join(head).await;
            let shown = this.update(cx, |this, cx| match crate::settled(head, cx) {
                Ok(artist) => {
                    this.artist = Some(artist);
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
                    this.listed = Some(songs);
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
        // the favorites no longer wait for the artist
        self.mix(cx);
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

    /// Puts the favorites among the songs the provider listed, without the files deleted here, and
    /// has a picture made of what is there.
    fn mix(&mut self, cx: &mut Context<Self>) {
        let Some(id) = &self.id else {
            return;
        };
        let library = self.library.read(cx);
        let hidden = |track: &Track| {
            let id = track.id.as_ref();
            id.is_some_and(|id| library.local_track_hidden(id))
        };
        let mut songs = Vec::new();
        if self.is_listed() {
            let favorites = library.favorites_by_artist(id);
            let listed = self
                .listed
                .as_ref()
                .map_or_else(Vec::new, |songs| songs.to_vec());
            let catalog = self.session.read(cx).catalog(Shelf::of(id));
            let releases = catalog.map_or_else(Vec::new, |catalog| {
                catalog.peek_artist_releases(id.as_str())
            });
            songs = music::with_favorites(listed, favorites, &releases);
            songs.retain(|track| !hidden(track));
        }
        self.songs = songs;
        self.favorites = self.favored(cx);
        self.paint(cx);
    }

    /// The covers the picture of the list is made of, or `None` while too few are known: those of
    /// the artist's albums and then of the songs, or of the favorites alone.
    fn covers(&self) -> Option<Vec<String>> {
        if self.narrowed && !self.is_listed() {
            return None;
        }
        if self.narrowed {
            let favorites: HashSet<_> = self.favorites.iter().collect();
            let kept = self.songs.iter().filter(|track| {
                let id = track.id.as_ref();
                id.is_some_and(|id| favorites.contains(id))
            });
            return Some(music::distinct_covers(kept, COVERS));
        }
        let albums = editions::distinct(self.artist.as_ref()?.albums.clone());
        let covers = albums.iter().filter_map(|album| album.cover.as_deref());
        let covers = music::distinct_cover_urls(covers, COVERS);
        if covers.len() > mosaic::TILES {
            return Some(covers);
        }
        let songs = self.songs.iter().filter_map(|track| track.cover.as_deref());
        let all = covers.iter().map(String::as_str).chain(songs);
        self.listed
            .is_some()
            .then(|| music::distinct_cover_urls(all, COVERS))
    }

    /// Has the picture of the list made, unless it is up or under way already. The last one stays
    /// until then.
    fn paint(&mut self, cx: &mut Context<Self>) {
        let covers = self.covers();
        let made_for = self.pictured.as_ref().map(|made| made.favorites);
        if covers.is_none() && made_for.is_some_and(|favorites| favorites != self.narrowed) {
            self.cover = None;
            self.pictured = None;
            self.painting = None;
        }
        let (Some(id), Some(covers)) = (&self.id, covers) else {
            return;
        };
        let wanted = Pictured {
            favorites: self.narrowed,
            covers,
        };
        if self.pictured.as_ref() == Some(&wanted) {
            return;
        }
        if wanted.covers.is_empty() {
            self.cover = None;
            self.painting = None;
            self.pictured = Some(wanted);
            return;
        }
        let kind = match self.narrowed {
            true => "favorites",
            false => "songs",
        };
        let key = format!("artist {kind} {}", id.text());
        let covers = wanted.covers.clone();
        self.pictured = Some(wanted);
        let http = cx.http_client();
        let made = self
            .io
            .spawn(async move { mosaic::collage(http, &key, covers).await });
        self.painting = Some(cx.spawn(async move |this, cx| {
            let made = crate::join(made).await;
            this.update(cx, |this, cx| {
                this.painting = None;
                match made {
                    Ok(cover) => this.cover = Some(cover),
                    Err(error) => {
                        log::warn!("artist songs: cannot make a picture: {error:#}");
                        this.cover = None;
                        this.pictured = None;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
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
        self.listed = None;
        self.songs.clear();
        self.favorites.clear();
        self.cover = None;
        self.pictured = None;
        self.painting = None;
        self.waiting = false;
        self.error = None;
    }
}
