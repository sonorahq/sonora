use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
use futures::{StreamExt as _, stream};
use music::connect::Connect;
use music::cover::{self, CoverLimits};
use music::features::{
    CollectionRadio, Comments, NewReleases, PlaylistCovers, PlaylistOrder, PlaylistVisibility,
    Radio, SkipSegments, SongPages,
};
use music::{
    Album, AlbumCatalogue, AlbumDetail, Artist, ArtistCatalogue, ArtistProfile, Comment,
    Contributor, Feed, Genre, GenreDetail, HomeFeed, ItemId, MediaKind, MusicApi, Pages, Playlist,
    PlaylistDetail, RadioSeed, SavedArtist, SkipSegment, Track, TrackId, UserProfile, escape,
};
use tokio::task::JoinSet;
use ytmusic::YtMusic;
use ytmusic::dedup;
use ytmusic::library::LIKED_SONGS;

use crate::sponsorblock::SponsorBlock;
use crate::{genres, radio, releases, search, songs, subscriptions, versions, wire};

const PORTRAIT_LIMIT: usize = 24;
/// Limits concurrent album reads while building an artist's queue.
const ALBUM_READS: usize = 4;
/// One release in this many may fail to load, and one more, before the songs of an artist count as
/// cut short.
const RELEASES_PER_MISS: usize = 20;
/// How long the releases read for one artist are remembered. Google lifts a block after about ten
/// minutes, and the next try then goes on where it stopped.
const RELEASES_KEPT: Duration = Duration::from_secs(60 * 60);
/// How many followed artists the releases feed reads at once. Each reads a discography and
/// a song page per recent release, and Google answers a burst by blocking the network.
const RELEASES_AT_ONCE: usize = 2;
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
    /// The signed-in account, by its channel. Empty for a guest, and without an id for an
    /// account that never made a channel.
    pub(crate) account: Contributor,
    /// The handle of the Cast devices playback can be handed to, for a client a session hands
    /// out.
    remote: Option<Arc<Connect>>,
    sponsorblock: SponsorBlock,
    /// The releases read last while listing the songs of an artist.
    releases: Mutex<ReadReleases>,
}

/// What YouTube has of an artist's songs.
struct EverySong {
    /// Every copy of every song, the popular ones first.
    tracks: Vec<Track>,
    /// The artist's releases, newest first.
    releases: Vec<Album>,
    /// An error when a large part of the songs could not be read.
    whole: Result<()>,
}

/// The songs of the releases of one artist that are read already. They spare a request for every
/// release when the artist is played and then listed, or listed again after a failure halfway.
struct ReadReleases {
    artist: String,
    since: Instant,
    releases: HashMap<ItemId, ReadRelease>,
}

/// The songs of one release.
#[derive(Clone, Default)]
struct ReadRelease {
    songs: Vec<Track>,
    /// The music videos YouTube lists on the release in the place of recordings among `songs`.
    replaced: HashSet<TrackId>,
}

impl ReadReleases {
    fn of(artist: &str) -> Self {
        Self {
            artist: artist.to_owned(),
            since: Instant::now(),
            releases: HashMap::new(),
        }
    }
}

impl YouTubeClient {
    pub fn new(api: Arc<YtMusic>) -> Self {
        Self {
            api,
            account: Contributor::default(),
            remote: None,
            sponsorblock: SponsorBlock::default(),
            releases: Mutex::new(ReadReleases::of("")),
        }
    }

    /// Hands out `remote` as the devices this client casts to. It must be called on the tokio
    /// runtime, since the handle's worker is already running.
    pub(crate) fn with_remote(mut self, remote: Arc<Connect>) -> Self {
        self.remote = Some(remote);
        self
    }

    /// Names the account whose session this client serves.
    pub fn owned_by(mut self, account: &UserProfile) -> Self {
        self.account = Contributor {
            id: account.page.clone().unwrap_or_default(),
            name: account.display_name.clone(),
            avatar: account.avatar.clone(),
        };
        self
    }

    pub(crate) fn api(&self) -> &YtMusic {
        &self.api
    }

    pub(crate) fn is_authenticated(&self) -> bool {
        self.api.is_authenticated()
    }

    /// Whether `channel` is the channel of the signed-in account.
    pub(crate) fn is_own(&self, channel: &str) -> bool {
        !channel.is_empty() && self.account.id == channel
    }

