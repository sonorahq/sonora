use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
use futures::{StreamExt as _, stream};
use music::connect::Connect;
use music::cover::{self, CoverLimits};
use music::features::{
    Chapters, CollectionRadio, Comments, PlaylistCovers, PlaylistOrder, PlaylistVisibility, Radio,
    ShowPages, SkipSegments, SongPages,
};
use music::{
    Album, AlbumCatalogue, AlbumDetail, Artist, ArtistCatalogue, ArtistProfile, Chapter, Comment,
    Feed, Genre, GenreDetail, HomeFeed, MediaKind, MusicApi, Pages, Playlist, PlaylistDetail,
    RadioSeed, SUGGESTIONS, SavedArtist, ShowAbout, SkipSegment, Track, UserProfile, escape,
};
use tokio::task::JoinSet;
use ytmusic::YtMusic;
use ytmusic::dedup;
use ytmusic::library::LIKED_SONGS;

use crate::sponsorblock::SponsorBlock;
use crate::{genres, podcasts, radio, search, subscriptions, wire};

const PORTRAIT_LIMIT: usize = 24;
/// Limits concurrent album reads while building an artist's queue.
const ALBUM_READS: usize = 4;
/// YouTube documents no limit for a playlist thumbnail, so this stays near what its own upload
/// sends.
const COVER_LIMITS: CoverLimits = CoverLimits {
    side: 1200,
    bytes: 1024 * 1024,
};
const EPISODES: &str = "SE";
/// How many times a reorder reads the playlist while waiting for YouTube's listing to catch up
/// with an earlier edit, and how long it waits between reads.
const LISTING_READS: usize = 6;
const LISTING_RETRY: Duration = Duration::from_secs(1);
/// How long a song's page waits on the song's watch panel, which only adds to what the player
/// says of it, before it opens without.
const PANEL_TIMEOUT: Duration = Duration::from_secs(2);

pub struct YouTubeClient {
    api: Arc<YtMusic>,
    account: String,
    /// The handle of the Cast devices playback can be handed to, for a client a session hands
    /// out.
    remote: Option<Arc<Connect>>,
    sponsorblock: SponsorBlock,
}

impl YouTubeClient {
    pub fn new(api: Arc<YtMusic>) -> Self {
        Self {
            api,
            account: String::new(),
            remote: None,
            sponsorblock: SponsorBlock::default(),
        }
    }

    /// Hands out `remote` as the devices this client casts to. It must be called on the tokio
    /// runtime, since the handle's worker is already running.
    pub(crate) fn with_remote(mut self, remote: Arc<Connect>) -> Self {
        self.remote = Some(remote);
        self
    }

    pub fn owned_by(mut self, account: impl Into<String>) -> Self {
        self.account = account.into();
        self
    }

    async fn hydrate_durations(&self, tracks: &mut [ytmusic::Track]) {
        let mut tasks = JoinSet::new();
        for (index, track) in tracks.iter().enumerate() {
            if track.duration.is_some() {
                continue;
            }
            let Some(video_id) = track.video_id.clone() else {
                continue;
            };
            let api = self.api.clone();
            tasks.spawn(async move { (index, api.track_duration(&video_id).await) });
        }
        while let Some(result) = tasks.join_next().await {
            if let Ok((index, Some(duration))) = result {
                tracks[index].duration = Some(duration);
            }
        }
    }

    /// The liked entries that the favorites list shows as `track_id`. A liked video is listed
    /// as the song it resolves to, and likes of one song fold into a single row, so unliking the
    /// shown id alone would leave the song liked. Falls back to `track_id` when the likes cannot
    /// be read.
    async fn liked_entries(&self, track_id: &str) -> Vec<String> {
        let liked = match self.api.playlist(LIKED_SONGS).await {
            Ok(detail) => detail.tracks,
            Err(error) => {
                log::warn!("youtube: cannot read the liked songs to unlike {track_id}: {error:#}");
                return vec![track_id.to_owned()];
            }
        };
        let resolved = self.api.resolve_videos(liked.clone()).await;
        if resolved.len() != liked.len() {
            return vec![track_id.to_owned()];
        }
        let shown = resolved
            .iter()
            .chain(&liked)
            .find(|track| track.video_id.as_deref() == Some(track_id))
            .cloned();
        let mut entries: Vec<String> = match shown {
            Some(shown) => liked
                .into_iter()
                .zip(resolved)
                .filter(|(_, song)| dedup::collapse(vec![shown.clone(), song.clone()]).len() == 1)
                .filter_map(|(entry, _)| entry.video_id)
                .collect(),
            None => Vec::new(),
        };
        if !entries.iter().any(|id| id == track_id) {
            entries.push(track_id.to_owned());
        }
        entries
    }

