//! What every provider implements and the app reads: the `MusicApi`, `MusicProvider` and
//! `Player` contracts, the models they hand over, and what more than one provider needs, such
//! as kept tracks, covers and links. Each provider is a crate of its own on top of this
//! one, so `state` and `views` depend on the contract and never on a provider.

pub mod calendar;
pub mod cenc;
pub mod challenge;
pub mod connect;
pub mod cover;
pub mod credentials;
pub mod drm;
pub mod escape;
pub mod hls;
pub mod link;
mod models;
pub mod order;
pub mod potoken;
pub mod progress;
mod redact;
pub mod smart;
pub mod stations;
pub mod tls;
mod track_id;
pub use track_id::TrackId;
pub mod trouble;
pub mod vault;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use async_trait::async_trait;
use jiff::{civil::Date, fmt::temporal::DateTimeParser};

pub use calendar::ReleaseDate;
pub use models::SearchPart;
pub use models::{
    Album, AlbumCatalogue, AlbumDetail, Arrival, Artist, ArtistCatalogue, ArtistProfile, ArtistRef,
    Comment, Contributor, CoverSize, Credit, Engagement, Fan, Fans, Found, Genre, GenreDetail,
    GenreItem, GenreSection, HomeFeed, ImportedPlaylist, Lyrics, LyricsHit, LyricsLane, LyricsLine,
    LyricsQuery, LyricsWord, Mixed, PinOutcome, PinTarget, PinTargetKind, Playlist, PlaylistDetail,
    Plays, RadioStation, ReleaseType, RomanizedText, SavedArtist, ScanDepth, ScanReport,
    StationDraft, Track, TrackKey, TrackTags, UserDetail, UserProfile, Voice, WritingSystem,
};
pub use redact::redact;
pub use smart::{
    Condition, FieldKind, Operand, OperandShape, Operator, Problem, Rule, RuleGroup, RuleProblem,
    SmartPlaylist, SmartPlaylistUpdate, SmartRules, field_kind, parse_number,
};
pub use sound::audio::Meter;
pub use sound::equalizer::{self, Equalizer};
pub use sound::output::{self, Server as SoundServer, missing_bridge};
pub use sound::spectrum::{Analyzer, Level, Listening, Spectrum, Watch};

pub const LOCAL_TRACK_PREFIX: &str = "local:";
pub const LOCAL_ALBUM_PREFIX: &str = "local-album:";
pub const LOCAL_ARTIST_PREFIX: &str = "local-artist:";
pub const LOCAL_PLAYLIST_PREFIX: &str = "local-playlist:";
/// Browse categories derived from the genre tags of local files.
pub const LOCAL_GENRE_PREFIX: &str = "local-genre:";
/// What the track id of an internet radio station starts with, ahead of the address its stream
/// plays from. The address is the whole of the rest, so a queued station plays without asking
/// anyone where it lives.
pub const STATION_PREFIX: &str = "station:";

/// The most recommendations a provider hands one list of an album or artist page, so a
/// rail never asks for or draws more than this many releases or artists.
pub const SUGGESTIONS: usize = 10;

/// The duration tolerance for recognizing the same recording across releases.
const SAME_SONG: Duration = Duration::from_secs(5);

/// Whether `id` names something of the music folder: a file, or an album, artist, playlist or
/// genre built from its tags.
pub fn is_local_id(id: &str) -> bool {
    [
        LOCAL_TRACK_PREFIX,
        LOCAL_ALBUM_PREFIX,
        LOCAL_ARTIST_PREFIX,
        LOCAL_PLAYLIST_PREFIX,
        LOCAL_GENRE_PREFIX,
    ]
    .iter()
    .any(|prefix| id.starts_with(prefix))
}

pub fn distinct_covers<'a>(
    tracks: impl IntoIterator<Item = &'a Track>,
    wanted: usize,
) -> Vec<String> {
    distinct_cover_urls(
        tracks
            .into_iter()
            .filter_map(|track| track.cover.as_deref()),
        wanted,
    )
}

pub fn distinct_cover_urls<'a>(
    urls: impl IntoIterator<Item = &'a str>,
    wanted: usize,
) -> Vec<String> {
    let mut covers = Vec::with_capacity(wanted);
    for cover in urls {
        if covers.len() == wanted {
            break;
        }
        if !covers.iter().any(|kept| kept == cover) {
            covers.push(cover.to_owned());
        }
    }

    covers
}

/// Track membership and artwork candidates for a playlist already listed in the library.
pub struct PlaylistMembership {
    pub tracks: HashSet<TrackId>,
    pub covers: Vec<String>,
    pub revision: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Track,
    Album,
    Artist,
    Playlist,
}

/// What `MusicApi::report` tells the provider's server about the current track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    Playing,
    /// Still playing, repeated every few seconds so the server's playhead keeps moving between
    /// events. A server that moves the position on by itself ignores it.
    Progress,
    Paused,
    Stopped,
}

/// Why a stretch of playback began or ended, as `MusicApi::streamed` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The listener started it, or stopped it before the track ran out.
    Listener,
    /// The track before it played to its end, or this one did.
    Finished,
    /// The listener moved on to another track.
    Skipped,
}

/// One track playing from the moment it started until playback left it. A pause or a seek in the
/// middle stays inside the same stream.
#[derive(Clone, Debug)]
pub struct Stream {
    pub track_id: String,
    /// The collection the track was queued from, when the device network has a name for it.
    pub context: Option<connect::Collection>,
    pub started: SystemTime,
    pub ended: SystemTime,
    /// How long it actually played. Pauses and the distance a seek jumped are not counted.
    pub played: Duration,
    pub began: Cause,
    pub stopped: Cause,
    pub shuffle: bool,
}

#[async_trait]
pub trait MusicApi: Send + Sync {
    /// Diagnostics and reconciled moves from the last local scan, empty for streaming sources.
    fn scan_report(&self) -> ScanReport {
        ScanReport::default()
    }
    fn alive(&self) -> bool {
        true
    }

    /// The provider's device network, for a provider that has one. Spotify Connect is the
    /// only one so far.
    fn connect(&self) -> Option<Arc<connect::Connect>> {
        None
    }

    /// Issues a single-use code that signs the device asking for `pairing` in as this account,
    /// so the device needs no app of the provider's to pick it. Only a provider with a device
    /// network answers.
    async fn pairing_code(&self, _pairing: &connect::Pairing) -> Result<String> {
        anyhow::bail!("this provider cannot pair devices")
    }

    /// A cover url this provider handed out, at `size`. It is worked out from the url alone,
    /// so `None` means the provider cannot tell and the caller loads the album instead.
    fn cover_at(&self, _cover: &str, _size: CoverSize) -> Option<String> {
        None
    }

    /// The provider's original-resolution url for a cover it handed out, when the url alone
    /// names one. Only the explicit full-size cover view asks for this, so a provider that
    /// cannot name an original keeps showing the large cover.
    fn cover_original(&self, _cover: &str) -> Option<String> {
        None
    }

    fn share_url(&self, kind: MediaKind, id: &str) -> Option<String>;

    /// A public link to `id` that the provider's server keeps, reusing one it already made for
    /// the same item or asking for a new one. Only a provider whose capabilities list
    /// `server_shares` answers, and callers ask only when `share_url` has no link.
    async fn server_share(&self, _kind: MediaKind, _id: &str) -> Result<String> {
        anyhow::bail!("this provider makes no share links")
    }

    async fn profile(&self) -> Result<UserProfile>;

    async fn user(&self, _user_id: &str) -> Result<UserDetail> {
        anyhow::bail!("user profiles are not supported")
    }

    /// The comments on `track` a page at a time, in the order the provider ranks them, a reply
    /// after the comment it answers where replies are listed among them. The track is the one
    /// the provider listed, so its artists tell whose likes and comments stand out. Only a
    /// provider whose capabilities list `comments` answers.
    async fn comments(&self, _track: &Track) -> Result<Pages<Comment>> {
        anyhow::bail!("comments are not supported")
    }

    /// The comments the provider's own player pins along `track`, read at once, which the
    /// panel pops up as playback passes them. `None` where the provider keeps no such listing
    /// apart, and the timed comments of `comments` stand in as they are read.
    async fn timed_comments(&self, _track: &Track) -> Result<Option<Vec<Comment>>> {
        Ok(None)
    }

    /// The replies to a comment a page at a time, oldest first. `thread` is the comment's own.
    async fn comment_replies(&self, _track_id: &str, _thread: &str) -> Result<Pages<Comment>> {
        anyhow::bail!("comment replies are not supported")
    }

    /// Likes a comment on a track, or takes the like back. Only a provider whose capabilities
    /// list `comment_likes` answers.
    async fn set_comment_liked(
        &self,
        _track_id: &str,
        _comment_id: &str,
        _liked: bool,
    ) -> Result<()> {
        anyhow::bail!("liking comments is not supported")
    }

