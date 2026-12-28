use std::borrow::Borrow;
use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use music::cover::{self, CoverLimits};
use music::features::{FileDeletion, PlaylistCovers, PlaylistFiles, PlaylistOrder, TagEditing};
use music::{
    Album, AlbumCatalogue, AlbumDetail, Artist, ArtistCatalogue, ArtistProfile, ArtistRef,
    CoverOrigin, Genre, GenreDetail, GenreItem, GenreSection, HomeFeed, ImportedPlaylist, ItemId,
    LOCAL_GENRE_PREFIX, MediaKind, MusicApi, Playlist, PlaylistDetail, SavedArtist, ScanReport,
    Track, TrackId, TrackTags, UserProfile, distinct_covers,
};
use music::{editions, order};
use storage::Database;
use tokio::sync::watch;

use super::index::Index;
use super::scan::{self, Scanned};
use super::store::{Starred, Store, Stored};
use super::{m3u, tags, wire};

const COVERS: usize = 4;
const NOT_SUPPORTED: &str = "local playlists are not shared";
/// A local cover is kept no larger than a big screen shows it.
const COVER_LIMITS: CoverLimits = CoverLimits {
    side: 1200,
    bytes: 2 * 1024 * 1024,
};
/// How long a single-item save/unsave waits for others to join its batch.
const COALESCE: Duration = Duration::from_millis(10);

/// Where a new cover for `playlist_id` goes, in Sonora's data folder rather than the cache,
/// since the listener's picture cannot be fetched again.
fn cover_path(playlist_id: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or_default();
    let name: String = playlist_id
        .chars()
        .map(|letter| match letter.is_ascii_alphanumeric() {
            true => letter,
            false => '_',
        })
        .collect();
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("sonora")
        .join("playlist-covers")
        .join(format!("{name}-{stamp}.jpg"))
}

/// Deletes a cover file no playlist points at any more. A file that is already gone is fine.
fn discard(cover: Option<PathBuf>) {
    if let Some(path) = cover
        && let Err(error) = std::fs::remove_file(&path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("local: cannot delete {}: {error}", path.display());
    }
}

/// What one batch of favorite changes came to, shared by every call that joined it.
type Outcome = watch::Sender<Option<Result<(), String>>>;

/// Favorite changes of one kind waiting a moment for others to join them, so a burst of single
/// saves reaches the database in one write. Every call that joined a batch answers with its
/// result.
#[derive(Default)]
struct PendingSaves(Mutex<Batch>);

/// The latest wanted saved state per id, and where the batch's result goes.
#[derive(Default)]
struct Batch {
    wanted: HashMap<String, bool>,
    outcome: Option<Outcome>,
}

impl PendingSaves {
    /// Asks for `id` to end up saved or not, writing it with whatever else arrives within
    /// `COALESCE` through `write`, which takes the ids and whether they are saved. A later call
    /// for the same id within the window replaces this one.
    async fn settle(
        &self,
        id: &str,
        saved: bool,
        write: impl Fn(&[String], bool) -> Result<()>,
    ) -> Result<()> {
        let mut done = {
            let mut batch = self.0.lock().unwrap();
            batch.wanted.insert(id.to_owned(), saved);
            batch
                .outcome
                .get_or_insert_with(|| watch::channel(None).0)
                .subscribe()
        };
        tokio::time::sleep(COALESCE).await;
        let taken = {
            let mut batch = self.0.lock().unwrap();
            batch
                .outcome
                .take()
                .map(|outcome| (outcome, std::mem::take(&mut batch.wanted)))
        };
        // the first call to wake writes the batch, the others wait for its result
        if let Some((outcome, wanted)) = taken {
            let (star, unstar): (Vec<_>, Vec<_>) =
                wanted.into_iter().partition(|(_, saved)| *saved);
            let ids = |part: Vec<(String, bool)>| -> Vec<String> {
                part.into_iter().map(|(id, _)| id).collect()
            };
            let result = write(&ids(star), true).and_then(|()| write(&ids(unstar), false));
            outcome.send_replace(Some(result.map_err(|error| format!("{error:#}"))));
        }
        let result = done
            .wait_for(Option::is_some)
            .await
            .context("cannot update local favorites")?
            .clone()
            .context("cannot update local favorites")?;
        result.map_err(|error| anyhow!(error))
    }
}

/// The library a scan found, which never changes for the life of the client, with where each
/// track, album and artist sits in it by id.
pub struct LocalClient {
    scanned: Scanned,
    lookup: Lookup,
    store: Store,
    index: Index,
    pending_tracks: PendingSaves,
    pending_albums: PendingSaves,
    pending_artists: PendingSaves,
}

/// Positions in a scan's lists by id, built once so a lookup by id costs a hash rather than a
/// walk over the whole library. The first of two entries sharing an id wins, as a walk finds it.
#[derive(Default)]
struct Lookup {
    tracks: HashMap<TrackId, usize>,
    albums: HashMap<String, usize>,
    artists: HashMap<String, usize>,
    /// Each album's tracks in scan order.
    album_tracks: HashMap<Arc<str>, Vec<usize>>,
    /// The first place each old track id moved to.
    moved: HashMap<String, String>,
    /// The first place each old album id moved to.
    moved_albums: HashMap<String, String>,
}

impl Lookup {
    fn new(scanned: &Scanned) -> Self {
        let mut lookup = Self::default();
        for (at, track) in scanned.tracks.iter().enumerate() {
            if let Some(id) = &track.id {
                lookup.tracks.entry(id.clone()).or_insert(at);
            }
            if let Some(album) = &track.album_id {
                lookup
                    .album_tracks
                    .entry(album.text())
                    .or_default()
                    .push(at);
            }
        }
        for (at, album) in scanned.albums.iter().enumerate() {
            lookup.albums.entry(album.id.to_string()).or_insert(at);
        }
        for (at, artist) in scanned.artists.iter().enumerate() {
            lookup.artists.entry(artist.id.to_string()).or_insert(at);
        }
        for (moves, into) in [
            (&scanned.report.moved, &mut lookup.moved),
            (&scanned.report.moved_albums, &mut lookup.moved_albums),
        ] {
            for (from, to) in moves {
                into.entry(from.clone()).or_insert_with(|| to.clone());
            }
        }
        lookup
    }
}

impl LocalClient {
    pub fn new(scanned: Scanned, database: Database, index: Index) -> Self {
        Self {
            lookup: Lookup::new(&scanned),
            scanned,
            store: Store::new(database),
            index,
            pending_tracks: PendingSaves::default(),
            pending_albums: PendingSaves::default(),
            pending_artists: PendingSaves::default(),
        }
    }

    /// The track the library holds under `id` itself, ignoring moves.
    fn track_by_id(&self, id: &str) -> Option<&Track> {
        let at = self.lookup.tracks.get(&TrackId::from(id))?;
        self.scanned.tracks.get(*at)
    }

    /// The album the library holds under `id` itself, ignoring moves.
    fn album_by_id(&self, id: &str) -> Option<&Album> {
        let at = self.lookup.albums.get(id)?;
        self.scanned.albums.get(*at)
    }

    fn artist_by_id(&self, id: &str) -> Option<&SavedArtist> {
        let at = self.lookup.artists.get(id)?;
        self.scanned.artists.get(*at)
    }

    /// Resolves direct IDs before historical aliases so a reused path remains a separate song.
    fn local_track(&self, id: &str) -> Option<&Track> {
        self.track_by_id(id)
            .or_else(|| self.track_by_id(self.lookup.moved.get(id)?))
    }

    /// Resolves an album through the active scan's scoped aliases, without overriding a live
    /// album.
    fn local_album(&self, id: &str) -> Option<&Album> {
        self.album_by_id(id)
            .or_else(|| self.album_by_id(self.lookup.moved_albums.get(id)?))
    }

