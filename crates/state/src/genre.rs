use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{Context, Entity, Task};
use music::features::{EditorsPicks, ShelfPages};
use music::{Featured, Genre, GenreDetail, GenreSection, ItemId, MusicApi};
use serde::Deserialize;
use tokio::task::AbortHandle;

use crate::{Io, Session, SessionEvent, Shelf, join, trim_heap};

/// How many bare genres get a picture fetched for them, which covers the first screens of tiles.
const DRESSED: usize = 48;
/// How many of those pictures are asked for at once.
const AT_ONCE: usize = 4;
/// How long the pictures found for a provider's genres are reused before they are looked up again.
const KEEP_COVERS: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The pictures found for a provider's genres by genre id, with `None` for a genre known to have
/// none.
type Covers = HashMap<ItemId, Option<String>>;

/// The genres the search page browses. Nothing is fetched until a screen calls `load`, and a
/// sign-in fetches them again only after that.
pub struct Genres {
    genres: Rc<Vec<Genre>>,
    /// Whether a screen has asked for the genres, so a sign-in knows to fetch them.
    wanted: bool,
    loading: bool,
    error: Option<String>,
    session: Entity<Session>,
    io: Io,
    cache: storage::Cache,
    task: Option<Task<()>>,
    /// Fetches the pictures of genres the provider listed without one.
    dressing: Option<Task<()>>,
}

/// The pictures a provider's genres were last dressed with, as `cache.sqlite` keeps them.
#[derive(Deserialize)]
struct Stored {
    saved: u64,
    covers: Covers,
}

