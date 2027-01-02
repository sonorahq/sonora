//! The music services the web server can sign in to and merge into its library.
//!
//! Each source owns its sign-in, its playback factory and the scoped track ids it contributes.
//! Scoped ids carry the source slug ahead of the provider's own id so two services can share one
//! library without colliding, and the server unscoeps only at the provider boundary.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context as _, Result, bail};
use apple::AppleProvider;
use async_trait::async_trait;
use deezer::DeezerProvider;
use futures::{StreamExt as _, stream};
use jellyfin::JellyfinProvider;
use jiff::civil::Date;
use music::features::{
    EditorsPicks, FolderEdits, NewReleases, PlaylistFolders, PlaylistOrder, PlaylistVisibility,
    Profiles,
};
use music::{
    Album, ArtistRef, Featured, Filed, Found, Genre, GenreDetail, GenreItem, GenreSection,
    HomeFeed, ItemId, MusicApi, OutlineEntry, PlaybackFactory, Playlist, RadioSeed, SavedArtist,
    SignIn, SignInPrompt, Track, TrackId, UserDetail, UserProfile,
};
use plex::PlexProvider;
use serde::Serialize;
use soundcloud::SoundCloudProvider;
use spotify::SpotifyProvider;
use subsonic::SubsonicProvider;
use tidal::TidalProvider;
use youtube::YouTubeProvider;

use music::MusicProvider as _;

/// The separator between a source's slug and the provider id it scopes.
const SCOPE_SEPARATOR: char = ':';

/// What the page sees of one source.
#[derive(Clone, Debug, Serialize)]
pub struct SourceStatus {
    pub id: &'static str,
    pub connected: bool,
    pub guest: bool,
    pub account: Option<String>,
    pub tracks: usize,
}

/// One playlist a source owns, with scoped track ids and an optional cover url.
#[derive(Clone, Debug)]
pub struct SourcePlaylist {
    pub id: String,
    pub source: &'static str,
    pub name: String,
    pub cover: Option<String>,
    pub track_ids: Vec<String>,
    pub owned: bool,
    pub public: bool,
}

/// The state one source changes on connect, disconnect or restart.
#[async_trait]
pub trait SourceProvider: Send + Sync {
    /// The slug the source scopes its track ids with.
    fn id(&self) -> &'static str;

    /// What the page currently knows about this source.
    fn status(&self) -> SourceStatus;

    /// The scoped tracks this source currently contributes.
    fn tracks(&self) -> Vec<Track>;

    /// The playlists this source currently contributes, scoped for the server library.
    fn playlists(&self) -> Vec<SourcePlaylist> {
        Vec::new()
    }

    /// The playback factory for one of this source's scoped track ids, with the unscoped id the
    /// provider itself understands.
    fn capture(&self, raw: &str) -> Option<(Arc<dyn PlaybackFactory>, TrackId)>;

    /// The provider's Connect device network, when it has one and the source is signed in.
    fn connect_handle(&self) -> Option<Arc<music::connect::Connect>> {
        None
    }

    /// The browser sign-in page of this source, when it supports a cookie sign-in window.
    fn web_sign_in(&self) -> Option<music::WebSignIn> {
        None
    }

    /// Credentials for a self-hosted server (server, username and password).
    async fn connect_credentials(
        &self,
        _server: String,
        _username: String,
        _password: String,
    ) -> Result<SourceStatus> {
        bail!("this source does not sign in with a server address")
    }

    /// An interactive sign-in driven by the provider's own prompts.
    async fn connect_default(&self) -> Result<SourceStatus> {
        bail!("this source has no interactive sign-in")
    }

    /// Restores a sign-in left from the previous run, if one is stored.
    async fn restore(&self) -> Result<()>;

    /// Signs in anonymously where the service allows it.
    async fn connect_guest(&self) -> Result<SourceStatus>;

    /// Signs in with the provider's secret or cookie header.
    async fn connect_secret(&self, secret: String) -> Result<SourceStatus>;

    /// Forgets the stored sign-in and stops contributing tracks.
    async fn disconnect(&self) -> Result<SourceStatus>;

    /// Everyone the provider credits on one of its tracks, for the web song page.
    async fn song_credits(&self, _raw: &str) -> Result<Vec<music::Credit>> {
        Ok(Vec::new())
    }

    /// The provider's station for one of its tracks, scoped for this source.
    async fn song_similar(&self, _raw: &str) -> Result<Vec<Track>> {
        Ok(Vec::new())
    }

    /// The provider's browsing home feed, scoped for this source.
    async fn home(&self) -> Result<HomeFeed> {
        Ok(HomeFeed::default())
    }

    /// One album with its tracks, scoped for this source.
    async fn album(&self, _raw: &str) -> Result<Option<(Album, Vec<Track>)>> {
        Ok(None)
    }

    /// One playlist with its tracks, scoped for this source.
    async fn playlist(&self, _raw: &str) -> Result<Option<(Playlist, Vec<Track>)>> {
        Ok(None)
    }

    /// Whether this source can search its service for songs, albums, artists and playlists.
    fn offers_search(&self) -> bool {
        false
    }

    /// Everything the provider finds for `query`, scoped for the server library.
    async fn search_all(&self, _query: &str) -> Result<Option<Found>> {
        Ok(None)
    }

    /// Whether this source can serve the provider's Editors' Picks page.
    fn offers_editors_picks(&self) -> bool {
        false
    }

    /// Whether this source can list releases from the listener's followed artists.
    fn offers_new_releases(&self) -> bool {
        false
    }

    /// The provider's Editors' Picks page, scoped for this source.
    async fn editors_picks(&self) -> Result<Option<GenreDetail>> {
        Ok(None)
    }

    /// Releases from the listener's followed artists since `since`, scoped for this source.
    async fn new_releases(&self, _since: Date, _appearances: bool) -> Result<Option<Vec<Album>>> {
        Ok(None)
    }

    /// The provider's radio built from an album, artist or playlist, scoped for this source.
    async fn collection_radio(&self, _seed: RadioSeed, _raw: &str) -> Result<Vec<Track>> {
        Ok(Vec::new())
    }

    /// The provider's browse categories, scoped for this source.
    async fn genres(&self) -> Result<Vec<Genre>> {
        Ok(Vec::new())
    }

    /// One provider category page, scoped for this source.
    async fn genre(&self, _raw: &str) -> Result<Option<GenreDetail>> {
        Ok(None)
    }

    /// The signed-in account's own profile, when the source has one.
    fn account(&self) -> Option<UserProfile> {
        None
    }

    /// Whether this source serves provider account profile pages.
    fn offers_account_pages(&self) -> bool {
        false
    }

    /// One provider account profile page.
    async fn user(&self, _raw: &str) -> Result<Option<UserDetail>> {
        Ok(None)
    }

    fn offers_playlist_edits(&self) -> bool {
        false
    }

    fn offers_saves(&self) -> bool {
        false
    }

    fn is_track_liked(&self, _id: &TrackId) -> bool {
        false
    }

    fn is_album_saved(&self, _id: &ItemId) -> bool {
        false
    }

    fn is_artist_followed(&self, _id: &ItemId) -> bool {
        false
    }

    async fn create_playlist(&self, _name: &str) -> Result<Option<String>> {
        Ok(None)
    }

    async fn rename_playlist(&self, _raw: &str, _name: &str) -> Result<Option<()>> {
        Ok(None)
    }

    async fn delete_playlist(&self, _raw: &str) -> Result<Option<()>> {
        Ok(None)
    }

    async fn add_playlist_track(
        &self,
        _raw_playlist: &str,
        _raw_track: &str,
    ) -> Result<Option<()>> {
        Ok(None)
    }

    async fn remove_playlist_track_at(
        &self,
        _raw_playlist: &str,
        _index: usize,
    ) -> Result<Option<()>> {
        Ok(None)
    }

    async fn move_playlist_track(
        &self,
        _raw_playlist: &str,
        _from: usize,
        _to: usize,
    ) -> Result<Option<()>> {
        Ok(None)
    }

    async fn set_playlist_public(&self, _raw_playlist: &str, _public: bool) -> Result<Option<()>> {
        Ok(None)
    }

    async fn set_track_saved(&self, _raw: &str, _saved: bool) -> Result<Option<()>> {
        Ok(None)
    }

    async fn set_album_saved(&self, _raw: &str, _saved: bool) -> Result<Option<()>> {
        Ok(None)
    }

    async fn set_artist_saved(&self, _raw: &str, _saved: bool) -> Result<Option<()>> {
        Ok(None)
    }

    fn offers_folders(&self) -> bool {
        false
    }

    fn offers_folder_edits(&self) -> bool {
        false
    }

    async fn playlist_outline(&self) -> Result<Option<Vec<OutlineEntry>>> {
        Ok(None)
    }

    async fn create_folder(&self, _name: &str, _parent: Option<&ItemId>) -> Result<Option<ItemId>> {
        Ok(None)
    }

    async fn rename_folder(&self, _raw: &str, _name: &str) -> Result<Option<()>> {
        Ok(None)
    }