    /// Sends `actions` to one of the listener's playlists and fails unless YouTube reports that
    /// it applied them.
    async fn edit_playlist(&self, playlist_id: &str, actions: serde_json::Value) -> Result<()> {
        let reply = self
            .api
            .execute(
                "browse/edit_playlist",
                ytmusic::Client::Music,
                serde_json::json!({
                    "playlistId": playlist_id.strip_prefix("VL").unwrap_or(playlist_id),
                    "actions": actions,
                }),
            )
            .await?;
        match reply["status"].as_str() {
            Some("STATUS_SUCCEEDED") => Ok(()),
            status => anyhow::bail!(
                "YouTube refused the edit: {}",
                status.unwrap_or("no status")
            ),
        }
    }
}

#[async_trait]
impl MusicApi for YouTubeClient {
    fn connect(&self) -> Option<Arc<Connect>> {
        self.remote.clone()
    }

    fn share_url(&self, kind: MediaKind, id: &str) -> Option<String> {
        let id = escape::component(id);
        let url = match kind {
            MediaKind::Track => format!("https://music.youtube.com/watch?v={id}"),
            MediaKind::Album => format!("https://music.youtube.com/browse/{id}"),
            MediaKind::Artist => format!("https://music.youtube.com/channel/{id}"),
            MediaKind::Playlist => format!("https://music.youtube.com/playlist?list={id}"),
        };
        Some(url)
    }

    /// An album is one browse. A playlist searches for every video row on it and an artist asks
    /// for every top track without a length, and Google answers a burst by blocking the network.
    fn reads_ahead(&self, kind: MediaKind) -> bool {
        kind == MediaKind::Album
    }

    async fn profile(&self) -> Result<UserProfile> {
        Ok(wire::profile(self.api.profile().await?))
    }

    async fn artist(&self, artist_id: &str) -> Result<Artist> {
        let mut artist = self.api.artist(artist_id).await?;
        self.hydrate_durations(&mut artist.top_tracks).await;
        Ok(wire::artist(artist))
    }

    /// The whole discography, since the artist page `artist` reads holds only ten albums and
    /// ten singles.
    async fn artist_catalogue(&self, artist_id: &str, _known: &[Track]) -> Result<ArtistCatalogue> {
        let albums = self
            .api
            .discography(artist_id)
            .await
            .with_context(|| format!("cannot load the discography of artist {artist_id}"))?;
        Ok(ArtistCatalogue {
            albums: albums.into_iter().map(wire::album).collect(),
            ..ArtistCatalogue::default()
        })
    }

