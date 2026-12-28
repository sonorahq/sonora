//! Deezer data access over two APIs: the public `api.deezer.com` for the catalog, and the
//! web gateway `gw-light.php` (what the browser player uses) for anything scoped to the
//! account — profile, favorites, playlists — plus the `media.deezer.com/v1/get_url` call that
//! hands out the encrypted stream urls.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use engine::Loudness;
use futures::stream::{self, StreamExt as _};
use jiff::civil::Date;
use music::cover::{self, CoverLimits};
use music::features::{
    CollectionRadio, IsrcLookup, NewReleases, PlaylistCovers, PlaylistOrder, Radio,
};
use music::{
    AccountChoice, Album, AlbumCatalogue, AlbumDetail, Artist, ArtistCatalogue, ArtistProfile,
    ArtistRef, Encoding, Genre, GenreDetail, GenreItem, GenreSection, HomeFeed, Isrc, ItemId,
    MediaKind, MusicApi, Offer, Page, Pages, Playlist, PlaylistDetail, Plays, Quality, RadioSeed,
    ReleaseDate, SUGGESTIONS, SavedArtist, Stream, Track, UpcomingRelease, UserProfile,
    distinct_covers, editions, escape,
};
use serde_json::{Value, json};
use tokio::sync::RwLock;
use tokio::time::Instant;

use crate::{auth, decrypt, discography, plays, wire};

const GATEWAY: &str = "https://www.deezer.com/ajax/gw-light.php";
const PUBLIC: &str = "https://api.deezer.com";
const MEDIA: &str = "https://media.deezer.com/v1/get_url";
/// The cookie the web player sets to the family profile picked after `user.loginMulti`.
const FAMILY_COOKIE: &str = "familyUserId";
/// Trades the `arl` cookie for the short-lived bearer token the newer Deezer hosts take.
const ARL_LOGIN: &str = "https://auth.deezer.com/login/arl?jo=p&rto=c&i=c";
/// Where the web app uploads a playlist picture, answering a token that names it.
const PICTURE_UPLOAD: &str = "https://upload.deezer.com/v2/playlist/picture";
/// Deezer's GraphQL endpoint, which the web app edits a playlist's picture through.
const PIPE: &str = "https://pipe.deezer.com/api";
/// How many albums one AI mark query asks about.
const AI_MARK_BATCH: usize = 50;
/// The web app redraws every playlist picture as a 1200 pixel JPEG before it uploads one.
const COVER_LIMITS: CoverLimits = CoverLimits {
    side: 1200,
    bytes: 4 * 1024 * 1024,
};
const SET_PICTURE: &str = "mutation UpdatePlaylist($input: PlaylistUpdateMutationInput!) { \
    updatePlaylist(input: $input) { playlist { id } } }";
const RESET_PICTURE: &str = "mutation ResetDefaultPlaylistCover($input: ResetDefaultPlaylistCoverInput!) { \
    resetDefaultPlaylistCover(input: $input) { __typename \
    ... on ResetDefaultPlaylistCoverMutationOutput { playlist { id } } \
    ... on ResetDefaultPlaylistCoverMutationError { playlistNotFound userIsNotPlaylistOwner isLovedTracksPlaylist } } }";

/// What Deezer knows of an album and of the other versions it lists for it, with the name of the
/// artist beside them. The artist's own listing leaves most clean editions out, this does not.
const VERSIONS: &str = "fragment Release on Album { \
    id displayTitle isExplicit type tracksCount releaseDate \
    cover { small: urls(pictureRequest: {width: 300, height: 300}) \
    large: urls(pictureRequest: {width: 1200, height: 1200}) } } \
    query Versions($album: String!, $artist: String!) { artist(artistId: $artist) { name } \
    album(albumId: $album) { ...Release \
    alternativeVersions(first: 50) { edges { node { ...Release } } } } }";

/// The audio formats `get_url` knows, best first. The license decides which ones come back, and
/// a track never mastered in hi-res answers no url for `FLAC_24`, so the next format is tried.
const FORMATS: [&str; 4] = ["FLAC_24", "FLAC", "MP3_320", "MP3_128"];

/// The levels Deezer serves, best first, one for each of `FORMATS`.
pub(crate) const QUALITIES: &[Offer] = &[
    Offer {
        quality: Quality::HiRes,
        encoding: Encoding::Flac {
            depth: 24,
            rate: 192_000,
        },
        up_to: true,
    },
    Offer {
        quality: Quality::Lossless,
        encoding: Encoding::Flac {
            depth: 16,
            rate: 44_100,
        },
        up_to: false,
    },
    Offer {
        quality: Quality::High,
        encoding: Encoding::Mp3 { kbps: 320 },
        up_to: false,
    },
    Offer {
        quality: Quality::Normal,
        encoding: Encoding::Mp3 { kbps: 128 },
        up_to: false,
    },
];

/// The one format user-uploaded files are served as.
const UPLOAD_FORMAT: &str = "MP3_MISC";

/// How many favorites a library page asks for at once.
const LIBRARY_PAGE: u32 = 2000;
/// How many plays one page of the listening history reads.
const HISTORY_PAGE: u32 = 200;

/// How many releases an artist page asks for. Deezer lists five hundred of an artist at most, so
/// one page holds all it lists.
pub(crate) const DISCOGRAPHY: u32 = 1000;
/// How many releases of a similar artist are read to find a couple of albums for a rail, which
/// leaves room for several versions of one.
const SIMILAR_LISTING: u32 = 25;
/// How many top tracks playing an artist starts with, which is all the public api ranks.
pub(crate) const TOP_SONGS: u32 = 100;
/// The page sizes for releases and their embedded songs while building an artist's queue.
const WHOLE_RELEASES: u32 = 100;
const RELEASE_SONGS: u32 = 1000;
/// How many artists of a batch are asked for their new releases at once.
const RELEASES_AT_ONCE: usize = 2;
/// How many releases an artist only features on the artist page asks for.
const APPEARANCES: u32 = 100;
/// The gateway's role for an artist who features on a release rather than leading it.
const FEATURED_ROLE: u32 = 5;

const PORTRAIT_LIMIT: usize = 24;
/// How many related artists lend their albums to a thin rail, and how many albums each
/// lends.
const SIMILAR_ARTISTS: usize = 6;
const SIMILAR_RELEASES: usize = 2;

/// The page `page.get` lists every channel on, sorted into categories, genres and podcasts.
const EXPLORE: &str = "channels/explore";

/// The card kinds Sonora draws, which `page.get` is told it may answer for each layout. A
/// layout or kind left out here never comes back, and a page told nothing answers no sections.
const CARDS: [&str; 7] = [
    "album",
    "artist",
    "channel",
    "flow",
    "playlist",
    "smarttracklist",
    "track",
];
/// The layouts that may hold cards of any kind.
const GRIDS: [&str; 9] = [
    "grid",
    "grid-preview-one",
    "grid-preview-two",
    "horizontal-grid",
    "item-highlight",
    "large-card",
    "long-card-horizontal-grid",
    "slideshow",
    "small-horizontal-grid",
];
/// The layouts that only list tracks.
const LISTS: [&str; 2] = ["horizontal-list", "list"];

/// How many times a Flow is asked for tracks when its page opens. Each answer holds about a
/// dozen, drawn afresh every time.
const FLOW_ROUNDS: usize = 4;

/// The public api allows fifty calls per five seconds from one address, so calls leave one
/// at a time this far apart. A call above the limit waits for its slot instead of being
/// refused.
const PACE: Duration = Duration::from_millis(110);

/// How often a refused public call is asked again, and how long the first wait is. Each
/// retry doubles the wait, so a call gives up about seven seconds after the first refusal.
const RETRIES: u32 = 3;
const BACKOFF: Duration = Duration::from_secs(1);

/// How long an album waits for its full tracklist before it opens with the tracks the album
/// answer embeds.
const TRACKLIST_WAIT: Duration = Duration::from_secs(10);

/// How long the rail waits for the versions Deezer names before it goes by the artist's listing.
const VERSIONS_WAIT: Duration = Duration::from_secs(5);

/// The public api's error codes for a call that goes through once asked again later.
const QUOTA_ERROR: u64 = 4;
const SERVICE_BUSY: u64 = 700;
/// The public api's error code for a lookup that names nothing it knows.
const NO_DATA: u64 = 800;

/// A public api refusal that clears on its own: the quota is spent or the service is busy.
/// The code is Deezer's own, or the HTTP status when the refusal never reached JSON.
#[derive(Debug)]
struct Busy(u64);

impl fmt::Display for Busy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the deezer api is busy (code {})", self.0)
    }
}

impl std::error::Error for Busy {}

/// A public api answer that the thing asked for does not exist.
#[derive(Debug)]
struct Missing;

impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the deezer api has no such thing")
    }
}

impl std::error::Error for Missing {}

/// The account-scoped half of the handshake `deezer.getUserData` answers.
struct Session {
    /// The `arl` cookie the session runs on. Switching to a family profile can hand out a new
    /// one, which replaces it.
    arl: String,
    /// The `sid` session cookie `deezer.ping` hands out; the `checkForm` token is bound to
    /// it, so every gateway call has to carry both.
    sid: String,
    /// Every other cookie the gateway has set, sent back on each call the way a browser would.
    /// It also holds `familyUserId`, which names the family profile the session goes on as.
    jar: BTreeMap<String, String>,
    profile: UserProfile,
    /// The `checkForm` token every later gateway call carries.
    api_token: String,
    license_token: String,
    /// Where in `FORMATS` the best format the plan covers sits. It stays 0, every format, when
    /// the account says nothing about its plan.
    plan: usize,
    /// Whether the account belongs to a family plan, whose other profiles it can switch to.
    family: bool,
    /// The id of the playlist that holds the profile's favorite songs, empty when the user data
    /// names none.
    loved: String,
}

