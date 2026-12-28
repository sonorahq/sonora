//! The pages that were opened last, as far as they are read, so one that is opened again is there
//! at once. A long playlist comes a page at a time, and so do the releases of an artist on some
//! services. A whole playlist is kept on the disk too, for the next launch.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result, ensure};
use archive::catalog::{CatalogCache, CatalogSource};
use logic::discography::{Discography, ReleaseFilter};
use music::features::PlaylistArrival;
use music::{
    Album, AlbumCatalogue, Arrival, MusicApi, Playlist, PlaylistDetail, SavedArtist, Track,
};

use crate::arrange::{self, Arrangement, SongContext};
use crate::borrowed;
use crate::catalogue::kept;
use crate::covers::Covers;
use crate::downloads::Downloads;
use crate::library::{ListState, SongList};
use crate::models::{Album as AlbumCard, KeptPlaylist};
use crate::session::{Accounts, Signed};
use crate::shelved::{Moment, Playlists};
use crate::{CoreError, Sonora};

/// How many opened pages of each kind are held.
const HELD: usize = 12;
/// How long something read stands in for reading it again. A phone can hold one session for days.
const FRESH: Duration = Duration::from_secs(60 * 60);
/// How many albums and artists the pages know the company of.
const BESIDE: usize = 48;
/// How long the lists of an artist's releases wait for the songs of one of them.
const PATIENCE: Duration = Duration::from_secs(8);
/// The longest playlist whose songs are handed over while the app waits.
const AT_ONCE: usize = 300;

/// Something a session read, which another session has no use for.
pub(crate) struct Read<T> {
    session: Weak<Signed>,
    at: SystemTime,
    pub value: T,
}

impl<T> Read<T> {
    pub fn new(signed: &Arc<Signed>, value: T) -> Self {
        Self {
            session: Arc::downgrade(signed),
            at: SystemTime::now(),
            value,
        }
    }

    /// Whether `signed` read it, and not too long ago. The clock on the wall counts, since the
    /// others stand still while a phone sleeps.
    pub fn stands(&self, signed: &Arc<Signed>) -> bool {
        self.session.as_ptr() == Arc::as_ptr(signed)
            && self.at.elapsed().is_ok_and(|age| age < FRESH)
    }
}

/// Up to `HELD` things by account and id, the one used last at the back.
pub(crate) struct Rows<T>(VecDeque<(String, String, T)>);

impl<T> Default for Rows<T> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<T> Rows<T> {
    pub fn take(&mut self, slug: &str, id: &str) -> Option<T> {
        let at = self
            .0
            .iter()
            .position(|(owner, own, _)| owner == slug && own == id)?;
        self.0.remove(at).map(|(_, _, kept)| kept)
    }

    pub fn put(&mut self, slug: &str, id: &str, kept: T) {
        self.take(slug, id);
        self.0.push_back((slug.to_owned(), id.to_owned(), kept));
        while self.0.len() > HELD {
            self.0.pop_front();
        }
    }

    pub fn look(&self, slug: &str, id: &str) -> Option<&T> {
        self.0
            .iter()
            .find(|(owner, own, _)| owner == slug && own == id)
            .map(|(_, _, kept)| kept)
    }

    pub fn forget(&mut self, slug: &str) {
        self.0.retain(|(owner, _, _)| owner != slug);
    }
}

/// `Rows` that several calls share.
pub(crate) struct Recent<T>(Mutex<Rows<T>>);

impl<T> Default for Recent<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T> Recent<T> {
    fn held(&self) -> MutexGuard<'_, Rows<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn take(&self, slug: &str, id: &str) -> Option<T> {
        self.held().take(slug, id)
    }

    pub fn put(&self, slug: &str, id: &str, kept: T) {
        self.held().put(slug, id, kept);
    }

    pub fn forget(&self, slug: &str) {
        self.held().forget(slug);
    }

    /// Puts what `change` makes of the thing kept under `id`, if there is one, in its place.
    pub fn change(&self, slug: &str, id: &str, change: impl FnOnce(Option<T>) -> T) {
        let mut held = self.held();
        let kept = held.take(slug, id);
        held.put(slug, id, change(kept));
    }

    /// Runs `change` over everything kept of an account.
    pub fn each(&self, slug: &str, change: impl FnMut(&mut T)) {
        let mut held = self.held();
        let own = held.0.iter_mut().filter(|(owner, _, _)| owner == slug);
        own.map(|(_, _, kept)| kept).for_each(change);
    }

    /// What `look` finds in the thing kept under `id`.
    pub fn look<R>(&self, slug: &str, id: &str, look: impl FnOnce(&T) -> R) -> Option<R> {
        self.held().look(slug, id).map(look)
    }
}