    /// Starts with YouTube's ranked songs, then adds album tracks newest first.
    /// The ranked playlist is capped by YouTube, so album reads supply the remaining songs.
    async fn artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let (artist, albums) =
            tokio::join!(self.api.artist(artist_id), self.api.discography(artist_id));
        let mut artist = artist?;
        self.hydrate_durations(&mut artist.top_tracks).await;
        let mut tracks: Vec<Track> = artist.top_tracks.into_iter().map(wire::track).collect();
        let ranked = async {
            match artist.songs {
                Some(songs) => self.playlist_tracks(&songs).await,
                None => Ok(Vec::new()),
            }
        };
        let albums = match albums {
            Ok(albums) => albums,
            Err(error) => {
                log::warn!("youtube: cannot read the discography of {artist_id}: {error:#}");
                artist.albums.into_iter().chain(artist.singles).collect()
            }
        };
        let mut albums: Vec<Album> = albums.into_iter().map(wire::album).collect();
        albums.sort_by_key(|album| std::cmp::Reverse(album.release_date));
        let releases = stream::iter(albums)
            .map(|album| async move { (self.album_tracks(album.id.as_str()).await, album.id) })
            .buffered(ALBUM_READS)
            .collect::<Vec<_>>();
        let (ranked, releases) = tokio::join!(ranked, releases);
        match ranked {
            Ok(ranked) => tracks.extend(ranked),
            Err(error) => {
                log::warn!("youtube: cannot read the songs of artist {artist_id}: {error:#}")
            }
        }
        for (read, album) in releases {
            match read {
                Ok(songs) => tracks.extend(songs),
                Err(error) => {
                    log::warn!("youtube: cannot read the album {album}: {error:#}");
                }
            }
        }
        Ok(music::artist_songs(tracks, artist_id))
    }

    async fn artist_profile(&self, artist_id: &str) -> Result<ArtistProfile> {
        Ok(wire::artist_profile(&self.api.artist(artist_id).await?))
    }

    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>> {
        let mut tasks = JoinSet::new();
        for id in ids.into_iter().take(PORTRAIT_LIMIT) {
            let api = self.api.clone();
            tasks.spawn(async move {
                let artist = api.artist(&id).await.ok()?;
                let image = wire::cover_large(&artist.thumbnails)?;
                Some((id, image))
            });
        }
        let mut images = HashMap::new();
        while let Some(result) = tasks.join_next().await {
            if let Ok(Some((id, image))) = result {
                images.insert(id, image);
            }
        }
        Ok(images)
    }

    async fn saved_tracks(&self) -> Result<Vec<Track>> {
        Ok(self
            .api
            .liked_songs_resolved()
            .await?
            .into_iter()
            .map(wire::track)
            .collect())
    }

    async fn set_track_saved(&self, track_id: &str, saved: bool) -> Result<()> {
        if saved {
            return self.api.rate_track(track_id, true).await;
        }
        for video_id in self.liked_entries(track_id).await {
            self.api.rate_track(&video_id, false).await?;
        }
        Ok(())
    }

    async fn track(&self, track_id: &str) -> Result<Track> {
        let response = self
            .api
            .player_response(track_id, ytmusic::Client::Music)
            .await?;
        let details = response
            .get("videoDetails")
            .context("player response has no video details")?;
        let title = details
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let author = details
            .get("author")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let seconds: u64 = details
            .get("lengthSeconds")
            .and_then(serde_json::Value::as_str)
            .and_then(|length| length.parse().ok())
            .unwrap_or(0);
        let channel = details
            .get("channelId")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let source = ytmusic::Track {
            video_id: Some(track_id.to_string()),
            title,
            artists: vec![ytmusic::ArtistRef {
                name: author,
                id: channel,
                channel: false,
            }],
            album: None,
            duration: Some(std::time::Duration::from_secs(seconds)),
            thumbnails: Vec::new(),
            explicit: false,
            available: true,
            kind: ytmusic::TrackKind::Song,
            set_video_id: None,
            liked: None,
            views: None,
        };
        let mut track = wire::track(source);
        track.cover = details
            .get("thumbnail")
            .and_then(|thumbnail| wire::cover(&collect_thumbnails(thumbnail)))
            .map(Into::into);
        // an episode opened alone, from a link or a restored queue, still plays as one
        if details
            .get("musicVideoType")
            .and_then(serde_json::Value::as_str)
            == Some(podcasts::EPISODE_TYPE)
        {
            track.meta = music::TrackMeta {
                episode: true,
                ..(*track.meta).clone()
            }
            .into();
        }
        Ok(track)
    }

    async fn credits(&self, track_id: &str) -> Result<Vec<music::Credit>> {
        let response = self
            .api
            .execute(
                "browse",
                ytmusic::Client::Music,
                serde_json::json!({ "browseId": crate::credits::browse_id(track_id) }),
            )
            .await?;
        Ok(crate::credits::credits(&response))
    }

    /// Records the play in the account's YouTube Music history, which is what its Recap counts.
    /// A guest session keeps no history and sends nothing.
    async fn report_play(&self, track_id: &str, _playlist_id: Option<&str>) -> Result<()> {
        self.api.record_play(track_id).await
    }

    async fn playlists(&self) -> Result<Vec<Playlist>> {
        Ok(self
            .api
            .library_playlists()
            .await?
            .into_iter()
            .filter_map(|playlist| library_playlist(playlist, &self.account))
            .collect())
    }

    async fn create_playlist(&self, name: &str) -> Result<String> {
        self.api.create_playlist(name).await
    }

    async fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<()> {
        self.api.rename_playlist(playlist_id, name).await
    }

    async fn delete_playlist(&self, playlist_id: &str) -> Result<()> {
        self.api.delete_playlist(playlist_id).await
    }

    async fn remove_playlist_from_library(&self, playlist_id: &str) -> Result<()> {
        self.api.rate_playlist(playlist_id, false).await
    }

    async fn add_playlist_to_library(&self, playlist_id: &str) -> Result<()> {
        self.api.rate_playlist(playlist_id, true).await
    }

    async fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.api.add_playlist_track(playlist_id, track_id).await
    }

    async fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        let tracks = self.api.playlist(playlist_id).await?.tracks;
        let resolved = self.api.swap_playable(tracks.clone()).await;
        let entries: Vec<(&str, &str)> = tracks
            .iter()
            .enumerate()
            .filter(|(index, track)| {
                track.video_id.as_deref() == Some(track_id)
                    || resolved
                        .get(*index)
                        .and_then(|swapped| swapped.video_id.as_deref())
                        == Some(track_id)
            })
            .map(|(_, track)| {
                let video_id = track.video_id.as_deref().context("track has no video id")?;
                let set_video_id = track
                    .set_video_id
                    .as_deref()
                    .context("track cannot be removed from this playlist")?;
                Ok((video_id, set_video_id))
            })
            .collect::<Result<_>>()?;
        ensure!(!entries.is_empty(), "track is not in the playlist");
        for (video_id, set_video_id) in entries {
            self.api
                .remove_playlist_track(playlist_id, video_id, set_video_id)
                .await?;
        }
        Ok(())
    }

    async fn saved_albums(&self) -> Result<Vec<Album>> {
        let mut saved: Vec<Album> = self
            .api
            .library_albums()
            .await?
            .into_iter()
            .map(wire::album)
            .collect();
        // a missing page of shows must not pass for a library without them
        saved.extend(podcasts::saved(&self.api).await?);
        Ok(saved)
    }

    /// The library albums, then the saved shows as one more page. A show read that fails ends
    /// the listing with that failure after the albums, so they stay.
    async fn saved_albums_paged(&self) -> Result<Pages<Album>> {
        let (albums, shows) = tokio::join!(self.api.library_albums(), podcasts::saved(&self.api));
        let albums = albums?.into_iter().map(wire::album).collect();
        Ok(music::followed_by(music::whole(albums), shows))
    }

    async fn set_album_saved(&self, album_id: &str, saved: bool) -> Result<()> {
        if podcasts::is_show(album_id) {
            return self
                .api
                .rate_playlist(podcasts::playlist_id(album_id), saved)
                .await
                .with_context(|| format!("cannot save the show {album_id}"));
        }
        let detail = self.api.album(album_id).await?;
        let playlist_id = detail
            .album
            .playlist_id
            .context("album has no audio playlist")?;
        self.api
            .rate_playlist(&playlist_id, saved)
            .await
            .with_context(|| format!("cannot rate the album {album_id} as {playlist_id}"))
    }

    async fn saved_artists(&self) -> Result<Vec<SavedArtist>> {
        subscriptions::saved(&self.api).await
    }

    async fn set_artist_saved(&self, artist_id: &str, saved: bool) -> Result<()> {
        subscriptions::set_saved(&self.api, artist_id, saved).await
    }

    async fn album(&self, album_id: &str) -> Result<AlbumDetail> {
        if podcasts::is_show(album_id) {
            return podcasts::show(&self.api, album_id).await;
        }
        let mut detail = self.api.album(album_id).await?;
        detail.tracks = self.api.swap_playable(detail.tracks).await;
        Ok(wire::album_detail(detail))
    }

    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        Ok(self.album(album_id).await?.tracks)
    }

    /// The artist's own releases without the album the page is already showing. Similar
    /// artists stay out: the client library reads no similarity off artist pages.
    async fn album_catalogue(
        &self,
        album_id: &str,
        artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        let Some(artist_id) = artist_id.filter(|_| !podcasts::is_show(album_id)) else {
            return Ok(AlbumCatalogue::default());
        };
        let artist = self
            .api
            .artist(artist_id)
            .await
            .with_context(|| format!("cannot load more from artist {artist_id}"))?;
        let also_like = artist
            .albums
            .into_iter()
            .chain(artist.singles)
            .map(wire::album)
            .filter(|album| album.id.as_str() != album_id)
            .take(SUGGESTIONS)
            .collect();
        Ok(AlbumCatalogue {
            also_like,
            similar: Vec::new(),
        })
    }

    async fn playlist(&self, playlist_id: &str) -> Result<PlaylistDetail> {
        let mut detail = self.api.playlist_page(playlist_id).await?;
        detail.tracks = self.api.swap_playable(detail.tracks).await;
        let mut detail = wire::playlist_detail(detail);
        name_owned_playlist(&mut detail.playlist, &self.account);
        Ok(detail)
    }

    async fn playlist_continuation(
        &self,
        continuation: &str,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let mut page = self.api.playlist_continuation(continuation).await?;
        page.tracks = self.api.swap_playable(page.tracks).await;
        Ok(wire::playlist_page(page))
    }

    async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>> {
        let mut detail = self.api.playlist(playlist_id).await?;
        detail.tracks = self.api.swap_playable(detail.tracks).await;
        Ok(wire::playlist_detail(detail).tracks)
    }

    async fn playlist_covers(&self, playlist_id: &str, wanted: usize) -> Result<Vec<String>> {
        let mut tracks = self.api.playlist_page(playlist_id).await?.tracks;
        tracks = self.api.swap_playable(tracks).await;
        let tracks: Vec<Track> = tracks.into_iter().map(wire::track).collect();
        Ok(music::distinct_covers(&tracks, wanted))
    }

    async fn search(&self, query: &str) -> Result<Vec<Track>> {
        Ok(search::tracks(&self.api, query)
            .await?
            .into_iter()
            .map(wire::track)
            .collect())
    }

    async fn search_albums(&self, query: &str) -> Result<Vec<Album>> {
        let (albums, shows) = tokio::join!(
            self.api.search_albums_with(query, false),
            podcasts::search(&self.api, query),
        );
        let mut found: Vec<Album> = albums?.into_iter().map(wire::album).collect();
        match shows {
            Ok(shows) => found.extend(shows),
            Err(error) => log::warn!("youtube: cannot search shows: {error:#}"),
        }
        Ok(found)
    }

    async fn search_artists(&self, query: &str) -> Result<Vec<SavedArtist>> {
        subscriptions::search(&self.api, query).await
    }

    async fn search_playlists(&self, query: &str) -> Result<Vec<Playlist>> {
        Ok(self
            .api
            .search_playlists_with(query, false)
            .await?
            .into_iter()
            .map(|playlist| wire::playlist(playlist, false, false))
            .collect())
    }

    async fn home(&self) -> Result<HomeFeed> {
        let mut feed = genres::home(self.api.clone(), self.account.clone());
        let mut whole = HomeFeed::default();
        while let Some(lot) = feed.recv().await {
            whole = lot?;
        }
        Ok(whole)
    }

    async fn home_paged(&self) -> Result<Feed> {
        Ok(genres::home(self.api.clone(), self.account.clone()))
    }

    async fn genres(&self) -> Result<Vec<Genre>> {
        genres::genres(&self.api).await
    }

    async fn genre(&self, genre_id: &str) -> Result<GenreDetail> {
        genres::genre(&self.api, genre_id).await
    }

    /// The first cover on the category's own page, since the category buttons carry only a colour.
    async fn genre_cover(&self, genre_id: &str) -> Result<Option<String>> {
        Ok(genres::genre(&self.api, genre_id).await?.cover())
    }
}

