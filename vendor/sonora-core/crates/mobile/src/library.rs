//! The library of each account as the phone holds it. It starts from what the last launch kept,
//! reads the provider's lists a page at a time and answers the pages in the order the listener
//! chose, by the rules of the desktop app's library.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use music::features::{PlaylistFolders, SongArrival};
use music::{Album, Arrival, ItemId, Page, Pages, Playlist, SavedArtist, Shape, Track, TrackId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};

use crate::arrange::{self, Arrangement, Choices, Likes, SongContext};
use crate::borrowed;
use crate::covers::Covers;
use crate::folders::{Outline, PlaylistRow};
use crate::models::{SavedIds, SavedKind};
use crate::session::{Accounts, Signed};
use crate::{CoreError, Sonora};

/// Why the lists of an account that is out of reach are not there, in the words `CoreError`
/// takes for a lost network.
const OUT_OF_REACH: &str = "the service could not be reached";

/// One of the lists a library is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum LibraryPart {
    Songs,
    Albums,
    Artists,
    Playlists,
}

impl LibraryPart {
    const ALL: [Self; 4] = [Self::Songs, Self::Albums, Self::Artists, Self::Playlists];

    fn key(self) -> &'static str {
        match self {
            Self::Songs => "songs",
            Self::Albums => "albums",
            Self::Artists => "artists",
            Self::Playlists => "playlists",
        }
    }
}

/// Hears that the library of an account changed, so a page that shows it asks again. Called from
/// a background thread.
#[uniffi::export(with_foreign)]
pub trait LibraryListener: Send + Sync {
    fn changed(&self, provider: String);
}