/// The albums and artists one session read.
pub(crate) struct Catalog {
    api: Arc<dyn MusicApi>,
    pub pages: CatalogSource,
    /// What follows an album. Services answer it for an artist, so it is kept by both.
    beside: CatalogCache<AlbumCatalogue>,
    /// Who is like an artist, as the album their page asked by told.
    similar: CatalogCache<Vec<SavedArtist>>,
}

impl Catalog {
    fn new(signed: &Signed) -> Self {
        Self {
            api: signed.api.clone(),
            pages: CatalogSource::new(signed.api.clone(), &signed.features),
            beside: CatalogCache::new(BESIDE),
            similar: CatalogCache::new(BESIDE),
        }
    }

    pub async fn beside(&self, album: &str, artist: Option<&str>) -> Result<Arc<AlbumCatalogue>> {
        let read = self.api.album_catalogue(album, artist);
        self.beside.load(&Self::key(album, artist), read).await
    }

    pub fn peek_beside(&self, album: &str, artist: Option<&str>) -> Option<Arc<AlbumCatalogue>> {
        self.beside.peek(&Self::key(album, artist))
    }

    /// Who is like `artist`, asked by one of their albums where there is one.
    pub async fn similar(
        &self,
        artist: &str,
        album: Option<&str>,
    ) -> Result<Arc<Vec<SavedArtist>>> {
        let Some(album) = album else {
            return Ok(Arc::default());
        };
        let read = async { Ok(self.beside(album, Some(artist)).await?.similar.clone()) };
        self.similar.load(artist, read).await
    }

    pub fn peek_similar(&self, artist: &str) -> Option<Arc<Vec<SavedArtist>>> {
        self.similar.peek(artist)
    }

    fn key(album: &str, artist: Option<&str>) -> String {
        format!("{album}\n{}", artist.unwrap_or_default())
    }
}

pub(crate) struct Opened {
    playlists: Playlists,
    releases: Recent<Read<Arc<Releases>>>,
    /// The albums and artists each account read, by its slug.
    catalogs: Mutex<HashMap<String, Read<Arc<Catalog>>>>,
}

/// An artist's releases as far as they are read.
pub(crate) struct Releases {
    known: Mutex<Discography>,
    /// Whether the discography could not be read, so only what the overview named is here.
    partial: bool,
    /// Whether a read broke off. A page that is open keeps what there is, and the next one that is
    /// opened starts over.
    broken: AtomicBool,
    /// Whether the service hands singles out by the page.
    paged: bool,
    /// The pages of singles nobody has read yet, on a service that hands them out that way. Whoever
    /// reads on holds them, so two calls never read the same thing.
    pages: tokio::sync::Mutex<Option<music::Pages<Album>>>,
}

impl Releases {
    pub fn new(albums: Vec<Album>, partial: bool, pages: Option<music::Pages<Album>>) -> Self {
        Self {
            known: Mutex::new(Discography::new(albums, pages.is_some())),
            partial,
            broken: AtomicBool::new(false),
            paged: pages.is_some(),
            pages: tokio::sync::Mutex::new(pages),
        }
    }