#[async_trait]
impl Comments for YouTubeClient {
    async fn comments(&self, track: &Track) -> Result<Pages<Comment>> {
        let id = track
            .id
            .as_ref()
            .and_then(music::TrackId::provider)
            .context("the track has no youtube id")?;
        crate::comments::comments(self.api.clone(), id.to_owned()).await
    }

    async fn comment_replies(&self, track_id: &str, thread: &str) -> Result<Pages<Comment>> {
        Ok(crate::comments::replies(
            self.api.clone(),
            track_id.to_owned(),
            thread.to_owned(),
        ))
    }
}

#[async_trait]
impl SongPages for YouTubeClient {
    async fn song_track(&self, track_id: &str) -> Result<Track> {
        let (track, listed) = tokio::join!(
            self.track(track_id),
            tokio::time::timeout(PANEL_TIMEOUT, radio::listed(&self.api, track_id)),
        );
        let mut track = track?;
        // the watch panel knows what the player leaves out: each artist on their own, and the
        // album
        match listed {
            Ok(Ok(Some(listed))) => {
                // an entry that names nobody leaves the player's author standing
                if !listed.artist_refs.is_empty() {
                    track.artists = listed.artists;
                    track.artist_refs = listed.artist_refs;
                }
                track.album = listed.album;
                track.album_id = listed.album_id;
                track.explicit = listed.explicit;
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => {
                log::debug!("youtube: cannot read the watch panel of a song: {error:#}")
            }
            Err(_) => log::debug!("youtube: the watch panel of a song took too long"),
        }
        Ok(track)
    }
}

#[async_trait]
impl Radio for YouTubeClient {
    async fn track_radio(
        &self,
        track_id: &str,
        from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        radio::station(&self.api, track_id, from).await
    }
}

#[async_trait]
impl CollectionRadio for YouTubeClient {
    fn seeds(&self) -> &'static [RadioSeed] {
        crate::RADIO_SEEDS
    }