impl Session {
    /// The `Cookie` header a gateway call carries: the arl, the sid once there is one, and
    /// everything in the jar.
    fn cookies(&self) -> String {
        let mut header = format!("arl={}", self.arl);
        if !self.sid.is_empty() {
            header.push_str(&format!("; sid={}", self.sid));
        }
        for (name, value) in &self.jar {
            header.push_str(&format!("; {name}={value}"));
        }
        header
    }
}

#[derive(Clone)]
pub struct DeezerClient {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    session: RwLock<Session>,
    /// The master stream secret, fetched once from the web player bundle at connect time.
    secret: OnceLock<decrypt::Secret>,
    /// The earliest moment the next public call may leave. Every call moves it forward by
    /// `PACE`, and a refusal pushes it out by the backoff, so every caller waits it out.
    slot: Mutex<Instant>,
    /// Artist portraits already looked up, so a search that ranks the same artists on
    /// every keystroke does not spend the quota on them again.
    portraits: Mutex<HashMap<String, String>>,
    /// The Flow cards a page has shown, by playlist id. No call describes a Flow on its own, so
    /// its page takes the name and picture from here.
    flows: Mutex<HashMap<String, Playlist>>,
}

/// A track's audio as it starts to arrive, with the key that decrypts it and what the gateway
/// said about its length and loudness.
pub struct Opened {
    pub response: reqwest::Response,
    /// The signed url the response came from, which a ranged download of the same file reuses
    /// until it expires.
    pub url: String,
    /// The `get_url` format the stream was served in, such as `FLAC` or `MP3_320`.
    pub format: &'static str,
    pub key: decrypt::Secret,
    /// The id the stream belongs to, which differs from the one asked for when Deezer
    /// substitutes another release of the same recording. The key is derived from it.
    pub effective_id: String,
    pub duration: Option<Duration>,
    /// The gateway's `GAIN`. Despite the name it is the track's integrated loudness rather than
    /// an adjustment, and it lands within about a decibel of Apple's LUFS for the same
    /// recording.
    pub loudness: Option<Loudness>,
}

impl DeezerClient {
    /// Signs in with an `arl` cookie: fetches the user data (which validates the cookie) and
    /// the stream secret. An invalid or expired arl answers a user id of 0. With a `profile`,
    /// the session then switches to that family profile and fails if it cannot.
    pub async fn connect(arl: &str, profile: Option<&str>) -> Result<Self> {
        let client = Self::unopened(arl)?;
        if let Some(profile) = profile {
            client.remember_member(profile).await;
        }
        client.ping().await?;
        client.refresh().await?;
        if client.inner.session.read().await.profile.id.is_empty() {
            bail!("the arl was refused; sign in to deezer.com again");
        }
        if let Some(profile) = profile {
            client.switch(profile).await?;
        }
        let secret = decrypt::secret(&client.inner.http).await;
        // set once here, before the client is cloned anywhere
        client.inner.secret.set(secret).ok();
        Ok(client)
    }

    /// A client for `arl` that has not reached Deezer, holding the last known stream secret. It
    /// can derive the key of a downloaded track and do nothing else until it connects.
    pub fn offline(arl: &str) -> Result<Self> {
        let client = Self::unopened(arl)?;
        client.inner.secret.set(decrypt::FALLBACK).ok();
        Ok(client)
    }

    fn unopened(arl: &str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (X11; Linux x86_64; rv:142.0) Gecko/20100101 Firefox/142.0")
            .build()
            .context("cannot build the deezer http client")?;
        let client = Self {
            inner: Arc::new(Inner {
                http,
                session: RwLock::new(Session {
                    arl: arl.to_owned(),
                    sid: String::new(),
                    jar: BTreeMap::new(),
                    profile: UserProfile::default(),
                    api_token: String::new(),
                    license_token: String::new(),
                    plan: 0,
                    family: false,
                    loved: String::new(),
                }),
                secret: OnceLock::new(),
                slot: Mutex::new(Instant::now()),
                portraits: Mutex::new(HashMap::new()),
                flows: Mutex::new(HashMap::new()),
            }),
        };
        Ok(client)
    }

    /// Opens the session: `deezer.ping` answers a `SESSION` id that goes out as the `sid`
    /// cookie from here on. Without it the gateway refuses authenticated calls with a CSRF
    /// error, because the `checkForm` token is bound to that session.
    async fn ping(&self) -> Result<()> {
        let url = format!("{GATEWAY}?method=deezer.ping&input=3&api_version=1.0&api_token=");
        let cookies = self.inner.session.read().await.cookies();
        let response = self
            .inner
            .http
            .get(url)
            .header("Cookie", cookies)
            .send()
            .await
            .context("cannot reach the deezer gateway for deezer.ping")?;
        self.adopt_cookies(response.headers()).await;
        let text = response
            .text()
            .await
            .context("cannot read the deezer gateway answer")?;
        let answer: Value = serde_json::from_str(&text)
            .context("the deezer gateway answered deezer.ping with no json")?;
        let sid = wire::text(&answer["results"], &["SESSION"])
            .unwrap_or_default()
            .to_owned();
        self.inner.session.write().await.sid = sid;
        Ok(())
    }

    /// Pulls a fresh `checkForm` api token and license token from `deezer.getUserData`.
    async fn refresh(&self) -> Result<()> {
        let results = self.gw_raw("deezer.getUserData", "", json!({})).await?;
        let user = &results["USER"];
        let profile = wire::profile(user);
        let api_token = wire::text(&results, &["checkForm"])
            .unwrap_or_default()
            .to_owned();
        let license_token = wire::text(&user["OPTIONS"], &["license_token"])
            .unwrap_or_default()
            .to_owned();
        let plan = plan(&user["OPTIONS"]);
        let family = wire::truthy(&user["MULTI_ACCOUNT"], &["ENABLED"]);
        let loved = user
            .get("LOVEDTRACKS_ID")
            .and_then(wire::id)
            .unwrap_or_default();
        let mut session = self.inner.session.write().await;
        session.profile = profile;
        session.api_token = api_token;
        session.license_token = license_token;
        session.plan = plan;
        session.family = family;
        session.loved = loved;
        Ok(())
    }

    /// The `arl` the session runs on now, which is the one to store after a profile switch.
    pub async fn arl(&self) -> String {
        self.inner.session.read().await.arl.clone()
    }

    /// The family profiles this session can switch to, the signed-in one among them, in
    /// Deezer's order. Empty when the account has no family plan, and an error when it has one
    /// but the list cannot be read.
    pub async fn profiles(&self) -> Result<Vec<AccountChoice>> {
        let (family, current) = {
            let session = self.inner.session.read().await;
            (session.family, session.profile.clone())
        };
        if !family {
            return Ok(Vec::new());
        }
        let results = self
            .gw("deezer.getChildAccounts", json!({}))
            .await
            .context("cannot list the deezer family profiles")?;
        let members = results
            .as_array()
            .or_else(|| results["data"].as_array())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut profiles: Vec<AccountChoice> = members
            .iter()
            .filter(|member| wire::truthy(&member["EXTRA_FAMILY"], &["IS_LOGGABLE_AS"]))
            .filter_map(wire::family_profile)
            .collect();
        if !profiles.iter().any(|profile| profile.id == current.id) {
            profiles.insert(
                0,
                AccountChoice {
                    id: current.id,
                    name: current.display_name,
                    detail: None,
                },
            );
        }
        Ok(profiles)
    }

    /// Moves the session to the family profile `id` the way the web player does, then reloads
    /// the user data so every later call acts as that profile. Fails when Deezer refuses or
    /// still answers as someone else afterwards. Switching to the signed-in profile does nothing.
    pub async fn switch(&self, id: &str) -> Result<()> {
        if self.user_id().await == id {
            self.remember_member(id).await;
            return Ok(());
        }
        self.gw(
            "user.loginMulti",
            json!({ "account_id": wire::numeric(id) }),
        )
        .await
        .context("cannot switch to that deezer profile")?;
        self.remember_member(id).await;
        if let Err(error) = self.gw("deezer.userAutolog", json!({})).await {
            log::debug!("deezer: userAutolog after a profile switch failed: {error:#}");
        }
        self.refresh().await?;
        let now = self.user_id().await;
        if now != id {
            bail!("deezer still answers as profile {now} after switching to {id}");
        }
        log::info!("deezer: switched to family profile {id}");
        Ok(())
    }