    pub fn known(&self) -> MutexGuard<'_, Discography> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn broke(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    fn page(&self, accounts: &Accounts, slug: &str) -> ReleasePage {
        let known = self.known();
        let lists = ReleaseFilter::EVERY.into_iter();
        ReleasePage {
            albums: accounts.copier(slug).albums(known.albums()),
            settled: known.settled() as u32,
            more: known.has_more(),
            lists: lists
                .filter(|&filter| known.offers(filter))
                .map(|filter| {
                    let listed = known.list(filter);
                    DiscographyList {
                        kind: filter.into(),
                        seats: listed.seats.into_iter().map(|seat| seat as u32).collect(),
                        whole: listed.whole,
                    }
                })
                .collect(),
        }
    }

    /// Reads the next page of singles in among the others. After a failure there are no more.
    async fn turn(&self, pages: &mut Option<music::Pages<Album>>) -> Result<()> {
        let page = match pages.as_mut() {
            Some(pages) => pages.recv().await.transpose(),
            None => Ok(None),
        };
        let (page, outcome) = match page {
            Ok(page) => (page.map(|page| page.items), Ok(())),
            Err(error) => {
                self.broken.store(true, Ordering::Relaxed);
                (None, Err(error))
            }
        };
        if page.is_none() {
            *pages = None;
        }
        self.known().admit(page);
        outcome
    }

    /// Reads until the list shows more than it does now, or all of it is there: first the songs of
    /// releases that may have taken in a single, then the next page. Once a release takes too long
    /// it reads no more songs, so a slow service does not hold the list back.
    pub async fn read_on(&self, catalog: &Catalog, filter: ReleaseFilter) {
        let before = self.known().list(filter).seats.len();
        let mut pages = self.pages.lock().await;
        loop {
            let listed = self.known().list(filter);
            if listed.whole || listed.seats.len() > before {
                return;
            }
            let wanted = match filter {
                ReleaseFilter::All => self.known().wanted(),
                _ => None,
            };
            let Some(id) = wanted else {
                if let Err(error) = self.turn(&mut pages).await {
                    log::warn!("artist: cannot read more releases: {error:#}");
                }
                continue;
            };
            let read = tokio::time::timeout(PATIENCE, catalog.pages.album(id.as_str()));
            let Ok(detail) = read.await else {
                log::warn!("artist: the songs of a release took too long");
                self.broken.store(true, Ordering::Relaxed);
                self.known().give_up();
                continue;
            };
            let detail =
                detail.inspect_err(|error| log::warn!("artist: no songs of a release: {error:#}"));
            let tracks = detail.as_ref().map_or(&[][..], |detail| &detail.tracks);
            self.known().read(&id, tracks);
        }
    }
}

impl Opened {
    pub fn new(cache: storage::Cache, covers: Arc<Covers>) -> Self {
        Self {
            playlists: Playlists::new(cache, covers),
            releases: Recent::default(),
            catalogs: Mutex::default(),
        }
    }

    /// Drops what is held of an account. What is still being read for it is not held any more.
    pub fn forget(&self, slug: &str) {
        self.playlists.forget(slug);
        self.releases.forget(slug);
        self.catalogs().remove(slug);
    }

    fn catalogs(&self) -> MutexGuard<'_, HashMap<String, Read<Arc<Catalog>>>> {
        self.catalogs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The albums and artists of `signed`, which reads each once and has it at hand from then on. It
    /// starts empty with every session and again after `FRESH`.
    pub fn catalog(&self, slug: &str, signed: &Arc<Signed>) -> Arc<Catalog> {
        let mut catalogs = self.catalogs();
        if let Some(read) = catalogs.get(slug)
            && read.stands(signed)
        {
            return read.value.clone();
        }
        let made = Arc::new(Catalog::new(signed));
        catalogs.insert(slug.to_owned(), Read::new(signed, made.clone()));
        made
    }

    fn held_releases(&self, slug: &str, signed: &Arc<Signed>, id: &str) -> Option<Arc<Releases>> {
        self.releases.look(slug, id, |read| {
            read.stands(signed).then(|| read.value.clone())
        })?
    }

    /// Drops the releases of an artist where a read broke off, for a page that is being opened.
    fn drop_broken(&self, slug: &str, id: &str) {
        let mut held = self.releases.held();
        if held.look(slug, id).is_some_and(|read| read.value.broke()) {
            held.take(slug, id);
        }
    }

    /// The releases of an artist as far as `signed` read them, for a page that is being opened.
    pub fn releases(
        &self,
        accounts: &Accounts,
        slug: &str,
        signed: &Arc<Signed>,
        id: &str,
    ) -> Option<ReleasePage> {
        self.drop_broken(slug, id);
        let held = self.held_releases(slug, signed, id)?;
        Some(held.page(accounts, slug))
    }