    async fn collection_radio(
        &self,
        seed: RadioSeed,
        id: &str,
        from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let playlist = match seed {
            RadioSeed::Playlist => format!("RDAMPL{}", id.strip_prefix("VL").unwrap_or(id)),
            RadioSeed::Album => {
                let album = self.api.album(id).await?.album;
                let playlist = album.playlist_id.context("album has no playlist")?;
                format!("RDAMPL{playlist}")
            }
            RadioSeed::Artist => radio::artist_seed(&self.api, id).await?,
        };
        radio::collection(&self.api, &playlist, from).await
    }
}

#[async_trait]
impl PlaylistCovers for YouTubeClient {
    async fn edit_playlist_appearance(
        &self,
        playlist_id: &str,
        name: Option<&str>,
        image: Option<&[u8]>,
    ) -> Result<Option<String>> {
        match image {
            Some(image) => {
                let jpeg = cover::square_jpeg(image, COVER_LIMITS)?;
                self.api.set_playlist_thumbnail(playlist_id, jpeg).await?;
            }
            None => self.api.remove_playlist_thumbnail(playlist_id).await?,
        }
        if let Some(name) = name {
            self.rename_playlist(playlist_id, name).await?;
        }
        Ok(music::features::current_cover(self, playlist_id).await)
    }
}