    /// One album's tracks in scan order.
    fn tracks_of(&self, album_id: &str) -> impl Iterator<Item = &Track> {
        self.lookup
            .album_tracks
            .get(album_id)
            .into_iter()
            .flatten()
            .map(|&at| &self.scanned.tracks[at])
    }

    /// The MusicBrainz release group of an album, which all editions of it share. `None` unless
    /// every track names the same one.
    fn release_group(&self, album_id: &str) -> Option<&str> {
        let mut groups = self
            .tracks_of(album_id)
            .map(|track| track.meta.musicbrainz.group.as_str());
        let first = groups.next().filter(|group| !group.is_empty())?;
        groups.all(|group| group == first).then_some(first)
    }

    /// Resolves a known move only while the old path has no current indexed track.
    fn current_id(&self, id: &str) -> String {
        self.local_track(id)
            .and_then(|track| track.id.as_ref().map(TrackId::to_string))
            .unwrap_or_else(|| id.to_owned())
    }

    /// Keeps old album links usable after an entire folder-based album moves.
    fn current_album_id(&self, id: &str) -> String {
        self.local_album(id)
            .map_or_else(|| id.to_owned(), |album| album.id.to_string())
    }

    /// Saves or unsaves the tracks `track_ids` in one write. Unsaving also clears the old ids a
    /// move left behind.
    fn write_tracks_saved(&self, track_ids: &[String], saved: bool) -> Result<()> {
        let ids: Vec<String> = track_ids
            .iter()
            .map(|id| self.current_id(id))
            .flat_map(|id| match saved {
                true => vec![id],
                false => self.aliases(&id, false),
            })
            .collect();
        self.store.set_starred(Starred::Tracks, &ids, saved)
    }

    /// Saves or unsaves the albums `album_ids` in one write. Unsaving also clears the old ids a
    /// moved folder left behind.
    fn write_albums_saved(&self, album_ids: &[String], saved: bool) -> Result<()> {
        let ids: Vec<String> = album_ids
            .iter()
            .map(|id| self.current_album_id(id))
            .flat_map(|id| match saved {
                true => vec![id],
                false => self.aliases(&id, true),
            })
            .collect();
        self.store.set_starred(Starred::Albums, &ids, saved)
    }

    /// Old IDs written by a scan's previous client belong to the same removal, unless reused.
    fn aliases(&self, id: &str, album: bool) -> Vec<String> {
        let moves = match album {
            true => &self.scanned.report.moved_albums,
            false => &self.scanned.report.moved,
        };
        let mut ids = vec![id.to_owned()];
        ids.extend(
            moves
                .iter()
                .filter(|(from, to)| {
                    to == id
                        && match album {
                            true => self.album_by_id(from).is_none(),
                            false => self.track_by_id(from).is_none(),
                        }
                })
                .map(|(from, _)| from.clone()),
        );
        ids
    }

    /// The library tracks `ids` name, each once and in order, without copying them.
    fn resolved(&self, ids: &[String]) -> Vec<&Track> {
        let mut seen = HashSet::new();
        ids.iter()
            .filter_map(|id| self.local_track(id))
            .filter(|track| seen.insert(track.id.as_ref()))
            .collect()
    }

    fn listed(&self, ids: &[String]) -> Vec<Track> {
        self.resolved(ids).into_iter().cloned().collect()
    }

    /// The index of each of `ids` the library holds, which are the ones `listed` keeps.
    fn held(&self, ids: &[String]) -> Vec<usize> {
        ids.iter()
            .enumerate()
            .filter(|(_, id)| self.track_by_id(id).is_some())
            .map(|(index, _)| index)
            .collect()
    }

    fn assemble(&self, id: &str) -> Result<PlaylistDetail> {
        let stored = self.store.one(id)?;
        let tracks = self.listed(&self.store.tracks(id)?);
        Ok(PlaylistDetail {
            playlist: playlist_from(stored, &tracks),
            tracks,
            continuation: None,
        })
    }

    fn album_track_paths(&self, track_id: &str) -> Vec<PathBuf> {
        let Some(album_id) = self
            .track_by_id(track_id)
            .and_then(|track| track.album_id.as_ref().map(ItemId::as_str))
        else {
            return Vec::new();
        };

        self.tracks_of(album_id)
            .filter_map(|track| track.id.as_ref()?.local())
            .map(Path::to_path_buf)
            .collect()
    }

    /// The library tracks `paths` name, each once and in order, and how many paths named a file
    /// the library does not hold. A path is matched as written first, then by where it really
    /// leads, so a `..` or a folder reached through a link still finds its file. A path on a
    /// network share the library has nothing on is never touched, since Windows would sign in to
    /// whatever server it names.
    fn find_files(&self, paths: &[PathBuf]) -> (Vec<String>, usize) {
        let known: HashSet<&Path> = self
            .scanned
            .tracks
            .iter()
            .filter_map(|track| track.id.as_ref()?.local())
            .collect();
        // Resolving every library path costs a disk lookup each, so it waits for an entry that
        // the cheaper matches miss.
        let mut resolved: Option<HashMap<PathBuf, &Path>> = None;
        let mut shares: Option<HashSet<Share>> = None;
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        let mut skipped = 0;
        for path in paths {
            let id = known.get(path.as_path()).copied().or_else(|| {
                if let Some(share) = share_of(path) {
                    // a library on a drive letter shows its share only once it is resolved
                    let library = resolved.get_or_insert_with(|| resolve(&known));
                    let ours = shares.get_or_insert_with(|| {
                        let real = library.keys().map(PathBuf::as_path);
                        real.chain(known.iter().copied())
                            .filter_map(share_of)
                            .collect()
                    });
                    if !ours.contains(&share) {
                        return None;
                    }
                }
                let real = std::fs::canonicalize(path).ok()?;
                known.get(real.as_path()).copied().or_else(|| {
                    resolved
                        .get_or_insert_with(|| resolve(&known))
                        .get(&real)
                        .copied()
                })
            });
            match id {
                Some(file) if seen.insert(file) => {
                    found.push(TrackId::Local(file.to_path_buf()).to_string())
                }
                Some(_) => {}
                None => skipped += 1,
            }
        }
        (found, skipped)
    }

    /// One album's tracks in playing order. The scan keeps every track in the order the
    /// folders were walked, which is not the order an album is meant to be heard in.
    fn album_songs(&self, album_id: &str) -> Vec<Track> {
        let mut tracks: Vec<Track> = self.tracks_of(album_id).cloned().collect();
        tracks.sort_by(in_album);
        tracks
    }

    /// Every song on the artist's own albums, whoever the song itself credits, then their songs on
    /// other albums. Both parts go from the newest album to the undated ones, each in playing
    /// order. A song kept in several files is listed once for each.
    fn songs_by(&self, artist_id: &str) -> Vec<Track> {
        let mut songs: Vec<_> = self
            .scanned
            .tracks
            .iter()
            .filter_map(|track| {
                let at = track
                    .album_id
                    .as_ref()
                    .and_then(|id| self.lookup.albums.get(id.as_str()).copied());
                let album = at.map(|at| &self.scanned.albums[at]);
                let own = album.is_some_and(|album| credits(&album.artist_refs, artist_id));
                if !own && !credits(&track.artist_refs, artist_id) {
                    return None;
                }
                let date = album.and_then(|album| album.release_date);
                // the album's place keeps two albums of one day apart
                Some(((!own, Reverse(date), at), track))
            })
            .collect();
        songs.sort_by(|(one, a), (other, b)| one.cmp(other).then_with(|| in_album(a, b)));
        songs.into_iter().map(|(_, track)| track.clone()).collect()
    }
}

/// Whether `artists` name the artist `id`.
fn credits(artists: &[ArtistRef], id: &str) -> bool {
    artists
        .iter()
        .any(|artist| artist.id.as_ref().map(ItemId::as_str) == Some(id))
}