    /// Leaves `body` on a track at `at`, or as a reply to `reply_to` at its moment, and answers
    /// the comment as the track now lists it. Only a provider whose capabilities list
    /// `comment_writing` answers.
    async fn post_comment(
        &self,
        _track_id: &str,
        _body: &str,
        _at: Duration,
        _reply_to: Option<&Comment>,
    ) -> Result<Comment> {
        anyhow::bail!("writing comments is not supported")
    }

    /// How listeners took to the track `track_id`. A provider that counts nothing answers
    /// nothing known.
    async fn engagement(&self, _track_id: &str) -> Result<Engagement> {
        Ok(Engagement::default())
    }

    /// Who played the track `track_id` the most. `None` from a provider that ranks no fans, and
    /// for a track whose artist keeps them hidden.
    async fn fans(&self, _track_id: &str) -> Result<Option<Fans>> {
        Ok(None)
    }

    /// The people the listener follows who liked the track `track_id`, in the provider's order.
    /// A provider that cannot tell answers none.
    async fn followed_likers(&self, _track_id: &str) -> Result<Vec<Contributor>> {
        Ok(Vec::new())
    }

    /// The ids of every track the listener reposted. Only a provider whose capabilities list
    /// `reposts` answers.
    async fn reposted_tracks(&self) -> Result<Vec<String>> {
        anyhow::bail!("reposting is not supported")
    }

    /// Reposts a track to the listener's followers, or takes the repost back. Only a provider
    /// whose capabilities list `reposts` answers.
    async fn set_reposted(&self, _track_id: &str, _reposted: bool) -> Result<()> {
        anyhow::bail!("reposting is not supported")
    }

    async fn artist(&self, artist_id: &str) -> Result<Artist>;

    /// Deletes a comment the listener wrote on a track. Only a provider whose capabilities list
    /// `comment_writing` answers.
    async fn delete_comment(&self, _track_id: &str, _comment_id: &str) -> Result<()> {
        anyhow::bail!("deleting comments is not supported")
    }

    /// The singles an artist uploaded on their own a page at a time, after the releases
    /// `artist_catalogue` answered, where there are too many to read at once. The page asks for
    /// the next one as the listener nears the end of what it shows. `None` where the catalogue
    /// holds every release.
    async fn artist_releases(&self, _artist_id: &str) -> Result<Option<Pages<Album>>> {
        Ok(None)
    }

    /// The rest of an artist page, fetched once `artist` has put the overview up: the whole
    /// discography and the popular tracks that only the discography can rank. `known` is the
    /// top tracks already on the page, so the provider can rank around them. A provider whose
    /// `artist` already answers with everything leaves the default, which is nothing more to
    /// fetch.
    async fn artist_catalogue(
        &self,
        _artist_id: &str,
        _known: &[Track],
    ) -> Result<ArtistCatalogue> {
        Ok(ArtistCatalogue::default())
    }

    /// Optionally publishes a usable part of the catalogue before the full result.
    async fn artist_catalogue_with_preview(
        &self,
        id: &str,
        known: &[Track],
        _preview: tokio::sync::mpsc::Sender<ArtistCatalogue>,
    ) -> Result<ArtistCatalogue> {
        self.artist_catalogue(id, known).await
    }

    /// The releases of several followed artists from `since` onwards, one answer per id in order,
    /// each flagged when older releases were left unread. Appearances are read only when
    /// `appearances` asks for them. An answer may still hold releases older than `since`.
    async fn releases_since(
        &self,
        _artist_ids: &[String],
        _since: Date,
        _appearances: bool,
    ) -> Result<Vec<Result<(ArtistCatalogue, bool)>>> {
        anyhow::bail!("new releases are not supported")
    }