    /// The releases of an artist, which start with the discography the page read before, or with
    /// what its overview named where there is none. `reads` says whether to ask for a discography
    /// that is not at hand.
    async fn all_releases(
        &self,
        slug: &str,
        signed: &Arc<Signed>,
        id: &str,
        reads: bool,
    ) -> Result<Arc<Releases>> {
        let catalog = self.catalog(slug, signed);
        let held = || {
            let held = self.held_releases(slug, signed, id)?;
            let outdated = held.partial && catalog.pages.peek_artist_catalogue(id).is_some();
            (!outdated).then_some(held)
        };
        if let Some(held) = held() {
            return Ok(held);
        }
        let mut whole = catalog.pages.peek_artist_catalogue(id);
        if whole.is_none() && reads {
            // Nobody reads the batches, since the lists stand only over the whole discography.
            let (preview, _) = tokio::sync::mpsc::channel(1);
            let read = catalog.pages.artist_catalogue(id, &[], preview).await;
            whole = read
                .inspect_err(|error| log::warn!("artist: no discography: {error:#}"))
                .ok();
        }
        let partial = whole.is_none();
        let mut albums = whole.map_or_else(Vec::new, |whole| whole.albums.clone());
        if albums.is_empty() {
            albums = catalog.pages.artist(id).await?.albums.clone();
        }
        let pages = signed.api.artist_releases(id).await?;
        if let Some(held) = held() {
            return Ok(held);
        }
        let releases = Arc::new(Releases::new(albums, partial, pages));
        self.releases
            .put(slug, id, Read::new(signed, releases.clone()));
        Ok(releases)
    }

    /// Opens the releases of an artist whose discography was just asked for, for the page to show.
    pub async fn open_releases(
        &self,
        accounts: &Accounts,
        slug: &str,
        signed: &Arc<Signed>,
        id: &str,
    ) -> Result<ReleasePage> {
        self.drop_broken(slug, id);
        let releases = self.all_releases(slug, signed, id, false).await?;
        Ok(releases.page(accounts, slug))
    }

    /// Holds the playlist the disk kept from its last whole read, unless it is held already, and
    /// says whether it is held now.
    pub async fn recall(&self, accounts: &Accounts, slug: &str, id: &str) -> Result<bool> {
        let since = self.playlists.moment(slug);
        if self.held(slug, id).is_none()
            && let Some(detail) = self.playlists.stored(slug, id).await?
            && self.playlists.put_copy(slug, id, &Arc::new(detail), since)
        {
            accounts.set_partial(slug, id, false);
        }
        Ok(self.held(slug, id).is_some())
    }

    /// Reads a whole playlist anew behind the copy of it that is held, and puts it in the place of
    /// that. A playlist that was changed meanwhile stays as the change left it.
    pub async fn renew(
        &self,
        accounts: &Accounts,
        slug: &str,
        signed: &Signed,
        id: &str,
    ) -> Result<()> {
        let Some(before) = self.held(slug, id) else {
            return Ok(());
        };
        let mut detail = Self::head(signed, id).await?;
        while let Some(next) = detail.continuation.take() {
            let (tracks, after) = signed.api.playlist_continuation(&next).await?;
            detail.tracks.extend(tracks);
            // A page that points at itself would be read for ever.
            detail.continuation = after.filter(|after| *after != next);
        }
        ensure!(
            !detail.tracks.is_empty() || detail.playlist.track_count == 0,
            "the service listed no songs of a playlist that has some"
        );
        let count = detail.tracks.len() as u32;
        detail.playlist.track_count = detail.playlist.track_count.max(count);
        let detail = Arc::new(detail);
        if self.playlists.replace(slug, id, &before, &detail) {
            accounts.set_partial(slug, id, false);
        }
        Ok(())
    }

    /// Drops a playlist, whose next look reads it anew.
    pub fn forget_playlist(&self, slug: &str, id: &str) {
        self.playlists.drop(slug, id);
    }

    /// Changes what is held of a playlist's own description.
    pub fn amend(&self, slug: &str, id: &str, amend: impl FnOnce(&mut Playlist)) {
        self.playlists
            .amend(slug, id, false, |detail| amend(&mut detail.playlist));
    }

    /// Changes the songs held of a playlist and answers how many there are now. One that is not
    /// read to its end is dropped, since the place its next page starts at has moved.
    pub fn amend_songs(
        &self,
        slug: &str,
        id: &str,
        amend: impl FnOnce(&mut Vec<Track>),
    ) -> Option<usize> {
        let changed = self.playlists.amend(slug, id, true, |detail| {
            amend(&mut detail.tracks);
            detail.playlist.track_count = detail.tracks.len() as u32;
        });
        changed.map(|detail| detail.tracks.len())
    }