    /// The format a track is first offered in at `quality` on this account's plan, which is the
    /// one it streams as unless the track lacks it.
    pub async fn served(&self, quality: Quality) -> &'static str {
        let plan = self.inner.session.read().await.plan;
        let first = FORMATS.len() - formats_from(quality).len();
        FORMATS[first.max(plan).min(FORMATS.len() - 1)]
    }

    pub(crate) async fn user_id(&self) -> String {
        self.inner.session.read().await.profile.id.clone()
    }

    /// Sets the `familyUserId` cookie the web player keeps for the picked family profile. The
    /// gateway reads it when it logs a session in from the `arl`, which would otherwise answer
    /// as the account owner.
    async fn remember_member(&self, id: &str) {
        self.inner
            .session
            .write()
            .await
            .jar
            .insert(FAMILY_COOKIE.to_owned(), id.to_owned());
    }

    /// A bearer token for `auth.deezer.com`'s newer hosts, minted from the `arl`. It lives a
    /// few minutes, so each use asks for a fresh one.
    pub(crate) async fn jwt(&self) -> Result<String> {
        let arl = self.arl().await;
        let answer: Value = self
            .inner
            .http
            .post(ARL_LOGIN)
            .header("Cookie", format!("arl={arl}"))
            .header("Accept", "application/json")
            .header("Content-Length", "0")
            .send()
            .await
            .context("cannot reach deezer's login")?
            .error_for_status()
            .context("deezer refused the arl login")?
            .json()
            .await
            .context("deezer's login answered no json")?;
        wire::text(&answer, &["jwt"])
            .filter(|jwt| !jwt.is_empty())
            .map(str::to_owned)
            .context("deezer's login answered no token")
    }

    /// Uploads a JPEG as a playlist picture and answers the token `updatePlaylist` takes.
    async fn upload_picture(&self, jwt: &str, jpeg: Vec<u8>) -> Result<String> {
        let boundary = format!("sonora{:016x}", fastrand::u64(..));
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"cover.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(&jpeg);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let answer: Value = self
            .inner
            .http
            .post(PICTURE_UPLOAD)
            .bearer_auth(jwt)
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .context("cannot reach deezer's upload")?
            .error_for_status()
            .context("deezer refused the picture")?
            .json()
            .await
            .context("deezer's upload answered no json")?;
        match &answer["error"] {
            Value::Object(map) if !map.is_empty() => bail!("deezer refused the picture: {map:?}"),
            Value::Array(list) if !list.is_empty() => bail!("deezer refused the picture: {list:?}"),
            _ => {}
        }
        wire::text(&answer, &["results"])
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .context("deezer's upload answered no picture")
    }

    /// Runs one GraphQL mutation on `pipe.deezer.com` and fails on any error it reports.
    async fn pipe(&self, jwt: &str, query: &str, input: Value) -> Result<Value> {
        let answer = self
            .pipe_answer(jwt, query, json!({ "input": input }))
            .await?;
        if let Some(errors) = answer["errors"]
            .as_array()
            .filter(|errors| !errors.is_empty())
        {
            bail!("deezer's pipe reported {errors:?}");
        }
        Ok(answer)
    }

    /// Sends one GraphQL request to `pipe.deezer.com` and answers the whole reply, errors
    /// included, since a query over many albums still answers for the ones Deezer knows.
    pub(crate) async fn pipe_answer(
        &self,
        jwt: &str,
        query: &str,
        variables: Value,
    ) -> Result<Value> {
        self.inner
            .http
            .post(PIPE)
            .bearer_auth(jwt)
            .header("Origin", "https://www.deezer.com")
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await
            .context("cannot reach deezer's pipe")?
            .error_for_status()
            .context("deezer's pipe refused the request")?
            .json()
            .await
            .context("deezer's pipe answered no json")
    }

    /// Which of `album_ids` Deezer marks as holding songs made by AI, the mark its web player
    /// shows as "AI-generated content". An album Deezer does not answer for is left out.
    pub(crate) async fn albums_made_by_ai(
        &self,
        album_ids: &[&str],
    ) -> Result<HashMap<String, bool>> {
        let ids: Vec<&str> = album_ids
            .iter()
            .copied()
            .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
            .collect();
        let mut marks = HashMap::with_capacity(ids.len());
        if ids.is_empty() {
            return Ok(marks);
        }
        let jwt = self.jwt().await?;
        let mut failed = None;
        for batch in ids.chunks(AI_MARK_BATCH) {
            let fields: String = batch
                .iter()
                .enumerate()
                .map(|(index, id)| {
                    format!("a{index}: album(albumId: \"{id}\") {{ hasIdentifiedAIContent }} ")
                })
                .collect();
            let answer = self
                .pipe_answer(&jwt, &format!("query {{ {fields}}}"), json!({}))
                .await?;
            let answered = marks.len();
            for (index, id) in batch.iter().enumerate() {
                if let Some(mark) =
                    answer["data"][format!("a{index}")]["hasIdentifiedAIContent"].as_bool()
                {
                    marks.insert((*id).to_owned(), mark);
                }
            }
            // Deezer reports an album it does not know as an error of its own, so errors and no
            // album answered at all mean the query itself failed
            if marks.len() == answered && answer["errors"].as_array().is_some_and(|e| !e.is_empty())
            {
                failed = Some(answer["errors"].clone());
            }
        }
        match failed {
            Some(errors) if marks.is_empty() => bail!("deezer's pipe answered no album: {errors}"),
            _ => Ok(marks),
        }
    }

    /// A gateway call with the current api token. One retry with a refreshed token when the
    /// first answer complains, which is how an expired `checkForm` shows up.
    pub(crate) async fn gw(&self, method: &str, body: Value) -> Result<Value> {
        let token = self.inner.session.read().await.api_token.clone();
        match self.gw_raw(method, &token, body.clone()).await {
            Ok(results) => Ok(results),
            // A refused token is worth renewing, a busy gateway only answers the renewal the same.
            Err(first) if music::trouble::busy(&format!("{first:#}")) => Err(first),
            Err(first) => {
                self.refresh().await.ok();
                let token = self.inner.session.read().await.api_token.clone();
                self.gw_raw(method, &token, body).await.map_err(|_| first)
            }
        }
    }

    /// One gateway round trip: POST JSON to `gw-light.php` with the `arl` and `sid` cookies.
    /// The gateway answers HTTP 200 to almost everything, so the `error` field is what
    /// actually decides. A new `arl` or `sid` the answer sets replaces the old one, the way a
    /// browser would keep it.
    async fn gw_raw(&self, method: &str, api_token: &str, body: Value) -> Result<Value> {
        let cid = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|at| at.subsec_nanos())
            .unwrap_or(0);
        let url = format!(
            "{GATEWAY}?method={}&input=3&api_version=1.0&api_token={}&cid={cid}",
            escape::component(method),
            escape::component(api_token)
        );
        let cookies = self.inner.session.read().await.cookies();
        let response = self
            .inner
            .http
            .post(url)
            .header("Cookie", cookies)
            .header("Content-Type", "text/plain;charset=UTF-8")
            .body(body.to_string())
            .send()
            .await
            .with_context(|| format!("cannot reach the deezer gateway for {method}"))?;
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            bail!("deezer {method}: too many requests");
        }
        self.adopt_cookies(response.headers()).await;
        let text = response
            .text()
            .await
            .context("cannot read the deezer gateway answer")?;
        let answer: Value = serde_json::from_str(&text)
            .with_context(|| format!("the deezer gateway answered {method} with no json"))?;
        if let Some(error) = answer.get("error") {
            let trouble = match error {
                Value::Object(map) if !map.is_empty() => Some(error.to_string()),
                Value::Array(list) if !list.is_empty() => Some(error.to_string()),
                _ => None,
            };
            if let Some(trouble) = trouble {
                bail!("deezer {method} refused the call: {trouble}");
            }
        }
        Ok(answer.get("results").cloned().unwrap_or(Value::Null))
    }

    /// Takes the cookies a gateway answer sets, so the calls after it carry them the way a
    /// browser would. A new arl also replaces the stored one when that one belongs to this
    /// session. An arl that does not look like one, such as a deleted cookie, is ignored.
    async fn adopt_cookies(&self, headers: &reqwest::header::HeaderMap) {
        let mut arl = None;
        let mut sid = None;
        let mut others = Vec::new();
        for header in headers.get_all(reqwest::header::SET_COOKIE) {
            let Some(cookie) = header.to_str().ok() else {
                continue;
            };
            let mut parts = cookie.split(';');
            let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else {
                continue;
            };
            let (name, value) = (name.trim(), value.trim());
            let expired = value.is_empty()
                || value == "deleted"
                || parts.any(|attribute| {
                    attribute
                        .trim()
                        .to_ascii_lowercase()
                        .strip_prefix("max-age=")
                        .is_some_and(|age| age.trim().starts_with(['0', '-']))
                });
            match name {
                "arl" => arl = auth::arl(value).ok(),
                "sid" if !expired => sid = Some(value.to_owned()),
                "sid" => {}
                _ => others.push((name.to_owned(), (!expired).then(|| value.to_owned()))),
            }
        }
        if arl.is_none() && sid.is_none() && others.is_empty() {
            return;
        }
        let mut session = self.inner.session.write().await;
        for (name, value) in others {
            match value {
                Some(value) => session.jar.insert(name, value),
                None => session.jar.remove(&name),
            };
        }
        if let Some(arl) = arl
            && arl != session.arl
        {
            log::debug!("deezer: the gateway handed out a new arl");
            if let Some(stored) = auth::load()
                && stored.arl == session.arl
                && let Err(error) = auth::store(&auth::Credentials {
                    arl: arl.clone(),
                    profile: stored.profile,
                })
            {
                log::warn!("deezer: cannot store the renewed session: {error:#}");
            }
            session.arl = arl;
        }
        if let Some(sid) = sid {
            session.sid = sid;
        }
    }

    /// A public REST call, paced to the api's quota and asked again with a growing wait
    /// when the quota is spent. Fails after `RETRIES` refusals in a row, or at once on any
    /// other error.
    pub(crate) async fn public(&self, path: &str) -> Result<Value> {
        let mut attempt = 0;
        loop {
            self.pace().await;
            let error = match self.public_once(path).await {
                Ok(answer) => return Ok(answer),
                Err(error) => error,
            };
            let Some(Busy(code)) = error.downcast_ref::<Busy>() else {
                return Err(error);
            };
            if attempt >= RETRIES {
                return Err(error).with_context(|| {
                    format!("deezer api {path} stayed busy through {RETRIES} retries")
                });
            }
            let wait = BACKOFF * 2u32.pow(attempt);
            log::debug!(
                "deezer: {path} refused with code {code}, asking again in {}ms",
                wait.as_millis()
            );
            self.hold(wait);
            attempt += 1;
        }
    }

    /// Takes the next slot on the public api and waits until it comes up.
    async fn pace(&self) {
        let slot = {
            let mut next = lock(&self.inner.slot);
            let slot = (*next).max(Instant::now());
            *next = slot + PACE;
            slot
        };
        tokio::time::sleep_until(slot).await;
    }

    /// Holds every public call back for `wait`, so the calls queued behind a refusal do not
    /// each run into the same spent quota.
    fn hold(&self, wait: Duration) {
        let mut next = lock(&self.inner.slot);
        *next = (*next).max(Instant::now() + wait);
    }

    /// One public round trip. The api answers HTTP 200 with an `error` object on failure,
    /// and a quota or busy code comes back as `Busy` so `public` can ask again.
    async fn public_once(&self, path: &str) -> Result<Value> {
        let url = format!("{PUBLIC}{path}");
        let response = self
            .inner
            .http
            .get(&url)
            .send()
            .await
            .with_context(|| format!("cannot reach {url}"))?;
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(Busy(response.status().as_u16().into()).into());
        }
        let text = response
            .text()
            .await
            .context("cannot read the deezer api answer")?;
        let answer: Value = serde_json::from_str(&text)
            .with_context(|| format!("the deezer api answered {path} with no json"))?;
        if let Some(error) = answer.get("error")
            && error.is_object()
        {
            match wire::number(error, &["code"]) {
                Some(code @ (QUOTA_ERROR | SERVICE_BUSY)) => return Err(Busy(code).into()),
                Some(NO_DATA) => return Err(Missing.into()),
                _ => {}
            }
            bail!("deezer api {path} refused the call: {error}");
        }
        Ok(answer)
    }

    /// The rows of one `deezer.pageProfile` tab of the listener's: their favorite albums, artists
    /// or playlists, including the private ones the public api hides.
    pub(crate) async fn profile_tab(&self, tab: &str) -> Result<Vec<Value>> {
        let user_id = self.user_id().await;
        let page = self.profile_page(&user_id, tab, LIBRARY_PAGE).await?;
        Ok(wire::rows(&page["TAB"][tab]).to_vec())
    }

    /// One tab of an account's page, with who the account is beside it. An account that keeps its
    /// page private answers with no tab, and one Deezer does not know is an error. Deezer heeds
    /// `rows` for songs and answers every other list whole.
    pub(crate) async fn profile_page(&self, user_id: &str, tab: &str, rows: u32) -> Result<Value> {
        let page = self
            .gw(
                "deezer.pageProfile",
                json!({ "user_id": user_id, "tab": tab, "nb": rows }),
            )
            .await?;
        match page.is_object() {
            true => Ok(page),
            false => bail!("deezer knows no account {user_id}"),
        }
    }

    /// One page of the user's favorite songs from `start`, newest first, and how many rows the
    /// gateway listed on it, which is where the next page starts even when a row was unreadable.
    /// The songs come from the loved tracks playlist, whose rows name every artist with an id,
    /// while `favorite_song.getList` names the main artist alone.
    async fn favorite_songs(&self, user_id: &str, start: usize) -> Result<(Page<Track>, usize)> {
        let loved = self.inner.session.read().await.loved.clone();
        let (method, input) = match loved.is_empty() {
            true => (
                "favorite_song.getList",
                json!({ "user_id": user_id, "start": start, "nb": LIBRARY_PAGE }),
            ),
            false => (
                "playlist.getSongs",
                json!({ "playlist_id": loved, "start": start, "nb": LIBRARY_PAGE }),
            ),
        };
        let results = self
            .gw(method, input)
            .await
            .context("cannot load the favorite tracks")?;
        let listed = results["data"].as_array().map_or(0, Vec::len);
        let page = Page {
            total: wire::number(&results, &["total"]).map(|total| total as usize),
            items: wire::track_list(&results),
        };
        Ok((page, listed))
    }

    async fn favorite(&self, method: &str, key: &str, id: &str) -> Result<()> {
        self.gw(method, json!({ key: id }))
            .await
            .with_context(|| format!("deezer {method} refused the change"))?;
        Ok(())
    }

    /// Every track of an album in its order, with the disc and place of each. The album answer
    /// itself embeds only the first 25 tracks and leaves both numbers out, so the list is read
    /// page by page from the album's own tracklist.
    /// When an album that is not out yet comes out, in Unix seconds. Only an album whose release
    /// day has not passed is asked about, so a released album costs no request. The instant
    /// comes from the gateway's tracklist, or is midnight of the release day when the gateway
    /// does not answer.
    async fn release_at(&self, album_id: &str, day: Option<ReleaseDate>) -> Option<i64> {
        let day = day?;
        if day.full_day()? < jiff::ZonedDateTime::now().date() {
            return None;
        }
        let page = json!({ "alb_id": album_id, "lang": "en", "header": true, "tab": 0 });
        match self.gw("deezer.pageAlbum", page).await {
            Ok(page) => wire::unlocks_at(&page["SONGS"]["data"]),
            Err(error) => {
                log::warn!("deezer: cannot read when album {album_id} comes out: {error:#}");
                day.upcoming_midnight()
            }
        }
    }

    async fn album_songs(&self, album_id: &str) -> Result<Vec<Track>> {
        let mut tracks = Vec::new();
        let mut offset = 0;
        loop {
            let path = format!(
                "/album/{}/tracks?index={offset}&limit={RELEASE_SONGS}",
                escape::component(album_id)
            );
            let page = self.public(&path).await?;
            let listed = page["data"].as_array().map_or(0, Vec::len);
            let total = wire::number(&page, &["total"]).unwrap_or(0) as usize;
            tracks.extend(wire::track_list(&page));
            offset += listed;
            if listed == 0 || offset >= total {
                return Ok(tracks);
            }
        }
    }

    /// Up to `limit` of what the artist put out, as Deezer lists it, which credits no artist.
    async fn releases(&self, artist_id: &str, limit: u32) -> Result<Vec<Album>> {
        let page = self
            .public(&format!(
                "/artist/{}/albums?limit={limit}",
                escape::component(artist_id)
            ))
            .await
            .with_context(|| format!("cannot load the releases of artist {artist_id}"))?;
        Ok(wire::rows(&page).iter().filter_map(wire::album).collect())
    }

    /// What Deezer answers [`VERSIONS`] with, null where it does not know the album.
    async fn named_versions(&self, album_id: &str, artist_id: &str) -> Result<Value> {
        let jwt = self.jwt().await?;
        let ids = json!({ "album": album_id, "artist": artist_id });
        let mut answer = self.pipe_answer(&jwt, VERSIONS, ids).await?;
        let data = answer.get_mut("data").map(Value::take).unwrap_or_default();
        if data["album"].is_null() {
            log::warn!(
                "deezer: no versions of album {album_id}: {}",
                answer["errors"]
            );
        }
        Ok(data)
    }

    /// Up to `SUGGESTIONS` artists Deezer lists as related, for the rail's artists tab.
    async fn similar_artists(&self, artist_id: &str) -> Result<Vec<SavedArtist>> {
        let page = self
            .public(&format!(
                "/artist/{}/related?limit={SUGGESTIONS}",
                escape::component(artist_id)
            ))
            .await
            .with_context(|| format!("cannot load artists related to {artist_id}"))?;
        Ok(page
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|artist| {
                Some(SavedArtist {
                    id: ItemId::provider(artist.get("id").and_then(wire::id)?),
                    name: wire::plain(artist, &["name"])?,
                    cover: artist
                        .get("picture_big")
                        .or_else(|| artist.get("picture_medium"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    added_at: None,
                })
            })
            .take(SUGGESTIONS)
            .collect())
    }

    /// One page of the web player's own layout, such as `home` or `channels/metal`, as
    /// `page.get` answers it with the cards Sonora draws.
    async fn page(&self, page: &str) -> Result<Value> {
        let mut support = serde_json::Map::new();
        for layout in GRIDS {
            support.insert(layout.to_owned(), json!(CARDS));
        }
        for layout in LISTS {
            support.insert(layout.to_owned(), json!(["track"]));
        }
        support.insert("filterable-grid".to_owned(), json!(["flow"]));
        self.gw(
            "page.get",
            json!({ "PAGE": page, "VERSION": "2.5", "SUPPORT": support, "LANG": "en" }),
        )
        .await
        .with_context(|| format!("cannot load the deezer page {page}"))
    }

    /// A page's title and the shelves on it. The Flow cards among them are remembered, so a
    /// Flow's own page can name it.
    async fn shelves(&self, page: &str) -> Result<(String, Vec<GenreSection>)> {
        let results = self.page(page).await?;
        let title = wire::plain(&results, &["title"]).unwrap_or_default();
        let user_id = self.user_id().await;
        let sections = wire::sections(&results, &user_id, &title);
        let mut flows = lock(&self.inner.flows);
        for item in sections.iter().flat_map(|section| &section.items) {
            if let GenreItem::Playlist(playlist) = item
                && playlist.id.as_str().starts_with(wire::FLOW)
            {
                flows.insert(playlist.id.to_string(), playlist.clone());
            }
        }
        drop(flows);
        Ok((title, sections))
    }

    /// A smart tracklist with its tracks, such as a daily mix or the weekly discovery.
    async fn smart_tracklist(&self, smart_id: &str) -> Result<PlaylistDetail> {
        let results = self
            .gw(
                "deezer.pageSmartTracklist",
                json!({ "SMARTTRACKLIST_ID": smart_id, "start": 0, "nb": LIBRARY_PAGE }),
            )
            .await
            .with_context(|| format!("cannot load the smart tracklist {smart_id}"))?;
        let tracks = results
            .get("SONGS")
            .map(wire::track_list)
            .unwrap_or_default();
        let mut playlist = wire::smart_tracklist(&results["DATA"])
            .with_context(|| format!("cannot read the smart tracklist {smart_id}"))?;
        playlist.track_count = tracks.len() as u32;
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

    /// A stretch of the Flow with config `config`. Deezer deals a Flow out a dozen tracks at a
    /// time and never the same way twice, so it is asked `FLOW_ROUNDS` times at once and the
    /// tracks dealt more than once are kept once. It fails only when every round does.
    async fn flow(&self, config: &str) -> Result<PlaylistDetail> {
        let user_id = self.user_id().await;
        let body = json!({ "user_id": user_id, "config_id": config });
        let rounds = futures::future::join_all(
            (0..FLOW_ROUNDS).map(|_| self.gw("radio.getUserRadio", body.clone())),
        )
        .await;
        let mut seen = HashSet::new();
        let mut tracks = Vec::new();
        let mut failure = None;
        for round in rounds {
            match round {
                Ok(results) => tracks.extend(
                    wire::track_list(&results)
                        .into_iter()
                        .filter(|track| seen.insert(track.id.clone())),
                ),
                Err(error) => failure = Some(error),
            }
        }
        if let (true, Some(error)) = (tracks.is_empty(), failure) {
            return Err(error.context(format!("cannot load the flow {config}")));
        }
        let id = format!("{}{config}", wire::FLOW);
        let known = lock(&self.inner.flows).get(&id).cloned();
        let mut playlist = match known {
            Some(playlist) => playlist,
            None => wire::flow(&json!({ "id": config }))
                .with_context(|| format!("cannot read the flow {config}"))?,
        };
        playlist.track_count = tracks.len() as u32;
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

    /// The full gateway record of one track: metadata plus the `TRACK_TOKEN` playback needs.
    /// A region-locked track comes with a `FALLBACK` record of another release of the same
    /// song, and that one is what plays.
    async fn track_data(&self, track_id: &str) -> Result<Value> {
        let results = self
            .gw("song.getData", json!({ "SNG_ID": track_id }))
            .await
            .with_context(|| format!("cannot load the deezer track {track_id}"))?;
        match results
            .get("FALLBACK")
            .filter(|fallback| !fallback.is_null())
        {
            Some(fallback) => Ok(fallback.clone()),
            None => Ok(results),
        }
    }

    /// Opens the audio of a track at `quality`, or the best below it the license covers: track
    /// token, then a stream url from `get_url`, then the GET itself.
    pub async fn open_stream(&self, track_id: &str, quality: Quality) -> Result<Opened> {
        let data = self.track_data(track_id).await?;
        let (effective_id, token) = playable(track_id, &data)?;
        let duration = wire::number(&data, &["DURATION"]).map(Duration::from_secs);
        let loudness = wire::decimal(&data, &["GAIN"])
            .filter(|lufs| (-70.0..0.0).contains(lufs))
            .map(|lufs| Loudness {
                lufs: lufs as f32,
                peak: None,
            });

        let license = self.inner.session.read().await.license_token.clone();
        let formats: &[&'static str] = match effective_id.starts_with('-') {
            true => &[UPLOAD_FORMAT],
            false => formats_from(quality),
        };
        let mut last = anyhow::anyhow!("no format was offered");
        for &format in formats {
            match self.stream_url(&license, token, format).await {
                Ok(Some(url)) => {
                    log::debug!("deezer: {effective_id} streams as {format}");
                    let response = self
                        .inner
                        .http
                        .get(&url)
                        .send()
                        .await
                        .context("cannot stream the deezer track")?
                        .error_for_status()
                        .context("the deezer cdn refused the stream")?;
                    let key = self.track_key(&effective_id);
                    return Ok(Opened {
                        response,
                        url,
                        format,
                        key,
                        effective_id,
                        duration,
                        loudness,
                    });
                }
                Ok(None) => last = anyhow::anyhow!("format {format} is not licensed"),
                Err(error) => last = error,
            }
        }
        Err(last.context("the deezer track has no playable stream"))
    }

    /// A fresh signed url for the stream of `track_id` in `format`, for a download whose url
    /// was refused. It fails when Deezer now serves another stream for the track, whose bytes
    /// and key differ from the one being downloaded.
    pub async fn media_url(
        &self,
        track_id: &str,
        effective_id: &str,
        format: &str,
    ) -> Result<String> {
        let data = self.track_data(track_id).await?;
        let (now, token) = playable(track_id, &data)?;
        if now != effective_id {
            bail!("deezer now streams {now} for the track {track_id} rather than {effective_id}");
        }
        let license = self.inner.session.read().await.license_token.clone();
        self.stream_url(&license, token, format)
            .await?
            .with_context(|| format!("format {format} is no longer licensed for {track_id}"))
    }

    /// The client the gateway is called through, for a caller that has no better one.
    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.inner.http
    }

    /// The Blowfish key of the stream with id `effective_id`, which needs nothing from the network.
    pub fn track_key(&self, effective_id: &str) -> decrypt::Secret {
        let secret = self.inner.secret.get().copied().unwrap_or_default();
        decrypt::track_key(effective_id, &secret)
    }

    /// One `get_url` attempt for one format. None when the license does not cover it.
    async fn stream_url(&self, license: &str, token: &str, format: &str) -> Result<Option<String>> {
        let payload = json!({
            "license_token": license,
            "media": [{ "type": "FULL", "formats": [{ "cipher": "BF_CBC_STRIPE", "format": format }] }],
            "track_tokens": [token],
        });
        let answer: Value = self
            .inner
            .http
            .post(MEDIA)
            .json(&payload)
            .send()
            .await
            .context("cannot reach the deezer media api")?
            .json()
            .await
            .context("cannot read the deezer media api answer")?;
        let entry = &answer["data"][0];
        if let Some(errors) = entry.get("errors").and_then(Value::as_array)
            && !errors.is_empty()
        {
            return Ok(None);
        }
        Ok(entry["media"][0]["sources"][0]["url"]
            .as_str()
            .map(str::to_owned))
    }
}

#[async_trait]
impl MusicApi for DeezerClient {
    /// No link for a smart tracklist or a Flow, since Deezer makes each for one listener, nor
    /// for an upload of the listener's own, whose id is negative.
    fn share_url(&self, kind: MediaKind, id: &str) -> Option<String> {
        if id.starts_with(wire::SMART) || id.starts_with(wire::FLOW) || id.starts_with('-') {
            return None;
        }
        let kind = match kind {
            MediaKind::Track => "track",
            MediaKind::Album => "album",
            MediaKind::Artist => "artist",
            MediaKind::Playlist => "playlist",
        };
        Some(format!(
            "https://www.deezer.com/{kind}/{}",
            escape::component(id)
        ))
    }

    async fn profile(&self) -> Result<UserProfile> {
        Ok(self.inner.session.read().await.profile.clone())
    }

    async fn artist(&self, artist_id: &str) -> Result<Artist> {
        let artist = escape::component(artist_id);
        let detail_path = format!("/artist/{artist}");
        let top_path = format!("/artist/{artist}/top?limit=20");
        let albums_path = format!("/artist/{artist}/albums?limit={DISCOGRAPHY}");
        let (detail, top, albums) = tokio::join!(
            self.public(&detail_path),
            self.public(&top_path),
            self.public(&albums_path),
        );
        let detail = detail.context("cannot load the artist")?;
        let own = ArtistRef {
            name: wire::plain(&detail, &["name"]).unwrap_or_default(),
            id: Some(ItemId::provider(artist_id)),
            channel: false,
        };
        let albums: Vec<Album> = albums
            .map(|page| {
                page.get("data")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(wire::album)
                    .map(|album| album.credit(&own))
                    .collect()
            })
            .unwrap_or_default();
        let today = jiff::ZonedDateTime::now().date();
        let upcoming = albums.iter().find(|album| {
            album
                .release_date
                .and_then(ReleaseDate::full_day)
                .is_some_and(|day| day >= today)
        });
        let upcoming_release = match upcoming {
            Some(album) => self
                .release_at(album.id.as_str(), album.release_date)
                .await
                .map(|release_at| UpcomingRelease {
                    album: album.clone(),
                    release_at,
                }),
            None => None,
        };
        Ok(Artist {
            upcoming_release,
            name: own.name.clone(),
            cover_large: detail
                .get("picture_xl")
                .or_else(|| detail.get("picture_big"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            banner: None,
            biography: None,
            monthly_listeners: wire::number(&detail, &["nb_fan"]),
            followers: None,
            top_tracks: top.map(|page| wire::track_list(&page)).unwrap_or_default(),
            albums: music::newest_first(albums),
        })
    }

    /// The releases the artist features on, in Deezer's order. The overview already holds the
    /// artist's own albums and top tracks, so those stay as they are. A release listed twice
    /// under the same title and artists, such as a clean and an explicit edition, is kept once.
    async fn artist_catalogue(&self, artist_id: &str, _known: &[Track]) -> Result<ArtistCatalogue> {
        let releases = self
            .gw(
                "album.getDiscography",
                json!({
                    "art_id": artist_id,
                    "discography_mode": "all",
                    "filter_role_id": [FEATURED_ROLE],
                    "nb": APPEARANCES,
                    "nb_songs": 0,
                    "start": 0,
                }),
            )
            .await
            .context("cannot load what the artist appears on")?;
        let mut seen = HashSet::new();
        let appears_on = releases["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(wire::album)
            .filter(|album| seen.insert((album.name.to_lowercase(), album.artists.to_lowercase())))
            .collect();
        Ok(ArtistCatalogue {
            appears_on,
            ..ArtistCatalogue::default()
        })
    }

    /// Keeps Deezer's top hundred first, then ranks the artist's releases by song rank.
    /// If the gateway fails, playback keeps the songs already read.
    async fn artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let top_path = format!(
            "/artist/{}/top?limit={TOP_SONGS}",
            escape::component(artist_id)
        );
        let mut discography = json!({
            "art_id": artist_id,
            "discography_mode": "all",
            "filter_role_id": [0],
            "nb": WHOLE_RELEASES,
            "nb_songs": RELEASE_SONGS,
            "start": 0,
        });
        let (top, first) = tokio::join!(
            self.public(&top_path),
            self.gw("album.getDiscography", discography.clone()),
        );
        let mut tracks = wire::track_list(&top.context("cannot load the artist's top tracks")?);
        let mut answer = first;
        let mut start = 0;
        let mut seen = HashSet::new();
        let mut ranked = Vec::new();
        loop {
            let releases = match answer {
                Ok(releases) => releases,
                Err(error) => {
                    log::warn!("deezer: cannot read the songs of artist {artist_id}: {error:#}");
                    break;
                }
            };
            let Some(releases) = releases["data"].as_array() else {
                break;
            };
            let mut fresh = false;
            for release in releases {
                let Some(id) = wire::id(&release["ALB_ID"]) else {
                    continue;
                };
                if !seen.insert(id.clone()) {
                    continue;
                }
                fresh = true;
                let songs = &release["SONGS"];
                ranked.extend(
                    songs["data"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|song| {
                            Some((
                                wire::number(song, &["RANK_SNG"]).unwrap_or(0),
                                wire::track(song)?,
                            ))
                        }),
                );
                let mut offset = songs["data"].as_array().map_or(0, Vec::len);
                let total = wire::number(songs, &["total"]).unwrap_or(offset as u64);
                while (offset as u64) < total {
                    let path = format!(
                        "/album/{}/tracks?index={offset}&limit={RELEASE_SONGS}",
                        escape::component(&id)
                    );
                    let page = match self.public(&path).await {
                        Ok(page) => page,
                        Err(error) => {
                            log::warn!("deezer: cannot read more songs of album {id}: {error:#}");
                            break;
                        }
                    };
                    let Some(songs) = page["data"].as_array().filter(|songs| !songs.is_empty())
                    else {
                        break;
                    };
                    offset += songs.len();
                    ranked.extend(songs.iter().filter_map(|song| {
                        Some((
                            wire::number(song, &["rank"]).unwrap_or(0),
                            wire::track(song)?,
                        ))
                    }));
                }
            }
            if !fresh || releases.len() < WHOLE_RELEASES as usize {
                break;
            }
            start += releases.len();
            discography["start"] = json!(start);
            answer = self.gw("album.getDiscography", discography.clone()).await;
        }
        ranked.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        tracks.extend(ranked.into_iter().map(|(_, track)| track));
        Ok(music::artist_songs(tracks, artist_id))
    }

    async fn all_artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        discography::every_song(self, artist_id).await
    }

    async fn artist_profile(&self, artist_id: &str) -> Result<ArtistProfile> {
        let detail = self
            .public(&format!("/artist/{}", escape::component(artist_id)))
            .await
            .context("cannot load the artist")?;
        Ok(ArtistProfile {
            name: wire::plain(&detail, &["name"]).unwrap_or_default(),
            cover_large: detail
                .get("picture_xl")
                .or_else(|| detail.get("picture_big"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            biography: None,
        })
    }

    /// Answers from the portrait cache first and looks the rest up one at a time, so a
    /// batch never holds more than one slot of the quota while a search waits for its own.
    /// An artist the api will not answer for is left out.
    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>> {
        let mut images = HashMap::new();
        let mut missing = Vec::new();
        {
            let known = lock(&self.inner.portraits);
            for id in ids.into_iter().take(PORTRAIT_LIMIT) {
                match known.get(&id) {
                    Some(cover) => {
                        images.insert(id, cover.clone());
                    }
                    None => missing.push(id),
                }
            }
        }
        for id in missing {
            let Ok(detail) = self
                .public(&format!("/artist/{}", escape::component(&id)))
                .await
            else {
                continue;
            };
            let Some(cover) = detail
                .get("picture_big")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                continue;
            };
            lock(&self.inner.portraits).insert(id.clone(), cover.clone());
            images.insert(id, cover);
        }
        Ok(images)
    }

    async fn saved_tracks(&self) -> Result<Vec<Track>> {
        let mut pages = self.saved_tracks_paged().await?;
        let mut tracks = Vec::new();
        while let Some(page) = pages.recv().await {
            tracks.extend(page?.items);
        }
        Ok(tracks)
    }

    async fn saved_tracks_paged(&self) -> Result<Pages<Track>> {
        let (sink, pages) = tokio::sync::mpsc::channel(1);
        let client = self.clone();
        tokio::spawn(async move {
            let user_id = client.user_id().await;
            let mut start = 0;
            loop {
                let (page, listed) = match client.favorite_songs(&user_id, start).await {
                    Ok(answer) => answer,
                    Err(error) => {
                        sink.send(Err(error)).await.ok();
                        return;
                    }
                };
                start += listed;
                let last = listed == 0 || page.total.is_none_or(|total| start >= total);
                if sink.send(Ok(page)).await.is_err() || last {
                    return;
                }
            }
        });
        Ok(pages)
    }

    async fn set_track_saved(&self, track_id: &str, saved: bool) -> Result<()> {
        let method = match saved {
            true => "favorite_song.add",
            false => "favorite_song.remove",
        };
        self.favorite(method, "SNG_ID", track_id).await
    }

    async fn track(&self, track_id: &str) -> Result<Track> {
        let data = self.track_data(track_id).await?;
        wire::track(&data).with_context(|| format!("cannot read the deezer track {track_id}"))
    }

    async fn streamed(&self, stream: Stream) -> Result<()> {
        let Some(listen) = plays::listen(&stream) else {
            return Ok(());
        };
        self.gw("log.listen", listen)
            .await
            .context("cannot add the play to the deezer history")?;
        log::debug!("deezer: reported a play of {}", stream.track_id);
        Ok(())
    }

    async fn recently_played(&self) -> Result<Vec<Track>> {
        Ok(self.recently_played_page(None).await?.tracks)
    }

    async fn recently_played_page(&self, from: Option<&str>) -> Result<Plays> {
        let start: usize = from
            .map_or(Ok(0), str::parse)
            .context("cannot read where the next page of plays starts")?;
        let user_id = self.user_id().await;
        let results = self
            .gw(
                "user.getSongsHistory",
                json!({ "USER_ID": user_id, "start": start, "nb": HISTORY_PAGE }),
            )
            .await
            .context("cannot load the deezer history")?;
        let rows = results["data"].as_array().map_or(&[][..], Vec::as_slice);
        let end = start + rows.len();
        let more = wire::number(&results, &["total"]).is_some_and(|total| end < total as usize);
        Ok(Plays {
            tracks: rows.iter().filter_map(wire::played).collect(),
            next: (more && !rows.is_empty()).then(|| end.to_string()),
            dated: true,
        })
    }

    async fn credits(&self, track_id: &str) -> Result<Vec<music::Credit>> {
        let data = self.track_data(track_id).await?;
        let artists = wire::track(&data)
            .map(|track| track.artist_refs)
            .unwrap_or_default();
        Ok(wire::credits(&data, &artists))
    }

    async fn playlists(&self) -> Result<Vec<Playlist>> {
        let user_id = self.user_id().await;
        Ok(self
            .profile_tab("playlists")
            .await
            .context("cannot load the playlists")?
            .iter()
            .filter_map(|value| wire::playlist(value, &user_id))
            .collect())
    }

    async fn create_playlist(&self, name: &str) -> Result<String> {
        let results = self
            .gw(
                "playlist.create",
                json!({ "title": name, "status": 0, "description": "", "songs": [] }),
            )
            .await
            .context("cannot create the playlist")?;
        wire::id(&results)
            .or_else(|| wire::id(&results["PLAYLIST_ID"]))
            .context("the created playlist came back with no id")
    }

    async fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<()> {
        self.gw(
            "playlist.update",
            json!({ "playlist_id": playlist_id, "title": name }),
        )
        .await
        .context("cannot rename the playlist")?;
        Ok(())
    }

    async fn delete_playlist(&self, playlist_id: &str) -> Result<()> {
        self.gw("playlist.delete", json!({ "playlist_id": playlist_id }))
            .await
            .context("cannot delete the playlist")?;
        Ok(())
    }

    async fn remove_playlist_from_library(&self, _playlist_id: &str) -> Result<()> {
        bail!("deezer cannot unfollow a playlist")
    }

    async fn add_playlist_to_library(&self, _playlist_id: &str) -> Result<()> {
        bail!("deezer cannot follow a playlist")
    }

    async fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.gw(
            "playlist.addSongs",
            json!({ "playlist_id": playlist_id, "songs": [[track_id, 0]] }),
        )
        .await
        .context("cannot add the track to the playlist")?;
        Ok(())
    }

    async fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.gw(
            "playlist.deleteSongs",
            json!({ "playlist_id": playlist_id, "songs": [[track_id, 0]] }),
        )
        .await
        .context("cannot remove the track from the playlist")?;
        Ok(())
    }

    async fn saved_albums(&self) -> Result<Vec<Album>> {
        Ok(self
            .profile_tab("albums")
            .await
            .context("cannot load the favorite albums")?
            .iter()
            .filter_map(wire::album)
            .collect())
    }

    async fn set_album_saved(&self, album_id: &str, saved: bool) -> Result<()> {
        let method = match saved {
            true => "album.addFavorite",
            false => "album.deleteFavorite",
        };
        self.favorite(method, "ALB_ID", album_id).await
    }

    async fn saved_artists(&self) -> Result<Vec<SavedArtist>> {
        Ok(self
            .profile_tab("artists")
            .await
            .context("cannot load the favorite artists")?
            .iter()
            .filter_map(wire::saved_artist)
            .collect())
    }

    async fn set_artist_saved(&self, artist_id: &str, saved: bool) -> Result<()> {
        let method = match saved {
            true => "artist.addFavorite",
            false => "artist.deleteFavorite",
        };
        self.favorite(method, "ART_ID", artist_id).await
    }

    async fn album(&self, album_id: &str) -> Result<AlbumDetail> {
        let path = format!("/album/{}", escape::component(album_id));
        let (detail, songs) = tokio::join!(
            self.public(&path),
            tokio::time::timeout(TRACKLIST_WAIT, self.album_songs(album_id)),
        );
        let detail = detail.with_context(|| format!("cannot load the album {album_id}"))?;
        let album =
            wire::album(&detail).with_context(|| format!("cannot read the album {album_id}"))?;
        let mut tracks = match songs {
            Ok(Ok(songs)) => songs,
            Ok(Err(error)) => {
                log::warn!("deezer: cannot read the tracklist of album {album_id}: {error:#}");
                Vec::new()
            }
            Err(_) => {
                log::warn!("deezer: the tracklist of album {album_id} took too long");
                Vec::new()
            }
        };
        if tracks.is_empty() {
            tracks = detail
                .get("tracks")
                .map(wire::track_list)
                .unwrap_or_default();
        }
        let genres: Vec<_> = detail["genres"]["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|genre| genre["name"].as_str().map(str::to_owned))
            .collect();
        album.date_tracks(&mut tracks);
        for track in &mut tracks {
            wire::shelve(track, &album);
            if track.genres.is_empty() {
                track.genres.clone_from(&genres);
            }
        }
        let release_at = match tracks.iter().any(|track| !track.playable) {
            true => self.release_at(album_id, album.release_date).await,
            false => None,
        };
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
        let Some(artist_id) = artist_id else {
            return Ok(AlbumCatalogue::default());
        };
        let (named, releases, similar) = tokio::join!(
            tokio::time::timeout(VERSIONS_WAIT, self.named_versions(album_id, artist_id)),
            self.releases(artist_id, DISCOGRAPHY),
            self.similar_artists(artist_id),
        );
        let named = named
            .map_err(anyhow::Error::from)
            .flatten()
            .unwrap_or_else(|error| {
                log::warn!("deezer: cannot read the versions of album {album_id}: {error:#}");
                Value::Null
            });
        // Nothing read at all is an error rather than an empty rail, so the catalog does not
        // keep the empty answer for the rest of the session.
        let (mut releases, similar) = match (releases, similar) {
            (Err(error), Err(_)) => return Err(error.context("cannot read any recommendations")),
            pair => {
                if let Err(error) = &pair.0 {
                    log::warn!("deezer: cannot read more from this artist: {error:#}");
                }
                if let Err(error) = &pair.1 {
                    log::warn!("deezer: cannot read related artists: {error:#}");
                }
                (pair.0.unwrap_or_default(), pair.1.unwrap_or_default())
            }
        };
        let name = match wire::plain(&named["artist"], &["name"]) {
            Some(name) => name,
            None => self
                .public(&format!("/artist/{}", escape::component(artist_id)))
                .await
                .ok()
                .and_then(|detail| wire::plain(&detail, &["name"]))
                .unwrap_or_default(),
        };
        let own = ArtistRef {
            name,
            id: Some(ItemId::provider(artist_id)),
            channel: false,
        };
        let page = ItemId::provider(album_id);
        let versions = versions_of(&page, &releases, &named["album"]);
        let mut seen: HashSet<ItemId> = versions.iter().map(|album| album.id.clone()).collect();
        seen.insert(page);
        releases.retain(|album| !seen.contains(&album.id));
        let mut liked: Vec<Album> = editions::distinct(releases)
            .into_iter()
            .filter(|album| seen.insert(album.id.clone()))
            .take(SUGGESTIONS)
            .map(|album| album.credit(&own))
            .collect();
        // One artist at a time, so a thin rail never holds more than one slot of the
        // quota while a search waits for its own.
        if liked.len() < SUGGESTIONS && !similar.is_empty() {
            for artist in similar.iter().take(SIMILAR_ARTISTS) {
                if liked.len() >= SUGGESTIONS {
                    break;
                }
                match self.releases(artist.id.as_str(), SIMILAR_LISTING).await {
                    Ok(releases) => {
                        let theirs = ArtistRef {
                            name: artist.name.clone(),
                            id: Some(ItemId::provider(artist.id.to_string())),
                            channel: false,
                        };
                        let wanted = SIMILAR_RELEASES.min(SUGGESTIONS - liked.len());
                        liked.extend(
                            editions::distinct(releases)
                                .into_iter()
                                .filter(|album| seen.insert(album.id.clone()))
                                .take(wanted)
                                .map(|album| album.credit(&theirs)),
                        );
                    }
                    Err(error) => {
                        log::warn!(
                            "deezer: cannot load albums by similar artist {}: {error:#}",
                            artist.id
                        );
                    }
                }
            }
        }
        Ok(AlbumCatalogue {
            versions: versions
                .into_iter()
                .map(|album| album.credit(&own))
                .collect(),
            also_like: liked,
            similar,
        })
    }

    /// A playlist, or a smart tracklist or Flow wearing a playlist's id.
    async fn playlist(&self, playlist_id: &str) -> Result<PlaylistDetail> {
        if let Some(smart_id) = playlist_id.strip_prefix(wire::SMART) {
            return self.smart_tracklist(smart_id).await;
        }
        if let Some(config) = playlist_id.strip_prefix(wire::FLOW) {
            return self.flow(config).await;
        }
        // the gateway, not the public api: only it can see the user's private playlists
        let results = self
            .gw(
                "deezer.pagePlaylist",
                json!({
                    "playlist_id": playlist_id,
                    "start": 0,
                    "nb": LIBRARY_PAGE,
                    "lang": "en",
                    "tab": 0,
                    "tags": true,
                    "header": true,
                }),
            )
            .await
            .with_context(|| format!("cannot load the playlist {playlist_id}"))?;
        let user_id = self.user_id().await;
        let data = &results["DATA"];
        let songs = &results["SONGS"];
        let mut tracks = wire::track_list(songs);
        let mut fetched = songs["data"].as_array().map_or(0, Vec::len);
        let total = wire::number(songs, &["total"]).map_or(0, |total| total as usize);
        // The page holds the first rows only, and a playlist can run to 5000 songs.
        while fetched < total {
            let page = self
                .gw(
                    "playlist.getSongs",
                    json!({ "playlist_id": playlist_id, "start": fetched, "nb": LIBRARY_PAGE }),
                )
                .await
                .with_context(|| format!("cannot load the playlist {playlist_id}"))?;
            let rows = page["data"].as_array().map_or(0, Vec::len);
            if rows == 0 {
                break;
            }
            fetched += rows;
            tracks.extend(wire::track_list(&page));
        }
        let mut playlist = wire::playlist(data, &user_id)
            .with_context(|| format!("cannot read the playlist {playlist_id}"))?;
        if playlist.track_count == 0 {
            playlist.track_count = tracks.len() as u32;
        }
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

    async fn playlist_covers(&self, playlist_id: &str, wanted: usize) -> Result<Vec<String>> {
        let tracks = self.playlist_tracks(playlist_id).await?;
        Ok(distinct_covers(&tracks, wanted))
    }

    async fn search(&self, query: &str) -> Result<Vec<Track>> {
        let page = self
            .public(&format!("/search?q={}&limit=50", escape::component(query)))
            .await
            .context("cannot search deezer")?;
        Ok(wire::track_list(&page))
    }

    async fn search_albums(&self, query: &str) -> Result<Vec<Album>> {
        let page = self
            .public(&format!(
                "/search/album?q={}&limit=30",
                escape::component(query)
            ))
            .await
            .context("cannot search deezer albums")?;
        Ok(page
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(wire::album)
            .collect())
    }

    async fn search_artists(&self, query: &str) -> Result<Vec<SavedArtist>> {
        let page = self
            .public(&format!(
                "/search/artist?q={}&limit=30",
                escape::component(query)
            ))
            .await
            .context("cannot search deezer artists")?;
        Ok(page
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(wire::saved_artist)
            .collect())
    }

    async fn search_playlists(&self, query: &str) -> Result<Vec<Playlist>> {
        let page = self
            .public(&format!(
                "/search/playlist?q={}&limit=30",
                escape::component(query)
            ))
            .await
            .context("cannot search deezer playlists")?;
        Ok(page
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|value| wire::playlist(value, ""))
            .collect())
    }

    /// The web player's home page, shelf for shelf.
    async fn home(&self) -> Result<HomeFeed> {
        let (_, sections) = self.shelves("home").await?;
        Ok(HomeFeed {
            sections,
            ..HomeFeed::default()
        })
    }

    async fn genres(&self) -> Result<Vec<Genre>> {
        let page = self.page(EXPLORE).await?;
        let mut seen = HashSet::new();
        Ok(wire::explore(&page)
            .into_iter()
            .filter(|genre| seen.insert(genre.id.clone()))
            .collect())
    }

    /// A channel page, whose id is the path `page.get` opens it by.
    async fn genre(&self, genre_id: &str) -> Result<GenreDetail> {
        if !genre_id.starts_with("channels/") {
            bail!("{genre_id} is not a deezer channel");
        }
        let (name, sections) = self.shelves(genre_id).await?;
        Ok(GenreDetail {
            name,
            featured: Vec::new(),
            sections,
        })
    }
}

impl DeezerClient {
    /// What an artist put out from `since` onwards, and whether there are older releases. Deezer
    /// lists them in no order, so the whole list is read, which is one request.
    async fn releases_of(
        &self,
        artist_id: &str,
        since: Date,
        appearances: bool,
    ) -> Result<(ArtistCatalogue, bool)> {
        let path = format!(
            "/artist/{}/albums?limit={DISCOGRAPHY}",
            escape::component(artist_id)
        );
        let albums = match self.public(&path).await {
            Ok(page) => page["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(wire::album)
                .collect(),
            Err(error) if error.is::<Missing>() => Vec::new(),
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("cannot load the releases of artist {artist_id}"));
            }
        };
        let appears_on = match appearances {
            true => self.artist_catalogue(artist_id, &[]).await?.appears_on,
            false => Vec::new(),
        };
        let catalogue = ArtistCatalogue {
            albums,
            appears_on,
            ..ArtistCatalogue::default()
        };
        Ok(catalogue.released_since(since))
    }
}

#[async_trait]
impl NewReleases for DeezerClient {
    async fn releases_since(
        &self,
        artist_ids: &[String],
        since: Date,
        appearances: bool,
    ) -> Result<Vec<Result<(ArtistCatalogue, bool)>>> {
        let reads: Vec<_> = artist_ids
            .iter()
            .map(|id| self.releases_of(id, since, appearances))
            .collect();
        Ok(stream::iter(reads)
            .buffered(RELEASES_AT_ONCE)
            .collect()
            .await)
    }
}

#[async_trait]
impl Radio for DeezerClient {
    async fn track_radio(
        &self,
        track_id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let results = self
            .gw(
                "song.getSearchTrackMix",
                json!({ "SNG_ID": track_id, "start": 0, "nb": 25 }),
            )
            .await;
        match results {
            Ok(results) => Ok((wire::track_list(&results), None)),
            Err(error) => {
                log::warn!("deezer: no track radio for {track_id}: {error:#}");
                Ok((Vec::new(), None))
            }
        }
    }
}

/// Deezer answers one track per ISRC, the one its catalog ranks first.
#[async_trait]
impl IsrcLookup for DeezerClient {
    async fn by_isrc(&self, isrc: &Isrc) -> Result<Vec<Track>> {
        match self.public(&format!("/track/isrc:{isrc}")).await {
            Ok(found) => Ok(wire::track(&found).into_iter().collect()),
            Err(error) if error.is::<Missing>() => Ok(Vec::new()),
            Err(error) => Err(error).context("cannot look an isrc up on deezer"),
        }
    }
}

#[async_trait]
impl CollectionRadio for DeezerClient {
    fn seeds(&self) -> &'static [RadioSeed] {
        &[RadioSeed::Artist]
    }

    /// The artist's radio. Deezer keeps none for an album or a playlist, so theirs is blended.
    async fn collection_radio(
        &self,
        _seed: RadioSeed,
        id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let page = self
            .public(&format!("/artist/{}/radio?limit=50", escape::component(id)))
            .await
            .context("cannot load the artist radio")?;
        Ok((wire::track_list(&page), None))
    }
}