    /// The artist's songs for playback, with popular tracks first when available.
    /// Providers extend the overview's tracks with their ranked catalogue or release order.
    async fn artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        Ok(self.artist(artist_id).await?.top_tracks)
    }

    async fn artist_profile(&self, artist_id: &str) -> Result<ArtistProfile>;
    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>>;

    /// The tracks the user starred. On a `Shape::Saved` provider this is the whole songs
    /// library; on a `Shape::Catalog` one it only feeds the hearts and the favorites filter.
    async fn saved_tracks(&self) -> Result<Vec<Track>>;

    /// The favorites a page at a time, for a library page that shows its first rows while the
    /// rest arrive. A provider that lists in one go leaves the default, which is one page.
    async fn saved_tracks_paged(&self) -> Result<Pages<Track>> {
        Ok(whole(self.saved_tracks().await?))
    }

    /// Opens both saved lists together when the provider can read them in one pass.
    async fn saved_collection_paged(&self) -> Option<SavedCollectionPages> {
        None
    }

    /// Every track the provider has. Only a `Shape::Catalog` provider answers.
    async fn all_tracks(&self) -> Result<Vec<Track>> {
        Ok(Vec::new())
    }

    async fn all_tracks_paged(&self) -> Result<Pages<Track>> {
        Ok(whole(self.all_tracks().await?))
    }

    async fn set_track_saved(&self, track_id: &str, saved: bool) -> Result<()>;

    /// Reads what the file itself says, for a provider whose tracks are files.
    async fn track_tags(&self, _track_id: &str) -> Result<TrackTags> {
        anyhow::bail!("this provider cannot edit tags")
    }

    async fn set_track_tags(&self, _track_id: &str, _tags: TrackTags) -> Result<()> {
        anyhow::bail!("this provider cannot edit tags")
    }
    async fn track(&self, track_id: &str) -> Result<Track>;

    /// Resolves a group of track IDs, omitting unavailable rows.
    async fn tracks_by_id(&self, ids: &[String]) -> Result<HashMap<String, Track>> {
        use futures::StreamExt as _;
        Ok(futures::stream::iter(ids.to_vec())
            .map(|id| async move {
                let track = self.track(&id).await.ok()?;
                track.has_id(&id).then_some((id, track))
            })
            .buffer_unordered(8)
            .filter_map(std::future::ready)
            .collect()
            .await)
    }

    /// Delete a track file from disk (only for local provider)
    async fn delete_track_file(&self, _track_id: &str) -> Result<()> {
        anyhow::bail!("this provider does not support file deletion")
    }

    /// Tells the provider's own server whether a track is playing and where it is. It is sent on
    /// every start, pause, seek and stop, and as `Report::Progress` every few seconds while the
    /// track plays, and never counts as a listen. A provider that keeps no
    /// listening record keeps the default and makes no request.
    async fn report(&self, _track_id: &str, _report: Report, _position: Duration) -> Result<()> {
        Ok(())
    }

    /// Records a finished listen that started at `at` on the provider's own server. It is sent
    /// at the same moment and under the same rules as a scrobble. A provider that keeps no
    /// listening record keeps the default and makes no request.
    async fn played(&self, _track_id: &str, _at: SystemTime) -> Result<()> {
        Ok(())
    }

    /// Tells the provider a track has started playing, so the play counts on the provider's
    /// own side. `playlist_id` names the playlist it came from, when there is one. A provider
    /// that keeps no history keeps the default and makes no request.
    async fn report_play(&self, _track_id: &str, _playlist_id: Option<&str>) -> Result<()> {
        Ok(())
    }

    /// Hands over one finished stretch of playback, for a provider that counts plays from what
    /// its own players say they streamed. It is sent once for every track the engine leaves,
    /// however short. A provider that counts plays some other way keeps the default.
    async fn streamed(&self, _stream: Stream) -> Result<()> {
        Ok(())
    }

    /// The tracks the account has recently played, newest first, across every device. A provider
    /// that keeps no cross-device history keeps the default and answers with nothing.
    async fn recently_played(&self) -> Result<Vec<Track>> {
        Ok(Vec::new())
    }

    /// The account's plays a page at a time, newest first: the newest page when `from` is
    /// `None`, else the page a cursor of the one before it points at. A provider that reads its
    /// whole history in one go keeps the default, which is `recently_played` with nothing after.
    async fn recently_played_page(&self, from: Option<&str>) -> Result<Plays> {
        match from {
            None => Ok(Plays {
                tracks: self.recently_played().await?,
                next: None,
            }),
            Some(_) => Ok(Plays::default()),
        }
    }

    async fn playlists(&self) -> Result<Vec<Playlist>>;

    /// Refreshes named playlists independently, leaving failed snapshots out of the result.
    async fn playlist_snapshots(&self, _ids: Vec<String>) -> Option<Vec<Playlist>> {
        None
    }

    /// Changes the provider's own pin for `uri`, one of the uris `pin_targets` lists or
    /// `pin_uri` builds.
    async fn set_pinned(&self, _uri: &str, _pinned: bool) -> Result<PinOutcome> {
        anyhow::bail!("pinning is not supported")
    }

    /// What the provider can pin, each saying whether it is pinned now. A provider may list
    /// only its pinned items and answer `pin_uri` for the rest. `None` means the provider
    /// keeps no pins of its own.
    async fn pin_targets(&self) -> Result<Option<Vec<PinTarget>>> {
        Ok(None)
    }

    /// The uri `set_pinned` takes for an item `pin_targets` does not list. `None` means only
    /// a listed item can be pinned on the provider's side.
    fn pin_uri(&self, _kind: PinTargetKind, _id: &str) -> Option<String> {
        None
    }
    async fn create_playlist(&self, name: &str) -> Result<String>;
    async fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<()>;
    async fn delete_playlist(&self, playlist_id: &str) -> Result<()>;
    async fn remove_playlist_from_library(&self, playlist_id: &str) -> Result<()>;
    async fn add_playlist_to_library(&self, playlist_id: &str) -> Result<()>;

    /// Puts a track or an album into the listener's library, or takes it out, on a provider
    /// whose library is apart from its favorites. Only a `Catalog::Editable` provider
    /// answers. An artist is never added: a library artist is one whose music is there.
    async fn set_in_library(&self, _kind: MediaKind, _id: &str, _present: bool) -> Result<()> {
        anyhow::bail!("this provider has no library apart from its favorites")
    }
    async fn set_playlist_public(&self, playlist_id: &str, public: bool) -> Result<()>;

    /// Replaces a playlist's cover with `image`, the bytes of a picture in any format
    /// [`cover::square_jpeg`] reads, or puts the provider's own cover back when it is `None`.
    /// Only a provider whose capabilities list `playlist_covers` answers.
    async fn set_playlist_cover(&self, _playlist_id: &str, _image: Option<&[u8]>) -> Result<()> {
        anyhow::bail!("this provider cannot change a playlist's cover")
    }

    /// Changes a playlist's cover and optionally its name, returning the cover URL when known.
    async fn edit_playlist_appearance(
        &self,
        playlist_id: &str,
        name: Option<&str>,
        image: Option<&[u8]>,
    ) -> Result<Option<String>> {
        self.set_playlist_cover(playlist_id, image).await?;
        if let Some(name) = name {
            self.rename_playlist(playlist_id, name).await?;
        }
        Ok(self
            .playlist(playlist_id)
            .await
            .ok()
            .and_then(|detail| detail.playlist.cover))
    }

    /// Reads one playlist's smart rules and edit bookkeeping. Only a provider whose
    /// capabilities list `smart_playlists` answers.
    async fn smart_playlist(&self, _playlist_id: &str) -> Result<SmartPlaylist> {
        anyhow::bail!("this provider has no smart playlists")
    }

    /// Creates a smart playlist called `name` from `rules` and answers its id. Only a
    /// provider whose capabilities list `smart_playlists` answers.
    async fn create_smart_playlist(&self, _name: &str, _rules: &SmartRules) -> Result<String> {
        anyhow::bail!("this provider has no smart playlists")
    }

    /// Writes the fields `update` names to the smart playlist and answers how it reads after
    /// the write; fields the update leaves as `None` keep their values. Only a provider whose
    /// capabilities list `smart_playlists` answers.
    async fn update_smart_playlist(
        &self,
        _playlist_id: &str,
        _update: SmartPlaylistUpdate,
    ) -> Result<SmartPlaylist> {
        anyhow::bail!("this provider has no smart playlists")
    }
    async fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()>;

    /// Adds tracks to the end of a playlist in order, and a track named twice goes in twice. A
    /// provider that takes many at once does it in one write. The default adds them one by one
    /// and stops at the first that fails, leaving the ones before it in.
    async fn add_tracks_to_playlist(&self, playlist_id: &str, track_ids: &[String]) -> Result<()> {
        for track_id in track_ids {
            self.add_track_to_playlist(playlist_id, track_id).await?;
        }
        Ok(())
    }
    async fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()>;

    /// Puts the playlist's tracks in the order `wanted`, the tracks `playlist` answers in a new
    /// order. `seen` is the id of every track the listener saw before they moved any, in order,
    /// and a provider whose listing is no longer exactly that refuses, rather than land a track
    /// somewhere the listener did not drop it. Only a provider whose capabilities list
    /// `playlist_order` answers.
    async fn reorder_playlist(
        &self,
        _playlist_id: &str,
        _seen: &[String],
        _wanted: &[String],
    ) -> Result<()> {
        anyhow::bail!("this provider cannot reorder a playlist")
    }

    /// Reads the M3U or M3U8 playlist at `path`, or gathers the folder at `path` with every
    /// folder inside it, into a new playlist named after what was picked, for a provider whose
    /// tracks are files. A file the library does not hold is left out and counted.
    async fn import_playlist(&self, _path: &Path) -> Result<ImportedPlaylist> {
        anyhow::bail!("this provider cannot import playlist files")
    }

    /// Writes a playlist to `path` as M3U8, for a provider whose tracks are files.
    async fn export_playlist(&self, _playlist_id: &str, _path: &Path) -> Result<()> {
        anyhow::bail!("this provider cannot export playlist files")
    }
    async fn saved_albums(&self) -> Result<Vec<Album>>;

    /// Every album the provider has. Only a `Shape::Catalog` provider answers.
    async fn all_albums(&self) -> Result<Vec<Album>> {
        Ok(Vec::new())
    }

    async fn saved_albums_paged(&self) -> Result<Pages<Album>> {
        Ok(whole(self.saved_albums().await?))
    }

    async fn all_albums_paged(&self) -> Result<Pages<Album>> {
        Ok(whole(self.all_albums().await?))
    }

    async fn set_album_saved(&self, album_id: &str, saved: bool) -> Result<()>;
    async fn saved_artists(&self) -> Result<Vec<SavedArtist>>;

    /// Every artist the provider has. Only a `Shape::Catalog` provider answers.
    async fn all_artists(&self) -> Result<Vec<SavedArtist>> {
        Ok(Vec::new())
    }

    async fn saved_artists_paged(&self) -> Result<Pages<SavedArtist>> {
        Ok(whole(self.saved_artists().await?))
    }

    async fn all_artists_paged(&self) -> Result<Pages<SavedArtist>> {
        Ok(whole(self.all_artists().await?))
    }

    async fn set_artist_saved(&self, artist_id: &str, saved: bool) -> Result<()>;
    async fn album(&self, album_id: &str) -> Result<AlbumDetail>;
    /// Reads album metadata for a song page when the provider can fetch it without the tracks.
    async fn song_album(&self, _album_id: &str) -> Result<Option<Album>> {
        Ok(None)
    }
    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>>;

    /// The rest of an album page, fetched once `album` has put the tracks up: the releases
    /// the provider lists as related, with more from the same artist first and similar
    /// artists' releases topping the rail up. `artist_id` is
    /// the page's artist when the album names one the app can follow. A provider whose
    /// `album` already answers with everything leaves the default, which is nothing more
    /// to fetch.
    async fn album_catalogue(
        &self,
        _album_id: &str,
        _artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        Ok(AlbumCatalogue::default())
    }
    async fn playlist(&self, playlist_id: &str) -> Result<PlaylistDetail>;

    /// Loads a playlist in full, optionally sending ordered track batches as they arrive.
    async fn playlist_with_preview(
        &self,
        playlist_id: &str,
        _preview: tokio::sync::mpsc::Sender<PlaylistPreview>,
    ) -> Result<PlaylistDetail> {
        self.playlist(playlist_id).await
    }

    async fn playlist_continuation(
        &self,
        _continuation: &str,
    ) -> Result<(Vec<Track>, Option<String>)> {
        anyhow::bail!("playlist pagination is not supported")
    }

    async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>>;
    async fn playlist_covers(&self, playlist_id: &str, wanted: usize) -> Result<Vec<String>>;

    /// Reads artwork candidates in request order, with an independent result for each playlist.
    async fn playlist_cover_batch(
        &self,
        ids: &[String],
        wanted: usize,
    ) -> Vec<Result<Vec<String>>> {
        use futures::StreamExt as _;
        futures::stream::iter(ids.iter().cloned())
            .map(|id| async move { self.playlist_covers(&id, wanted).await })
            .buffered(4)
            .collect()
            .await
    }
    /// Reads membership in request order. Each request also specifies how many covers it needs.
    async fn playlist_memberships(
        &self,
        requests: &[(String, usize)],
    ) -> Vec<Result<PlaylistMembership>> {
        use futures::StreamExt as _;
        futures::stream::iter(requests.iter().cloned())
            .map(|(id, wanted)| async move {
                let tracks = self.playlist_tracks(&id).await?;
                let covers = distinct_covers(&tracks, wanted);
                Ok(PlaylistMembership {
                    tracks: tracks.into_iter().filter_map(|track| track.id).collect(),
                    covers,
                    revision: None,
                })
            })
            .buffered(4)
            .collect()
            .await
    }

    /// The station seeded by `track_id`, from its start or from `from`, a continuation an
    /// earlier call answered with. The continuation that comes back fetches the next stretch,
    /// and `None` means the provider has no more. A provider that serves a station in one go
    /// ignores `from` and answers `None`, which it is then never handed.
    async fn track_radio(
        &self,
        track_id: &str,
        from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)>;

    /// The radio the provider builds from the whole `seed` collection `id`, paged the way
    /// `track_radio` is. Only a provider that lists `seed` in [`Capabilities::collection_radio`]
    /// is asked, and the app blends track radios of the collection's songs for any other.
    async fn collection_radio(
        &self,
        _seed: RadioSeed,
        _id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        anyhow::bail!("this provider builds no radio from a collection")
    }

    async fn search(&self, query: &str) -> Result<Vec<Track>>;

    async fn search_albums(&self, _query: &str) -> Result<Vec<Album>> {
        Ok(Vec::new())
    }

    async fn search_playlists(&self, _query: &str) -> Result<Vec<Playlist>> {
        Ok(Vec::new())
    }

    /// The artists the provider finds for `query`, best match first. A provider without an
    /// artist search keeps the default of none, and search then names only the artists behind
    /// the songs and albums it found.
    async fn search_artists(&self, _query: &str) -> Result<Vec<SavedArtist>> {
        Ok(Vec::new())
    }

    /// Songs, albums, playlists and artists for `query`, which is what the search page and the
    /// command line show. The default runs the four searches at once. A provider that can
    /// answer every kind in one request overrides it, so a query costs one round trip.
    async fn search_all(&self, query: &str) -> Found {
        let (tracks, albums, playlists, artists) = futures::join!(
            self.search(query),
            self.search_albums(query),
            self.search_playlists(query),
            self.search_artists(query),
        );
        Found {
            tracks,
            albums,
            playlists,
            artists,
            mixed: None,
        }
    }

    /// What [`search_all`](Self::search_all) finds, with each kind handed to `preview` as it
    /// lands, so a quick kind shows while a slow one is still on its way. The default runs the
    /// four searches at once, so a provider that overrides `search_all` overrides this too.
    async fn search_with_preview(
        &self,
        query: &str,
        preview: tokio::sync::mpsc::Sender<SearchPart>,
    ) -> Found {
        Found::streamed(
            self.search(query),
            self.search_albums(query),
            self.search_playlists(query),
            self.search_artists(query),
            &preview,
        )
        .await
    }

    /// The hits a panel suggests while `query` is typed, handed to `preview` as they land like
    /// [`search_with_preview`](Self::search_with_preview). The default searches as fully as the
    /// search page does. A provider with a quicker search across every kind answers from that.
    async fn suggest(&self, query: &str, preview: tokio::sync::mpsc::Sender<SearchPart>) -> Found {
        self.search_with_preview(query, preview).await
    }

    async fn home(&self) -> Result<HomeFeed> {
        Ok(HomeFeed::default())
    }

    /// The home feed as it fills, so a page draws its first shelves before its last have
    /// arrived. Defaults to `home` delivered at once, so a provider that has the feed in one go
    /// writes nothing.
    async fn home_paged(&self) -> Result<Feed> {
        Ok(at_once(self.home().await?))
    }

    async fn name_home_playlists(&self, sections: Vec<GenreSection>) -> Vec<GenreSection> {
        sections
    }

    async fn genres(&self) -> Result<Vec<Genre>> {
        Ok(Vec::new())
    }

    async fn genre(&self, _genre_id: &str) -> Result<GenreDetail> {
        Ok(GenreDetail::default())
    }

    /// Reads a category, optionally delivering its first ready shelves before the rest.
    async fn genre_with_preview(
        &self,
        id: &str,
        _title: Option<&str>,
        _preview: tokio::sync::mpsc::Sender<GenreDetail>,
    ) -> Result<GenreDetail> {
        self.genre(id).await
    }

    /// A picture for a genre that `genres` listed without one, found with as few requests as
    /// the provider allows. Defaults to none, for a provider whose genres come with covers.
    async fn genre_cover(&self, _genre_id: &str) -> Result<Option<String>> {
        Ok(None)
    }

    /// The internet radio stations the account keeps on its server. Only a provider with the
    /// `radio_stations` capability lists any.
    async fn radio_stations(&self) -> Result<Vec<RadioStation>> {
        Ok(Vec::new())
    }

    /// Adds a station to the account's server, for a provider with `radio_stations`.
    async fn add_radio_station(&self, _draft: &StationDraft) -> Result<()> {
        anyhow::bail!("this provider keeps no radio stations")
    }

    /// Replaces the name, address and website of the station `id` on the account's server.
    async fn edit_radio_station(&self, _id: &str, _draft: &StationDraft) -> Result<()> {
        anyhow::bail!("this provider keeps no radio stations")
    }

    /// Removes the station `id` from the account's server.
    async fn remove_radio_station(&self, _id: &str) -> Result<()> {
        anyhow::bail!("this provider keeps no radio stations")
    }
}