/// The playing order of two songs of one album.
fn in_album(a: &Track, b: &Track) -> Ordering {
    (a.disc_number, a.track_number, &a.name).cmp(&(b.disc_number, b.track_number, &b.name))
}

/// A stored playlist as the app shows it. Its cover is the picture the listener gave it, or
/// else the cover of its first song that has one.
fn playlist_from(stored: Stored, tracks: &[impl Borrow<Track>]) -> Playlist {
    let fallback = tracks
        .iter()
        .find_map(|track| track.borrow().cover.as_deref().map(str::to_owned));
    let (cover, cover_origin) = match stored.cover {
        Some(path) => (
            Some(format!("file://{}", path.display())),
            CoverOrigin::Own { fallback },
        ),
        None => (fallback, CoverOrigin::Provider),
    };
    Playlist {
        revision: None,
        id: ItemId::local(stored.id),
        name: stored.name,
        owner: String::new(),
        owner_id: String::new(),
        owned: true,
        collaborative: false,
        blend: false,
        public: false,
        cover,
        cover_origin,
        track_count: tracks.len() as u32,
        modified_at: Some(stored.modified_at / 1_000),
        read_only: false,
    }
}

#[async_trait]
impl MusicApi for LocalClient {
    fn scan_report(&self) -> ScanReport {
        self.scanned.report.clone()
    }

    fn share_url(&self, kind: MediaKind, id: &str) -> Option<String> {
        match kind {
            MediaKind::Track => {
                let path = wire::path_from_track_id(id)?;
                Some(format!("file://{}", path.display()))
            }
            MediaKind::Album => {
                let track = self.tracks_of(id).next()?;
                let dir = track.id.as_ref()?.local()?.parent()?;
                Some(format!("file://{}", dir.display()))
            }
            MediaKind::Artist | MediaKind::Playlist => None,
        }
    }

    async fn profile(&self) -> Result<UserProfile> {
        Ok(UserProfile {
            id: "local".to_owned(),
            display_name: "Local Files".to_owned(),
            ..UserProfile::default()
        })
    }

    /// The artist's songs as [`LocalClient::songs_by`] orders them, since no file tells how popular
    /// it is, and their own albums, newest first.
    async fn artist(&self, artist_id: &str) -> Result<Artist> {
        let scanned = &self.scanned;
        let artist = self
            .artist_by_id(artist_id)
            .cloned()
            .ok_or_else(|| anyhow!("cannot find local artist {artist_id}"))?;
        let albums: Vec<Album> = scanned
            .albums
            .iter()
            .filter(|album| credits(&album.artist_refs, artist_id))
            .cloned()
            .collect();
        Ok(Artist {
            upcoming_release: None,
            name: artist.name,
            cover_large: artist.cover,
            banner: scanned.banners.get(artist_id).cloned(),
            biography: None,
            monthly_listeners: None,
            followers: None,
            top_tracks: self.songs_by(artist_id),
            albums: music::newest_first(albums),
        })
    }