    async fn delete_folder(&self, _raw: &str) -> Result<Option<()>> {
        Ok(None)
    }

    async fn move_to_folder(&self, _entry: &Filed, _folder: Option<&ItemId>) -> Result<Option<()>> {
        Ok(None)
    }
}

/// Every provider the server has. Sources are fixed at startup; their sign-in changes at runtime.
pub struct Sources {
    providers: Vec<Arc<dyn SourceProvider>>,
}

impl Sources {
    /// A registry holding the given providers in display order.
    pub fn new(providers: Vec<Arc<dyn SourceProvider>>) -> Self {
        Self { providers }
    }

    /// The server's YouTube Music source, keeping its credentials under `state`'s folder.
    pub fn youtube(state: &Path) -> Self {
        let root = state
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("accounts");
        let account = root.join("youtube");
        let cache = root.join("cache").join("youtube");
        let provider = YouTubeProvider::at(account, cache);
        Self::new(vec![Arc::new(YouTubeSource::new(provider))])
    }

    /// Every provider the server knows, with YouTube using the backend account folder and the
    /// other providers reading their stored accounts from Sonora's shared accounts folder.
    pub fn all(state: &Path) -> Self {
        let youtube = Self::youtube(state);
        let mut providers: Vec<Arc<dyn SourceProvider>> = youtube.providers.clone();
        let others: Vec<Arc<dyn music::MusicProvider>> = vec![
            Arc::new(SubsonicProvider::new()),
            Arc::new(JellyfinProvider::new()),
            Arc::new(PlexProvider::new()),
            Arc::new(SoundCloudProvider::new()),
            Arc::new(DeezerProvider::new()),
            Arc::new(TidalProvider::new()),
            Arc::new(SpotifyProvider::from_env()),
            Arc::new(AppleProvider::new()),
        ];
        for provider in others {
            providers.push(Arc::new(MusicSource::new(provider)));
        }
        Self::new(providers)
    }

    /// Every source's current status, in display order.
    pub fn statuses(&self) -> Vec<SourceStatus> {
        self.providers
            .iter()
            .map(|provider| provider.status())
            .collect()
    }

    /// The scoped tracks of every source.
    pub fn tracks(&self) -> Vec<Track> {
        self.providers
            .iter()
            .flat_map(|provider| provider.tracks())
            .collect()
    }

    /// The scoped playlists of every source.
    pub fn playlists(&self) -> Vec<SourcePlaylist> {
        self.providers
            .iter()
            .flat_map(|provider| provider.playlists())
            .collect()
    }

    /// Every connected source that offers a provider device network.
    pub fn connect_handles(&self) -> Vec<(&'static str, Arc<music::connect::Connect>)> {
        self.providers
            .iter()
            .filter_map(|provider| Some((provider.id(), provider.connect_handle()?)))
            .collect()
    }

