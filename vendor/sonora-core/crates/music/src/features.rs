//! What a provider can do beyond listing and playing. A signed-in provider hands its features
//! over in [`Features`], so a control it has no answer for is never put in front of the
//! listener, and a feature it lacks cannot be called at all.
//!
//! A feature is either a trait the app calls through, such as [`SmartPlaylists`], or a plain
//! fact it only reads, such as [`Qualities`]. Every one of them implements [`Feature`], which is
//! also the list of what a provider can offer.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use jiff::civil::Date;

use crate::{
    Arrival, ArtistCatalogue, Circle, Comment, Contributor, Filed, Follower, GenreDetail,
    ImportedPlaylist, Isrc, ItemId, MediaKind, MusicApi, Offer, OutlineEntry, Pages, PinOutcome,
    PinTarget, PinTargetKind, RadioSeed, RadioStation, RuleVocabulary, SkipSegment, SmartPlaylist,
    SmartPlaylistUpdate, SmartRules, Station, StationDraft, Track, TrackId, TrackTags, UserDetail,
};

/// A type that can sit in [`Features`]. Only the feature traits and facts of this module
/// implement it, so handing a provider's client over without naming the trait it is offered
/// through does not compile.
pub trait Feature: Send + Sync + 'static {}

/// The features of one signed-in provider, keyed by type. The set is fixed when the provider
/// signs in, and an empty one means nothing beyond listing and playing.
#[derive(Clone, Default)]
pub struct Features(HashMap<TypeId, Arc<dyn Any + Send + Sync>>);

impl Features {
    /// Offers `feature` under `T`, which a trait object has to name, as in
    /// `.with::<dyn SmartPlaylists>(client.clone())`.
    pub fn with<T: Feature + ?Sized>(mut self, feature: Arc<T>) -> Self {
        self.0.insert(TypeId::of::<T>(), Arc::new(feature));
        self
    }

    /// Offers a fact such as [`PlainDownloads`] or [`Qualities`].
    pub fn fact<T: Feature>(self, fact: T) -> Self {
        self.with(Arc::new(fact))
    }

    /// Offers `feature` under `T` when `on`, for a feature the provider learns about at sign-in.
    pub fn with_if<T: Feature + ?Sized>(self, on: bool, feature: impl FnOnce() -> Arc<T>) -> Self {
        match on {
            true => self.with(feature()),
            false => self,
        }
    }

    /// The feature offered under `T`, or `None` when the provider does not have it.
    pub fn get<T: Feature + ?Sized>(&self) -> Option<Arc<T>> {
        self.0
            .get(&TypeId::of::<T>())?
            .downcast_ref::<Arc<T>>()
            .cloned()
    }

    pub fn has<T: Feature + ?Sized>(&self) -> bool {
        self.0.contains_key(&TypeId::of::<T>())
    }
}

/// A track can seed a station, which is what fills the queue behind it.
#[async_trait]
pub trait Radio: Send + Sync {
    /// The station seeded by `track_id`, from its start or from `from`, a continuation an
    /// earlier call answered with. The continuation that comes back fetches the next stretch,
    /// and `None` means the provider has no more. A provider that serves a station in one go
    /// ignores `from` and answers `None`, which it is then never handed.
    async fn track_radio(
        &self,
        track_id: &str,
        from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)>;
}

/// The provider builds a radio from a whole collection itself. Any other collection's radio is
/// blended from the track radios of a few of its songs, so this only picks the better source.
#[async_trait]
pub trait CollectionRadio: Send + Sync {
    /// The collections this provider builds a radio from.
    fn seeds(&self) -> &'static [RadioSeed];

    /// The radio of the `seed` collection `id`, paged the way [`Radio::track_radio`] is.
    async fn collection_radio(
        &self,
        seed: RadioSeed,
        id: &str,
        from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)>;
}

/// The provider recommends songs to mix into a shuffled playlist itself, as Spotify's smart
/// shuffle does. Any other playlist gets them from its radio, so this only picks the better
/// source.
#[async_trait]
pub trait SmartShuffle: Send + Sync {
    /// Songs that go with the playlist `playlist_id` and are not in it, or none when the
    /// provider has nothing to recommend.
    async fn recommendations(&self, playlist_id: &str) -> Result<Vec<Track>>;
}