#[async_trait]
impl PlaylistOrder for DeezerClient {
    /// Deezer takes a playlist's whole order in one write, the way its web player sends a drag.
    async fn reorder_playlist(
        &self,
        playlist_id: &str,
        seen: &[String],
        wanted: &[String],
    ) -> Result<()> {
        let mut listed = Vec::new();
        loop {
            let results = self
                .gw(
                    "playlist.getSongs",
                    json!({ "playlist_id": playlist_id, "start": listed.len(), "nb": LIBRARY_PAGE }),
                )
                .await
                .context("cannot load the playlist")?;
            let rows = results["data"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            listed.extend(rows.iter().map(|row| row.get("SNG_ID").and_then(wire::id)));
            let total = wire::number(&results, &["total"]).map_or(0, |total| total as usize);
            if rows.is_empty() || listed.len() >= total {
                break;
            }
        }
        let listed: Vec<Option<&str>> = listed.iter().map(Option::as_deref).collect();
        music::order::confirm(&listed, seen)?;
        music::order::moves(seen, wanted)?;
        self.gw(
            "playlist.updateOrder",
            json!({ "playlist_id": playlist_id, "position": "0", "order": wanted }),
        )
        .await
        .context("cannot reorder the playlist")?;
        Ok(())
    }
}

#[async_trait]
impl PlaylistCovers for DeezerClient {
    async fn edit_playlist_appearance(
        &self,
        playlist_id: &str,
        name: Option<&str>,
        image: Option<&[u8]>,
    ) -> Result<Option<String>> {
        let jwt = self.jwt().await?;
        match image {
            Some(image) => {
                let jpeg = cover::square_jpeg(image, COVER_LIMITS)?;
                let picture = self.upload_picture(&jwt, jpeg).await?;
                self.pipe(
                    &jwt,
                    SET_PICTURE,
                    json!({ "playlistId": playlist_id, "picture": picture }),
                )
                .await
                .context("cannot attach the picture")?;
            }
            None => {
                let answer = self
                    .pipe(&jwt, RESET_PICTURE, json!({ "playlistId": playlist_id }))
                    .await
                    .context("cannot reset the picture")?;
                let reset = &answer["data"]["resetDefaultPlaylistCover"];
                if reset["__typename"] != "ResetDefaultPlaylistCoverMutationOutput" {
                    bail!("deezer would not reset the picture: {reset}");
                }
            }
        }
        if let Some(name) = name {
            self.rename_playlist(playlist_id, name).await?;
        }
        Ok(music::features::current_cover(self, playlist_id).await)
    }
}

/// The other versions of the album `page`, from the artist's `releases` and from what Deezer
/// answers of the album in [`VERSIONS`]. A release in both keeps what the listing says,
/// since its date is the edition's own rather than the album's.
fn versions_of(page: &ItemId, releases: &[Album], named: &Value) -> Vec<Album> {
    let others: Vec<Album> = named["alternativeVersions"]["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|edge| wire::release(&edge["node"]))
        .collect();
    let known: HashSet<ItemId> = others.iter().map(|album| album.id.clone()).collect();
    let mut pool = releases.to_vec();
    for album in wire::release(named).into_iter().chain(others) {
        if pool.iter().all(|listed| listed.id != album.id) {
            pool.push(album);
        }
    }
    let name = pool
        .iter()
        .find(|album| album.id == *page)
        .map_or("", |album| album.name.as_str());
    let own = pool
        .iter()
        .filter(|album| known.contains(&album.id) && album.id != *page)
        .cloned()
        .collect();
    editions::merged(name, own, editions::versions(&pool, page))
}

/// Locks a mutex whose guarded value is still sound after a panic elsewhere.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Where in `FORMATS` the best format a plan covers sits, from the `OPTIONS` of
/// `deezer.getUserData`. A level the options do not mention counts as covered, so an account
/// that says nothing about its plan is asked for every format. Deezer has no hi-res flag, since a
/// lossless plan is licensed for `FLAC_24` too.
fn plan(options: &Value) -> usize {
    let covers = |keys: [&str; 2]| {
        let flags = keys
            .iter()
            .filter_map(|key| options.get(key))
            .filter_map(|value| value.as_bool().or_else(|| value.as_u64().map(|on| on != 0)))
            .collect::<Vec<_>>();
        flags.is_empty() || flags.contains(&true)
    };
    match (
        covers(["web_lossless", "mobile_lossless"]),
        covers(["web_hq", "mobile_hq"]),
    ) {
        (true, _) => 0,
        (false, true) => 2,
        (false, false) => 3,
    }
}

/// The id of the stream a gateway track record plays and the token `get_url` takes for it.
fn playable<'a>(track_id: &str, data: &'a Value) -> Result<(String, &'a str)> {
    let effective_id = wire::id(&data["SNG_ID"])
        .with_context(|| format!("the deezer track {track_id} names no id"))?;
    let token = wire::text(data, &["TRACK_TOKEN"])
        .filter(|token| !token.is_empty())
        .with_context(|| format!("the deezer track {track_id} is not playable"))?;
    Ok((effective_id, token))
}

/// How a stream served as `format` is encoded, going by its level in `QUALITIES`. `None` for an
/// upload, whose bit rate Deezer does not say.
pub(crate) fn encoding(format: &str) -> Option<Encoding> {
    let level = FORMATS.iter().position(|known| *known == format)?;
    Some(QUALITIES.get(level)?.encoding)
}

/// The formats to try for a level, from its own down to the lowest.
fn formats_from(quality: Quality) -> &'static [&'static str] {
    let first = match quality.within(QUALITIES) {
        Quality::HiRes => 0,
        Quality::Lossless => 1,
        Quality::High => 2,
        Quality::Normal | Quality::Low => 3,
    };
    &FORMATS[first..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_come_from_deezer_and_from_the_names_in_the_listing() {
        let listed = |id: u32, title: &str, explicit: bool, date: &str| {
            wire::album(&json!({
                "id": id, "title": title, "explicit_lyrics": explicit,
                "record_type": "album", "release_date": date,
            }))
            .unwrap()
        };
        let node = |id: &str, title: &str, explicit: bool| {
            json!({
                "id": id, "displayTitle": title, "isExplicit": explicit, "type": "ALBUM",
                "tracksCount": 12, "releaseDate": "2024-08-23T00:00:00.000Z",
            })
        };
        let releases = [
            listed(1, "Sweet (Deluxe)", true, "2025-02-14"),
            listed(2, "Sweet", true, "2024-08-23"),
            listed(3, "Sweet (Live)", false, "2025-06-01"),
            listed(4, "Sweet 25", true, "2025-08-23"),
            listed(5, "Other", false, "2020-01-01"),
        ];
        // the clean edition is the page's own album and is missing from the artist's listing
        let mut named = node("9", "Sweet", false);
        named["alternativeVersions"] = json!({ "edges": [
            { "node": node("4", "Sweet 25", true) },
            { "node": node("1", "Sweet (Deluxe)", true) },
            { "node": node("2", "Sweet", true) },
        ] });
        let ids = |page: &str, named: &Value| -> Vec<String> {
            versions_of(&ItemId::provider(page), &releases, named)
                .iter()
                .map(|album| album.id.to_string())
                .collect()
        };

        assert_eq!(ids("9", &named), ["2", "1", "4", "3"]);
        assert_eq!(ids("2", &Value::Null), ["1", "3"]);
        let deluxe = &versions_of(&ItemId::provider("9"), &releases, &named)[1];
        assert_eq!(deluxe.year, 2025);
    }
}