/// How far a list is, apart from its rows.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct ListState {
    /// How many rows there are before any filter, or will be once a list still loading is whole.
    pub total: u32,
    /// Whether the first load of the list still runs.
    pub loading: bool,
    /// Whether the library holds everything the server has, with the favorites as a part of it.
    pub catalog: bool,
    pub choices: Choices,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SongList {
    pub rows: Vec<crate::Track>,
    /// The heading each row stands under, a letter for an order by name. Empty where the list has none.
    pub headings: Vec<String>,
    pub state: ListState,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct AlbumList {
    pub rows: Vec<crate::Album>,
    /// The heading each row stands under, a letter for an order by name. Empty where the list has none.
    pub headings: Vec<String>,
    pub state: ListState,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ArtistList {
    pub rows: Vec<crate::ArtistCard>,
    /// The heading each row stands under, a letter for an order by name. Empty where the list has none.
    pub headings: Vec<String>,
    pub state: ListState,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PlaylistList {
    /// The folders at the top level and the playlists that sit in none.
    pub rows: Vec<PlaylistRow>,
    pub state: ListState,
}

/// A model with cover addresses, which may carry a sign-in and are stored without it.
pub(crate) trait Covered {
    /// Runs every cover address through `change`, which drops one by answering nothing.
    fn covers(&mut self, change: &mut dyn FnMut(&str) -> Option<String>);
}

impl Covered for Track {
    fn covers(&mut self, change: &mut dyn FnMut(&str) -> Option<String>) {
        self.cover = self
            .cover
            .take()
            .and_then(|cover| change(&cover))
            .map(Arc::from);
    }
}

impl Covered for Album {
    fn covers(&mut self, change: &mut dyn FnMut(&str) -> Option<String>) {
        self.cover = self.cover.take().and_then(|cover| change(&cover));
        self.cover_large = self.cover_large.take().and_then(|cover| change(&cover));
    }
}

impl Covered for Playlist {
    fn covers(&mut self, change: &mut dyn FnMut(&str) -> Option<String>) {
        self.cover = self.cover.take().and_then(|cover| change(&cover));
    }
}

impl Covered for SavedArtist {
    fn covers(&mut self, change: &mut dyn FnMut(&str) -> Option<String>) {
        self.cover = self.cover.take().and_then(|cover| change(&cover));
    }
}

/// One list as its last whole load left it.
#[derive(Serialize, Deserialize)]
struct Snapshot<T> {
    shape: Shape,
    rows: Vec<T>,
}

/// The lists kept for the next launch, under the account's slug and the part, such as
/// `apple/songs` and `apple/starred-albums`. Every method blocks on the disk.
#[derive(Clone)]
pub(crate) struct Snapshots {
    cache: storage::Cache,
    covers: Arc<Covers>,
}

impl Snapshots {
    pub fn new(cache: storage::Cache, covers: Arc<Covers>) -> Self {
        Self { cache, covers }
    }

    /// A list as it was kept. One the models moved on from counts as absent, and so does one of
    /// another `shape` than the account has, where that is known.
    fn read<T: DeserializeOwned + Covered>(
        &self,
        slug: &str,
        shape: Option<Shape>,
        name: &str,
    ) -> Option<(Shape, Vec<T>)> {
        let kept: Snapshot<T> = self
            .cache
            .read(&format!("{slug}/{name}"), |value| {
                serde_json::from_str(value)
            })
            .inspect_err(|error| log::warn!("library: cannot read a snapshot: {error:#}"))
            .ok()??
            .inspect_err(|error| {
                log::debug!("library: the {name} snapshot no longer parses: {error}")
            })
            .ok()?;
        if shape.is_some_and(|shape| kept.shape != shape) {
            return None;
        }
        let mut rows = kept.rows;
        for row in &mut rows {
            row.covers(&mut |cover| self.covers.restored(slug, cover));
        }
        Some((kept.shape, rows))
    }

    fn write<T: Serialize + Clone + Covered>(
        &self,
        slug: &str,
        shape: Shape,
        name: &str,
        rows: &[T],
    ) {
        let mut rows = rows.to_vec();
        for row in &mut rows {
            row.covers(&mut |cover| Some(self.covers.bare(slug, cover)));
        }
        let written = serde_json::to_string(&Snapshot { shape, rows })
            .map_err(anyhow::Error::from)
            .and_then(|value| self.cache.write(&format!("{slug}/{name}"), &value, now()));
        if let Err(error) = written {
            log::warn!("library: cannot keep the {name} snapshot: {error:#}");
        }
    }

    pub fn forget(&self, slug: &str) {
        if let Err(error) = self.cache.forget(&format!("{slug}/")) {
            log::warn!("library: cannot drop the {slug} snapshots: {error:#}");
        }
    }
}

/// Seconds since 1970.
pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

/// The four lists of a library, shared with whoever reads them.
#[derive(Clone, Default)]
pub(crate) struct Lists {
    pub songs: Arc<Vec<Track>>,
    pub albums: Arc<Vec<Album>>,
    pub artists: Arc<Vec<SavedArtist>>,
    pub playlists: Arc<Vec<Playlist>>,
}

/// The rows of one account and how far each list is.
struct Rows {
    shape: Shape,
    arrival: Option<Arrival>,
    lists: Lists,
    /// The favorites of a catalog library, which its lists hold more than.
    starred: Lists,
    /// How the playlists are filed into folders.
    outline: Arc<Outline>,
    /// How many rows a list still loading will have, where the provider says.
    expected: HashMap<LibraryPart, usize>,
    /// The parts that show what was there before the load, until all of their new rows are in.
    stale: HashSet<LibraryPart>,
    /// The parts whose load has not ended.
    awaited: HashSet<LibraryPart>,
    problems: HashMap<LibraryPart, String>,
    /// The favorites of a catalog whose load has not ended.
    starring: HashSet<LibraryPart>,
    /// The favorites of a catalog that did not load.
    unstarred: HashSet<LibraryPart>,
    /// The likes made since the load under way began, which its answer may miss.
    edits: HashMap<TrackId, Option<Track>>,
    /// Whether the last launch's lists were looked for.
    primed: bool,
    running: bool,
    /// Whether the last load brought everything.
    whole: bool,
}

impl Rows {
    fn new(shape: Shape, arrival: Option<Arrival>) -> Self {
        Self {
            shape,
            arrival,
            lists: Lists::default(),
            starred: Lists::default(),
            outline: Arc::default(),
            expected: HashMap::new(),
            stale: HashSet::new(),
            awaited: LibraryPart::ALL.into_iter().collect(),
            problems: HashMap::new(),
            starring: HashSet::new(),
            unstarred: HashSet::new(),
            edits: HashMap::new(),
            primed: false,
            running: false,
            whole: false,
        }
    }

    /// The favorites: the library itself, or the part of a catalog that is starred.
    fn favorites(&self) -> &Lists {
        match self.shape.is_catalog() {
            true => &self.starred,
            false => &self.lists,
        }
    }

    fn favorites_mut(&mut self) -> &mut Lists {
        match self.shape.is_catalog() {
            true => &mut self.starred,
            false => &mut self.lists,
        }
    }

    /// Marks every list as being read again.
    fn await_all(&mut self) {
        self.running = true;
        self.awaited = LibraryPart::ALL.into_iter().collect();
        self.starring = match self.shape.is_catalog() {
            true => LibraryPart::ALL
                .into_iter()
                .filter(|part| *part != LibraryPart::Playlists)
                .collect(),
            false => HashSet::new(),
        };
        self.problems.clear();
        self.unstarred.clear();
        self.expected.clear();
        self.edits.clear();
    }

    /// Has the lists with rows on them stay as they are until all of their new rows are in.
    fn keep_shown(&mut self) {
        let Lists {
            songs,
            albums,
            artists,
            playlists,
        } = &self.lists;
        let shown = [
            (LibraryPart::Songs, !songs.is_empty()),
            (LibraryPart::Albums, !albums.is_empty()),
            (LibraryPart::Artists, !artists.is_empty()),
            (LibraryPart::Playlists, !playlists.is_empty()),
        ];
        self.stale.extend(
            shown
                .into_iter()
                .filter(|(_, shown)| *shown)
                .map(|(part, _)| part),
        );
    }

    /// Whether the favorites among `part` are what the provider last answered with.
    fn favored(&self, part: LibraryPart) -> bool {
        !self.running
            || match self.shape.is_catalog() && part != LibraryPart::Playlists {
                true => !self.starring.contains(&part),
                false => !self.awaited.contains(&part),
            }
    }

    /// Whether the favorites among `part` failed to load, so an empty list of them says nothing.
    fn unread(&self, part: LibraryPart) -> bool {
        match self.shape.is_catalog() && part != LibraryPart::Playlists {
            true => self.unstarred.contains(&part),
            false => self.problems.contains_key(&part),
        }
    }

    /// Plays the likes made during a load over what the load brought.
    fn reapply_edits(&mut self) {
        let undated = self.arrival;
        let edits = std::mem::take(&mut self.edits);
        let songs = Arc::make_mut(&mut self.favorites_mut().songs);
        for (id, edit) in edits {
            let at = songs
                .iter()
                .position(|track| track.id.as_ref() == Some(&id));
            match (edit, at) {
                (Some(track), None) => undated.unwrap_or(Arrival::NewestFirst).admit(songs, track),
                (Some(_), Some(_)) => {}
                (None, Some(_)) => songs.retain(|track| track.id.as_ref() != Some(&id)),
                (None, None) => {}
            }
        }
    }
}

/// Which end of the favorite songs the service of `signed` adds to.
fn arrival(signed: &Arc<Signed>) -> Option<Arrival> {
    signed
        .features
        .get::<SongArrival>()
        .map(|arrival| arrival.0)
}

/// The library of one account.
struct Shelf {
    slug: String,
    /// The session the lists are read with. An account that is out of reach has none, and shows
    /// what the last launch kept.
    signed: Mutex<Option<Arc<Signed>>>,
    rows: Mutex<Rows>,
    /// Goes up with every change, for whoever waits for one.
    step: watch::Sender<u64>,
}

impl Shelf {
    fn held(&self) -> MutexGuard<'_, Rows> {
        self.rows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn signed(&self) -> Option<Arc<Signed>> {
        self.signed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Goes on with `signed` when that is the same account with a new session.
    fn renew(&self, signed: &Arc<Signed>) -> bool {
        let mut held = self.signed.lock().unwrap_or_else(PoisonError::into_inner);
        let same = match held.as_ref() {
            Some(held) => Arc::ptr_eq(held, signed) || held.account == signed.account,
            None => {
                let mut rows = self.held();
                let same = rows.shape == signed.shape;
                if same {
                    rows.arrival = arrival(signed);
                }
                same
            }
        };
        if same {
            *held = Some(signed.clone());
        }
        same
    }

    /// Waits until `ready` holds for the rows.
    async fn until(&self, ready: impl Fn(&Rows) -> bool) {
        let mut step = self.step.subscribe();
        while !ready(&self.held()) {
            if step.changed().await.is_err() {
                return;
            }
        }
    }
}

/// The libraries of every account, by slug.
pub(crate) struct Libraries {
    snapshots: Snapshots,
    shelves: Mutex<HashMap<String, Arc<Shelf>>>,
    listener: Mutex<Option<Arc<dyn LibraryListener>>>,
}

/// What a caller needs of a list to arrange it.
struct Listing<T> {
    rows: Arc<Vec<T>>,
    favorites: Option<Arc<Vec<T>>>,
    arrival: Option<Arrival>,
    total: usize,
    loading: bool,
}

impl Libraries {
    pub fn new(cache: storage::Cache, covers: Arc<Covers>) -> Self {
        Self {
            snapshots: Snapshots::new(cache, covers),
            shelves: Mutex::default(),
            listener: Mutex::default(),
        }
    }

    pub fn watch(&self, listener: Arc<dyn LibraryListener>) {
        *self.listener.lock().unwrap_or_else(PoisonError::into_inner) = Some(listener);
    }

    /// Says that `shelf` has something new to show.
    fn changed(&self, shelf: &Shelf) {
        shelf.step.send_modify(|step| *step += 1);
        let listener = self
            .listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(listener) = listener {
            listener.changed(shelf.slug.clone());
        }
    }

    /// Drops the library of an account and what was kept of it.
    pub fn forget(&self, slug: &str) {
        self.shelves
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(slug);
        self.snapshots.forget(slug);
    }

    /// The shelf of an account, a new one when another account signed in since. `signed` is
    /// missing while the account is out of reach.
    fn shelf(&self, slug: &str, signed: Option<&Arc<Signed>>) -> Arc<Shelf> {
        let mut shelves = self.shelves.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(shelf) = shelves.get(slug)
            && signed.is_none_or(|signed| shelf.renew(signed))
        {
            return shelf.clone();
        }
        let arrival = signed.and_then(arrival);
        let shelf = Arc::new(Shelf {
            slug: slug.to_owned(),
            signed: Mutex::new(signed.cloned()),
            rows: Mutex::new(Rows::new(
                signed.map_or(Shape::Saved, |signed| signed.shape),
                arrival,
            )),
            step: watch::Sender::new(0),
        });
        shelves.insert(slug.to_owned(), shelf.clone());
        shelf
    }

    /// Whether `shelf` still is the one of its account, so a load that outlives a sign-out
    /// writes nothing back.
    fn current(&self, shelf: &Arc<Shelf>) -> bool {
        let shelves = self.shelves.lock().unwrap_or_else(PoisonError::into_inner);
        shelves
            .get(&shelf.slug)
            .is_some_and(|held| Arc::ptr_eq(held, shelf))
    }

    /// The lists held for an account right now, whatever a load still brings. Empty when nothing
    /// was opened yet.
    pub fn lists(&self, slug: &str) -> Lists {
        let shelves = self.shelves.lock().unwrap_or_else(PoisonError::into_inner);
        shelves
            .get(slug)
            .map(|shelf| shelf.held().lists.clone())
            .unwrap_or_default()
    }

    /// Fills the library of an account: at once from what the last launch kept, then from the
    /// provider unless that was done in this session. `refresh` reads it again in any case and
    /// keeps the rows on the page until the new ones are in. It returns when the load has ended,
    /// and asked again meanwhile it waits for the same load.
    pub async fn open(self: &Arc<Self>, slug: &str, signed: &Arc<Signed>, refresh: bool) -> Lists {
        let shelf = self.begin(slug, signed, refresh);
        shelf.until(|rows| !rows.running).await;
        shelf.held().lists.clone()
    }

    /// The favorite songs, as the last launch kept them, or with `fresh` as the provider has them
    /// now. It fails when none are known because they did not load.
    pub async fn likes(
        self: &Arc<Self>,
        slug: &str,
        signed: Option<&Arc<Signed>>,
        fresh: bool,
    ) -> Result<Arc<Vec<Track>>> {
        let shelf = self.begun(slug, signed).await;
        shelf
            .until(|rows| rows.favored(LibraryPart::Songs) || (!fresh && rows.primed))
            .await;
        let rows = shelf.held();
        let songs = rows.favorites().songs.clone();
        if songs.is_empty() && rows.unread(LibraryPart::Songs) {
            return Err(anyhow!("the favorites did not load"));
        }
        Ok(songs)
    }

    /// The favorite songs as far as they are known, or as the last launch kept them. It starts no
    /// load, so a page that asks again on every change of the library cannot keep one going that fails.
    pub async fn known_likes(&self, slug: &str, signed: &Arc<Signed>) -> Arc<Vec<Track>> {
        let shelf = self.shelf(slug, Some(signed));
        self.open_early(slug).await;
        let rows = shelf.held();
        rows.favorites().songs.clone()
    }

    /// Whether more favorite songs are on their way to a list that has `shown` of them. A list the
    /// listener narrowed down is all they asked for, and a catalog brings its favorites in one go.
    pub fn arriving(&self, slug: &str, shown: usize) -> bool {
        let shelves = self.shelves.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(shelf) = shelves.get(slug) else {
            return false;
        };
        let rows = shelf.held();
        let part = LibraryPart::Songs;
        !rows.shape.is_catalog()
            && rows.awaited.contains(&part)
            && !rows.stale.contains(&part)
            && rows.lists.songs.len() == shown
    }

    /// Starts what `open` does and returns at once with the shelf it fills.
    fn begin(self: &Arc<Self>, slug: &str, signed: &Arc<Signed>, refresh: bool) -> Arc<Shelf> {
        let shelf = self.shelf(slug, Some(signed));
        // A guest has no library, and asking for one is refused.
        if !signed.account.authenticated {
            return shelf;
        }
        {
            let mut rows = shelf.held();
            if rows.running || (rows.whole && !refresh) {
                drop(rows);
                return shelf;
            }
            rows.await_all();
        }
        let done = Done {
            library: self.clone(),
            shelf: shelf.clone(),
        };
        tokio::spawn(async move {
            let Done { library, shelf } = &done;
            if !shelf.held().primed {
                library.prime(shelf).await;
            }
            if let Some(signed) = shelf.signed() {
                library.load(shelf, &signed).await;
            }
        });
        shelf
    }

    /// Puts what the last launch kept on the shelf.
    async fn prime(&self, shelf: &Arc<Shelf>) {
        let shape = shelf.signed().map(|signed| signed.shape);
        let (snapshots, slug) = (self.snapshots.clone(), shelf.slug.clone());
        let kept = tokio::task::spawn_blocking(move || {
            let mut found = shape;
            let mut songs = noted(snapshots.read::<Track>(&slug, shape, "songs"), &mut found);
            let mut starred = noted(
                snapshots.read::<Track>(&slug, shape, "starred-songs"),
                &mut found,
            )
            .unwrap_or_default();
            music::share_text(songs.iter_mut().flatten().chain(&mut starred));
            let listed = (
                songs,
                noted(snapshots.read::<Album>(&slug, shape, "albums"), &mut found),
                noted(
                    snapshots.read::<SavedArtist>(&slug, shape, "artists"),
                    &mut found,
                ),
                noted(
                    snapshots.read::<Playlist>(&slug, shape, "playlists"),
                    &mut found,
                ),
            );
            let starred = Lists {
                songs: Arc::new(starred),
                albums: Arc::new(
                    noted(snapshots.read(&slug, shape, "starred-albums"), &mut found)
                        .unwrap_or_default(),
                ),
                artists: Arc::new(
                    noted(snapshots.read(&slug, shape, "starred-artists"), &mut found)
                        .unwrap_or_default(),
                ),
                playlists: Arc::default(),
            };
            (found, listed, starred)
        })
        .await;
        {
            let mut rows = shelf.held();
            rows.primed = true;
            if let Ok((shape, (songs, albums, artists, playlists), starred)) = kept {
                let rows = &mut *rows;
                rows.shape = shape.unwrap_or(rows.shape);
                place(
                    songs,
                    &mut rows.lists.songs,
                    LibraryPart::Songs,
                    &mut rows.stale,
                );
                place(
                    albums,
                    &mut rows.lists.albums,
                    LibraryPart::Albums,
                    &mut rows.stale,
                );
                place(
                    artists,
                    &mut rows.lists.artists,
                    LibraryPart::Artists,
                    &mut rows.stale,
                );
                place(
                    playlists,
                    &mut rows.lists.playlists,
                    LibraryPart::Playlists,
                    &mut rows.stale,
                );
                rows.starred = starred;
            }
        }
        self.changed(shelf);
    }

    /// Shows what the last launch kept of an account that has no session yet. The lists count as
    /// loading until [`Self::open`] or [`Self::open_away`] follows.
    pub async fn open_early(&self, slug: &str) {
        let shelf = self.shelf(slug, None);
        if !shelf.held().primed {
            self.prime(&shelf).await;
        }
    }

    /// Shows what the last launch kept of an account that is out of reach.
    async fn open_away(&self, slug: &str) -> Arc<Shelf> {
        self.open_early(slug).await;
        let shelf = self.shelf(slug, None);
        let mut rows = shelf.held();
        rows.awaited.clear();
        for part in LibraryPart::ALL {
            rows.problems.insert(part, OUT_OF_REACH.to_owned());
            rows.unstarred.insert(part);
        }
        drop(rows);
        self.changed(&shelf);
        shelf
    }

    /// The shelf of an account with its load under way, or what is kept of one out of reach.
    async fn begun(self: &Arc<Self>, slug: &str, signed: Option<&Arc<Signed>>) -> Arc<Shelf> {
        match signed {
            Some(signed) => self.begin(slug, signed, false),
            None => self.open_away(slug).await,
        }
    }

    /// Reads every list from the provider at the same time.
    async fn load(self: &Arc<Self>, shelf: &Arc<Shelf>, signed: &Signed) {
        let api = &signed.api;
        let shape = signed.shape;
        shelf.held().keep_shown();
        let (albums_out, albums_in) = oneshot::channel();
        let songs = async move {
            match shape {
                Shape::Saved => match api.saved_collection_paged().await {
                    Some(pages) => {
                        albums_out.send(Some(pages.albums)).ok();
                        Ok(pages.tracks)
                    }
                    None => {
                        albums_out.send(None).ok();
                        api.saved_tracks_paged().await
                    }
                },
                Shape::Catalog(_) => api.all_tracks_paged().await,
            }
        };
        let albums = async move {
            match shape {
                Shape::Saved => match albums_in.await? {
                    Some(pages) => Ok(pages),
                    None => api.saved_albums_paged().await,
                },
                Shape::Catalog(_) => api.all_albums_paged().await,
            }
        };
        let artists = async move {
            match shape {
                Shape::Saved => api.saved_artists_paged().await,
                Shape::Catalog(_) => api.all_artists_paged().await,
            }
        };
        let starred = async move {
            if !shape.is_catalog() {
                return;
            }
            futures::join!(
                self.star(shelf, LibraryPart::Songs, api.saved_tracks(), |lists| {
                    &mut lists.songs
                }),
                self.star(shelf, LibraryPart::Albums, api.saved_albums(), |lists| {
                    &mut lists.albums
                }),
                self.star(shelf, LibraryPart::Artists, api.saved_artists(), |lists| {
                    &mut lists.artists
                }),
            );
        };
        futures::join!(
            self.stream(shelf, LibraryPart::Songs, songs, |lists| &mut lists.songs),
            self.stream(shelf, LibraryPart::Albums, albums, |lists| &mut lists
                .albums),
            self.stream(shelf, LibraryPart::Artists, artists, |lists| &mut lists
                .artists),
            self.load_playlists(shelf, signed),
            starred,
        );
    }

    /// Reads how the playlists are filed into folders, where the provider has any. A failed read
    /// keeps the folders already there.
    async fn load_outline(&self, shelf: &Arc<Shelf>, signed: &Signed) {
        let Some(folders) = signed.features.get::<dyn PlaylistFolders>() else {
            return;
        };
        match folders.playlist_outline().await {
            Ok(entries) => {
                shelf.held().outline = Arc::new(Outline::read(entries));
                self.changed(shelf);
            }
            Err(error) => log::warn!(
                "library: the playlist folders of {} did not load: {error:#}",
                shelf.slug
            ),
        }
    }

    /// Reads the playlists with their folders, and then the covers of those without a picture.
    async fn load_playlists(self: &Arc<Self>, shelf: &Arc<Shelf>, signed: &Signed) {
        futures::join!(
            self.load_outline(shelf, signed),
            self.load_lists(shelf, signed)
        );
    }

    async fn load_lists(self: &Arc<Self>, shelf: &Arc<Shelf>, signed: &Signed) {
        let bare: Mutex<Vec<Playlist>> = Mutex::default();
        let playlists = async {
            let mut lists = signed.api.playlists().await?;
            // Covers borrowed before stay until they are borrowed anew.
            let known = shelf.held().lists.playlists.clone();
            for list in lists.iter_mut().filter(|list| list.cover.is_none()) {
                bare.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(list.clone());
                list.cover = known
                    .iter()
                    .find(|known| known.id == list.id)
                    .and_then(|known| known.cover.clone());
            }
            Ok(music::whole(lists))
        };
        self.stream(shelf, LibraryPart::Playlists, playlists, |lists| {
            &mut lists.playlists
        })
        .await;
        let bare = std::mem::take(&mut *bare.lock().unwrap_or_else(PoisonError::into_inner));
        self.borrow_covers(shelf, signed, bare).await;
    }

    /// Makes the change to the playlists on the shelf that the provider just made to its own,
    /// which it may list only a moment later. Playlists still on their way are read again.
    pub fn amend_playlists(
        self: &Arc<Self>,
        slug: &str,
        signed: &Arc<Signed>,
        amend: impl FnOnce(&mut Vec<Playlist>),
    ) {
        let shelf = self.shelf(slug, Some(signed));
        let kept = {
            let mut rows = shelf.held();
            (!rows.awaited.contains(&LibraryPart::Playlists)).then(|| {
                amend(Arc::make_mut(&mut rows.lists.playlists));
                rows.lists.playlists.clone()
            })
        };
        if let Some(kept) = kept {
            self.keep(&shelf, LibraryPart::Playlists.key().to_owned(), kept);
            self.changed(&shelf);
        } else {
            self.reread_playlists(slug, signed);
        }
    }

    /// Reads the playlists of an account again without waiting for them. The old rows stay until
    /// the new ones are in.
    pub fn reread_playlists(self: &Arc<Self>, slug: &str, signed: &Arc<Signed>) {
        let (library, shelf, signed) =
            (self.clone(), self.shelf(slug, Some(signed)), signed.clone());
        tokio::spawn(async move {
            shelf.until(|rows| !rows.running).await;
            shelf.held().stale.insert(LibraryPart::Playlists);
            library.load_playlists(&shelf, &signed).await;
        });
    }

    /// Reads the whole library of an account again without waiting for it.
    pub fn reread(self: &Arc<Self>, slug: &str, signed: &Arc<Signed>) {
        self.begin(slug, signed, true);
    }

    /// Gives the playlists in `bare`, which have no picture, the cover of one of their songs.
    async fn borrow_covers(
        self: &Arc<Self>,
        shelf: &Arc<Shelf>,
        signed: &Signed,
        mut bare: Vec<Playlist>,
    ) {
        borrowed::covers(&*signed.api, &mut bare).await;
        let covers: HashMap<&ItemId, &String> = bare
            .iter()
            .filter_map(|list| Some((&list.id, list.cover.as_ref()?)))
            .collect();
        if covers.is_empty() {
            return;
        }
        let kept = {
            let mut rows = shelf.held();
            for list in Arc::make_mut(&mut rows.lists.playlists) {
                if let Some(cover) = covers.get(&list.id) {
                    list.cover = Some((*cover).clone());
                }
            }
            rows.lists.playlists.clone()
        };
        self.keep(shelf, LibraryPart::Playlists.key().to_owned(), kept);
        self.changed(shelf);
    }

    /// Loads one part a page at a time. A part with nothing on it shows each page as it lands. A
    /// part that has rows already holds its pages back and swaps them in together once the last
    /// one is there, so the list never shrinks to one page. A page that fails ends the part, and
    /// the rows it had before stay.
    async fn stream<T: Kept>(
        self: &Arc<Self>,
        shelf: &Arc<Shelf>,
        part: LibraryPart,
        pages: impl Future<Output = Result<Pages<T>>>,
        list: fn(&mut Lists) -> &mut Arc<Vec<T>>,
    ) {
        // Another load of the part may end meanwhile, so this one decides here how it lands.
        let stale = shelf.held().stale.contains(&part);
        let mut held_back = Vec::new();
        let mut started = false;
        let outcome = async {
            let mut pages = pages.await?;
            while let Some(page) = pages.recv().await {
                let Page { total, items } = page?;
                let items = items.into_iter().filter(T::listed);
                {
                    let mut rows = shelf.held();
                    if stale {
                        held_back.extend(items);
                        continue;
                    }
                    if !std::mem::replace(&mut started, true) {
                        *list(&mut rows.lists) = Arc::default();
                    }
                    if let Some(total) = total {
                        rows.expected.insert(part, total);
                    }
                    Arc::make_mut(list(&mut rows.lists)).extend(items);
                }
                self.changed(shelf);
            }
            anyhow::Ok(())
        }
        .await;
        let kept = {
            let mut rows = shelf.held();
            rows.expected.remove(&part);
            rows.awaited.remove(&part);
            rows.stale.remove(&part);
            match outcome {
                Ok(()) => {
                    if stale {
                        *list(&mut rows.lists) = Arc::new(held_back);
                    }
                    if part == LibraryPart::Songs && !rows.shape.is_catalog() {
                        rows.reapply_edits();
                    }
                    Some(list(&mut rows.lists).clone())
                }
                Err(error) => {
                    log::warn!(
                        "library: the {} of {} did not load: {error:#}",
                        part.key(),
                        shelf.slug
                    );
                    rows.problems.insert(part, format!("{error:#}"));
                    None
                }
            }
        };
        if let Some(kept) = kept {
            self.keep(shelf, part.key().to_owned(), kept);
        }
        self.changed(shelf);
    }

    /// Loads one set of favorites of a catalog. A failure leaves the set as it was.
    async fn star<T: Kept>(
        self: &Arc<Self>,
        shelf: &Arc<Shelf>,
        part: LibraryPart,
        load: impl Future<Output = Result<Vec<T>>>,
        list: fn(&mut Lists) -> &mut Arc<Vec<T>>,
    ) {
        let found = load.await;
        let kept = {
            let mut rows = shelf.held();
            rows.starring.remove(&part);
            match found {
                Ok(found) => {
                    *list(&mut rows.starred) = Arc::new(found);
                    if part == LibraryPart::Songs {
                        rows.reapply_edits();
                    }
                    Some(list(&mut rows.starred).clone())
                }
                Err(error) => {
                    log::warn!(
                        "library: the starred {} of {} did not load: {error:#}",
                        part.key(),
                        shelf.slug
                    );
                    rows.unstarred.insert(part);
                    None
                }
            }
        };
        if let Some(kept) = kept {
            self.keep(shelf, format!("starred-{}", part.key()), kept);
        }
        self.changed(shelf);
    }

    /// Remembers a whole list for the next launch, unless the account signed out meanwhile.
    fn keep<T: Kept>(self: &Arc<Self>, shelf: &Arc<Shelf>, name: String, rows: Arc<Vec<T>>) {
        let (library, shelf) = (self.clone(), shelf.clone());
        tokio::task::spawn_blocking(move || {
            if !library.current(&shelf) {
                return;
            }
            let shape = shelf.held().shape;
            library.snapshots.write(&shelf.slug, shape, &name, &rows);
            // A sign-out that came during the write forgot too early.
            if !library.current(&shelf) {
                library.snapshots.forget(&shelf.slug);
            }
        });
    }

    /// The rows of one part for a page, or why there are none.
    fn listing<T>(
        &self,
        slug: &str,
        signed: Option<&Arc<Signed>>,
        part: LibraryPart,
        list: fn(&Lists) -> &Arc<Vec<T>>,
    ) -> Result<Listing<T>> {
        let shelf = self.shelf(slug, signed);
        let held = shelf.held();
        let rows = list(&held.lists).clone();
        if rows.is_empty()
            && let Some(problem) = held.problems.get(&part)
        {
            return Err(anyhow!("{problem}"));
        }
        Ok(Listing {
            favorites: held.shape.is_catalog().then(|| list(&held.starred).clone()),
            arrival: held.arrival,
            total: held
                .expected
                .get(&part)
                .copied()
                .unwrap_or_default()
                .max(rows.len()),
            loading: held.awaited.contains(&part)
                && signed.is_none_or(|signed| signed.account.authenticated),
            rows,
        })
    }

    /// The playlists of an account as its folders file them.
    pub fn outline(&self, slug: &str, signed: Option<&Arc<Signed>>) -> Arc<Outline> {
        self.shelf(slug, signed).held().outline.clone()
    }

    /// Marks a song as liked with `track`, or as not liked, once the provider agreed.
    fn like(
        self: &Arc<Self>,
        slug: &str,
        signed: &Arc<Signed>,
        id: &TrackId,
        track: Option<Track>,
    ) {
        let shelf = self.shelf(slug, Some(signed));
        let (name, kept) = {
            let mut rows = shelf.held();
            rows.edits.insert(id.clone(), track);
            let edits = rows.edits.clone();
            rows.reapply_edits();
            // A load under way may have asked before the change, so it is played over its answer.
            if rows.running {
                rows.edits = edits;
            }
            let name = if rows.shape.is_catalog() {
                "starred-songs"
            } else {
                "songs"
            };
            (name.to_owned(), rows.favorites().songs.clone())
        };
        self.keep(&shelf, name, kept);
        self.changed(&shelf);
    }

    /// Brings the lists in step with something saved or dropped at the provider.
    async fn follow(
        self: &Arc<Self>,
        slug: &str,
        signed: &Arc<Signed>,
        kind: SavedKind,
        id: &str,
        saved: bool,
    ) -> Result<()> {
        let shelf = self.shelf(slug, Some(signed));
        let api = &signed.api;
        let at = Some(now());
        match kind {
            SavedKind::Album => {
                let row = match saved {
                    true => Some(Album {
                        added_at: at,
                        ..api.album(id).await?.album
                    }),
                    false => None,
                };
                let same = |album: &Album| album.id.as_str() == id;
                self.save(
                    &shelf,
                    LibraryPart::Albums,
                    |lists| &mut lists.albums,
                    same,
                    row,
                );
            }
            SavedKind::Artist => {
                let artist = SavedArtist {
                    id: ItemId::provider(id),
                    ..SavedArtist::default()
                };
                let artist = match saved {
                    true => {
                        let read = api.artist(id).await?;
                        SavedArtist {
                            name: read.name,
                            cover: read.cover_large,
                            ..artist
                        }
                    }
                    false => artist,
                };
                // The shelf from before the read, which is not the account's any more after a sign-out.
                self.shelve_artist(&shelf, artist, saved);
            }
            SavedKind::Playlist => {
                let row = match saved {
                    true => Some(api.playlist(id).await?.playlist),
                    false => None,
                };
                let same = |list: &Playlist| list.id.as_str() == id;
                self.save(
                    &shelf,
                    LibraryPart::Playlists,
                    |lists| &mut lists.playlists,
                    same,
                    row,
                );
            }
        }
        Ok(())
    }

    /// Puts an artist the provider just took as followed at the top of the favorites, or takes them out.
    pub fn artist_followed(
        self: &Arc<Self>,
        slug: &str,
        signed: &Arc<Signed>,
        artist: SavedArtist,
        followed: bool,
    ) {
        self.shelve_artist(&self.shelf(slug, Some(signed)), artist, followed);
    }

    fn shelve_artist(self: &Arc<Self>, shelf: &Arc<Shelf>, artist: SavedArtist, followed: bool) {
        let id = artist.id.clone();
        self.save(
            shelf,
            LibraryPart::Artists,
            |lists| &mut lists.artists,
            |known| known.id == id,
            followed.then(|| SavedArtist {
                added_at: Some(now()),
                ..artist
            }),
        );
    }

    pub fn favorite_artist(
        &self,
        slug: &str,
        signed: &Arc<Signed>,
        id: &str,
    ) -> Option<SavedArtist> {
        let shelf = self.shelf(slug, Some(signed));
        let artists = shelf.held().favorites().artists.clone();
        artists
            .iter()
            .find(|artist| artist.id.as_str() == id)
            .cloned()
    }

    /// Puts a row at the top of a list of favorites, or takes the one like it out.
    fn save<T: Kept>(
        self: &Arc<Self>,
        shelf: &Arc<Shelf>,
        part: LibraryPart,
        list: fn(&mut Lists) -> &mut Arc<Vec<T>>,
        same: impl Fn(&T) -> bool,
        row: Option<T>,
    ) {
        let (name, kept) = {
            let mut rows = shelf.held();
            // Playlists have no starred list of their own, in a catalog either.
            let starred = rows.shape.is_catalog() && part != LibraryPart::Playlists;
            let lists = if starred {
                &mut rows.starred
            } else {
                &mut rows.lists
            };
            let held = Arc::make_mut(list(lists));
            held.retain(|known| !same(known));
            if let Some(row) = row {
                held.insert(0, row);
            }
            let name = if starred {
                format!("starred-{}", part.key())
            } else {
                part.key().to_owned()
            };
            (name, list(lists).clone())
        };
        self.keep(shelf, name, kept);
        self.changed(shelf);
    }
}

/// A row the library lists and keeps for the next launch.
trait Kept: Serialize + Clone + Covered + Send + Sync + 'static {
    /// Whether the library shows the row at all.
    fn listed(&self) -> bool {
        true
    }
}

impl Kept for Track {
    fn listed(&self) -> bool {
        self.playable
    }
}

impl Kept for Album {}

impl Kept for SavedArtist {}

impl Kept for Playlist {}

/// The rows of a kept list, with the kind of library it was a part of written down.
fn noted<T>(kept: Option<(Shape, Vec<T>)>, shape: &mut Option<Shape>) -> Option<Vec<T>> {
    let (own, rows) = kept?;
    *shape = Some(own);
    Some(rows)
}

fn place<T>(
    kept: Option<Vec<T>>,
    into: &mut Arc<Vec<T>>,
    part: LibraryPart,
    stale: &mut HashSet<LibraryPart>,
) {
    if let Some(kept) = kept {
        *into = Arc::new(kept);
        stale.insert(part);
    }
}

/// Ends a load when it goes, also one that broke off, so the next can start.
struct Done {
    library: Arc<Libraries>,
    shelf: Arc<Shelf>,
}

impl Drop for Done {
    fn drop(&mut self) {
        {
            let mut rows = self.shelf.held();
            rows.running = false;
            rows.whole =
                rows.problems.is_empty() && rows.unstarred.is_empty() && rows.awaited.is_empty();
            rows.awaited.clear();
            rows.starring.clear();
        }
        self.library.changed(&self.shelf);
    }
}

fn song_likes(tracks: &[Track]) -> Likes<TrackId> {
    tracks
        .iter()
        .filter_map(|track| Some((track.id.clone()?, track.added_at)))
        .collect()
}

fn state<T>(listing: &Listing<T>, choices: Choices) -> ListState {
    ListState {
        total: listing.total as u32,
        loading: listing.loading,
        catalog: listing.favorites.is_some(),
        choices,
    }
}

fn picked<T: Clone>(rows: &[T], order: Vec<usize>) -> Vec<T> {
    order.into_iter().map(|row| rows[row].clone()).collect()
}

/// Runs `answer` on a thread that may take its time, since a long library is sorted there.
/// What a page or a change of the library works with, `S` being the session it needs.
type Shelved<S> = (Arc<Accounts>, Arc<Libraries>, S);

async fn aside<T: Send + 'static>(
    answer: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(answer).await?
}

impl Sonora {
    /// What a page that shows the library of `provider` works with. The session is missing while
    /// the account is out of reach.
    fn shelved(&self, provider: &str) -> Result<Shelved<Option<Arc<Signed>>>, CoreError> {
        let signed = match self.accounts.signed(provider) {
            Ok(signed) => Some(signed),
            Err(_) if self.accounts.is_away(provider) => None,
            Err(error) => return Err(error.into()),
        };
        Ok((self.accounts.clone(), self.pages.library.clone(), signed))
    }

    /// What a call that changes the library of `provider` works with.
    async fn reader(&self, provider: &str) -> Result<Shelved<Arc<Signed>>, CoreError> {
        let signed = self.accounts.arrived(provider).await?;
        Ok((self.accounts.clone(), self.pages.library.clone(), signed))
    }
}

#[uniffi::export]
impl Sonora {
    /// Tells `listener` whenever a library changes.
    pub fn watch_library(&self, listener: Arc<dyn LibraryListener>) {
        self.pages.library.watch(listener);
    }

    /// Fills the library of an account, from the last launch at once and then from the provider.
    /// The listener hears of every step, and this returns when the load has ended. `refresh`
    /// reads a library again that was read already.
    pub async fn open_library(&self, provider: String, refresh: bool) -> Result<(), CoreError> {
        if self.accounts.is_opening(&provider) {
            let (library, slug) = (self.pages.library.clone(), provider.clone());
            self.run(async move {
                library.open_early(&slug).await;
                Ok(())
            })
            .await?;
            self.accounts.opened(&provider).await;
        }
        let (_, library, signed) = self.shelved(&provider)?;
        self.run(async move {
            match signed {
                Some(signed) => {
                    library.open(&provider, &signed, refresh).await;
                }
                None => {
                    library.open_away(&provider).await;
                }
            }
            Ok(())
        })
        .await
    }

    /// The songs of the library as far as they are in: every song of a catalog such as a server
    /// of the listener's own, and the liked ones of a streaming service. It fails only when there
    /// is nothing to show and the load failed.
    pub async fn library_songs(
        &self,
        provider: String,
        wanted: Arrangement,
    ) -> Result<SongList, CoreError> {
        let (accounts, library, signed) = self.shelved(&provider)?;
        self.run(aside(move || {
            let listing =
                library.listing(&provider, signed.as_ref(), LibraryPart::Songs, |lists| {
                    &lists.songs
                })?;
            let likes = listing.favorites.as_ref().map(|songs| song_likes(songs));
            let context = SongContext {
                arrival: listing.arrival,
                likes: likes.as_ref(),
            };
            let rows = picked(
                &listing.rows,
                arrange::songs(&listing.rows, &wanted, &context),
            );
            let choices = arrange::song_choices(&listing.rows, &context);
            let headings = arrange::song_headings(&rows, &wanted);
            let rows = accounts.copier(&provider).tracks(&rows);
            Ok(SongList {
                rows,
                headings,
                state: state(&listing, choices),
            })
        }))
        .await
    }

    /// The favorite songs, which a streaming service's library is made of and a catalog holds
    /// beside its own.
    pub async fn favorite_songs(
        &self,
        provider: String,
        wanted: Arrangement,
    ) -> Result<SongList, CoreError> {
        let (accounts, library, signed) = self.shelved(&provider)?;
        let shelf = library.shelf(&provider, signed.as_ref());
        if !shelf.held().shape.is_catalog() {
            return self.library_songs(provider, wanted).await;
        }
        self.run(aside(move || {
            let (songs, arrival, loading) = {
                let held = shelf.held();
                (
                    held.starred.songs.clone(),
                    held.arrival,
                    held.starring.contains(&LibraryPart::Songs),
                )
            };
            let context = SongContext {
                arrival,
                likes: None,
            };
            let rows = picked(&songs, arrange::songs(&songs, &wanted, &context));
            let choices = arrange::song_choices(&songs, &context);
            let headings = arrange::song_headings(&rows, &wanted);
            let rows = accounts.copier(&provider).tracks(&rows);
            let state = ListState {
                total: songs.len() as u32,
                loading,
                catalog: true,
                choices,
            };
            Ok(SongList {
                rows,
                headings,
                state,
            })
        }))
        .await
    }

    pub async fn library_albums(
        &self,
        provider: String,
        wanted: Arrangement,
    ) -> Result<AlbumList, CoreError> {
        let (accounts, library, signed) = self.shelved(&provider)?;
        self.run(aside(move || {
            let listing =
                library.listing(&provider, signed.as_ref(), LibraryPart::Albums, |lists| {
                    &lists.albums
                })?;
            let likes: Option<Likes<ItemId>> = listing.favorites.as_ref().map(|albums| {
                albums
                    .iter()
                    .map(|album| (album.id.clone(), album.added_at))
                    .collect()
            });
            let rows = picked(
                &listing.rows,
                arrange::albums(&listing.rows, &wanted, likes.as_ref()),
            );
            let choices = arrange::album_choices(&listing.rows, likes.as_ref());
            let headings = arrange::album_headings(&rows, &wanted);
            let rows = accounts.copier(&provider).albums(&rows);
            Ok(AlbumList {
                rows,
                headings,
                state: state(&listing, choices),
            })
        }))
        .await
    }

    pub async fn library_artists(
        &self,
        provider: String,
        wanted: Arrangement,
    ) -> Result<ArtistList, CoreError> {
        let (accounts, library, signed) = self.shelved(&provider)?;
        self.run(aside(move || {
            let listing =
                library.listing(&provider, signed.as_ref(), LibraryPart::Artists, |lists| {
                    &lists.artists
                })?;
            let likes: Option<Likes<ItemId>> = listing.favorites.as_ref().map(|artists| {
                artists
                    .iter()
                    .map(|artist| (artist.id.clone(), artist.added_at))
                    .collect()
            });
            let rows = picked(
                &listing.rows,
                arrange::artists(&listing.rows, &wanted, likes.as_ref()),
            );
            let choices = arrange::artist_choices(&listing.rows, likes.as_ref());
            let headings = arrange::artist_headings(&rows, &wanted);
            let rows = accounts.copier(&provider).artists(&rows);
            Ok(ArtistList {
                rows,
                headings,
                state: state(&listing, choices),
            })
        }))
        .await
    }

    /// The top level of the playlists: the folders and the playlists that sit in none.
    pub async fn library_playlists(
        &self,
        provider: String,
        wanted: Arrangement,
    ) -> Result<PlaylistList, CoreError> {
        let (accounts, library, signed) = self.shelved(&provider)?;
        self.run(aside(move || {
            let listing = library.listing(
                &provider,
                signed.as_ref(),
                LibraryPart::Playlists,
                |lists| &lists.playlists,
            )?;
            let outline = library.outline(&provider, signed.as_ref());
            let rows = outline.top(&listing.rows, &wanted, &accounts.copier(&provider));
            let mut state = state(&listing, arrange::playlist_choices(&listing.rows));
            state.total += outline.len() as u32;
            Ok(PlaylistList { rows, state })
        }))
        .await
    }

    /// What sits directly in a folder of playlists, folders first. Nothing when the folder is no
    /// longer in the library.
    pub async fn folder_playlists(
        &self,
        provider: String,
        id: String,
    ) -> Result<Option<Vec<PlaylistRow>>, CoreError> {
        let (accounts, library, signed) = self.shelved(&provider)?;
        self.run(aside(move || {
            let listing = library.listing(
                &provider,
                signed.as_ref(),
                LibraryPart::Playlists,
                |lists| &lists.playlists,
            )?;
            let outline = library.outline(&provider, signed.as_ref());
            Ok(outline.inside(&id, &listing.rows, &accounts.copier(&provider)))
        }))
        .await
    }

    /// The liked songs, whose ids a heart on a row checks. They are what the last launch kept, or
    /// with `fresh` what the provider says now, which takes as long as its list does.
    #[uniffi::method(default(fresh = true))]
    pub async fn liked_tracks(
        &self,
        provider: String,
        fresh: bool,
    ) -> Result<Vec<crate::Track>, CoreError> {
        self.accounts.opened(&provider).await;
        let (accounts, library, signed) = self.shelved(&provider)?;
        self.run(async move {
            let songs = library.likes(&provider, signed.as_ref(), fresh).await?;
            Ok(accounts.copier(&provider).tracks(&songs))
        })
        .await
    }

    /// Everything saved besides songs, from the last launch or `fresh` from the provider. A kind
    /// that fails to load comes back as it was, or is left out when nothing of it is known.
    #[uniffi::method(default(fresh = true))]
    pub async fn saved_ids(&self, provider: String, fresh: bool) -> Result<SavedIds, CoreError> {
        self.accounts.opened(&provider).await;
        let (accounts, library, signed) = self.shelved(&provider)?;
        self.run(async move {
            let shelf = library.begun(&provider, signed.as_ref()).await;
            let parts = [
                LibraryPart::Albums,
                LibraryPart::Artists,
                LibraryPart::Playlists,
            ];
            shelf
                .until(|rows| {
                    parts.iter().all(|part| rows.favored(*part)) || (!fresh && rows.primed)
                })
                .await;
            let (
                Lists {
                    albums, artists, ..
                },
                playlists,
                unread,
            ) = {
                let held = shelf.held();
                (
                    held.favorites().clone(),
                    held.lists.playlists.clone(),
                    parts.map(|part| held.unread(part)),
                )
            };
            // A part that failed and has nothing kept says nothing about what is saved.
            let read = [
                !albums.is_empty() || !unread[0],
                !artists.is_empty() || !unread[1],
                !playlists.is_empty() || !unread[2],
            ];
            let copier = accounts.copier(&provider);
            let ids = |id: &ItemId| id.as_str().to_owned();
            Ok(SavedIds {
                albums: read[0].then(|| albums.iter().map(|album| ids(&album.id)).collect()),
                artists: read[1].then(|| artists.iter().map(|artist| ids(&artist.id)).collect()),
                playlists: read[2].then(|| copier.playlists(&playlists)),
            })
        })
        .await
    }

    /// Keeps an album, playlist or artist in the library or drops it, and the lists with it.
    pub async fn set_saved(
        &self,
        provider: String,
        kind: SavedKind,
        id: String,
        saved: bool,
    ) -> Result<(), CoreError> {
        let (accounts, library, signed) = self.reader(&provider).await?;
        let (releases, profiles) = (self.pages.releases.clone(), self.pages.profiles.clone());
        self.run(async move {
            let api = &signed.api;
            let _turn = match kind {
                SavedKind::Artist => Some(profiles.turn().await),
                SavedKind::Album | SavedKind::Playlist => None,
            };
            match (kind, saved) {
                (SavedKind::Album, _) => api.set_album_saved(&id, saved).await?,
                (SavedKind::Artist, _) => api.set_artist_saved(&id, saved).await?,
                (SavedKind::Playlist, true) => api.add_playlist_to_library(&id).await?,
                (SavedKind::Playlist, false) => api.remove_playlist_from_library(&id).await?,
            }
            if !accounts.holds(&provider, &signed) {
                return Ok(());
            }
            if kind == SavedKind::Artist {
                profiles.artist_followed(&provider, &id, saved);
            }
            if let Err(error) = library.follow(&provider, &signed, kind, &id, saved).await {
                // The change is made, and the next refresh lists it.
                log::warn!("library: cannot read what was saved: {error:#}");
            }
            if kind == SavedKind::Artist {
                let artist = library.favorite_artist(&provider, &signed, &id);
                releases.follow(&provider, &signed, &id, artist.filter(|_| saved));
            }
            Ok(())
        })
        .await
    }

    pub async fn set_track_liked(
        &self,
        provider: String,
        id: String,
        liked: bool,
    ) -> Result<(), CoreError> {
        let (accounts, library, signed) = self.reader(&provider).await?;
        let downloads = self.downloads.clone();
        self.run(async move {
            signed.api.set_track_saved(&id, liked).await?;
            downloads.touched(&provider);
            let known = accounts.pooled(&provider, std::slice::from_ref(&id)).pop();
            let track = known.map(|track| Track {
                added_at: Some(now()),
                ..track
            });
            if !liked || track.is_some() {
                library.like(
                    &provider,
                    &signed,
                    &TrackId::from(id.as_str()),
                    track.filter(|_| liked),
                );
            }
            Ok(())
        })
        .await
    }

    /// The positions of the songs an in-page search finds among `ids`, by name, artist or album.
    pub fn find_songs(&self, provider: String, ids: Vec<String>, query: String) -> Vec<u32> {
        let known = self.accounts.known_tracks(&provider, &ids);
        arrange::find_songs(known.iter().map(Option::as_deref), &query)
    }
}