    /// Fills in the length of every track that came without one, as the cards of a shelf do. The
    /// queue endpoint answers for all of them at once, and a track it leaves out stays without.
    pub(crate) async fn hydrate_durations(&self, tracks: &mut [ytmusic::Track]) {
        let bare: Vec<&str> = tracks
            .iter()
            .filter(|track| track.duration.is_none())
            .filter_map(|track| track.video_id.as_deref())
            .collect();
        if bare.is_empty() {
            return;
        }
        let queue = self
            .api
            .execute(
                "music/get_queue",
                ytmusic::Client::Music,
                serde_json::json!({ "videoIds": bare }),
            )
            .await;
        let queue = match queue {
            Ok(queue) => queue,
            Err(error) => {
                log::warn!("youtube: cannot read the lengths of listed songs: {error:#}");
                return;
            }
        };
        let lengths: HashMap<String, Duration> =
            ytmusic::parse::find_renderers(&queue, "playlistPanelVideoRenderer")
                .into_iter()
                .filter_map(ytmusic::parse::panel_track)
                .filter_map(|track| Some((track.video_id?, track.duration?)))
                .collect();
        for track in tracks.iter_mut().filter(|track| track.duration.is_none()) {
            track.duration = track
                .video_id
                .as_ref()
                .and_then(|id| lengths.get(id).copied());
        }
    }

    /// Puts the songs in the place of the music videos on an album. One request for the audio of the
    /// album answers for all of them, and a song that cannot play in this country stays a video.
    async fn take_audio(&self, detail: &mut ytmusic::AlbumDetail) -> Result<()> {
        if let Some(playlist) = &detail.album.playlist_id
            && detail.tracks.iter().any(songs::plays_as_video)
        {
            let recordings = songs::listed(&self.api, playlist).await?;
            songs::take_recordings(&mut detail.tracks, recordings);
        }
        Ok(())
    }

