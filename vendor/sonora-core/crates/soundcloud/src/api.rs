//! The app's view of a SoundCloud account: `MusicApi` over api-v2.
//!
//! Tracks, users and playlists go by their numeric ids. The playlists SoundCloud makes itself,
//! its stations, mixes and genre charts, go by their whole urn (`soundcloud:system-playlists:…`),
//! which is what api-v2 names them by too. An album is a playlist that says it is a release, so
//! albums and playlists share their ids, and an album is saved by liking it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::{StreamExt as _, TryStreamExt as _};
use jiff::civil::Date;
use music::cover::{self, CoverLimits};
use music::editions;
use music::features::{
    CollectionRadio, CommentLikes, CommentWriting, Comments, NewReleases, PlaylistCovers,
    PlaylistOrder, PlaylistVisibility, Radio, Reposts, ServerShares, Waveforms,
};
use music::{
    Album, AlbumCatalogue, AlbumDetail, Artist, ArtistCatalogue, ArtistProfile, Comment,
    Contributor, CoverSize, Credit, Engagement, Fans, Feed, Found, Genre, GenreDetail, GenreItem,
    GenreSection, HomeFeed, ItemId, MediaKind, Mixed, MusicApi, Page, Pages, PlayedFrom, Playlist,
    PlaylistDetail, Plays, RadioSeed, ReleaseDate, SUGGESTIONS, SavedArtist, SearchPart, Track,
    TrackId, TrackNotes, UserProfile, order,
};
use reqwest::Method;
use serde_json::{Value, json};

use crate::auth;
use crate::client::{PAGES, SoundCloudClient, next_href};
use crate::wire::{self, SYSTEM};

/// How many ids one `tracks?ids=` batch takes, the most api-v2 answers at once.
const BATCH: usize = 50;

/// How many requests a fan-out keeps in flight at once.
pub(crate) const FAN: usize = 4;

/// How many rows a search asks for of each kind.
const SEARCH: &str = "50";

/// How many rows the search across every kind asks for while a query is typed. SoundCloud mixes
/// them: mostly songs, with the few artists, albums and playlists that fit best.
const SUGGESTED: &str = "20";

/// How many related tracks one stretch of a radio asks for.
const RADIO: &str = "50";

/// How many plays one page of the history reads. The history takes a far larger page than other
/// listings, so for most listeners one read holds all that SoundCloud keeps.
const HISTORY: &str = "500";
/// How many of an artist's uploads one page of their singles reads.
const SINGLES: &str = "50";
/// How many of the sets holding a track are read to find the release it came out on.
const TRACK_SETS: &str = "20";
/// How many of the listener's reposts one page of their ids lists, as the web player asks.
const REPOST_IDS: &str = "200";

/// How many popular tracks an artist page opens with.
const TOP: usize = 10;

/// How many releases an artist page opens with, before its catalogue reads the rest.
const RELEASES: &str = "24";

/// How many of an artist's sets the shelves of an album page are picked from, the most one request
/// answers.
const BESIDE: usize = 200;

/// How many playlists a genre page lists beside the genre's chart.
const GENRE_PLAYLISTS: &str = "20";

/// How many shelves home asks SoundCloud for.
const SHELVES: &str = "20";

/// How many tracks quick picks hold.
const QUICK_PICKS: usize = 20;

/// The home selection of what the listener played lately, ahead of their user id.
const RECENT: &str = "soundcloud:selections:recently-played";

/// The home selection of genre charts, which browse lists as the genres.
const GENRES: &str = "soundcloud:selections:trending-by-genre";

/// The home selection of the mixes SoundCloud makes for the listener. The first fills quick
/// picks when no selection lists tracks of its own.
const MIXES: &str = "soundcloud:selections:your-moods";

/// The end of the urn of the chart that spans every genre, which a genre filter cannot narrow.
const ALL_GENRES: &str = ":all-genres";

/// What the urn of an artist's station starts with, ahead of the artist's user id.
const ARTIST_STATION: &str = "soundcloud:system-playlists:artist-stations:";

/// What the urn of a playlist starts with, ahead of its id.
const PLAYLIST_URN: &str = "soundcloud:playlists:";

/// What the urn of a track starts with, ahead of its id.
const TRACK_URN: &str = "soundcloud:tracks:";

/// How a new playlist is shared. SoundCloud announces a public one to the listener's
/// followers, so one made here starts private, and the listener makes it public on purpose.
const NEW_SHARING: &str = "private";

/// What a playlist cover is sent as.
const COVER_LIMITS: CoverLimits = CoverLimits {
    side: 1000,
    bytes: 1024 * 1024,
};

/// The version the web player signs a follow with, which leads the signature.
const FOLLOW_VERSION: &str = "1";

/// The key the web player signs a follow with.
const FOLLOW_KEY: &str = "5Dpr3ubBw8LFtbvQcd4Hx6hU";

/// Where the follow signature's hash starts.
const FOLLOW_SEED: u32 = 7_996_111;

/// What an artist's sets hold, so an upload of theirs that is one of those songs again stays
/// out of their singles.
struct Shelf {
    /// The ids of every track a set holds.
    ids: HashSet<String>,
    /// The sets' titles, plain.
    titles: HashSet<String>,
    /// The tracks a set lists by no more than their id.
    stubs: Vec<String>,
    /// The plain titles of every song a set holds, read once an upload that names no release
    /// of its own needs them.
    songs: Option<HashSet<String>>,
    /// The plain titles of the songs a set lists in full.
    named: HashSet<String>,
}

impl Shelf {
    fn of(sets: &[Value]) -> Self {
        let tracks = || sets.iter().flat_map(|set| wire::rows(&set["tracks"]));
        Self {
            ids: tracks()
                .filter_map(|track| wire::id(&track["id"]))
                .collect(),
            titles: sets
                .iter()
                .filter_map(|set| wire::text(set, "title"))
                .map(wire::plain)
                .collect(),
            stubs: tracks()
                .filter(|track| wire::stub(track))
                .filter_map(|track| wire::id(&track["id"]))
                .collect(),
            songs: None,
            named: tracks()
                .filter_map(|track| wire::text(track, "title"))
                .map(wire::plain)
                .collect(),
        }
    }

    /// Takes the songs a set lists by id alone, read in full.
    fn fill<'a>(&mut self, read: impl Iterator<Item = &'a Track>) {
        let mut songs = std::mem::take(&mut self.named);
        songs.extend(read.map(|track| wire::plain(&track.name)));
        self.songs = Some(songs);
    }

    /// Whether the upload `row` names no release, so only its title tells whether a set holds
    /// it. One a set holds by its id needs nothing more.
    fn unnamed(&self, row: &Value) -> bool {
        wire::album_title(row).is_none()
            && wire::id(&row["id"]).is_some_and(|id| !self.ids.contains(&id))
    }

    /// Whether the upload `row` is a song a set holds: the very track, or one uploaded again
    /// that names a set's title as its release, or, naming none, has a set's song's title. An
    /// old upload's note in brackets after its title does not tell it apart.
    fn holds(&self, row: &Value) -> bool {
        if wire::id(&row["id"]).is_some_and(|id| self.ids.contains(&id)) {
            return true;
        }
        if let Some(album) = wire::album_title(row) {
            return self.titles.contains(&wire::plain(album));
        }
        let title = wire::text(row, "title").unwrap_or_default();
        self.songs.as_ref().is_some_and(|songs| {
            songs.contains(&wire::plain(title)) || songs.contains(&wire::plain(wire::bare(title)))
        })
    }
}

#[async_trait]
impl MusicApi for SoundCloudClient {
    fn alive(&self) -> bool {
        SoundCloudClient::alive(self)
    }

    fn cover_at(&self, cover: &str, size: CoverSize) -> Option<String> {
        let size = match size {
            CoverSize::Large => wire::LARGE,
            CoverSize::Full => wire::ORIGINAL,
        };
        wire::sized(cover, size)
    }

    fn cover_original(&self, cover: &str) -> Option<String> {
        wire::sized(cover, wire::ORIGINAL)
    }

    /// SoundCloud's pages go by permalink, which only the item itself names, so links come from
    /// `server_share`.
    fn share_url(&self, _kind: MediaKind, _id: &str) -> Option<String> {
        None
    }