#[async_trait]
pub trait LyricsProvider: Send + Sync {
    fn name(&self) -> &'static str;
    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>>;
}

/// What an engine is started with. `equalizer` is shared rather than copied: the engine keeps
/// reading it, so a change reaches the output without a restart.
#[derive(Clone, Debug)]
pub struct PlaybackConfig {
    pub tuning: Tuning,
    pub position_interval: Duration,
    pub gain: f32,
    pub equalizer: Equalizer,
    /// Shared like `equalizer`: every output the engine opens reports its loudest sample here.
    pub meter: Meter,
    /// Shared like `equalizer`: every output the engine opens lets it hear the music ahead of the
    /// equalizer while it is watched.
    pub analyzer: Analyzer,
    /// Where tracks are kept, the downloads and, while caching is on, the ones that played.
    pub vault: Option<Arc<vault::Vault>>,
}

/// The settings a running player can take without being rebuilt, through [`Player::retune`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tuning {
    pub normalisation: bool,
    /// Only Soloist reads this. Sonora's own engine joins whatever track the app lines up.
    pub gapless: bool,
    pub ask: Ask,
}

/// What a track is fetched at. The engine hands it to every fetch, so a change reaches the
/// next track fetched and leaves the ones already fetched as they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ask {
    pub quality: Quality,
    pub transcode: Transcode,
}

/// How good a stream to ask a streaming service for. Each provider lists the levels it serves in
/// [`Capabilities::qualities`], plays any other level as the nearest of those through
/// [`Quality::within`], and steps further down by itself when the account or the track has
/// nothing at that level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Quality {
    Low,
    Normal,
    High,
    Lossless,
    #[default]
    HiRes,
}

impl Quality {
    /// Every level, best first.
    pub const ALL: [Self; 5] = [
        Self::HiRes,
        Self::Lossless,
        Self::High,
        Self::Normal,
        Self::Low,
    ];

    /// The name settings store the level by.
    pub fn id(self) -> &'static str {
        match self {
            Self::HiRes => "hi-res",
            Self::Lossless => "lossless",
            Self::High => "high",
            Self::Normal => "normal",
            Self::Low => "low",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|quality| quality.id() == id)
    }

    /// The level out of `offers` that stands in for this one: the best at or below it, or the
    /// lowest offered when every one is above it. It is this level itself when `offers` is
    /// empty.
    pub fn within(self, offers: &[Offer]) -> Self {
        let levels = || offers.iter().map(|offer| offer.quality);
        let below = levels().filter(|level| *level <= self).max();
        below.or_else(|| levels().min()).unwrap_or(self)
    }
}

/// One level a service serves and what it streams at that level, so the listener can choose by
/// what they will hear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub quality: Quality,
    pub encoding: Encoding,
    /// The figures are the most a track comes at. Many come lower, such as an album that was
    /// never mastered in hi-res, or a plan that does not reach that far.
    pub up_to: bool,
}

/// What a stream or a file is encoded as: a lossless encoding with its bit depth, a lossy one
/// with its bit rate in kilobits a second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Encoding {
    /// FLAC at this bit depth and sample rate in hertz.
    Flac {
        depth: u8,
        rate: u32,
    },
    /// Apple Lossless at this bit depth.
    Alac {
        depth: u8,
    },
    /// Uncompressed, as in WAV or AIFF, at this bit depth.
    Pcm {
        depth: u8,
    },
    Aac {
        kbps: u32,
    },
    Vorbis {
        kbps: u32,
    },
    Mp3 {
        kbps: u32,
    },
    Opus {
        kbps: u32,
    },
    /// A codec Sonora has no name for.
    Other,
}

/// What an engine knows about one track, reported as `PlaybackEvent::Signal` as it starts
/// decoding it.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackSignal {
    /// How the provider encodes it, when it says.
    pub encoding: Option<Encoding>,
    /// The rate and channel count it decodes to, before Sonora resamples it to the device's.
    pub rate: u32,
    pub channels: u16,
    pub normalisation: Normalisation,
    /// Whether the engine plays it to the system's output by itself, as Soloist does. Nothing
    /// of Sonora's own sound path then touches it: no equalizer, no resampler, no chosen device.
    pub direct: bool,
}

