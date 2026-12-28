use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use futures::StreamExt as _;
use moka::{future::Cache, policy::EvictionPolicy, sync::Cache as SyncCache};
use music::Features;
use music::features::SongPages;
use music::{
    Album, AlbumCatalogue, AlbumDetail, Artist, ArtistCatalogue, ArtistProfile, Credit,
    GenreDetail, ItemId, MediaKind, MusicApi, Playlist, PlaylistDetail, PlaylistPreview, Track,
};
use tokio::sync::mpsc;

use crate::playlist_pages::{self, PlaylistPages, Stamp};

const ARTISTS: usize = 32;
/// How many artists have every song of theirs at hand.
const ARTIST_SONGS: usize = 8;
const ARTIST_PROFILES: usize = 64;
const ALBUMS: usize = 48;
const ALBUM_CATALOGUES: usize = 48;
const SONGS: usize = 64;
/// The most portraits a song page asks for beyond the lead artist's.
const PORTRAITS: usize = 16;
/// How long a song page waits for the provider's full credits before it shows the track's own.
const CREDITS_DEADLINE: Duration = Duration::from_secs(10);
/// How many playlists [`CatalogSource::warm_playlists`] reads at once. The library's own reads of
/// playlist contents run beside it, and Apple's library answers worse the more it is asked at once.
const WARM_AT_ONCE: usize = 2;
/// How many playlists read ahead of a press are held for the page that opens next.
const AHEAD: u64 = 8;
/// How long a playlist read ahead of a press stands in for the read its page makes on opening.
const AHEAD_FRESH: Duration = Duration::from_secs(60);

#[async_trait]
trait CatalogBackend: Send + Sync {
    /// Whether a page of `kind` may be read before anyone asks for it, see
    /// [`MusicApi::reads_ahead`].
    fn reads_ahead(&self, _kind: MediaKind) -> bool {
        true
    }

    async fn artist(&self, id: &str) -> Result<Artist>;

    async fn artist_catalogue(&self, _id: &str, _known: &[Track]) -> Result<ArtistCatalogue> {
        Ok(ArtistCatalogue::default())
    }

    async fn artist_catalogue_with_preview(
        &self,
        id: &str,
        known: &[Track],
        _preview: mpsc::Sender<ArtistCatalogue>,
    ) -> Result<ArtistCatalogue> {
        self.artist_catalogue(id, known).await
    }

    async fn artist_songs(&self, id: &str) -> Result<Vec<Track>> {
        Ok(self.artist(id).await?.top_tracks)
    }

    async fn artist_profile(&self, id: &str) -> Result<ArtistProfile>;
    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>>;
    async fn track(&self, id: &str) -> Result<Track>;
    /// The track `id` as the song page shows it, which is the plain track unless the provider
    /// learns more on a song's own page.
    async fn song_track(&self, id: &str) -> Result<Track> {
        self.track(id).await
    }
    async fn credits(&self, _id: &str) -> Result<Vec<Credit>> {
        Ok(Vec::new())
    }
    async fn album(&self, id: &str) -> Result<AlbumDetail>;
    async fn song_album(&self, _id: &str) -> Result<Option<Album>> {
        Ok(None)
    }
    async fn album_catalogue(
        &self,
        _album_id: &str,
        _artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        Ok(AlbumCatalogue::default())
    }
    async fn playlist(&self, id: &str) -> Result<PlaylistDetail>;
    /// Uses the ordinary detail load when the backend has no previews.
    async fn playlist_with_preview(
        &self,
        id: &str,
        _preview: mpsc::Sender<PlaylistPreview>,
    ) -> Result<PlaylistDetail> {
        self.playlist(id).await
    }
    async fn playlist_continuation(
        &self,
        continuation: &str,
    ) -> Result<(Vec<Track>, Option<String>)>;
    async fn genre(
        &self,
        id: &str,
        title: Option<&str>,
        preview: mpsc::Sender<GenreDetail>,
    ) -> Result<GenreDetail>;
}

/// The signed-in provider, with what it reads for a song's page where it reads more there. An
/// album or playlist it hands over is kept in the cache and copied into every queue it plays
/// from, so its tracks share their repeated text on the way in.
struct ApiBackend(Arc<dyn MusicApi>, Option<Arc<dyn SongPages>>);

#[async_trait]
impl CatalogBackend for ApiBackend {
    fn reads_ahead(&self, kind: MediaKind) -> bool {
        self.0.reads_ahead(kind)
    }