    /// An artist is three requests and an album two to four, about what the site itself asks for
    /// as the page opens. A playlist asks once more for every fifty of its rows, up to eleven
    /// requests a page, and DataDome answers a burst with a captcha.
    fn reads_ahead(&self, kind: MediaKind) -> bool {
        kind != MediaKind::Playlist
    }

    async fn profile(&self) -> Result<UserProfile> {
        Ok(wire::profile(&self.get("me", &[]).await?))
    }

    /// The writers SoundCloud's release metadata names. The song page puts the track's own
    /// artists before them.
    async fn credits(&self, track_id: &str) -> Result<Vec<Credit>> {
        let track = self
            .get(&format!("tracks/{}", numeric(track_id)?), &[])
            .await
            .context("cannot load the track's credits")?;
        Ok(wire::writers(&track))
    }

    async fn engagement(&self, track_id: &str) -> Result<Engagement> {
        let track = self
            .get(&format!("tracks/{}", numeric(track_id)?), &[])
            .await
            .context("cannot load the track's counts")?;
        Ok(wire::engagement(&track))
    }

    async fn track_notes(&self, track_id: &str) -> Result<TrackNotes> {
        let track = self
            .get(&format!("tracks/{}", numeric(track_id)?), &[])
            .await
            .context("cannot load the track's page")?;
        Ok(TrackNotes {
            engagement: wire::engagement(&track),
            description: wire::description(&track),
            label: wire::label(&track),
        })
    }

    async fn fans(&self, track_id: &str) -> Result<Option<Fans>> {
        self.top_fans(numeric(track_id)?)
            .await
            .context("cannot load the track's fans")
    }

    async fn followed_likers(&self, track_id: &str) -> Result<Vec<Contributor>> {
        self.followed_likers(numeric(track_id)?)
            .await
            .context("cannot load who liked the track")
    }

    async fn artist(&self, artist_id: &str) -> Result<Artist> {
        let id = numeric(artist_id)?;
        let (profile, popular, released) = (
            format!("users/{id}"),
            format!("users/{id}/toptracks"),
            format!("users/{id}/albums"),
        );
        let (user, top, sets) = futures::try_join!(
            self.get(&profile, &[]),
            self.get(&popular, &[]),
            self.get(&released, &[("limit", RELEASES)]),
        )
        .context("cannot load the artist")?;
        let mut top_tracks: Vec<Track> = tracks(&top);
        if top_tracks.is_empty() {
            // a user nobody has played yet has no top tracks, so their latest stand in
            let limit = TOP.to_string();
            let latest = self
                .get(&format!("users/{id}/tracks"), &[("limit", limit.as_str())])
                .await
                .context("cannot load the artist's tracks")?;
            top_tracks = tracks(&latest);
        }
        top_tracks.truncate(TOP);
        let profile = wire::artist_profile(&user);
        Ok(Artist {
            name: profile.name,
            cover_large: profile.cover_large,
            banner: wire::banner(&user),
            biography: profile.biography,
            monthly_listeners: None,
            followers: user["followers_count"].as_u64(),
            top_tracks,
            albums: music::newest_first(releases(wire::rows(&sets))),
            upcoming_release: None,
        })
    }

    async fn artist_catalogue(&self, artist_id: &str, _known: &[Track]) -> Result<ArtistCatalogue> {
        let id = numeric(artist_id)?;
        let me = self.user();
        let (sets, lists) = (
            format!("users/{id}/albums"),
            format!("users/{id}/playlists_without_albums"),
        );
        let (sets, playlists) = futures::try_join!(
            self.all(&sets, &[], |page| wire::rows(page).to_vec()),
            self.all(&lists, &[], |page| {
                wire::rows(page)
                    .iter()
                    .filter_map(|set| wire::playlist(set, me))
                    .collect()
            }),
        )
        .context("cannot load the artist's releases")?;
        Ok(ArtistCatalogue {
            albums: music::newest_first(releases(&sets)),
            playlists,
            ..ArtistCatalogue::default()
        })
    }

    async fn artist_releases(&self, artist_id: &str) -> Result<Option<Pages<Album>>> {
        Ok(Some(self.singles(numeric(artist_id)?.to_owned())))
    }