    /// The playback factory for a scoped provider track, with its unscoped id.
    pub fn capture_for(&self, id: &TrackId) -> Option<(Arc<dyn PlaybackFactory>, TrackId)> {
        let TrackId::Provider(text) = id else {
            return None;
        };
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), text) {
                return provider.capture(raw);
            }
        }
        None
    }

    /// Whether a scoped provider track belongs to a connected source with playback.
    pub fn has_capture(&self, id: &TrackId) -> bool {
        self.capture_for(id).is_some()
    }

    /// The first source whose provider serves a browsing home feed.
    pub async fn home(&self) -> Result<HomeFeed> {
        let mut last_error = None;
        for provider in &self.providers {
            match provider.home().await {
                Ok(feed) => {
                    let empty = feed.listen_again.is_empty()
                        && feed.quick_picks.as_ref().is_none_or(Vec::is_empty)
                        && feed.sections.is_empty();
                    if !empty {
                        return Ok(feed);
                    }
                }
                Err(error) => {
                    log::warn!(
                        "sources: cannot load the home feed of {}: {error:#}",
                        provider.id()
                    );
                    last_error = Some(error);
                }
            }
        }
        match last_error {
            Some(error) => Err(error),
            None => Ok(HomeFeed::default()),
        }
    }

    /// Whether any connected source offers the provider's Editors' Picks page.
    pub fn offers_editors_picks(&self) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.offers_editors_picks())
    }

    /// Whether any connected source lists new releases from followed artists.
    pub fn offers_new_releases(&self) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.offers_new_releases())
    }

    /// The first source that serves an Editors' Picks page.
    pub async fn editors_picks(&self) -> Result<Option<GenreDetail>> {
        for provider in &self.providers {
            if !provider.offers_editors_picks() {
                continue;
            }
            if let Some(detail) = provider.editors_picks().await? {
                return Ok(Some(detail));
            }
        }
        Ok(None)
    }

    pub fn offers_playlist_edits(&self) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.offers_playlist_edits())
    }

    pub fn offers_saves(&self) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.offers_saves())
    }

    pub fn track_liked(&self, id: &TrackId) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.is_track_liked(id))
    }

    pub fn album_saved(&self, id: &ItemId) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.is_album_saved(id))
    }

    pub fn artist_followed(&self, id: &ItemId) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.is_artist_followed(id))
    }

    pub async fn create_provider_playlist(&self, name: &str) -> Result<Option<String>> {
        for provider in &self.providers {
            if provider.offers_playlist_edits()
                && let Some(id) = provider.create_playlist(name).await?
            {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    pub async fn rename_provider_playlist(&self, id: &ItemId, name: &str) -> Result<bool> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), id.as_str()) {
                return Ok(provider.rename_playlist(raw, name).await?.is_some());
            }
        }
        Ok(false)
    }

    pub async fn delete_provider_playlist(&self, id: &ItemId) -> Result<bool> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), id.as_str()) {
                return Ok(provider.delete_playlist(raw).await?.is_some());
            }
        }
        Ok(false)
    }

    pub async fn add_provider_playlist_track(
        &self,
        playlist: &ItemId,
        track: &TrackId,
    ) -> Result<bool> {
        for provider in &self.providers {
            let Some(raw_playlist) = unscope(provider.id(), playlist.as_str()) else {
                continue;
            };
            let Some(raw_track) = track
                .provider()
                .and_then(|text| unscope(provider.id(), text))
            else {
                continue;
            };
            return Ok(provider
                .add_playlist_track(raw_playlist, raw_track)
                .await?
                .is_some());
        }
        Ok(false)
    }

    pub async fn remove_provider_playlist_track_at(
        &self,
        playlist: &ItemId,
        index: usize,
    ) -> Result<bool> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), playlist.as_str()) {
                return Ok(provider
                    .remove_playlist_track_at(raw, index)
                    .await?
                    .is_some());
            }
        }
        Ok(false)
    }

    pub async fn move_provider_playlist_track(
        &self,
        playlist: &ItemId,
        from: usize,
        to: usize,
    ) -> Result<bool> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), playlist.as_str()) {
                return Ok(provider.move_playlist_track(raw, from, to).await?.is_some());
            }
        }
        Ok(false)
    }

    pub async fn set_provider_playlist_public(
        &self,
        playlist: &ItemId,
        public: bool,
    ) -> Result<bool> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), playlist.as_str()) {
                return Ok(provider.set_playlist_public(raw, public).await?.is_some());
            }
        }
        Ok(false)
    }

    pub async fn set_provider_track_saved(&self, id: &TrackId, saved: bool) -> Result<bool> {
        for provider in &self.providers {
            if let Some(raw) = id.provider().and_then(|text| unscope(provider.id(), text)) {
                return Ok(provider.set_track_saved(raw, saved).await?.is_some());
            }
        }
        Ok(false)
    }

    pub async fn set_provider_album_saved(&self, id: &ItemId, saved: bool) -> Result<bool> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), id.as_str()) {
                return Ok(provider.set_album_saved(raw, saved).await?.is_some());
            }
        }
        Ok(false)
    }

    pub fn offers_folders(&self) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.offers_folders())
    }

    pub fn offers_folder_edits(&self) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.offers_folder_edits())
    }

    /// The first source that files its playlists into folders, scoped for the server library.
    pub async fn provider_playlist_outline(&self) -> Result<Option<Vec<OutlineEntry>>> {
        for provider in &self.providers {
            if !provider.offers_folders() {
                continue;
            }
            if let Some(entries) = provider.playlist_outline().await? {
                return Ok(Some(entries));
            }
        }
        Ok(None)
    }

    pub async fn create_provider_folder(
        &self,
        name: &str,
        parent: Option<&ItemId>,
    ) -> Result<Option<ItemId>> {
        for provider in &self.providers {
            if !provider.offers_folder_edits() {
                continue;
            }
            let raw_parent = match parent {
                Some(parent) => match unscope(provider.id(), parent.as_str()) {
                    Some(raw) => Some(ItemId::provider(raw)),
                    None => continue,
                },
                None => None,
            };
            match provider.create_folder(name, raw_parent.as_ref()).await? {
                Some(id) => {
                    return Ok(Some(ItemId::provider(scope(provider.id(), id.as_str()))));
                }
                None => continue,
            }
        }
        Ok(None)
    }

    pub async fn rename_provider_folder(&self, id: &ItemId, name: &str) -> Result<bool> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), id.as_str()) {
                return Ok(provider.rename_folder(raw, name).await?.is_some());
            }
        }
        Ok(false)
    }

    pub async fn delete_provider_folder(&self, id: &ItemId) -> Result<bool> {
        for provider in &self.providers {
            let Some(raw) = unscope(provider.id(), id.as_str()) else {
                continue;
            };
            if let Some(entries) = provider.playlist_outline().await? {
                let mut parent: Option<ItemId> = None;
                let mut inside: Option<Vec<OutlineEntry>> = None;
                find_folder(&entries, id, None, &mut parent, &mut inside);
                if let Some(entries) = inside {
                    let raw_parent = parent
                        .as_ref()
                        .and_then(|parent| unscope(provider.id(), parent.as_str()))
                        .map(ItemId::provider);
                    for entry in entries {
                        let raw_entry = entry_filed(provider.id(), &entry);
                        let Some(raw_entry) = raw_entry else {
                            continue;
                        };
                        if provider
                            .move_to_folder(&raw_entry, raw_parent.as_ref())
                            .await?
                            .is_none()
                        {
                            return Ok(false);
                        }
                    }
                }
            }
            return Ok(provider.delete_folder(raw).await?.is_some());
        }
        Ok(false)
    }

    pub async fn move_provider_entry_to_folder(
        &self,
        entry: &Filed,
        folder: Option<&ItemId>,
    ) -> Result<bool> {
        for provider in &self.providers {
            let raw_entry = match entry {
                Filed::Playlist(id) => unscope(provider.id(), id.as_str())
                    .map(|raw| Filed::Playlist(ItemId::provider(raw))),
                Filed::Folder(id) => unscope(provider.id(), id.as_str())
                    .map(|raw| Filed::Folder(ItemId::provider(raw))),
            };
            let Some(raw_entry) = raw_entry else {
                continue;
            };
            let raw_folder = match folder {
                Some(folder) => match unscope(provider.id(), folder.as_str()) {
                    Some(raw) => Some(ItemId::provider(raw)),
                    None => continue,
                },
                None => None,
            };
            return Ok(provider
                .move_to_folder(&raw_entry, raw_folder.as_ref())
                .await?
                .is_some());
        }
        Ok(false)
    }

    pub async fn set_provider_artist_saved(&self, id: &ItemId, saved: bool) -> Result<bool> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), id.as_str()) {
                return Ok(provider.set_artist_saved(raw, saved).await?.is_some());
            }
        }
        Ok(false)
    }

    pub fn offers_search(&self) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.offers_search())
    }

    /// The first source that answers a search, with its results scoped for the library.
    pub async fn search_all(&self, query: &str) -> Result<Option<Found>> {
        for provider in &self.providers {
            if !provider.offers_search() {
                continue;
            }
            if let Some(found) = provider.search_all(query).await? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// The first source that lists browse categories.
    pub async fn genres(&self) -> Result<Vec<Genre>> {
        for provider in &self.providers {
            let genres = provider.genres().await?;
            if !genres.is_empty() {
                return Ok(genres);
            }
        }
        Ok(Vec::new())
    }

    /// The signed-in profile of the first connected source that has one.
    pub fn account(&self) -> Option<UserProfile> {
        self.providers
            .iter()
            .find_map(|provider| provider.account())
    }

    /// Whether any connected source serves account profile pages.
    pub fn offers_account_pages(&self) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.offers_account_pages())
    }

    /// A provider account profile, when a source serves account pages.
    pub async fn user_for(&self, id: &str) -> Result<Option<UserDetail>> {
        for provider in &self.providers {
            if !provider.offers_account_pages() {
                continue;
            }
            if let Some(detail) = provider.user(id).await? {
                return Ok(Some(detail));
            }
        }
        Ok(None)
    }

    /// A provider category page for a scoped genre id.
    pub async fn genre_for(&self, id: &ItemId) -> Result<Option<GenreDetail>> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), id.as_str()) {
                return provider.genre(raw).await;
            }
        }
        Ok(None)
    }

    /// The provider radio seeded by a scoped album, artist or playlist, when a source builds it.
    pub async fn radio_for(&self, seed: RadioSeed, id: &ItemId) -> Result<Vec<Track>> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), id.as_str()) {
                let tracks = provider.collection_radio(seed, raw).await?;
                if !tracks.is_empty() {
                    return Ok(tracks);
                }
            }
        }
        Ok(Vec::new())
    }

    /// Releases from followed artists across the first source that lists them.
    pub async fn new_releases(&self, since: Date, appearances: bool) -> Result<Option<Vec<Album>>> {
        for provider in &self.providers {
            if !provider.offers_new_releases() {
                continue;
            }
            if let Some(albums) = provider.new_releases(since, appearances).await? {
                return Ok(Some(albums));
            }
        }
        Ok(None)
    }

    /// A provider album and its tracks for a scoped item id.
    pub async fn album_for(&self, id: &ItemId) -> Result<Option<(Album, Vec<Track>)>> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), id.as_str()) {
                return provider.album(raw).await;
            }
        }
        Ok(None)
    }

    /// A provider playlist and its tracks for a scoped item id.
    pub async fn playlist_for(&self, id: &ItemId) -> Result<Option<(Playlist, Vec<Track>)>> {
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), id.as_str()) {
                return provider.playlist(raw).await;
            }
        }
        Ok(None)
    }

    /// The provider credits for a scoped track, when its source answers them.
    pub async fn credits_for(&self, id: &TrackId) -> Result<Vec<music::Credit>> {
        let TrackId::Provider(text) = id else {
            bail!("not a provider track");
        };
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), text) {
                return provider.song_credits(raw).await;
            }
        }
        bail!("no source owns that track")
    }

    /// A provider station seeded by a scoped track, scoped for this source.
    pub async fn similar_for(&self, id: &TrackId) -> Result<Vec<Track>> {
        let TrackId::Provider(text) = id else {
            bail!("not a provider track");
        };
        for provider in &self.providers {
            if let Some(raw) = unscope(provider.id(), text) {
                return provider.song_similar(raw).await;
            }
        }
        bail!("no source owns that track")
    }

    /// How a source signs in: `cookie`, `credentials`, or `interactive`.
    pub fn sign_in_kind(&self, source: &str) -> Option<&'static str> {
        let provider = self
            .providers
            .iter()
            .find(|provider| provider.id() == source)?;
        Some(match provider.id() {
            "subsonic" | "jellyfin" => "credentials",
            "youtube" | "soundcloud" | "deezer" | "apple" => "cookie",
            _ => "interactive",
        })
    }

    /// The browser sign-in page of one source, when it has one.
    pub fn web_sign_in(&self, source: &str) -> Option<music::WebSignIn> {
        self.providers
            .iter()
            .find(|provider| provider.id() == source)
            .and_then(|provider| provider.web_sign_in())
    }

    /// Restores every stored source, logging a failure and keeping the rest available.
    pub async fn restore(&self) {
        for provider in &self.providers {
            if let Err(error) = provider.restore().await {
                log::warn!("sources: cannot restore {}: {error:#}", provider.id());
            }
        }
    }

    /// Runs a connect or disconnect for one source.
    pub async fn act(&self, source: &str, action: SourceAction) -> Result<SourceStatus> {
        let Some(provider) = self
            .providers
            .iter()
            .find(|provider| provider.id() == source)
        else {
            bail!("no source named {source}");
        };
        match action {
            SourceAction::Guest => provider.connect_guest().await,
            SourceAction::Secret { secret } => provider.connect_secret(secret).await,
            SourceAction::Credentials {
                server,
                username,
                password,
            } => {
                provider
                    .connect_credentials(server, username, password)
                    .await
            }
            SourceAction::Default => provider.connect_default().await,
            SourceAction::Disconnect => provider.disconnect().await,
        }
    }
}

/// The source action a backend login or logout command applies.
#[derive(Debug)]
pub enum SourceAction {
    Guest,
    Secret {
        secret: String,
    },
    Credentials {
        server: String,
        username: String,
        password: String,
    },
    Default,
    Disconnect,
}

fn scope(source: &str, raw: &str) -> String {
    let mut text = String::with_capacity(source.len() + 1 + raw.len());
    text.push_str(source);
    text.push(SCOPE_SEPARATOR);
    text.push_str(raw);
    text
}

pub(crate) fn unscope<'a>(source: &str, text: &'a str) -> Option<&'a str> {
    text.strip_prefix(source)
        .and_then(|rest| rest.strip_prefix(SCOPE_SEPARATOR))
}

/// Wraps every provider id on a track with the source slug.
fn scope_track(source: &str, mut track: Track) -> Track {
    track.id = track.id.map(|id| match id {
        TrackId::Provider(raw) => TrackId::Provider(scope(source, &raw)),
        other => other,
    });
    track.album_id = track
        .album_id
        .map(|id| ItemId::provider(scope(source, id.as_str())));
    let artists: Vec<ArtistRef> = track
        .artist_refs
        .iter()
        .cloned()
        .map(|mut artist| {
            artist.id = artist
                .id
                .map(|id| ItemId::provider(scope(source, id.as_str())));
            artist
        })
        .collect();
    track.artist_refs = artists.into();
    track
}