/// What loudness normalisation does to a track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Normalisation {
    Off,
    /// A fixed gain in decibels, zero when nothing says how loud the track is.
    Gain(f32),
}

/// What a server that converts audio on request is asked to send. Only Subsonic honours it, and
/// the default leaves both choices to the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transcode {
    pub codec: Option<Codec>,
    /// The highest bitrate to send, in kilobits per second.
    pub bitrate: Option<u32>,
}

impl Encoding {
    /// The bits per sample of a lossless encoding, which a lossy one has none of.
    pub fn depth(self) -> Option<u8> {
        match self {
            Self::Flac { depth, .. } | Self::Alac { depth } | Self::Pcm { depth } => Some(depth),
            _ => None,
        }
    }
}

impl Transcode {
    /// The bitrates offered as a ceiling, highest first.
    pub const BITRATES: [u32; 7] = [320, 256, 192, 160, 128, 96, 64];
}

/// A lossy format a streaming server can convert a track into before sending it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Mp3,
    Opus,
    Aac,
}

impl Codec {
    pub const ALL: [Self; 3] = [Self::Mp3, Self::Opus, Self::Aac];

    /// The name Subsonic servers know the format by, which is also how settings store it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Opus => "opus",
            Self::Aac => "aac",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|codec| codec.id() == id)
    }
}

/// What an engine reports back. `Playing` and `Seeked` mean audio from `at` is reaching the
/// output, not that a decoder is ready, so whatever follows the sound can start on them.
#[derive(Clone, Debug, PartialEq)]
pub enum PlaybackEvent {
    Loading {
        id: Option<TrackId>,
        at: Duration,
    },
    Playing {
        id: Option<TrackId>,
        at: Duration,
    },
    Paused {
        id: Option<TrackId>,
        at: Duration,
    },
    /// A progress report from the decoder. It runs ahead of what is audible by whatever the
    /// output has queued, and none arrive while the engine is busy with a seek.
    Position {
        id: Option<TrackId>,
        at: Duration,
    },
    /// Audio from the new position has reached the output after a seek.
    Seeked {
        id: Option<TrackId>,
        at: Duration,
    },
    Length {
        id: Option<TrackId>,
        duration: Duration,
    },
    /// The whole of the current track has arrived, so fetching the next one takes nothing from
    /// it. Engines that cannot tell never send this.
    Downloaded {
        id: Option<TrackId>,
    },
    /// What the live stream `id` says it plays now, such as `Artist - Title`, or `None` once it
    /// stops naming anything. Only a radio station sends this.
    Titled {
        id: Option<TrackId>,
        title: Option<String>,
    },
    Ended {
        id: Option<TrackId>,
    },
    /// The engine went back from `id` to the track before it, as another app of the service
    /// asked. That track already plays, and the queue steps back to it.
    SteppedBack {
        id: Option<TrackId>,
    },
    /// Track `id` could not be loaded. `timed_out` says the host it came from never answered in
    /// time, so the listener can be pointed at their connection rather than at the track.
    Unavailable {
        id: Option<TrackId>,
        timed_out: bool,
    },
    /// The provider turned the load down for now, as it does under a rate limit, so the same
    /// track may play after a wait.
    Throttled {
        id: Option<TrackId>,
    },
    /// Another app of the service asked this engine for `command`, which the app carries out
    /// as it does a command that reaches it over Connect. A start names the track the engine
    /// already plays, which it keeps playing once the queue loads it.
    Commanded(connect::Command),
    Refused,
    Gated,
    /// The provider refuses the network the app connects from, so no track will load until the
    /// network changes.
    Blocked,
    /// The audio output was lost or changed, so the engine is gone. `heard` is the track being
    /// heard and how far into it the output had played, when the engine knew. A restart resumes
    /// there rather than where a clock that kept running during the switch would say.
    OutputChanged {
        heard: Option<(TrackId, Duration)>,
    },
    /// What the engine knows about the sound of track `id`, sent as it starts decoding it. A
    /// track queued behind the current one reports before it is heard.
    Signal {
        id: TrackId,
        track: TrackSignal,
    },
}

impl PlaybackEvent {
    pub fn id(&self) -> Option<&TrackId> {
        match self {
            Self::Loading { id, .. }
            | Self::Playing { id, .. }
            | Self::Paused { id, .. }
            | Self::Position { id, .. }
            | Self::Seeked { id, .. }
            | Self::Length { id, .. }
            | Self::Downloaded { id }
            | Self::Titled { id, .. }
            | Self::Ended { id, .. }
            | Self::SteppedBack { id }
            | Self::Unavailable { id, .. }
            | Self::Throttled { id } => id.as_ref(),
            Self::Signal { id, .. } => Some(id),
            _ => None,
        }
    }
}

/// Transport control of one engine. Every call is fire-and-forget: the outcome arrives as a
/// `PlaybackEvent`, never as a return value.
pub trait Player: Send + Sync {
    /// Fetches a track and plays it from `at`. A `seamless` load is a queue segue: a gapless
    /// engine keeps what it has queued so the join has no gap, any other load drops it.
    fn load(&self, track_id: &TrackId, at: Duration, seamless: bool) -> Result<()>;

    /// Fetches a track and leaves it paused at `at`, ready for `play`.
    fn load_paused_at(&self, track_id: &TrackId, at: Duration) -> Result<()>;

    /// Fetches a track ahead of time so a later `load` starts at once. `segue` marks the next
    /// queue item, which a gapless engine may already line up behind the current one.
    fn preload(&self, track_id: &TrackId, segue: bool) -> Result<()>;

    /// Takes back what `preload` lined up behind the current track, as when a change of repeat
    /// altered what follows it. An engine that cannot is left as it is.
    fn unline(&self) {}

    /// Names the collection the next `load` or `load_paused_at` plays inside, given only while
    /// the queue follows that collection's own order. An engine whose service shows its queue
    /// to the account's other devices plays the track there so they see what comes next.
    fn within(&self, _collection: Option<&connect::Collection>) {}

    /// Names the provider's songs the queue plays after the current track, in its own order, for
    /// an engine whose service shows them to the account's other apps. It comes ahead of every
    /// load and again whenever the queue changes, often with the same songs.
    fn lineup(&self, _upcoming: Vec<connect::QueuedTrack>) {}

    /// Tells the engine how the queue repeats, for an engine whose service shows that to the
    /// account's other apps. The queue still decides what plays.
    fn repeat(&self, _mode: connect::Repeat) {}
    fn play(&self);
    fn pause(&self);
    /// Drops the track and everything fetched for it, as stopping a radio station does. Play
    /// does nothing afterwards until another track is loaded.
    fn stop(&self) {
        self.pause();
    }

    /// Moves to `position`. While loading, the track starts there instead; while playing, a
    /// `Seeked` event follows once audio from there reaches the output.
    fn seek(&self, position: Duration);
    fn set_gain(&self, gain: f32);

    /// Applies changed settings to the running player. A change of `ask` reaches only what is
    /// fetched next, so the caller reloads the current track. A player that reads its settings
    /// only as it starts returns false, and the caller rebuilds it.
    fn retune(&self, _tuning: Tuning) -> bool {
        false
    }

    /// Whether the player sounds through a program of its own that stays on the device it opened
    /// when the system's default output moves. The caller rebuilds such a player to follow it.
    fn keeps_device(&self) -> bool {
        false
    }

    fn spectrum(&self) -> Option<Spectrum> {
        None
    }

    /// Fetches all of a track into the downloads without playing it. The future answers once it
    /// is kept, or why it could not be. A player that cannot download says so at once.
    /// The caller may build the future outside Tokio and poll it on the I/O runtime.
    /// `progress` follows how much of it has arrived.
    fn download(
        &self,
        _track_id: &TrackId,
        _progress: Fraction,
    ) -> futures::future::BoxFuture<'static, Result<()>> {
        Box::pin(async { Err(anyhow::anyhow!("this player cannot download")) })
    }

    /// Whether a track has been downloaded.
    fn downloaded(&self, _track_id: &TrackId) -> bool {
        false
    }

    /// Whether a track plays with no network, which only a download can. While the vault is
    /// still unlocking, a player whose downloads play offline answers yes for every track, since
    /// it cannot tell yet which are downloaded, so the caller checks its own list then.
    fn plays_offline(&self, track_id: &TrackId) -> bool {
        self.downloaded(track_id)
    }

    /// Removes the download of a track.
    fn discard(&self, _track_id: &TrackId) {}

    /// Rewrites the downloads `track_ids` that are still sealed as plain files, for a player
    /// that keeps plain downloads. The future answers once every one is done. A track already
    /// plain, or not downloaded, costs a lookup.
    fn unseal(&self, _track_ids: Vec<TrackId>) -> futures::future::BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}

#[async_trait]
pub trait PlaybackEvents: Send {
    async fn next(&mut self) -> Option<PlaybackEvent>;
}