    /// Every file of the artist's songs, a guest song among the albums of its year as well.
    async fn all_artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let mut songs = self.songs_by(artist_id);
        songs.sort_by_key(|song| {
            let at = song.album_id.as_ref();
            let at = at.and_then(|id| self.lookup.albums.get(id.as_str()));
            Reverse(at.and_then(|&at| self.scanned.albums[at].release_date))
        });
        Ok(songs)
    }

    /// The albums the artist only appears on: a track of theirs sits on it, but the album is
    /// credited to someone else. Newest first.
    async fn artist_catalogue(&self, artist_id: &str, _known: &[Track]) -> Result<ArtistCatalogue> {
        let scanned = &self.scanned;
        let guested: HashSet<&str> = scanned
            .tracks
            .iter()
            .filter(|track| credits(&track.artist_refs, artist_id))
            .filter_map(|track| track.album_id.as_ref().map(ItemId::as_str))
            .collect();
        let appears_on: Vec<Album> = scanned
            .albums
            .iter()
            .filter(|album| {
                guested.contains(album.id.as_str()) && !credits(&album.artist_refs, artist_id)
            })
            .cloned()
            .collect();
        Ok(ArtistCatalogue {
            appears_on: music::newest_first(appears_on),
            ..ArtistCatalogue::default()
        })
    }

    async fn artist_profile(&self, artist_id: &str) -> Result<ArtistProfile> {
        let artist = self
            .artist_by_id(artist_id)
            .cloned()
            .ok_or_else(|| anyhow!("cannot find local artist {artist_id}"))?;
        Ok(ArtistProfile {
            name: artist.name,
            cover_large: artist.cover,
            biography: None,
        })
    }

    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>> {
        Ok(ids
            .into_iter()
            .filter_map(|id| {
                let portrait = self.scanned.portraits.get(&id)?;
                Some((id.clone(), portrait.clone()))
            })
            .collect())
    }

    async fn saved_tracks(&self) -> Result<Vec<Track>> {
        let starred = self.store.starred(Starred::Tracks)?;
        let mut seen = HashSet::new();
        Ok(starred
            .into_iter()
            .filter_map(|(id, added_at)| {
                let mut track = self.local_track(&id)?.clone();
                if !seen.insert(track.id.clone()) {
                    return None;
                }
                track.added_at = Some(added_at);
                Some(track)
            })
            .collect())
    }

    async fn all_tracks(&self) -> Result<Vec<Track>> {
        Ok(self.scanned.tracks.clone())
    }

    async fn set_track_saved(&self, track_id: &str, saved: bool) -> Result<()> {
        self.pending_tracks
            .settle(&self.current_id(track_id), saved, |ids, saved| {
                self.write_tracks_saved(ids, saved)
            })
            .await
    }

    async fn track(&self, track_id: &str) -> Result<Track> {
        let track_id = self.current_id(track_id);
        self.track_by_id(&track_id)
            .cloned()
            .ok_or_else(|| anyhow!("cannot find local track {track_id}"))
    }

    /// Everyone the file's tags credit, read from the file on a blocking thread, since a share
    /// can take a while to answer.
    async fn credits(&self, track_id: &str) -> Result<Vec<music::Credit>> {
        let track_id = self.current_id(track_id);
        let path = crate::wire::path_from_track_id(&track_id)
            .with_context(|| format!("{track_id} is no local file"))?
            .to_path_buf();
        Ok(tokio::task::spawn_blocking(move || crate::wire::credits(&path)).await?)
    }

    /// Every playlist with its count and cover, from one read of all their tracks.
    async fn playlists(&self) -> Result<Vec<Playlist>> {
        let listed = self.store.list()?;
        let mut tracks = self.store.every_track().unwrap_or_else(|error| {
            log::warn!("local: cannot read the songs of the playlists: {error:#}");
            HashMap::new()
        });
        Ok(listed
            .into_iter()
            .map(|stored| {
                let ids = tracks.remove(&stored.id).unwrap_or_default();
                playlist_from(stored, &self.resolved(&ids))
            })
            .collect())
    }

    async fn create_playlist(&self, name: &str) -> Result<String> {
        self.store.create(name)
    }

    async fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<()> {
        self.store.rename(playlist_id, name)
    }

    async fn delete_playlist(&self, playlist_id: &str) -> Result<()> {
        let cover = self.store.set_cover(playlist_id, None)?;
        self.store.delete(playlist_id)?;
        discard(cover);
        Ok(())
    }

    async fn remove_playlist_from_library(&self, _playlist_id: &str) -> Result<()> {
        Err(anyhow!(NOT_SUPPORTED))
    }

    async fn add_playlist_to_library(&self, _playlist_id: &str) -> Result<()> {
        Err(anyhow!(NOT_SUPPORTED))
    }

    async fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.store.add(playlist_id, &self.current_id(track_id))
    }

    async fn add_tracks_to_playlist(&self, playlist_id: &str, track_ids: &[String]) -> Result<()> {
        let ids: Vec<String> = track_ids.iter().map(|id| self.current_id(id)).collect();
        self.store.extend(playlist_id, &ids)
    }

    async fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.store.remove(
            playlist_id,
            &self.aliases(&self.current_id(track_id), false),
        )
    }

    async fn remove_tracks_from_playlist(
        &self,
        playlist_id: &str,
        track_ids: &[String],
    ) -> Result<()> {
        let ids: Vec<String> = track_ids
            .iter()
            .flat_map(|id| self.aliases(&self.current_id(id), false))
            .collect();
        self.store.remove(playlist_id, &ids)
    }

    async fn saved_albums(&self) -> Result<Vec<Album>> {
        let starred = self.store.starred(Starred::Albums)?;
        let mut seen = HashSet::new();
        Ok(starred
            .into_iter()
            .filter_map(|(id, added_at)| {
                let mut album = self.local_album(&id)?.clone();
                if !seen.insert(album.id.clone()) {
                    return None;
                }
                album.added_at = Some(added_at);
                Some(album)
            })
            .collect())
    }

    async fn all_albums(&self) -> Result<Vec<Album>> {
        Ok(self.scanned.albums.clone())
    }

    async fn set_album_saved(&self, album_id: &str, saved: bool) -> Result<()> {
        self.pending_albums
            .settle(&self.current_album_id(album_id), saved, |ids, saved| {
                self.write_albums_saved(ids, saved)
            })
            .await
    }

    async fn saved_artists(&self) -> Result<Vec<SavedArtist>> {
        let starred = self.store.starred(Starred::Artists)?;
        Ok(starred
            .into_iter()
            .filter_map(|(id, added_at)| {
                let mut artist = self.artist_by_id(&id).cloned()?;
                artist.added_at = Some(added_at);
                Some(artist)
            })
            .collect())
    }

    async fn all_artists(&self) -> Result<Vec<SavedArtist>> {
        Ok(self.scanned.artists.clone())
    }

    async fn set_artist_saved(&self, artist_id: &str, saved: bool) -> Result<()> {
        self.pending_artists
            .settle(artist_id, saved, |ids, saved| {
                self.store.set_starred(Starred::Artists, ids, saved)
            })
            .await
    }

    async fn album(&self, album_id: &str) -> Result<AlbumDetail> {
        let album_id = self.current_album_id(album_id);
        let album = self
            .album_by_id(&album_id)
            .cloned()
            .ok_or_else(|| anyhow!("cannot find local album {album_id}"))?;
        Ok(AlbumDetail {
            album,
            tracks: self.album_songs(&album_id),
            release_at: None,
        })
    }

    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        Ok(self.album_songs(&self.current_album_id(album_id)))
    }

    /// The versions the MusicBrainz tags or the names tell, then every other album by any of the
    /// page's artists, one artist after another in the order the album credits them, and each
    /// artist's albums newest first. Nothing here knows one artist from another beyond the tags,
    /// so similarity stays out.
    async fn album_catalogue(
        &self,
        album_id: &str,
        _artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        let album_id = self.current_album_id(album_id);
        let Some(page) = self.album_by_id(&album_id) else {
            return Ok(AlbumCatalogue::default());
        };
        let artists: Vec<&str> = page
            .artist_refs
            .iter()
            .filter_map(|artist| artist.id.as_ref().map(ItemId::as_str))
            .collect();
        let listing: Vec<Album> = self
            .scanned
            .albums
            .iter()
            .filter(|album| {
                artists
                    .iter()
                    .any(|artist| credits(&album.artist_refs, artist))
            })
            .cloned()
            .collect();
        // Names tie albums of these artists alone, while a release group reaches past them.
        let groups: HashSet<&str> = listing
            .iter()
            .chain([page])
            .filter_map(|album| self.release_group(album.id.as_str()))
            .collect();
        let listed: HashSet<&ItemId> = listing
            .iter()
            .chain([page])
            .map(|album| &album.id)
            .collect();
        let grouped: Vec<_> = self
            .scanned
            .albums
            .iter()
            .filter_map(|album| {
                let group = self.release_group(album.id.as_str());
                let near = group.is_some_and(|group| groups.contains(group));
                (near || listed.contains(&album.id))
                    .then(|| (group.map(str::to_owned), album.clone()))
            })
            .collect();
        let versions = editions::grouped_versions(&grouped, &page.id);

        let mut others = editions::distinct(listing);
        others.retain(|album| {
            album.id != page.id && versions.iter().all(|version| version.id != album.id)
        });
        let mut also_like = Vec::new();
        for artist in artists {
            let (theirs, rest) = others
                .into_iter()
                .partition(|album| credits(&album.artist_refs, artist));
            also_like.extend(music::newest_first(theirs));
            others = rest;
        }
        Ok(AlbumCatalogue {
            versions,
            also_like,
            similar: Vec::new(),
        })
    }

    async fn playlist(&self, playlist_id: &str) -> Result<PlaylistDetail> {
        self.assemble(playlist_id)
    }

    async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>> {
        Ok(self.listed(&self.store.tracks(playlist_id)?))
    }

    async fn playlist_covers(&self, playlist_id: &str, wanted: usize) -> Result<Vec<String>> {
        let tracks = self.listed(&self.store.tracks(playlist_id)?);
        Ok(distinct_covers(&tracks, wanted.max(COVERS)))
    }

    async fn search(&self, query: &str) -> Result<Vec<Track>> {
        let query = query.to_lowercase();
        let mut folded = String::new();
        Ok(self
            .scanned
            .tracks
            .iter()
            .filter(|track| {
                [&*track.name, &*track.artists, &*track.album]
                    .into_iter()
                    .any(|text| holds(text, &query, &mut folded))
            })
            .cloned()
            .collect())
    }

    async fn search_albums(&self, query: &str) -> Result<Vec<Album>> {
        let query = query.to_lowercase();
        let mut folded = String::new();
        Ok(self
            .scanned
            .albums
            .iter()
            .filter(|album| {
                [&album.name, &album.artists]
                    .into_iter()
                    .any(|text| holds(text, &query, &mut folded))
            })
            .cloned()
            .collect())
    }

    async fn search_playlists(&self, query: &str) -> Result<Vec<Playlist>> {
        let query = query.to_lowercase();
        Ok(self
            .playlists()
            .await?
            .into_iter()
            .filter(|playlist| playlist.name.to_lowercase().contains(&query))
            .collect())
    }

    async fn genres(&self) -> Result<Vec<Genre>> {
        let scanned = &self.scanned;
        let mut genres = HashMap::new();
        for track in &scanned.tracks {
            for tag in &track.meta.tags {
                let genre = genres.entry(tag.to_lowercase()).or_insert_with(|| Genre {
                    id: ItemId::local(format!("{LOCAL_GENRE_PREFIX}{}", tag.to_lowercase())),
                    name: tag.clone(),
                    cover: None,
                });
                if genre.cover.is_none() {
                    genre.cover = track.cover.as_deref().map(str::to_owned);
                }
            }
        }
        let mut genres: Vec<Genre> = genres.into_values().collect();
        genres.sort_by_cached_key(|genre| genre.name.to_lowercase());
        Ok(genres)
    }

    async fn genre(&self, genre_id: &str) -> Result<GenreDetail> {
        let tag = genre_id
            .strip_prefix(LOCAL_GENRE_PREFIX)
            .ok_or_else(|| anyhow!("{genre_id} is not a local genre id"))?;
        let scanned = &self.scanned;
        let tracks: Vec<&Track> = scanned
            .tracks
            .iter()
            .filter(|track| {
                track
                    .meta
                    .tags
                    .iter()
                    .any(|name| name.to_lowercase() == tag)
            })
            .collect();
        let name = tracks
            .iter()
            .flat_map(|track| &track.meta.tags)
            .find(|name| name.to_lowercase() == tag)
            .cloned()
            .unwrap_or_else(|| tag.to_owned());
        let albums: HashSet<&str> = tracks
            .iter()
            .filter_map(|track| track.album_id.as_ref().map(ItemId::as_str))
            .collect();
        let mut sections = Vec::new();
        let items: Vec<GenreItem> = scanned
            .albums
            .iter()
            .filter(|album| albums.contains(album.id.as_str()))
            .cloned()
            .map(GenreItem::Album)
            .collect();
        if !items.is_empty() {
            sections.push(GenreSection {
                title: "nav-albums".to_owned(),
                items,
                more: None,
            });
        }
        if !tracks.is_empty() {
            sections.push(GenreSection {
                title: "search-songs".to_owned(),
                items: tracks.into_iter().cloned().map(GenreItem::Track).collect(),
                more: None,
            });
        }
        Ok(GenreDetail {
            name,
            featured: Vec::new(),
            sections,
        })
    }

    async fn home(&self) -> Result<HomeFeed> {
        let (tracks, albums) = (self.scanned.tracks.clone(), self.scanned.albums.clone());
        if tracks.is_empty() && albums.is_empty() {
            return Ok(HomeFeed::default());
        }

        let playable: Vec<Track> = tracks
            .into_iter()
            .filter(|t| t.playable && t.id.is_some())
            .collect();

        const PICKS_TARGET: usize = 30;
        let total = PICKS_TARGET.min(playable.len());
        let familiar_target = total / 2;

        let starred_ids = self.store.starred(Starred::Tracks).unwrap_or_default();
        let most_played_ids = self.store.most_played(PICKS_TARGET).unwrap_or_default();

        let mut familiar_candidates = Vec::new();
        let mut seen_ids = HashSet::new();

        for (id, _) in &starred_ids {
            if seen_ids.insert(id.clone()) {
                familiar_candidates.push(id.clone());
            }
        }
        for id in &most_played_ids {
            if seen_ids.insert(id.clone()) {
                familiar_candidates.push(id.clone());
            }
        }

        let mut familiar_tracks: Vec<Track> = familiar_candidates
            .into_iter()
            .filter_map(|id| playable.iter().find(|t| t.has_id(&id)).cloned())
            .collect();

        if familiar_tracks.len() > familiar_target {
            fastrand::shuffle(&mut familiar_tracks);
            familiar_tracks.truncate(familiar_target);
        }

        let familiar_set: HashSet<&TrackId> = familiar_tracks
            .iter()
            .filter_map(|t| t.id.as_ref())
            .collect();

        let mut random_pool: Vec<Track> = playable
            .iter()
            .filter(|t| t.id.as_ref().is_none_or(|id| !familiar_set.contains(id)))
            .cloned()
            .collect();
        fastrand::shuffle(&mut random_pool);

        let random_count = total.saturating_sub(familiar_tracks.len());
        let random_tracks: Vec<Track> = random_pool.into_iter().take(random_count).collect();

        let mut quick_tracks = familiar_tracks;
        quick_tracks.extend(random_tracks);
        fastrand::shuffle(&mut quick_tracks);

        let mut sections = Vec::new();

        // A date is spelled year first, so the text sorts by time.
        let mut newest: Vec<(String, &Album)> = albums
            .iter()
            .filter_map(|album| Some((album.release_date?.to_string(), album)))
            .collect();
        newest.sort_by(|(left, _), (right, _)| right.cmp(left));
        if !newest.is_empty() {
            sections.push(GenreSection {
                title: "home-newest-releases".to_owned(),
                items: newest
                    .into_iter()
                    .take(15)
                    .map(|(_, album)| GenreItem::Album(album.clone()))
                    .collect(),
                more: None,
            });
        }

        let mut recent_albums = albums.clone();
        recent_albums.sort_by_key(|album| std::cmp::Reverse(album.added_at.unwrap_or(i64::MIN)));
        let recent_items: Vec<GenreItem> = recent_albums
            .into_iter()
            .take(15)
            .map(GenreItem::Album)
            .collect();
        if !recent_items.is_empty() {
            sections.push(GenreSection {
                title: "home-recently-added".to_owned(),
                items: recent_items,
                more: None,
            });
        }

        let playlists = self.playlists().await.unwrap_or_default();
        if !playlists.is_empty() {
            sections.push(GenreSection {
                title: "nav-playlists".to_owned(),
                items: playlists
                    .into_iter()
                    .take(15)
                    .map(GenreItem::Playlist)
                    .collect(),
                more: None,
            });
        }

        let starred_albums = self.saved_albums().await.unwrap_or_default();
        if !starred_albums.is_empty() {
            sections.push(GenreSection {
                title: "home-favorite-albums".to_owned(),
                items: starred_albums
                    .into_iter()
                    .take(15)
                    .map(GenreItem::Album)
                    .collect(),
                more: None,
            });
        }

        let mut artists = self.scanned.artists.clone();
        if !artists.is_empty() {
            fastrand::shuffle(&mut artists);
            sections.push(GenreSection {
                title: "home-artists".to_owned(),
                items: artists
                    .into_iter()
                    .take(15)
                    .map(GenreItem::Artist)
                    .collect(),
                more: None,
            });
        }

        if albums.len() > 15 {
            let mut explore_albums = albums.clone();
            fastrand::shuffle(&mut explore_albums);
            sections.push(GenreSection {
                title: "home-collection-albums".to_owned(),
                items: explore_albums
                    .into_iter()
                    .take(15)
                    .map(GenreItem::Album)
                    .collect(),
                more: None,
            });
        }

        let listen_again = quick_tracks
            .iter()
            .take(10)
            .cloned()
            .map(GenreItem::Track)
            .collect();

        Ok(HomeFeed {
            listen_again,
            quick_picks: Some(quick_tracks),
            sections,
        })
    }
}