/// The provider plays stations of its own, which never end, as Apple Music does. A station goes
/// on stretch by stretch for as long as it is listened to.
#[async_trait]
pub trait Stations: Send + Sync {
    /// The station `station_id` names, as a link to it is opened.
    async fn station(&self, station_id: &str) -> Result<Station>;

    /// The link that shares `station_id`, or `None` for a station nobody else can open.
    fn share_url(&self, station_id: &str) -> Option<String>;

    /// The next stretch of `station_id`, from its start or from `from`, a continuation an
    /// earlier call answered with. A station with no continuation has nothing more to play.
    async fn stretch(
        &self,
        station_id: &str,
        from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)>;
}

/// The provider lists new releases from the listener's followed artists.
#[async_trait]
pub trait NewReleases: Send + Sync {
    /// The releases of several followed artists from `since` onwards, one answer per id in
    /// order, each flagged when older releases were left unread. Appearances are read only when
    /// `appearances` asks for them. An answer may still hold releases older than `since`.
    async fn releases_since(
        &self,
        artist_ids: &[String],
        since: Date,
        appearances: bool,
    ) -> Result<Vec<Result<(ArtistCatalogue, bool)>>>;
}

/// The provider's editors keep a page of what is new: their picks, then shelves of fresh
/// releases and updated playlists. It is what Editors' Picks opens.
#[async_trait]
pub trait EditorsPicks: Send + Sync {
    /// The page as it stands now. Its name is left empty, since the app names the page itself.
    async fn editors_picks(&self) -> Result<GenreDetail>;
}

/// The provider shows a shelf of its home feed in full on a page of its own. Such a shelf names
/// that page in [`crate::GenreSection::more`], as a [`crate::SectionLink::Shelf`].
#[async_trait]
pub trait ShelfPages: Send + Sync {
    /// Everything the home shelf with the provider's id `shelf` holds, named the way the shelf
    /// is. The id is whatever the home feed last gave, and a provider may stop knowing it.
    async fn shelf_page(&self, shelf: &str) -> Result<GenreDetail>;
}

/// The provider keeps sidebar pins of its own. Without it a pin lives in Sonora's settings alone.
#[async_trait]
pub trait Pins: Send + Sync {
    /// Changes the provider's own pin for the item of `kind` with the provider's `id`, listed by
    /// `pin_targets` or not. An item the provider cannot pin answers `PinOutcome::Outside`, so
    /// Sonora keeps the pin itself.
    async fn set_pinned(&self, kind: PinTargetKind, id: &str, pinned: bool) -> Result<PinOutcome>;

    /// What the provider can pin, each saying whether it is pinned now. A provider may list
    /// only its pinned items.
    async fn pin_targets(&self) -> Result<Vec<PinTarget>>;

    /// Whether the provider can pin the item of `kind` with the provider's `id`, so Sonora keeps
    /// any other pin to itself without asking.
    fn pins(&self, kind: PinTargetKind, id: &str) -> bool;
}

/// The listener can give an owned playlist a cover of their own and take it off again.
#[async_trait]
pub trait PlaylistCovers: Send + Sync {
    /// Replaces a playlist's cover with `image`, the bytes of a picture in any format
    /// [`crate::cover::square_jpeg`] reads, or puts the provider's own cover back when it is
    /// `None`, and renames the playlist too when `name` is given. Answers the cover the playlist
    /// shows afterwards, which [`current_cover`] reads back for a provider whose write does not
    /// name it.
    async fn edit_playlist_appearance(
        &self,
        playlist_id: &str,
        name: Option<&str>,
        image: Option<&[u8]>,
    ) -> Result<Option<String>>;
}

/// The cover `playlist_id` shows now, read back from the provider, for a [`PlaylistCovers`]
/// implementation whose write does not answer with it.
pub async fn current_cover<A: MusicApi + ?Sized>(api: &A, playlist_id: &str) -> Option<String> {
    api.playlist(playlist_id)
        .await
        .ok()
        .and_then(|detail| detail.playlist.cover)
}