    /// The artist's popular tracks, then every other track they uploaded, newest first.
    async fn artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let id = numeric(artist_id)?;
        Ok(music::artist_songs(self.uploads(id).await?, id))
    }

    /// The songs of the artist's sets in their order and the uploads that are on none. A set can
    /// hold songs the uploads lack, kept off the profile or uploaded by a label or a guest. A song
    /// of somebody else joins only when it credits the artist, since a mixtape or a label's best of
    /// is a set of other artists' songs.
    async fn all_artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let id = numeric(artist_id)?;
        let path = format!("users/{id}/albums");
        let sets = async {
            self.all(&path, &[], |page| wire::rows(page).to_vec())
                .await
                .context("cannot load the artist's sets")
        };
        let (mut songs, sets) = futures::try_join!(self.uploads(id), sets)?;
        let uploads: HashMap<String, Track> = songs
            .iter()
            .filter_map(|track| Some((track.provider_id()?.to_owned(), track.clone())))
            .collect();
        let mut asked = HashSet::new();
        let stubs: Vec<String> = sets
            .iter()
            .flat_map(|set| wire::rows(&set["tracks"]))
            .filter(|row| wire::stub(row) && wire::playable(row))
            .filter_map(|row| wire::id(&row["id"]))
            .filter(|id| !uploads.contains_key(id) && asked.insert(id.clone()))
            .collect();
        let read = self.raw_tracks(&stubs).await?;
        let read: HashMap<String, &Value> = read
            .iter()
            .flat_map(wire::rows)
            .filter_map(|row| Some((wire::id(&row["id"])?, row)))
            .collect();

        let albums = music::newest_first(releases(&sets));
        for album in &albums {
            let set = sets
                .iter()
                .find(|set| wire::id(&set["id"]).as_deref() == Some(album.id.as_str()));
            let Some(set) = set else { continue };
            for (number, row) in (1..).zip(wire::rows(&set["tracks"])) {
                let Some(id) = wire::id(&row["id"]) else {
                    continue;
                };
                let song = uploads.get(&id).cloned().or_else(|| {
                    let row = match wire::stub(row) {
                        true => read.get(&id)?,
                        false => row,
                    };
                    wire::set_song(row, &set["user"])
                });
                songs.extend(song.map(|song| Track {
                    album: album.name.as_str().into(),
                    album_id: Some(album.id.clone()),
                    album_artist: album.artists.as_str().into(),
                    track_number: number,
                    ..song
                }));
            }
        }
        Ok(music::discography(music::credited(songs, id), &albums))
    }

    async fn artist_profile(&self, artist_id: &str) -> Result<ArtistProfile> {
        let user = self
            .get(&format!("users/{}", numeric(artist_id)?), &[])
            .await
            .context("cannot load the artist")?;
        Ok(wire::artist_profile(&user))
    }

    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>> {
        Ok(futures::stream::iter(ids)
            .map(|id| async move {
                let path = format!("users/{}", numeric(&id).ok()?);
                let user = self.get(&path, &[]).await.ok()?;
                let artist = wire::saved_artist(&user)?;
                Some((id, artist.cover?))
            })
            .buffer_unordered(FAN)
            .filter_map(std::future::ready)
            .collect()
            .await)
    }

    async fn saved_tracks(&self) -> Result<Vec<Track>> {
        self.all(
            &format!("users/{}/track_likes", self.user()),
            &[],
            wire::liked_tracks,
        )
        .await
        .context("cannot load the liked tracks")
    }

    async fn saved_tracks_paged(&self) -> Result<Pages<Track>> {
        Ok(self.paged(
            format!("users/{}/track_likes", self.user()),
            Vec::new(),
            wire::liked_tracks,
        ))
    }

    async fn set_track_saved(&self, track_id: &str, saved: bool) -> Result<()> {
        self.like("track_likes", numeric(track_id)?, saved)
            .await
            .context("cannot change the track's like")
    }

    async fn track(&self, track_id: &str) -> Result<Track> {
        let track = self
            .get(&format!("tracks/{}", numeric(track_id)?), &[])
            .await
            .context("cannot load the track")?;
        if let Some(address) = track["waveform_url"].as_str() {
            self.note_waveform(numeric(track_id)?, address);
        }
        wire::track(&track).context("soundcloud answered without the track")
    }

    async fn tracks_by_id(&self, ids: &[String]) -> Result<HashMap<String, Track>> {
        let wanted: Vec<String> = ids
            .iter()
            .filter_map(|id| numeric(id).ok())
            .map(str::to_owned)
            .collect();
        self.batch(&wanted).await
    }

    async fn report_play(&self, track_id: &str, from: Option<PlayedFrom<'_>>) -> Result<()> {
        let mut body = json!({ "track_urn": format!("{TRACK_URN}{}", numeric(track_id)?) });
        let playlist = match from {
            Some(PlayedFrom::Playlist(playlist)) => Some(playlist),
            Some(PlayedFrom::Station(_)) | None => None,
        };
        if let Some(context) = playlist.and_then(context_urn) {
            body["context_urn"] = Value::String(context);
        }
        self.send(Method::POST, "me/play-history", &[], Some(&body))
            .await
            .context("cannot add the play to the history")?;
        Ok(())
    }

    async fn recently_played(&self) -> Result<Vec<Track>> {
        Ok(self.recently_played_page(None).await?.tracks)
    }

    async fn recently_played_page(&self, from: Option<&str>) -> Result<Plays> {
        let history = match from {
            None => {
                let query = [("limit", HISTORY), ("linked_partitioning", "1")];
                self.get("me/play-history/tracks", &query).await
            }
            Some(next) => self.get(next, &[]).await,
        }
        .context("cannot load the play history")?;
        Ok(Plays {
            tracks: wire::rows(&history)
                .iter()
                .filter_map(wire::played)
                .collect(),
            next: next_href(&history),
            dated: true,
        })
    }

    /// The listener's own playlists, then the playlists, stations and mixes they liked. The
    /// releases they made or liked are albums instead.
    async fn playlists(&self) -> Result<Vec<Playlist>> {
        let me = self.user();
        let made = format!("users/{me}/playlists_without_albums");
        let (own, library) = futures::try_join!(
            self.all(&made, &[], |page| {
                wire::rows(page)
                    .iter()
                    .filter_map(|set| wire::playlist(set, me))
                    .collect()
            }),
            self.library(),
        )
        .context("cannot load the playlists")?;
        let mut seen = HashSet::new();
        Ok(own
            .into_iter()
            .chain(
                library
                    .iter()
                    .filter_map(|item| wire::liked_playlist(item, me)),
            )
            .filter(|playlist| seen.insert(playlist.id.clone()))
            .collect())
    }

    async fn create_playlist(&self, name: &str) -> Result<String> {
        let body = json!({
            "playlist": { "title": name, "sharing": NEW_SHARING, "tracks": [] }
        });
        let made = self
            .send(Method::POST, "playlists", &[], Some(&body))
            .await
            .context("cannot create the playlist")?;
        wire::id(&made["id"]).context("soundcloud answered without the new playlist's id")
    }

    async fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<()> {
        self.save_playlist(own(playlist_id)?, json!({ "title": name }))
            .await
            .context("cannot rename the playlist")
    }

    async fn delete_playlist(&self, playlist_id: &str) -> Result<()> {
        self.send(
            Method::DELETE,
            &format!("playlists/{}", own(playlist_id)?),
            &[],
            None,
        )
        .await
        .context("cannot delete the playlist")?;
        Ok(())
    }

    async fn remove_playlist_from_library(&self, playlist_id: &str) -> Result<()> {
        self.like_playlist(playlist_id, false)
            .await
            .context("cannot unlike the playlist")
    }

    async fn add_playlist_to_library(&self, playlist_id: &str) -> Result<()> {
        self.like_playlist(playlist_id, true)
            .await
            .context("cannot like the playlist")
    }

    async fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.add_tracks_to_playlist(playlist_id, &[track_id.to_owned()])
            .await
    }

    /// api-v2 takes a playlist's tracks only as a whole new list, so the list is read, added to
    /// and written back.
    async fn add_tracks_to_playlist(&self, playlist_id: &str, track_ids: &[String]) -> Result<()> {
        let id = own(playlist_id)?;
        let added = track_ids
            .iter()
            .map(|track| {
                numeric(track)?
                    .parse::<u64>()
                    .context("not a soundcloud track")
            })
            .collect::<Result<Vec<u64>>>()?;
        let mut held = self.track_ids(id).await?;
        held.extend(added);
        self.save_playlist(id, json!({ "tracks": held }))
            .await
            .context("cannot add to the playlist")
    }

    /// Takes every row of the track out, as api-v2 knows no single row apart from another.
    async fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        let id = own(playlist_id)?;
        let gone: u64 = numeric(track_id)?
            .parse()
            .context("not a soundcloud track")?;
        let mut held = self.track_ids(id).await?;
        held.retain(|track| *track != gone);
        self.save_playlist(id, json!({ "tracks": held }))
            .await
            .context("cannot remove from the playlist")
    }

    async fn saved_albums(&self) -> Result<Vec<Album>> {
        Ok(self
            .library()
            .await?
            .iter()
            .filter_map(wire::library_album)
            .collect())
    }

    async fn set_album_saved(&self, album_id: &str, saved: bool) -> Result<()> {
        let album_id = self.release(album_id).await?;
        // a single uploaded outside any set is the track itself
        if let Some(track) = album_id.strip_prefix(wire::TRACK_RELEASE) {
            return self.set_track_saved(track, saved).await;
        }
        self.like("playlist_likes", numeric(&album_id)?, saved)
            .await
            .context("cannot change the album's like")
    }

    async fn saved_artists(&self) -> Result<Vec<SavedArtist>> {
        self.all(&format!("users/{}/followings", self.user()), &[], |page| {
            wire::rows(page)
                .iter()
                .filter_map(wire::saved_artist)
                .collect()
        })
        .await
        .context("cannot load the followed artists")
    }

    async fn set_artist_saved(&self, artist_id: &str, saved: bool) -> Result<()> {
        self.follow(artist_id, saved).await
    }

    async fn album(&self, album_id: &str) -> Result<AlbumDetail> {
        let pointer = album_id.strip_prefix(wire::TRACK_ALBUM);
        let album_id = self.release(album_id).await?;
        if let Some(track) = pointer {
            self.note_release(track, &album_id);
        }
        if let Some(track) = album_id.strip_prefix(wire::TRACK_RELEASE) {
            return self.single(track).await;
        }
        let id = numeric(&album_id)?;
        let release = self.raw_playlist(id).await?;
        let mut album = wire::album(&release).context("soundcloud answered without the album")?;
        let mut tracks: Vec<Track> = self
            .listed(wire::rows(&release["tracks"]))
            .await?
            .into_iter()
            .map(|(_, track)| track)
            .collect();
        let first = tracks.iter().find_map(|track| track.cover.as_deref());
        if wire::artwork(&release, wire::LISTED).is_none()
            && let Some(cover) = first
        {
            // a release without artwork of its own shows its first track's, as the web player does
            album.cover_large = wire::sized(cover, wire::LARGE).or_else(|| Some(cover.to_owned()));
            album.cover = Some(cover.to_owned());
        }
        let name: Arc<str> = album.name.as_str().into();
        let artists: Arc<str> = album.artists.as_str().into();
        let cover = album.cover.as_deref().map(Arc::<str>::from);
        for (number, track) in (1..).zip(&mut tracks) {
            track.album = name.clone();
            track.album_id = Some(album.id.clone());
            track.album_artist = artists.clone();
            track.track_number = number;
            if track.cover.is_none() {
                track.cover = cover.clone();
            }
        }
        album.explicit |= tracks.iter().any(|track| track.explicit);
        album.date_tracks(&mut tracks);
        Ok(AlbumDetail {
            album,
            tracks,
            release_at: None,
        })
    }

    /// The uploader's other sets, read in one request. DataDome answers a burst with a captcha,
    /// so singles uploaded outside any set, which take a listing of their own, are left out.
    async fn album_catalogue(
        &self,
        album_id: &str,
        artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        let Some(artist_id) = artist_id else {
            return Ok(AlbumCatalogue::default());
        };
        let noted = album_id
            .strip_prefix(wire::TRACK_ALBUM)
            .and_then(|track| self.release_of(track));
        let own = match noted {
            Some(release) => release,
            None => self.release(album_id).await?,
        };
        let path = format!("users/{}/albums", numeric(artist_id)?);
        let sets = self
            .first(&path, BESIDE, |page| wire::rows(page).to_vec())
            .await
            .context("cannot load more from the artist")?;
        Ok(beside(&sets, &ItemId::provider(own)))
    }

    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        Ok(self.album(album_id).await?.tracks)
    }

    async fn playlist(&self, playlist_id: &str) -> Result<PlaylistDetail> {
        let set = self.raw_playlist(playlist_id).await?;
        let mut playlist = wire::playlist(&set, self.user())
            .context("soundcloud answered without the playlist")?;
        let tracks: Vec<Track> = self
            .listed(wire::rows(&set["tracks"]))
            .await?
            .into_iter()
            .map(|(_, track)| track)
            .collect();
        if playlist.cover.is_none() {
            playlist.cover = tracks
                .iter()
                .find_map(|track| track.cover.as_deref().map(str::to_owned));
        }
        Ok(PlaylistDetail {
            playlist,
            tracks,
            continuation: None,
        })
    }

    async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>> {
        Ok(self.playlist(playlist_id).await?.tracks)
    }

    /// The covers of the playlist's first tracks, read from the few tracks the playlist lists in
    /// full and from a batch of the next ones when those are too few.
    async fn playlist_covers(&self, playlist_id: &str, wanted: usize) -> Result<Vec<String>> {
        let set = self.raw_playlist(playlist_id).await?;
        let rows = wire::rows(&set["tracks"]);
        let full: Vec<Track> = rows.iter().filter_map(wire::track).collect();
        let mut covers = music::distinct_covers(&full, wanted);
        if covers.len() < wanted {
            let stubs: Vec<String> = rows
                .iter()
                .filter(|row| wire::stub(row))
                .filter_map(|row| wire::id(&row["id"]))
                .take(BATCH)
                .collect();
            let filled = self.batch(&stubs).await?;
            let more: Vec<Track> = stubs
                .iter()
                .filter_map(|id| filled.get(id).cloned())
                .collect();
            covers = music::distinct_covers(full.iter().chain(&more), wanted);
        }
        Ok(covers)
    }

    async fn search(&self, query: &str) -> Result<Vec<Track>> {
        let found = self
            .get("search/tracks", &[("q", query), ("limit", SEARCH)])
            .await
            .context("cannot search the tracks")?;
        Ok(tracks(&found))
    }

    async fn search_albums(&self, query: &str) -> Result<Vec<Album>> {
        let found = self
            .get("search/albums", &[("q", query), ("limit", SEARCH)])
            .await
            .context("cannot search the albums")?;
        Ok(albums(&found))
    }

    async fn search_playlists(&self, query: &str) -> Result<Vec<Playlist>> {
        let found = self
            .get(
                "search/playlists_without_albums",
                &[("q", query), ("limit", SEARCH)],
            )
            .await
            .context("cannot search the playlists")?;
        Ok(wire::rows(&found)
            .iter()
            .filter_map(|set| wire::playlist(set, self.user()))
            .collect())
    }

    async fn search_artists(&self, query: &str) -> Result<Vec<SavedArtist>> {
        let found = self
            .get("search/users", &[("q", query), ("limit", SEARCH)])
            .await
            .context("cannot search the artists")?;
        Ok(wire::rows(&found)
            .iter()
            .filter_map(wire::saved_artist)
            .collect())
    }

    /// One request across every kind, the one SoundCloud's own search box asks, which answers in
    /// a fraction of the four the search page sends, since it lists the sets without their songs.
    async fn suggest(&self, query: &str, _preview: tokio::sync::mpsc::Sender<SearchPart>) -> Found {
        let found = match self
            .get("search", &[("q", query), ("limit", SUGGESTED)])
            .await
            .context("cannot search")
        {
            Ok(found) => found,
            Err(error) => return Found::failed(error),
        };
        // each row keeps the place SoundCloud gave it, which is the order the panel shows
        let (mut tracks, mut albums, mut playlists, mut artists) = Default::default();
        let mut mixed = Mixed::default();
        for (at, row) in wire::rows(&found).iter().enumerate() {
            match row["kind"].as_str() {
                Some("track") => placed(&mut tracks, &mut mixed.tracks, at, wire::track(row)),
                Some("playlist") if wire::is_album(row) => {
                    placed(&mut albums, &mut mixed.albums, at, wire::album(row));
                }
                Some("playlist") => placed(
                    &mut playlists,
                    &mut mixed.playlists,
                    at,
                    wire::playlist(row, self.user()),
                ),
                Some("user") => placed(
                    &mut artists,
                    &mut mixed.artists,
                    at,
                    wire::saved_artist(row),
                ),
                _ => {}
            }
        }
        Found {
            tracks: Ok(tracks),
            albums: Ok(albums),
            playlists: Ok(playlists),
            artists: Ok(artists),
            mixed: Some(mixed),
        }
    }

    async fn home(&self) -> Result<HomeFeed> {
        let (mut feed, mix) = self.shelves().await?;
        if let Some(mix) = mix {
            feed.quick_picks = self.mix(&mix).await;
        }
        Ok(feed)
    }

    /// SoundCloud's shelves first, then, when no shelf held tracks, the same feed with quick
    /// picks from the listener's first mix, which takes another request or two.
    async fn home_paged(&self) -> Result<Feed> {
        let (mut feed, mix) = self.shelves().await?;
        let (sink, lots) = tokio::sync::mpsc::channel(2);
        let client = self.clone();
        tokio::spawn(async move {
            if sink.send(Ok(feed.clone())).await.is_err() {
                return;
            }
            let Some(mix) = mix else {
                return;
            };
            if let Some(picks) = client.mix(&mix).await {
                feed.quick_picks = Some(picks);
                sink.send(Ok(feed)).await.ok();
            }
        });
        Ok(lots)
    }

    async fn genres(&self) -> Result<Vec<Genre>> {
        let selections = self.selections().await?;
        Ok(selections
            .iter()
            .filter(|selection| urn(selection).starts_with(GENRES))
            .flat_map(|selection| wire::rows(&selection["items"]))
            .filter_map(wire::genre)
            .collect())
    }

    /// The genre's chart, its tracks, and the playlists tagged with the genre. The shelf
    /// titles other than the chart's own are Fluent keys, which the page translates.
    async fn genre(&self, genre_id: &str) -> Result<GenreDetail> {
        if !genre_id.starts_with(SYSTEM) {
            bail!("{genre_id} is no soundcloud genre");
        }
        let chart = self.raw_playlist(genre_id).await?;
        let card =
            wire::system_playlist(&chart).context("soundcloud answered without the chart")?;
        let tag = (!genre_id.ends_with(ALL_GENRES)).then_some(card.name.as_str());
        let (listed, tagged) =
            futures::join!(self.listed(wire::rows(&chart["tracks"])), self.tagged(tag));
        let songs: Vec<GenreItem> = listed?
            .into_iter()
            .map(|(_, track)| GenreItem::Track(track))
            .collect();
        let tagged = tagged.unwrap_or_else(|error| {
            log::warn!("soundcloud: cannot find the genre's playlists: {error:#}");
            Vec::new()
        });
        let mut sections = Vec::new();
        if !songs.is_empty() {
            let title = wire::text(&chart, "description")
                .filter(|it| !it.trim().is_empty())
                .unwrap_or("nav-songs")
                .to_owned();
            sections.push(GenreSection {
                title,
                items: songs,
                more: None,
            });
        }
        let name = card.name.clone();
        let playlists = std::iter::once(card)
            .chain(tagged)
            .map(GenreItem::Playlist)
            .collect();
        sections.push(GenreSection {
            title: "nav-playlists".to_owned(),
            items: playlists,
            more: None,
        });
        Ok(GenreDetail {
            name,
            featured: Vec::new(),
            sections,
        })
    }
}