/// How far a download has got, from 0 to 1, shared between the player that fetches it and the
/// app that shows it. It reads `None` until the player can tell.
#[derive(Clone, Debug)]
pub struct Fraction(Arc<std::sync::atomic::AtomicU32>);

impl Default for Fraction {
    fn default() -> Self {
        Self(Arc::new(std::sync::atomic::AtomicU32::new(
            f32::NAN.to_bits(),
        )))
    }
}

impl Fraction {
    pub fn get(&self) -> Option<f32> {
        let value = f32::from_bits(self.0.load(std::sync::atomic::Ordering::Relaxed));
        (!value.is_nan()).then_some(value)
    }

    pub fn set(&self, value: f32) {
        self.0.store(
            value.clamp(0.0, 1.0).to_bits(),
            std::sync::atomic::Ordering::Relaxed,
        );
    }
}

/// Builds a provider's player from the app's playback settings. The app builds a fresh one when
/// the session changes, when the output device changes, and when a setting reaches a player that
/// cannot take it while running.
pub trait PlaybackFactory: Send + Sync {
    fn start(&self, config: PlaybackConfig) -> (Box<dyn Player>, Box<dyn PlaybackEvents>);

    /// The stream levels the next engine serves, when they differ from the ones the provider
    /// signed in with. A provider with a second way to play answers here, since which one is in
    /// use can change while the account stays signed in.
    fn qualities(&self) -> Option<&'static [Offer]> {
        None
    }

    /// Whether the next engine can download, on top of what the provider signed in with. A
    /// provider with a second way to play that keeps no downloads answers no while it is in use.
    fn downloads(&self) -> bool {
        true
    }
}

/// What a provider's library is made of. It decides which `MusicApi` methods fill the library
/// pages and whether a favorites filter is offered on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Shape {
    /// The library is what the user starred, read through the `saved_*` methods.
    Saved,
    /// The library is a catalog read through the `all_*` methods, with the `saved_*` set drawn
    /// on top as hearts and a filter.
    Catalog(Catalog),
}

impl Shape {
    pub fn is_catalog(self) -> bool {
        matches!(self, Self::Catalog(_))
    }

    /// Whether the listener can put things into the library and take them out, apart from
    /// favoriting them.
    pub fn editable(self) -> bool {
        self == Self::Catalog(Catalog::Editable)
    }
}

/// A collection a radio can be started from, the way a track seeds one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RadioSeed {
    Album,
    Playlist,
    Artist,
}

/// Whether the listener can change what a catalog holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Catalog {
    /// Everything the provider has, which changes only with the files behind it, as with local
    /// files and a self-hosted server.
    Fixed,
    /// A set the listener picked out of a bigger catalog, which tracks and albums are put into
    /// and taken out of through `set_in_library`, as on Apple Music. A favorite is a mark on a
    /// library item, so taking an item out of the library takes its favorite with it.
    Editable,
}

/// What a provider can do beyond listing and playing, so a control it has no answer for is
/// never put in front of the listener.
///
/// This is about the service, not the account: something a provider simply does not have, like
/// a station Apple Music will not list or a play count Deezer does not keep. A capability that
/// is off hides its button, its menu item and its column, rather than showing one that fails
/// when pressed. A provider that gains one flips a flag here and the UI follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// The listener can follow and unfollow an artist.
    pub follow_artists: bool,
    /// The provider can list new releases from the listener's followed artists.
    pub new_releases: bool,
    /// A track can seed a station, which is what fills the queue behind it.
    pub radio: bool,
    /// The collections the provider builds a radio from itself, through
    /// `MusicApi::collection_radio`. Any other collection's radio is blended from the track
    /// radios of a few of its songs, so this only picks the better source where `radio` is on.
    pub collection_radio: &'static [RadioSeed],
    /// Tracks carry a play count worth a column of its own.
    pub playcounts: bool,
    /// The provider keeps sidebar pins of its own, listed by `pin_targets` and changed
    /// through `set_pinned`. Off, a pin lives in Sonora's settings alone.
    pub pins: bool,
    /// The server converts tracks on request, as [`Transcode`] asks.
    pub transcode: bool,
    /// The listener can give an owned playlist a cover of their own through
    /// `set_playlist_cover`, and take it off again.
    pub playlist_covers: bool,
    /// A playlist's own cover can be replaced but never taken off, so the editor offers no way
    /// to remove it.
    pub fixed_covers: bool,
    /// The listener can create a smart playlist and change an owned one's rules, through
    /// `create_smart_playlist` and `update_smart_playlist`. Off, the rule editor stays
    /// hidden rather than saving nowhere.
    pub smart_playlists: bool,
    /// The account keeps internet radio stations on its server, listed by `radio_stations` and
    /// changed through `add_radio_station`, `edit_radio_station` and `remove_radio_station`.
    /// Stations of Sonora's own play with any provider, so this only says where new ones go.
    pub radio_stations: bool,
    /// The listener can move tracks within an owned playlist through `reorder_playlist`,
    /// and the provider keeps the new order.
    pub playlist_order: bool,
    /// Played tracks can be kept in the [`vault`], so playing one again downloads nothing.
    pub keeps: bool,
    /// Tracks can be downloaded. Whether a download then plays with no network is up to the
    /// player, through [`Player::plays_offline`].
    pub downloads: bool,
    /// Downloads are kept as plain audio files another player opens, in a folder the listener
    /// can open. Only a service whose bytes carry no protection of their own does this.
    pub plain_downloads: bool,
    /// The stream levels the service serves, best first. Empty when there is nothing to choose
    /// between, so the setting stays hidden.
    pub qualities: &'static [Offer],
    /// The initial interval between starting downloads, adjusted according to provider responses.
    /// A nonzero interval limits downloads to one at a time.
    pub download_gap: Duration,
    /// Set when the library's Songs page comes in the order its songs were added but carries
    /// no date for each, saying which end is newest. The page then sorts by Date added through
    /// that order and shows no Date added column. None when the songs have dates of their own
    /// or come in some other order.
    pub song_arrival: Option<Arrival>,
    /// The same, for the songs of a playlist the listener owns. Anyone else's playlist keeps
    /// the order its curator gave it.
    pub playlist_arrival: Option<Arrival>,
    /// A playlist can be made public or private. A service whose playlists have no such setting
    /// leaves this off, and the menu item that changes it is never shown.
    pub playlist_visibility: bool,
    /// The server makes a public link to an item on request, through
    /// `MusicApi::server_share`, for an item `MusicApi::share_url` has no link for. Off when
    /// the server has sharing turned off, so Copy link stays disabled there.
    pub server_shares: bool,
    /// Listeners leave comments on tracks, some at a moment of the track, read through
    /// `MusicApi::comments`.
    pub comments: bool,
    /// The listener can like a comment through `MusicApi::set_comment_liked`.
    pub comment_likes: bool,
    /// The listener can leave a comment, or reply to one, through `MusicApi::post_comment`.
    pub comment_writing: bool,
    /// The listener can repost a track to their followers through `MusicApi::set_reposted`.
    pub reposts: bool,
    /// Where an account's page is, so the listener's own account and a commenter's open like
    /// anyone else's.
    pub account_pages: AccountPages,
    /// The width and height the provider's artist banners share, whose shape the artist page
    /// keeps when it draws one.
    pub banner_shape: (u32, u32),
}

/// The size of Spotify's artist banners, whose shape the banners of a provider that keeps none
/// of its own are drawn at too.
pub const BANNER_SHAPE: (u32, u32) = (2660, 1140);

/// The page an account opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountPages {
    /// Accounts have no page of their own.
    None,
    /// A profile with the account's playlists, read through `MusicApi::user`.
    Profiles,
    /// The account's artist page, where anyone can upload and so every account is an artist.
    Artists,
}

impl Capabilities {
    /// What a full streaming service offers. Pins of the provider's own are not among them,
    /// since only Spotify and Apple Music keep any. Converting on request is not either, since
    /// only Subsonic does it. Playlist covers, order, smart playlists, radio stations and
    /// server shares are left for each provider to turn on.
    pub const ALL: Self = Self {
        follow_artists: true,
        new_releases: false,
        radio: true,
        collection_radio: &[],
        playcounts: true,
        pins: false,
        transcode: false,
        playlist_covers: false,
        fixed_covers: false,
        smart_playlists: false,
        radio_stations: false,
        playlist_order: false,
        keeps: true,
        downloads: true,
        plain_downloads: false,
        qualities: &[],
        download_gap: Duration::ZERO,
        song_arrival: None,
        playlist_arrival: None,
        playlist_visibility: true,
        server_shares: false,
        comments: false,
        comment_likes: false,
        comment_writing: false,
        reposts: false,
        account_pages: AccountPages::None,
        banner_shape: BANNER_SHAPE,
    };