/// The listener can move tracks within an owned playlist, and the provider keeps the order.
#[async_trait]
pub trait PlaylistOrder: Send + Sync {
    /// Puts the playlist's tracks in the order `wanted`. `seen` is the id of every track the
    /// listener saw before they moved any, in order, and a provider whose listing is no longer
    /// exactly that refuses rather than land a track somewhere the listener did not drop it.
    async fn reorder_playlist(
        &self,
        playlist_id: &str,
        seen: &[String],
        wanted: &[String],
    ) -> Result<()>;
}

/// A playlist can be made public or private.
#[async_trait]
pub trait PlaylistVisibility: Send + Sync {
    async fn set_playlist_public(&self, playlist_id: &str, public: bool) -> Result<()>;
}

/// The listener files playlists into folders, which may nest, as on Spotify.
#[async_trait]
pub trait PlaylistFolders: Send + Sync {
    /// The library's folders and playlists as ids, in the provider's order. A playlist the
    /// library lists but this leaves out sits at the top level.
    async fn playlist_outline(&self) -> Result<Vec<OutlineEntry>>;
}

/// The listener makes, renames and deletes playlist folders and moves playlists and folders
/// between them. Every change is made on the account at once.
#[async_trait]
pub trait FolderEdits: Send + Sync {
    /// Makes an empty folder called `name` inside `parent`, or at the top level, and answers
    /// its id.
    async fn create_folder(&self, name: &str, parent: Option<&ItemId>) -> Result<ItemId>;

    async fn rename_folder(&self, folder: &ItemId, name: &str) -> Result<()>;

    /// Deletes `folder`. A provider may delete whatever still sits inside along with it, so the
    /// caller moves that out first.
    async fn delete_folder(&self, folder: &ItemId) -> Result<()>;

    /// Moves `entry` to the end of `folder`, or to the top level when `folder` is `None`. A
    /// folder never moves into itself or a folder inside it, which the caller rules out.
    async fn move_to_folder(&self, entry: &Filed, folder: Option<&ItemId>) -> Result<()>;

    /// Whether `entry` can go into a folder at all. Most can, but a provider may list things
    /// beside its playlists that it never files, such as a Tidal mix.
    fn files(&self, entry: &Filed) -> bool {
        let _ = entry;
        true
    }
}

/// The listener can create a smart playlist and change an owned one's rules.
#[async_trait]
pub trait SmartPlaylists: Send + Sync {
    /// Reads one playlist's smart rules and edit bookkeeping.
    async fn smart_playlist(&self, playlist_id: &str) -> Result<SmartPlaylist>;

    /// Creates a smart playlist called `name` from `rules` and answers its id.
    async fn create_smart_playlist(&self, name: &str, rules: &SmartRules) -> Result<String>;

    /// Writes the fields `update` names and answers how the playlist reads after the write.
    /// Fields the update leaves as `None` keep their values.
    async fn update_smart_playlist(
        &self,
        playlist_id: &str,
        update: SmartPlaylistUpdate,
    ) -> Result<SmartPlaylist>;

    /// The fields and operators the provider's rules take.
    fn vocabulary(&self) -> RuleVocabulary {
        RuleVocabulary::NAVIDROME
    }
}

/// The account keeps internet radio stations on its server. Stations of Sonora's own play with
/// any provider, so this only says where new ones go.
#[async_trait]
pub trait RadioStations: Send + Sync {
    async fn radio_stations(&self) -> Result<Vec<RadioStation>>;
    async fn add_radio_station(&self, draft: &StationDraft) -> Result<()>;

    /// Replaces the name, address and website of the station `id`.
    async fn edit_radio_station(&self, id: &str, draft: &StationDraft) -> Result<()>;
    async fn remove_radio_station(&self, id: &str) -> Result<()>;
}

/// The server makes a public link to an item on request. Callers ask only when
/// `MusicApi::share_url` has no link.
#[async_trait]
pub trait ServerShares: Send + Sync {
    /// A public link to `id`, reusing one the server already made for the same item.
    async fn server_share(&self, kind: MediaKind, id: &str) -> Result<String>;
}