    /// Holds a playlist as far as a read that began at `since` got. The accounts know whether that is
    /// all of it, since playing one of which a part is missing reads the rest.
    fn hold(
        &self,
        accounts: &Accounts,
        slug: &str,
        id: &str,
        detail: PlaylistDetail,
        since: Moment,
    ) -> Arc<PlaylistDetail> {
        let detail = Arc::new(detail);
        if self.playlists.put(slug, id, &detail, since) {
            accounts.set_partial(slug, id, detail.continuation.is_some());
        }
        detail
    }

    /// Holds the downloaded copy of a playlist, which is all of it, and answers what is held then.
    pub fn downloaded(
        &self,
        accounts: &Accounts,
        downloads: &Downloads,
        slug: &str,
        id: &str,
    ) -> Option<Arc<PlaylistDetail>> {
        let since = self.playlists.moment(slug);
        let copy = Arc::new(downloads.playlist(slug, id)?);
        // A part of the playlist that was read before is less than the copy.
        let part = self
            .held(slug, id)
            .filter(|detail| detail.continuation.is_some());
        let held = match part {
            Some(part) => self.playlists.replace(slug, id, &part, &copy),
            None => self.playlists.put_copy(slug, id, &copy, since),
        };
        if held {
            accounts.set_partial(slug, id, false);
        }
        Some(self.held(slug, id).unwrap_or(copy))
    }

    /// What is held of a playlist, however much that is.
    fn held(&self, slug: &str, id: &str) -> Option<Arc<PlaylistDetail>> {
        self.playlists.get(slug, id)
    }

    /// The first page of a playlist, with a cover of its songs where it has none.
    async fn head(signed: &Signed, id: &str) -> Result<PlaylistDetail> {
        let mut detail = signed.api.playlist(id).await?;
        if detail.playlist.cover.is_none() {
            let song = detail
                .tracks
                .iter()
                .find_map(|track| track.cover.as_deref());
            detail.playlist.cover =
                song.map(|cover| borrowed::large(&*signed.api, cover.to_owned()));
        }
        Ok(detail)
    }

    /// Reads the head of a playlist anew and holds it.
    pub async fn playlist(
        &self,
        accounts: &Accounts,
        slug: &str,
        signed: &Signed,
        id: &str,
    ) -> Result<Arc<PlaylistDetail>> {
        let since = self.playlists.moment(slug);
        let detail = Self::head(signed, id).await?;
        Ok(self.hold(accounts, slug, id, detail, since))
    }

    pub async fn known(
        &self,
        accounts: &Accounts,
        slug: &str,
        signed: &Signed,
        id: &str,
    ) -> Result<Arc<PlaylistDetail>> {
        match self.playlists.get(slug, id) {
            Some(detail) => Ok(detail),
            None => self.playlist(accounts, slug, signed, id).await,
        }
    }

    /// Reads a playlist to its end from wherever the last read stopped. Every page is held as it
    /// lands, so a read that fails goes on from there the next time. A playlist that is changed
    /// meanwhile is read on from what is held of it then.
    pub async fn finish(
        &self,
        accounts: &Accounts,
        slug: &str,
        signed: &Signed,
        id: &str,
    ) -> Result<Arc<PlaylistDetail>> {
        let since = self.playlists.moment(slug);
        let mut detail = self.known(accounts, slug, signed, id).await?;
        while let Some(next) = detail.continuation.clone() {
            let (tracks, after) = signed.api.playlist_continuation(&next).await?;
            let mut grown = PlaylistDetail::clone(&detail);
            grown.tracks.extend(tracks);
            // A page that points at itself would be read for ever.
            grown.continuation = after.filter(|after| *after != next);
            grown.playlist.track_count = grown.playlist.track_count.max(grown.tracks.len() as u32);
            let grown = Arc::new(grown);
            if self.playlists.replace(slug, id, &detail, &grown) {
                accounts.set_partial(slug, id, grown.continuation.is_some());
                detail = grown;
            } else {
                ensure!(self.playlists.stays(slug, since), "the account is gone");
                detail = self.known(accounts, slug, signed, id).await?;
            }
        }
        Ok(detail)
    }
}