#[async_trait]
impl PlaylistCovers for LocalClient {
    /// Keeps the cover as a JPEG in Sonora's data folder, named afresh on every change so an
    /// image cache keyed by the path never shows the old one.
    async fn edit_playlist_appearance(
        &self,
        playlist_id: &str,
        name: Option<&str>,
        image: Option<&[u8]>,
    ) -> Result<Option<String>> {
        self.store.one(playlist_id)?;
        let written = match image {
            Some(image) => {
                let jpeg = cover::square_jpeg(image, COVER_LIMITS)?;
                let path = cover_path(playlist_id);
                let folder = path.parent().context("cannot place a playlist cover")?;
                std::fs::create_dir_all(folder).context("cannot create the covers folder")?;
                std::fs::write(&path, jpeg).context("cannot write the playlist cover")?;
                Some(path)
            }
            None => None,
        };
        match self.store.set_cover(playlist_id, written.as_deref()) {
            Ok(previous) => discard(previous),
            Err(error) => {
                discard(written);
                return Err(error);
            }
        }
        if let Some(name) = name {
            self.rename_playlist(playlist_id, name).await?;
        }
        Ok(music::features::current_cover(self, playlist_id).await)
    }
}

#[async_trait]
impl PlaylistOrder for LocalClient {
    /// Counts the moves in the tracks the library still holds, so a stored track whose file has
    /// gone keeps its place among the others.
    async fn reorder_playlist(
        &self,
        playlist_id: &str,
        seen: &[String],
        wanted: &[String],
    ) -> Result<()> {
        let mut stored = self.store.tracks(playlist_id)?;
        let held = self.held(&stored);
        let listed: Vec<Option<&str>> = held
            .iter()
            .map(|&index| Some(stored[index].as_str()))
            .collect();
        order::confirm(&listed, seen)?;
        let steps = order::moves(seen, wanted)?;
        for placement in order::placements(stored.len(), &held, &steps)? {
            order::move_item(&mut stored, placement.from, placement.to());
        }
        self.store.reorder(playlist_id, &stored)
    }
}