/// The listener's library is apart from their favorites, and tracks and albums are put into it
/// and taken out, as on Apple Music. An artist is never added, since a library artist is one
/// whose music is there.
#[async_trait]
pub trait EditableLibrary: Send + Sync {
    async fn set_in_library(&self, kind: MediaKind, id: &str, present: bool) -> Result<()>;
}

/// The provider's tracks are files whose tags the listener can read and rewrite.
#[async_trait]
pub trait TagEditing: Send + Sync {
    async fn track_tags(&self, track_id: &str) -> Result<TrackTags>;
    /// Writes `tags` into the track's file. With `keep_dates` every file the edit rewrites keeps
    /// the modification time it had, so a library sorted by date added holds its order.
    async fn set_track_tags(&self, track_id: &str, tags: TrackTags, keep_dates: bool)
    -> Result<()>;
}

/// The provider's tracks are files the listener can delete from disk.
#[async_trait]
pub trait FileDeletion: Send + Sync {
    async fn delete_track_file(&self, track_id: &str) -> Result<()>;
}

/// Playlists can be read from and written to M3U files.
#[async_trait]
pub trait PlaylistFiles: Send + Sync {
    /// Reads the M3U or M3U8 playlist at `path`, or gathers the folder at `path` with every
    /// folder inside it, into a new playlist named after what was picked. A file the library
    /// does not hold is left out and counted.
    async fn import_playlist(&self, path: &Path) -> Result<ImportedPlaylist>;

    /// Writes a playlist to `path` as M3U8.
    async fn export_playlist(&self, playlist_id: &str, path: &Path) -> Result<()>;
}

/// The provider knows sections of a track that are not music, such as a sponsor read in a
/// video, so playback can skip them.
#[async_trait]
pub trait SkipSegments: Send + Sync {
    /// The sections to skip in `track_id`, a provider id of this provider's.
    async fn skip_segments(&self, track_id: &str) -> Result<Vec<SkipSegment>>;
}

/// The service marks songs made by AI, so the queue can leave them out when the listener asks
/// for that.
#[async_trait]
pub trait AiMarks: Send + Sync {
    /// The ids of those `tracks` the service marks as made by AI. Every track is this
    /// provider's. A track the service says nothing about counts as made by people.
    async fn made_by_ai(&self, tracks: &[Track]) -> Result<Vec<TrackId>>;
}

/// The provider finds its songs by ISRC, which matches a song shared from another service
/// more surely than a search by its name.
#[async_trait]
pub trait IsrcLookup: Send + Sync {
    /// Every song of this provider that carries `isrc`. Several releases often share one, such as
    /// the single, the album and a compilation, so the caller picks among them. A code the
    /// provider does not know answers with none rather than an error.
    async fn by_isrc(&self, isrc: &Isrc) -> Result<Vec<Track>>;
}

/// Listeners leave comments on tracks, some at a moment of the track.
#[async_trait]
pub trait Comments: Send + Sync {
    /// The comments on `track` a page at a time, in the order the provider ranks them, a reply
    /// after the comment it answers where replies are listed among them. The track is the one
    /// the provider listed, so its artists tell whose likes and comments stand out.
    async fn comments(&self, track: &Track) -> Result<Pages<Comment>>;

    /// The comments the provider's own player pins along `track`, read at once, which the
    /// panel pops up as playback passes them. `None` where the provider keeps no such listing
    /// apart, and the timed comments of `comments` stand in as they are read.
    async fn timed_comments(&self, _track: &Track) -> Result<Option<Vec<Comment>>> {
        Ok(None)
    }

    /// The replies to a comment a page at a time, oldest first. `thread` is the comment's own,
    /// which only a provider that keeps replies apart from the comments hands out.
    async fn comment_replies(&self, _track_id: &str, _thread: &str) -> Result<Pages<Comment>> {
        anyhow::bail!("this provider lists replies among the comments")
    }
}

/// The listener can like a comment on a track, or take the like back.
#[async_trait]
pub trait CommentLikes: Send + Sync {
    async fn set_comment_liked(&self, track_id: &str, comment_id: &str, liked: bool) -> Result<()>;
}