#[async_trait]
impl ServerShares for SoundCloudClient {
    async fn server_share(&self, kind: MediaKind, id: &str) -> Result<String> {
        let item = match kind {
            MediaKind::Track => self.get(&format!("tracks/{}", numeric(id)?), &[]).await,
            MediaKind::Artist => self.get(&format!("users/{}", numeric(id)?), &[]).await,
            MediaKind::Album => {
                let id = self.release(id).await?;
                match id.strip_prefix(wire::TRACK_RELEASE) {
                    Some(track) => self.get(&format!("tracks/{}", numeric(track)?), &[]).await,
                    None => self.raw_playlist(&id).await,
                }
            }
            MediaKind::Playlist => self.raw_playlist(id).await,
        }
        .context("cannot load what to share")?;
        wire::text(&item, "permalink_url")
            .map(str::to_owned)
            .context("soundcloud named no page for it")
    }
}

#[async_trait]
impl Comments for SoundCloudClient {
    async fn comments(&self, track: &Track) -> Result<Pages<Comment>> {
        let id = track
            .id
            .as_ref()
            .and_then(TrackId::provider)
            .context("the track has no soundcloud id")?;
        // the artist with a page is the one who uploaded it, whose likes count as the artist's
        let artist = track.artist_refs.iter().find_map(|artist| {
            Some(Contributor {
                id: artist.id.as_ref()?.as_str().to_owned(),
                name: artist.name.clone(),
                avatar: None,
            })
        });
        Ok(self.comment_pages(numeric(id)?, artist))
    }

