//! The listener's own audio files: the folder scan and its index, tags and tag editing, M3U
//! playlists, and playback straight from disk. `README.md` beside this file says how a file's
//! metadata is read.

pub mod catalog;
mod client;
mod index;
mod lyrics;
mod m3u;
mod playback;
mod remote;
mod scan;
mod store;
mod tags;
mod wire;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow};
use async_trait::async_trait;
use music::features::{
    FileDeletion, PlaylistArrival, PlaylistCovers, PlaylistFiles, PlaylistOrder, TagEditing,
};
use music::{
    Arrival, Catalog, Features, InputSource, MusicProvider, PlaybackFactory, PromptSink,
    ProviderSession, ScanDepth, Shape, SignIn, Track, TrackTags, UserProfile,
};
use storage::{Cache, Database};

pub use lyrics::LocalLyrics;

/// Reads the tags of one local audio file for an editor.
pub fn read_tags(path: &Path) -> Result<TrackTags> {
    tags::read(path)
}

/// Writes the editor's track tags into one local audio file, keeping its dates when asked.
pub fn write_tags(path: &Path, tags: &TrackTags, keep_dates: bool) -> Result<()> {
    tags::rewrite(path, keep_dates, |path| tags::write(path, tags))
}

/// Writes only the release date into one local audio file, for the other tracks of its album.
pub fn write_tag_date(path: &Path, date: &str, keep_dates: bool) -> Result<()> {
    tags::rewrite(path, keep_dates, |path| tags::write_date(path, date))
}

/// The local engine factory: plays files and radio stations, for desktop playback or a server
/// capture. Other providers expose the same through their own `playback::factory`.
pub fn playback_factory() -> Arc<dyn PlaybackFactory> {
    playback::factory()
}

pub struct LocalProvider {
    cache_dir: PathBuf,
    database: Database,
    index: index::Index,
}

impl LocalProvider {
    pub fn new(cache_dir: PathBuf, database: Database, cache: Cache) -> Self {
        Self {
            cache_dir,
            database,
            index: index::Index::new(cache),
        }
    }

    async fn scan_paths(
        &self,
        paths: Vec<PathBuf>,
        ticket: music::progress::Ticket,
        depth: ScanDepth,
    ) -> Result<ProviderSession> {
        let cache_dir = self.cache_dir.clone();
        let index = self.index.clone();
        let roots = paths.clone();
        let mut scanned = tokio::task::spawn_blocking(move || {
            scan::reserved(&paths, &cache_dir, &index, ticket, depth)
        })
        .await
        .context("local scan task panicked")?
        .context("local scan was cancelled")?;
        anyhow::ensure!(ticket.live(), "local scan was cancelled");

        let active = |id: &String| {
            wire::path_from_track_id(id)
                .is_some_and(|path| roots.iter().any(|root| path.starts_with(root)))
        };
        scanned
            .report
            .moved
            .retain(|(from, to)| active(from) && active(to));
        scanned.report.moved_albums.retain(|(from, to)| {
            scanned
                .report
                .album_move_paths
                .get(from)
                .is_some_and(|paths| !paths.is_empty() && paths.iter().all(&active))
                && scanned.albums.iter().any(|album| album.id.as_str() == to)
        });
        let store = store::Store::new(self.database.clone());
        store.reconcile(&scanned.report, &scanned.tracks)?;
        match store.missing_tracks(&scanned.tracks, &roots) {
            Ok(0) => {}
            Ok(missing) => {
                log::info!("local: {missing} playlist or favorite songs point to missing files")
            }
            Err(error) => log::warn!("local: cannot check missing music references: {error:#}"),
        }
        let client = Arc::new(client::LocalClient::new(
            scanned,
            self.database.clone(),
            self.index.clone(),
        ));
        let playback: Arc<dyn PlaybackFactory> = playback::factory();

        Ok(ProviderSession {
            profile: UserProfile {
                id: "local".to_owned(),
                display_name: "Local Files".to_owned(),
                avatar: None,
            },
            // Files on disk: favorites are kept here, but nothing suggests a station and
            // nothing counts a play. A song's date is its file's, which says nothing about when
            // it went into a playlist, but a playlist only ever grows at its end.
            features: Features::default()
                .with::<dyn PlaylistCovers>(client.clone())
                .with::<dyn PlaylistOrder>(client.clone())
                .with::<dyn TagEditing>(client.clone())
                .with::<dyn FileDeletion>(client.clone())
                .with::<dyn PlaylistFiles>(client.clone())
                .fact(PlaylistArrival(Arrival::OldestFirst)),
            api: client,
            playback,
            shape: Shape::Catalog(Catalog::Fixed),
            authenticated: false,
        })
    }
}

#[async_trait]
impl MusicProvider for LocalProvider {
    fn name(&self) -> &'static str {
        "Local Files"
    }

    fn slug(&self) -> &'static str {
        "local"
    }

    fn playback_factory(&self) -> Option<Arc<dyn PlaybackFactory>> {
        Some(playback::factory())
    }

    fn track_from_path(&self, path: &Path) -> Option<Track> {
        let tagged = wire::track_from_file(path, None, None, &self.cache_dir)?;
        if !tagged.readable || !tagged.track.playable {
            return None;
        }
        let mut track = tagged.track;
        if track.cover.is_none() {
            track.cover = wire::art_beside(path).map(Into::into);
        }
        Some(track)
    }

    fn files_from_folder(&self, path: &Path) -> Option<Vec<PathBuf>> {
        if !path.is_dir() {
            return None;
        }
        let listing = match std::fs::read_dir(path) {
            Ok(listing) => listing,
            Err(error) => {
                log::warn!("local: cannot read folder {}: {error}", path.display());
                return None;
            }
        };
        let mut files: Vec<PathBuf> = listing
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                match scan::is_folder(&entry, &path) {
                    true => None,
                    false if scan::is_audio_file(&path) => Some(path),
                    false => None,
                }
            })
            .collect();
        files.sort();
        Some(files)
    }

    fn files_from_playlist(&self, path: &Path) -> Option<Vec<PathBuf>> {
        let extension = path.extension()?.to_str()?;
        if !extension.eq_ignore_ascii_case("m3u") && !extension.eq_ignore_ascii_case("m3u8") {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        let beside = path.parent().unwrap_or_else(|| Path::new(""));
        Some(m3u::read(&bytes, beside))
    }

    fn listening_to(&self) -> &'static str {
        "Local Music"
    }

    fn sign_in_options(&self) -> Vec<SignIn> {
        Vec::new()
    }

    fn stored(&self) -> bool {
        false
    }

    async fn restore(&self) -> Result<Option<ProviderSession>> {
        Ok(None)
    }

    async fn sign_in(
        &self,
        method: SignIn,
        _prompt: PromptSink,
        _input: InputSource,
    ) -> Result<ProviderSession> {
        let SignIn::Path(paths) = method else {
            return Err(anyhow!(
                "local files can only be configured with a folder path"
            ));
        };
        self.scan_paths(paths, music::progress::reserve(), ScanDepth::Quick)
            .await
    }

    async fn scan(
        &self,
        paths: Vec<PathBuf>,
        ticket: music::progress::Ticket,
        depth: ScanDepth,
    ) -> Result<ProviderSession> {
        self.scan_paths(paths, ticket, depth).await
    }

    fn sign_out(&self) {}
}