    /// Searches for the songs of the music videos an album still has, a request for each.
    async fn search_audio(&self, detail: &mut ytmusic::AlbumDetail) {
        let (places, videos): (Vec<usize>, Vec<ytmusic::Track>) = detail
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| songs::plays_as_video(track))
            .map(|(place, track)| (place, track.clone()))
            .unzip();
        for (place, song) in places.into_iter().zip(self.api.swap_playable(videos).await) {
            detail.tracks[place] = song;
        }
    }

    /// The songs of a release by an artist whose `known` songs are read already. Its music videos
    /// play as those, and only when one is not among them are they swapped by a request.
    async fn release_songs(
        &self,
        release: &ItemId,
        artist_id: &str,
        known: &[Track],
    ) -> Result<ReadRelease> {
        if let Some(read) = self.read_releases(artist_id).releases.get(release) {
            return Ok(read.clone());
        }
        let mut detail = match self.api.album(release.as_str()).await {
            // now and then YouTube answers with an empty page and the next try has the album
            Err(error) if !is_block(&error) => self.api.album(release.as_str()).await?,
            answered => answered?,
        };
        let mut replaced: HashSet<TrackId> = HashSet::new();
        let mut recordings: Vec<(usize, &Track)> = Vec::new();
        let mut unknown = false;
        for (place, track) in detail.tracks.iter().enumerate() {
            if !songs::plays_as_video(track) {
                continue;
            }
            let video = wire::track(track.clone());
            replaced.extend(video.id.clone());
            match known.iter().find(|song| music::same_song(song, &video)) {
                Some(song) => recordings.push((place, song)),
                None => unknown |= !music::artist_songs(vec![video], artist_id).is_empty(),
            }
        }
        if unknown {
            match self.take_audio(&mut detail).await {
                Err(error) if is_block(&error) => return Err(error),
                Err(error) => {
                    log::warn!("youtube: album {release} keeps its music videos: {error:#}");
                    return Ok(ReadRelease {
                        songs: wire::album_detail(detail).tracks,
                        ..ReadRelease::default()
                    });
                }
                Ok(()) => {}
            }
        }
        let mut songs = wire::album_detail(detail).tracks;
        for (place, recording) in recordings {
            let song = &mut songs[place];
            song.id = recording.id.clone();
            song.duration = recording.duration;
            song.playable = recording.playable;
        }
        for id in songs.iter().filter_map(|song| song.id.as_ref()) {
            replaced.remove(id);
        }
        let read = ReadRelease { songs, replaced };
        self.read_releases(artist_id)
            .releases
            .insert(release.clone(), read.clone());
        Ok(read)
    }

    /// What is read of the releases of `artist_id`, which forgets another artist and anything old.
    fn read_releases(&self, artist_id: &str) -> MutexGuard<'_, ReadReleases> {
        let mut read = self.releases.lock().unwrap_or_else(PoisonError::into_inner);
        if read.artist != artist_id || read.since.elapsed() > RELEASES_KEPT {
            *read = ReadReleases::of(artist_id);
        }
        read
    }

    /// The page of an artist and the ranked songs it leads to, 150 of them at most.
    async fn ranked_songs(
        &self,
        artist_id: &str,
    ) -> Result<(ytmusic::Artist, Result<Vec<ytmusic::Track>>)> {
        let mut artist = self.api.artist(artist_id).await?;
        let playlist = artist.songs.clone();
        let ranked = async {
            match playlist {
                Some(playlist) => songs::listed(&self.api, &playlist).await,
                None => Ok(Vec::new()),
            }
        };
        let (ranked, ()) = tokio::join!(ranked, self.hydrate_durations(&mut artist.top_tracks));
        Ok((artist, ranked))
    }

    /// The songs of an artist, popular ones first and then by release, newest first, each as often
    /// as it was released.
    async fn every_song(&self, artist_id: &str) -> Result<EverySong> {
        let (page, discography) = tokio::join!(
            self.ranked_songs(artist_id),
            self.api.discography(artist_id)
        );
        let (artist, ranked) = page?;
        let mut whole = Ok(());
        let ranked = ranked.unwrap_or_else(|error| {
            whole = Err(error);
            Vec::new()
        });
        let discography = discography.unwrap_or_else(|error| {
            whole = Err(error.context("cannot read the discography of the artist"));
            Vec::new()
        });
        let popular: Vec<_> = artist.top_tracks.into_iter().chain(ranked).collect();
        let known = popular.iter().filter(|track| !track.is_video()).cloned();
        let known = music::artist_songs(known.map(wire::track).collect(), artist_id);
        let mut tracks: Vec<Track> = popular.into_iter().map(wire::track).collect();

        let releases = match &whole {
            Err(error) if is_block(error) => Vec::new(),
            _ => releases::all(discography, artist.albums, artist.singles),
        };
        let may_miss = 1 + releases.len() / RELEASES_PER_MISS;
        let mut missed = 0;
        let mut replaced: HashSet<TrackId> = HashSet::new();
        let mut reads = stream::iter(releases.clone())
            .map(async |album| {
                let songs = self.release_songs(&album.id, artist_id, &known).await;
                (songs, album.id)
            })
            .buffered(ALBUM_READS);
        while let Some((songs, album)) = reads.next().await {
            match songs {
                Ok(read) => {
                    tracks.extend(read.songs);
                    replaced.extend(read.replaced);
                }
                Err(error) => {
                    log::warn!("youtube: cannot read the album {album}: {error:#}");
                    missed += 1;
                    let block = is_block(&error);
                    if block || missed > may_miss {
                        whole = whole.and(Err(error));
                    }
                    if block {
                        break;
                    }
                }
            }
        }
        drop(reads);
        // a video runs longer than its recording, so nothing else tells that they are one song
        tracks.retain(|track| !track.id.as_ref().is_some_and(|id| replaced.contains(id)));
        Ok(EverySong {
            tracks: music::credited(tracks, artist_id),
            releases,
            whole,
        })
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

    /// An album is one browse, and another one when it lists music videos. A playlist searches for
    /// every video row on it, and Google answers a burst by blocking the network, which already
    /// takes a few artists read in a row.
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
    /// ten singles, and the releases of that page the discography leaves out.
    async fn artist_catalogue(&self, artist_id: &str, _known: &[Track]) -> Result<ArtistCatalogue> {
        let (artist, discography) =
            tokio::join!(self.api.artist(artist_id), self.api.discography(artist_id));
        let discography = discography
            .with_context(|| format!("cannot load the discography of artist {artist_id}"))?;
        let (albums, singles) = match artist {
            Ok(artist) => (artist.albums, artist.singles),
            Err(error) => {
                log::warn!("youtube: cannot read the releases on a page: {error:#}");
                Default::default()
            }
        };
        Ok(ArtistCatalogue {
            albums: releases::all(discography, albums, singles),
            ..ArtistCatalogue::default()
        })
    }

    /// Every song, like `all_artist_tracks`, but what could be read plays when a part is missing.
    async fn artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let every = self.every_song(artist_id).await?;
        let tracks = music::artist_songs(every.tracks, artist_id);
        match every.whole {
            Err(error) if tracks.is_empty() => return Err(error),
            Err(error) => {
                log::warn!("youtube: not every song of artist {artist_id} is read: {error:#}")
            }
            Ok(()) => {}
        }
        Ok(tracks)
    }

    /// The track list of every release, with the songs of the artist's page and those YouTube ranks
    /// among them. It fails when a large part is missing, so a list cut short is
    /// never kept as the whole one.
    async fn all_artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let every = self.every_song(artist_id).await?;
        every.whole?;
        Ok(music::discography(every.tracks, &every.releases))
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
    async fn report_play(
        &self,
        track_id: &str,
        _from: Option<music::PlayedFrom<'_>>,
    ) -> Result<()> {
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
        Ok(self
            .api
            .library_albums()
            .await?
            .into_iter()
            .map(wire::album)
            .collect())
    }

    async fn set_album_saved(&self, album_id: &str, saved: bool) -> Result<()> {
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
        let mut detail = self.api.album(album_id).await?;
        match self.take_audio(&mut detail).await {
            Err(error) if is_block(&error) => {
                log::warn!("youtube: album {album_id} keeps its music videos: {error:#}");
            }
            read => {
                if let Err(error) = read {
                    log::warn!("youtube: cannot read the audio of album {album_id}: {error:#}");
                }
                self.search_audio(&mut detail).await;
            }
        }
        Ok(wire::album_detail(detail))
    }

    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        Ok(self.album(album_id).await?.tracks)
    }

    /// Similar artists stay out, since the client library reads no similarity off artist pages.
    async fn album_catalogue(
        &self,
        album_id: &str,
        artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        versions::catalogue(&self.api, album_id, artist_id).await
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
        Ok(self
            .api
            .search_albums_with(query, false)
            .await?
            .into_iter()
            .map(wire::album)
            .collect())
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
impl NewReleases for YouTubeClient {
    /// YouTube Music lists no appearances on other artists' releases, only playlists they are
    /// featured on, so `appearances` reads nothing.
    async fn releases_since(
        &self,
        artist_ids: &[String],
        since: jiff::civil::Date,
        _appearances: bool,
    ) -> Result<Vec<Result<(ArtistCatalogue, bool)>>> {
        let reads: Vec<_> = artist_ids
            .iter()
            .map(|id| releases::since(&self.api, id, since))
            .collect();
        Ok(stream::iter(reads)
            .buffered(RELEASES_AT_ONCE)
            .collect()
            .await)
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

/// Whether Google refuses every request from this network for a while.
fn is_block(error: &anyhow::Error) -> bool {
    error.is::<ytmusic::NetworkBlocked>()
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
pub(crate) fn library_playlist(
    source: ytmusic::Playlist,
    account: &Contributor,
) -> Option<Playlist> {
    if source.id == EPISODES {
        return None;
    }
    let mut playlist = wire::playlist(source, false, false);
    if playlist.owner.is_empty() {
        playlist.owned = true;
        name_owned_playlist(&mut playlist, account);
    }

    Some(playlist)
}

/// Names an owned playlist after the account, as the library listing does. YouTube leaves the
/// author out of an owned playlist's page, so without this its creator line vanishes once the
/// page loads. A playlist that is not the listener's keeps whatever author the page names.
pub(crate) fn name_owned_playlist(playlist: &mut Playlist, account: &Contributor) {
    if playlist.owned && playlist.owner.is_empty() {
        playlist.owner = account.name.clone();
        playlist.owner_id = account.id.clone();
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

    fn listener() -> Contributor {
        Contributor {
            id: "UCzefanya".into(),
            name: "Zefanya".into(),
            avatar: None,
        }
    }

    fn read(tile: &Value) -> Playlist {
        let source = parse::two_row_playlist(tile).expect("the tile is a playlist");
        library_playlist(source, &listener()).expect("the playlist is listed")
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

        assert!(library_playlist(source, &listener()).is_none());
    }

    /// The page of a playlist as the provider reports it, with the author it names.
    fn page(author: Option<&str>, owned: bool) -> Playlist {
        wire::playlist(
            ytmusic::Playlist {
                id: "PLpage".into(),
                title: "Page".into(),
                author: author.map(str::to_string),
                author_id: author.map(|_| "UCauthor".into()),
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
        name_owned_playlist(&mut playlist, &listener());

        assert_eq!(playlist.owner, "Zefanya");
        assert_eq!(playlist.owner_id, "UCzefanya");
    }

    #[test]
    fn a_saved_playlist_page_keeps_its_author() {
        let mut playlist = page(Some("Someone Else"), false);
        name_owned_playlist(&mut playlist, &listener());

        assert!(!playlist.owned);
        assert_eq!(playlist.owner, "Someone Else");
        assert_eq!(playlist.owner_id, "UCauthor");
    }

    #[test]
    fn a_playlist_page_without_a_creator_names_nobody() {
        let mut playlist = page(None, false);
        name_owned_playlist(&mut playlist, &listener());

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
