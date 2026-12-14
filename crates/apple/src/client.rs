//! The Apple Music API, as the web player talks to it.
//!
//! Requests go to `amp-api.music.apple.com`, which is the host music.apple.com itself uses, and
//! not the documented `api.music.apple.com`. The difference matters: the bearer token read off
//! the page is scoped to the former, and the latter answers 401 to every write, so removing a
//! song from the library or deleting a playlist only works here.
//!
//! Two kinds of id run through all of this. A catalog id is a number and can be played, opened
//! and shared. A library id starts with `i.`, `l.`, `r.` or `p.` and belongs to the listener's
//! own copy. Library rows are read with `include=catalog` so both are in hand; the models carry
//! the catalog id, and the library id is looked up again on the rare write that needs it.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, anyhow, bail};
use async_trait::async_trait;
use engine::Loudness;
use futures::stream::{self, StreamExt as _, TryStreamExt as _};
use music::features::{
    EditableLibrary, EditorsPicks, EndlessPlaylists, FolderEdits, IsrcLookup, NewReleases, Pins,
    PlaylistFolders, PlaylistOrder, PlaylistVisibility, Radio, ShelfPages,
};
use music::{
    Album, AlbumCatalogue, AlbumDetail, Artist, ArtistCatalogue, ArtistProfile, Filed, Found,
    Genre, GenreDetail, GenreItem, GenreSection, HomeFeed, Isrc, ItemId, MediaKind, MusicApi,
    OutlineEntry, Page, Pages, PinOutcome, PinTarget, PinTargetKind, Playlist, PlaylistDetail,
    PlaylistFolder, SavedArtist, SearchPart, SectionLink, Track, UserProfile, escape,
};
use serde::de::IgnoredAny;
use serde_json::Value;

use crate::auth::{self, AGENT};
use crate::recommend;
use crate::wire::{self, Resource};

/// The API the web player calls.
const API: &str = "https://amp-api.music.apple.com/v1";

/// Where the web player posts its play-activity beacon. It is a different host from the amp-api
/// gateway, and the one that makes a play count toward the account's recently played and play
/// history across devices.
const ACTIVITY: &str = "https://universal-activity-service.itunes.apple.com/play";

/// The client build string the web player stamps on every play beacon. The activity service
/// drops a beacon that does not look like an Apple Music client.
const BEACON_BUILD: &str = "AppleMusic/1.0 Linux/0.0 model/Linux x86_64 build/2638.11.0-external";

/// The user-agent the web player reports in the beacon body, alongside the build string.
const BEACON_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:156.0) Gecko/20100101 Firefox/156.0";

/// Container type 1 is a station, the surface a play from a station is reported from.
const CONTAINER_STATION: u8 = 1;
/// Container type 2 is a playlist, the surface a play from a playlist is reported from.
const CONTAINER_PLAYLIST: u8 = 2;
/// Container type 3 is an album: the surface a catalog play is reported from.
const CONTAINER_ALBUM: u8 = 3;

/// How many rows a library or track listing asks for at a time, which is Apple's maximum.
const PAGE: usize = 100;
/// The library folder every playlist and folder sits under.
const PLAYLISTS_ROOT: &str = "p.playlistsroot";
/// The resource type of a library folder among a folder's children.
const FOLDER_KIND: &str = "library-playlist-folders";

/// How many seconds Apple's clock may run behind ours when a new playlist is looked up by the
/// time it was made.
const CLOCK_SKEW: i64 = 120;

/// How many followed artists one feed read asks about at once. The feed reads two batches at a
/// time, so Apple sees four artists and at most eight page requests in flight.
const RELEASES_AT_ONCE: usize = 2;
/// How many search hits to ask for. Apple refuses a search page larger than this outright.
const HITS: usize = 25;

/// How many pages one listing will walk before it stops. Apple keeps at most a hundred thousand
/// songs in a library, so this reaches the end of any real listing and only stops one whose
/// `next` link never runs out.
const PAGES: usize = 1_000;
/// How many times a reorder reads the playlist while waiting for Apple's listing to catch up
/// with an earlier write, and how long it waits between reads.
const LISTING_READS: usize = 6;
const LISTING_RETRY: Duration = Duration::from_secs(1);

/// How many pages of one listing are in flight at once, after the first.
///
/// A page of the songs library takes Apple over a second to answer whatever else is going on,
/// so a listing's wait is set by how many pages are asked for in turn, not by how many rows
/// there are. The first page goes alone, so a small library still costs one request; it comes
/// back with `meta.total`, and everything behind it goes out together, this many at a time.
/// The web player fires a whole library at once, so this is not more than Apple expects.
const FAN: usize = 12;

/// The library listings, and the includes each is read with. Named once so the pages and the
/// favorites drawn over them ask for the same listing and share one fetch.
///
/// A library song carries no date of its own, on any route or with any `extend`. Apple lists
/// songs by name unless told otherwise, so the listing asks to be sorted by date added, newest
/// first, and a Date added sort follows that order. The songs still ask for the library album
/// they sit under, so a song with no catalog copy keeps its album, cut down to one field. The
/// include is scoped to the library rows on purpose: an untyped `include=catalog` would expand
/// the catalog of every included album too, and a page grows fivefold.
const SONGS: &str = "/me/library/songs";
const ALBUMS: &str = "/me/library/albums";
const ARTISTS: &str = "/me/library/artists";
const SONGS_QUERY: &[(&str, &str)] = &[
    ("include[library-songs]", "catalog,albums,artists"),
    ("include[songs]", "artists,albums"),
    ("fields[library-albums]", "dateAdded"),
    ("sort", "-dateAdded"),
];
const CATALOG_QUERY: &[(&str, &str)] = &[("include", "catalog")];
const ALBUMS_QUERY: &[(&str, &str)] = &[("include", "catalog,artists"), ALBUM_ARTISTS];

/// One library album read on its own with its tracks, which lead to its catalog album when the
/// listing gave only its name. Apple includes `tracks` only on a single album fetch.
const HOLLOW_QUERY: &[(&str, &str)] = &[
    ("include", "catalog,artists,tracks"),
    ("include[library-songs]", "catalog"),
    ("include[songs]", "albums"),
    ALBUM_ARTISTS,
];

/// How long opening a connection may take, shared out across every address the host resolves
/// to. Without it an unreachable Apple edge holds a request for the OS connect timeout, 21 s
/// per address on Windows, before the next address is tried.
const CONNECT: Duration = Duration::from_secs(8);

/// Asks for the artists behind every album in an answer, nested ones included. Apple otherwise
/// names them in one string with no id, and a card cannot link to an artist without one. Only
/// the typed form reaches albums inside a view or under a library row.
pub(crate) const ALBUM_ARTISTS: (&str, &str) = ("include[albums]", "artists");

/// Asks for a playlist's `trackCount`, which Apple leaves out of a playlist unless extended.
const TRACK_COUNT: (&str, &str) = ("extend", "trackCount");

/// The kinds of thing the web player asks its Listen Now page for. Asked without them, Apple
/// answers with a shorter page that leaves out shelves such as Replay.
const LISTEN_NOW_TYPES: &str = "activities,albums,apple-curators,artists,concerts,curators,\
     editorial-items,library-albums,library-playlists,music-movies,music-videos,playlists,\
     social-profiles,social-upsells,songs,stations,tv-episodes,tv-shows,uploaded-audios,\
     uploaded-videos";

/// The module type of the Listen Now group of new releases Apple picks for the listener.
const NEW_RELEASES_MODULE: &str = "9";

/// How many rows a Listen Now shelf in full is asked for, which is what the web player asks.
const SEE_ALL_LIMIT: &str = "100";

/// The Fluent key that titles what a shelf in full holds from before the weeks Apple names.
const EARLIER: &str = "shelf-earlier";

/// The shelf designs the web player says it can draw on its Listen Now page.
const LISTEN_NOW_SHELVES: &str = "MusicCircleCoverShelf,MusicConcertsEmptyShelf,MusicCoverGrid,\
     MusicCoverShelf,MusicNotesHeroShelf,MusicSocialCardShelf,MusicSuperHeroShelf";

/// The listener's pins with everything a sidebar row shows, as the web player asks for them.
/// The resources come back as one map rather than inline, and a library artist's artwork only
/// exists on the catalog artist behind it.
const PINS: &str = "/me/library/pins";
const PINS_QUERY: &[(&str, &str)] = &[
    ("format[resources]", "map"),
    ("include[library-albums]", "catalog"),
    ("include[library-artists]", "catalog"),
    ("fields[artists]", "artwork"),
];

/// A library album with everything that leads to its catalog album: its own link, and its
/// tracks' catalog songs with their albums for an album whose own link Apple dropped.
const LINKED_QUERY: &[(&str, &str)] = &[
    ("include", "catalog,tracks"),
    ("include[library-songs]", "catalog"),
    ("include[songs]", "albums"),
];

/// How many pins Apple keeps, songs and videos included. It refuses the next one with a 400.
const PIN_LIMIT: usize = 6;

/// How long a fetched listing is kept for the next caller. Long enough for one library load,
/// whose pages and favorites read the same listings within seconds of each other.
const LISTING_TTL: Duration = Duration::from_secs(30);

/// How many artist ids one batch of portraits asks about.
const PORTRAITS: usize = 50;

/// How many library ids one ratings lookup may ask about. Apple sets the ceiling per resource
/// type and refuses a longer list outright: a hundred albums, but only twenty-five artists.
const RATED_ALBUMS: usize = 100;
const RATED_ARTISTS: usize = 25;
const RATED_SONGS: usize = 100;

/// What the listener is called on their own playlists, until Apple offers a name for them.
const OWNER: &str = "You";

/// How many station tracks one request may ask for. Apple refuses more than ten.
const STATION: usize = 10;

/// How many of those requests make a queue worth having behind a track.
const STATION_PULLS: usize = 3;

/// What a song's station id starts with, the song's catalog id following.
const SONG_STATION: &str = "ra.cp-";

/// How many times one read, or a write that lands the same however often it is sent, is tried
/// before its failure belongs to the caller.
///
/// Apple's gateway sheds load while a library is being pulled: it answers 503, or takes the
/// request and then cuts the body short of the length it announced. Its Cloud Library also
/// answers 500 to a share of requests for minutes at a time. None of it says anything about the
/// account or the request, and asking again a moment later lands. Any other write is sent once,
/// since one that broke on the way back may still have been applied.
const TRIES: u32 = 3;

/// How long to wait before sending a read again. Doubled after every attempt, and spread over
/// that much again on top, so the pages of a listing that failed together do not all come back
/// at the same instant.
const RETRY_WAIT: Duration = Duration::from_millis(400);

/// The longest a `Retry-After` is honoured for. Past this the wait costs more than the failure,
/// and a shelf that fails keeps showing its last snapshot anyway.
const RETRY_CAP: Duration = Duration::from_secs(5);

/// An Apple Music account.
#[derive(Clone)]
pub struct AppleClient {
    http: reqwest::Client,
    /// Where requests go, [`API`] outside of tests.
    api: Arc<str>,
    user_token: Arc<str>,
    bearer: Arc<str>,
    storefront: Arc<str>,
    /// The name of the genre that parents every other one, in the storefront's language. Apple
    /// lists it on every song, so tracks are read without it. Empty when Apple did not name it.
    root_genre: Arc<str>,
    /// The station last built, and the track it was seeded from. Asking twice for the radio of
    /// the same track carries on through that station instead of rolling a new one, which is
    /// what makes a queue that keeps being extended feel like one station rather than several.
    station: Arc<Mutex<Option<(String, String)>>>,
    /// Listings fetched or being fetched, by path and query, so the library pages and the
    /// favorites drawn over them walk each listing once between them.
    listings: Arc<Mutex<HashMap<String, Listing>>>,
    /// What the last pin list said, so an unpin needs no lookup and a pin past the limit is
    /// not sent.
    pinned: Arc<Mutex<Pinned>>,
}

/// What the catalog says about a song that playback wants before the decoder can tell.
#[derive(Clone, Copy, Debug, Default)]
pub struct Details {
    pub duration: Option<Duration>,
    pub loudness: Option<Loudness>,
}

/// Where a listing's pages go as they land, and how each row is read on the way: the channel
/// a paged caller listens on and the reader its rows are turned into items with.
type Sink<'a, T> = (
    &'a tokio::sync::mpsc::Sender<Result<Page<T>>>,
    &'a (dyn Fn(&Resource<'_>) -> Option<T> + Sync),
);

/// The last pin list as the client remembers it: the library id behind each pin Sonora shows,
/// by its kind and id, and how many pins Apple holds in all. `links` keeps, by library id, the catalog
/// album found for each pinned album the list did not link, so it is looked up once.
#[derive(Default)]
struct Pinned {
    ids: HashMap<(PinTargetKind, ItemId), String>,
    count: usize,
    links: HashMap<String, Option<wire::PinLink>>,
}

/// One row of a library playlist as a reorder writes it back: Apple's own id and type for the
/// row, and the id the playlist page shows for it, none for a row the page leaves out.
struct PlaylistRow {
    id: String,
    kind: String,
    shown: Option<String>,
}

/// One listing fetched, or still being fetched, and when it was first asked for.
struct Listing {
    at: Instant,
    bodies: Arc<tokio::sync::OnceCell<Arc<Bodies>>>,
}

/// The pages of a listing as the text Apple sent, and how many rows they hold between them.
///
/// A page body is one large block the allocator hands straight back to the system when it is
/// dropped. The same rows parsed would be tens of thousands of small blocks, which leave holes
/// in the heap the allocator keeps long after the listing is gone. A row is parsed only while a
/// reader looks at it.
#[derive(Default)]
struct Bodies {
    pages: Vec<Box<str>>,
    rows: usize,
}

impl Bodies {
    /// Every row of every page read through `read`, in order.
    fn read<T, F>(&self, read: &F) -> Vec<T>
    where
        F: Fn(&Resource<'_>) -> Option<T> + ?Sized,
    {
        self.pages
            .iter()
            .flat_map(|body| wire::outline(body).read(read))
            .collect()
    }
}

/// A failure the gateway is answering for rather than the request: a connection that broke
/// before the body was whole, or a status Apple gives while it is shedding load. It carries the
/// wait Apple asked for, when it named one. Any other failure is the account's or the request's
/// own, and sending it again would only collect the same refusal twice.
#[derive(Debug)]
struct Busy(Option<Duration>);

impl fmt::Display for Busy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the apple music gateway is busy")
    }
}

impl std::error::Error for Busy {}

/// A 404 from Apple. It also means an empty relationship, such as the tracks of a playlist
/// with nothing in it, so a caller that knows the parent exists reads it as no rows.
#[derive(Debug)]
pub(crate) struct Missing;

impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("apple music has nothing there")
    }
}

impl std::error::Error for Missing {}