#[async_trait]
impl Chapters for YouTubeClient {
    async fn chapters(&self, track_id: &str) -> Result<Vec<Chapter>> {
        crate::chapters::chapters(&self.api, track_id).await
    }
}

#[async_trait]
impl ShowPages for YouTubeClient {
    fn is_show(&self, album_id: &str) -> bool {
        podcasts::is_show(album_id)
    }

    async fn show_about(&self, show_id: &str) -> Result<ShowAbout> {
        podcasts::about(&self.api, show_id).await
    }

    async fn episode_description(&self, episode_id: &str) -> Result<Option<String>> {
        podcasts::episode_description(&self.api, episode_id).await
    }
}

#[async_trait]
impl SkipSegments for YouTubeClient {
    async fn skip_segments(&self, track_id: &str) -> Result<Vec<SkipSegment>> {
        self.sponsorblock.segments(track_id).await
    }
}

#[async_trait]
impl PlaylistOrder for YouTubeClient {
    /// Sets the playlist to its manual order in a call of its own first, since YouTube drops
    /// moves on a playlist sorted by date, then checks the listing again before moving anything.
    /// The listing trails an edit YouTube already took by a few seconds, so it is read again
    /// until it shows what the listener saw, and a playlist that never does is refused.
    async fn reorder_playlist(
        &self,
        playlist_id: &str,
        seen: &[String],
        wanted: &[String],
    ) -> Result<()> {
        self.edit_playlist(
            playlist_id,
            serde_json::json!([{
                "action": "ACTION_SET_PLAYLIST_VIDEO_ORDER",
                "playlistVideoOrder": 0,
            }]),
        )
        .await
        .context("cannot put the playlist in its manual order")?;
        let mut reads = 1;
        let tracks = loop {
            let tracks = self.api.playlist(playlist_id).await?.tracks;
            let tracks = self.api.swap_playable(tracks).await;
            let caught_up = tracks
                .iter()
                .map(|track| track.video_id.as_deref())
                .eq(seen.iter().map(|id| Some(id.as_str())));
            if caught_up || reads == LISTING_READS {
                break tracks;
            }
            reads += 1;
            tokio::time::sleep(LISTING_RETRY).await;
        };
        let listed: Vec<Option<&str>> = tracks
            .iter()
            .map(|track| track.video_id.as_deref())
            .collect();
        let set_ids: Vec<&str> = tracks
            .iter()
            .map(|track| {
                track
                    .set_video_id
                    .as_deref()
                    .context("track cannot be reordered in this playlist")
            })
            .collect::<Result<_>>()?;
        let actions = reorder_actions(&listed, &set_ids, seen, wanted)?;
        if actions.is_empty() {
            return Ok(());
        }
        self.edit_playlist(playlist_id, serde_json::Value::Array(actions))
            .await
            .context("cannot reorder the playlist")
    }
}