    async fn timed_comments(&self, track: &Track) -> Result<Option<Vec<Comment>>> {
        let id = track
            .id
            .as_ref()
            .and_then(TrackId::provider)
            .context("the track has no soundcloud id")?;
        Ok(Some(self.waveform_comments(numeric(id)?).await?))
    }
}

#[async_trait]
impl Waveforms for SoundCloudClient {
    async fn waveform(&self, track_id: &str) -> Result<Option<Vec<f32>>> {
        self.levels(numeric(track_id)?)
            .await
            .context("cannot load the track's waveform")
    }
}

#[async_trait]
impl CommentLikes for SoundCloudClient {
    async fn set_comment_liked(&self, track_id: &str, comment_id: &str, liked: bool) -> Result<()> {
        self.like_comment(numeric(track_id)?, comment_id, liked)
            .await
            .context("cannot change the comment's like")
    }
}

#[async_trait]
impl CommentWriting for SoundCloudClient {
    async fn post_comment(
        &self,
        track_id: &str,
        body: &str,
        at: Duration,
        reply_to: Option<&Comment>,
    ) -> Result<Comment> {
        self.write_comment(numeric(track_id)?, body, at, reply_to)
            .await
    }

    async fn delete_comment(&self, _track_id: &str, comment_id: &str) -> Result<()> {
        let path = format!("comments/{}", numeric(comment_id)?);
        self.send(Method::DELETE, &path, &[], None)
            .await
            .context("cannot delete the comment")?;
        Ok(())
    }
}

#[async_trait]
impl Reposts for SoundCloudClient {
    async fn reposted_tracks(&self) -> Result<Vec<String>> {
        self.reposted_ids()
            .await
            .context("cannot load the reposted tracks")
    }

    async fn set_reposted(&self, track_id: &str, reposted: bool) -> Result<()> {
        let method = match reposted {
            true => Method::PUT,
            false => Method::DELETE,
        };
        let path = format!("me/track_reposts/{}", numeric(track_id)?);
        self.send(method, &path, &[], None)
            .await
            .context("cannot change the track's repost")?;
        Ok(())
    }
}

impl SoundCloudClient {
    /// The sets and single uploads of an artist from `since` onwards, and whether there are older
    /// ones. The uploads come newest first and are read up to the page that ends before `since`.
    async fn releases_of(&self, artist_id: &str, since: Date) -> Result<(ArtistCatalogue, bool)> {
        let id = numeric(artist_id)?;
        let sets = self
            .all(&format!("users/{id}/albums"), &[], |page| {
                wire::rows(page).to_vec()
            })
            .await
            .context("cannot load the artist's sets")?;
        let mut albums = releases(&sets);
        let mut uploads = self.singles(id.to_owned());
        while let Some(page) = uploads.recv().await {
            let page = page.context("cannot load the artist's uploads")?;
            let last = page.items.last().and_then(|single| single.release_date);
            albums.extend(page.items);
            let last = last.and_then(ReleaseDate::full_day);
            if last.is_some_and(|day| day < since) {
                break;
            }
        }
        let catalogue = ArtistCatalogue {
            albums,
            ..ArtistCatalogue::default()
        };
        Ok(catalogue.released_since(since))
    }
}

#[async_trait]
impl NewReleases for SoundCloudClient {
    /// SoundCloud lists nothing an artist guests on, so `appearances` reads nothing. The artists
    /// are read one after another, since a listener may follow hundreds.
    async fn releases_since(
        &self,
        artist_ids: &[String],
        since: Date,
        _appearances: bool,
    ) -> Result<Vec<Result<(ArtistCatalogue, bool)>>> {
        let mut answers = Vec::with_capacity(artist_ids.len());
        for id in artist_ids {
            answers.push(self.releases_of(id, since).await);
        }
        Ok(answers)
    }
}

#[async_trait]
impl Radio for SoundCloudClient {
    /// SoundCloud's related tracks, a stretch at a time. The continuation is the listing's
    /// next page.
    async fn track_radio(
        &self,
        track_id: &str,
        from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let page = match from {
            Some(next) => self.get(next, &[]).await,
            None => {
                let path = format!("tracks/{}/related", numeric(track_id)?);
                self.get(&path, &[("limit", RADIO)]).await
            }
        }
        .context("cannot load the related tracks")?;
        let tracks = tracks(&page)
            .into_iter()
            .filter(|track| track.playable)
            .collect();
        Ok((tracks, crate::client::next_href(&page)))
    }
}

#[async_trait]
impl CollectionRadio for SoundCloudClient {
    fn seeds(&self) -> &'static [RadioSeed] {
        &[RadioSeed::Artist]
    }

    /// An artist's radio is the station SoundCloud makes for them. An artist without one gets
    /// the related tracks of their most popular track.
    async fn collection_radio(
        &self,
        seed: RadioSeed,
        id: &str,
        from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        if seed != RadioSeed::Artist {
            bail!("soundcloud builds no radio from a {seed:?}");
        }
        if from.is_some() {
            return self.track_radio("", from).await;
        }
        let artist = numeric(id)?;
        match self.playlist(&format!("{ARTIST_STATION}{artist}")).await {
            Ok(station) if station.tracks.iter().any(|track| track.playable) => {
                let tracks = station
                    .tracks
                    .into_iter()
                    .filter(|track| track.playable)
                    .collect();
                return Ok((tracks, None));
            }
            Ok(_) => log::debug!("soundcloud: the artist's station is empty"),
            Err(error) => log::debug!("soundcloud: no station for the artist: {error:#}"),
        }
        let top = self
            .get(&format!("users/{artist}/toptracks"), &[])
            .await
            .context("cannot load the artist's tracks")?;
        let seed = tracks(&top)
            .into_iter()
            .find_map(|track| track.provider_id().map(str::to_owned))
            .context("the artist has no tracks to start a radio from")?;
        self.track_radio(&seed, None).await
    }
}

#[async_trait]
impl PlaylistCovers for SoundCloudClient {
    /// Uploads a new cover the way the web player does, as the picture's bytes in base64. api-v2
    /// has no call that takes a playlist's cover off again, which `FixedCovers` tells the editor.
    async fn edit_playlist_appearance(
        &self,
        playlist_id: &str,
        name: Option<&str>,
        image: Option<&[u8]>,
    ) -> Result<Option<String>> {
        let id = own(playlist_id)?;
        let Some(image) = image else {
            bail!("soundcloud cannot take a playlist's cover off");
        };
        let jpeg = cover::square_jpeg(image, COVER_LIMITS)?;
        let body = json!({ "image_data": STANDARD.encode(jpeg) });
        self.send(
            Method::PUT,
            &format!("playlists/{PLAYLIST_URN}{id}/artwork"),
            &[],
            Some(&body),
        )
        .await
        .context("cannot upload the playlist's cover")?;
        if let Some(name) = name {
            self.rename_playlist(playlist_id, name).await?;
        }
        Ok(music::features::current_cover(self, playlist_id).await)
    }
}