impl AppleClient {
    /// Reads the web player's bearer token and the account's storefront, which is also what
    /// proves the user token is still good.
    pub async fn connect(user_token: &str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(AGENT)
            .connect_timeout(CONNECT)
            .build()
            .context("cannot build the apple http client")?;
        let bearer = auth::bearer(&http).await?;
        let mut client = Self {
            http,
            api: API.into(),
            user_token: user_token.into(),
            bearer: bearer.into(),
            storefront: "us".into(),
            root_genre: Arc::default(),
            station: Arc::default(),
            listings: Arc::default(),
            pinned: Arc::default(),
        };
        // A kept bearer token Apple has stopped taking is read off the page again, once.
        let body = match client.get("/me/storefront", &[]).await {
            Err(error) if format!("{error:#}").contains("answered 401") => {
                log::info!("apple: the bearer token was turned down, reading a new one");
                auth::forget_bearer();
                client.bearer = auth::bearer(&client.http).await?.into();
                client.get("/me/storefront", &[]).await?
            }
            answered => answered?,
        };
        let answered: wire::Answer = wire::answer(&body);
        let storefront = answered
            .data
            .first()
            .and_then(|row| row.id.as_str())
            .context("apple named no storefront for this account")?;
        log::info!("apple: signed in, storefront {storefront}");
        let mut client = Self {
            storefront: storefront.into(),
            ..client
        };
        client.root_genre = client.read_root_genre().await;
        Ok(client)
    }

    /// Asks the storefront for the name of its root genre. A failure is logged and leaves the
    /// name empty, so songs keep the root among their genres rather than the sign-in failing.
    async fn read_root_genre(&self) -> Arc<str> {
        let named = self
            .walk(&self.catalog("/genres"), PAGE, &[], |row| {
                let attributes = row.attributes.as_ref()?;
                match attributes.parent_id.is_present() {
                    true => None,
                    false => wire::text(&attributes.name),
                }
            })
            .await;
        match named {
            Ok(names) => names.into_iter().next().unwrap_or_default().into(),
            Err(error) => {
                log::warn!("apple: cannot read the root genre: {error:#}");
                Arc::default()
            }
        }
    }

    /// The client the playback path fetches with, so it shares this one's connections.
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn user_token(&self) -> &str {
        &self.user_token
    }

    pub fn storefront(&self) -> &str {
        &self.storefront
    }

    pub(super) fn root_genre(&self) -> &str {
        &self.root_genre
    }

    /// Whether Apple says the account has an active Apple Music subscription, which a Family
    /// Sharing member's own Apple ID has too. `None` when the answer does not say either way.
    pub(crate) async fn subscribed(&self) -> Result<Option<bool>> {
        let body = self.get("/me/account", &[("meta", "subscription")]).await?;
        let answered: Value = serde_json::from_str(&body).unwrap_or_default();
        Ok(answered
            .pointer("/meta/subscription/active")
            .and_then(Value::as_bool))
    }

    pub(crate) fn catalog(&self, path: &str) -> String {
        format!("/catalog/{}{path}", escape::component(&self.storefront))
    }