    /// Nothing beyond listing and playing.
    pub const NONE: Self = Self {
        follow_artists: false,
        new_releases: false,
        radio: false,
        collection_radio: &[],
        playcounts: false,
        pins: false,
        transcode: false,
        playlist_covers: false,
        fixed_covers: false,
        smart_playlists: false,
        radio_stations: false,
        playlist_order: false,
        keeps: false,
        downloads: false,
        plain_downloads: false,
        qualities: &[],
        download_gap: Duration::ZERO,
        song_arrival: None,
        playlist_arrival: None,
        playlist_visibility: false,
        server_shares: false,
        comments: false,
        comment_likes: false,
        comment_writing: false,
        reposts: false,
        account_pages: AccountPages::None,
        banner_shape: BANNER_SHAPE,
    };
}

pub struct ProviderSession {
    pub profile: UserProfile,
    pub api: Arc<dyn MusicApi>,
    pub playback: Arc<dyn PlaybackFactory>,
    pub shape: Shape,
    pub authenticated: bool,
    pub capabilities: Capabilities,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    Default,
    Anonymous,
    Secret,
    Path(Vec<PathBuf>),
    Credentials {
        server: String,
        username: String,
        password: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInProblem {
    Premium,
    /// Apple Music says the signed-in Apple ID has no active subscription.
    Subscription,
    Region,
    Credentials,
    /// The server did not accept the username and password typed for a new sign-in.
    Password,
    Network,
    /// The provider refuses the network the app connects from, as Google does for some VPN
    /// servers. Another network gets through.
    Blocked,
    Cancelled,
    Refused,
}

/// A provider refusing for now because too much was asked of it too quickly. Whoever asked can
/// try again later, and finds this in the error's chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Throttled;

impl std::fmt::Display for Throttled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the provider is refusing for now")
    }
}

impl std::error::Error for Throttled {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignInFailure(pub SignInProblem);

impl std::fmt::Display for SignInFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reason = match self.0 {
            SignInProblem::Premium => "the account has no Spotify Premium",
            SignInProblem::Subscription => "the account has no active Apple Music subscription",
            SignInProblem::Region => "the account is out of its home region",
            SignInProblem::Credentials => "the stored credentials are no longer valid",
            SignInProblem::Password => "the server did not accept that username and password",
            SignInProblem::Network => "the provider could not be reached",
            SignInProblem::Blocked => "the provider refuses requests from this network",
            SignInProblem::Cancelled => "authorization was cancelled in the browser",
            SignInProblem::Refused => "Spotify refused the session",
        };
        write!(f, "{reason}")
    }
}

impl std::error::Error for SignInFailure {}

/// One account or profile a sign-in can go on as. The picked `id` comes back on the prompt's
/// input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountChoice {
    pub id: String,
    pub name: String,
    pub detail: Option<String>,
}

/// What the choices in a `SignInPrompt::Accounts` are, which decides how the picker asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountKind {
    /// Separate accounts that one browser session is signed in to at once.
    Session,
    /// Profiles inside one account, such as the members of a family plan.
    Profile,
    /// Servers one account can use.
    Server,
    /// Libraries one server has.
    Library,
}

/// The accounts a sign-in asks the user to pick from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountChoices {
    pub kind: AccountKind,
    pub accounts: Vec<AccountChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInPrompt {
    Accounts(AccountChoices),
    Code {
        code: String,
        url: String,
    },
    Url(String),
    /// A page the provider's sign-in finishes on, which the app shows in a browser window. The
    /// provider notices the end of the sign-in itself, so nothing is handed back.
    Window(String),
    Secret,
}

pub type PromptSink = Arc<dyn Fn(SignInPrompt) + Send + Sync>;
pub type InputSource = tokio::sync::mpsc::UnboundedReceiver<String>;

/// One page of a listing that arrives in pieces. `total` is how long the whole listing will
/// be, on the pages of a provider that knows before the last one; a page that does not know
/// carries `None`, and the count so far stands in.
pub struct Page<T> {
    pub total: Option<usize>,
    pub items: Vec<T>,
}

/// A listing arriving a page at a time, in order. The channel closes after the last page, or
/// carries the error a page broke on, after which nothing more comes. Dropping it stops the
/// provider fetching.
pub type Pages<T> = tokio::sync::mpsc::Receiver<Result<Page<T>>>;

/// The next ordered rows of a playlist and its header.
pub struct PlaylistPreview {
    pub playlist: Playlist,
    pub tracks: Vec<Track>,
}

/// The independently delivered tracks and albums from a shared collection read.
pub struct SavedCollectionPages {
    pub tracks: Pages<Track>,
    pub albums: Pages<Album>,
}

/// The home feed arriving a lot at a time: every message is the whole feed so far, arranged
/// the way the provider wants it drawn, so each one can replace the last on the page. The
/// channel closes after the last lot, or carries the error one broke on, after which nothing
/// more comes. Dropping it stops the provider fetching.
pub type Feed = tokio::sync::mpsc::Receiver<Result<HomeFeed>>;

/// A home feed that arrived whole, as its one and only message.
pub fn at_once(feed: HomeFeed) -> Feed {
    let (sender, receiver) = tokio::sync::mpsc::channel(1);
    // Room for one message was made above, so this never waits and never fails.
    sender.try_send(Ok(feed)).ok();
    receiver
}

/// A listing that arrived whole, as its one and only page. What a provider that lists in one
/// go answers the paged calls with.
pub fn whole<T: Send + 'static>(items: Vec<T>) -> Pages<T> {
    let (sender, receiver) = tokio::sync::mpsc::channel(1);
    let total = Some(items.len());
    // Room for one page was made above, so this never waits and never fails.
    sender.try_send(Ok(Page { total, items })).ok();
    receiver
}

/// A cookie sign-in the app runs in its own browser window. `url` opens first and `landing` scopes
/// URL-based cookie reads. The user is through once the cookies for `domain` carry one of the
/// `proof` names. The header those cookies make is what `SignInPrompt::Secret` then receives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebSignIn {
    pub url: &'static str,
    pub landing: &'static str,
    pub domain: &'static str,
    pub proof: &'static [&'static str],
    /// A user agent the window presents instead of its default. Some providers' anti-bot
    /// checks reject an agent that does not match the engine behind it (a Firefox string on a
    /// WebKit window); the string must match what the backend's engine would say. Backends
    /// whose default is already engine-consistent may ignore it.
    pub agent: Option<&'static str>,
    /// A style sheet laid over the provider's own pages, for a sign-in form its site lays out
    /// for a wider window than this one. It reaches the pages of `domain` alone, never the
    /// account providers a sign-in passes through.
    pub style: Option<&'static str>,
}

/// One of the libraries a self-hosted server keeps apart, which a stored account can be limited
/// to. It is kept beside the account so a launch can name the choice before the server is asked,
/// and so a library the server no longer lists is still reported by name rather than silently
/// widened back to everything.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Library {
    pub id: i64,
    /// The server's name for it, when it has one.
    #[serde(default)]
    pub name: Option<String>,
}

/// The libraries a self-hosted server offers an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Libraries {
    pub all: Vec<Library>,
    /// Whether the server reads several of them together, so an account can be limited to more
    /// than one. A server that cannot reads only the first library a request names.
    pub several: bool,
}

#[async_trait]
pub trait MusicProvider: Send + Sync {
    fn name(&self) -> &'static str;
    /// The slug this account goes by in settings, caches and downloads. A provider's further
    /// accounts carry a suffix that [`credentials::kind`] strips.
    fn slug(&self) -> &'static str;

    /// Whether the user can keep more than one account of this provider, one per server, and
    /// switch between them.
    fn keeps_several(&self) -> bool {
        false
    }
    /// An empty account slot of the same provider under a slug no account uses yet, for adding
    /// another server. Only a provider that keeps several accounts makes one.
    fn spare(&self) -> Option<Arc<dyn MusicProvider>> {
        None
    }
    /// The further accounts of this provider that have a sign-in kept on disk, each as a provider
    /// of its own, oldest first. Only the provider's first account answers.
    fn siblings(&self) -> Vec<Arc<dyn MusicProvider>> {
        Vec::new()
    }

    /// Whether a stored account can be limited to some libraries of its server. Only such a
    /// provider answers the other library calls.
    fn has_libraries(&self) -> bool {
        false
    }
    /// The libraries the stored account is limited to, empty when it reads the whole server. It
    /// reads what is stored and asks the server nothing.
    fn chosen_libraries(&self) -> Vec<Library> {
        Vec::new()
    }
    /// Every library the stored account's server offers, and whether it reads several at once.
    async fn libraries(&self) -> Result<Libraries> {
        anyhow::bail!("this provider has no libraries")
    }
    /// Keeps the libraries the stored account reads, or the whole server when `libraries` is
    /// empty. It only stores the choice, so a live session applies it once it is rebuilt.
    fn choose_libraries(&self, _libraries: Vec<Library>) -> Result<()> {
        anyhow::bail!("this provider has no libraries")
    }