fn scope_album(source: &str, mut album: Album) -> Album {
    album.id = ItemId::provider(scope(source, album.id.as_str()));
    for artist in &mut album.artist_refs {
        artist.id = artist
            .id
            .take()
            .map(|id| ItemId::provider(scope(source, id.as_str())));
    }
    album
}

fn scope_playlist(source: &str, mut playlist: Playlist) -> Playlist {
    playlist.id = ItemId::provider(scope(source, playlist.id.as_str()));
    playlist
}

fn scope_artist(source: &str, mut artist: SavedArtist) -> SavedArtist {
    artist.id = ItemId::provider(scope(source, artist.id.as_str()));
    artist
}

fn scope_genre(source: &str, mut genre: Genre) -> Genre {
    genre.id = ItemId::provider(scope(source, genre.id.as_str()));
    genre
}

fn scope_item(source: &str, item: GenreItem) -> GenreItem {
    match item {
        GenreItem::Track(track) => GenreItem::Track(scope_track(source, track)),
        GenreItem::Album(album) => GenreItem::Album(scope_album(source, album)),
        GenreItem::Playlist(playlist) => GenreItem::Playlist(scope_playlist(source, playlist)),
        GenreItem::Artist(artist) => GenreItem::Artist(scope_artist(source, artist)),
        GenreItem::Genre(genre) => GenreItem::Genre(scope_genre(source, genre)),
        GenreItem::Station(mut station) => {
            station.id = ItemId::provider(scope(source, station.id.as_str()));
            GenreItem::Station(station)
        }
    }
}

fn scope_featured(source: &str, mut featured: Featured) -> Featured {
    featured.item = scope_item(source, featured.item);
    featured
}

fn scope_genre_detail(source: &str, mut detail: GenreDetail) -> GenreDetail {
    detail.featured = detail
        .featured
        .into_iter()
        .map(|featured| scope_featured(source, featured))
        .collect();
    detail.sections = detail
        .sections
        .into_iter()
        .map(|section| scope_section(source, section))
        .collect();
    detail
}

fn scope_section(source: &str, mut section: GenreSection) -> GenreSection {
    section.items = section
        .items
        .into_iter()
        .map(|item| scope_item(source, item))
        .collect();
    section
}

/// Scopes every playlist and folder id in a provider's folder outline for the server library.
fn scope_outline_entry(source: &str, entry: OutlineEntry) -> OutlineEntry {
    match entry {
        OutlineEntry::Playlist(id) => {
            OutlineEntry::Playlist(ItemId::provider(scope(source, id.as_str())))
        }
        OutlineEntry::Folder(mut folder) => {
            folder.id = ItemId::provider(scope(source, folder.id.as_str()));
            folder.entries = folder
                .entries
                .into_iter()
                .map(|entry| scope_outline_entry(source, entry))
                .collect();
            OutlineEntry::Folder(folder)
        }
    }
}

/// Finds one folder in an outline along with the folder that holds it and its direct entries.
fn find_folder(
    entries: &[OutlineEntry],
    target: &ItemId,
    parent: Option<&ItemId>,
    found_parent: &mut Option<ItemId>,
    inside: &mut Option<Vec<OutlineEntry>>,
) {
    for entry in entries {
        let OutlineEntry::Folder(folder) = entry else {
            continue;
        };
        if &folder.id == target {
            *found_parent = parent.cloned();
            *inside = Some(folder.entries.clone());
            return;
        }
        find_folder(
            &folder.entries,
            target,
            Some(&folder.id),
            found_parent,
            inside,
        );
        if inside.is_some() {
            return;
        }
    }
}

/// The raw provider entry an outline entry names, for a folder move.
fn entry_filed(source: &str, entry: &OutlineEntry) -> Option<Filed> {
    match entry {
        OutlineEntry::Playlist(id) => {
            unscope(source, id.as_str()).map(|raw| Filed::Playlist(ItemId::provider(raw)))
        }
        OutlineEntry::Folder(folder) => {
            unscope(source, folder.id.as_str()).map(|raw| Filed::Folder(ItemId::provider(raw)))
        }
    }
}

fn scope_home(source: &str, feed: HomeFeed) -> HomeFeed {
    HomeFeed {
        listen_again: feed
            .listen_again
            .into_iter()
            .map(|item| scope_item(source, item))
            .collect(),
        quick_picks: feed.quick_picks.map(|tracks| {
            tracks
                .into_iter()
                .map(|track| scope_track(source, track))
                .collect()
        }),
        sections: feed
            .sections
            .into_iter()
            .map(|section| scope_section(source, section))
            .collect(),
    }
}

/// The YouTube Music source: sign-in through the youtube provider, library tracks from the
/// account's saved songs (or the public home feed for a guest), and the engine capture factory.
pub struct YouTubeSource {
    provider: YouTubeProvider,
    state: Mutex<SourceState>,
}

struct SourceState {
    connection: Option<YouTubeConnection>,
    tracks: Vec<Track>,
    playlists: Vec<SourcePlaylist>,
}

struct YouTubeConnection {
    capture: Arc<dyn PlaybackFactory>,
    api: Arc<dyn MusicApi>,
    features: music::Features,
    profile: UserProfile,
    guest: bool,
    account: Option<String>,
    liked_tracks: HashSet<TrackId>,
    saved_albums: HashSet<ItemId>,
    followed_artists: HashSet<ItemId>,
}