impl Genres {
    pub fn new(session: Entity<Session>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn if this.wanted => this.load(cx),
            SessionEvent::SignedIn => {}
            SessionEvent::SignedOut => {
                this.task = None;
                this.dressing = None;
                this.genres = Rc::new(Vec::new());
                this.loading = false;
                this.error = None;
                cx.notify();
            }
            SessionEvent::LocalChanged if this.session.read(cx).local_only() && this.wanted => {
                this.task = None;
                this.dressing = None;
                this.genres = Rc::new(Vec::new());
                this.loading = false;
                this.load(cx);
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();

        Self {
            genres: Rc::new(Vec::new()),
            wanted: false,
            loading: false,
            error: None,
            session,
            io,
            cache: storage::Cache::standard(),
            task: None,
            dressing: None,
        }
    }

    pub fn genres(&self) -> Rc<Vec<Genre>> {
        self.genres.clone()
    }

    pub fn adopt(&mut self, id: &ItemId, cover: Option<String>, cx: &mut Context<Self>) {
        let Some(cover) = cover else {
            return;
        };
        let Some(genre) = Rc::make_mut(&mut self.genres)
            .iter_mut()
            .find(|genre| genre.id == *id && genre.cover.is_none())
        else {
            return;
        };

        genre.cover = Some(cover);
        cx.notify();
    }

    pub fn forget(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        let kept = self.genres.len();
        Rc::make_mut(&mut self.genres).retain(|genre| genre.id != *id);
        if self.genres.len() != kept {
            cx.notify();
        }
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Fetches the genres unless they are loaded or loading. Before a sign-in it only marks them
    /// wanted, and the sign-in fetches them.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.wanted = true;
        if self.loading || !self.genres.is_empty() {
            return;
        }
        let Some(client) = self.session.read(cx).browsing_client() else {
            return;
        };

        self.loading = true;
        self.error = None;
        cx.notify();

        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let lister = client.clone();
            let loaded = join(io.spawn(async move { lister.genres().await })).await;

            this.update(cx, |this, cx| {
                this.loading = false;
                match crate::settled(loaded, cx) {
                    Ok(genres) => {
                        this.genres = Rc::new(genres);
                        this.dress(client, cx);
                    }
                    Err(reason) => this.error = Some(reason),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Puts pictures on the first genres the provider listed without one. Pictures stored for this
    /// provider within `KEEP_COVERS` go on at once, and the rest are fetched a few at a time and
    /// stored for the next launch. A genre whose picture cannot be found keeps the placeholder.
    fn dress(&mut self, client: Arc<dyn MusicApi>, cx: &mut Context<Self>) {
        let listed: Vec<ItemId> = self
            .genres
            .iter()
            .filter(|genre| genre.cover.is_none())
            .take(DRESSED)
            .map(|genre| genre.id.clone())
            .collect();
        if listed.is_empty() {
            return;
        }

        let slug = self.session.read(cx).provider_slug();
        let cache = self.cache.clone();
        let io = self.io.clone();
        self.dressing = Some(cx.spawn(async move |this, cx| {
            let stored = match slug {
                Some(slug) => {
                    let cache = cache.clone();
                    io.spawn_blocking(move || remembered(&cache, slug))
                        .await
                        .unwrap_or_default()
                }
                None => Covers::new(),
            };
            let mut known: Covers = listed
                .iter()
                .filter_map(|id| Some((id.clone(), stored.get(id)?.clone())))
                .collect();
            let bare: Vec<ItemId> = listed
                .into_iter()
                .filter(|id| !known.contains_key(id))
                .collect();
            let kept = this.update(cx, |this, cx| {
                for (id, cover) in &known {
                    this.adopt(id, cover.clone(), cx);
                }
            });
            if kept.is_err() || bare.is_empty() {
                return;
            }

            for batch in bare.chunks(AT_ONCE) {
                let asked = batch.iter().map(|id| {
                    let client = client.clone();
                    let id = id.clone();
                    join(io.spawn(async move { client.genre_cover(id.as_str()).await }))
                });
                let found = futures::future::join_all(asked).await;
                let kept = this.update(cx, |this, cx| {
                    for (id, cover) in batch.iter().zip(found) {
                        match cover {
                            Ok(cover) => {
                                this.adopt(id, cover.clone(), cx);
                                known.insert(id.clone(), cover);
                            }
                            Err(error) => log::debug!("genres: no picture for {id}: {error:#}"),
                        }
                    }
                });
                if kept.is_err() {
                    return;
                }
            }

            // A provider may answer with whole pages to find one picture each, and what parsing
            // them freed would otherwise stay resident.
            io.spawn_blocking(move || {
                if let Some(slug) = slug {
                    remember(&cache, slug, &known);
                }
                trim_heap();
            })
            .await
            .ok();
        }));
    }
}

/// A page of browse shelves [`GenreDetails`] can hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowsePage {
    /// One of the provider's genres.
    Genre(ItemId),
    /// The page of what the streaming provider's editors picked as new, which only a provider
    /// with [`EditorsPicks`] has.
    Picks,
    /// A shelf of the streaming provider's home feed in full, by the provider's id of the
    /// shelf, which only a provider with [`ShelfPages`] shows.
    Shelf(String),
}

impl BrowsePage {
    /// The shelf whose provider serves the page.
    pub fn shelf(&self) -> Shelf {
        match self {
            Self::Genre(id) => Shelf::of(id),
            Self::Picks | Self::Shelf(_) => Shelf::Streaming,
        }
    }
}

/// The browse page on show: a genre or the editors' picks, with its shelves.
pub struct GenreDetails {
    page: Option<BrowsePage>,
    detail: Option<Arc<GenreDetail>>,
    sections: Rc<Vec<GenreSection>>,
    loading: bool,
    error: Option<String>,
    session: Entity<Session>,
    genres: Entity<Genres>,
    io: Io,
    task: Option<Task<()>>,
    request: Option<AbortHandle>,
}

impl GenreDetails {
    pub fn new(
        session: Entity<Session>,
        genres: Entity<Genres>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn => {
                if let Some(page) = this.page.clone() {
                    this.clear();
                    this.open(&page, cx);
                }
            }
            SessionEvent::SignedOut => {
                this.clear();
                cx.notify();
            }
            SessionEvent::LocalChanged if this.session.read(cx).local_only() => {
                if let Some(page) = this.page.clone() {
                    this.clear();
                    this.open(&page, cx);
                }
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();

        Self {
            page: None,
            detail: None,
            sections: Rc::new(Vec::new()),
            loading: false,
            error: None,
            session,
            genres,
            io,
            task: None,
            request: None,
        }
    }

    pub fn page(&self) -> Option<&BrowsePage> {
        self.page.as_ref()
    }

    pub fn name(&self) -> Option<&str> {
        self.detail
            .as_ref()
            .map(|detail| detail.name.as_str())
            .filter(|name| !name.is_empty())
    }

    /// What the page leads with, above its shelves.
    pub fn featured(&self) -> &[Featured] {
        self.detail
            .as_ref()
            .map(|detail| detail.featured.as_slice())
            .unwrap_or_default()
    }

    pub fn sections(&self) -> Rc<Vec<GenreSection>> {
        self.sections.clone()
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn open(&mut self, page: &BrowsePage, cx: &mut Context<Self>) {
        if self.page.as_ref() == Some(page) && (self.loading || self.detail.is_some()) {
            return;
        }

        self.clear();
        self.page = Some(page.clone());
        self.load(page.clone(), cx);
    }

    /// Drops the page and reads its sections again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.page.clone() else {
            return;
        };
        self.clear();
        self.page = Some(page.clone());
        self.load(page, cx);
    }

    fn load(&mut self, page: BrowsePage, cx: &mut Context<Self>) {
        match page {
            BrowsePage::Genre(id) => self.load_genre(id, cx),
            page => self.load_featured(page, cx),
        }
    }

    /// Fetches the editors' picks or a home shelf in full from the streaming provider, which
    /// has to offer the feature behind the page.
    fn load_featured(&mut self, page: BrowsePage, cx: &mut Context<Self>) {
        let features = self.session.read(cx).features_of(Shelf::Streaming);
        let request = match &page {
            BrowsePage::Picks => features
                .get::<dyn EditorsPicks>()
                .map(|picks| self.io.spawn(async move { picks.editors_picks().await })),
            BrowsePage::Shelf(shelf) => features.get::<dyn ShelfPages>().map(|pages| {
                let shelf = shelf.clone();
                self.io.spawn(async move { pages.shelf_page(&shelf).await })
            }),
            BrowsePage::Genre(_) => None,
        };
        let Some(request) = request else {
            cx.notify();
            return;
        };

        self.loading = true;
        cx.notify();

        self.request = Some(request.abort_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let loaded = join(request).await;

            this.update(cx, |this, cx| {
                if this.page.as_ref() != Some(&page) {
                    return;
                }

                this.loading = false;
                this.request = None;
                match crate::settled(loaded, cx) {
                    Ok(detail) => {
                        this.sections = Rc::new(detail.sections.clone());
                        this.detail = Some(Arc::new(detail));
                    }
                    Err(reason) => this.error = Some(reason),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Fetches the genre's sections and applies its preview as soon as it arrives.
    fn load_genre(&mut self, id: ItemId, cx: &mut Context<Self>) {
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
            cx.notify();
            return;
        };
        let page = BrowsePage::Genre(id.clone());

        self.loading = true;
        cx.notify();

        let title = self
            .genres
            .read(cx)
            .genres()
            .iter()
            .find(|genre| genre.id == id)
            .map(|genre| genre.name.clone());
        let (preview, mut updates) = tokio::sync::mpsc::channel(1);
        let request = self.io.spawn({
            let id = id.clone();
            async move {
                catalog
                    .genre_with_preview(id.as_str(), title.as_deref(), preview)
                    .await
            }
        });
        self.request = Some(request.abort_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            if let Some(detail) = updates.recv().await {
                this.update(cx, |this, cx| {
                    if this.page.as_ref() == Some(&page) {
                        this.sections = Rc::new(detail.sections.clone());
                        this.detail = Some(Arc::new(detail));
                        cx.notify();
                    }
                })
                .ok();
            }
            let loaded = join(request).await;

            this.update(cx, |this, cx| {
                if this.page.as_ref() != Some(&page) {
                    return;
                }

                this.loading = false;
                this.request = None;
                match crate::settled(loaded, cx) {
                    Ok(detail) => this.adopt(&id, detail, cx),
                    Err(reason) if this.detail.is_none() => this.error = Some(reason),
                    Err(reason) => log::warn!("genres: cannot finish loading {id}: {reason}"),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn adopt(&mut self, id: &ItemId, detail: Arc<GenreDetail>, cx: &mut Context<Self>) {
        let cover = detail.cover();
        self.genres
            .update(cx, |genres, cx| match detail.sections.is_empty() {
                true => genres.forget(id, cx),
                false => genres.adopt(id, cover, cx),
            });
        self.sections = Rc::new(detail.sections.clone());
        self.detail = Some(detail);
    }

    fn clear(&mut self) {
        self.task = None;
        if let Some(request) = self.request.take() {
            request.abort();
        }
        self.page = None;
        self.detail = None;
        self.sections = Rc::new(Vec::new());
        self.loading = false;
        self.error = None;
    }
}

/// The genre pictures stored for the provider `slug`, or none when they are missing, unreadable
/// or older than `KEEP_COVERS`. It blocks on sqlite.
fn remembered(cache: &storage::Cache, slug: &str) -> Covers {
    let stored = cache.read(&covers_key(slug), |text| {
        serde_json::from_str::<Stored>(text).ok()
    });
    match stored {
        Ok(Some(Some(stored))) if now().saturating_sub(stored.saved) < KEEP_COVERS.as_secs() => {
            stored.covers
        }
        Ok(_) => Covers::new(),
        Err(error) => {
            log::warn!("genres: {error:#}");
            Covers::new()
        }
    }
}

/// Stores the genre pictures found for the provider `slug`, replacing what was kept before. It
/// blocks on sqlite.
fn remember(cache: &storage::Cache, slug: &str, covers: &Covers) {
    let saved = now();
    let value = serde_json::json!({ "saved": saved, "covers": covers }).to_string();
    if let Err(error) = cache.write(&covers_key(slug), &value, saved as i64) {
        log::warn!("genres: {error:#}");
    }
}

fn covers_key(slug: &str) -> String {
    format!("genre-covers/{slug}")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