    /// A factory for the provider's playback engine that can work without sign-in and scan,
    /// so playback can start before the library has loaded. Only for a provider whose tracks
    /// are files.
    fn playback_factory(&self) -> Option<Arc<dyn PlaybackFactory>> {
        None
    }
    /// Reads an arbitrary file on disk as a track, for a provider whose tracks are files. Used
    /// by file-association opens, which may point outside any scanned folder.
    fn track_from_path(&self, _path: &Path) -> Option<Track> {
        None
    }
    fn sign_in_options(&self) -> Vec<SignIn>;
    fn stored(&self) -> bool;
    /// Whether what is stored is an anonymous session rather than an account, so a caller
    /// can tell the two apart. A provider without an anonymous sign-in never says yes.
    fn stored_guest(&self) -> bool {
        false
    }
    /// A short name that tells this account apart from the provider's other accounts without
    /// giving away where its server is: the server's own name, or the username where the server
    /// has none. `None` while nothing is stored.
    fn account_name(&self) -> Option<String> {
        None
    }
    fn location(&self) -> Option<String> {
        None
    }
    /// The host to open a connection to when checking whether the network is back. `None`
    /// where the provider needs no network, which is what keeps a local library from ever
    /// looking for one.
    fn reach(&self) -> Option<String> {
        None
    }
    /// Makes an unauthenticated reachability check using the provider's transport.
    fn network_probe(&self) -> Option<futures::future::BoxFuture<'static, bool>> {
        let host = self.reach()?;
        Some(Box::pin(async move {
            tokio::net::TcpStream::connect((host.as_str(), 443))
                .await
                .is_ok()
        }))
    }
    /// What a status calls this provider after "listening to". A service answers with its own
    /// name; one that is only the user's own files says what the files are instead.
    fn listening_to(&self) -> &'static str {
        self.name()
    }
    /// Whether this provider's tracks need the Widevine module to play. The app fetches the
    /// module once such a provider has an account, and does not go near it otherwise.
    fn protected(&self) -> bool {
        false
    }
    /// Whether this provider can play through Soloist, Spotify's own headless player, on this
    /// computer. The app offers its setup while such a provider is the current one.
    fn soloist(&self) -> bool {
        false
    }
    /// Whether the artwork urls this provider hands out can be given to another service. A path
    /// on disk means nothing elsewhere, and a self-hosted url carries the credentials that fetch
    /// it, so the default is no.
    fn public_art(&self) -> bool {
        false
    }
    /// A playback factory built from the stored sign-in alone, with no network, for a provider
    /// whose downloads play offline. The session starts it when the account cannot be reached,
    /// inside the app's tokio runtime.
    fn offline_playback(&self) -> Option<Arc<dyn PlaybackFactory>> {
        None
    }
    /// What `link` points at when it is one of this provider's own, on its website or in its
    /// app's scheme. It reads the text alone and fetches nothing, so a short link comes back as
    /// `Linked::Short` for the caller to follow and ask again.
    fn link(&self, _link: &str) -> Option<link::Linked> {
        None
    }
    async fn restore(&self) -> Result<Option<ProviderSession>>;
    /// Scans local folders under a reservation made before the worker was scheduled. `depth`
    /// says how much of the last scan to trust, and only a provider that scans files reads it.
    async fn scan(
        &self,
        paths: Vec<PathBuf>,
        _ticket: progress::Ticket,
        _depth: ScanDepth,
    ) -> Result<ProviderSession> {
        let (_sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        self.sign_in(SignIn::Path(paths), Arc::new(|_| {}), receiver)
            .await
    }

    async fn sign_in(
        &self,
        method: SignIn,
        prompt: PromptSink,
        input: InputSource,
    ) -> Result<ProviderSession>;
    fn abandon(&self) {}
    fn sign_out(&self);
    /// How to run `SignIn::Secret` in a browser window. `None` means the provider has no cookie
    /// sign-in, and the app offers no `Secret` option for it.
    fn web_sign_in(&self) -> Option<WebSignIn> {
        None
    }
}

/// Leniently convert an ISO8601 timestamp to unix epoch seconds. Accepts only
/// the date portion, date and time portions, or full date and time with offset.
pub fn iso_8601_to_epoch(value: Option<&str>) -> Option<i64> {
    let value = value?;
    let parser = DateTimeParser::new();
    let timestamp = parser
        .parse_timestamp(value)
        .or_else(|_| {
            parser
                .parse_datetime(value)
                .and_then(|datetime| jiff::tz::TimeZone::UTC.to_timestamp(datetime))
        })
        .or_else(|_| {
            parser
                .parse_date(value)
                .and_then(|date| jiff::tz::TimeZone::UTC.to_timestamp(date.at(0, 0, 0, 0)))
        })
        .ok()?;
    Some(timestamp.as_second())
}

/// Keeps playable songs credited to the artist in their supplied order, collapsing repeat
/// ids and matching titles of similar duration across releases. Remaster labels do not
/// distinguish songs.
pub fn artist_songs(tracks: Vec<Track>, artist_id: &str) -> Vec<Track> {
    let mut kept: HashMap<String, Vec<Duration>> = HashMap::new();
    let mut ids = HashSet::new();
    tracks
        .into_iter()
        .filter(|track| {
            if !track.playable {
                return false;
            }
            let named = track
                .artist_refs
                .iter()
                .filter_map(|artist| artist.id.as_deref());
            named.clone().next().is_none() || named.into_iter().any(|id| id == artist_id)
        })
        .filter(|track| {
            if let Some(id) = &track.id
                && !ids.insert(id.clone())
            {
                return false;
            }
            let lengths = kept.entry(song_title(&track.name)).or_default();
            let repeat = lengths.iter().any(|length| {
                !length.is_zero()
                    && !track.duration.is_zero()
                    && length.abs_diff(track.duration) <= SAME_SONG
            });
            if !repeat {
                lengths.push(track.duration);
            }
            !repeat
        })
        .collect()
}

/// A track title reduced to what tells songs apart: lowercase, without a remaster note in
/// brackets or after a dash, and with its spacing collapsed.
fn song_title(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut rest = match lower.rsplit_once(" - ") {
        Some((head, tail)) if remaster_note(tail) => head,
        _ => lower.as_str(),
    };
    let mut title = String::with_capacity(rest.len());
    while let Some(open) = rest.find(['(', '[']) {
        let close = match rest.as_bytes()[open] {
            b'(' => ')',
            _ => ']',
        };
        let Some(length) = rest[open..].find(close) else {
            break;
        };
        let end = open + length + 1;
        title.push_str(&rest[..open]);
        if !remaster_note(&rest[open + 1..end - 1]) {
            title.push_str(&rest[open..end]);
        }
        rest = &rest[end..];
    }
    title.push_str(rest);
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Recognizes remaster labels without discarding version names such as live or acoustic.
fn remaster_note(note: &str) -> bool {
    note.contains("remaster")
        && note.split_whitespace().all(|word| {
            matches!(
                word,
                "remaster" | "remastered" | "digitally" | "digital" | "version"
            ) || word.chars().all(|character| character.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_8601_to_epoch_parses_correctly() {
        // None and malformed input
        assert_eq!(iso_8601_to_epoch(None), None);
        assert_eq!(iso_8601_to_epoch(Some("")), None);
        assert_eq!(iso_8601_to_epoch(Some("malformed")), None);

        // Basic epoch format
        assert_eq!(iso_8601_to_epoch(Some("1970-01-01")), Some(0));
        assert_eq!(iso_8601_to_epoch(Some("1970-01-01T00:00:00")), Some(0));
        assert_eq!(iso_8601_to_epoch(Some("1970-01-01T00:00:00Z")), Some(0));
        assert_eq!(
            iso_8601_to_epoch(Some("1970-01-01T00:00:00+00:00")),
            Some(0)
        );

        // A specific date with/without time/offset
        let date = jiff::civil::date(2021, 3, 20);
        let midnight = jiff::tz::TimeZone::UTC
            .to_timestamp(date.at(0, 0, 0, 0))
            .unwrap()
            .as_second();
        let afternoon = jiff::tz::TimeZone::UTC
            .to_timestamp(date.at(13, 45, 7, 0))
            .unwrap()
            .as_second();
        assert_eq!(iso_8601_to_epoch(Some("2021-03-20")), Some(midnight));
        assert_eq!(
            iso_8601_to_epoch(Some("2021-03-20T13:45:07")),
            Some(afternoon)
        );
        assert_eq!(
            iso_8601_to_epoch(Some("2021-03-20T13:45:07.123456")),
            Some(afternoon)
        );
        assert_eq!(
            iso_8601_to_epoch(Some("2021-03-20T13:45:07Z")),
            Some(afternoon)
        );
        assert_eq!(
            iso_8601_to_epoch(Some("2021-03-20T13:45:07+00:00")),
            Some(afternoon)
        );
        assert_eq!(
            iso_8601_to_epoch(Some("2021-03-20T10:45:07-03:00")),
            Some(afternoon)
        );
    }
}