#[async_trait]
impl PlaylistVisibility for YouTubeClient {
    async fn set_playlist_public(&self, playlist_id: &str, public: bool) -> Result<()> {
        self.api.set_playlist_privacy(playlist_id, public).await
    }
}

/// Turns `seen` into `wanted` as YouTube `ACTION_MOVE_VIDEO_BEFORE` actions after confirming
/// the playlist still holds the same tracks in the same order.
fn reorder_actions(
    listed: &[Option<&str>],
    set_ids: &[&str],
    seen: &[String],
    wanted: &[String],
) -> Result<Vec<serde_json::Value>> {
    music::order::confirm(listed, seen)?;
    let steps = music::order::moves(seen, wanted)?;
    let indices: Vec<usize> = (0..listed.len()).collect();
    let placements = music::order::placements(listed.len(), &indices, &steps)?;
    let mut order = set_ids.to_vec();
    let mut actions = Vec::with_capacity(placements.len());
    for placement in placements {
        let moved = order[placement.from];
        let mut action = serde_json::json!({
            "action": "ACTION_MOVE_VIDEO_BEFORE",
            "setVideoId": moved,
        });
        if let Some(&successor) = order.get(placement.before) {
            action["movedSetVideoIdSuccessor"] = serde_json::json!(successor);
        }
        music::order::move_item(&mut order, placement.from, placement.to());
        actions.push(action);
    }
    Ok(actions)
}