impl YouTubeSource {
    pub fn new(provider: YouTubeProvider) -> Self {
        Self {
            provider,
            state: Mutex::new(SourceState {
                connection: None,
                tracks: Vec::new(),
                playlists: Vec::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, SourceState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn install(&self, session: music::ProviderSession) {
        let guest = !session.authenticated;
        let account = if guest {
            None
        } else {
            Some(session.profile.display_name.clone())
        };
        let profile = session.profile.clone();
        let capture = session.playback;
        let api = session.api;
        let (tracks, playlists, liked_tracks) = load_source(api.clone(), guest, self.id()).await;
        let saved_albums = if guest {
            HashSet::new()
        } else {
            match api.saved_albums().await {
                Ok(albums) => albums
                    .into_iter()
                    .map(|album| ItemId::provider(scope(self.id(), album.id.as_str())))
                    .collect(),
                Err(error) => {
                    log::warn!("sources: cannot read saved albums: {error:#}");
                    HashSet::new()
                }
            }
        };
        let followed_artists = if guest {
            HashSet::new()
        } else {
            match api.saved_artists().await {
                Ok(artists) => artists
                    .into_iter()
                    .map(|artist| ItemId::provider(scope(self.id(), artist.id.as_str())))
                    .collect(),
                Err(error) => {
                    log::warn!("sources: cannot read followed artists: {error:#}");
                    HashSet::new()
                }
            }
        };
        log::info!(
            "sources: youtube connected with {} tracks across {} playlists",
            tracks.len(),
            playlists.len()
        );
        let mut state = self.lock();
        state.connection = Some(YouTubeConnection {
            capture,
            api,
            features: session.features,
            profile,
            guest,
            account,
            liked_tracks,
            saved_albums,
            followed_artists,
        });
        state.tracks = tracks;
        state.playlists = playlists;
    }

    fn feature_available<T: music::Feature + ?Sized>(&self) -> bool {
        let state = self.lock();
        state
            .connection
            .as_ref()
            .is_some_and(|connection| connection.features.has::<T>())
    }

    fn connection_parts(&self) -> Result<(Arc<dyn MusicApi>, music::Features)> {
        let state = self.lock();
        let connection = state
            .connection
            .as_ref()
            .context("the YouTube source is not connected")?;
        Ok((connection.api.clone(), connection.features.clone()))
    }
}

impl Default for YouTubeSource {
    fn default() -> Self {
        Self::new(YouTubeProvider::new())
    }
}

async fn load_source(
    api: Arc<dyn MusicApi>,
    guest: bool,
    source: &'static str,
) -> (Vec<Track>, Vec<SourcePlaylist>, HashSet<TrackId>) {
    let saved = if guest {
        Vec::new()
    } else {
        match api.saved_tracks().await {
            Ok(tracks) => tracks,
            Err(error) => {
                log::warn!("sources: cannot read YouTube's liked songs: {error:#}");
                Vec::new()
            }
        }
    };
    let (base, saved_base) = match saved.is_empty() {
        true => match api.home().await {
            Ok(feed) => (home_tracks(feed), false),
            Err(error) => {
                log::warn!("sources: cannot read YouTube's home feed: {error:#}");
                (Vec::new(), false)
            }
        },
        false => (saved, true),
    };
    let mut liked_tracks: HashSet<TrackId> = HashSet::new();
    let mut seen: HashSet<TrackId> = HashSet::new();
    let mut tracks: Vec<Track> = Vec::new();
    for track in base {
        let track = scope_track(source, track);
        if let Some(id) = track.id.as_ref() {
            if saved_base {
                liked_tracks.insert(id.clone());
            }
            if seen.insert(id.clone()) {
                tracks.push(track);
            }
        }
    }

    let raw_playlists = if guest {
        Vec::new()
    } else {
        match api.playlists().await {
            Ok(playlists) => playlists,
            Err(error) => {
                log::warn!("sources: cannot read YouTube's playlists: {error:#}");
                Vec::new()
            }
        }
    };
    let fetched: Vec<(music::Playlist, Vec<Track>)> = stream::iter(raw_playlists)
        .map(|playlist| {
            let api = api.clone();
            async move {
                let id = playlist.id.as_str().to_owned();
                let tracks = fetch_playlist(api.as_ref(), &id).await;
                (playlist, tracks)
            }
        })
        .buffered(4)
        .collect()
        .await;

    let mut playlists = Vec::new();
    for (playlist, playlist_tracks) in fetched {
        let mut track_ids = Vec::new();
        for track in playlist_tracks {
            let track = scope_track(source, track);
            let Some(id) = track.id.as_ref().map(ToString::to_string) else {
                continue;
            };
            track_ids.push(id);
            if let Some(track_id) = track.id.as_ref()
                && seen.insert(track_id.clone())
            {
                tracks.push(track);
            }
        }
        playlists.push(SourcePlaylist {
            id: scope(source, playlist.id.as_str()),
            source,
            name: playlist.name,
            cover: playlist.cover,
            track_ids,
            owned: playlist.owned,
            public: playlist.public,
        });
    }
    (tracks, playlists, liked_tracks)
}

/// Reads every page of one provider playlist, logging a page failure and keeping what arrived.
async fn fetch_playlist(api: &dyn MusicApi, id: &str) -> Vec<Track> {
    let detail = match api.playlist(id).await {
        Ok(detail) => detail,
        Err(error) => {
            log::warn!("sources: cannot read YouTube playlist {id}: {error:#}");
            return Vec::new();
        }
    };
    let mut tracks = detail.tracks;
    let mut next = detail.continuation;
    for _ in 0..50 {
        let Some(token) = next else {
            break;
        };
        match api.playlist_continuation(&token).await {
            Ok((more, continuation)) => {
                tracks.extend(more);
                next = continuation;
            }
            Err(error) => {
                log::warn!("sources: cannot read more of YouTube playlist {id}: {error:#}");
                break;
            }
        }
    }
    tracks
}

fn home_tracks(feed: music::HomeFeed) -> Vec<Track> {
    let mut tracks = Vec::new();
    let mut push = |track: Track| {
        if let Some(id) = track.id.as_ref()
            && !tracks
                .iter()
                .any(|known: &Track| known.id.as_ref() == Some(id))
        {
            tracks.push(track);
        }
    };
    if let Some(picks) = feed.quick_picks {
        for track in picks {
            push(track);
        }
    }
    for item in feed.listen_again {
        if let music::GenreItem::Track(track) = item {
            push(track);
        }
    }
    for section in feed.sections {
        for item in section.items {
            if let music::GenreItem::Track(track) = item {
                push(track);
            }
        }
    }
    tracks
}

#[async_trait]
impl SourceProvider for YouTubeSource {
    fn id(&self) -> &'static str {
        "youtube"
    }

    fn connect_handle(&self) -> Option<Arc<music::connect::Connect>> {
        self.connection_parts()
            .ok()
            .and_then(|(api, _)| api.connect())
    }

    fn status(&self) -> SourceStatus {
        let state = self.lock();
        let tracks = state.tracks.len();
        match state.connection.as_ref() {
            Some(connection) => SourceStatus {
                id: self.id(),
                connected: true,
                guest: connection.guest,
                account: connection.account.clone(),
                tracks,
            },
            None => SourceStatus {
                id: self.id(),
                connected: false,
                guest: false,
                account: None,
                tracks: 0,
            },
        }
    }

    fn tracks(&self) -> Vec<Track> {
        self.lock().tracks.clone()
    }

    fn playlists(&self) -> Vec<SourcePlaylist> {
        self.lock().playlists.clone()
    }

    fn capture(&self, raw: &str) -> Option<(Arc<dyn PlaybackFactory>, TrackId)> {
        let state = self.lock();
        let connection = state.connection.as_ref()?;
        Some((
            connection.capture.clone(),
            TrackId::Provider(raw.to_owned()),
        ))
    }

    fn web_sign_in(&self) -> Option<music::WebSignIn> {
        self.provider.web_sign_in()
    }

    async fn song_credits(&self, raw: &str) -> Result<Vec<music::Credit>> {
        let (api, _) = self.connection_parts()?;
        api.credits(raw).await
    }

    async fn home(&self) -> Result<HomeFeed> {
        let (api, _) = self.connection_parts()?;
        let feed = api.home().await?;
        Ok(scope_home(self.id(), feed))
    }

    async fn album(&self, raw: &str) -> Result<Option<(Album, Vec<Track>)>> {
        let (api, _) = self.connection_parts()?;
        let mut detail = api.album(raw).await?;
        detail.hold_unreleased();
        let album = scope_album(self.id(), detail.album);
        let tracks = detail
            .tracks
            .into_iter()
            .map(|track| scope_track(self.id(), track))
            .collect();
        Ok(Some((album, tracks)))
    }

    fn offers_editors_picks(&self) -> bool {
        self.feature_available::<dyn EditorsPicks>()
    }

    fn offers_new_releases(&self) -> bool {
        self.feature_available::<dyn NewReleases>()
    }

    async fn editors_picks(&self) -> Result<Option<GenreDetail>> {
        let (_, features) = self.connection_parts()?;
        let Some(picks) = features.get::<dyn EditorsPicks>() else {
            return Ok(None);
        };
        let detail = picks.editors_picks().await?;
        Ok(Some(scope_genre_detail(self.id(), detail)))
    }

    async fn new_releases(&self, since: Date, appearances: bool) -> Result<Option<Vec<Album>>> {
        let (api, features) = self.connection_parts()?;
        let Some(releases) = features.get::<dyn NewReleases>() else {
            return Ok(None);
        };
        let artists = api.saved_artists().await?;
        let ids: Vec<String> = artists.iter().map(|artist| artist.id.to_string()).collect();
        let answers = releases.releases_since(&ids, since, appearances).await?;
        let mut seen = HashSet::new();
        let mut albums = Vec::new();
        for (catalogue, _older) in answers.into_iter().flatten() {
            for album in catalogue.albums {
                let scoped = scope_album(self.id(), album);
                if seen.insert(scoped.id.clone()) {
                    albums.push(scoped);
                }
            }
        }
        Ok(Some(albums))
    }

    fn offers_search(&self) -> bool {
        self.lock().connection.is_some()
    }

    async fn search_all(&self, query: &str) -> Result<Option<Found>> {
        let (api, _) = self.connection_parts()?;
        let found = api.search_all(query).await;
        Ok(Some(Found {
            tracks: found.tracks.map(|rows| {
                rows.into_iter()
                    .map(|row| scope_track(self.id(), row))
                    .collect()
            }),
            albums: found.albums.map(|rows| {
                rows.into_iter()
                    .map(|row| scope_album(self.id(), row))
                    .collect()
            }),
            playlists: found.playlists.map(|rows| {
                rows.into_iter()
                    .map(|row| scope_playlist(self.id(), row))
                    .collect()
            }),
            artists: found.artists.map(|rows| {
                rows.into_iter()
                    .map(|row| scope_artist(self.id(), row))
                    .collect()
            }),
            mixed: found.mixed,
        }))
    }

    async fn playlist(&self, raw: &str) -> Result<Option<(Playlist, Vec<Track>)>> {
        let (api, _) = self.connection_parts()?;
        let detail = api.playlist(raw).await?;
        let playlist = scope_playlist(self.id(), detail.playlist);
        let tracks = detail
            .tracks
            .into_iter()
            .map(|track| scope_track(self.id(), track))
            .collect();
        Ok(Some((playlist, tracks)))
    }

    async fn genres(&self) -> Result<Vec<Genre>> {
        let (api, _) = self.connection_parts()?;
        Ok(api
            .genres()
            .await?
            .into_iter()
            .map(|genre| scope_genre(self.id(), genre))
            .collect())
    }

    async fn genre(&self, raw: &str) -> Result<Option<GenreDetail>> {
        let (api, _) = self.connection_parts()?;
        let detail = api.genre(raw).await?;
        Ok(Some(scope_genre_detail(self.id(), detail)))
    }

    fn account(&self) -> Option<UserProfile> {
        self.lock()
            .connection
            .as_ref()
            .filter(|connection| !connection.guest)
            .map(|connection| connection.profile.clone())
    }

    fn offers_account_pages(&self) -> bool {
        self.feature_available::<dyn Profiles>()
    }

    fn offers_playlist_edits(&self) -> bool {
        self.lock()
            .connection
            .as_ref()
            .is_some_and(|connection| !connection.guest)
    }

    fn offers_saves(&self) -> bool {
        self.lock()
            .connection
            .as_ref()
            .is_some_and(|connection| !connection.guest)
    }

    fn is_track_liked(&self, id: &TrackId) -> bool {
        self.lock()
            .connection
            .as_ref()
            .is_some_and(|connection| connection.liked_tracks.contains(id))
    }

    fn is_album_saved(&self, id: &ItemId) -> bool {
        self.lock()
            .connection
            .as_ref()
            .is_some_and(|connection| connection.saved_albums.contains(id))
    }

    fn is_artist_followed(&self, id: &ItemId) -> bool {
        self.lock()
            .connection
            .as_ref()
            .is_some_and(|connection| connection.followed_artists.contains(id))
    }

    async fn create_playlist(&self, name: &str) -> Result<Option<String>> {
        let (api, _) = self.connection_parts()?;
        let raw = api.create_playlist(name).await?;
        let id = scope(self.id(), &raw);
        let mut state = self.lock();
        if state
            .connection
            .as_ref()
            .is_some_and(|connection| !connection.guest)
        {
            state.playlists.push(SourcePlaylist {
                id: id.clone(),
                source: self.id(),
                name: name.to_owned(),
                cover: None,
                track_ids: Vec::new(),
                owned: true,
                public: false,
            });
        }
        Ok(Some(id))
    }

    async fn rename_playlist(&self, raw: &str, name: &str) -> Result<Option<()>> {
        let (api, _) = self.connection_parts()?;
        api.rename_playlist(raw, name).await?;
        let id = scope(self.id(), raw);
        let mut state = self.lock();
        if let Some(playlist) = state
            .playlists
            .iter_mut()
            .find(|playlist| playlist.id == id)
        {
            playlist.name = name.to_owned();
        }
        Ok(Some(()))
    }

    async fn delete_playlist(&self, raw: &str) -> Result<Option<()>> {
        let (api, _) = self.connection_parts()?;
        api.delete_playlist(raw).await?;
        let id = scope(self.id(), raw);
        self.lock().playlists.retain(|playlist| playlist.id != id);
        Ok(Some(()))
    }

    async fn add_playlist_track(&self, raw_playlist: &str, raw_track: &str) -> Result<Option<()>> {
        let (api, _) = self.connection_parts()?;
        api.add_track_to_playlist(raw_playlist, raw_track).await?;
        let id = scope(self.id(), raw_playlist);
        let scoped_track = scope(self.id(), raw_track);
        let mut state = self.lock();
        if let Some(playlist) = state
            .playlists
            .iter_mut()
            .find(|playlist| playlist.id == id)
        {
            playlist.track_ids.push(scoped_track);
        }
        Ok(Some(()))
    }

    async fn remove_playlist_track_at(
        &self,
        raw_playlist: &str,
        index: usize,
    ) -> Result<Option<()>> {
        let (api, _) = self.connection_parts()?;
        let id = scope(self.id(), raw_playlist);
        let scoped_track = {
            let state = self.lock();
            state
                .playlists
                .iter()
                .find(|playlist| playlist.id == id)
                .and_then(|playlist| playlist.track_ids.get(index).cloned())
        };
        let Some(scoped_track) = scoped_track else {
            bail!("no playlist track at that position");
        };
        let raw_track = unscope(self.id(), &scoped_track).unwrap_or(scoped_track.as_str());
        api.remove_track_from_playlist(raw_playlist, raw_track)
            .await?;
        let mut state = self.lock();
        if let Some(playlist) = state
            .playlists
            .iter_mut()
            .find(|playlist| playlist.id == id)
            && index < playlist.track_ids.len()
        {
            playlist.track_ids.remove(index);
        }
        Ok(Some(()))
    }

    async fn move_playlist_track(
        &self,
        raw_playlist: &str,
        from: usize,
        to: usize,
    ) -> Result<Option<()>> {
        let (_, features) = self.connection_parts()?;
        let Some(order) = features.get::<dyn PlaylistOrder>() else {
            return Ok(None);
        };
        let id = scope(self.id(), raw_playlist);
        let seen_scoped = {
            let state = self.lock();
            state
                .playlists
                .iter()
                .find(|playlist| playlist.id == id)
                .map(|playlist| playlist.track_ids.clone())
                .context("the playlist is not in the library")?
        };
        if from >= seen_scoped.len() || to >= seen_scoped.len() || from == to {
            bail!("no playlist track at that position");
        }
        let seen: Vec<String> = seen_scoped
            .iter()
            .map(|id| unscope(self.id(), id).unwrap_or(id).to_owned())
            .collect();
        let mut wanted = seen.clone();
        let moved = wanted.remove(from);
        wanted.insert(to, moved);
        order.reorder_playlist(raw_playlist, &seen, &wanted).await?;
        let wanted_scoped: Vec<String> = wanted.iter().map(|id| scope(self.id(), id)).collect();
        let mut state = self.lock();
        if let Some(playlist) = state
            .playlists
            .iter_mut()
            .find(|playlist| playlist.id == id)
        {
            playlist.track_ids = wanted_scoped;
        }
        Ok(Some(()))
    }

    async fn set_playlist_public(&self, raw_playlist: &str, public: bool) -> Result<Option<()>> {
        let (_, features) = self.connection_parts()?;
        let Some(visibility) = features.get::<dyn PlaylistVisibility>() else {
            return Ok(None);
        };
        visibility.set_playlist_public(raw_playlist, public).await?;
        let id = scope(self.id(), raw_playlist);
        let mut state = self.lock();
        if let Some(playlist) = state
            .playlists
            .iter_mut()
            .find(|playlist| playlist.id == id)
        {
            playlist.public = public;
        }
        Ok(Some(()))
    }

    async fn set_track_saved(&self, raw: &str, saved: bool) -> Result<Option<()>> {
        let (api, _) = self.connection_parts()?;
        api.set_track_saved(raw, saved).await?;
        let scoped = TrackId::Provider(scope(self.id(), raw));
        if let Some(connection) = self.lock().connection.as_mut() {
            if saved {
                connection.liked_tracks.insert(scoped);
            } else {
                connection.liked_tracks.remove(&scoped);
            }
        }
        Ok(Some(()))
    }

    async fn set_album_saved(&self, raw: &str, saved: bool) -> Result<Option<()>> {
        let (api, _) = self.connection_parts()?;
        api.set_album_saved(raw, saved).await?;
        let scoped = ItemId::provider(scope(self.id(), raw));
        let mut state = self.lock();
        if let Some(connection) = state.connection.as_mut() {
            if saved {
                connection.saved_albums.insert(scoped);
            } else {
                connection.saved_albums.remove(&scoped);
            }
        }
        Ok(Some(()))
    }

    async fn set_artist_saved(&self, raw: &str, saved: bool) -> Result<Option<()>> {
        let (api, _) = self.connection_parts()?;
        api.set_artist_saved(raw, saved).await?;
        let scoped = ItemId::provider(scope(self.id(), raw));
        let mut state = self.lock();
        if let Some(connection) = state.connection.as_mut() {
            if saved {
                connection.followed_artists.insert(scoped);
            } else {
                connection.followed_artists.remove(&scoped);
            }
        }
        Ok(Some(()))
    }

    fn offers_folders(&self) -> bool {
        self.feature_available::<dyn PlaylistFolders>()
            || self.feature_available::<dyn FolderEdits>()
    }

    fn offers_folder_edits(&self) -> bool {
        self.feature_available::<dyn FolderEdits>()
    }

    async fn playlist_outline(&self) -> Result<Option<Vec<OutlineEntry>>> {
        let (_, features) = self.connection_parts()?;
        let Some(folders) = features.get::<dyn PlaylistFolders>() else {
            return Ok(None);
        };
        let entries = folders.playlist_outline().await?;
        Ok(Some(
            entries
                .into_iter()
                .map(|entry| scope_outline_entry(self.id(), entry))
                .collect(),
        ))
    }

    async fn create_folder(&self, name: &str, parent: Option<&ItemId>) -> Result<Option<ItemId>> {
        let (_, features) = self.connection_parts()?;
        let Some(edits) = features.get::<dyn FolderEdits>() else {
            return Ok(None);
        };
        Ok(Some(edits.create_folder(name, parent).await?))
    }

    async fn rename_folder(&self, raw: &str, name: &str) -> Result<Option<()>> {
        let (_, features) = self.connection_parts()?;
        let Some(edits) = features.get::<dyn FolderEdits>() else {
            return Ok(None);
        };
        let folder = ItemId::provider(raw);
        edits.rename_folder(&folder, name).await?;
        Ok(Some(()))
    }

    async fn delete_folder(&self, raw: &str) -> Result<Option<()>> {
        let (_, features) = self.connection_parts()?;
        let Some(edits) = features.get::<dyn FolderEdits>() else {
            return Ok(None);
        };
        let folder = ItemId::provider(raw);
        edits.delete_folder(&folder).await?;
        Ok(Some(()))
    }

    async fn move_to_folder(&self, entry: &Filed, folder: Option<&ItemId>) -> Result<Option<()>> {
        let (_, features) = self.connection_parts()?;
        let Some(edits) = features.get::<dyn FolderEdits>() else {
            return Ok(None);
        };
        edits.move_to_folder(entry, folder).await?;
        Ok(Some(()))
    }

    async fn user(&self, raw: &str) -> Result<Option<UserDetail>> {
        let (_, features) = self.connection_parts()?;
        let Some(profiles) = features.get::<dyn Profiles>() else {
            return Ok(None);
        };
        let mut detail = profiles.user(raw).await?;
        for shelf in &mut detail.shelves {
            shelf.items = shelf
                .items
                .drain(..)
                .map(|item| scope_item(self.id(), item))
                .collect();
        }
        Ok(Some(detail))
    }

    async fn collection_radio(&self, seed: RadioSeed, raw: &str) -> Result<Vec<Track>> {
        let (_, features) = self.connection_parts()?;
        let Some(radio) = features.get::<dyn music::features::CollectionRadio>() else {
            return Ok(Vec::new());
        };
        let mut from: Option<String> = None;
        let mut tracks = Vec::new();
        loop {
            let (page, next) = radio.collection_radio(seed, raw, from.as_deref()).await?;
            tracks.extend(page.into_iter().map(|track| scope_track(self.id(), track)));
            from = next;
            if tracks.len() >= 50 || from.is_none() {
                break;
            }
        }
        Ok(tracks)
    }

    async fn song_similar(&self, raw: &str) -> Result<Vec<Track>> {
        let (_, features) = self.connection_parts()?;
        let Some(radio) = features.get::<dyn music::features::Radio>() else {
            return Ok(Vec::new());
        };
        let (tracks, _) = radio.track_radio(raw, None).await?;
        Ok(tracks
            .into_iter()
            .map(|track| scope_track(self.id(), track))
            .collect())
    }

    async fn restore(&self) -> Result<()> {
        if !self.provider.stored() {
            return Ok(());
        }
        let session = self
            .provider
            .restore()
            .await
            .context("cannot restore the YouTube sign-in")?
            .context("the stored YouTube sign-in is no longer valid")?;
        self.install(session).await;
        Ok(())
    }

    async fn connect_guest(&self) -> Result<SourceStatus> {
        let (_sender, input) = tokio::sync::mpsc::unbounded_channel();
        let session = self
            .provider
            .sign_in(SignIn::Anonymous, Arc::new(|_| {}), input)
            .await
            .context("cannot start a YouTube guest session")?;
        self.install(session).await;
        Ok(self.status())
    }

    async fn connect_secret(&self, secret: String) -> Result<SourceStatus> {
        let secret = secret.trim();
        if secret.is_empty() {
            bail!("a cookie header is required");
        }
        let (sender, input) = tokio::sync::mpsc::unbounded_channel();
        let prompt_sender = sender.clone();
        let prompt: music::PromptSink = Arc::new(move |prompt| {
            if let SignInPrompt::Accounts(choices) = prompt
                && let Some(first) = choices.accounts.first()
            {
                let _ = prompt_sender.send(first.id.clone());
            }
        });
        sender
            .send(secret.to_owned())
            .map_err(|_| anyhow::anyhow!("cannot start the YouTube sign-in"))?;
        let session = self
            .provider
            .sign_in(SignIn::Secret, prompt, input)
            .await
            .context("cannot sign in to YouTube Music with those cookies")?;
        self.install(session).await;
        Ok(self.status())
    }

    async fn disconnect(&self) -> Result<SourceStatus> {
        self.provider.sign_out();
        let mut state = self.lock();
        state.connection = None;
        state.tracks.clear();
        state.playlists.clear();
        drop(state);
        Ok(self.status())
    }
}

struct MusicSource {
    provider: Arc<dyn music::MusicProvider>,
    state: Mutex<MusicState>,
}

struct MusicState {
    connection: Option<MusicConnection>,
    tracks: Vec<Track>,
    playlists: Vec<SourcePlaylist>,
}

struct MusicConnection {
    capture: Arc<dyn PlaybackFactory>,
    api: Arc<dyn MusicApi>,
    features: music::Features,
    profile: UserProfile,
    guest: bool,
    account: Option<String>,
    liked_tracks: HashSet<TrackId>,
    saved_albums: HashSet<ItemId>,
    followed_artists: HashSet<ItemId>,
}

impl MusicSource {
    fn new(provider: Arc<dyn music::MusicProvider>) -> Self {
        Self {
            provider,
            state: Mutex::new(MusicState {
                connection: None,
                tracks: Vec::new(),
                playlists: Vec::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, MusicState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn feature_available<T: music::Feature + ?Sized>(&self) -> bool {
        self.lock()
            .connection
            .as_ref()
            .is_some_and(|connection| connection.features.has::<T>())
    }

    fn connection_parts(&self) -> Result<(Arc<dyn MusicApi>, music::Features)> {
        let state = self.lock();
        let connection = state
            .connection
            .as_ref()
            .with_context(|| format!("the {} source is not connected", self.provider.slug()))?;
        Ok((connection.api.clone(), connection.features.clone()))
    }

    async fn install(&self, session: music::ProviderSession) {
        let source = self.id();
        let guest = !session.authenticated;
        let account = (!guest).then(|| session.profile.display_name.clone());
        let profile = session.profile.clone();
        let capture = session.playback;
        let api = session.api;
        let (tracks, playlists, liked_tracks) = load_source(api.clone(), guest, source).await;
        let saved_albums = if guest {
            HashSet::new()
        } else {
            match api.saved_albums().await {
                Ok(albums) => albums
                    .into_iter()
                    .map(|album| ItemId::provider(scope(source, album.id.as_str())))
                    .collect(),
                Err(error) => {
                    log::warn!("sources: cannot read saved albums: {error:#}");
                    HashSet::new()
                }
            }
        };
        let followed_artists = if guest {
            HashSet::new()
        } else {
            match api.saved_artists().await {
                Ok(artists) => artists
                    .into_iter()
                    .map(|artist| ItemId::provider(scope(source, artist.id.as_str())))
                    .collect(),
                Err(error) => {
                    log::warn!("sources: cannot read followed artists: {error:#}");
                    HashSet::new()
                }
            }
        };
        log::info!(
            "sources: {source} connected with {} tracks across {} playlists",
            tracks.len(),
            playlists.len()
        );
        let mut state = self.lock();
        state.connection = Some(MusicConnection {
            capture,
            api,
            features: session.features,
            profile,
            guest,
            account,
            liked_tracks,
            saved_albums,
            followed_artists,
        });
        state.tracks = tracks;
        state.playlists = playlists;
    }

    fn prompt(
        label: &'static str,
        sender: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> music::PromptSink {
        Arc::new(move |prompt| match prompt {
            SignInPrompt::Accounts(choices) => {
                if let Some(first) = choices.accounts.first() {
                    let _ = sender.send(first.id.clone());
                }
            }
            SignInPrompt::Code { code, url } => {
                println!("{label}: open {url} and enter code {code}");
            }
            SignInPrompt::Url(url) | SignInPrompt::Window(url) => {
                println!("{label}: open {url}");
            }
            SignInPrompt::Secret => {}
        })
    }

    async fn sign_in(
        &self,
        method: SignIn,
        secret: Option<String>,
    ) -> Result<music::ProviderSession> {
        let (sender, input) = tokio::sync::mpsc::unbounded_channel();
        let label = self.provider.name();
        let prompt = Self::prompt(label, sender.clone());
        if let Some(secret) = secret {
            let _ = sender.send(secret);
        }
        self.provider
            .sign_in(method, prompt, input)
            .await
            .with_context(|| format!("cannot sign in to {}", self.provider.name()))
    }
}

#[async_trait]
impl SourceProvider for MusicSource {
    fn id(&self) -> &'static str {
        self.provider.slug()
    }

    fn connect_handle(&self) -> Option<Arc<music::connect::Connect>> {
        let state = self.lock();
        state
            .connection
            .as_ref()
            .and_then(|connection| connection.api.connect())
    }

    fn status(&self) -> SourceStatus {
        let state = self.lock();
        let tracks = state.tracks.len();
        match state.connection.as_ref() {
            Some(connection) => SourceStatus {
                id: self.id(),
                connected: true,
                guest: connection.guest,
                account: connection.account.clone(),
                tracks,
            },
            None => SourceStatus {
                id: self.id(),
                connected: false,
                guest: false,
                account: None,
                tracks: 0,
            },
        }
    }

    fn tracks(&self) -> Vec<Track> {
        self.lock().tracks.clone()
    }

    fn playlists(&self) -> Vec<SourcePlaylist> {
        self.lock().playlists.clone()
    }

    fn capture(&self, raw: &str) -> Option<(Arc<dyn PlaybackFactory>, TrackId)> {
        let state = self.lock();
        let connection = state.connection.as_ref()?;
        Some((
            connection.capture.clone(),
            TrackId::Provider(raw.to_owned()),
        ))
    }

    fn web_sign_in(&self) -> Option<music::WebSignIn> {
        self.provider.web_sign_in()
    }

    async fn song_credits(&self, raw: &str) -> Result<Vec<music::Credit>> {
        let (api, _) = self.connection_parts()?;
        api.credits(raw).await
    }

    async fn home(&self) -> Result<HomeFeed> {
        let (api, _) = self.connection_parts()?;
        Ok(scope_home(self.id(), api.home().await?))
    }

    async fn album(&self, raw: &str) -> Result<Option<(Album, Vec<Track>)>> {
        let (api, _) = self.connection_parts()?;
        let mut detail = api.album(raw).await?;
        detail.hold_unreleased();
        let album = scope_album(self.id(), detail.album);
        let tracks = detail
            .tracks
            .into_iter()
            .map(|track| scope_track(self.id(), track))
            .collect();
        Ok(Some((album, tracks)))
    }

    fn offers_editors_picks(&self) -> bool {
        self.feature_available::<dyn EditorsPicks>()
    }

    fn offers_new_releases(&self) -> bool {
        self.feature_available::<dyn NewReleases>()
    }

    fn offers_search(&self) -> bool {
        self.lock().connection.is_some()
    }

    async fn search_all(&self, query: &str) -> Result<Option<Found>> {
        let (api, _) = self.connection_parts()?;
        let found = api.search_all(query).await;
        Ok(Some(Found {
            tracks: found.tracks.map(|rows| {
                rows.into_iter()
                    .map(|row| scope_track(self.id(), row))
                    .collect()
            }),
            albums: found.albums.map(|rows| {
                rows.into_iter()
                    .map(|row| scope_album(self.id(), row))
                    .collect()
            }),
            playlists: found.playlists.map(|rows| {
                rows.into_iter()
                    .map(|row| scope_playlist(self.id(), row))
                    .collect()
            }),
            artists: found.artists.map(|rows| {
                rows.into_iter()
                    .map(|row| scope_artist(self.id(), row))
                    .collect()
            }),
            mixed: found.mixed,
        }))
    }

    async fn playlist(&self, raw: &str) -> Result<Option<(Playlist, Vec<Track>)>> {
        let (api, _) = self.connection_parts()?;
        let detail = api.playlist(raw).await?;
        let playlist = scope_playlist(self.id(), detail.playlist);
        let tracks = detail
            .tracks
            .into_iter()
            .map(|track| scope_track(self.id(), track))
            .collect();
        Ok(Some((playlist, tracks)))
    }

    async fn genres(&self) -> Result<Vec<Genre>> {
        let (api, _) = self.connection_parts()?;
        Ok(api
            .genres()
            .await?
            .into_iter()
            .map(|genre| scope_genre(self.id(), genre))
            .collect())
    }

    async fn genre(&self, raw: &str) -> Result<Option<GenreDetail>> {
        let (api, _) = self.connection_parts()?;
        let detail = api.genre(raw).await?;
        Ok(Some(scope_genre_detail(self.id(), detail)))
    }

    fn account(&self) -> Option<UserProfile> {
        self.lock()
            .connection
            .as_ref()
            .filter(|connection| !connection.guest)
            .map(|connection| connection.profile.clone())
    }

    fn offers_account_pages(&self) -> bool {
        self.feature_available::<dyn Profiles>()
    }

    fn offers_saves(&self) -> bool {
        self.lock()
            .connection
            .as_ref()
            .is_some_and(|connection| !connection.guest)
    }

    fn is_track_liked(&self, id: &TrackId) -> bool {
        self.lock()
            .connection
            .as_ref()
            .is_some_and(|connection| connection.liked_tracks.contains(id))
    }

    fn is_album_saved(&self, id: &ItemId) -> bool {
        self.lock()
            .connection
            .as_ref()
            .is_some_and(|connection| connection.saved_albums.contains(id))
    }

    fn is_artist_followed(&self, id: &ItemId) -> bool {
        self.lock()
            .connection
            .as_ref()
            .is_some_and(|connection| connection.followed_artists.contains(id))
    }

    async fn set_track_saved(&self, raw: &str, saved: bool) -> Result<Option<()>> {
        let (api, _) = self.connection_parts()?;
        api.set_track_saved(raw, saved).await?;
        let scoped = TrackId::Provider(scope(self.id(), raw));
        if let Some(connection) = self.lock().connection.as_mut() {
            if saved {
                connection.liked_tracks.insert(scoped);
            } else {
                connection.liked_tracks.remove(&scoped);
            }
        }
        Ok(Some(()))
    }

    async fn set_album_saved(&self, raw: &str, saved: bool) -> Result<Option<()>> {
        let (api, _) = self.connection_parts()?;
        api.set_album_saved(raw, saved).await?;
        let scoped = ItemId::provider(scope(self.id(), raw));
        if let Some(connection) = self.lock().connection.as_mut() {
            if saved {
                connection.saved_albums.insert(scoped);
            } else {
                connection.saved_albums.remove(&scoped);
            }
        }
        Ok(Some(()))
    }

    async fn set_artist_saved(&self, raw: &str, saved: bool) -> Result<Option<()>> {
        let (api, _) = self.connection_parts()?;
        api.set_artist_saved(raw, saved).await?;
        let scoped = ItemId::provider(scope(self.id(), raw));
        if let Some(connection) = self.lock().connection.as_mut() {
            if saved {
                connection.followed_artists.insert(scoped);
            } else {
                connection.followed_artists.remove(&scoped);
            }
        }
        Ok(Some(()))
    }

    async fn song_similar(&self, raw: &str) -> Result<Vec<Track>> {
        let (_, features) = self.connection_parts()?;
        let Some(radio) = features.get::<dyn music::features::Radio>() else {
            return Ok(Vec::new());
        };
        let (tracks, _) = radio.track_radio(raw, None).await?;
        Ok(tracks
            .into_iter()
            .map(|track| scope_track(self.id(), track))
            .collect())
    }

    async fn collection_radio(&self, seed: RadioSeed, raw: &str) -> Result<Vec<Track>> {
        let (_, features) = self.connection_parts()?;
        let Some(radio) = features.get::<dyn music::features::CollectionRadio>() else {
            return Ok(Vec::new());
        };
        let (page, _) = radio.collection_radio(seed, raw, None).await?;
        Ok(page
            .into_iter()
            .map(|track| scope_track(self.id(), track))
            .collect())
    }

    async fn restore(&self) -> Result<()> {
        if !self.provider.stored() {
            return Ok(());
        }
        let Some(session) = self
            .provider
            .restore()
            .await
            .with_context(|| format!("cannot restore the {} sign-in", self.provider.name()))?
        else {
            return Ok(());
        };
        self.install(session).await;
        Ok(())
    }

    async fn connect_guest(&self) -> Result<SourceStatus> {
        let session = self.sign_in(SignIn::Anonymous, None).await?;
        self.install(session).await;
        Ok(self.status())
    }

    async fn connect_secret(&self, secret: String) -> Result<SourceStatus> {
        let secret = secret.trim();
        if secret.is_empty() {
            bail!("a cookie header is required");
        }
        let session = self
            .sign_in(SignIn::Secret, Some(secret.to_owned()))
            .await?;
        self.install(session).await;
        Ok(self.status())
    }

    async fn connect_credentials(
        &self,
        server: String,
        username: String,
        password: String,
    ) -> Result<SourceStatus> {
        let session = self
            .sign_in(
                SignIn::Credentials {
                    server,
                    username,
                    password,
                    name: None,
                },
                None,
            )
            .await?;
        self.install(session).await;
        Ok(self.status())
    }

    async fn connect_default(&self) -> Result<SourceStatus> {
        let session = self.sign_in(SignIn::Default, None).await?;
        self.install(session).await;
        Ok(self.status())
    }

    async fn disconnect(&self) -> Result<SourceStatus> {
        self.provider.sign_out();
        let mut state = self.lock();
        state.connection = None;
        state.tracks.clear();
        state.playlists.clear();
        drop(state);
        Ok(self.status())
    }
}

/// A provider's playback factory for one of its tracks and tracks loaded from its home feed.
/// Kept for tests of the source registry.
#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track {
            id: Some(TrackId::Provider(id.to_owned())),
            name: id.to_owned(),
            artist_refs: vec![ArtistRef {
                name: "Artist".to_owned(),
                id: Some(ItemId::provider("artist-1")),
                channel: false,
            }]
            .into(),
            album_id: Some(ItemId::provider("album-1")),
            ..Track::default()
        }
    }

    #[test]
    fn scoped_track_hides_provider_ids_behind_the_source_slug() {
        let scoped = scope_track("youtube", track("video-1"));
        assert_eq!(
            scoped.id,
            Some(TrackId::Provider("youtube:video-1".to_owned()))
        );
        assert_eq!(scoped.album_id.unwrap().as_str(), "youtube:album-1");
        assert_eq!(
            scoped.artist_refs[0].id.as_ref().unwrap().as_str(),
            "youtube:artist-1"
        );
        assert_eq!(unscope("youtube", "youtube:video-1"), Some("video-1"));
        assert_eq!(unscope("youtube", "subsonic:video-1"), None);
        assert_eq!(unscope("youtube", "youtube-wrong"), None);
    }
}