    /// One request against the API, sent up to `tries` times with a growing wait while the
    /// gateway is what failed rather than the request. Answers with the body as Apple sent it.
    ///
    /// A read gets [`TRIES`] attempts, and so does a write that changes nothing when sent twice.
    /// Any other write gets one: its answer may have been lost on the way back after Apple had
    /// already applied it, and adding a playlist twice is worse than reporting a failure once.
    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
        tries: u32,
    ) -> Result<String> {
        let mut tried = 0;
        loop {
            let error = match self.send_once(&method, path, query, body.as_ref()).await {
                Ok(answered) => return Ok(answered),
                Err(error) => error,
            };
            let Some(Busy(after)) = error.downcast_ref::<Busy>() else {
                return Err(error);
            };
            tried += 1;
            if tried >= tries {
                return Err(error);
            }
            let wait = after.unwrap_or_else(|| backoff(tried - 1));
            log::debug!(
                "apple: {method} {path} failed, asking again in {}ms: {error:#}",
                wait.as_millis()
            );
            tokio::time::sleep(wait).await;
        }
    }

    /// One round trip, with nothing repeated, answering with the body text of a success. The
    /// account token rides on every request, and neither token is ever logged.
    async fn send_once(
        &self,
        method: &reqwest::Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<String> {
        let mut request = self
            .http
            .request(method.clone(), format!("{}{path}", self.api))
            .header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", self.bearer),
            )
            .header("Music-User-Token", self.user_token.as_ref())
            .header(reqwest::header::ORIGIN, "https://music.apple.com")
            .header(reqwest::header::REFERER, "https://music.apple.com/")
            .query(query);
        request = match body {
            Some(body) => request.json(body),
            // Apple's gateway refuses a write with no length at all.
            None => request.header(reqwest::header::CONTENT_LENGTH, "0"),
        };
        let started = Instant::now();
        // Nothing was answered, so nothing was applied either: this one is always worth asking
        // again, whatever the method.
        let response = request.send().await.map_err(|error| {
            anyhow::Error::new(error)
                .context(format!("cannot reach apple music at {path}"))
                .context(Busy(None))
        })?;

        let status = response.status();
        let after = retry_after(response.headers());
        // Every wait on a library load is a sum of these, so this is where a slow one shows.
        log::debug!(
            "apple: {method} {path} answered {status} in {} ms",
            started.elapsed().as_millis()
        );
        // A body cut short of the length it announced is the gateway giving up mid answer, not
        // an answer with anything wrong in it.
        let text = response.bytes().await.map(utf8).map_err(|error| {
            anyhow::Error::new(error)
                .context(format!("cannot read the apple music answer for {path}"))
                .context(Busy(after))
        })?;
        if method != reqwest::Method::GET {
            self.forget();
        }
        if !status.is_success() {
            let answered = parse(&text);
            // Apple says what it disliked in the body, which is the only way to tell a rejected
            // parameter from a rejected account.
            let detail = answered
                .pointer("/errors/0/detail")
                .or_else(|| answered.pointer("/errors/0/title"))
                .and_then(Value::as_str)
                .unwrap_or("no reason given");
            let refused = anyhow!("apple music answered {status} for {method} {path}: {detail}");
            return match (busy(status), status == reqwest::StatusCode::NOT_FOUND) {
                (true, _) => Err(refused.context(Busy(after))),
                (false, true) => Err(refused.context(Missing)),
                (false, false) => Err(refused),
            };
        }
        Ok(text)
    }

    /// A read, answered with the body as Apple sent it, for the caller to read with
    /// [`wire::answer`].
    pub(crate) async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<String> {
        self.send(reqwest::Method::GET, path, query, None, TRIES)
            .await
    }

    /// A write that leaves the same result however many times Apple applies it, such as a
    /// favorite or a song added to the library. It is tried as often as a read.
    async fn repeated(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<()> {
        self.send(method, path, query, None, TRIES)
            .await
            .map(|_| ())
    }

    async fn post(
        &self,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<String> {
        self.send(reqwest::Method::POST, path, query, body, 1).await
    }

    async fn put(&self, path: &str, body: Value) -> Result<()> {
        self.send(reqwest::Method::PUT, path, &[], Some(body), 1)
            .await
            .map(|_| ())
    }

    async fn patch(&self, path: &str, body: Value) -> Result<()> {
        self.send(reqwest::Method::PATCH, path, &[], Some(body), 1)
            .await
            .map(|_| ())
    }

    async fn delete(&self, path: &str, query: &[(&str, &str)]) -> Result<()> {
        self.send(reqwest::Method::DELETE, path, query, None, 1)
            .await
            .map(|_| ())
    }

    /// The container type and ids a play from `playlist_id` is reported under. A station is its
    /// own kind of container, so Apple lists it once in the recently played rather than each
    /// song. Apple lists a playlist's play only through a catalog playlist id, so a library
    /// playlist adds the catalog copy it was shared as, and one that was never shared gives
    /// `None`.
    async fn playlist_container(&self, playlist_id: Option<&str>) -> Option<(u8, Value)> {
        let playlist_id = playlist_id?;
        if Self::is_station(playlist_id) {
            return Some((CONTAINER_STATION, self.station_container(playlist_id).await));
        }
        if !Self::is_mine(playlist_id) {
            let ids = serde_json::json!({ "global-playlist-id": playlist_id });
            return Some((CONTAINER_PLAYLIST, ids));
        }
        let path = format!("/me/library/playlists/{}", escape::component(playlist_id));
        let body = self.get(&path, &[]).await.ok()?;
        let answered: wire::Answer = wire::answer(&body);
        let global = answered
            .data
            .first()?
            .attributes
            .as_ref()?
            .play_params
            .as_ref()?
            .global_id
            .as_str()?;
        let ids = serde_json::json!({
            "global-playlist-id": global,
            "universal-library-id": playlist_id,
        });
        Some((CONTAINER_PLAYLIST, ids))
    }

    /// The ids a play from a station is reported under: its id, and the hash the catalog gives
    /// it when it has one. A station the catalog does not describe is reported by its id alone.
    async fn station_container(&self, station_id: &str) -> Value {
        let mut ids = serde_json::json!({ "station-id": station_id });
        let path = self.catalog(&format!("/stations/{}", escape::component(station_id)));
        let Ok(body) = self.get(&path, &[]).await else {
            return ids;
        };
        let answered: wire::Answer = wire::answer(&body);
        let hash = answered
            .data
            .first()
            .and_then(|station| station.attributes.as_ref())
            .and_then(|attributes| attributes.play_params.as_ref())
            .and_then(|params| params.station_hash.as_str());
        if let Some(hash) = hash {
            ids["station-hash"] = serde_json::json!(hash);
        }
        ids
    }

    /// Posts a play-activity beacon to Apple's activity service, once. This is a different host
    /// from the amp-api gateway, so it does not go through [`send`](Self::send). It carries the
    /// same bearer and account token every other request does, and neither is ever logged.
    async fn play_activity(&self, body: &Value) -> Result<()> {
        let response = self
            .http
            .post(ACTIVITY)
            .header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", self.bearer),
            )
            .header("Music-User-Token", self.user_token.as_ref())
            .header(reqwest::header::ORIGIN, "https://music.apple.com")
            .header(reqwest::header::REFERER, "https://music.apple.com/")
            .json(body)
            .send()
            .await
            .context("cannot reach apple's play activity service")?;
        let status = response.status();
        if !status.is_success() {
            let detail = response.text().await.unwrap_or_default();
            bail!("apple play activity answered {status}: {detail}");
        }
        Ok(())
    }

    /// The account's live recently played shelf, newest first: the albums and playlists the
    /// recent plays came from, read the way the web player's own shelf reads them.
    async fn recent_items(&self) -> Result<Vec<GenreItem>> {
        let body = self
            .get(
                "/me/recent/played",
                &[("limit", "10"), ALBUM_ARTISTS, TRACK_COUNT],
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        Ok(answered
            .data
            .iter()
            .filter_map(|row| match row.kind.as_str() {
                Some("albums") => wire::album(row).map(GenreItem::Album),
                Some("library-albums") => wire::library_album(row).map(GenreItem::Album),
                Some("playlists") | Some("library-playlists") => {
                    wire::playlist(row).map(GenreItem::Playlist)
                }
                Some("stations") => wire::station(row).map(GenreItem::Playlist),
                _ => None,
            })
            .collect())
    }

    /// A bounded shelf in Apple's addition order. Albums without a playable catalog copy
    /// are omitted, as they are in the rest of the library.
    async fn recently_added(&self) -> Result<Vec<GenreItem>> {
        let body = self
            .get(
                "/me/library/recently-added",
                &[
                    ("limit", "10"),
                    ("include", "catalog"),
                    ALBUM_ARTISTS,
                    TRACK_COUNT,
                ],
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        Ok(answered
            .data
            .iter()
            .filter_map(|row| match row.kind.as_str() {
                Some("library-albums") => wire::library_album(row).map(GenreItem::Album),
                Some("library-playlists") => {
                    wire::library_playlist(row, OWNER).map(GenreItem::Playlist)
                }
                _ => None,
            })
            .collect())
    }

    /// Walks a paged listing and reads every row with `read`. The rows come from
    /// [`listing`](Self::listing), so two walks of one listing close together cost one fetch.
    async fn walk<T, F>(
        &self,
        path: &str,
        page: usize,
        query: &[(&str, &str)],
        read: F,
    ) -> Result<Vec<T>>
    where
        F: Fn(&Resource<'_>) -> Option<T>,
    {
        let bodies = self.listing(path, page, query).await?;
        Ok(bodies.read(&read))
    }

    /// Every page of a paged listing, fetched once and kept for [`LISTING_TTL`].
    ///
    /// The library pages and the favorites drawn over them read the same listings within
    /// seconds of each other, and a page costs about a second, so a second walk is the
    /// difference between a library and a wait. Callers asking at the same time share the one
    /// fetch in flight; a fetch that fails is forgotten, so the next caller tries again.
    async fn listing(
        &self,
        path: &str,
        page: usize,
        query: &[(&str, &str)],
    ) -> Result<Arc<Bodies>> {
        let cell = self.cell(path, page, query);
        cell.get_or_try_init(|| async {
            self.pages::<()>(path, page, query, None)
                .await
                .map(Arc::new)
        })
        .await
        .cloned()
    }

    /// The memo cell for one listing, made if it is not there or has gone stale.
    fn cell(
        &self,
        path: &str,
        page: usize,
        query: &[(&str, &str)],
    ) -> Arc<tokio::sync::OnceCell<Arc<Bodies>>> {
        let key = format!("{path}|{page}|{query:?}");
        let mut listings = self
            .listings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        listings.retain(|_, listing| listing.at.elapsed() < LISTING_TTL);
        listings
            .entry(key)
            .or_insert_with(|| {
                self.expire();
                Listing {
                    at: Instant::now(),
                    bodies: Arc::default(),
                }
            })
            .bodies
            .clone()
    }

    /// Drops the listings that have outlived [`LISTING_TTL`] once it has passed, so the pages
    /// of a startup load leave memory without waiting for the next listing to be asked for.
    fn expire(&self) {
        let listings = Arc::downgrade(&self.listings);
        tokio::spawn(async move {
            tokio::time::sleep(LISTING_TTL).await;
            let Some(listings) = listings.upgrade() else {
                return;
            };
            if let Ok(mut listings) = listings.lock() {
                listings.retain(|_, listing| listing.at.elapsed() < LISTING_TTL);
            }
        });
    }

    /// A listing handed out a page at a time, read through `read`, on a channel that stays
    /// open until the last page. The first page carries the total when Apple says one.
    ///
    /// The pages still go through the memo, so a caller right behind this one, the favorites
    /// pass behind a library page, reads what this fetched. A listing the memo already holds
    /// arrives as one page.
    fn paged<T: Send + 'static>(
        &self,
        path: &'static str,
        page: usize,
        query: &'static [(&'static str, &'static str)],
        read: impl Fn(&Resource<'_>) -> Option<T> + Send + Sync + 'static,
    ) -> Pages<T> {
        let (sink, pages) = tokio::sync::mpsc::channel(FAN);
        let client = self.clone();
        tokio::spawn(async move {
            let cell = client.cell(path, page, query);
            let streamed = std::sync::atomic::AtomicBool::new(false);
            let fetched = cell
                .get_or_try_init(|| async {
                    streamed.store(true, std::sync::atomic::Ordering::Relaxed);
                    client
                        .pages(path, page, query, Some((&sink, &read)))
                        .await
                        .map(Arc::new)
                })
                .await;
            match fetched {
                Ok(bodies) if !streamed.load(std::sync::atomic::Ordering::Relaxed) => {
                    let items = bodies.read(&read);
                    sink.send(Ok(Page {
                        total: Some(bodies.rows),
                        items,
                    }))
                    .await
                    .ok();
                }
                Ok(_) => {}
                Err(error) => {
                    sink.send(Err(error)).await.ok();
                }
            }
        });
        pages
    }

    /// Drops every kept listing. Every write goes through here, since any of them can change
    /// what a listing would say.
    fn forget(&self) {
        if let Ok(mut listings) = self.listings.lock() {
            listings.clear();
        }
    }

    /// Fetches every page of a listing and hands back their bodies in order, up to [`PAGES`]
    /// pages.
    ///
    /// Only the first page is asked for on its own. A library listing answers it with
    /// `meta.total`, which says exactly how many pages are left, and they all go out together,
    /// [`FAN`] in flight at a time. A listing that carries no total is asked for up to the cap
    /// the same way and stops at the first page that comes back short or without a `next`
    /// link, so at most a fan's worth of pages past the end is ever asked for.
    ///
    /// With a `sink`, every page is also read through the given reader and sent on as it
    /// lands, which is how a library page shows its first rows before its last have arrived.
    async fn pages<T>(
        &self,
        path: &str,
        page: usize,
        query: &[(&str, &str)],
        sink: Option<Sink<'_, T>>,
    ) -> Result<Bodies> {
        let limit = page.to_string();
        let mut asked: Vec<(&str, &str)> = query.to_vec();
        asked.push(("limit", &limit));
        let started = Instant::now();

        let first = self.body(path, &asked).await?;
        let (total, more, got, items) = {
            let outline = wire::outline(&first);
            let total = outline
                .meta
                .total
                .as_u64()
                .and_then(|total| usize::try_from(total).ok());
            let items = sink.map(|(_, read)| outline.read(read));
            (total, outline.next.is_present(), outline.data.len(), items)
        };
        if let (Some((sink, _)), Some(items)) = (sink, items) {
            sink.send(Ok(Page { total, items })).await.ok();
        }
        let mut bodies = Bodies {
            pages: vec![first],
            rows: got,
        };
        if got == page && more {
            let left = total.map_or(PAGES - 1, |total| {
                total.saturating_sub(got).div_ceil(page).min(PAGES - 1)
            });
            let mut answers = stream::iter(1..=left)
                .map(|step| {
                    let at = (step * page).to_string();
                    let asked = &asked;
                    async move {
                        let mut asked: Vec<(&str, &str)> = asked.clone();
                        asked.push(("offset", at.as_str()));
                        self.body(path, &asked).await
                    }
                })
                .buffered(FAN);
            while let Some(body) = answers.try_next().await? {
                let (rows, more, items) = {
                    let outline = wire::outline(&body);
                    let items = sink.map(|(_, read)| outline.read(read));
                    (outline.data.len(), outline.next.is_present(), items)
                };
                let last = rows < page || !more;
                if let (Some((sink, _)), Some(items)) = (sink, items) {
                    sink.send(Ok(Page { total, items })).await.ok();
                }
                bodies.rows += rows;
                bodies.pages.push(body);
                if last {
                    break;
                }
            }
        }
        if path == ALBUMS {
            for body in self.fill_hollow(&bodies).await {
                if let Some((sink, read)) = sink {
                    let items = wire::outline(&body).read(read);
                    sink.send(Ok(Page { total, items })).await.ok();
                }
                bodies.pages.push(body);
            }
        }
        log::debug!(
            "apple: walked {path}: {} rows over {} page(s) in {} ms",
            bodies.rows,
            bodies.pages.len(),
            started.elapsed().as_millis()
        );
        Ok(bodies)
    }

    /// One page of a listing as the text Apple sent, left unparsed.
    async fn body(&self, path: &str, query: &[(&str, &str)]) -> Result<Box<str>> {
        self.send(reqwest::Method::GET, path, query, None, TRIES)
            .await
            .map(String::into_boxed_str)
    }

    /// Every hollow album of a library album listing read again on its own, one album per
    /// extra page body.
    ///
    /// Apple lists some library albums with only a name and no songs although the album holds
    /// all of them, so the listing alone cannot tell them from an album emptied of every song.
    /// The single read says which it is and links the album to its catalog release through its
    /// tracks. The hollow rows themselves read as nothing, so each album shows once. An album
    /// that fails to read is logged and left out.
    async fn fill_hollow(&self, bodies: &Bodies) -> Vec<Box<str>> {
        let hollow: Vec<String> = bodies.read(&|row: &Resource<'_>| {
            wire::hollow_album(row)
                .then(|| row.id.as_str().map(str::to_owned))
                .flatten()
        });
        stream::iter(hollow)
            .map(|id| async move {
                let path = format!("{ALBUMS}/{}", escape::component(&id));
                match self.body(&path, HOLLOW_QUERY).await {
                    Ok(body) => Some(body),
                    Err(error) => {
                        log::warn!("apple: cannot read hollow library album {id}: {error:#}");
                        None
                    }
                }
            })
            .buffered(FAN)
            .filter_map(std::future::ready)
            .collect()
            .await
    }

    /// Keeps the library resources of one kind the listener has favorited, out of `items`
    /// paired with their library ids.
    ///
    /// Ask for favorite status over the listing's ids, `batch` at a time. Apple reports
    /// `inFavorites`, and a personal rating of 1 on older responses. Some favorite albums carry
    /// the flag without the rating, so asking for the rating alone misses them. At most
    /// [`FAN`] batches are in flight at once. The answers are kept like a listing, so
    /// loads that overlap or follow within [`LISTING_TTL`] ask about the same ids once between
    /// them, and the next write drops them.
    async fn rated<T>(&self, kind: &str, batch: usize, items: Vec<(String, T)>) -> Result<Vec<T>> {
        let key = format!("ids[library-{kind}]");
        let field = format!("fields[library-{kind}]");
        let fields = "inFavorites,personalRating";
        let batches: Vec<String> = items
            .chunks(batch)
            .map(|batch| {
                batch
                    .iter()
                    .map(|(id, _)| id.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect();
        let (key, field) = (key.as_str(), field.as_str());
        let asked = {
            let mut hasher = DefaultHasher::new();
            batches.hash(&mut hasher);
            hasher.finish().to_string()
        };
        let rows = items.len();
        let cell = self.cell("/me/library", batch, &[(key, &asked), (field, fields)]);
        let answers = cell
            .get_or_try_init(move || async move {
                let pages: Vec<Box<str>> = stream::iter(batches)
                    .map(|ids| async move {
                        let query = [(key, ids.as_str()), (field, fields)];
                        self.body("/me/library", &query).await
                    })
                    .buffer_unordered(FAN)
                    .try_collect()
                    .await?;
                anyhow::Ok(Arc::new(Bodies { pages, rows }))
            })
            .await?
            .clone();
        let mut loved = HashSet::new();
        for body in &answers.pages {
            let answered: wire::Answer = wire::answer(body);
            loved.extend(
                answered
                    .data
                    .iter()
                    .filter(|row| {
                        row.attributes.as_ref().is_some_and(|attributes| {
                            attributes
                                .in_favorites
                                .as_bool()
                                .unwrap_or_else(|| attributes.personal_rating.as_i64() == Some(1))
                        })
                    })
                    .filter_map(library_id),
            );
        }
        Ok(items
            .into_iter()
            .filter(|(id, _)| loved.contains(id))
            .map(|(_, item)| item)
            .collect())
    }

    /// Favorites or unfavorites one resource, the way the web player's star does: the id is
    /// posted to `/me/favorites` and deleted from there, and neither answer has a body.
    ///
    /// A catalog song or album is added to the library first, as Apple Music does when its Add
    /// Favorite Songs setting is on, so the two agree whatever the setting says. Removing a
    /// favorite leaves the library alone. Removing from the library drops the favorite on
    /// Apple's side by itself.
    async fn favorite(&self, kind: &str, id: &str, saved: bool) -> Result<()> {
        let mine = Self::is_mine(id);
        if saved && !mine && matches!(kind, "songs" | "albums") {
            self.add(kind, id).await?;
        }
        let key = match mine {
            true => format!("ids[library-{kind}]"),
            false => format!("ids[{kind}]"),
        };
        let query = [(key.as_str(), id)];
        let method = match saved {
            true => reqwest::Method::POST,
            false => reqwest::Method::DELETE,
        };
        self.repeated(method, "/me/favorites", &query).await
    }

    /// Adds one catalog song or album to the library. Apple answers at once and fills the
    /// library a moment later.
    async fn add(&self, kind: &str, id: &str) -> Result<()> {
        let key = format!("ids[{kind}]");
        self.repeated(reqwest::Method::POST, "/me/library", &[(key.as_str(), id)])
            .await
    }

    /// The catalog id behind a library song or album, so a library copy can be added back
    /// after it was removed. `None` when Apple no longer knows the copy or matches it to
    /// nothing in the catalog.
    pub(crate) async fn catalog_copy(&self, kind: &str, id: &str) -> Result<Option<String>> {
        let path = format!("/me/library/{kind}/{}", escape::component(id));
        let query = match kind {
            "albums" => LINKED_QUERY,
            _ => CATALOG_QUERY,
        };
        let body = match self.get(&path, query).await {
            Ok(body) => body,
            Err(error) if error.is::<Missing>() => return Ok(None),
            Err(error) => return Err(error),
        };
        let answered: wire::Answer = wire::answer(&body);
        let Some(found) = answered.data.first() else {
            return Ok(None);
        };
        let linked = match kind {
            "albums" => wire::catalog_album(found),
            _ => wire::catalog(found),
        };
        Ok(linked
            .and_then(|linked| linked.id.as_str())
            .map(str::to_owned))
    }

    /// Links every pinned album the pin list names only by its library id to the catalog album
    /// behind it, the way an album page opened from that pin reads it. Without this a pin made
    /// from the album page could never be found in the list again. Each album is looked up once
    /// and the answer kept in `links`. A failed lookup leaves the pin as it was and is tried
    /// again on the next read.
    async fn link_pins(
        &self,
        pins: &mut [(String, PinTarget)],
        links: &mut HashMap<String, Option<wire::PinLink>>,
    ) {
        links.retain(|id, _| pins.iter().any(|(pinned, _)| pinned == id));
        for (id, target) in pins.iter_mut() {
            let unlinked = Self::is_mine(target.id.as_str());
            if target.kind != PinTargetKind::Album || !unlinked {
                continue;
            }
            if !links.contains_key(id) {
                let path = format!("/me/library/albums/{}", escape::component(id));
                let body = match self.get(&path, LINKED_QUERY).await {
                    Ok(body) => body,
                    Err(error) => {
                        log::debug!("apple: cannot link the pinned album {id}: {error:#}");
                        continue;
                    }
                };
                let answered: wire::Answer = wire::answer(&body);
                let link = answered
                    .data
                    .first()
                    .and_then(wire::catalog_album)
                    .and_then(wire::pin_link);
                links.insert(id.clone(), link);
            }
            if let Some(Some(link)) = links.get(id) {
                link.apply(target);
            }
        }
    }

    /// The library id of a catalog resource, if the listener has it. Apple only answers this one
    /// way round, which is why removing something takes two requests.
    async fn mine(&self, kind: &str, id: &str) -> Result<Option<String>> {
        let path = self.catalog(&format!("/{kind}/{}/library", escape::component(id)));
        match self.get(&path, &[]).await {
            Ok(body) => Ok(wire::answer::<IgnoredAny>(&body)
                .data
                .first()
                .and_then(|row| row.id.as_str())
                .map(str::to_owned)),
            // Not in the library at all, which Apple reports as a missing relationship.
            Err(error) if error.is::<Missing>() => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The pin list last read. The lock is never held across an await.
    fn remembered(&self) -> std::sync::MutexGuard<'_, Pinned> {
        self.pinned
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The library id of a catalog artist, if the listener has one. A catalog artist has no
    /// `library` relationship, so the library is searched for the artist's name and the hit
    /// whose catalog artist is this one is kept.
    async fn library_artist(&self, id: &str) -> Result<Option<String>> {
        let body = self
            .get(
                &self.catalog(&format!("/artists/{}", escape::component(id))),
                &[("fields[artists]", "name")],
            )
            .await?;
        let artist: wire::Answer = wire::answer(&body);
        let name = artist
            .data
            .first()
            .and_then(|row| row.attributes.as_ref())
            .and_then(|attributes| attributes.name.as_str())
            .with_context(|| format!("apple music has no artist {id}"))?;
        let limit = HITS.to_string();
        let found = self
            .get(
                "/me/library/search",
                &[
                    ("term", name),
                    ("types", "library-artists"),
                    ("include[library-artists]", "catalog"),
                    ("limit", &limit),
                ],
            )
            .await?;
        Ok(wire::library_artist(&wire::answer(&found), id))
    }

    /// The catalog's length and loudness for a song, from one lookup that asks for nothing
    /// else. Either is missing when the catalog does not say, and a failed lookup leaves both
    /// missing.
    ///
    /// The loudness is the catalog's own audio analysis: integrated LUFS and a true peak in
    /// dBFS. The same figures sit in the `ludt` box of Apple's enhanced HLS encodes, but the
    /// Widevine encode this path plays carries no `udta` at all.
    pub async fn playback_details(&self, id: &str) -> Details {
        if Self::is_mine(id) {
            return Details::default();
        }
        let answered = self
            .get(
                &self.catalog(&format!("/songs/{}", escape::component(id))),
                &[
                    ("include[songs]", "audio-analysis"),
                    ("fields[songs]", "durationInMillis"),
                    ("omit[resource]", "autos"),
                ],
            )
            .await;
        let body = match answered {
            Ok(body) => body,
            Err(error) => {
                log::debug!("apple: cannot read the details of {id}: {error:#}");
                return Details::default();
            }
        };
        let answered: wire::Answer = wire::answer(&body);
        let song = answered.data.first();
        let duration = song
            .and_then(|song| song.attributes.as_ref())
            .and_then(|attributes| attributes.duration_in_millis.as_u64())
            .filter(|millis| *millis > 0)
            .map(Duration::from_millis);
        let main = song
            .and_then(|song| song.relationships.audio_analysis.rows().first())
            .and_then(|analysis| analysis.attributes.as_ref())
            .map(|attributes| &attributes.loudness.main);
        let lufs = main
            .and_then(|main| main.value.as_f64())
            .filter(|lufs| (-70.0..0.0).contains(lufs));
        let peak = main
            .and_then(|main| main.peak.as_f64())
            .map(|dbfs| 10f64.powf(dbfs / 20.0) as f32);
        let loudness = lufs.map(|lufs| Loudness {
            lufs: lufs as f32,
            peak,
        });
        Details { duration, loudness }
    }

    /// The tracks of a playlist, from the first page or from a continuation, with the
    /// continuation behind them and how many tracks the whole playlist has, when Apple says.
    /// A 404 reads as an empty playlist with no total, since Apple also sends one for a full
    /// playlist now and then.
    async fn playlist_page(&self, path: &str) -> Result<(Vec<Track>, Option<String>, Option<u32>)> {
        match self.playlist_rows_at(path, None).await {
            Err(error) if error.is::<Missing>() => Ok((Vec::new(), None, None)),
            answered => answered,
        }
    }

    /// One page of a playlist's tracks, starting at `offset` when one is given. A 404 stays an
    /// error, since a page in the middle of a playlist Apple counted rows for cannot be empty.
    async fn playlist_rows_at(
        &self,
        path: &str,
        offset: Option<usize>,
    ) -> Result<(Vec<Track>, Option<String>, Option<u32>)> {
        let limit = PAGE.to_string();
        let offset = offset.map(|offset| offset.to_string());
        let mut query = vec![
            ("limit", limit.as_str()),
            ("include[songs]", "artists,albums"),
            ("include[library-songs]", "catalog,albums,artists"),
        ];
        if let Some(offset) = offset.as_deref() {
            query.push(("offset", offset));
        }
        let body = self.get(path, &query).await?;
        let outline = wire::outline(&body);
        let tracks =
            outline.read(&|row: &Resource<'_>| wire::playlist_track(row, &self.root_genre));
        let next = outline
            .next
            .as_str()
            .map(|next| next.trim_start_matches("/v1").to_owned());
        let total = outline
            .meta
            .total
            .as_u64()
            .and_then(|total| u32::try_from(total).ok());
        Ok((tracks, next, total))
    }

    /// Every row of one of the listener's playlists, with the id its page shows. Fails when Apple
    /// counts more rows than it lists, so a write of the whole order never drops one.
    async fn playlist_rows(&self, path: &str) -> Result<Vec<PlaylistRow>> {
        let limit = PAGE.to_string();
        let mut rows = Vec::new();
        let mut total = None;
        for page in 0..PAGES {
            let offset = (page * PAGE).to_string();
            let body = self
                .get(
                    path,
                    &[
                        ("limit", &limit),
                        ("offset", &offset),
                        ("include[songs]", "artists,albums"),
                        ("include[library-songs]", "catalog,albums,artists"),
                    ],
                )
                .await
                .context("cannot load the playlist")?;
            let outline = wire::outline(&body);
            total = outline.meta.total.as_u64().or(total);
            for row in outline.rows() {
                let (Some(id), Some(kind)) = (row.id.as_str(), row.kind.as_str()) else {
                    bail!("apple listed a playlist row with no id");
                };
                rows.push(PlaylistRow {
                    id: id.to_owned(),
                    kind: kind.to_owned(),
                    shown: wire::playlist_track(&row, &self.root_genre)
                        .and_then(|track| track.id)
                        .map(|id| id.to_string()),
                });
            }
            if outline.data.is_empty() || !outline.next.is_present() {
                break;
            }
        }
        if let Some(total) = total
            && total != rows.len() as u64
        {
            bail!(
                "apple counts {total} rows in the playlist but listed {}",
                rows.len()
            );
        }
        Ok(rows)
    }

    /// The catalog id of an artist, looked up through the library when `artist_id` is a
    /// library id. Fails for a library artist the catalog has no page for.
    pub(crate) async fn catalog_artist(&self, artist_id: &str) -> Result<String> {
        if !Self::is_mine(artist_id) {
            return Ok(artist_id.to_owned());
        }
        let body = self
            .get(
                &format!("/me/library/artists/{}", escape::component(artist_id)),
                &[("include", "catalog")],
            )
            .await?;
        wire::answer::<IgnoredAny>(&body)
            .data
            .first()
            .and_then(wire::catalog)
            .and_then(|found| found.id.as_str())
            .map(str::to_owned)
            .context("this library artist has no page in the catalog")
    }

    /// Whether an id belongs to the listener's own library rather than the catalog.
    pub(crate) fn is_mine(id: &str) -> bool {
        let mut letters = id.chars();
        matches!(letters.next(), Some('i' | 'l' | 'r' | 'p')) && letters.next() == Some('.')
    }

    /// Whether an id names a station, read here as a playlist that never ends: an editorial
    /// station (`ra.978194965`) or a listener's own (`ra.u-…`).
    pub(crate) fn is_station(id: &str) -> bool {
        id.starts_with("ra.")
    }

    /// A station's name and picture, as the playlist its page is drawn as. Apple lists editorial
    /// stations in the catalog but may not list a listener's own, so a station it does not
    /// describe still opens, under a plain name and with no picture of its own.
    async fn station_about(&self, station_id: &str) -> Playlist {
        let path = self.catalog(&format!("/stations/{}", escape::component(station_id)));
        let found = match self.get(&path, &[]).await {
            Ok(body) => {
                let answered: wire::Answer = wire::answer(&body);
                answered.data.first().and_then(wire::station)
            }
            Err(error) => {
                log::debug!("apple: the catalog does not describe station {station_id}: {error:#}");
                None
            }
        };
        found.unwrap_or_else(|| Playlist {
            id: ItemId::provider(station_id),
            name: "Station".to_owned(),
            owner: "Apple Music".to_owned(),
            owner_id: "Apple Music".to_owned(),
            owned: false,
            collaborative: false,
            blend: false,
            public: true,
            cover: None,
            cover_origin: music::CoverOrigin::Unknown,
            track_count: 0,
            modified_at: None,
            read_only: true,
            revision: None,
        })
    }

    /// The next stretch of a station, a few requests long since Apple hands out ten tracks at a
    /// time. A station is free to come back to a song, so repeats within the stretch are dropped.
    async fn station_stretch(&self, station_id: &str) -> Result<Vec<Track>> {
        // A song's station, as recent plays list it, answers only once it is built again from
        // its song, which is what a track's radio does.
        if let Some(song) = station_id.strip_prefix(SONG_STATION) {
            let (tracks, _) = <Self as Radio>::track_radio(self, song, None).await?;
            return Ok(tracks);
        }
        let mut tracks = Vec::new();
        for _ in 0..STATION_PULLS {
            let more = self.station_tracks(station_id).await?;
            if more.is_empty() {
                break;
            }
            tracks.extend(more);
        }
        let mut seen = HashSet::new();
        tracks.retain(|track| track.id.as_ref().is_some_and(|id| seen.insert(id.clone())));
        log::debug!("apple: station {station_id} gave {} tracks", tracks.len());
        Ok(tracks)
    }

    /// Builds the station a track seeds and reads its first tracks.
    ///
    /// This is what the web player's autoplay calls, and the only way Apple hands out the
    /// contents of a station: `/songs/{id}/station` names one but lists nothing. The artists
    /// and albums are asked for along with the songs, since a station row names them in text
    /// only and a suggestion without ids leads nowhere.
    async fn seed_station(&self, track_id: &str) -> Result<(String, Vec<Track>)> {
        let limit = STATION.to_string();
        let body = self
            .post(
                "/me/stations/continuous",
                &[
                    ("with", "tracks"),
                    ("limit[results:tracks]", &limit),
                    ("include[songs]", "artists,albums"),
                ],
                Some(serde_json::json!({
                    "data": [{ "id": track_id, "type": "songs" }]
                })),
            )
            .await?;
        let answered: wire::Answer<wire::Seeded> = wire::answer(&body);
        let station = answered
            .results
            .station
            .id
            .as_str()
            .context("apple built no station for that track")?
            .to_owned();
        let tracks = answered
            .results
            .tracks
            .iter()
            .filter_map(|row| wire::song(row, &self.root_genre))
            .collect();
        Ok((station, tracks))
    }

    /// The next stretch of a station. A station never ends, so this can be asked again as long
    /// as the queue needs filling.
    async fn station_tracks(&self, station: &str) -> Result<Vec<Track>> {
        let limit = STATION.to_string();
        let body = self
            .post(
                &format!("/me/stations/next-tracks/{}", escape::component(station)),
                &[("limit", &limit), ("include[songs]", "artists,albums")],
                None,
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        Ok(answered
            .data
            .iter()
            .filter_map(|row| wire::song(row, &self.root_genre))
            .collect())
    }

    /// The station this client is part way through, if it was seeded by `track_id`.
    fn playing_station(&self, track_id: &str) -> Option<String> {
        let held = self.station.lock().ok()?;
        held.as_ref()
            .filter(|(seed, _)| seed == track_id)
            .map(|(_, station)| station.clone())
    }

    fn remember_station(&self, track_id: &str, station: &str) {
        if let Ok(mut held) = self.station.lock() {
            *held = Some((track_id.to_owned(), station.to_owned()));
        }
    }

    /// A Listen Now shelf in full, the page the web player opens from the shelf's heading.
    /// Apple answers with the group's rows, or for a group it splits by week with smaller
    /// groups of them: the ones Apple titles become shelves of their own, and the untitled ones
    /// after them one shelf of everything earlier.
    async fn listen_now_shelf(&self, shelf: &str) -> Result<GenreDetail> {
        let path = format!(
            "/me/recommendations/{}/view/see-all",
            escape::component(shelf)
        );
        let timezone = utc_offset();
        let body = self
            .get(
                &path,
                &[
                    ("name", "listen-now"),
                    ("platform", "web"),
                    ("timezone", &timezone),
                    ("types", LISTEN_NOW_TYPES),
                    ("with", "library"),
                    ("include[personal-recommendation]", "contents"),
                    ("limit[contents]", SEE_ALL_LIMIT),
                    ALBUM_ARTISTS,
                    TRACK_COUNT,
                ],
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        let group = answered
            .data
            .first()
            .context("Apple Music has no page for this shelf")?;
        let name = group_title(group).unwrap_or_default().to_owned();

        let mut sections = Vec::new();
        let mut earlier = Vec::new();
        for part in group.relationships.contents.rows() {
            if part.kind.as_str() != Some("personal-recommendation") {
                continue;
            }
            let items = group_items(part);
            match group_title(part) {
                Some(title) if !items.is_empty() => sections.push(GenreSection {
                    title: title.to_owned(),
                    items,
                    more: None,
                }),
                _ => earlier.extend(items),
            }
        }
        // A group of plain rows has no parts, and its rows are the whole page.
        let (title, rest) = match sections.is_empty() && earlier.is_empty() {
            true => (name.clone(), group_items(group)),
            false => (EARLIER.to_owned(), earlier),
        };
        if !rest.is_empty() {
            sections.push(GenreSection {
                title,
                items: rest,
                more: None,
            });
        }

        Ok(GenreDetail {
            name,
            featured: Vec::new(),
            sections,
        })
    }

    /// The page the web player calls New: the picks of the carousel at its top, then the
    /// editors' shelves of new releases, new songs and updated playlists for the storefront. A
    /// shelf with nothing Sonora can show is left out.
    async fn editors_page(&self) -> Result<GenreDetail> {
        let path = format!(
            "/editorial/{}/groupings",
            escape::component(&self.storefront)
        );
        let body = self
            .get(
                &path,
                &[
                    ("name", "music"),
                    ("platform", "web"),
                    ("art[url]", "f"),
                    ("include[albums]", "artists"),
                    ("include[songs]", "artists,albums"),
                ],
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        let shelves = answered
            .data
            .first()
            .and_then(|grouping| grouping.relationships.tabs.rows().first())
            .map(|tab| tab.relationships.children.rows())
            .unwrap_or_default();
        let sections = shelves
            .iter()
            .filter_map(|shelf| {
                let title = wire::text(&shelf.attributes.as_ref()?.name)?;
                let items: Vec<GenreItem> = shelf
                    .relationships
                    .contents
                    .rows()
                    .iter()
                    .filter_map(|row| match row.kind.as_str() {
                        Some("albums") => wire::album(row).map(GenreItem::Album),
                        Some("playlists") => wire::playlist(row).map(GenreItem::Playlist),
                        Some("songs") => wire::song(row, &self.root_genre).map(GenreItem::Track),
                        _ => None,
                    })
                    .collect();
                (!items.is_empty()).then_some(GenreSection {
                    title,
                    items,
                    more: None,
                })
            })
            .collect::<Vec<_>>();
        // The carousel at the top is a shelf of shelves: each of its children names one pick
        // and the badge over it. A pick Sonora cannot open, such as a link, is left out.
        let featured = shelves
            .iter()
            .flat_map(|shelf| shelf.relationships.children.rows())
            .filter_map(|pick| {
                let badge = wire::text(&pick.attributes.as_ref()?.design_badge)?;
                let row = pick.relationships.contents.rows().first()?;
                let item = match row.kind.as_str() {
                    Some("albums") => wire::album(row).map(GenreItem::Album),
                    Some("playlists") => wire::playlist(row).map(GenreItem::Playlist),
                    _ => None,
                }?;
                Some(music::Featured { badge, item })
            })
            .collect::<Vec<_>>();
        log::debug!(
            "apple: the new page has {} picks and {} shelves",
            featured.len(),
            sections.len()
        );
        Ok(GenreDetail {
            name: String::new(),
            featured,
            sections,
        })
    }

    /// Charts for the whole storefront or one genre, as sections a page can draw.
    async fn charts(&self, genre: Option<&str>) -> Result<Vec<GenreSection>> {
        let limit = "12";
        let mut query = vec![
            ("types", "songs,albums,playlists"),
            ("limit", limit),
            ("include[songs]", "artists,albums"),
            ALBUM_ARTISTS,
            TRACK_COUNT,
        ];
        if let Some(genre) = genre {
            query.push(("genre", genre));
        }
        let body = self.get(&self.catalog("/charts"), &query).await?;
        let answered: wire::Answer<wire::Charts> = wire::answer(&body);
        let charts = &answered.results;
        let mut sections = Vec::new();
        for (kind, title, charts) in [
            ("playlists", "Top playlists", &charts.playlists),
            ("albums", "Top albums", &charts.albums),
            ("songs", "Top songs", &charts.songs),
        ] {
            let items: Vec<GenreItem> = charts
                .iter()
                .flat_map(wire::Relation::rows)
                .filter_map(|row| match kind {
                    "playlists" => wire::playlist(row).map(GenreItem::Playlist),
                    "songs" => wire::song(row, &self.root_genre).map(GenreItem::Track),
                    _ => wire::album(row).map(GenreItem::Album),
                })
                .collect();
            if !items.is_empty() {
                sections.push(GenreSection {
                    title: title.to_owned(),
                    items,
                    more: None,
                });
            }
        }
        Ok(sections)
    }

    /// Fetches an artist page from the catalog.
    async fn catalog_artist_page(&self, id: &str) -> Result<Artist> {
        let body = self
            .get(
                &self.catalog(&format!("/artists/{}", escape::component(id))),
                &[
                    (
                        "views",
                        "top-songs,full-albums,live-albums,compilation-albums,singles,latest-release",
                    ),
                    ("include[songs]", "artists,albums"),
                    ALBUM_ARTISTS,
                    ("extend", "artistBio,editorialArtwork"),
                ],
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        answered
            .data
            .first()
            .and_then(|row| wire::artist(row, &self.root_genre))
            .with_context(|| format!("cannot read the apple artist {id}"))
    }

    /// Fetches an artist page for a library artist, falling back to a pure library view if
    /// the artist is not linked to Apple's catalog.
    async fn library_artist_page(&self, artist_id: &str) -> Result<Artist> {
        let body = self
            .get(
                &format!("/me/library/artists/{}", escape::component(artist_id)),
                &[
                    ("include", "catalog,albums"),
                    ("include[library-albums]", "catalog,artists,tracks"),
                    ALBUM_ARTISTS,
                ],
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        let found = answered
            .data
            .first()
            .with_context(|| format!("apple music has no artist {artist_id}"))?;
        let Some(catalog_id) = wire::catalog(found).and_then(|catalog| catalog.id.as_str()) else {
            return wire::library_artist_page(found, &self.root_genre)
                .with_context(|| format!("cannot read the apple artist {artist_id}"));
        };
        let library_albums: Vec<Album> = found
            .relationships
            .albums
            .rows()
            .iter()
            .filter_map(wire::library_album)
            .collect();
        let mut artist = self.catalog_artist_page(catalog_id).await?;
        if artist.top_tracks.is_empty() {
            artist.top_tracks = found
                .relationships
                .albums
                .rows()
                .iter()
                .flat_map(|album| album.relationships.tracks.rows())
                .filter_map(|row| wire::library_song(row, &self.root_genre))
                .collect();
        }
        artist.albums = wire::merge_albums(artist.albums, library_albums);
        Ok(artist)
    }

    /// Every library-only release the listener uploaded or synced, from a walk of the whole
    /// album library. A walk that fails yields none, since these only add to a page.
    pub(crate) async fn uploaded_albums(&self) -> Vec<Album> {
        match self
            .walk(ALBUMS, PAGE, ALBUMS_QUERY, wire::library_album)
            .await
        {
            Ok(albums) => albums
                .into_iter()
                .filter(|album| Self::is_mine(album.id.as_str()))
                .collect(),
            Err(error) => {
                log::warn!("apple: cannot walk library albums: {error:#}");
                Vec::new()
            }
        }
    }
}

#[async_trait]
impl MusicApi for AppleClient {
    fn share_url(&self, kind: MediaKind, id: &str) -> Option<String> {
        let part = match kind {
            MediaKind::Track => "song",
            MediaKind::Album => "album",
            MediaKind::Artist => "artist",
            MediaKind::Playlist if Self::is_station(id) => "station",
            MediaKind::Playlist => "playlist",
        };
        // A library id means nothing to anyone else.
        match Self::is_mine(id) {
            true => None,
            false => Some(format!(
                "https://music.apple.com/{}/{part}/{}",
                escape::component(&self.storefront),
                escape::component(id)
            )),
        }
    }

    /// The account, named and pictured from the listener's Apple Music profile when they have
    /// one; otherwise the service name with no picture. A missing profile never fails sign-in.
    async fn profile(&self) -> Result<UserProfile> {
        let body = match self.get("/me/social-profile", &[]).await {
            Ok(body) => body,
            // No social profile on the account: the service name and no picture still sign in.
            Err(error) => {
                log::debug!("apple: no social profile for this account: {error:#}");
                String::new()
            }
        };
        let social: wire::Answer = wire::answer(&body);
        let attributes = social.data.first().and_then(|row| row.attributes.as_ref());
        let display_name = attributes
            .and_then(|attributes| wire::text(&attributes.name))
            .unwrap_or_else(|| "Apple Music".to_owned());
        let avatar = attributes.and_then(|attributes| wire::artwork(attributes, wire::ART));
        Ok(UserProfile {
            id: self.storefront.to_string(),
            display_name,
            avatar,
        })
    }

    async fn search(&self, query: &str) -> Result<Vec<Track>> {
        let limit = HITS.to_string();
        let body = self
            .get(
                &self.catalog("/search"),
                &[
                    ("term", query),
                    ("types", "songs"),
                    ("limit", &limit),
                    ("include[songs]", "artists,albums"),
                ],
            )
            .await?;
        let answered: wire::Answer<wire::Search> = wire::answer(&body);
        Ok(answered
            .results
            .songs
            .rows()
            .iter()
            .filter_map(|row| wire::song(row, &self.root_genre))
            .collect())
    }

    async fn search_albums(&self, query: &str) -> Result<Vec<Album>> {
        let limit = HITS.to_string();
        let body = self
            .get(
                &self.catalog("/search"),
                &[
                    ("term", query),
                    ("types", "albums"),
                    ("limit", &limit),
                    ALBUM_ARTISTS,
                ],
            )
            .await?;
        let answered: wire::Answer<wire::Search> = wire::answer(&body);
        Ok(answered
            .results
            .albums
            .rows()
            .iter()
            .filter_map(wire::album)
            .collect())
    }

    async fn search_artists(&self, query: &str) -> Result<Vec<SavedArtist>> {
        let limit = HITS.to_string();
        let body = self
            .get(
                &self.catalog("/search"),
                &[("term", query), ("types", "artists"), ("limit", &limit)],
            )
            .await?;
        let answered: wire::Answer<wire::Search> = wire::answer(&body);
        Ok(answered
            .results
            .artists
            .rows()
            .iter()
            .filter_map(wire::similar_artist)
            .collect())
    }

    async fn search_playlists(&self, query: &str) -> Result<Vec<Playlist>> {
        let limit = HITS.to_string();
        let body = self
            .get(
                &self.catalog("/search"),
                &[
                    ("term", query),
                    ("types", "playlists"),
                    ("limit", &limit),
                    TRACK_COUNT,
                ],
            )
            .await?;
        let answered: wire::Answer<wire::Search> = wire::answer(&body);
        Ok(answered
            .results
            .playlists
            .rows()
            .iter()
            .filter_map(wire::playlist)
            .collect())
    }

    /// Every kind in one catalog request. Apple counts requests against the web player's token,
    /// and four searches per query were enough to draw a 429 while typing.
    async fn search_all(&self, query: &str) -> Found {
        let limit = HITS.to_string();
        let body = self
            .get(
                &self.catalog("/search"),
                &[
                    ("term", query),
                    ("types", "songs,albums,playlists,artists"),
                    ("limit", &limit),
                    ("include[songs]", "artists,albums"),
                    ALBUM_ARTISTS,
                    TRACK_COUNT,
                ],
            )
            .await;
        let body = match body {
            Ok(body) => body,
            Err(error) => return Found::failed(error),
        };
        let answered: wire::Answer<wire::Search> = wire::answer(&body);
        let results = &answered.results;
        Found {
            tracks: Ok(results
                .songs
                .rows()
                .iter()
                .filter_map(|row| wire::song(row, &self.root_genre))
                .collect()),
            albums: Ok(results
                .albums
                .rows()
                .iter()
                .filter_map(wire::album)
                .collect()),
            playlists: Ok(results
                .playlists
                .rows()
                .iter()
                .filter_map(wire::playlist)
                .collect()),
            artists: Ok(results
                .artists
                .rows()
                .iter()
                .filter_map(wire::similar_artist)
                .collect()),
            mixed: None,
        }
    }

    /// The one catalog request answers every kind at once, so nothing lands early.
    async fn search_with_preview(
        &self,
        query: &str,
        _preview: tokio::sync::mpsc::Sender<SearchPart>,
    ) -> Found {
        self.search_all(query).await
    }

    /// A catalog song or library song, with its artists and album so both are somewhere to go.
    async fn track(&self, track_id: &str) -> Result<Track> {
        if Self::is_mine(track_id) {
            let body = self
                .get(
                    &format!("/me/library/songs/{}", escape::component(track_id)),
                    SONGS_QUERY,
                )
                .await?;
            let answered: wire::Answer = wire::answer(&body);
            let found = answered
                .data
                .first()
                .with_context(|| format!("apple music has no song {track_id}"))?;
            return wire::library_song(found, &self.root_genre)
                .with_context(|| format!("cannot read the apple song {track_id}"));
        }
        let body = self
            .get(
                &self.catalog(&format!("/songs/{}", escape::component(track_id))),
                &[("include[songs]", "artists,albums")],
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        let found = answered
            .data
            .first()
            .with_context(|| format!("apple music has no song {track_id}"))?;
        wire::song(found, &self.root_genre)
            .with_context(|| format!("cannot read the apple song {track_id}"))
    }

    /// A catalog song's credits sheet. A library song reads the sheet of the catalog song it
    /// plays as, and an upload with no catalog copy gets none.
    async fn credits(&self, track_id: &str) -> Result<Vec<music::Credit>> {
        let catalog_id = match Self::is_mine(track_id) {
            true => {
                let path = format!("/me/library/songs/{}", escape::component(track_id));
                let body: Value = serde_json::from_str(&self.get(&path, &[]).await?)
                    .context("cannot read the apple library song")?;
                let Some(id) = body
                    .pointer("/data/0/attributes/playParams/catalogId")
                    .and_then(Value::as_str)
                else {
                    return Ok(Vec::new());
                };
                id.to_owned()
            }
            false => track_id.to_owned(),
        };
        let path = self.catalog(&format!(
            "/songs/{}/credits",
            escape::component(&catalog_id)
        ));
        Ok(crate::credits::credits(&self.get(&path, &[]).await?))
    }

    /// Reports a play to Apple's play-activity service, so the track reaches the account's
    /// recently played on every device. It mirrors the web player's `JSPLAY` PLAY_START event;
    /// only a catalog id counts, and a failure is logged and dropped, never breaking playback.
    ///
    /// The field shape is read off music.apple.com's MusicKit rather than documented: the
    /// service silently drops a beacon missing the tokens and client identity it expects.
    async fn report_play(&self, track_id: &str, playlist_id: Option<&str>) -> Result<()> {
        if Self::is_mine(track_id) {
            return Ok(());
        }
        // Only a numeric catalog id names anything the catalog history keeps.
        if track_id.parse::<u64>().is_err() {
            return Ok(());
        }
        // Duration and album container come from one catalog lookup; a failed lookup still sends.
        let song = self
            .get(
                &self.catalog(&format!("/songs/{}", escape::component(track_id))),
                &[
                    ("include[songs]", "albums"),
                    ("fields[songs]", "durationInMillis"),
                    ("fields[albums]", "url"),
                ],
            )
            .await
            .unwrap_or_default();
        let answered: wire::Answer = wire::answer(&song);
        let data = answered.data.first();
        let duration = data
            .and_then(|song| song.attributes.as_ref())
            .and_then(|attributes| attributes.duration_in_millis.as_u64())
            .unwrap_or(0);
        let album = data
            .and_then(|song| song.relationships.albums.rows().first())
            .and_then(|album| album.id.as_str());
        // MusicKit mints a persistent id per play; a random 64-bit hex stands in the same way.
        let persistent = format!("{:016x}", fastrand::u64(..));
        let mut item = serde_json::json!({
            "build-version": BEACON_BUILD,
            "developer-token": self.bearer.as_ref(),
            // PLAY_START is event type 1 in the web player's enum; the beacon that lands the play.
            "event-type": 1,
            "event-reason-hint-type": 1,
            "type": 1,
            // A subscription stream reports its catalog id under `subscription-adam-id`.
            "ids": { "subscription-adam-id": track_id },
            "internal-build": false,
            "media-type": 0,
            "media-duration-in-milliseconds": duration,
            "milliseconds-since-play": 1,
            "offline": false,
            "persistent-id": persistent,
            "play-mode": {
                "auto-play-mode": 1,
                "repeat-play-mode": 1,
                "shuffle-play-mode": 1,
            },
            "private-enabled": false,
            "sb-enabled": true,
            "siri-initiated": false,
            "source-type": 16,
            "start-position-in-milliseconds": 0,
            "store-front": self.storefront.as_ref(),
            "user-agent": BEACON_AGENT,
            "user-token": self.user_token.as_ref(),
            "utc-offset-in-seconds": 0,
        });
        // The playlist or station a play came from wins over its album, which is reported only
        // without one.
        if let Some((kind, ids)) = self.playlist_container(playlist_id).await {
            item["container-type"] = serde_json::json!(kind);
            item["container-ids"] = ids;
        } else if let Some(album) = album {
            item["container-type"] = serde_json::json!(CONTAINER_ALBUM);
            item["container-ids"] = serde_json::json!({ "album-adam-id": album });
        }
        let body = serde_json::json!({
            "client_id": "JSCLIENT",
            "event_type": "JSPLAY",
            "data": [item],
        });
        self.play_activity(&body).await
    }

    /// The account's recently played songs across every device, newest first. Only songs are
    /// kept; stations and music videos the list can also carry are dropped.
    async fn recently_played(&self) -> Result<Vec<Track>> {
        let body = self
            .get(
                "/me/recent/played/tracks",
                &[
                    ("limit", "30"),
                    ("include[songs]", "artists,albums"),
                    ("types", "songs"),
                ],
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        Ok(answered
            .data
            .iter()
            .filter_map(|row| wire::song(row, &self.root_genre))
            .collect())
    }

    /// The songs the listener has added, uploads included. A second copy of a catalog song
    /// keeps its library id so the two stay apart.
    async fn all_tracks(&self) -> Result<Vec<Track>> {
        let songs = wire::LibrarySongs::default();
        self.walk(SONGS, PAGE, SONGS_QUERY, |row| {
            songs.read(row, &self.root_genre)
        })
        .await
    }

    async fn all_tracks_paged(&self) -> Result<Pages<Track>> {
        let root = self.root_genre.clone();
        let songs = wire::LibrarySongs::default();
        Ok(self.paged(SONGS, PAGE, SONGS_QUERY, move |row| songs.read(row, &root)))
    }

    async fn all_albums(&self) -> Result<Vec<Album>> {
        self.walk(ALBUMS, PAGE, ALBUMS_QUERY, wire::library_album)
            .await
    }

    async fn all_albums_paged(&self) -> Result<Pages<Album>> {
        Ok(self.paged(ALBUMS, PAGE, ALBUMS_QUERY, wire::library_album))
    }

    /// Every artist with music in the library. Apple derives this list itself from the songs
    /// and albums added, so there is no adding to it directly.
    async fn all_artists(&self) -> Result<Vec<SavedArtist>> {
        self.walk(ARTISTS, PAGE, CATALOG_QUERY, wire::saved_artist)
            .await
    }

    async fn all_artists_paged(&self) -> Result<Pages<SavedArtist>> {
        Ok(self.paged(ARTISTS, PAGE, CATALOG_QUERY, wire::saved_artist))
    }

    /// The favorite songs: the library songs the listener has rated, read the same way as the
    /// albums and artists. The rating is the source of truth, not the Favorite Songs playlist,
    /// which only exists while the account adds favorites to its library.
    async fn saved_tracks(&self) -> Result<Vec<Track>> {
        let read = wire::LibrarySongs::default();
        let songs = self
            .walk(SONGS, PAGE, SONGS_QUERY, |row| {
                Some((library_id(row)?, read.read(row, &self.root_genre)?))
            })
            .await?;
        self.rated("songs", RATED_SONGS, songs).await
    }

    /// The favorite albums: the library albums the listener has rated, since a favorite is a
    /// personal rating and a rating only exists on a library resource. An album favorited from
    /// the catalog without being added is therefore not here.
    async fn saved_albums(&self) -> Result<Vec<Album>> {
        let albums = self
            .walk(ALBUMS, PAGE, ALBUMS_QUERY, |row| {
                Some((library_id(row)?, wire::library_album(row)?))
            })
            .await?;
        self.rated("albums", RATED_ALBUMS, albums).await
    }

    /// The favorite artists, read the same way as the albums.
    async fn saved_artists(&self) -> Result<Vec<SavedArtist>> {
        let artists = self
            .walk(ARTISTS, PAGE, CATALOG_QUERY, |row| {
                Some((library_id(row)?, wire::saved_artist(row)?))
            })
            .await?;
        self.rated("artists", RATED_ARTISTS, artists).await
    }

    async fn playlists(&self) -> Result<Vec<Playlist>> {
        self.walk("/me/library/playlists", PAGE, &[TRACK_COUNT], |row| {
            wire::library_playlist(row, OWNER)
        })
        .await
    }

    async fn set_track_saved(&self, track_id: &str, saved: bool) -> Result<()> {
        self.favorite("songs", track_id, saved).await
    }

    async fn set_album_saved(&self, album_id: &str, saved: bool) -> Result<()> {
        self.favorite("albums", album_id, saved).await
    }

    async fn set_artist_saved(&self, artist_id: &str, saved: bool) -> Result<()> {
        self.favorite("artists", artist_id, saved).await
    }

    async fn album(&self, album_id: &str) -> Result<AlbumDetail> {
        let (path, query): (String, Vec<(&str, &str)>) = match Self::is_mine(album_id) {
            true => (
                format!("/me/library/albums/{}", escape::component(album_id)),
                vec![
                    ("include", "tracks,catalog,artists"),
                    ALBUM_ARTISTS,
                    ("include[library-songs]", "catalog,artists,albums"),
                    ("include[songs]", "artists,albums"),
                ],
            ),
            false => (
                self.catalog(&format!("/albums/{}", escape::component(album_id))),
                vec![
                    ("include", "tracks,artists"),
                    ("include[songs]", "artists,albums"),
                ],
            ),
        };
        let body = self.get(&path, &query).await?;
        let answered: wire::Answer = wire::answer(&body);
        let found = answered
            .data
            .first()
            .context("apple music has no such album")?;
        // A library album's own rows are library songs; a catalog album's are catalog songs.
        let mut tracks: Vec<_> = found
            .relationships
            .tracks
            .rows()
            .iter()
            .filter_map(|row| match row.kind.as_str() {
                Some("library-songs") => wire::library_song(row, &self.root_genre),
                _ => wire::song(row, &self.root_genre),
            })
            .collect();
        let album = match Self::is_mine(album_id) {
            true => wire::library_album(found).or_else(|| wire::album(found)),
            false => wire::album(found),
        };
        let album = album.context("cannot read the apple album")?;
        album.date_tracks(&mut tracks);
        // A pre-added album sits in the library, and only its catalog copy says it is not out yet.
        let release_at = wire::release_at(match Self::is_mine(album_id) {
            true => wire::catalog_album(found).unwrap_or(found),
            false => found,
        });
        let mut detail = AlbumDetail {
            album,
            tracks,
            release_at,
        };
        detail.hold_unreleased();
        Ok(detail)
    }

    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        Ok(self.album(album_id).await?.tracks)
    }

    async fn album_catalogue(
        &self,
        album_id: &str,
        artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        recommend::album_catalogue(self, album_id, artist_id).await
    }

    async fn artist(&self, artist_id: &str) -> Result<Artist> {
        match Self::is_mine(artist_id) {
            true => self.library_artist_page(artist_id).await,
            false => self.catalog_artist_page(artist_id).await,
        }
    }

    async fn artist_catalogue(&self, artist_id: &str, _known: &[Track]) -> Result<ArtistCatalogue> {
        recommend::artist_catalogue(self, artist_id).await
    }

    async fn artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        recommend::artist_tracks(self, artist_id).await
    }

    async fn artist_profile(&self, artist_id: &str) -> Result<ArtistProfile> {
        let id = self.catalog_artist(artist_id).await?;
        let body = self
            .get(
                &self.catalog(&format!("/artists/{}", escape::component(&id))),
                &[("extend", "artistBio")],
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        answered
            .data
            .first()
            .and_then(wire::artist_profile)
            .with_context(|| format!("cannot read the apple artist {artist_id}"))
    }

    /// Portraits for a batch of artists, which the library pages draw beside their names.
    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>> {
        let mut found = HashMap::new();
        for batch in ids
            .iter()
            .filter(|id| !Self::is_mine(id))
            .collect::<Vec<_>>()
            .chunks(PORTRAITS)
        {
            let joined = batch
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>()
                .join(",");
            let body = self
                .get(&self.catalog("/artists"), &[("ids", &joined)])
                .await?;
            let answered: wire::Answer = wire::answer(&body);
            for row in &answered.data {
                let Some(id) = row.id.as_str() else {
                    continue;
                };
                if let Some(art) = row
                    .attributes
                    .as_ref()
                    .and_then(|attributes| wire::artwork(attributes, wire::ART))
                {
                    found.insert(id.to_owned(), art);
                }
            }
        }
        Ok(found)
    }

    /// A playlist, or a station wearing a playlist's id. A station's page is only its name and
    /// picture, as in Apple's own app: what it plays is decided as it plays, through
    /// `collection_radio`, so no list could say what comes.
    async fn playlist(&self, playlist_id: &str) -> Result<PlaylistDetail> {
        if Self::is_station(playlist_id) {
            return Ok(PlaylistDetail {
                playlist: self.station_about(playlist_id).await,
                tracks: Vec::new(),
                continuation: None,
            });
        }
        let mine = Self::is_mine(playlist_id);
        let path = match mine {
            true => format!("/me/library/playlists/{}", escape::component(playlist_id)),
            false => self.catalog(&format!("/playlists/{}", escape::component(playlist_id))),
        };
        let playlist = {
            let body = self.get(&path, &[TRACK_COUNT]).await?;
            let answered: wire::Answer = wire::answer(&body);
            let found = answered
                .data
                .first()
                .context("apple music has no such playlist")?;
            match mine {
                true => wire::library_playlist(found, OWNER),
                false => wire::playlist(found),
            }
            .context("cannot read the apple playlist")?
        };
        let tracks_path = format!("{path}/tracks");
        let (mut tracks, mut continuation, mut total) = self.playlist_page(&tracks_path).await?;
        // Apple's library sometimes answers a playlist with rows with a 404 that reads as an
        // empty playlist, and asking again lists the rows.
        let mut tried = 0;
        while tracks.is_empty() && playlist.track_count > 0 && tried + 1 < TRIES {
            tokio::time::sleep(backoff(tried)).await;
            tried += 1;
            (tracks, continuation, total) = self.playlist_page(&tracks_path).await?;
        }
        // The total is what the header shows while the rest of a long playlist is still on its
        // way, so the count does not climb a page at a time.
        Ok(PlaylistDetail {
            playlist: Playlist {
                track_count: total.unwrap_or_else(|| playlist.track_count.max(tracks.len() as u32)),
                ..playlist
            },
            tracks,
            continuation,
        })
    }

    /// Every track of a playlist, paged the same way as a library listing rather than one
    /// `next` link at a time: a long playlist is hundreds of rows, and each page is a wait.
    /// The rows skip the listing memo, since startup reads every playlist at once and only the
    /// tracks read from them are used.
    async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>> {
        if Self::is_station(playlist_id) {
            return self.station_stretch(playlist_id).await;
        }
        let path = match Self::is_mine(playlist_id) {
            true => format!(
                "/me/library/playlists/{}/tracks",
                escape::component(playlist_id)
            ),
            false => self.catalog(&format!(
                "/playlists/{}/tracks",
                escape::component(playlist_id)
            )),
        };
        let walked = self
            .pages::<Track>(
                &path,
                PAGE,
                &[
                    ("include[songs]", "artists,albums"),
                    ("include[library-songs]", "catalog,albums,artists"),
                ],
                None,
            )
            .await
            .map(|bodies| {
                bodies.read(&|row: &Resource<'_>| wire::playlist_track(row, &self.root_genre))
            });
        match walked {
            Err(error) if error.is::<Missing>() => Ok(Vec::new()),
            walked => walked,
        }
    }

    /// The rest of a playlist from the link Apple handed back. Once a page names the total, every
    /// page behind it is asked for at once, [`FAN`] at a time, so a long library playlist costs
    /// two waits rather than one per page. A listing with no total goes on a page at a time.
    async fn playlist_continuation(
        &self,
        continuation: &str,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let (mut tracks, next, total) = self.playlist_rows_at(continuation, None).await?;
        let Some(next) = next else {
            return Ok((tracks, None));
        };
        let (Some(total), Some((path, from))) = (total, continuation_offset(&next)) else {
            return Ok((tracks, Some(next)));
        };
        let total = total as usize;
        let pages: Vec<_> = stream::iter((from..total).step_by(PAGE))
            .map(|offset| self.playlist_rows_at(path, Some(offset)))
            .buffered(FAN)
            .try_collect()
            .await?;
        for (rows, _, _) in pages {
            tracks.extend(rows);
        }
        Ok((tracks, None))
    }

    async fn playlist_covers(&self, playlist_id: &str, wanted: usize) -> Result<Vec<String>> {
        if Self::is_station(playlist_id) {
            if let Some(cover) = self.station_about(playlist_id).await.cover {
                return Ok(vec![cover]);
            }
            let tracks = self.station_stretch(playlist_id).await?;
            return Ok(music::distinct_covers(&tracks, wanted));
        }
        let path = match Self::is_mine(playlist_id) {
            true => format!(
                "/me/library/playlists/{}/tracks",
                escape::component(playlist_id)
            ),
            false => self.catalog(&format!(
                "/playlists/{}/tracks",
                escape::component(playlist_id)
            )),
        };
        let (tracks, _, _) = self.playlist_page(&path).await?;
        Ok(music::distinct_covers(&tracks, wanted))
    }

    /// Apple sometimes answers a create with 201 and a body that names no playlist, though the
    /// playlist was made. The id is then read from the library as the one owned playlist with
    /// this name added since just before the request, and more than one such playlist fails.
    async fn create_playlist(&self, name: &str) -> Result<String> {
        let asked = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs() as i64);
        let body = self
            .post(
                "/me/library/playlists",
                &[],
                Some(serde_json::json!({ "attributes": { "name": name } })),
            )
            .await?;
        let named = wire::answer::<IgnoredAny>(&body)
            .data
            .first()
            .and_then(|row| row.id.as_str())
            .map(str::to_owned);
        if let Some(id) = named {
            return Ok(id);
        }
        log::warn!(
            "apple: a new playlist was answered without an id, looking it up: {:.300}",
            body
        );
        let added: Vec<String> = self
            .walk("/me/library/playlists", PAGE, &[], |row| {
                let attributes = row.attributes.as_ref()?;
                let fresh = wire::moment(attributes.date_added.as_str())? >= asked - CLOCK_SKEW;
                let ours = attributes.can_edit.as_bool() == Some(true)
                    && attributes.name.as_str() == Some(name);
                (fresh && ours).then(|| row.id.as_str().map(str::to_owned))?
            })
            .await?;
        match <[String; 1]>::try_from(added) {
            Ok([id]) => Ok(id),
            Err(added) if added.is_empty() => bail!("apple music named no new playlist"),
            Err(_) => bail!("apple music named no new playlist, and several match its name"),
        }
    }

    async fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<()> {
        self.patch(
            &format!("/me/library/playlists/{}", escape::component(playlist_id)),
            serde_json::json!({ "attributes": { "name": name } }),
        )
        .await
    }

    async fn delete_playlist(&self, playlist_id: &str) -> Result<()> {
        self.delete(
            &format!("/me/library/playlists/{}", escape::component(playlist_id)),
            &[],
        )
        .await
    }

    async fn add_playlist_to_library(&self, playlist_id: &str) -> Result<()> {
        if Self::is_station(playlist_id) {
            bail!("apple music keeps no stations in the library");
        }
        self.post("/me/library", &[("ids[playlists]", playlist_id)], None)
            .await
            .map(|_| ())
    }

    async fn remove_playlist_from_library(&self, playlist_id: &str) -> Result<()> {
        if Self::is_station(playlist_id) {
            bail!("apple music keeps no stations in the library");
        }
        let id = match Self::is_mine(playlist_id) {
            true => Some(playlist_id.to_owned()),
            false => self.mine("playlists", playlist_id).await?,
        };
        match id {
            Some(id) => {
                self.delete(
                    &format!("/me/library/playlists/{}", escape::component(&id)),
                    &[],
                )
                .await
            }
            None => Ok(()),
        }
    }

    async fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        let kind = match Self::is_mine(track_id) {
            true => "library-songs",
            false => "songs",
        };
        self.post(
            &format!(
                "/me/library/playlists/{}/tracks",
                escape::component(playlist_id)
            ),
            &[],
            Some(serde_json::json!({
                "data": [{ "id": track_id, "type": kind }]
            })),
        )
        .await
        .map(|_| ())
    }

    /// Removing takes the playlist's own row id rather than the catalog id, so the playlist is
    /// read first to find which row carries this track. A row matches on its reporting id too,
    /// which is the id a song Apple delivered again is listed under.
    async fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        let limit = PAGE.to_string();
        let mut row = None;
        for page in 0..PAGES {
            let offset = (page * PAGE).to_string();
            let body = self
                .get(
                    &format!(
                        "/me/library/playlists/{}/tracks",
                        escape::component(playlist_id)
                    ),
                    &[("limit", &limit), ("offset", &offset)],
                )
                .await?;
            let outline = wire::outline(&body);
            row = outline
                .rows()
                .find(|row| {
                    let params = row
                        .attributes
                        .as_ref()
                        .and_then(|attributes| attributes.play_params.as_ref());
                    params.is_some_and(|params| {
                        params.catalog_id.as_str() == Some(track_id)
                            || params.reporting_id.as_str() == Some(track_id)
                            || params.id.as_str() == Some(track_id)
                    }) || row.id.as_str() == Some(track_id)
                })
                .and_then(|row| row.id.as_str().map(str::to_owned));
            if row.is_some() || outline.data.is_empty() || !outline.next.is_present() {
                break;
            }
        }
        let Some(row) = row else {
            bail!("that track is not in the playlist any more");
        };
        self.delete(
            &format!(
                "/me/library/playlists/{}/tracks",
                escape::component(playlist_id)
            ),
            &[("ids[library-songs]", &row), ("mode", "all")],
        )
        .await
    }

    /// What Apple made for this listener: their recommendation groups, and the storefront
    /// charts underneath so the page is never empty.
    async fn home(&self) -> Result<HomeFeed> {
        let (mut sections, recents) = {
            let timezone = utc_offset();
            let body = self
                .get(
                    "/me/recommendations",
                    &[
                        ("name", "listen-now"),
                        ("platform", "web"),
                        ("timezone", &timezone),
                        ("types", LISTEN_NOW_TYPES),
                        ("with", "friendsMix,library,social"),
                        ("displayFilter[kind]", LISTEN_NOW_SHELVES),
                        ALBUM_ARTISTS,
                        TRACK_COUNT,
                    ],
                )
                .await?;
            let answered: wire::Answer = wire::answer(&body);
            let mut sections = Vec::new();
            let mut recents = Vec::new();
            for group in answered.data.iter().filter(|group| !is_new_releases(group)) {
                let title = group_title(group).unwrap_or("For you").to_owned();
                log_left_out(&title, group.relationships.contents.rows(), |kind| {
                    matches!(
                        kind,
                        "playlists" | "library-playlists" | "albums" | "library-albums" | "artists"
                    )
                });
                let items = group_items(group);
                match is_recents(group) {
                    true => recents = items,
                    false if !items.is_empty() => sections.push(GenreSection {
                        title,
                        items,
                        more: see_all(group),
                    }),
                    false => {}
                }
            }
            (sections, recents)
        };
        if sections.is_empty() {
            sections = self.charts(None).await.unwrap_or_default();
        }
        // Apple's own recently played group is a cached ranking that lags real plays, so the live
        // list fills the Recently played shelf and leads Quick picks, and the group only stands
        // in when that list cannot be read.
        let (containers, songs, added) = futures::join!(
            self.recent_items(),
            <Self as MusicApi>::recently_played(self),
            self.recently_added()
        );
        match added {
            Ok(items) if !items.is_empty() => sections.insert(
                past_mixes(&sections),
                GenreSection {
                    title: "home-recently-added".to_owned(),
                    items,
                    more: None,
                },
            ),
            Ok(_) => {}
            Err(error) => log::warn!("apple: cannot load recently added: {error:#}"),
        }
        let containers = match containers {
            Ok(live) if !live.is_empty() => live,
            Ok(_) => recents,
            Err(error) => {
                log::warn!("apple: cannot load recently played: {error:#}");
                recents
            }
        };
        if !containers.is_empty() {
            sections.insert(
                0,
                GenreSection {
                    title: "home-recently-played".to_owned(),
                    items: containers.clone(),
                    more: None,
                },
            );
        }
        let songs = songs.unwrap_or_else(|error| {
            log::warn!("apple: cannot load recently played songs: {error:#}");
            Vec::new()
        });
        let listen_again = recent_mix(containers, songs);
        Ok(HomeFeed {
            listen_again,
            sections,
            ..HomeFeed::default()
        })
    }

    /// The genres of the storefront, without the root that parents them all.
    async fn genres(&self) -> Result<Vec<Genre>> {
        let genres = self
            .walk(&self.catalog("/genres"), PAGE, &[], |row| {
                let attributes = row.attributes.as_ref()?;
                // Every real genre hangs off "Music", which is not one itself.
                if !attributes.parent_id.is_present() {
                    return None;
                }
                Some(Genre {
                    id: ItemId::provider(row.id.as_str()?),
                    name: wire::text(&attributes.name)?,
                    cover: None,
                })
            })
            .await?;
        Ok(genres)
    }

    async fn genre(&self, genre_id: &str) -> Result<GenreDetail> {
        let body = self
            .get(
                &self.catalog(&format!("/genres/{}", escape::component(genre_id))),
                &[],
            )
            .await?;
        let name = wire::answer::<IgnoredAny>(&body)
            .data
            .first()
            .and_then(|row| row.attributes.as_ref())
            .and_then(|attributes| attributes.name.as_str())
            .unwrap_or_default()
            .to_owned();
        Ok(GenreDetail {
            name,
            featured: Vec::new(),
            sections: self.charts(Some(genre_id)).await?,
        })
    }

    /// The cover of the genre's top album, which Apple's genre list leaves out.
    async fn genre_cover(&self, genre_id: &str) -> Result<Option<String>> {
        let query = [("types", "albums"), ("limit", "1"), ("genre", genre_id)];
        let body = self.get(&self.catalog("/charts"), &query).await?;
        let answered: wire::Answer<wire::Charts> = wire::answer(&body);
        Ok(answered
            .results
            .albums
            .iter()
            .flat_map(wire::Relation::rows)
            .find_map(|row| wire::album(row)?.cover))
    }
}

#[async_trait]
impl NewReleases for AppleClient {
    async fn releases_since(
        &self,
        artist_ids: &[String],
        since: jiff::civil::Date,
        appearances: bool,
    ) -> Result<Vec<Result<(ArtistCatalogue, bool)>>> {
        let reads: Vec<_> = artist_ids
            .iter()
            .map(|id| recommend::artist_releases(self, id, since, appearances))
            .collect();
        Ok(stream::iter(reads)
            .buffered(RELEASES_AT_ONCE)
            .collect()
            .await)
    }
}

#[async_trait]
impl EndlessPlaylists for AppleClient {
    fn endless(&self, playlist_id: &str) -> bool {
        Self::is_station(playlist_id)
    }

    /// A station opened as a playlist, a stretch at a time. A station never ends, so the
    /// continuation is always there; the queue stops asking once stretches come back empty.
    async fn stretch(
        &self,
        playlist_id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        if !Self::is_station(playlist_id) {
            bail!("only a station plays on without end");
        }
        let tracks = self.station_stretch(playlist_id).await?;
        Ok((tracks, Some(playlist_id.to_owned())))
    }
}

#[async_trait]
impl EditorsPicks for AppleClient {
    async fn editors_picks(&self) -> Result<GenreDetail> {
        self.editors_page().await
    }
}

/// Looks the code up in the account's own storefront, so every song found can play there.
#[async_trait]
impl IsrcLookup for AppleClient {
    async fn by_isrc(&self, isrc: &Isrc) -> Result<Vec<Track>> {
        let body = self
            .get(
                &self.catalog("/songs"),
                &[
                    ("filter[isrc]", isrc.as_str()),
                    ("include", "artists,albums"),
                ],
            )
            .await
            .context("cannot look an isrc up on apple music")?;
        let answered: wire::Answer = wire::answer(&body);
        Ok(answered
            .data
            .iter()
            .filter_map(|row| wire::song(row, &self.root_genre))
            .collect())
    }
}

#[async_trait]
impl ShelfPages for AppleClient {
    async fn shelf_page(&self, shelf: &str) -> Result<GenreDetail> {
        self.listen_now_shelf(shelf).await
    }
}

#[async_trait]
impl Radio for AppleClient {
    /// The station a track seeds, as a queue's worth of tracks.
    ///
    /// Asked again for the same track, this carries on through the station it already built
    /// rather than starting another, so a queue that keeps being extended stays one station.
    /// Apple hands out ten tracks a time, and repeats are dropped because a station is free to
    /// come back to a song this queue already holds.
    async fn track_radio(
        &self,
        track_id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        if Self::is_mine(track_id) {
            return Ok((Vec::new(), None));
        }
        let mut tracks = Vec::new();
        let station = match self.playing_station(track_id) {
            Some(station) => station,
            None => {
                let (station, first) = self.seed_station(track_id).await?;
                self.remember_station(track_id, &station);
                tracks = first;
                station
            }
        };
        for _ in 0..STATION_PULLS {
            if tracks.len() >= STATION * STATION_PULLS {
                break;
            }
            let more = self.station_tracks(&station).await?;
            if more.is_empty() {
                break;
            }
            tracks.extend(more);
        }
        // A station is free to come back to a song, and the seed is already playing.
        let mut seen = HashSet::new();
        tracks.retain(|track| match track.provider_id() {
            Some(id) => id != track_id && seen.insert(id.to_owned()),
            None => false,
        });
        log::debug!("apple: station {station} gave {} tracks", tracks.len());
        Ok((tracks, None))
    }
}

#[async_trait]
impl Pins for AppleClient {
    /// The listener's pins in pin order, all of them pinned. The rest of the library is left
    /// out, and `set_pinned` takes anything else that can be pinned.
    async fn pin_targets(&self) -> Result<Vec<PinTarget>> {
        let limit = PAGE.to_string();
        let mut query = PINS_QUERY.to_vec();
        query.push(("limit", &limit));
        let body = self.get(PINS, &query).await?;
        let answered: wire::Answer = wire::answer(&body);
        let mut pins = wire::pins(&answered, OWNER);
        let count = answered.data.len();
        let mut links = self.remembered().links.clone();
        self.link_pins(&mut pins, &mut links).await;
        *self.remembered() = Pinned {
            ids: pins
                .iter()
                .map(|(id, target)| ((target.kind, target.id.clone()), id.clone()))
                .collect(),
            count,
            links,
        };
        Ok(pins.into_iter().map(|(_, target)| target).collect())
    }

    /// Pins or unpins through Apple's own pins, which only hold what is in the library. A pin
    /// already listed reuses its library id, and a catalog id is resolved to one. Anything not
    /// in the library comes back as `Outside`, and a pin past Apple's limit as `LimitReached`.
    async fn set_pinned(&self, kind: PinTargetKind, id: &str, pinned: bool) -> Result<PinOutcome> {
        let Some(library_kind) = wire::pin_kind(kind) else {
            return Ok(PinOutcome::Outside);
        };
        // Apple keeps no stations in the library, so a station is only ever pinned here.
        if Self::is_station(id) {
            return Ok(PinOutcome::Outside);
        }
        if pinned && self.remembered().count >= PIN_LIMIT {
            return Ok(PinOutcome::LimitReached);
        }
        let key = (kind, ItemId::provider(id));
        let listed = self.remembered().ids.get(&key).cloned();
        let item = match (listed, Self::is_mine(id), kind) {
            (Some(item), _, _) => Some(item),
            (None, true, _) => Some(id.to_owned()),
            (None, false, PinTargetKind::Artist) => self.library_artist(id).await?,
            (None, false, _) => self.mine(library_kind, id).await?,
        };
        let Some(item) = item else {
            return Ok(PinOutcome::Outside);
        };
        let path = format!("{PINS}/{item}");
        if !pinned {
            return self.delete(&path, &[]).await.map(|_| PinOutcome::Updated);
        }
        match self.post(&path, &[], None).await {
            Ok(_) => Ok(PinOutcome::Updated),
            // A pin made elsewhere since the last look can fill the list, so a refusal is
            // measured against a fresh one.
            Err(error) => match self.pin_targets().await {
                Ok(_) if self.remembered().count >= PIN_LIMIT => Ok(PinOutcome::LimitReached),
                _ => Err(error),
            },
        }
    }

    fn pins(&self, kind: PinTargetKind, _id: &str) -> bool {
        wire::pin_kind(kind).is_some()
    }
}

#[async_trait]
impl EditableLibrary for AppleClient {
    /// Adding works on a catalog id, so a library copy, such as the one an album page opened
    /// from a pin holds, is first looked up for the catalog id behind it. Apple then brings the
    /// same library copy back. Removing needs the library id, which only the catalog resource
    /// can point at, so it is one request to find and one to remove.
    async fn set_in_library(&self, kind: MediaKind, id: &str, present: bool) -> Result<()> {
        let kind = match kind {
            MediaKind::Track => "songs",
            MediaKind::Album => "albums",
            MediaKind::Artist => {
                bail!("apple music derives the library artists from the music added")
            }
            MediaKind::Playlist => bail!("a playlist joins the library through its own call"),
        };
        match present {
            true if Self::is_mine(id) => {
                let Some(catalog) = self.catalog_copy(kind, id).await? else {
                    bail!("apple music has no catalog copy of {id} to add back");
                };
                self.add(kind, &catalog).await
            }
            true => self.add(kind, id).await,
            false => {
                let mine = match Self::is_mine(id) {
                    true => Some(id.to_owned()),
                    false => self.mine(kind, id).await?,
                };
                match mine {
                    Some(mine) => {
                        self.delete(
                            &format!("/me/library/{kind}/{}", escape::component(&mine)),
                            &[],
                        )
                        .await
                    }
                    None => Ok(()),
                }
            }
        }
    }
}

#[async_trait]
impl PlaylistFolders for AppleClient {
    async fn playlist_outline(&self) -> Result<Vec<OutlineEntry>> {
        self.folder_entries(PLAYLISTS_ROOT).await
    }
}

#[async_trait]
impl FolderEdits for AppleClient {
    async fn create_folder(&self, name: &str, parent: Option<&ItemId>) -> Result<ItemId> {
        let mut body = serde_json::json!({ "attributes": { "name": name } });
        if let Some(parent) = parent {
            body["relationships"] = serde_json::json!({ "parent": folder_link(parent.as_str()) });
        }
        let answered = self
            .post("/me/library/playlist-folders", &[], Some(body))
            .await
            .context("cannot create the folder")?;
        wire::answer::<IgnoredAny>(&answered)
            .data
            .first()
            .and_then(|row| row.id.as_str())
            .map(ItemId::provider)
            .context("apple music named no new folder")
    }

    async fn rename_folder(&self, folder: &ItemId, name: &str) -> Result<()> {
        self.patch(
            &format!(
                "/me/library/playlist-folders/{}",
                escape::component(folder.as_str())
            ),
            serde_json::json!({ "attributes": { "name": name } }),
        )
        .await
        .context("cannot rename the folder")
    }

    async fn delete_folder(&self, folder: &ItemId) -> Result<()> {
        self.delete(
            &format!(
                "/me/library/playlist-folders/{}",
                escape::component(folder.as_str())
            ),
            &[],
        )
        .await
        .context("cannot delete the folder")
    }

    /// Points the entry's parent at `folder`, the one write Apple takes for it. The folder
    /// listings show the move only minutes later.
    async fn move_to_folder(&self, entry: &Filed, folder: Option<&ItemId>) -> Result<()> {
        let kind = match entry {
            Filed::Playlist(_) => "playlists",
            Filed::Folder(_) => "playlist-folders",
        };
        let path = format!(
            "/me/library/{kind}/{}/parent",
            escape::component(entry.id().as_str())
        );
        let folder = folder.map_or(PLAYLISTS_ROOT, ItemId::as_str);
        self.send(
            reqwest::Method::PUT,
            &path,
            &[],
            Some(folder_link(folder)),
            1,
        )
        .await
        .context("cannot move into the folder")
        .map(|_| ())
    }

    /// A playlist just added from the catalog keeps its catalog id until the library is read
    /// again, and Apple files only library ids.
    fn files(&self, entry: &Filed) -> bool {
        Self::is_mine(entry.id().as_str())
    }
}

impl AppleClient {
    /// What sits directly in the library folder `id`, each folder read in turn with what it
    /// holds. Read past the listing cache, so a folder changed in the Music app shows on the
    /// next library load.
    fn folder_entries<'a>(
        &'a self,
        id: &'a str,
    ) -> futures::future::BoxFuture<'a, Result<Vec<OutlineEntry>>> {
        Box::pin(async move {
            let path = format!(
                "/me/library/playlist-folders/{}/children",
                escape::component(id)
            );
            // Apple answers an empty folder with a 404
            let bodies = match self.pages::<()>(&path, PAGE, &[], None).await {
                Ok(bodies) => bodies,
                Err(error) if error.is::<Missing>() => return Ok(Vec::new()),
                Err(error) => return Err(error),
            };
            let rows = bodies.read(&|row| {
                let id = row.id.as_str()?.to_owned();
                let folder = row.kind.as_str()? == FOLDER_KIND;
                let name = wire::text(&row.attributes.as_ref()?.name).unwrap_or_default();
                Some((id, folder, name))
            });

            let mut entries = Vec::with_capacity(rows.len());
            for (id, folder, name) in rows {
                entries.push(match folder {
                    true => OutlineEntry::Folder(PlaylistFolder {
                        entries: self.folder_entries(&id).await?,
                        id: ItemId::provider(&id),
                        name,
                    }),
                    false => OutlineEntry::Playlist(ItemId::provider(&id)),
                });
            }
            Ok(entries)
        })
    }
}

#[async_trait]
impl PlaylistOrder for AppleClient {
    /// Apple has no call that moves one row, so the whole order goes back in one write, the way
    /// its web player sends it. The listing trails a write by a second or so, so it is read again
    /// until it shows what the listener saw. A listing shorter than the total Apple counts is
    /// refused, since the write would drop the rows it left out.
    async fn reorder_playlist(
        &self,
        playlist_id: &str,
        seen: &[String],
        wanted: &[String],
    ) -> Result<()> {
        if !Self::is_mine(playlist_id) {
            bail!("only a playlist in your library can be reordered");
        }
        let path = format!(
            "/me/library/playlists/{}/tracks",
            escape::component(playlist_id)
        );
        let mut reads = 1;
        let mut rows = loop {
            let rows = self.playlist_rows(&path).await?;
            let caught_up = rows
                .iter()
                .filter_map(|row| row.shown.as_deref())
                .eq(seen.iter().map(String::as_str));
            if caught_up || reads == LISTING_READS {
                break rows;
            }
            reads += 1;
            tokio::time::sleep(LISTING_RETRY).await;
        };
        let shown: Vec<usize> = (0..rows.len())
            .filter(|&index| rows[index].shown.is_some())
            .collect();
        let listed: Vec<Option<&str>> = shown
            .iter()
            .map(|&index| rows[index].shown.as_deref())
            .collect();
        music::order::confirm(&listed, seen)?;
        let steps = music::order::moves(seen, wanted)?;
        for placement in music::order::placements(rows.len(), &shown, &steps)? {
            music::order::move_item(&mut rows, placement.from, placement.to());
        }
        let data: Vec<Value> = rows
            .iter()
            .map(|row| serde_json::json!({ "id": row.id, "type": row.kind }))
            .collect();
        self.put(&path, serde_json::json!({ "data": data }))
            .await
            .context("cannot reorder the playlist")
    }
}

#[async_trait]
impl PlaylistVisibility for AppleClient {
    async fn set_playlist_public(&self, playlist_id: &str, public: bool) -> Result<()> {
        self.patch(
            &format!("/me/library/playlists/{}", escape::component(playlist_id)),
            serde_json::json!({ "attributes": { "isPublic": public } }),
        )
        .await
    }
}

/// Whether a status is Apple holding the request off rather than refusing it. A 5xx from the
/// gateway and a 429 both clear on their own; every 4xx below that is about the request.
fn busy(status: reqwest::StatusCode) -> bool {
    status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS
}

/// The wait Apple asked for, when it named one in seconds and it is short enough to sit through.
/// The HTTP-date form of the header is not read: Apple sends seconds, and a date is only ever a
/// longer wait than [`RETRY_CAP`] would allow anyway.
fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let asked = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    let seconds = asked.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(seconds).min(RETRY_CAP))
}

/// How long to wait after `tried` attempts: the base doubled once per attempt, and up to that
/// much again on top. The spread comes off the wall clock's nanoseconds, which is enough to keep
/// the pages of one listing from failing and returning in lockstep.
fn backoff(tried: u32) -> Duration {
    let base = RETRY_WAIT * 2u32.pow(tried);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    base + base.mul_f32(nanos as f32 / 1e9)
}

/// The path and starting row of a continuation link such as
/// `/me/library/playlists/p.X/tracks?offset=100`, or `None` when it names no offset.
fn continuation_offset(link: &str) -> Option<(&str, usize)> {
    let (path, query) = link.split_once('?')?;
    let offset = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("offset="))?
        .parse()
        .ok()?;
    Some((path, offset))
}

/// The id of a library row, which is the library's own rather than the catalog's.
fn library_id(row: &Resource) -> Option<String> {
    row.id.as_str().map(str::to_owned)
}

/// A body as text, decoded the way reqwest's own `text` decodes one. Valid UTF-8 takes over the
/// buffer the body was collected into rather than being copied out of it.
fn utf8(body: bytes::Bytes) -> String {
    match String::from_utf8(Vec::from(body)) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    }
}

/// An answer body as a tree, or null when it is empty or not JSON.
fn parse(text: &str) -> Value {
    match text.trim().is_empty() {
        true => Value::Null,
        false => serde_json::from_str(text).unwrap_or(Value::Null),
    }
}

/// The recently played part of Quick picks: the albums and playlists recent plays came from in
/// Apple's order, then the recent songs no album there covers. An album only one of those songs
/// came from stands as that song, since a lone song from it is a song play rather than an
/// album play.
fn recent_mix(containers: Vec<GenreItem>, songs: Vec<Track>) -> Vec<GenreItem> {
    let played = |album: &str| {
        songs
            .iter()
            .filter(|song| song.album_id.as_ref().map(ItemId::as_str) == Some(album))
            .count()
    };
    let mut mixed: Vec<GenreItem> = containers
        .into_iter()
        .map(|item| match &item {
            GenreItem::Album(album) if played(album.id.as_str()) == 1 => songs
                .iter()
                .find(|song| song.album_id.as_ref().map(ItemId::as_str) == Some(album.id.as_str()))
                .map(|song| GenreItem::Track(song.clone()))
                .unwrap_or(item),
            _ => item,
        })
        .collect();
    let covered: HashSet<String> = mixed
        .iter()
        .filter_map(|item| match item {
            GenreItem::Album(album) => Some(album.id.to_string()),
            GenreItem::Track(track) => track
                .album_id
                .as_ref()
                .map(ItemId::as_str)
                .map(str::to_owned),
            _ => None,
        })
        .collect();
    let mut seen = HashSet::new();
    mixed.extend(
        songs
            .into_iter()
            .filter(|song| {
                song.album_id
                    .as_ref()
                    .map(ItemId::as_str)
                    .is_none_or(|album| !covered.contains(album))
            })
            .filter(|song| song.id.clone().is_some_and(|id| seen.insert(id)))
            .map(GenreItem::Track),
    );
    mixed
}

/// The index right below the last shelf holding one of Apple's personal mixes, the colored
/// playlists made for the listener, or 0 when no shelf holds one. Personal mix ids start with
/// `pl.pm-`.
fn past_mixes(sections: &[GenreSection]) -> usize {
    sections
        .iter()
        .rposition(|section| {
            section.items.iter().any(|item| {
                matches!(item, GenreItem::Playlist(playlist) if playlist.id.as_str().starts_with("pl.pm-"))
            })
        })
        .map_or(0, |at| at + 1)
}

/// Whether a recommendation group is Apple's own pick of new releases for the listener. Home
/// leaves it out, since Sonora's New Releases shelf of the followed artists stands in its place
/// with every provider.
fn is_new_releases(group: &Resource) -> bool {
    group.meta.metrics.module_type.as_str() == Some(NEW_RELEASES_MODULE)
}

/// Whether a recommendation group is the account's recently played one, which the live
/// Recently played shelf replaces. Its title is in the storefront's language, so only its kind
/// is checked.
fn is_recents(group: &Resource) -> bool {
    group
        .attributes
        .as_ref()
        .and_then(|attributes| attributes.kind.as_str())
        == Some("recently-played")
}

/// The page a recommendation group's heading opens: the group in full, for a group Apple says
/// has more to show than its shelf.
fn see_all(group: &Resource) -> Option<SectionLink> {
    let more = group
        .attributes
        .as_ref()
        .and_then(|attributes| attributes.has_see_all.as_bool())
        .unwrap_or(false);
    let id = group.id.as_str().filter(|_| more)?;

    Some(SectionLink::Shelf(id.to_owned()))
}

/// The title Apple gives a recommendation group, in the storefront's language.
fn group_title<'a>(group: &'a Resource) -> Option<&'a str> {
    group
        .attributes
        .as_ref()
        .and_then(|attributes| attributes.title.string_for_display.as_str())
}

/// The rows of a recommendation group that a shelf can show, as its cards.
fn group_items(group: &Resource) -> Vec<GenreItem> {
    group
        .relationships
        .contents
        .rows()
        .iter()
        .filter_map(|row| match row.kind.as_str() {
            Some("playlists") => wire::playlist(row).map(GenreItem::Playlist),
            Some("stations") => wire::station(row).map(GenreItem::Playlist),
            Some("library-playlists") => {
                wire::library_playlist(row, OWNER).map(GenreItem::Playlist)
            }
            Some("albums") => wire::album(row).map(GenreItem::Album),
            Some("library-albums") => wire::library_album(row).map(GenreItem::Album),
            Some("artists") => wire::saved_artist(row).map(GenreItem::Artist),
            _ => None,
        })
        .collect()
}

/// The computer's offset from UTC as Apple's Listen Now pages want it, `+01:00`. Apple
/// refuses them without one.
fn utc_offset() -> String {
    jiff::ZonedDateTime::now().strftime("%:z").to_string()
}

/// Logs what a shelf of the home page holds that the page does not show: each row whose kind
/// `shown` turns down, by kind, id and name.
fn log_left_out(title: &str, rows: &[Resource], shown: impl Fn(&str) -> bool) {
    if !log::log_enabled!(log::Level::Debug) {
        return;
    }
    let left_out: Vec<String> = rows
        .iter()
        .filter(|row| !row.kind.as_str().is_some_and(&shown))
        .map(|row| {
            let name = row
                .attributes
                .as_ref()
                .and_then(|attributes| attributes.name.as_str())
                .unwrap_or("unnamed");
            format!(
                "{} {} ({name})",
                row.kind.as_str().unwrap_or("untyped"),
                row.id.as_str().unwrap_or("no id")
            )
        })
        .collect();
    if !left_out.is_empty() {
        log::debug!("apple: home shelf {title:?} leaves out {left_out:?}");
    }
}

/// The relationship body that names the library folder `id`.
fn folder_link(id: &str) -> Value {
    serde_json::json!({ "data": [{ "id": id, "type": FOLDER_KIND }] })
}

#[cfg(test)]
mod tests {
    use std::mem::DropGuard;

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    #[test]
    fn a_continuation_link_names_its_path_and_first_row() {
        assert_eq!(
            continuation_offset("/me/library/playlists/p.DV7rO5AidGX4gYV/tracks?offset=100"),
            Some(("/me/library/playlists/p.DV7rO5AidGX4gYV/tracks", 100))
        );
        assert_eq!(
            continuation_offset("/catalog/pl/playlists/pl.u-W/tracks?limit=100&offset=300"),
            Some(("/catalog/pl/playlists/pl.u-W/tracks", 300))
        );
        assert_eq!(
            continuation_offset("/me/library/playlists/p.X/tracks"),
            None
        );
        assert_eq!(
            continuation_offset("/me/library/playlists/p.X/tracks?limit=100"),
            None
        );
    }

    #[tokio::test]
    async fn a_favorite_is_sent_again_while_cloud_library_fails() {
        let stub = Stub::start(vec![(500, CLOUD_LIBRARY), (202, "")]).await;
        stub.client()
            .favorite("songs", "i.AWPV19dTN2g507K", true)
            .await
            .unwrap();
        assert_eq!(
            stub.asked(),
            vec![
                "POST /me/favorites?ids%5Blibrary-songs%5D=i.AWPV19dTN2g507K",
                "POST /me/favorites?ids%5Blibrary-songs%5D=i.AWPV19dTN2g507K",
            ]
        );
    }

    #[tokio::test]
    async fn a_playlist_is_added_to_the_library_once() {
        let stub = Stub::start(vec![(500, CLOUD_LIBRARY), (202, "")]).await;
        assert!(
            stub.client()
                .add_playlist_to_library("pl.u-X")
                .await
                .is_err()
        );
        assert_eq!(stub.asked().len(), 1);
    }

    #[tokio::test]
    async fn overlapping_loads_ask_about_the_favorites_once() {
        let rated = r#"{"data":[{"id":"i.A","type":"library-songs","attributes":{"personalRating":1}},{"id":"i.B","type":"library-songs","attributes":{}}]}"#;
        let stub = Stub::start(vec![(200, rated)]).await;
        let client = stub.client();
        let songs = vec![("i.A".to_owned(), 'a'), ("i.B".to_owned(), 'b')];
        let (first, second) = tokio::join!(
            client.rated("songs", RATED_SONGS, songs.clone()),
            client.rated("songs", RATED_SONGS, songs.clone()),
        );
        assert_eq!(first.unwrap(), vec!['a']);
        assert_eq!(second.unwrap(), vec!['a']);
        assert_eq!(stub.asked().len(), 1);

        client.forget();
        client.rated("songs", RATED_SONGS, songs).await.unwrap();
        assert_eq!(stub.asked().len(), 2);
    }

    /// What Apple's gateway says while its Cloud Library is down.
    const CLOUD_LIBRARY: &str =
        r#"{"errors":[{"status":"500","detail":"Service failure: Cloud Library"}]}"#;

    /// A stand-in for Apple's API on a local port. Each request takes the next queued answer
    /// and the last one repeats, and every request is recorded by its method and target.
    struct Stub {
        api: String,
        asked: Arc<Mutex<Vec<String>>>,
        _task: DropGuard<tokio::task::JoinHandle<()>, fn(tokio::task::JoinHandle<()>)>,
    }

    impl Stub {
        async fn start(answers: Vec<(u16, &'static str)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let api = format!("http://{}", listener.local_addr().unwrap());
            let asked = Arc::new(Mutex::new(Vec::new()));
            let recording = asked.clone();
            let task = tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    let at = recording.lock().unwrap().len();
                    let answer = answers[at.min(answers.len() - 1)];
                    tokio::spawn(answer_with(socket, answer, recording.clone()));
                }
            });
            Self {
                api,
                asked,
                _task: DropGuard::new(task, |task| task.abort()),
            }
        }

        fn client(&self) -> AppleClient {
            rustls::crypto::ring::default_provider()
                .install_default()
                .ok();
            AppleClient {
                http: reqwest::Client::new(),
                api: self.api.as_str().into(),
                user_token: "user".into(),
                bearer: "bearer".into(),
                storefront: "us".into(),
                root_genre: Arc::default(),
                station: Arc::default(),
                listings: Arc::default(),
                pinned: Arc::default(),
            }
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    /// Reads one request off `socket`, records its request line and sends `answer` back.
    async fn answer_with(
        mut socket: TcpStream,
        (status, body): (u16, &str),
        recording: Arc<Mutex<Vec<String>>>,
    ) {
        let mut received = Vec::new();
        let mut chunk = [0u8; 4096];
        while !received.windows(4).any(|end| end == b"\r\n\r\n") {
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(read) => received.extend_from_slice(&chunk[..read]),
            }
        }
        let request = String::from_utf8_lossy(&received);
        let line = request.lines().next().unwrap_or_default();
        let target = line.rsplit_once(' ').map_or(line, |(target, _)| target);
        recording.lock().unwrap().push(target.to_owned());
        let response = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.ok();
    }

    #[test]
    fn library_ids_are_told_apart_from_catalog_ones() {
        assert!(AppleClient::is_mine("i.AWPV19dTN2g507K"));
        assert!(AppleClient::is_mine("l.xBnV5i4"));
        assert!(AppleClient::is_mine("r.CrpxQdf"));
        assert!(AppleClient::is_mine("p.XMrmpaOfO8bWAm4"));
        assert!(!AppleClient::is_mine("1440857781"));
        assert!(!AppleClient::is_mine("pl.u-gxblkm0TbL9xYjk"));
        assert!(!AppleClient::is_mine(""));
        assert!(!AppleClient::is_mine("i"));
    }
}
