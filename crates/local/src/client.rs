use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use music::cover::{self, CoverLimits};
use music::order;
use music::{
    Album, AlbumCatalogue, AlbumDetail, Artist, ArtistCatalogue, ArtistProfile, Genre, GenreDetail,
    GenreItem, GenreSection, HomeFeed, ImportedPlaylist, LOCAL_GENRE_PREFIX, MediaKind, MusicApi,
    Playlist, PlaylistDetail, SavedArtist, ScanReport, Track, TrackId, TrackTags, UserProfile,
    distinct_covers,
};
use storage::Database;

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

/// The library a scan found, which never changes for the life of the client, with where each
/// track, album and artist sits in it by id.
pub struct LocalClient {
    scanned: Scanned,
    lookup: Lookup,
    store: Store,
    index: Index,
}

/// Positions in a scan's lists by id, built once so a lookup by id costs a hash rather than a
/// walk over the whole library. The first of two entries sharing an id wins, as a walk finds it.
#[derive(Default)]
struct Lookup {
    tracks: HashMap<TrackId, usize>,
    albums: HashMap<String, usize>,
    artists: HashMap<String, usize>,
    /// Each album's tracks in scan order.
    album_tracks: HashMap<String, Vec<usize>>,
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
                    .entry(album.clone())
                    .or_default()
                    .push(at);
            }
        }
        for (at, album) in scanned.albums.iter().enumerate() {
            lookup.albums.entry(album.id.clone()).or_insert(at);
        }
        for (at, artist) in scanned.artists.iter().enumerate() {
            lookup.artists.entry(artist.id.clone()).or_insert(at);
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

    /// Resolves a known move only while the old path has no current indexed track.
    fn current_id(&self, id: &str) -> String {
        self.local_track(id)
            .and_then(|track| track.id.as_ref().map(TrackId::to_string))
            .unwrap_or_else(|| id.to_owned())
    }

    /// Keeps old album links usable after an entire folder-based album moves.
    fn current_album_id(&self, id: &str) -> String {
        self.local_album(id)
            .map_or_else(|| id.to_owned(), |album| album.id.clone())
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
            .and_then(|track| track.album_id.as_deref())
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
    /// leads, so a `..` or a folder reached through a link still finds its file.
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
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        let mut skipped = 0;
        for path in paths {
            let id = known.get(path.as_path()).copied().or_else(|| {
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
        tracks.sort_by(|a, b| {
            (a.disc_number, a.track_number)
                .cmp(&(b.disc_number, b.track_number))
                .then_with(|| a.name.cmp(&b.name))
        });
        tracks
    }
}

fn playlist_from(stored: Stored, tracks: &[impl Borrow<Track>]) -> Playlist {
    let own = stored
        .cover
        .map(|path| format!("file://{}", path.display()));
    Playlist {
        revision: None,
        id: stored.id,
        name: stored.name,
        owner: String::new(),
        owner_id: String::new(),
        owned: true,
        collaborative: false,
        blend: false,
        public: false,
        cover: own.or_else(|| tracks.iter().find_map(|track| track.borrow().cover.clone())),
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
            avatar: None,
        })
    }

    async fn artist(&self, artist_id: &str) -> Result<Artist> {
        let scanned = &self.scanned;
        let artist = self
            .artist_by_id(artist_id)
            .cloned()
            .ok_or_else(|| anyhow!("cannot find local artist {artist_id}"))?;
        Ok(Artist {
            name: artist.name,
            cover_large: artist.cover,
            banner: None,
            biography: None,
            monthly_listeners: None,
            followers: None,
            top_tracks: scanned
                .tracks
                .iter()
                .filter(|track| {
                    track
                        .artist_refs
                        .iter()
                        .any(|artist_ref| artist_ref.id.as_deref() == Some(artist_id))
                })
                .cloned()
                .collect(),
            albums: scanned
                .albums
                .iter()
                .filter(|album| {
                    album
                        .artist_refs
                        .iter()
                        .any(|artist_ref| artist_ref.id.as_deref() == Some(artist_id))
                })
                .cloned()
                .collect(),
        })
    }

    /// The albums the artist only appears on: a track of theirs sits on it, but the album is
    /// credited to someone else. Newest first.
    async fn artist_catalogue(&self, artist_id: &str, _known: &[Track]) -> Result<ArtistCatalogue> {
        let scanned = &self.scanned;
        let credits = |refs: &[music::ArtistRef]| {
            refs.iter()
                .any(|artist_ref| artist_ref.id.as_deref() == Some(artist_id))
        };
        let guested: HashSet<&str> = scanned
            .tracks
            .iter()
            .filter(|track| credits(&track.artist_refs))
            .filter_map(|track| track.album_id.as_deref())
            .collect();
        let mut appears_on: Vec<Album> = scanned
            .albums
            .iter()
            .filter(|album| guested.contains(album.id.as_str()) && !credits(&album.artist_refs))
            .cloned()
            .collect();
        appears_on.sort_by_key(|album| std::cmp::Reverse(album.year));
        Ok(ArtistCatalogue {
            appears_on,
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
        let id = self.current_id(track_id);
        match saved {
            true => self.store.set_starred(Starred::Tracks, &id, true),
            false => self
                .store
                .unstar(Starred::Tracks, &self.aliases(&id, false)),
        }
    }

    async fn track_tags(&self, track_id: &str) -> Result<TrackTags> {
        let track_id = self.current_id(track_id);
        let path = wire::path_from_track_id(&track_id)
            .ok_or_else(|| anyhow!("{track_id} is not a local track id"))?;
        tags::read(path)
    }

    async fn set_track_tags(&self, track_id: &str, updated: TrackTags) -> Result<()> {
        let track_id = self.current_id(track_id);
        let path = wire::path_from_track_id(&track_id)
            .ok_or_else(|| anyhow!("{track_id} is not a local track id"))?;
        let year_changed = tags::read(path)?.year != updated.year;
        let album_tracks = year_changed.then(|| self.album_track_paths(&track_id));

        tags::write(path, &updated)?;
        let mut written = vec![path.to_path_buf()];
        if let Some(album_tracks) = album_tracks {
            for sibling in album_tracks.into_iter().filter(|sibling| sibling != path) {
                tags::write_year(&sibling, &updated.year)?;
                written.push(sibling);
            }
        }
        // A file written in place leaves its folder's time alone, so the next scan would trust
        // the old tags. Dropping the rows here is what makes it read them again.
        self.index.forget(&written);
        Ok(())
    }

    async fn track(&self, track_id: &str) -> Result<Track> {
        let track_id = self.current_id(track_id);
        self.track_by_id(&track_id)
            .cloned()
            .ok_or_else(|| anyhow!("cannot find local track {track_id}"))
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

    async fn set_playlist_public(&self, _playlist_id: &str, _public: bool) -> Result<()> {
        Err(anyhow!(NOT_SUPPORTED))
    }

    /// Keeps the cover as a JPEG in Sonora's data folder, named afresh on every change so an
    /// image cache keyed by the path never shows the old one.
    async fn set_playlist_cover(&self, playlist_id: &str, image: Option<&[u8]>) -> Result<()> {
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
            Ok(previous) => {
                discard(previous);
                Ok(())
            }
            Err(error) => {
                discard(written);
                Err(error)
            }
        }
    }

    async fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.store.add(playlist_id, &self.current_id(track_id))
    }

    async fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.store.remove(
            playlist_id,
            &self.aliases(&self.current_id(track_id), false),
        )
    }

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
        let id = self.current_album_id(album_id);
        match saved {
            true => self.store.set_starred(Starred::Albums, &id, true),
            false => self.store.unstar(Starred::Albums, &self.aliases(&id, true)),
        }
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
        self.store.set_starred(Starred::Artists, artist_id, saved)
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
        })
    }

    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        Ok(self.album_songs(&self.current_album_id(album_id)))
    }

    /// Every other album by any of the page's artists, one artist after another in the
    /// order the album credits them. Nothing here knows one artist from another beyond the
    /// tags, so similarity stays out.
    async fn album_catalogue(
        &self,
        album_id: &str,
        _artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        let album_id = self.current_album_id(album_id);
        let scanned = &self.scanned;
        let Some(page) = self.album_by_id(&album_id) else {
            return Ok(AlbumCatalogue::default());
        };
        let mut seen = HashSet::from([album_id.as_str()]);
        let mut also_like = Vec::new();
        for artist in page
            .artist_refs
            .iter()
            .filter_map(|artist| artist.id.as_deref())
        {
            for album in &scanned.albums {
                let theirs = album
                    .artist_refs
                    .iter()
                    .any(|credit| credit.id.as_deref() == Some(artist));
                if theirs && seen.insert(album.id.as_str()) {
                    also_like.push(album.clone());
                }
            }
        }
        Ok(AlbumCatalogue {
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

    async fn track_radio(
        &self,
        _track_id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        Ok((Vec::new(), None))
    }

    async fn search(&self, query: &str) -> Result<Vec<Track>> {
        let query = query.to_lowercase();
        let mut folded = String::new();
        Ok(self
            .scanned
            .tracks
            .iter()
            .filter(|track| {
                [&track.name, &track.artists, &track.album]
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
            for tag in &track.tags {
                let genre = genres.entry(tag.to_lowercase()).or_insert_with(|| Genre {
                    id: format!("{LOCAL_GENRE_PREFIX}{}", tag.to_lowercase()),
                    name: tag.clone(),
                    cover: None,
                });
                if genre.cover.is_none() {
                    genre.cover = track.cover.clone();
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
            .filter(|track| track.tags.iter().any(|name| name.to_lowercase() == tag))
            .collect();
        let name = tracks
            .iter()
            .flat_map(|track| &track.tags)
            .find(|name| name.to_lowercase() == tag)
            .cloned()
            .unwrap_or_else(|| tag.to_owned());
        let albums: HashSet<&str> = tracks
            .iter()
            .filter_map(|track| track.album_id.as_deref())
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
            });
        }
        if !tracks.is_empty() {
            sections.push(GenreSection {
                title: "search-songs".to_owned(),
                items: tracks.into_iter().cloned().map(GenreItem::Track).collect(),
            });
        }
        Ok(GenreDetail { name, sections })
    }

    async fn delete_track_file(&self, track_id: &str) -> Result<()> {
        let track_id = self.current_id(track_id);
        let path = wire::path_from_track_id(&track_id)
            .ok_or_else(|| anyhow!("{track_id} is not a local track id"))?;

        // a file that cannot be found may sit on an unplugged drive, so its references stay
        std::fs::remove_file(path).with_context(|| format!("cannot delete {}", path.display()))?;
        self.store.forget_track(&self.aliases(&track_id, false))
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

/// Every music file under `folder`, those in folders inside it included, in path order. That
/// order plays a folder of albums the way its files are laid out, and it uses the scan's own
/// notion of a music file, so a file turned up here that the library does not hold is one the
/// scan left out rather than one this walk invented.
fn audio_files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    gather(folder, &mut found);
    found
}

/// Adds the music files of `folder`, and of every folder inside it, to `found`. A folder that
/// cannot be read contributes nothing and is logged: a playlist of what was reachable is worth
/// more than no playlist at all.
fn gather(folder: &Path, found: &mut Vec<PathBuf>) {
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
            true => gather(&path, found),
            false if scan::is_audio_file(&path) => found.push(path),
            false => {}
        }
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

    use music::ArtistRef;

    use super::*;

    fn test_track(id: &str, name: &str, artists: &str, album: &str) -> Track {
        Track {
            id: Some(TrackId::from(id)),
            name: name.to_owned(),
            playable: true,
            artists: artists.to_owned(),
            artist_refs: vec![ArtistRef {
                name: artists.to_owned(),
                id: None,
                channel: false,
            }],
            album: album.to_owned(),
            album_artist: String::new(),
            album_id: None,
            cover: None,
            duration: Duration::from_secs(180),
            added_at: None,
            added_by: None,
            playcount: None,
            popularity: 50,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            isrc: None,
            tags: Vec::new(),
            languages: Vec::new(),
            credits: Vec::new(),
            ..Track::default()
        }
    }

    #[test]
    fn a_search_ignores_case_in_and_out_of_ascii() {
        let holds = |text: &str, query: &str| holds(text, query, &mut String::new());
        assert!(holds("Bohemian Rhapsody", "rhaps"));
        assert!(holds("Bohemian Rhapsody", ""));
        assert!(!holds("Bohemian Rhapsody", "rhapsodyy"));
        assert!(!holds("Bohemian", "ö"));
        assert!(holds("Motörhead", "motörh"));
        assert!(holds("ÄRZTE", "ärz"));
        assert!(!holds("Ärzte", "arz"));
    }

    #[tokio::test]
    async fn lookups_find_tracks_albums_and_artists_and_follow_moves() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let db = Database::at(dir.join("state.sqlite"));
        let index = Index::new(storage::Cache::at(dir.join("cache.sqlite")));
        let mut tracks: Vec<Track> = ["local:/a", "local:/b", "local:/c"]
            .iter()
            .map(|id| test_track(id, id, "Artist", "Album"))
            .collect();
        tracks[0].album_id = Some("album".to_owned());
        tracks[2].album_id = Some("album".to_owned());
        let album = Album {
            id: "album".to_owned(),
            name: "Album".to_owned(),
            ..Album::default()
        };
        let artist = SavedArtist {
            id: "artist".to_owned(),
            name: "Artist".to_owned(),
            cover: None,
            added_at: None,
        };
        let scanned = Scanned {
            tracks,
            albums: vec![album],
            artists: vec![artist],
            portraits: HashMap::new(),
            report: ScanReport {
                moved: vec![
                    ("local:/old".to_owned(), "local:/b".to_owned()),
                    ("local:/a".to_owned(), "local:/c".to_owned()),
                ],
                moved_albums: vec![("old-album".to_owned(), "album".to_owned())],
                ..ScanReport::default()
            },
        };
        let client = LocalClient::new(scanned, db, index);

        assert!(client.track("local:/old").await.unwrap().has_id("local:/b"));
        // a path the library still holds is its own song, whatever moved there before
        assert!(client.track("local:/a").await.unwrap().has_id("local:/a"));
        assert!(client.track("local:/gone").await.is_err());

        let detail = client.album("old-album").await.unwrap();
        assert_eq!(detail.album.id, "album");
        let ids: Vec<String> = detail
            .tracks
            .iter()
            .filter_map(|track| Some(track.id.as_ref()?.to_string()))
            .collect();
        assert_eq!(ids, ["local:/a", "local:/c"]);
        assert_eq!(
            client.artist_profile("artist").await.unwrap().name,
            "Artist"
        );
        assert_eq!(
            client.aliases("local:/b", false),
            ["local:/b", "local:/old"]
        );

        let id = client.create_playlist("Mix").await.unwrap();
        client
            .store
            .extend(
                &id,
                &["local:/old", "local:/gone", "local:/b"].map(str::to_owned),
            )
            .unwrap();
        let listed = client.playlists().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].track_count, 1);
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
            artists: vec![],
            report: Default::default(),
        };
        let reopened = LocalClient::new(scanned, db, index);
        assert_eq!(
            listed(&reopened).await,
            ["local:3", "local:1", "local:2", "local:0"]
        );
    }
}
