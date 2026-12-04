//! The listener's own audio files: the folder scan and its index, tags and tag editing, M3U
//! playlists, and playback straight from disk. `README.md` beside this file says how a file's
//! metadata is read.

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
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use async_trait::async_trait;
use music::{
    AccountPages, Arrival, Capabilities, Catalog, InputSource, MusicApi, MusicProvider,
    PlaybackFactory, PromptSink, ProviderSession, ScanDepth, Shape, SignIn, Track, UserProfile,
};
use storage::{Cache, Database};

pub use lyrics::LocalLyrics;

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
                && scanned.albums.iter().any(|album| album.id == *to)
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
        let api: Arc<dyn MusicApi> = Arc::new(client::LocalClient::new(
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
            api,
            playback,
            shape: Shape::Catalog(Catalog::Fixed),
            authenticated: false,
            // Files on disk: favorites are kept here, but nothing suggests a station and
            // nothing counts a play. A song's date is its file's, which says nothing about when
            // it went into a playlist, but a playlist only ever grows at its end.
            capabilities: Capabilities {
                follow_artists: true,
                new_releases: false,
                radio: false,
                collection_radio: &[],
                playcounts: false,
                pins: false,
                transcode: false,
                playlist_covers: true,
                fixed_covers: false,
                smart_playlists: false,
                radio_stations: false,
                playlist_order: true,
                keeps: false,
                downloads: false,
                plain_downloads: false,
                qualities: &[],
                download_gap: Duration::ZERO,
                song_arrival: None,
                playlist_arrival: Some(Arrival::OldestFirst),
                playlist_visibility: true,
                server_shares: false,
                comments: false,
                comment_likes: false,
                comment_writing: false,
                reposts: false,
                account_pages: AccountPages::None,
                banner_shape: music::BANNER_SHAPE,
            },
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
        let mut track = wire::track_from_file(path, None, None, &self.cache_dir)?.track;
        if track.cover.is_none() {
            track.cover = wire::art_beside(path);
        }
        Some(track)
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