#[async_trait]
impl PlaylistOrder for SoundCloudClient {
    /// Moves the rows the listener saw and leaves the rows SoundCloud no longer serves, which
    /// the listing leaves out, beside their neighbours.
    async fn reorder_playlist(
        &self,
        playlist_id: &str,
        seen: &[String],
        wanted: &[String],
    ) -> Result<()> {
        let id = own(playlist_id)?;
        let playlist = self
            .get(&format!("playlists/{id}"), &[])
            .await
            .context("cannot load the playlist")?;
        let rows = wire::rows(&playlist["tracks"]);
        let mut held: Vec<u64> = rows.iter().filter_map(|row| row["id"].as_u64()).collect();
        if held.len() != rows.len() {
            bail!("soundcloud listed a track without an id");
        }
        let listed = self.listed(rows).await?;
        let shown: Vec<Option<&str>> = listed
            .iter()
            .map(|(_, track)| track.provider_id())
            .collect();
        order::confirm(&shown, seen)?;
        let steps = order::moves(seen, wanted)?;
        let at: Vec<usize> = listed.iter().map(|(at, _)| *at).collect();
        for placement in order::placements(held.len(), &at, &steps)? {
            order::move_item(&mut held, placement.from, placement.to());
        }
        self.save_playlist(id, json!({ "tracks": held }))
            .await
            .context("cannot reorder the playlist")
    }
}

#[async_trait]
impl PlaylistVisibility for SoundCloudClient {
    async fn set_playlist_public(&self, playlist_id: &str, public: bool) -> Result<()> {
        let sharing = match public {
            true => "public",
            false => "private",
        };
        self.save_playlist(own(playlist_id)?, json!({ "sharing": sharing }))
            .await
            .context("cannot change who sees the playlist")
    }
}

impl SoundCloudClient {
    /// The popular tracks of the artist `id`, then all their uploads, newest first, with the
    /// popular ones in there again.
    async fn uploads(&self, id: &str) -> Result<Vec<Track>> {
        let (popular, uploaded) = (
            format!("users/{id}/toptracks"),
            format!("users/{id}/tracks"),
        );
        let (top, uploads) =
            futures::try_join!(self.get(&popular, &[]), self.all(&uploaded, &[], tracks))
                .context("cannot load the artist's tracks")?;
        let mut songs = tracks(&top);
        songs.extend(uploads);
        Ok(songs)
    }

    /// The tracks the artist `id` uploaded on their own, newest first, as singles a page at a
    /// time. A song one of their sets holds is released there already and stays out, uploaded
    /// again apart from it too, and a page with nothing left in it reads on, so every page that
    /// comes carries something.
    fn singles(&self, id: String) -> Pages<Album> {
        let (sink, pages) = tokio::sync::mpsc::channel(1);
        let client = self.clone();
        tokio::spawn(async move {
            let sets = format!("users/{id}/albums");
            let mut shelf = match client
                .all(&sets, &[], |page| wire::rows(page).to_vec())
                .await
            {
                Ok(sets) => Shelf::of(&sets),
                Err(error) => {
                    sink.send(Err(error)).await.ok();
                    return;
                }
            };
            let path = format!("users/{id}/tracks");
            let query = [("limit", SINGLES), ("linked_partitioning", "1")];
            let mut answer = client.get(&path, &query).await;
            for _ in 0..PAGES {
                let page = match answer {
                    Ok(page) => page,
                    Err(error) => {
                        sink.send(Err(error)).await.ok();
                        return;
                    }
                };
                let next = next_href(&page);
                let rows = wire::rows(&page);
                if shelf.songs.is_none() && rows.iter().any(|row| shelf.unnamed(row)) {
                    match client.batch(&shelf.stubs).await {
                        Ok(read) => shelf.fill(read.values()),
                        Err(error) => {
                            sink.send(Err(error)).await.ok();
                            return;
                        }
                    }
                }
                let items: Vec<Album> = rows
                    .iter()
                    .filter(|row| !shelf.holds(row))
                    .filter_map(wire::single)
                    .collect();
                let sent = match items.is_empty() {
                    true => Ok(()),
                    false => sink.send(Ok(Page { total: None, items })).await,
                };
                let Some(next) = next.filter(|_| sent.is_ok()) else {
                    return;
                };
                answer = client.get(&next, &[]).await;
            }
        });
        pages
    }

    /// The id of the release `album_id` names. A track's pointer at the release it came out on
    /// becomes the set whose title the track names, else a set of its uploader holding it, else
    /// the track as a single of its own. Any other id is the release's own already.
    async fn release(&self, album_id: &str) -> Result<String> {
        let Some(track) = album_id.strip_prefix(wire::TRACK_ALBUM) else {
            return Ok(album_id.to_owned());
        };
        let track = numeric(track)?;
        let query = [("representation", "mini"), ("limit", TRACK_SETS)];
        let (read, holders) = (format!("tracks/{track}"), format!("tracks/{track}/albums"));
        let (value, sets) = futures::try_join!(self.get(&read, &[]), self.get(&holders, &query))
            .context("cannot find the track's release")?;
        let named = wire::album_title(&value).map(wire::plain);
        let uploader = wire::id(&value["user"]["id"]);
        let titled =
            |set: &Value| named.is_some() && wire::text(set, "title").map(wire::plain) == named;
        let owned = |set: &Value| uploader.is_some() && wire::id(&set["user"]["id"]) == uploader;
        let sets = wire::rows(&sets);
        let holding = sets
            .iter()
            .find(|set| titled(set))
            .or_else(|| sets.iter().find(|set| owned(set)))
            .and_then(|set| wire::id(&set["id"]));
        if let Some(set) = holding {
            return Ok(set);
        }
        // a song uploaded again apart from the set it names is still that set's song
        if let Some(uploader) = uploader.as_deref().filter(|_| named.is_some()) {
            let theirs = self
                .all(&format!("users/{uploader}/albums"), &[], |page| {
                    wire::rows(page)
                        .iter()
                        .filter(|set| titled(set))
                        .filter_map(|set| wire::id(&set["id"]))
                        .collect()
                })
                .await
                .context("cannot find the track's release")?;
            if let Some(set) = theirs.into_iter().next() {
                return Ok(set);
            }
        }
        Ok(format!("{}{track}", wire::TRACK_RELEASE))
    }

    /// A track uploaded outside any set, as a release of its own with the track as its one song.
    async fn single(&self, id: &str) -> Result<AlbumDetail> {
        let value = self
            .get(&format!("tracks/{}", numeric(id)?), &[])
            .await
            .context("cannot load the single")?;
        let album = wire::single(&value).context("soundcloud answered without the track")?;
        let mut track = wire::track(&value).context("soundcloud answered without the track")?;
        track.album = album.name.as_str().into();
        track.album_id = Some(album.id.clone());
        track.album_artist = album.artists.as_str().into();
        track.track_number = 1;
        Ok(AlbumDetail {
            album,
            tracks: vec![track],
            release_at: None,
        })
    }

    /// Tracks by id, the ones this session already read from memory and the rest from SoundCloud. An
    /// id SoundCloud no longer serves is left out.
    async fn batch(&self, ids: &[String]) -> Result<HashMap<String, Track>> {
        let mut seen = HashSet::new();
        let unique: Vec<&String> = ids.iter().filter(|id| seen.insert(*id)).collect();
        let mut found = self.known(&unique);
        let missing: Vec<&String> = unique
            .into_iter()
            .filter(|id| !found.contains_key(*id))
            .collect();
        if missing.is_empty() {
            return Ok(found);
        }
        let answers = self.raw_tracks(&missing).await?;
        let read: HashMap<String, Track> = answers
            .iter()
            .flat_map(wire::rows)
            .filter_map(wire::track)
            .filter_map(|track| Some((track.provider_id()?.to_owned(), track)))
            .collect();
        self.remember(&read);
        found.extend(read);
        Ok(found)
    }

    /// The answers for the tracks `ids`, `BATCH` to a request and `FAN` requests at once, in the
    /// order of the ids.
    async fn raw_tracks(&self, ids: &[impl AsRef<str>]) -> Result<Vec<Value>> {
        let joined: Vec<String> = ids
            .chunks(BATCH)
            .map(|chunk| {
                let ids: Vec<&str> = chunk.iter().map(AsRef::as_ref).collect();
                ids.join(",")
            })
            .collect();
        futures::stream::iter(joined)
            .map(|ids| async move { self.get("tracks", &[("ids", ids.as_str())]).await })
            .buffered(FAN)
            .try_collect()
            .await
            .context("cannot load the tracks")
    }