#[async_trait]
impl TagEditing for LocalClient {
    async fn track_tags(&self, track_id: &str) -> Result<TrackTags> {
        let track_id = self.current_id(track_id);
        let path = wire::path_from_track_id(&track_id)
            .ok_or_else(|| anyhow!("{track_id} is not a local track id"))?;
        tags::read(path)
    }

    async fn set_track_tags(
        &self,
        track_id: &str,
        updated: TrackTags,
        keep_dates: bool,
    ) -> Result<()> {
        let track_id = self.current_id(track_id);
        let path = wire::path_from_track_id(&track_id)
            .ok_or_else(|| anyhow!("{track_id} is not a local track id"))?;
        let date_changed = tags::read(path)?.date != updated.date;
        let album_tracks = date_changed.then(|| self.album_track_paths(&track_id));

        tags::rewrite(path, keep_dates, |path| tags::write(path, &updated))?;
        let mut written = vec![path.to_path_buf()];
        if let Some(album_tracks) = album_tracks {
            for sibling in album_tracks.into_iter().filter(|sibling| sibling != path) {
                tags::rewrite(&sibling, keep_dates, |sibling| {
                    tags::write_date(sibling, &updated.date)
                })?;
                written.push(sibling);
            }
        }
        // A file written in place leaves its folder's time alone, and with `keep_dates` its own
        // time too, so the next scan would trust the old tags. Dropping the rows here is what
        // makes it read them again.
        self.index.forget(&written);
        Ok(())
    }
}

#[async_trait]
impl FileDeletion for LocalClient {
    async fn delete_track_file(&self, track_id: &str) -> Result<()> {
        let track_id = self.current_id(track_id);
        let path = wire::path_from_track_id(&track_id)
            .ok_or_else(|| anyhow!("{track_id} is not a local track id"))?;

        // a file that cannot be found may sit on an unplugged drive, so its references stay
        std::fs::remove_file(path).with_context(|| format!("cannot delete {}", path.display()))?;
        self.store.forget_track(&self.aliases(&track_id, false))
    }
}

#[async_trait]
impl PlaylistFiles for LocalClient {
    /// Reads a playlist file, or gathers a whole folder of music. Either way only tracks the
    /// library already holds go in, so a file the scan never took is counted rather than stored.
    async fn import_playlist(&self, path: &Path) -> Result<ImportedPlaylist> {
        let folder = path.is_dir();
        let (found, skipped) = match folder {
            true => self.find_files(&audio_files(path)),
            false => {
                let bytes = std::fs::read(path)
                    .with_context(|| format!("cannot read {}", path.display()))?;
                let beside = path.parent().unwrap_or_else(|| Path::new(""));
                self.find_files(&m3u::read(&bytes, beside))
            }
        };
        // A folder is named by itself, while a playlist file drops its extension.
        let named = match folder {
            true => path.file_name(),
            false => path.file_stem(),
        };
        let name = named
            .map(|name| name.to_string_lossy().trim().to_owned())
            .unwrap_or_default();
        if found.is_empty() {
            return Ok(ImportedPlaylist {
                playlist: None,
                name,
                skipped,
            });
        }
        let id = self.store.create(&name)?;
        self.store.extend(&id, &found)?;
        Ok(ImportedPlaylist {
            playlist: Some(self.assemble(&id)?.playlist),
            name,
            skipped,
        })
    }

    async fn export_playlist(&self, playlist_id: &str, path: &Path) -> Result<()> {
        let tracks = self.listed(&self.store.tracks(playlist_id)?);
        let folder = path.parent().unwrap_or_else(|| Path::new(""));
        std::fs::write(path, m3u::write(&tracks, folder))
            .with_context(|| format!("cannot write {}", path.display()))
    }
}

/// Every music file under `folder`, those in folders inside it included, in path order. That
/// order plays a folder of albums the way its files are laid out, and it uses the scan's own
/// notion of a music file, so a file turned up here that the library does not hold is one the
/// scan left out rather than one this walk invented.
fn audio_files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    gather(folder, &mut scan::Links::default(), &mut found);
    found
}

/// Adds the music files of `folder`, and of every folder inside it, to `found`. A folder that
/// cannot be read contributes nothing and is logged: a playlist of what was reachable is worth
/// more than no playlist at all.
fn gather(folder: &Path, links: &mut scan::Links, found: &mut Vec<PathBuf>) {
    let listing = match std::fs::read_dir(folder) {
        Ok(listing) => listing,
        Err(error) => {
            log::warn!("local: cannot read folder {}: {error}", folder.display());
            return;
        }
    };
    let mut here: Vec<(PathBuf, bool)> = listing
        .flatten()
        .map(|entry| {
            let path = entry.path();
            let folder = scan::is_folder(&entry, &path);
            (path, folder)
        })
        .collect();
    here.sort();
    for (path, folder) in here {
        match folder {
            true if links.opens(&path) => gather(&path, links, found),
            true => {}
            false if scan::is_audio_file(&path) => found.push(path),
            false => {}
        }
    }
}

/// The server and the name of a Windows network share, in lowercase.
pub(super) type Share = (String, String);

/// The network share `path` lies on. Only Windows reads one out of a path, so it is `None`
/// anywhere else.
pub(super) fn share_of(path: &Path) -> Option<Share> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let lower = |part: &OsStr| part.to_string_lossy().to_lowercase();
    match prefix.kind() {
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            Some((lower(server), lower(share)))
        }
        // `\\?\` and `\\.\` reach a share by more names than can be listed here
        Prefix::DeviceNS(name) | Prefix::Verbatim(name) => Some((String::new(), lower(name))),
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => None,
    }
}

/// The library's tracks by where each file really is, for matching a path that reaches a file
/// another way. A file that cannot be resolved is left out.
fn resolve<'a>(known: &HashSet<&'a Path>) -> HashMap<PathBuf, &'a Path> {
    known
        .iter()
        .filter_map(|&file| Some((std::fs::canonicalize(file).ok()?, file)))
        .collect()
}