fn collect_thumbnails(node: &serde_json::Value) -> Vec<ytmusic::Thumbnail> {
    node.get("thumbnails")
        .and_then(serde_json::Value::as_array)
        .map(|thumbs| {
            thumbs
                .iter()
                .filter_map(|thumb| {
                    Some(ytmusic::Thumbnail {
                        url: thumb.get("url")?.as_str()?.to_string(),
                        width: thumb.get("width").and_then(serde_json::Value::as_u64)? as u32,
                        height: thumb.get("height").and_then(serde_json::Value::as_u64)? as u32,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A playlist of the library as Sonora lists it: one the user made is theirs by name, and the
/// saved-episodes list YouTube keeps for podcasts is left out. A playlist made before the
/// account had a channel comes back with no author and no delete action, while a playlist
/// saved from someone else always names its author, so a missing author marks it as owned.
pub(crate) fn library_playlist(source: ytmusic::Playlist, account: &str) -> Option<Playlist> {
    if source.id == EPISODES {
        return None;
    }
    let mut playlist = wire::playlist(source, false, false);
    if playlist.owner.is_empty() {
        playlist.owned = true;
        playlist.owner = account.to_owned();
    }

    Some(playlist)
}

/// Names an owned playlist after the account, as the library listing does. YouTube leaves the
/// author out of an owned playlist's page, so without this its creator line vanishes once the
/// page loads. A playlist that is not the listener's keeps whatever author the page names.
fn name_owned_playlist(playlist: &mut Playlist, account: &str) {
    if playlist.owned && playlist.owner.is_empty() {
        playlist.owner = account.to_owned();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use ytmusic::parse;

    use super::*;

    /// A library grid tile the way YouTube Music sends it, with the given subtitle texts and
    /// the icons of its menu actions.
    fn tile(id: &str, subtitle: &[&str], icons: &[&str]) -> Value {
        let runs: Vec<Value> = subtitle
            .iter()
            .map(|text| json!({ "text": text }))
            .collect();
        let items: Vec<Value> = icons
            .iter()
            .map(|icon| json!({ "menuNavigationItemRenderer": { "icon": { "iconType": icon } } }))
            .collect();
        json!({
            "musicTwoRowItemRenderer": {
                "title": { "runs": [{ "text": "plis dije" }] },
                "subtitle": { "runs": runs },
                "navigationEndpoint": { "browseEndpoint": { "browseId": format!("VL{id}") } },
                "menu": { "menuRenderer": { "items": items } },
            }
        })
    }

    fn read(tile: &Value) -> Playlist {
        let source = parse::two_row_playlist(tile).expect("the tile is a playlist");
        library_playlist(source, "Zefanya").expect("the playlist is listed")
    }

    #[test]
    fn a_playlist_made_before_the_channel_is_the_listeners_own() {
        let playlist = read(&tile("PLold", &["18 songs"], &["QUEUE_PLAY_NEXT"]));

        assert!(playlist.owned);
        assert_eq!(playlist.owner, "Zefanya");
        assert_eq!(playlist.track_count, 18);
    }

    #[test]
    fn a_playlist_with_a_delete_action_is_the_listeners_own() {
        let playlist = read(&tile(
            "PLnew",
            &["Zefanya", " • ", "21 songs"],
            &["EDIT", "DELETE"],
        ));

        assert!(playlist.owned);
        assert_eq!(playlist.owner, "Zefanya");
    }

    #[test]
    fn a_saved_playlist_stays_its_authors() {
        let playlist = read(&tile(
            "PLsaved",
            &["Someone Else", " • ", "40 songs"],
            &["QUEUE_PLAY_NEXT"],
        ));

        assert!(!playlist.owned);
        assert_eq!(playlist.owner, "Someone Else");
    }

    #[test]
    fn the_saved_episodes_list_is_left_out() {
        let source = parse::two_row_playlist(&tile(EPISODES, &["Auto playlist"], &[]))
            .expect("the tile is a playlist");

        assert!(library_playlist(source, "Zefanya").is_none());
    }

    /// The page of a playlist as the provider reports it, with the author it names.
    fn page(author: Option<&str>, owned: bool) -> Playlist {
        wire::playlist(
            ytmusic::Playlist {
                id: "PLpage".into(),
                title: "Page".into(),
                author: author.map(str::to_string),
                owned,
                public: None,
                track_count: Some(3),
                thumbnails: Vec::new(),
            },
            owned,
            false,
        )
    }

    #[test]
    fn an_owned_playlist_page_names_the_listener() {
        let mut playlist = page(None, true);
        name_owned_playlist(&mut playlist, "Zefanya");

        assert_eq!(playlist.owner, "Zefanya");
    }

    #[test]
    fn a_saved_playlist_page_keeps_its_author() {
        let mut playlist = page(Some("Someone Else"), false);
        name_owned_playlist(&mut playlist, "Zefanya");

        assert!(!playlist.owned);
        assert_eq!(playlist.owner, "Someone Else");
    }

    #[test]
    fn a_playlist_page_without_a_creator_names_nobody() {
        let mut playlist = page(None, false);
        name_owned_playlist(&mut playlist, "Zefanya");

        assert!(playlist.owner.is_empty());
    }

    /// Applies `ACTION_MOVE_VIDEO_BEFORE` actions the way YouTube does: the entry goes in front
    /// of its successor, or to the end when the action names none.
    fn apply(order: &mut Vec<String>, actions: &[Value]) {
        for action in actions {
            assert_eq!(action["action"], "ACTION_MOVE_VIDEO_BEFORE");
            let moved = action["setVideoId"]
                .as_str()
                .expect("the action names an entry");
            let from = order
                .iter()
                .position(|id| id == moved)
                .expect("the entry is listed");
            let entry = order.remove(from);
            match action["movedSetVideoIdSuccessor"].as_str() {
                Some(successor) => {
                    let at = order.iter().position(|id| id == successor).expect("listed");
                    order.insert(at, entry);
                }
                None => order.push(entry),
            }
        }
    }

    #[test]
    fn reorder_actions_land_every_track_where_it_was_dropped() {
        let seen: Vec<String> = ["a", "b", "a", "c", "d"].map(String::from).to_vec();
        let set_ids = ["s0", "s1", "s2", "s3", "s4"];
        let listed: Vec<Option<&str>> = seen.iter().map(|id| Some(id.as_str())).collect();
        let wanted_orders = [
            ["d", "a", "b", "a", "c"],
            ["b", "a", "c", "d", "a"],
            ["a", "a", "d", "c", "b"],
            ["a", "a", "c", "b", "d"],
            ["a", "b", "a", "c", "d"],
        ];
        for wanted in wanted_orders {
            let wanted: Vec<String> = wanted.map(String::from).to_vec();
            let actions = reorder_actions(&listed, &set_ids, &seen, &wanted).expect("reorders");
            let mut order: Vec<String> = set_ids.map(String::from).to_vec();
            apply(&mut order, &actions);
            let landed: Vec<&str> = order
                .iter()
                .map(|set_id| seen[set_ids.iter().position(|id| id == set_id).unwrap()].as_str())
                .collect();
            assert_eq!(landed, wanted, "{actions:?}");
        }
    }

    #[test]
    fn reorder_refuses_a_playlist_that_changed_since_it_was_seen() {
        let seen: Vec<String> = ["a", "b"].map(String::from).to_vec();
        let wanted: Vec<String> = ["b", "a"].map(String::from).to_vec();

        assert!(reorder_actions(&[Some("b"), Some("a")], &["s0", "s1"], &seen, &wanted).is_err());
    }
}