    /// A set's tracks in its order, the stubs past its first few rows filled in from a batch.
    /// Each comes with its row's place in `rows`, so a write can keep the rows left out where
    /// they are. A track SoundCloud no longer serves is left out.
    async fn listed(&self, rows: &[Value]) -> Result<Vec<(usize, Track)>> {
        let stubs: Vec<String> = rows
            .iter()
            .filter(|row| wire::stub(row))
            .filter_map(|row| wire::id(&row["id"]))
            .collect();
        let filled = match stubs.is_empty() {
            true => HashMap::new(),
            false => self.batch(&stubs).await?,
        };
        Ok(rows
            .iter()
            .enumerate()
            .filter_map(|(at, row)| {
                let track = match wire::stub(row) {
                    true => filled.get(&wire::id(&row["id"])?).cloned(),
                    false => wire::track(row),
                }?;
                Some((at, track))
            })
            .collect())
    }

    /// A set as api-v2 answers it: SoundCloud's own by its urn, any other by its id.
    async fn raw_playlist(&self, id: &str) -> Result<Value> {
        match id.starts_with(SYSTEM) {
            true => self.get(&format!("system-playlists/{id}"), &[]).await,
            false => self.get(&format!("playlists/{}", numeric(id)?), &[]).await,
        }
        .context("cannot load the playlist")
    }

    /// The ids of a playlist's rows in order, the form a write sends them back in. A write
    /// replaces the whole list, so an answer that does not name every row is refused rather than
    /// written back short.
    async fn track_ids(&self, id: &str) -> Result<Vec<u64>> {
        let playlist = self
            .get(&format!("playlists/{id}"), &[])
            .await
            .context("cannot load the playlist")?;
        let rows = playlist["tracks"]
            .as_array()
            .context("soundcloud answered without the playlist's tracks")?;
        let held: Vec<u64> = rows.iter().filter_map(|row| row["id"].as_u64()).collect();
        if held.len() != rows.len() {
            bail!("soundcloud listed a track without an id");
        }
        Ok(held)
    }

    /// Writes the playlist fields in `fields` the way the web player saves a playlist: wrapped
    /// in `playlist`, with its tracks as the whole list of their ids. A write of other fields
    /// reads the list first and sends it back unchanged, as the web player does.
    async fn save_playlist(&self, id: &str, mut fields: Value) -> Result<()> {
        if fields.get("tracks").is_none() {
            fields["tracks"] = json!(self.track_ids(id).await?);
        }
        let body = json!({ "playlist": fields });
        self.send(Method::PUT, &format!("playlists/{id}"), &[], Some(&body))
            .await?;
        Ok(())
    }

    /// The ids of every track the listener reposted, read the way the web player reads them.
    async fn reposted_ids(&self) -> Result<Vec<String>> {
        self.all("me/track_reposts/ids", &[("limit", REPOST_IDS)], |page| {
            wire::rows(page).iter().filter_map(wire::id).collect()
        })
        .await
    }

    /// Follows a user, or stops following them. A follow carries the signature the web player
    /// puts on it and an unfollow takes none.
    pub(crate) async fn follow(&self, user_id: &str, followed: bool) -> Result<()> {
        let id = numeric(user_id)?;
        let path = format!("me/followings/{id}");
        let done = match followed {
            true => {
                let signature = follow_signature(self.user(), id, &self.client_id().await);
                self.send(
                    Method::POST,
                    &path,
                    &[("signature", signature.as_str())],
                    None,
                )
                .await
            }
            false => self.send(Method::DELETE, &path, &[], None).await,
        };
        done.context("cannot change the follow")?;
        Ok(())
    }

    /// Likes or unlikes on the listener's behalf. `kind` is the listing the like goes into:
    /// `track_likes`, `playlist_likes` or `system_playlist_likes`.
    async fn like(&self, kind: &str, id: &str, liked: bool) -> Result<()> {
        let method = match liked {
            true => Method::PUT,
            false => Method::DELETE,
        };
        let path = format!("users/{}/{kind}/{id}", self.user());
        self.send(method, &path, &[], None).await?;
        Ok(())
    }

    /// Likes or unlikes a playlist, or one of SoundCloud's own by its urn.
    async fn like_playlist(&self, id: &str, liked: bool) -> Result<()> {
        match id.starts_with(SYSTEM) {
            true => self.like("system_playlist_likes", id, liked).await,
            false => self.like("playlist_likes", numeric(id)?, liked).await,
        }
    }

    /// The listener's library listing: their own sets, and the sets, stations and mixes they
    /// liked, latest first.
    async fn library(&self) -> Result<Vec<Value>> {
        self.all("me/library/all", &[], |page| wire::rows(page).to_vec())
            .await
            .context("cannot load the library")
    }

    /// The shelves of SoundCloud's own home page, which it calls selections.
    async fn selections(&self) -> Result<Vec<Value>> {
        let page = self
            .get("mixed-selections", &[("limit", SHELVES)])
            .await
            .context("cannot load soundcloud's home")?;
        Ok(wire::rows(&page).to_vec())
    }

    /// Home from the selections: what the listener played lately becomes listen again, a
    /// selection of tracks becomes quick picks, and every other one a shelf under its own
    /// title. Without a selection of tracks, the urn of the listener's first mix comes back
    /// too, for quick picks to be read from.
    async fn shelves(&self) -> Result<(HomeFeed, Option<String>)> {
        let me = self.user();
        let mut feed = HomeFeed::default();
        let mut mix = None;
        for selection in self.selections().await? {
            let items = wire::rows(&selection["items"])
                .iter()
                .filter_map(|item| wire::genre_item(item, me));
            if urn(&selection).starts_with(RECENT) {
                let mut seen = HashSet::new();
                feed.listen_again = items.filter(|item| seen.insert(card_id(item))).collect();
                continue;
            }
            let items: Vec<GenreItem> = items.collect();
            if urn(&selection) == MIXES && mix.is_none() {
                mix = items.iter().find_map(|item| match item {
                    GenreItem::Playlist(playlist) => Some(playlist.id.as_str().to_owned()),
                    _ => None,
                });
            }
            let picks: Vec<Track> = items
                .iter()
                .filter_map(|item| match item {
                    GenreItem::Track(track) => Some(track.clone()),
                    _ => None,
                })
                .collect();
            if feed.quick_picks.is_none() && !picks.is_empty() && picks.len() == items.len() {
                feed.quick_picks = Some(picks);
                continue;
            }
            let title = wire::text(&selection, "title").unwrap_or_default().trim();
            if !items.is_empty() && !title.is_empty() {
                feed.sections.push(GenreSection {
                    title: title.to_owned(),
                    items,
                    more: None,
                });
            }
        }
        let mix = mix.filter(|_| feed.quick_picks.is_none());
        Ok((feed, mix))
    }

    /// The playlists tagged with a genre, or none for the chart of every genre.
    async fn tagged(&self, tag: Option<&str>) -> Result<Vec<Playlist>> {
        let Some(tag) = tag else {
            return Ok(Vec::new());
        };
        let found = self
            .get(
                "search/playlists_without_albums",
                &[
                    ("q", "*"),
                    ("filter.genre_or_tag", tag),
                    ("limit", GENRE_PLAYLISTS),
                ],
            )
            .await?;
        Ok(wire::rows(&found)
            .iter()
            .filter_map(|set| wire::playlist(set, self.user()))
            .collect())
    }

    /// Quick picks from a mix SoundCloud made for the listener, or `None` when it cannot be
    /// read.
    async fn mix(&self, urn: &str) -> Option<Vec<Track>> {
        match self.playlist(urn).await {
            Ok(detail) => Some(
                detail
                    .tracks
                    .into_iter()
                    .filter(|track| track.playable)
                    .take(QUICK_PICKS)
                    .collect(),
            ),
            Err(error) => {
                log::warn!("soundcloud: cannot load the listener's mix: {error:#}");
                None
            }
        }
    }
}