/// The lists an artist's page offers its releases in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DiscographyKind {
    All,
    Singles,
    Albums,
    Eps,
}

impl From<ReleaseFilter> for DiscographyKind {
    fn from(filter: ReleaseFilter) -> Self {
        match filter {
            ReleaseFilter::All => Self::All,
            ReleaseFilter::Singles => Self::Singles,
            ReleaseFilter::Albums => Self::Albums,
            ReleaseFilter::Eps => Self::Eps,
        }
    }
}

impl From<DiscographyKind> for ReleaseFilter {
    fn from(kind: DiscographyKind) -> Self {
        match kind {
            DiscographyKind::All => Self::All,
            DiscographyKind::Singles => Self::Singles,
            DiscographyKind::Albums => Self::Albums,
            DiscographyKind::Eps => Self::Eps,
        }
    }
}

/// What one list of an artist's page shows of the releases read so far.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct DiscographyList {
    pub kind: DiscographyKind,
    /// The places of its releases in `ReleasePage::albums`, newest first. Later pages only add
    /// to the end of the list.
    pub seats: Vec<u32>,
    /// Whether that is all of it. `grow_releases` adds the rest.
    pub whole: bool,
}

/// An artist's releases as far as they are read.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct ReleasePage {
    /// Every release read so far, newest first.
    pub albums: Vec<AlbumCard>,
    /// The lists that have a release to show or may still get one. An album is in them
    /// once, and the list of everything has no singles that only gave out songs of a later album.
    pub lists: Vec<DiscographyList>,
    /// How many of them from the top no later page moves, which is what a list with singles in it
    /// shows while there may be more.
    pub settled: u32,
    /// Whether the service may have more of them.
    pub more: bool,
}

/// Which end of its playlists a service adds to, where their songs carry no dates.
pub(crate) fn arrival(signed: &Signed) -> Option<Arrival> {
    signed
        .features
        .get::<PlaylistArrival>()
        .map(|arrival| arrival.0)
}

/// The rows of a playlist in the order and with the filters chosen for it.
pub(crate) fn arranged(
    detail: &PlaylistDetail,
    arrival: Option<Arrival>,
    wanted: &Arrangement,
) -> (Vec<Track>, ListState) {
    // Only a playlist the listener fills by hand comes in the order its songs were added.
    let arrival = arrival.filter(|_| detail.playlist.takes_tracks());
    let context = SongContext {
        arrival,
        likes: None,
    };
    let rows = arrange::songs(&detail.tracks, wanted, &context);
    let state = ListState {
        total: detail.tracks.len() as u32,
        loading: detail.continuation.is_some(),
        catalog: false,
        choices: arrange::song_choices(&detail.tracks, &context),
    };
    (
        rows.into_iter()
            .map(|row| detail.tracks[row].clone())
            .collect(),
        state,
    )
}

impl Sonora {
    /// The rows of a playlist as the app takes them. It sorts, which takes a while for a long one.
    fn song_list(
        accounts: &Accounts,
        downloads: &Downloads,
        slug: &str,
        id: &str,
        detail: &PlaylistDetail,
        wanted: &Arrangement,
    ) -> SongList {
        let arrival = match accounts.signed(slug) {
            Ok(signed) => arrival(&signed),
            Err(_) => downloads.arrival(slug, id),
        };
        let (rows, state) = arranged(detail, arrival, wanted);
        SongList {
            rows: accounts.copier(slug).tracks(&rows),
            headings: Vec::new(),
            state,
        }
    }
}

#[uniffi::export]
impl Sonora {
    /// A playlist whose page was opened before, or nothing. It asks nobody, so a page can call it
    /// before it draws. `renew_playlist` brings it up to date behind that.
    pub fn kept_playlist(
        &self,
        provider: String,
        id: String,
        wanted: Arrangement,
    ) -> Option<KeptPlaylist> {
        let detail = self.pages.opened.held(&provider, &id)?;
        let (accounts, downloads) = (&self.accounts, &self.downloads);
        let songs = (detail.tracks.len() <= AT_ONCE)
            .then(|| Self::song_list(accounts, downloads, &provider, &id, &detail, &wanted));
        Some(KeptPlaylist {
            playlist: accounts.copier(&provider).playlist(&detail.playlist),
            songs,
        })
    }