/// The listener can leave a comment on a track, reply to one, and delete their own.
#[async_trait]
pub trait CommentWriting: Send + Sync {
    /// Leaves `body` on a track at `at`, or as a reply to `reply_to` at its moment, and answers
    /// the comment as the track now lists it.
    async fn post_comment(
        &self,
        track_id: &str,
        body: &str,
        at: Duration,
        reply_to: Option<&Comment>,
    ) -> Result<Comment>;

    /// Deletes a comment the listener wrote on a track.
    async fn delete_comment(&self, track_id: &str, comment_id: &str) -> Result<()>;
}

/// The listener can repost a track to their followers.
#[async_trait]
pub trait Reposts: Send + Sync {
    /// The ids of every track the listener reposted.
    async fn reposted_tracks(&self) -> Result<Vec<String>>;

    /// Reposts a track, or takes the repost back.
    async fn set_reposted(&self, track_id: &str, reposted: bool) -> Result<()>;
}

/// Accounts have a page of their own, the listener's and anyone else's. Without it a name the
/// provider shows, such as a playlist's owner, opens nothing.
#[async_trait]
pub trait Profiles: Send + Sync {
    /// The page of `user_id`. A shelf that cannot be read is logged and left out, so only an
    /// account that cannot be read at all is an error.
    async fn user(&self, user_id: &str) -> Result<UserDetail>;

    /// The name and picture of `user_id` alone. A provider whose page takes several requests
    /// answers this with one.
    async fn account(&self, user_id: &str) -> Result<Contributor> {
        Ok(self.user(user_id).await?.who)
    }

    /// The artist page that stands for `user_id` where only music can be opened, as in a search
    /// or the queue. A provider whose accounts are never artists leaves the default.
    async fn artist_page(&self, _user_id: &str) -> Result<Option<ItemId>> {
        Ok(None)
    }
}

/// The accounts that follow an account, and those it follows, can be listed.
#[async_trait]
pub trait Circles: Send + Sync {
    /// The accounts on the `circle` side of `user_id` a page at a time, in the provider's order.
    async fn circle(&self, user_id: &str, circle: Circle) -> Result<Pages<Follower>>;
}

/// The listener can follow another account, or stop following it.
#[async_trait]
pub trait AccountFollows: Send + Sync {
    async fn set_user_followed(&self, user_id: &str, followed: bool) -> Result<()>;
}

/// The provider draws how loud a track is along its length, as SoundCloud does under its
/// player.
#[async_trait]
pub trait Waveforms: Send + Sync {
    /// How loud the track is at evenly spaced moments from its start to its end, each from 0
    /// to 1. `None` for a track the provider drew no waveform for.
    async fn waveform(&self, track_id: &str) -> Result<Option<Vec<f32>>>;
}

/// A song's own page learns more about it than [`MusicApi::track`] does, as YouTube Music
/// names each artist and the album only in the song's watch panel.
#[async_trait]
pub trait SongPages: Send + Sync {
    /// The track `track_id` as its page shows it. It costs more than [`MusicApi::track`], so
    /// only the song page asks.
    async fn song_track(&self, track_id: &str) -> Result<Track>;
}

/// Tracks carry a play count worth a column of its own.
pub struct Playcounts;

/// The server converts tracks on request, as [`crate::Transcode`] asks.
pub struct Transcodes;

/// Played tracks can be kept in the [`crate::vault`], so playing one again downloads nothing.
pub struct Keeps;

/// Tracks can be downloaded. Whether a download then plays with no network is up to the
/// player, through [`crate::Player::plays_offline`].
pub struct Downloads;

/// Downloads are kept as plain audio files another player opens, in a folder the listener can
/// open. Only a service whose bytes carry no protection of their own does this.
pub struct PlainDownloads;