/// Whether `text` holds `query`, which is already lowercase, as `text.to_lowercase()` would.
/// ASCII text, which is most of a library, is lowercased into `folded`, a buffer one search
/// reuses for every title, artist and album, so a keystroke allocates nothing for it.
fn holds(text: &str, query: &str, folded: &mut String) -> bool {
    match text.is_ascii() {
        true => {
            folded.clear();
            folded.push_str(text);
            folded.make_ascii_lowercase();
            folded.contains(query)
        }
        false => text.to_lowercase().contains(query),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_share_is_told_by_its_server_and_name_however_it_is_written() {
        let nas = Some(("nas".to_owned(), "music".to_owned()));
        assert_eq!(share_of(Path::new(r"\\NAS\Music\a.flac")), nas);
        assert_eq!(share_of(Path::new(r"\\?\UNC\nas\music\a.flac")), nas);
        assert_eq!(share_of(Path::new(r"C:\Music\a.flac")), None);
        assert_ne!(share_of(Path::new(r"\\evil.example\music\a.flac")), nas);
    }

    fn test_track(id: &str, name: &str, artists: &str, album: &str) -> Track {
        Track {
            id: Some(TrackId::from(id)),
            name: name.to_owned(),
            playable: true,
            artists: artists.into(),
            artist_refs: [ArtistRef {
                name: artists.to_owned(),
                id: None,
                channel: false,
            }]
            .into(),
            album: album.into(),
            album_id: None,
            cover: None,
            duration: Duration::from_secs(180),
            added_at: None,
            popularity: 50,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            ..Track::default()
        }
    }

    /// The editor offers to take a cover off only when it is the listener's own, and shows the
    /// first song's cover as what the playlist goes back to.
    #[test]
    fn playlist_cover_is_own_only_with_a_stored_picture() {
        let bare = test_track("/music/a.mp3", "A", "X", "Album");
        let mut covered = test_track("/music/b.mp3", "B", "X", "Album");
        covered.cover = Some("file:///art/b.jpg".into());
        let tracks = [bare, covered];
        let stored = |cover: Option<&str>| Stored {
            id: "lab".to_owned(),
            name: "Lab".to_owned(),
            modified_at: 0,
            cover: cover.map(PathBuf::from),
        };

        let plain = playlist_from(stored(None), &tracks);
        assert_eq!(plain.cover.as_deref(), Some("file:///art/b.jpg"));
        assert_eq!(plain.cover_origin, CoverOrigin::Provider);

        let own = playlist_from(stored(Some("/covers/lab.jpg")), &tracks);
        assert_eq!(own.cover.as_deref(), Some("file:///covers/lab.jpg"));
        assert_eq!(
            own.cover_origin,
            CoverOrigin::Own {
                fallback: Some("file:///art/b.jpg".to_owned())
            }
        );
    }

    #[tokio::test]
    async fn home_feed_quick_picks_mixes_starred_played_and_random() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let db = Database::at(dir.join("state.sqlite"));
        let cache = storage::Cache::at(dir.join("cache.sqlite"));
        let index = Index::new(cache);

        let mut tracks = Vec::new();
        for i in 0..20 {
            tracks.push(test_track(
                &format!("local:{i}"),
                &format!("Track {i}"),
                &format!("Artist {}", i % 5),
                "Album",
            ));
        }

        let scanned = Scanned {
            tracks,
            albums: vec![],
            portraits: HashMap::new(),
            banners: HashMap::new(),
            artists: vec![],
            report: ScanReport::default(),
        };

        let client = LocalClient::new(scanned, db.clone(), index);

        // Star track 0 and 1
        client.set_track_saved("local:0", true).await.unwrap();
        client.set_track_saved("local:1", true).await.unwrap();

        // Record a play for track 2 in plays table
        {
            let conn = db.open().unwrap();
            conn.execute(
                "INSERT INTO plays (scope, provider, track_id, played_at, name, playable, artists, artist_refs, album, album_id, cover, duration_ms, explicit)
                 VALUES ('youtube:youtube-guest', 'local', 'local:2', 1000, 'Track 2', 1, 'Artist 2', '[]', 'Album', NULL, NULL, 180000, 0)",
                [],
            ).unwrap();
        }

        let feed = client.home().await.unwrap();
        let quick = feed.quick_picks.expect("quick picks present");
        assert_eq!(quick.len(), 20);

        // Starred tracks (0, 1) and most played track (2) should be present
        for id in ["local:0", "local:1", "local:2"] {
            assert!(quick.iter().any(|track| track.has_id(id)));
        }
    }

    #[tokio::test]
    async fn playlist_add_ignores_duplicates_without_changing_order_or_count() {
        let root = tempfile::tempdir().unwrap();
        let db = Database::at(root.path().join("state.sqlite"));
        let index = Index::new(storage::Cache::at(root.path().join("cache.sqlite")));
        let album = ItemId::local("album");
        let tracks = ["local:existing", "local:b", "local:a"]
            .into_iter()
            .zip([2, 3, 1])
            .map(|(id, number)| Track {
                album_id: Some(album.clone()),
                track_number: number,
                ..test_track(id, id, "Artist", "Album")
            })
            .collect();
        let client = LocalClient::new(
            Scanned {
                tracks,
                albums: vec![],
                portraits: HashMap::new(),
                banners: HashMap::new(),
                artists: vec![],
                report: ScanReport::default(),
            },
            db,
            index,
        );
        let add = async |id: &str, ids: &[&str]| {
            let ids: Vec<_> = ids.iter().map(|id| (*id).to_owned()).collect();
            client.add_tracks_to_playlist(id, &ids).await.unwrap();
        };
        let check = async |id: &str, expected: &[&str]| {
            let detail = client.playlist(id).await.unwrap();
            assert_eq!(detail.playlist.track_count as usize, expected.len());
            let listed: Vec<_> = detail
                .tracks
                .into_iter()
                .map(|t| t.id.unwrap().to_string())
                .collect();
            assert_eq!(listed, expected);
        };
        let id = client.create_playlist("Mix").await.unwrap();
        add(&id, &["local:existing"]).await;
        add(&id, &["local:existing"]).await;
        check(&id, &["local:existing"]).await;
        add(&id, &["local:existing", "local:a", "local:a", "local:b"]).await;
        check(&id, &["local:existing", "local:a", "local:b"]).await;

        let id = client.create_playlist("Album mix").await.unwrap();
        add(&id, &["local:existing"]).await;
        let songs = client.album_tracks(album.as_str()).await.unwrap();
        let ids: Vec<_> = songs
            .into_iter()
            .map(|t| t.id.unwrap().to_string())
            .collect();
        client.add_tracks_to_playlist(&id, &ids).await.unwrap();
        check(&id, &["local:existing", "local:a", "local:b"]).await;
    }

    #[tokio::test]
    async fn moves_a_playlist_track_down_and_up_and_keeps_the_order() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let db = Database::at(dir.join("state.sqlite"));
        let index = Index::new(storage::Cache::at(dir.join("cache.sqlite")));
        let tracks = (0..4)
            .map(|i| {
                test_track(
                    &format!("local:{i}"),
                    &format!("Track {i}"),
                    "Artist",
                    "Album",
                )
            })
            .collect();
        let scanned = Scanned {
            tracks,
            albums: vec![],
            portraits: HashMap::new(),
            banners: HashMap::new(),
            artists: vec![],
            report: Default::default(),
        };
        let client = LocalClient::new(scanned, db.clone(), index);
        let id = client.create_playlist("Mix").await.unwrap();
        // local:gone names a file the library no longer holds, so the listing leaves it out
        let stored: Vec<String> = ["local:0", "local:gone", "local:1", "local:2", "local:3"]
            .map(str::to_owned)
            .to_vec();
        client.store.extend(&id, &stored).unwrap();
        let listed = async |client: &LocalClient| -> Vec<String> {
            let detail = client.playlist(&id).await.unwrap();
            detail
                .tracks
                .into_iter()
                .filter_map(|track| track.id.map(|id| id.to_string()))
                .collect()
        };

        let moved = |shown: &[String], from: usize, to: usize| {
            let mut wanted = shown.to_vec();
            order::move_item(&mut wanted, from, to);
            wanted
        };
        let shown = listed(&client).await;
        client
            .reorder_playlist(&id, &shown, &moved(&shown, 0, 2))
            .await
            .unwrap();
        assert_eq!(
            listed(&client).await,
            ["local:1", "local:2", "local:0", "local:3"]
        );

        let shown = listed(&client).await;
        client
            .reorder_playlist(&id, &shown, &moved(&shown, 3, 0))
            .await
            .unwrap();
        assert_eq!(
            listed(&client).await,
            ["local:3", "local:1", "local:2", "local:0"]
        );
        // the missing file stays put, and the moved track goes in front of the next listed row
        assert_eq!(
            client.store.tracks(&id).unwrap(),
            ["local:gone", "local:3", "local:1", "local:2", "local:0"]
        );

        // a listing that changed since the listener saw it moves nothing
        let stale = ["local:1", "local:2", "local:0", "local:3"].map(str::to_owned);
        assert!(
            client
                .reorder_playlist(&id, &stale, &moved(&stale, 1, 0))
                .await
                .is_err()
        );
        assert_eq!(
            listed(&client).await,
            ["local:3", "local:1", "local:2", "local:0"]
        );

        // a new client over the same database reads the kept order, as after a restart
        let index = Index::new(storage::Cache::at(dir.join("cache.sqlite")));
        let scanned = Scanned {
            tracks: (0..4)
                .map(|i| {
                    test_track(
                        &format!("local:{i}"),
                        &format!("Track {i}"),
                        "Artist",
                        "Album",
                    )
                })
                .collect(),
            albums: vec![],
            portraits: HashMap::new(),
            banners: HashMap::new(),
            artists: vec![],
            report: Default::default(),
        };
        let reopened = LocalClient::new(scanned, db, index);
        assert_eq!(
            listed(&reopened).await,
            ["local:3", "local:1", "local:2", "local:0"]
        );
    }

    #[tokio::test]
    async fn lists_an_artists_albums_newest_first() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let db = Database::at(dir.join("state.sqlite"));
        let index = Index::new(storage::Cache::at(dir.join("cache.sqlite")));
        let artist = ArtistRef {
            name: "Artist".to_owned(),
            id: Some(ItemId::local("artist")),
            channel: false,
        };
        let album = |id: &str, name: &str, date: &str| Album {
            id: ItemId::local(id),
            name: name.to_owned(),
            artist_refs: vec![artist.clone()],
            release_date: music::ReleaseDate::parse(date),
            ..Album::default()
        };
        // the scan lists albums by name
        let scanned = Scanned {
            tracks: vec![],
            albums: vec![
                album("a", "Alpha", "2001"),
                album("b", "Beta", "2019-03-01"),
                album("c", "Gamma", ""),
                album("d", "Delta", "2010"),
                album("e", "Epsilon", "2019-11-02"),
                album("f", "Zeta", "2010"),
            ],
            portraits: HashMap::new(),
            banners: HashMap::from([(
                "artist".to_owned(),
                "file:///music/Artist/banner.jpg".to_owned(),
            )]),
            artists: vec![SavedArtist {
                id: ItemId::local("artist"),
                name: "Artist".to_owned(),
                cover: None,
                added_at: None,
            }],
            report: Default::default(),
        };
        let client = LocalClient::new(scanned, db, index);
        let names = |albums: &[Album]| -> Vec<String> {
            albums.iter().map(|album| album.name.clone()).collect()
        };

        let page = client.artist("artist").await.unwrap();
        assert_eq!(
            page.banner.as_deref(),
            Some("file:///music/Artist/banner.jpg")
        );
        // a full date orders releases of one year, the same date keeps name order, and an album
        // without a date goes last
        assert_eq!(
            names(&page.albums),
            ["Epsilon", "Beta", "Delta", "Zeta", "Alpha", "Gamma"]
        );

        let more_by = client.album_catalogue("d", None).await.unwrap();
        assert_eq!(
            names(&more_by.also_like),
            ["Epsilon", "Beta", "Zeta", "Alpha", "Gamma"]
        );
    }

    /// Editions the names tell apart and one only its MusicBrainz tags tie to the album all show as
    /// versions, under ids that open their own pages, and stay out of the artist's other albums.
    #[tokio::test]
    async fn an_albums_versions_open_and_stay_out_of_the_other_albums() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("music");
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, album: &str, year: &str, group: &str| {
            let comments = [
                "ARTIST=Artist".to_owned(),
                "ALBUMARTIST=Artist".to_owned(),
                format!("TITLE={name}"),
                format!("ALBUM={album}"),
                format!("DATE={year}"),
                format!("MUSICBRAINZ_RELEASEGROUPID={group}"),
            ];
            let comments: Vec<&str> = comments.iter().map(String::as_str).collect();
            tags::tests::flac(&dir.join(format!("{name}.flac")), &comments);
        };
        file("1", "Sweet", "2024", "sweet");
        file("2", "Sweet (Deluxe)", "2025", "");
        file("3", "sweet fwd:", "2025", "sweet");
        file("4", "Other", "2020", "other");
        file("5", "Other (Live)", "2021", "");
        file("6", "Sweet - Single", "2024", "");
        // songs of several releases under one name are no version of any of them
        file("7", "Mix", "2019", "sweet");
        file("8", "Mix", "2019", "other");

        let index = Index::new(storage::Cache::at(root.path().join("cache.sqlite")));
        let scanned = {
            let _scanning = scan::tests::alone();
            scan::scan(std::slice::from_ref(&dir), root.path(), &index)
        };
        let db = Database::at(root.path().join("state.sqlite"));
        let client = LocalClient::new(scanned, db, index);
        let named = |name: &str| {
            let album = client.scanned.albums.iter().find(|it| it.name == name);
            album.unwrap().id.to_string()
        };
        let names = |albums: &[Album]| -> Vec<String> {
            albums.iter().map(|album| album.name.clone()).collect()
        };

        let page = client.album_catalogue(&named("Sweet"), None).await.unwrap();
        let versions = names(&page.versions);
        assert_eq!(versions, ["Sweet (Deluxe)", "sweet fwd:"]);
        assert_eq!(names(&page.also_like), ["Sweet - Single", "Other", "Mix"]);
        // every version leads to all the others, whatever ties it to them
        let deluxe = client
            .album_catalogue(&named("Sweet (Deluxe)"), None)
            .await
            .unwrap();
        assert_eq!(names(&deluxe.versions), ["Sweet", "sweet fwd:"]);
        for version in &page.versions {
            let opened = client.album(version.id.as_str()).await.unwrap();
            assert_eq!(opened.album, *version);
            assert_eq!(opened.tracks.len(), 1);
        }
    }

    /// A song of an artist's own album stays with them when its file credits "Artist feat. Guest"
    /// as one name, and a second take of a title is not left out.
    #[tokio::test]
    async fn an_artist_has_every_song_of_their_albums_and_the_guest_songs() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("music");
        std::fs::create_dir_all(&dir).unwrap();
        let song = |file_name: &str, title: &str, artist: &str, album: &str, date: &str| {
            let (album, owner) = album.split_once('/').unwrap();
            let number = file_name.trim_start_matches(char::is_alphabetic);
            tags::tests::flac(
                &dir.join(format!("{file_name}.flac")),
                &[
                    &format!("TITLE={title}"),
                    &format!("ARTIST={artist}"),
                    &format!("ALBUM={album}"),
                    &format!("ALBUMARTIST={owner}"),
                    &format!("DATE={date}"),
                    &format!("TRACKNUMBER={number}"),
                ],
            );
        };
        song("a2", "Second", "Artist", "Old/Artist", "2001");
        song("a10", "Tenth", "ARTIST", "Old/Artist", "2001");
        song("b1", "Second", "artist", "Stage/Artist", "2019-03-01");
        song(
            "b2",
            "Duet",
            "Artist feat. Guest",
            "Stage/Artist",
            "2019-03-01",
        );
        song("c1", "Same Day", "Artist", "Annex/Artist", "2019-03-01");
        song("d1", "Undated", "Artist", "Lost/Artist", "");
        song("e7", "Visit", "Artist", "Mix/Various Artists", "2024");
        song("e8", "Stranger", "Guest", "Mix/Various Artists", "2024");

        let index = Index::new(storage::Cache::at(root.path().join("cache.sqlite")));
        let scanned = {
            let _scanning = scan::tests::alone();
            scan::scan(std::slice::from_ref(&dir), root.path(), &index)
        };
        let db = Database::at(root.path().join("state.sqlite"));
        let client = LocalClient::new(scanned, db, index);

        let songs = client
            .all_artist_tracks(&wire::artist_id("Artist"))
            .await
            .unwrap();
        let titles: Vec<&str> = songs.iter().map(|song| song.name.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Visit", "Second", "Duet", "Same Day", "Second", "Tenth", "Undated"
            ]
        );
    }
}