    async fn artist(&self, id: &str) -> Result<Artist> {
        self.0.artist(id).await
    }
    async fn artist_catalogue(&self, id: &str, known: &[Track]) -> Result<ArtistCatalogue> {
        self.0.artist_catalogue(id, known).await
    }
    async fn artist_catalogue_with_preview(
        &self,
        id: &str,
        known: &[Track],
        preview: mpsc::Sender<ArtistCatalogue>,
    ) -> Result<ArtistCatalogue> {
        self.0
            .artist_catalogue_with_preview(id, known, preview)
            .await
    }
    async fn artist_songs(&self, id: &str) -> Result<Vec<Track>> {
        let mut songs = self.0.all_artist_tracks(id).await?;
        music::share_text(&mut songs);
        Ok(songs)
    }
    async fn artist_profile(&self, id: &str) -> Result<ArtistProfile> {
        self.0.artist_profile(id).await
    }
    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>> {
        self.0.artist_images(ids).await
    }
    async fn track(&self, id: &str) -> Result<Track> {
        self.0.track(id).await
    }
    async fn song_track(&self, id: &str) -> Result<Track> {
        match &self.1 {
            Some(pages) => pages.song_track(id).await,
            None => self.0.track(id).await,
        }
    }
    async fn credits(&self, id: &str) -> Result<Vec<Credit>> {
        self.0.credits(id).await
    }
    async fn album(&self, id: &str) -> Result<AlbumDetail> {
        let mut album = self.0.album(id).await?;
        music::share_text(&mut album.tracks);
        Ok(album)
    }
    async fn song_album(&self, id: &str) -> Result<Option<Album>> {
        self.0.song_album(id).await
    }
    async fn album_catalogue(
        &self,
        album_id: &str,
        artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        self.0.album_catalogue(album_id, artist_id).await
    }
    async fn playlist(&self, id: &str) -> Result<PlaylistDetail> {
        let mut playlist = self.0.playlist(id).await?;
        music::share_text(&mut playlist.tracks);
        Ok(playlist)
    }
    async fn playlist_with_preview(
        &self,
        id: &str,
        preview: mpsc::Sender<PlaylistPreview>,
    ) -> Result<PlaylistDetail> {
        let mut playlist = self.0.playlist_with_preview(id, preview).await?;
        music::share_text(&mut playlist.tracks);
        Ok(playlist)
    }
    async fn playlist_continuation(
        &self,
        continuation: &str,
    ) -> Result<(Vec<Track>, Option<String>)> {
        self.0.playlist_continuation(continuation).await
    }
    async fn genre(
        &self,
        id: &str,
        title: Option<&str>,
        preview: mpsc::Sender<GenreDetail>,
    ) -> Result<GenreDetail> {
        self.0.genre_with_preview(id, title, preview).await
    }
}

/// The latest answers of one kind. Several callers asking for the same id share one read, and the
/// answer asked for longest ago makes room for a new one.
pub struct CatalogCache<T> {
    cache: Cache<String, Arc<T>>,
    ready: SyncCache<String, Weak<T>>,
}

impl<T: Send + Sync + 'static> CatalogCache<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            cache: Cache::builder()
                .max_capacity(capacity as u64)
                .eviction_policy(EvictionPolicy::lru())
                .build(),
            ready: SyncCache::builder()
                .max_capacity(capacity as u64)
                .eviction_policy(EvictionPolicy::lru())
                .build(),
        }
    }

    /// The answer for `id` when somebody still holds it or the cache does, without reading.
    pub fn peek(&self, id: &str) -> Option<Arc<T>> {
        match self.ready.get(id).and_then(|value| value.upgrade()) {
            Some(value) => Some(value),
            None => {
                self.ready.invalidate(id);
                None
            }
        }
    }

    /// The answer for `id`, read through `load` unless it is there. A failed read is not kept.
    pub async fn load<F>(&self, id: &str, load: F) -> Result<Arc<T>>
    where
        F: Future<Output = Result<T>>,
    {
        let value = self
            .cache
            .try_get_with(id.to_owned(), async { load.await.map(Arc::new) })
            .await
            .map_err(|error| anyhow!("{error:#}"))?;
        self.ready.insert(id.to_owned(), Arc::downgrade(&value));
        Ok(value)
    }

    pub async fn invalidate(&self, id: &str) {
        self.ready.invalidate(id);
        self.cache.invalidate(id).await;
    }
}

/// Everything the page of one song shows, read together.
pub struct SongPage {
    pub track: Track,
    /// Everyone the provider credits on the track, as [`MusicApi::credits`] answered.
    pub credits: Vec<Credit>,
    pub album: Option<Arc<AlbumDetail>>,
    pub artist: Option<Arc<ArtistProfile>>,
    pub portraits: HashMap<String, String>,
    pub playcount: Option<u64>,
}

/// The part of a [`SongPage`] that tells what the song is, which is ready before its people are.
pub struct SongHead {
    pub track: Track,
    pub album: Option<Arc<AlbumDetail>>,
    pub playcount: Option<u64>,
}

/// The part of a [`SongPage`] that tells who made the song.
pub struct SongPeople {
    pub credits: Vec<Credit>,
    /// The profile of the artist the track names first.
    pub artist: Option<Arc<ArtistProfile>>,
    /// The pictures of everyone credited, by their id.
    pub portraits: HashMap<String, String>,
}

/// The pages of one account's provider, kept for the session so one opened again costs no request.
/// It lives as long as the session it was made for.
pub struct CatalogSource {
    backend: Arc<dyn CatalogBackend>,
    artists: CatalogCache<Artist>,
    catalogues: CatalogCache<ArtistCatalogue>,
    artist_songs: CatalogCache<Vec<Track>>,
    artist_profiles: CatalogCache<ArtistProfile>,
    albums: CatalogCache<AlbumDetail>,
    album_catalogues: CatalogCache<AlbumCatalogue>,
    songs: CatalogCache<SongPage>,
    song_heads: CatalogCache<SongHead>,
    song_people: CatalogCache<SongPeople>,
    /// Where every whole playlist read is kept, for a provider whose playlists are worth it.
    pages: Option<PlaylistPages>,
    /// Whole playlists read while the pointer rested on a link to them, each handed to the one
    /// page that opens next in place of the read it would make.
    ahead: Cache<String, Arc<PlaylistDetail>>,
    /// The playlists whose read ahead is still on its way, so an opening page waits for it
    /// rather than reading the same playlist beside it.
    pending: Arc<Mutex<HashSet<String>>>,
}