    /// Looks for a playlist that no page has opened since the launch among those kept on the
    /// disk, and says whether `kept_playlist` has it now. Without a network the downloaded copy goes
    /// first.
    pub async fn recall_playlist(&self, provider: String, id: String) -> Result<bool, CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        let (downloads, reachable) = (self.downloads.clone(), self.network.reachable());
        self.run(async move {
            let offline = !reachable && opened.held(&provider, &id).is_none();
            if offline
                && opened
                    .downloaded(&accounts, &downloads, &provider, &id)
                    .is_some()
            {
                return Ok(true);
            }
            opened.recall(&accounts, &provider, &id).await
        })
        .await
    }

    /// Reads a playlist its page already shows anew, to its last song. `playlist_rows` has the new
    /// rows once it returns, and the old ones when it fails.
    pub async fn renew_playlist(&self, provider: String, id: String) -> Result<(), CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            opened.renew(&accounts, &provider, &signed, &id).await
        })
        .await
    }

    /// The songs of a playlist opened before, as far as they are read, sorted and filtered. Only the
    /// lists of the library have headings.
    pub async fn playlist_rows(
        &self,
        provider: String,
        id: String,
        wanted: Arrangement,
    ) -> Result<SongList, CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        let downloads = self.downloads.clone();
        self.run(async move {
            let detail = match opened.held(&provider, &id) {
                Some(detail) => detail,
                None => {
                    let fresh = async {
                        opened
                            .playlist(
                                &accounts,
                                &provider,
                                &*accounts.arrived(&provider).await?,
                                &id,
                            )
                            .await
                    };
                    kept(&accounts, &provider, fresh, || {
                        opened.downloaded(&accounts, &downloads, &provider, &id)
                    })
                    .await?
                }
            };
            tokio::task::spawn_blocking(move || {
                Self::song_list(&accounts, &downloads, &provider, &id, &detail, &wanted)
            })
            .await
            .context("cut short")
        })
        .await
    }

    /// Reads the rest of a long playlist and returns once its last song is in. One that failed on
    /// the way goes on from there when it is asked again.
    pub async fn finish_playlist(&self, provider: String, id: String) -> Result<(), CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        let downloads = self.downloads.clone();
        self.run(async move {
            if opened
                .held(&provider, &id)
                .is_some_and(|detail| detail.continuation.is_none())
            {
                return Ok(());
            }
            let fresh = async {
                opened
                    .finish(
                        &accounts,
                        &provider,
                        &*accounts.arrived(&provider).await?,
                        &id,
                    )
                    .await
            };
            kept(&accounts, &provider, fresh, || {
                opened.downloaded(&accounts, &downloads, &provider, &id)
            })
            .await
            .map(drop)
        })
        .await
    }

    /// Reads the next releases of an artist whose service hands them out a page at a time in among
    /// the others. `first` starts from the top, where the ones read a short while ago are at hand.
    /// The answer is empty where the service hands out nothing by the page.
    pub async fn artist_releases(
        &self,
        provider: String,
        id: String,
        first: bool,
    ) -> Result<ReleasePage, CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        let signed = accounts.arrived(&provider).await?;
        self.run(async move {
            if first {
                opened.drop_broken(&provider, &id);
            }
            let releases = opened.all_releases(&provider, &signed, &id, true).await?;
            if !releases.paged {
                return Ok(ReleasePage::default());
            }
            let mut pages = releases.pages.lock().await;
            let begun = releases.known().settled() > 0;
            if !(first && begun) {
                releases.turn(&mut pages).await?;
            }
            Ok(releases.page(&accounts, &provider))
        })
        .await
    }

    /// Reads on until the list `kind` of an artist's releases shows more than before or is whole.
    /// It reads the songs of a release, which tell whether a single came out ahead of it, or the
    /// next page where the service hands singles out that way.
    pub async fn grow_releases(
        &self,
        provider: String,
        id: String,
        kind: DiscographyKind,
    ) -> Result<ReleasePage, CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        let signed = accounts.arrived(&provider).await?;
        self.run(async move {
            let releases = opened.all_releases(&provider, &signed, &id, true).await?;
            let catalog = opened.catalog(&provider, &signed);
            releases.read_on(&catalog, kind.into()).await;
            Ok(releases.page(&accounts, &provider))
        })
        .await
    }
}