/// The stream levels the service serves, best first. Without it there is nothing to choose
/// between, so the setting stays hidden.
pub struct Qualities(pub &'static [Offer]);

/// The initial interval between starting downloads, adjusted according to provider responses.
/// A nonzero interval limits downloads to one at a time.
pub struct DownloadGap(pub Duration);

/// The library's Songs page comes in the order its songs were added but carries no date for
/// each, and this says which end is newest. The page then sorts by Date added through that
/// order and shows no Date added column.
pub struct SongArrival(pub Arrival);

/// The same as [`SongArrival`], for the songs of a playlist the listener owns. Anyone else's
/// playlist keeps the order its curator gave it.
pub struct PlaylistArrival(pub Arrival);

/// The provider is a public streaming service, so a scrobbled listen can name the service and
/// link to the track's page. A library of the listener's own, on disk or on their own server,
/// leaves it out, since ListenBrainz asks that such a listen name no service.
pub struct PublicService {
    /// The service's canonical domain, the way ListenBrainz names services, such as
    /// `spotify.com`.
    pub domain: &'static str,
    /// Which of the service's own ids a listen carries beside the track's page.
    pub ids: ServiceIds,
}

/// The ids of a [`PublicService`] that ListenBrainz keeps apart from the page of a listen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceIds {
    /// Only the page.
    Page,
    /// Spotify's links to the track, its album and its artists.
    Spotify,
    /// The YouTube video id, which is the track's own id.
    YouTube,
}

/// A playlist's own cover can be replaced but never taken off, so the editor offers no way to
/// remove it. Only meaningful beside [`PlaylistCovers`].
pub struct FixedCovers;

/// The width and height the provider's artist banners share, whose shape the artist page keeps
/// when it draws one. A provider without it has banners of [`BannerShape::USUAL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BannerShape(pub u32, pub u32);

impl BannerShape {
    /// The shape of Spotify's banners, which the artist page is laid out for.
    pub const USUAL: Self = Self(2660, 1140);

    /// How many times wider than tall the banners are.
    pub fn aspect(self) -> f32 {
        self.0 as f32 / self.1.max(1) as f32
    }
}

/// Artists can carry a biography, so artist and song pages show an About the artist card. A
/// provider without it, such as a folder of local files, has nothing to put on that card.
pub struct ArtistBios;

/// A track's title opens the track's own page rather than its album's, since the provider's
/// tracks mostly stand on their own and the album a track names is at best one it was later
/// put on, as with uploads to SoundCloud.
pub struct TrackOpensDetails;

impl Feature for dyn Radio {}
impl Feature for dyn CollectionRadio {}
impl Feature for dyn SmartShuffle {}
impl Feature for dyn NewReleases {}
impl Feature for dyn Stations {}
impl Feature for dyn EditorsPicks {}
impl Feature for dyn ShelfPages {}
impl Feature for dyn Pins {}
impl Feature for dyn PlaylistCovers {}
impl Feature for dyn PlaylistOrder {}
impl Feature for dyn PlaylistVisibility {}
impl Feature for dyn PlaylistFolders {}
impl Feature for dyn FolderEdits {}
impl Feature for dyn SmartPlaylists {}
impl Feature for dyn RadioStations {}
impl Feature for dyn ServerShares {}
impl Feature for dyn EditableLibrary {}
impl Feature for dyn TagEditing {}
impl Feature for dyn FileDeletion {}
impl Feature for dyn PlaylistFiles {}
impl Feature for dyn SkipSegments {}
impl Feature for dyn AiMarks {}
impl Feature for dyn IsrcLookup {}
impl Feature for dyn Comments {}
impl Feature for dyn CommentLikes {}
impl Feature for dyn CommentWriting {}
impl Feature for dyn Reposts {}
impl Feature for dyn Waveforms {}
impl Feature for dyn Profiles {}
impl Feature for dyn Circles {}
impl Feature for dyn AccountFollows {}
impl Feature for dyn SongPages {}
impl Feature for Playcounts {}
impl Feature for Transcodes {}
impl Feature for Keeps {}
impl Feature for Downloads {}
impl Feature for PlainDownloads {}
impl Feature for Qualities {}
impl Feature for DownloadGap {}
impl Feature for SongArrival {}
impl Feature for PlaylistArrival {}
impl Feature for PublicService {}
impl Feature for FixedCovers {}
impl Feature for BannerShape {}
impl Feature for TrackOpensDetails {}
impl Feature for ArtistBios {}