/// Marks a playlist read ahead as on its way for as long as it lives, so a read that is aborted
/// or fails takes the mark with it.
struct Pending {
    set: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl Pending {
    fn new(set: &Arc<Mutex<HashSet<String>>>, key: &str) -> Self {
        if let Ok(mut pending) = set.lock() {
            pending.insert(key.to_owned());
        }
        Self {
            set: set.clone(),
            key: key.to_owned(),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.set.lock() {
            pending.remove(&self.key);
        }
    }
}

impl CatalogSource {
    /// The catalog of `client`, which reads song pages through the [`SongPages`] of `features`
    /// where it offers them.
    pub fn new(client: Arc<dyn MusicApi>, features: &Features) -> Self {
        Self::from_backend(Arc::new(ApiBackend(
            client,
            features.get::<dyn SongPages>(),
        )))
    }

    fn from_backend(backend: Arc<dyn CatalogBackend>) -> Self {
        Self {
            backend,
            artists: CatalogCache::new(ARTISTS),
            catalogues: CatalogCache::new(ARTISTS),
            artist_songs: CatalogCache::new(ARTIST_SONGS),
            artist_profiles: CatalogCache::new(ARTIST_PROFILES),
            albums: CatalogCache::new(ALBUMS),
            album_catalogues: CatalogCache::new(ALBUM_CATALOGUES),
            songs: CatalogCache::new(SONGS),
            song_heads: CatalogCache::new(SONGS),
            song_people: CatalogCache::new(SONGS),
            pages: None,
            ahead: Cache::builder()
                .max_capacity(AHEAD)
                .time_to_live(AHEAD_FRESH)
                .build(),
            pending: Arc::default(),
        }
    }

    /// Keeps every whole playlist this catalog reads under the provider's `slug`, so its page
    /// opens with its rows at once the next time.
    pub fn keeping_playlists(mut self, slug: &'static str) -> Self {
        self.pages = Some(PlaylistPages::new(storage::Cache::standard(), slug));
        self
    }

    #[cfg(test)]
    fn test(backend: Arc<dyn CatalogBackend>) -> Self {
        Self::from_backend(backend)
    }

    /// Whether a page of `kind` is cheap enough on this provider to read ahead of a press.
    pub fn reads_ahead(&self, kind: MediaKind) -> bool {
        self.backend.reads_ahead(kind)
    }

    pub fn peek_artist(&self, id: &str) -> Option<Arc<Artist>> {
        self.artists.peek(id)
    }

    pub async fn artist(&self, id: &str) -> Result<Arc<Artist>> {
        self.artists.load(id, self.backend.artist(id)).await
    }

    /// Drops the cached artist and the rest of their page, so the next read asks the provider.
    pub async fn invalidate_artist(&self, id: &str) {
        self.artists.invalidate(id).await;
        self.catalogues.invalidate(id).await;
        self.artist_songs.invalidate(id).await;
    }

    /// The releases of the artist as far as their page has read them.
    pub fn peek_artist_releases(&self, id: &str) -> Vec<Album> {
        let whole = self.catalogues.peek(id).map(|whole| whole.albums.clone());
        whole
            .filter(|albums| !albums.is_empty())
            .or_else(|| Some(self.artists.peek(id)?.albums.clone()))
            .unwrap_or_default()
    }

    /// Every song of the artist once [`Self::artist_songs`] has read them.
    pub fn peek_artist_songs(&self, id: &str) -> Option<Arc<Vec<Track>>> {
        self.artist_songs.peek(id)
    }

    /// Every song of the artist, newest release first and each release in its own order. Reading
    /// them takes some providers a request for every album, so it is asked for only by a page that
    /// lists them all.
    pub async fn artist_songs(&self, id: &str) -> Result<Arc<Vec<Track>>> {
        self.artist_songs
            .load(id, self.backend.artist_songs(id))
            .await
    }

    pub fn peek_artist_catalogue(&self, id: &str) -> Option<Arc<ArtistCatalogue>> {
        self.catalogues.peek(id)
    }

    /// The rest of the artist page, which the provider fetches once the overview is up. It is
    /// cached beside the artist, so opening the same page again fills it without asking the
    /// provider twice.
    pub async fn artist_catalogue(
        &self,
        id: &str,
        known: &[Track],
        preview: mpsc::Sender<ArtistCatalogue>,
    ) -> Result<Arc<ArtistCatalogue>> {
        self.catalogues
            .load(
                id,
                self.backend
                    .artist_catalogue_with_preview(id, known, preview),
            )
            .await
    }

    pub async fn artist_profile(&self, id: &str) -> Result<Arc<ArtistProfile>> {
        self.artist_profiles
            .load(id, self.backend.artist_profile(id))
            .await
    }

    pub fn peek_album(&self, id: &str) -> Option<Arc<AlbumDetail>> {
        self.albums
            .peek(id)
            .filter(|album| !album_release_ended(album.release_at))
    }

    /// Loads the album again when the cache still holds its prerelease track list.
    pub async fn album(&self, id: &str) -> Result<Arc<AlbumDetail>> {
        let album = self.albums.load(id, self.backend.album(id)).await?;
        if !album_release_ended(album.release_at) {
            return Ok(album);
        }
        self.invalidate_album(id).await;
        self.albums.load(id, self.backend.album(id)).await
    }

    /// Reuses a full album if it is loaded, otherwise reads only what the song page needs.
    async fn song_album(&self, id: &str) -> Result<Arc<AlbumDetail>> {
        if let Some(album) = self.peek_album(id) {
            return Ok(album);
        }
        match self.backend.song_album(id).await? {
            Some(album) => Ok(Arc::new(AlbumDetail {
                album,
                tracks: Vec::new(),
                release_at: None,
            })),
            None => self.album(id).await,
        }
    }

    pub async fn invalidate_album(&self, id: &str) {
        self.albums.invalidate(id).await;
    }

    pub fn peek_album_catalogue(&self, id: &str) -> Option<Arc<AlbumCatalogue>> {
        self.album_catalogues.peek(id)
    }

    /// The rest of the album page, which the provider fetches once the tracks are up. It is
    /// cached beside the album, so opening the same page again fills its rails without
    /// asking the provider twice.
    pub async fn album_catalogue(
        &self,
        album_id: &str,
        artist_id: Option<&str>,
    ) -> Result<Arc<AlbumCatalogue>> {
        let artist_id = artist_id.map(str::to_owned);
        self.album_catalogues
            .load(
                album_id,
                self.backend.album_catalogue(album_id, artist_id.as_deref()),
            )
            .await
    }

    pub async fn invalidate_album_catalogue(&self, id: &str) {
        self.album_catalogues.invalidate(id).await;
    }

    pub async fn playlist(&self, id: &str) -> Result<Arc<PlaylistDetail>> {
        self.backend.playlist(id).await.map(Arc::new)
    }

    /// Reads the playlist while passing interim batches to the page.
    pub async fn playlist_with_preview(
        &self,
        id: &str,
        preview: mpsc::Sender<PlaylistPreview>,
    ) -> Result<Arc<PlaylistDetail>> {
        self.backend
            .playlist_with_preview(id, preview)
            .await
            .map(Arc::new)
    }

    /// The next page of a playlist, from where the one before it ended.
    pub async fn playlist_continuation(
        &self,
        continuation: &str,
    ) -> Result<(Vec<Track>, Option<String>)> {
        self.backend.playlist_continuation(continuation).await
    }

    /// The page `id` was kept as after its last whole read, or `None` when none is kept.
    pub async fn kept_playlist(&self, id: &ItemId) -> Option<PlaylistDetail> {
        let (pages, id) = (self.pages.clone()?, id.clone());
        tokio::task::spawn_blocking(move || pages.read(&id))
            .await
            .ok()
            .flatten()
    }

    /// Keeps rows a page made whole itself, by listing the playlist to the end or editing it.
    pub async fn keep_playlist(&self, playlist: Playlist, tracks: Vec<Track>) {
        let stamp = Stamp::of(&playlist);
        self.keep(stamp, playlist, tracks, playlist_pages::now())
            .await;
    }

    /// Every row of a playlist, its continuations followed to the end, kept for the next time
    /// it opens.
    pub async fn whole_playlist(&self, id: &ItemId) -> Result<PlaylistDetail> {
        self.read_whole(id, None).await
    }

    /// Reads a whole playlist before its page opens and holds it for [`AHEAD_FRESH`], so
    /// [`Self::renew_playlist`] takes it instead of reading again. It is kept on disk as well, so
    /// the page shows its rows at once.
    pub async fn read_playlist_ahead(&self, id: &ItemId) -> Result<()> {
        let _pending = Pending::new(&self.pending, id.as_str());
        self.ahead
            .try_get_with(id.as_str().to_owned(), async {
                self.read_whole(id, None).await.map(Arc::new)
            })
            .await
            .map_err(|error| anyhow!("{error:#}"))?;
        Ok(())
    }

    /// The whole playlist an opening page reads behind its kept rows. A read made ahead of the
    /// press, or one still on its way, is taken and let go, so the next opening reads afresh.
    pub async fn renew_playlist(&self, id: &ItemId) -> Result<PlaylistDetail> {
        let key = id.as_str().to_owned();
        let read = self
            .ahead
            .try_get_with(key.clone(), async {
                self.read_whole(id, None).await.map(Arc::new)
            })
            .await
            .map_err(|error| anyhow!("{error:#}"));
        self.ahead.invalidate(&key).await;
        read.map(Arc::unwrap_or_clone)
    }

    /// Whether a read ahead of `id` is held or still on its way, which an opening page with no
    /// kept rows waits for rather than reading the playlist a second time.
    pub fn reading_ahead(&self, id: &ItemId) -> bool {
        self.ahead.contains_key(id.as_str())
            || self
                .pending
                .lock()
                .is_ok_and(|pending| pending.contains(id.as_str()))
    }

    /// Drops a playlist read ahead of a press, once the listener changed the playlist since.
    pub async fn forget_ahead(&self, id: &ItemId) {
        self.ahead.invalidate(id.as_str()).await;
    }

    /// Whether the page kept for `row` still matches it, so opening it shows every row at once
    /// and reading it ahead would only move the read its page makes anyway.
    pub async fn kept_matches(&self, row: &Playlist) -> bool {
        let Some(pages) = self.pages.clone() else {
            return false;
        };
        let (id, stamp) = (row.id.clone(), Stamp::of(row));
        tokio::task::spawn_blocking(move || pages.stamps(std::slice::from_ref(&id)))
            .await
            .ok()
            .and_then(|stamps| stamps.into_iter().next().flatten())
            == Some(stamp)
    }

    /// Reads each of `rows` whose kept page no longer matches it, [`WARM_AT_ONCE`] at a time, so
    /// any of them opens with its rows at once. A playlist that fails is left for its page.
    pub async fn warm_playlists(&self, rows: Vec<Playlist>) {
        let Some(pages) = self.pages.clone() else {
            return;
        };
        let ids: Vec<ItemId> = rows.iter().map(|row| row.id.clone()).collect();
        let count = ids.len();
        let kept = tokio::task::spawn_blocking(move || pages.stamps(&ids))
            .await
            .unwrap_or_else(|_| vec![None; count]);
        let due = rows
            .into_iter()
            .zip(kept)
            .filter(|(row, kept)| *kept != Some(Stamp::of(row)));
        futures::stream::iter(due)
            .for_each_concurrent(WARM_AT_ONCE, |(row, _)| async move {
                if let Err(error) = self.read_whole(&row.id, Some(Stamp::of(&row))).await {
                    log::debug!("catalog: cannot read {} ahead of time: {error:#}", row.id);
                }
            })
            .await;
    }

    /// Reads a whole playlist and keeps it under `stamp`, or under its own when the read was
    /// not asked for by a library row. No rows of a playlist that says it has some is an error,
    /// since Apple sometimes answers a full playlist as an empty one.
    async fn read_whole(&self, id: &ItemId, stamp: Option<Stamp>) -> Result<PlaylistDetail> {
        let started = playlist_pages::now();
        let mut detail = self.backend.playlist(id.as_str()).await?;
        let mut next = detail.continuation.take();
        while let Some(link) = next {
            let (tracks, after) = self.backend.playlist_continuation(&link).await?;
            detail.tracks.extend(tracks);
            next = after;
        }
        anyhow::ensure!(
            !detail.tracks.is_empty() || detail.playlist.track_count == 0,
            "the provider listed no rows of a playlist that has some"
        );
        music::share_text(&mut detail.tracks);
        let stamp = stamp.unwrap_or_else(|| Stamp::of(&detail.playlist));
        self.keep(
            stamp,
            detail.playlist.clone(),
            detail.tracks.clone(),
            started,
        )
        .await;
        Ok(detail)
    }

    /// Keeps a page in the store. A page with no rows of a playlist that says it has some is
    /// left out, since Apple sometimes answers a full playlist as an empty one.
    async fn keep(&self, stamp: Stamp, playlist: Playlist, tracks: Vec<Track>, at: i64) {
        let Some(pages) = self.pages.clone() else {
            return;
        };
        if tracks.is_empty() && playlist.track_count > 0 {
            return;
        }
        tokio::task::spawn_blocking(move || pages.keep(stamp, &playlist, &tracks, at))
            .await
            .ok();
    }

    pub async fn genre_with_preview(
        &self,
        id: &str,
        title: Option<&str>,
        preview: mpsc::Sender<GenreDetail>,
    ) -> Result<Arc<GenreDetail>> {
        self.backend.genre(id, title, preview).await.map(Arc::new)
    }

    pub fn peek_song(&self, id: &str) -> Option<Arc<SongPage>> {
        self.songs.peek(id)
    }

    /// Drops the cached song page, with the album and artist it was built from, so the next
    /// read asks the provider for all three.
    pub async fn invalidate_song(&self, id: &str) {
        let track = match self.songs.peek(id) {
            Some(page) => Some(page.track.clone()),
            None => self.song_heads.peek(id).map(|head| head.track.clone()),
        };
        if let Some(track) = track {
            if let Some(album) = track.album_id.as_ref().map(ItemId::as_str) {
                self.albums.invalidate(album).await;
            }
            if let Some(artist) = track
                .artist_refs
                .first()
                .and_then(|first| first.id.as_ref().map(ItemId::as_str))
            {
                self.artist_profiles.invalidate(artist).await;
            }
        }
        self.songs.invalidate(id).await;
        self.song_heads.invalidate(id).await;
        self.song_people.invalidate(id).await;
    }

    pub async fn song(&self, id: &str) -> Result<Arc<SongPage>> {
        self.songs
            .load(id, async {
                let (track, credits) = tokio::try_join!(self.backend.song_track(id), async {
                    Ok(self.credited(id).await)
                })?;
                let (album, people) =
                    tokio::join!(self.album_of(&track), self.people_of(&track, credits));
                let SongHead {
                    track,
                    album,
                    playcount,
                } = SongHead::of(track, album);
                let SongPeople {
                    credits,
                    artist,
                    portraits,
                } = people;
                Ok(SongPage {
                    track,
                    credits,
                    album,
                    artist,
                    portraits,
                    playcount,
                })
            })
            .await
    }

    pub fn peek_song_head(&self, id: &str) -> Option<Arc<SongHead>> {
        self.song_heads.peek(id)
    }

    /// The track and its album alone, for an app that shows a song's page before its credits
    /// are in.
    pub async fn song_head(&self, id: &str) -> Result<Arc<SongHead>> {
        self.song_heads
            .load(id, async {
                let track = self.backend.song_track(id).await?;
                let album = self.album_of(&track).await;
                Ok(SongHead::of(track, album))
            })
            .await
    }

    pub fn peek_song_people(&self, id: &str) -> Option<Arc<SongPeople>> {
        self.song_people.peek(id)
    }

    /// Who made the song `id`, which goes with [`Self::song_head`]. Both can be asked for at
    /// once and read the track a single time.
    pub async fn song_people(&self, id: &str) -> Result<Arc<SongPeople>> {
        self.song_people
            .load(id, async {
                let (head, credits) =
                    tokio::try_join!(self.song_head(id), async { Ok(self.credited(id).await) })?;
                Ok(self.people_of(&head.track, credits).await)
            })
            .await
    }

    /// Everyone credited on the song `id`. The credits are extra, so a provider that never
    /// answers for them only costs the page its credits, and the page then credits the track's
    /// artists alone.
    async fn credited(&self, id: &str) -> Vec<Credit> {
        tokio::time::timeout(CREDITS_DEADLINE, self.backend.credits(id))
            .await
            .unwrap_or_else(|_| Err(anyhow!("timed out")))
            .unwrap_or_else(|error| {
                log::warn!("catalog: cannot load the credits of {id}: {error:#}");
                Vec::new()
            })
    }

    async fn album_of(&self, track: &Track) -> Option<Arc<AlbumDetail>> {
        self.song_album(track.album_id.as_ref()?.as_str())
            .await
            .ok()
    }

    /// The profile of the lead artist of `track` and the portraits of everybody credited.
    async fn people_of(&self, track: &Track, credits: Vec<Credit>) -> SongPeople {
        let artist_id = track
            .artist_refs
            .first()
            .and_then(|artist| artist.id.clone());
        // The track's artists first, then the performers, so a sheet of dozens of
        // engineers never asks the provider for dozens of portraits.
        let mut seen = HashSet::new();
        let mut credited = credits.iter().collect::<Vec<_>>();
        credited.sort_by_key(|credit| credit.section());
        let credit_ids = track
            .artist_refs
            .iter()
            .filter_map(|artist| artist.id.clone())
            .chain(credited.into_iter().filter_map(|credit| credit.id.clone()))
            .filter(|id| artist_id.as_ref() != Some(id))
            .filter(|id| seen.insert(id.clone()))
            .take(PORTRAITS)
            .map(|id| ItemId::to_string(&id))
            .collect::<Vec<String>>();
        let artist = async {
            match &artist_id {
                Some(artist_id) => self.artist_profile(artist_id.as_str()).await.ok(),
                None => None,
            }
        };
        let portraits = async {
            match credit_ids.is_empty() {
                true => HashMap::new(),
                false => self
                    .backend
                    .artist_images(credit_ids)
                    .await
                    .unwrap_or_default(),
            }
        };
        let (artist, mut portraits) = tokio::join!(artist, portraits);
        if let (Some(id), Some(cover)) = (
            &artist_id,
            artist
                .as_ref()
                .and_then(|artist| artist.cover_large.clone()),
        ) {
            portraits.insert(id.to_string(), cover);
        }
        SongPeople {
            credits,
            artist,
            portraits,
        }
    }
}

impl SongHead {
    /// `track` with what only its `album` tells about it filled in.
    fn of(mut track: Track, album: Option<Arc<AlbumDetail>>) -> Self {
        let found = album.as_ref().and_then(|album| {
            album
                .tracks
                .iter()
                .enumerate()
                .find(|(_, album_track)| album_track.id == track.id)
        });
        let album_track = found.map(|(_, album_track)| album_track);
        // a track that came without its number takes the album's, else its place there
        if track.track_number == 0
            && let Some((place, album_track)) = found
        {
            track.track_number = match album_track.track_number {
                0 => place as u32 + 1,
                number => number,
            };
            track.disc_number = track.disc_number.max(album_track.disc_number);
        }
        let playcount = album_track
            .and_then(|track| track.meta.playcount)
            .or(track.meta.playcount);
        if let Some(album_track) = album_track {
            if track.genres.is_empty() {
                track.genres.clone_from(&album_track.genres);
            }
            track.meta.edit(|meta| {
                if meta.tags.is_empty() {
                    meta.tags.clone_from(&album_track.meta.tags);
                }
                if meta.moods.is_empty() {
                    meta.moods.clone_from(&album_track.meta.moods);
                }
                meta.bpm = meta.bpm.or(album_track.meta.bpm);
            });
            if track.album_artist.is_empty() {
                track.album_artist.clone_from(&album_track.album_artist);
            }
        }
        if track.album_artist.is_empty()
            && let Some(album) = &album
        {
            track.album_artist = album.album.artists.as_str().into();
        }
        Self {
            track,
            album,
            playcount,
        }
    }
}

/// A prerelease snapshot becomes stale at the provider's announced instant.
pub fn album_release_ended(release_at: Option<i64>) -> bool {
    release_at.is_some_and(|release_at| {
        u64::try_from(release_at).is_ok_and(|deadline| {
            UNIX_EPOCH
                .elapsed()
                .is_ok_and(|now| now.as_secs() >= deadline)
        })
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, atomic::AtomicBool};
    use tokio::sync::mpsc;

    use anyhow::anyhow;
    use async_trait::async_trait;
    use music::{
        Album, AlbumDetail, Artist, ArtistProfile, ArtistRef, GenreDetail, ItemId, Playlist,
        PlaylistDetail, Track, TrackId,
    };

    use super::{CatalogBackend, CatalogCache, CatalogSource};

    struct FakeBackend {
        label: &'static str,
        calls: Mutex<HashMap<String, usize>>,
        fail_optional: AtomicBool,
    }

    impl FakeBackend {
        fn new(label: &'static str) -> Self {
            Self {
                label,
                calls: Mutex::new(HashMap::new()),
                fail_optional: AtomicBool::new(false),
            }
        }

        fn failing_optional(label: &'static str) -> Self {
            Self {
                fail_optional: AtomicBool::new(true),
                ..Self::new(label)
            }
        }

        fn called(&self, method: &str, id: &str) -> usize {
            *self
                .calls
                .lock()
                .unwrap()
                .get(&format!("{method}:{id}"))
                .unwrap_or(&0)
        }

        fn count(&self, method: &str, id: &str) {
            *self
                .calls
                .lock()
                .unwrap()
                .entry(format!("{method}:{id}"))
                .or_default() += 1;
        }

        fn track_value(&self, id: &str) -> Track {
            Track {
                id: Some(TrackId::from(id)),
                name: format!("{}:{id}", self.label),
                playable: true,
                artists: "Artist".into(),
                artist_refs: Arc::from([ArtistRef {
                    name: "Artist".to_owned(),
                    id: Some(ItemId::provider("artist")),
                    channel: false,
                }]),
                album: "Album".into(),
                album_id: Some(ItemId::provider("album")),
                track_number: 1,
                disc_number: 1,
                ..Default::default()
            }
        }

        fn album_value(&self, id: &str) -> AlbumDetail {
            AlbumDetail {
                album: Album {
                    id: ItemId::provider(id),
                    name: format!("{}:{id}", self.label),
                    ..Default::default()
                },
                tracks: Vec::new(),
                release_at: None,
            }
        }

        fn playlist_value(&self, id: &str) -> PlaylistDetail {
            PlaylistDetail {
                playlist: Playlist {
                    id: ItemId::provider(id),
                    name: format!("{}:{id}", self.label),
                    ..Default::default()
                },
                ..Default::default()
            }
        }
    }

    #[async_trait]
    impl CatalogBackend for FakeBackend {
        async fn artist(&self, id: &str) -> anyhow::Result<Artist> {
            self.count("artist", id);
            Ok(Artist {
                name: format!("{}:{id}", self.label),
                ..Default::default()
            })
        }

        async fn artist_profile(&self, id: &str) -> anyhow::Result<ArtistProfile> {
            self.count("artist_profile", id);
            if self.fail_optional.load(Ordering::Relaxed) {
                return Err(anyhow!("profile failed"));
            }
            Ok(ArtistProfile {
                name: format!("{}:{id}", self.label),
                ..Default::default()
            })
        }

        async fn artist_images(
            &self,
            _ids: Vec<String>,
        ) -> anyhow::Result<HashMap<String, String>> {
            if self.fail_optional.load(Ordering::Relaxed) {
                Err(anyhow!("images failed"))
            } else {
                Ok(HashMap::new())
            }
        }

        async fn track(&self, id: &str) -> anyhow::Result<Track> {
            self.count("track", id);
            Ok(self.track_value(id))
        }
        async fn album(&self, id: &str) -> anyhow::Result<AlbumDetail> {
            self.count("album", id);
            if self.fail_optional.load(Ordering::Relaxed) {
                Err(anyhow!("album failed"))
            } else {
                Ok(self.album_value(id))
            }
        }
        async fn playlist(&self, id: &str) -> anyhow::Result<PlaylistDetail> {
            self.count("playlist", id);
            Ok(self.playlist_value(id))
        }
        async fn playlist_continuation(
            &self,
            _continuation: &str,
        ) -> anyhow::Result<(Vec<Track>, Option<String>)> {
            Ok((Vec::new(), None))
        }
        async fn genre(
            &self,
            id: &str,
            _title: Option<&str>,
            _preview: mpsc::Sender<GenreDetail>,
        ) -> anyhow::Result<GenreDetail> {
            self.count("genre", id);
            Ok(GenreDetail {
                name: format!("{}:{id}", self.label),
                featured: Vec::new(),
                sections: Vec::new(),
            })
        }
    }

    /// A cache that weighs how often an answer is asked for turns new ones away once it is full.
    #[tokio::test]
    async fn a_full_cache_holds_what_was_read_last() {
        let cache = CatalogCache::new(2);
        for id in ["a", "b", "c", "d", "e"] {
            cache.load(id, async { Ok(id.to_owned()) }).await.unwrap();
            cache.cache.run_pending_tasks().await;
            cache.ready.run_pending_tasks();
            assert!(cache.peek(id).is_some(), "{id}");
        }
    }

    #[tokio::test]
    async fn hits_and_retries_errors() {
        let cache = CatalogCache::new(2);
        let calls = AtomicUsize::new(0);
        let first = cache
            .load("a", async {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(7)
            })
            .await
            .unwrap();
        let second = cache
            .load("a", async {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(8)
            })
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        assert!(
            cache
                .load("bad", async { Err(anyhow!("bad")) })
                .await
                .is_err()
        );
        assert_eq!(*cache.load("bad", async { Ok(9) }).await.unwrap(), 9);
    }

    #[tokio::test]
    async fn a_playlist_read_ahead_stands_in_for_one_opening() {
        let api = Arc::new(FakeBackend::new("remote"));
        let catalog = CatalogSource::test(api.clone());
        let id = ItemId::provider("list");
        catalog.read_playlist_ahead(&id).await.unwrap();
        assert!(catalog.reading_ahead(&id));

        catalog.renew_playlist(&id).await.unwrap();
        assert_eq!(api.called("playlist", id.as_str()), 1);
        assert!(!catalog.reading_ahead(&id));

        catalog.renew_playlist(&id).await.unwrap();
        assert_eq!(api.called("playlist", id.as_str()), 2);
    }

    #[tokio::test]
    async fn artist_navigation_reuses_the_first_artist() {
        let api = Arc::new(FakeBackend::new("remote"));
        let catalog = CatalogSource::test(api.clone());
        catalog.artist("a").await.unwrap();
        catalog.artist("b").await.unwrap();
        catalog.artist("a").await.unwrap();
        assert_eq!(api.called("artist", "a"), 1);
        assert_eq!(api.called("artist", "b"), 1);
    }

    #[tokio::test]
    async fn song_reuses_an_album_loaded_by_album_detail() {
        let api = Arc::new(FakeBackend::new("remote"));
        let catalog = CatalogSource::test(api.clone());
        let album = catalog.album("album").await.unwrap();
        let song = catalog.song("song").await.unwrap();
        assert!(Arc::ptr_eq(&album, song.album.as_ref().unwrap()));
        assert_eq!(api.called("album", "album"), 1);
    }

    #[tokio::test]
    async fn an_expired_album_reloads_while_an_upcoming_album_stays_cached() {
        let api = Arc::new(FakeBackend::new("remote"));
        let catalog = CatalogSource::test(api.clone());
        for (id, release_at) in [("released", 0), ("upcoming", i64::MAX)] {
            let snapshot = catalog
                .albums
                .load(id, async {
                    Ok(AlbumDetail {
                        release_at: Some(release_at),
                        ..api.album_value(id)
                    })
                })
                .await
                .unwrap();
            let peek = catalog.peek_album(id);
            let opened = catalog.album(id).await.unwrap();
            if id == "released" {
                assert!(peek.is_none());
                assert_eq!(opened.release_at, None);
                assert_eq!(api.called("album", id), 1);
            } else {
                assert!(Arc::ptr_eq(&peek.unwrap(), &snapshot));
                assert!(Arc::ptr_eq(&opened, &snapshot));
                assert_eq!(api.called("album", id), 0);
            }
        }
    }

    #[tokio::test]
    async fn the_two_halves_of_a_song_page_read_its_track_once() {
        let api = Arc::new(FakeBackend::new("remote"));
        let catalog = CatalogSource::test(api.clone());
        let (head, people) = tokio::join!(catalog.song_head("song"), catalog.song_people("song"));
        assert_eq!(head.unwrap().track.album_artist, "".into());
        assert_eq!(
            people.unwrap().artist.as_ref().unwrap().name,
            "remote:artist"
        );
        assert_eq!(api.called("track", "song"), 1);

        catalog.invalidate_song("song").await;
        assert!(catalog.peek_song_head("song").is_none());
    }

    #[tokio::test]
    async fn song_keeps_its_required_track_when_enrichment_fails() {
        let api = Arc::new(FakeBackend::failing_optional("remote"));
        let catalog = CatalogSource::test(api);
        let song = catalog.song("song").await.unwrap();
        assert!(song.track.has_id("song"));
        assert!(song.album.is_none());
        assert!(song.artist.is_none());
        assert!(song.portraits.is_empty());
        assert_eq!(song.playcount, None);
    }

    #[tokio::test]
    async fn replacing_a_source_cannot_return_the_old_sessions_values() {
        let old = CatalogSource::test(Arc::new(FakeBackend::new("old")));
        assert_eq!(old.artist("same").await.unwrap().name, "old:same");
        let new = CatalogSource::test(Arc::new(FakeBackend::new("new")));
        assert_eq!(new.artist("same").await.unwrap().name, "new:same");
    }

    #[tokio::test]
    async fn empty_album_is_cached_and_playlist_and_genre_are_read_again() {
        let api = Arc::new(FakeBackend::new("remote"));
        let catalog = CatalogSource::test(api.clone());
        for _ in 0..2 {
            assert!(catalog.album("empty").await.unwrap().tracks.is_empty());
            assert!(catalog.playlist("empty").await.unwrap().tracks.is_empty());
            let (preview, _updates) = mpsc::channel(1);
            assert!(
                catalog
                    .genre_with_preview("empty", None, preview)
                    .await
                    .unwrap()
                    .sections
                    .is_empty()
            );
        }
        assert_eq!(api.called("album", "empty"), 1);
        assert_eq!(api.called("playlist", "empty"), 2);
        assert_eq!(api.called("genre", "empty"), 2);
    }
}