/// Every track of a listing.
fn tracks(page: &Value) -> Vec<Track> {
    wire::rows(page).iter().filter_map(wire::track).collect()
}

/// Keeps a row of a mixed search that read, with the place `at` it held.
fn placed<T>(rows: &mut Vec<T>, places: &mut Vec<usize>, at: usize, row: Option<T>) {
    if let Some(row) = row {
        rows.push(row);
        places.push(at);
    }
}

/// Every release of a listing.
fn albums(page: &Value) -> Vec<Album> {
    wire::rows(page).iter().filter_map(wire::album).collect()
}

/// An artist's sets as releases, less a set that shares its title with another and whose songs
/// the others hold all of, as a bonus disc filed under the album's own name is.
fn releases(sets: &[Value]) -> Vec<Album> {
    let songs = |set: &Value| -> HashSet<String> {
        wire::rows(&set["tracks"])
            .iter()
            .filter_map(|track| wire::id(&track["id"]))
            .collect()
    };
    let held: Vec<(Option<String>, HashSet<String>)> = sets
        .iter()
        .map(|set| {
            let title = wire::text(set, "title").map(wire::plain);
            (title, songs(set))
        })
        .collect();
    // how many of the sets still kept go by each title, and how many hold each song
    let mut titles: HashMap<&str, usize> = HashMap::new();
    let mut holders: HashMap<&str, usize> = HashMap::new();
    for (title, songs) in &held {
        if let Some(title) = title {
            *titles.entry(title).or_default() += 1;
        }
        for song in songs {
            *holders.entry(song).or_default() += 1;
        }
    }
    let mut kept = vec![true; sets.len()];
    for (at, (title, songs)) in held.iter().enumerate() {
        let twin = title
            .as_deref()
            .is_some_and(|title| titles.get(title).is_some_and(|sets| *sets > 1));
        let elsewhere = |song: &String| holders.get(song.as_str()).is_some_and(|sets| *sets > 1);
        if !twin || songs.is_empty() || !songs.iter().all(elsewhere) {
            continue;
        }
        kept[at] = false;
        if let Some(sets) = title.as_deref().and_then(|title| titles.get_mut(title)) {
            *sets -= 1;
        }
        for song in songs {
            if let Some(sets) = holders.get_mut(song.as_str()) {
                *sets -= 1;
            }
        }
    }
    sets.iter()
        .zip(kept)
        .filter(|(_, kept)| *kept)
        .filter_map(|(set, _)| wire::album(set))
        .collect()
}

/// The shelves of the page of the release `own`, out of its uploader's sets.
fn beside(sets: &[Value], own: &ItemId) -> AlbumCatalogue {
    let mut listing = music::newest_first(releases(sets));
    if !listing.iter().any(|album| album.id == *own) {
        // a set left out as part of another still has a page, and that other is its version
        listing.extend(
            sets.iter()
                .filter_map(wire::album)
                .find(|album| album.id == *own),
        );
    }
    let versions = editions::versions(&listing, own);
    let also_like = editions::distinct(listing)
        .into_iter()
        .filter(|album| album.id != *own)
        .filter(|album| !versions.iter().any(|version| version.id == album.id))
        .take(SUGGESTIONS)
        .collect();
    AlbumCatalogue {
        versions,
        also_like,
        similar: Vec::new(),
    }
}

/// The urn of a selection or an item.
fn urn(value: &Value) -> &str {
    wire::text(value, "urn").unwrap_or_default()
}

/// What tells two home cards apart, for a shelf that lists the same set twice.
fn card_id(item: &GenreItem) -> String {
    match item {
        GenreItem::Playlist(playlist) => format!("playlist:{}", playlist.id),
        GenreItem::Album(album) => format!("album:{}", album.id),
        GenreItem::Genre(genre) => format!("genre:{}", genre.id),
        GenreItem::Track(track) => format!("track:{}", track.provider_id().unwrap_or_default()),
        GenreItem::Artist(artist) => format!("artist:{}", artist.id),
        GenreItem::Station(station) => format!("station:{}", station.id),
    }
}

/// The numeric id of a track, user or playlist, also out of its urn, as in
/// `soundcloud:tracks:1`. The urn of one of SoundCloud's own playlists names no such id.
pub(crate) fn numeric(id: &str) -> Result<&str> {
    let tail = match id.strip_prefix("soundcloud:") {
        Some(urn) => urn.split_once(':').map_or(urn, |(_, tail)| tail),
        None => id,
    };
    match wire::is_number(tail) {
        true => Ok(tail),
        false => bail!("{id} is no soundcloud id"),
    }
}

/// The id of a playlist the listener can change. SoundCloud's own playlists pick their own
/// tracks and belong to nobody, so they are refused.
fn own(id: &str) -> Result<&str> {
    if id.starts_with(SYSTEM) {
        bail!("soundcloud's own playlists cannot be changed");
    }
    numeric(id)
}

/// The urn the play history files a play under: the playlist, station or mix it came from.
fn context_urn(playlist: &str) -> Option<String> {
    match playlist.starts_with("soundcloud:") {
        true => Some(playlist.to_owned()),
        false => wire::is_number(playlist).then(|| format!("{PLAYLIST_URN}{playlist}")),
    }
}

/// The signature the web player puts on a follow: a 24-bit rolling hash over the signing
/// version, its key, the `client_id`, both user ids and one word of the browser's agent. The
/// agent is the one every request of this client presents.
fn follow_signature(me: &str, artist: &str, client_id: &str) -> String {
    let words: Vec<&str> = auth::AGENT.split([' ', '/']).collect();
    let word = words
        .get(words[0].len() % words.len())
        .copied()
        .unwrap_or_default();
    let signed = format!("{FOLLOW_VERSION}{FOLLOW_KEY}{client_id}{FOLLOW_KEY}{artist}{me}{word}");
    let hash = signed.bytes().fold(FOLLOW_SEED, |hash, byte| {
        ((hash >> 1) + ((hash & 1) << 23) + u32::from(byte)) & 0x00FF_FFFF
    });
    format!("{FOLLOW_VERSION}:{hash:x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(id: u64, title: &str, released: &str, songs: &[u64]) -> Value {
        let tracks: Vec<Value> = songs.iter().map(|id| json!({ "id": id })).collect();
        json!({
            "id": id, "title": title, "is_album": true, "set_type": "album",
            "release_date": released, "track_count": songs.len(), "tracks": tracks,
            "user": { "id": 7, "username": "Artist" },
        })
    }

    fn names(albums: &[Album]) -> Vec<&str> {
        albums.iter().map(|album| album.name.as_str()).collect()
    }

    #[test]
    fn an_album_page_parts_its_versions_from_the_uploaders_other_sets() {
        let mut sets = vec![
            set(1, "Night", "2020-01-01T00:00:00Z", &[1, 2]),
            set(2, "Night (Deluxe)", "2021-01-01T00:00:00Z", &[1, 2, 3]),
            set(3, "Day", "2022-01-01T00:00:00Z", &[4, 5]),
            set(4, "Day (Slowed)", "2023-01-01T00:00:00Z", &[6, 7]),
        ];
        let page = beside(&sets, &ItemId::provider("2"));
        assert_eq!(names(&page.versions), ["Night"]);
        assert_eq!(names(&page.also_like), ["Day"]);

        // a single uploaded outside any set is in no listing of sets
        let page = beside(&sets, &ItemId::provider("soundcloud:tracks:9"));
        assert!(page.versions.is_empty());
        assert_eq!(names(&page.also_like), ["Day", "Night"]);

        // a bonus disc filed under the album's name stays out of listings but has a page
        sets[1] = set(5, "Night", "2020-01-01T00:00:00Z", &[2]);
        let page = beside(&sets, &ItemId::provider("5"));
        assert_eq!(names(&page.versions), ["Night"]);
        assert_eq!(names(&page.also_like), ["Day"]);
    }

    #[test]
    fn a_set_is_explicit_by_a_song_it_lists_in_full() {
        let mut release = set(1, "Night", "2020-01-01T00:00:00Z", &[1, 2]);
        assert!(!wire::album(&release).unwrap().explicit);
        release["tracks"][0] = json!({
            "id": 1, "title": "Song", "publisher_metadata": { "explicit": true },
        });
        assert!(wire::album(&release).unwrap().explicit);
    }
}
