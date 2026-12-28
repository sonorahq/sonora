//! Tidal data access over `api.tidal.com`, the api the official players use. It reads `v1`
//! for nearly everything and `v2` for the home feed, account pages and a playlist's visibility.
//! Every call carries the account's country, which decides what the catalog holds, and a bearer
//! token renewed in place before it runs out.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use engine::Loudness;
use futures::stream::{self, StreamExt as _, TryStreamExt as _};
use jiff::civil::Date;
use md5::{Digest as _, Md5};
use music::cover::{self, CoverLimits};
use music::features::{
    CollectionRadio, FolderEdits, IsrcLookup, NewReleases, PlaylistCovers, PlaylistFolders,
    PlaylistOrder, PlaylistVisibility, Profiles as _, Radio,
};
use music::{
    Album, AlbumCatalogue, AlbumDetail, Artist, ArtistCatalogue, ArtistProfile, Encoding, Filed,
    Genre, GenreDetail, GenreItem, GenreSection, HomeFeed, Isrc, ItemId, MediaKind, MusicApi,
    Offer, OutlineEntry, Page, Pages, Playlist, PlaylistDetail, PlaylistFolder, Quality, RadioSeed,
    SUGGESTIONS, SavedArtist, SignInFailure, SignInProblem, Stream, Track, UserProfile,
    distinct_covers, editions, escape,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::sync::RwLock;

use crate::auth::{self, Credentials, Lane};
use crate::manifest::Manifest;
use crate::{lock, plays, wire};

const V1: &str = "https://api.tidal.com/v1";
const V2: &str = "https://api.tidal.com/v2";
/// Tidal's published api, which removes a playlist row by its id rather than its position.
pub(crate) const OPENAPI: &str = "https://openapi.tidal.com/v2";
/// How many releases one request for the new ones of an artist reads. Few artists put out more in
/// the months the feed covers.
const RELEASES_PAGE: usize = 25;
/// How many artists of a batch are asked for their new releases at once.
const RELEASES_AT_ONCE: usize = 2;
/// How many of the tracks sharing an ISRC are read. Tidal lists every release of a recording,
/// and the first few hold the album and the single it is shared from.
const ISRC_TRACKS: usize = 5;

/// The web player version every call names. The `v2` home feed refuses a call without one
/// with a bare `400`, and the rest of the api ignores it. It is the version tidalapi sends.
/// When Tidal retires it the home feed stops loading, and the current one is in the
/// `x-tidal-client-version` header the web player at listen.tidal.com sends.
const CLIENT_VERSION: &str = "2025.7.16";
/// The parameters the web player sends when it asks for a page to draw.
pub(crate) const WEB: [(&str, &str); 3] = [
    ("deviceType", "BROWSER"),
    ("locale", "en_US"),
    ("platform", "WEB"),
];
/// Where an account without a subscription gets a plan Tidal streams full tracks to.
const PLANS: &str = "https://tidal.com/pricing";

/// The levels Tidal serves, best first. Hi-res comes as DASH segments of FLAC, lossless as one
/// FLAC file, high as AAC at 320 kbps and low as HE-AAC at 96 kbps.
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
        encoding: Encoding::Aac { kbps: 320 },
        up_to: false,
    },
    Offer {
        quality: Quality::Low,
        encoding: Encoding::Aac { kbps: 96 },
        up_to: false,
    },
];
/// What a track is asked for again at when the stream it was given is one Sonora cannot play,
/// such as a protected or spatial one. CD quality comes as one plain FLAC file.
const FALLBACK_QUALITY: &str = "LOSSLESS";

/// How many rows a listing asks for at once. Tidal refuses more than this on most listings.
const PAGE: usize = 100;
/// Favorites are listed a thousand at a time, which Tidal allows on those listings, so a
/// large library takes a handful of requests rather than dozens.
const FAVORITES_PAGE: usize = 1000;
/// The listing of the listener's own and followed playlists refuses more than fifty.
const PLAYLIST_PAGE: usize = 50;
/// The most pages one listing is read to, so an enormous library cannot run away.
pub(crate) const PAGES: usize = 200;
/// How many pages a library listing buffers ahead of the page reading them.
const FAN: usize = 4;

/// Favorites newest first. Without it Tidal lists them in no useful order.
/// The collection folder every playlist and folder sits under.
const ROOT_FOLDER: &str = "root";
const LATEST: &[(&str, &str)] = &[("order", "DATE"), ("orderDirection", "DESC")];

/// How many similar artists lend their releases to a thin album rail, and how many each lends.
const SIMILAR_ARTISTS: usize = 6;
const SIMILAR_RELEASES: usize = 2;
/// How many releases of a similar artist are read to find those. A new album alone can take a
/// dozen, as every version comes in several masters.
const SIMILAR_LISTING: usize = 25;
/// The most releases of an artist an album page looks for other versions among.
const DISCOGRAPHY: usize = 500;

/// How many times a playlist write is run while it finds the playlist stale, and how much
/// longer each wait between runs is, so a write that followed the last within moments finds
/// Tidal caught up. Three runs wait three seconds at most.
/// What Tidal's own apps upload as a picture: a square JPEG of at most 1280 pixels.
const COVER_LIMITS: CoverLimits = CoverLimits {
    side: 1280,
    bytes: 4 * 1024 * 1024,
};
/// How many times an uploaded artwork is looked at while Tidal processes it.
const ARTWORK_POLLS: u32 = 25;
const ARTWORK_POLL: Duration = Duration::from_millis(800);
const EDIT_ATTEMPTS: u32 = 3;
const EDIT_SETTLE: Duration = Duration::from_secs(1);
/// How many times a reorder reads the playlist back, `EDIT_SETTLE` apart, before it takes the
/// move for dropped.
const MOVE_READS: u32 = 4;
/// How many tracks one write adds to a playlist, so a long addition goes in a few pieces
/// rather than one request Tidal may refuse.
const ADD_CHUNK: usize = 100;

/// How many artist lookups run at once, for portraits and for an album's recommendations.
const LOOKUPS: usize = 4;
/// How many releases the published api answers for at once. It refuses more.
const BATCH: usize = 20;
/// How many songs of each release such an answer carries.
const BATCH_SONGS: u32 = 20;
/// The page size for Tidal's ranked artist songs.
const ARTIST_TRACKS: usize = 1000;
/// How many tracks a station asks for.
const RADIO: &str = "100";
/// How many results a search asks for.
const SEARCH: &str = "50";
/// How many playlists, albums and tracks a genre page shows of each.
const GENRE_SHELF: &str = "50";

/// The longest a call waits out a `429` before asking once more.
const BACKOFF_CEILING: Duration = Duration::from_secs(10);

/// How long a connection may take to open, and how long a request may wait between two reads.
const CONNECT: Duration = Duration::from_secs(10);
const STALL: Duration = Duration::from_secs(20);

/// The sub-statuses of a `401` that are about the token rather than one thing it asked for: a
/// token whose session Tidal has ended, a missing or invalid one, and an expired one. Only these,
/// or no sub-status at all, renew the token. Any other `401` on a resource, such as 4005 for a
/// track Tidal will not play here, is that resource's own refusal.
const TOKEN_TROUBLE: [u64; 4] = [6004, 11001, 11002, 11003];

/// Held while a token is renewed, by every session in the process. Two sessions holding the
/// same refresh token then never spend it at once, and the second picks up the first's renewal.
static RENEWING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The generation a session runs at until its sign-in is stored. No sign-out count reaches it,
/// so nothing the session renews is written before the sign-in has fully worked.
const UNSTORED: u64 = u64::MAX;

/// A signed-in Tidal session, with the api calls behind [`MusicApi`] and the playback lookup.
/// Clones share one session, so a token renewed by one is the token every clone uses next.
#[derive(Clone)]
pub struct TidalClient {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    credentials: RwLock<Credentials>,
    /// The sign-out count the session began at, so its renewals stop being kept once the
    /// listener signs out. A new sign-in holds [`UNSTORED`] until it is stored.
    generation: AtomicU64,
    /// Artist portraits already looked up, so a search that ranks the same artists on every
    /// keystroke does not ask for them again.
    portraits: Mutex<HashMap<String, String>>,
    /// Tidal has refused the session for good, which is what `alive` reports so the app can
    /// send the listener back to sign in.
    revoked: AtomicBool,
}

/// What a call sends in its body.
#[derive(Clone, Copy)]
enum Payload<'a> {
    Empty,
    Form(&'a [(&'a str, &'a str)]),
    /// A JSON:API document, which is what Tidal's official api reads.
    Json(&'a Value),
}

/// What a call asks for, which decides what a `401` that outlasts a renewal means.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// One track, album or listing, which Tidal may refuse while the session is fine.
    Resource,
    /// The session itself, so any refusal is the session's.
    Session,
}

/// A playlist write that found Tidal behind the playlist, either refused for an `ETag` that is
/// no longer the playlist's or unable to read the playlist back yet. The write is run again.
#[derive(Debug)]
struct Stale;

/// What a call for something Tidal does not have fails with.
#[derive(Debug)]
struct Gone;

/// What a playback lookup answers: where the bytes are, and what Tidal says about the track.
pub struct Playback {
    pub manifest: Manifest,
    /// The quality Tidal granted, which may be below the one asked for.
    pub quality: String,
    pub duration: Option<Duration>,
    pub loudness: Option<Loudness>,
    /// How the granted stream is encoded, when Tidal said enough to tell.
    pub encoding: Option<Encoding>,
}

impl std::fmt::Display for Stale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "tidal has not caught up with the playlist")
    }
}

impl std::error::Error for Stale {}

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "tidal does not have it")
    }
}

impl std::error::Error for Gone {}

impl TidalClient {
    /// A session over stored or freshly approved credentials, not yet checked with Tidal.
    /// `generation` is the sign-out count a stored sign-in was read at, and `None` for a new
    /// sign-in, which keeps nothing it renews until [`TidalClient::stored_at`] names one.
    pub(crate) fn new(
        http: reqwest::Client,
        credentials: Credentials,
        generation: Option<u64>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                http,
                credentials: RwLock::new(credentials),
                generation: AtomicU64::new(generation.unwrap_or(UNSTORED)),
                portraits: Mutex::new(HashMap::new()),
                revoked: AtomicBool::new(false),
            }),
        }
    }

    /// Checks the session with Tidal, renewing the token first when it is about to run out,
    /// and takes the country Tidal serves it in. Any `401` here means the session itself was
    /// refused.
    pub(crate) async fn connect(&self) -> Result<()> {
        let session: Value = self
            .exchange(
                Method::GET,
                &format!("{V1}/sessions"),
                &[],
                Payload::Empty,
                None,
                Scope::Session,
            )
            .await
            .context("tidal refused the session")?
            .json()
            .await
            .context("cannot read the tidal session")?;
        if let Some(country) = wire::text(&session, "countryCode") {
            self.inner.credentials.write().await.country_code = country.to_owned();
        }
        Ok(())
    }

    /// The credentials the session holds now, renewals included.
    pub(crate) async fn credentials(&self) -> Credentials {
        self.inner.credentials.read().await.clone()
    }

    /// Starts keeping the renewals of a new sign-in, once it is stored at `generation`.
    pub(crate) fn stored_at(&self, generation: u64) {
        self.inner.generation.store(generation, Ordering::Relaxed);
    }

    fn generation(&self) -> u64 {
        self.inner.generation.load(Ordering::Relaxed)
    }

    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.inner.http
    }

    pub(crate) async fn user_id(&self) -> String {
        self.inner.credentials.read().await.user_id.clone()
    }

    /// The access token, renewed first when it is about to run out or when it is `rejected`,
    /// the token Tidal has just refused. With `demote` the renewal moves the session to the
    /// device client for good. A token another call or another session already renewed is used
    /// as it is.
    pub(crate) async fn token(&self, rejected: Option<&str>, demote: bool) -> Result<String> {
        let usable = |credentials: &Credentials| {
            !credentials.stale()
                && rejected != Some(credentials.access_token.as_str())
                && !(demote && credentials.lane == Lane::App)
        };
        {
            let credentials = self.inner.credentials.read().await;
            if usable(&credentials) {
                return Ok(credentials.access_token.clone());
            }
        }
        let _renewing = RENEWING.lock().await;
        let mut current = self.inner.credentials.read().await.clone();
        if usable(&current) {
            return Ok(current.access_token);
        }
        if let Some(newer) = auth::newer(self.generation(), &current) {
            log::debug!("tidal: taking the session another one renewed");
            current = Credentials {
                country_code: current.country_code,
                ..newer
            };
            *self.inner.credentials.write().await = current.clone();
            if usable(&current) {
                return Ok(current.access_token);
            }
        }
        let renewed = match demote {
            true => auth::demote(&self.inner.http, &current).await,
            false => auth::refresh(&self.inner.http, &current).await,
        }
        .inspect_err(|error| self.revoke_if_refused(error))?;
        if self.generation() != UNSTORED
            && let Err(error) = auth::keep(self.generation(), &renewed)
        {
            log::warn!("tidal: cannot keep the renewed session: {error:#}");
        }
        let token = renewed.access_token.clone();
        *self.inner.credentials.write().await = renewed;
        Ok(token)
    }

    /// One call to a resource, answered with its response once it succeeds.
    async fn call(
        &self,
        method: Method,
        url: &str,
        query: &[(&str, &str)],
        payload: Payload<'_>,
        etag: Option<&str>,
    ) -> Result<reqwest::Response> {
        self.exchange(method, url, query, payload, etag, Scope::Resource)
            .await
    }

    /// One call, answered with its response once it succeeds. A `401` about the token renews
    /// it and asks once more, and so does a call Tidal asks to be slowed down. A `401` about one
    /// resource, such as a track not playable in the listener's country, comes back as the
    /// call's error without touching the token. A `401` that is still about the session after
    /// renewing moves an app client session to the device client and asks again, and after
    /// that it is the sign-in being gone.
    async fn exchange(
        &self,
        method: Method,
        url: &str,
        query: &[(&str, &str)],
        payload: Payload<'_>,
        etag: Option<&str>,
        scope: Scope,
    ) -> Result<reqwest::Response> {
        let country = self.inner.credentials.read().await.country_code.clone();
        let mut rejected: Option<String> = None;
        let mut demoted = false;
        let mut slowed = false;
        loop {
            let token = self.token(rejected.as_deref(), demoted).await?;
            let mut request = self
                .inner
                .http
                .request(method.clone(), url)
                .bearer_auth(&token)
                .header("x-tidal-client-version", CLIENT_VERSION)
                .query(&[("countryCode", country.as_str())])
                .query(query);
            request = match payload {
                Payload::Empty => request,
                Payload::Form(form) => request.form(form),
                Payload::Json(document) => request
                    .header(reqwest::header::CONTENT_TYPE, "application/vnd.api+json")
                    .body(document.to_string()),
            };
            if let Some(etag) = etag {
                request = request.header("If-None-Match", etag);
            }
            let response = request
                .send()
                .await
                .with_context(|| format!("cannot reach tidal for {}", path_of(url)))?;
            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            if status == StatusCode::TOO_MANY_REQUESTS && !slowed {
                let wait = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|after| after.to_str().ok()?.parse().ok())
                    .map_or(Duration::from_secs(2), Duration::from_secs)
                    .min(BACKOFF_CEILING);
                log::debug!("tidal: slowed down for {}ms", wait.as_millis());
                tokio::time::sleep(wait).await;
                slowed = true;
                continue;
            }
            let refusal: Value = response.json().await.unwrap_or(Value::Null);
            let sub_status = wire::number(&refusal, "subStatus").unwrap_or(0);
            let session =
                scope == Scope::Session || sub_status == 0 || TOKEN_TROUBLE.contains(&sub_status);
            if status == StatusCode::UNAUTHORIZED && session {
                if rejected.is_none() {
                    rejected = Some(token);
                    continue;
                }
                if !demoted && self.inner.credentials.read().await.lane == Lane::App {
                    demoted = true;
                    rejected = Some(token);
                    continue;
                }
                self.inner.revoked.store(true, Ordering::Relaxed);
                return Err(SignInFailure(SignInProblem::Credentials))
                    .with_context(|| format!("tidal refused the session for {}", path_of(url)));
            }
            let message = wire::text(&refusal, "userMessage").unwrap_or("no reason given");
            if auth::transient(status) {
                return Err(auth::Unavailable).with_context(|| {
                    format!(
                        "tidal refused {}: {message} ({status}, {sub_status})",
                        path_of(url)
                    )
                });
            }
            if status == StatusCode::PRECONDITION_FAILED {
                return Err(Stale).with_context(|| {
                    format!(
                        "tidal refused {}: {message} ({status}, {sub_status})",
                        path_of(url)
                    )
                });
            }
            if status == StatusCode::NOT_FOUND {
                return Err(Gone).with_context(|| {
                    format!(
                        "tidal refused {}: {message} ({status}, {sub_status})",
                        path_of(url)
                    )
                });
            }
            bail!(
                "tidal refused {}: {message} ({status}, {sub_status})",
                path_of(url)
            );
        }
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.read(V1, path, query).await
    }

    pub(crate) async fn get_v2(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.read(V2, path, query).await
    }

    pub(crate) async fn read(
        &self,
        base: &str,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Value> {
        self.call(
            Method::GET,
            &format!("{base}{path}"),
            query,
            Payload::Empty,
            None,
        )
        .await?
        .json()
        .await
        .with_context(|| format!("cannot read the tidal answer for {path}"))
    }

    /// A write that answers with nothing worth reading.
    async fn send(
        &self,
        method: Method,
        path: &str,
        form: Option<&[(&str, &str)]>,
        etag: Option<&str>,
    ) -> Result<()> {
        let payload = form.map_or(Payload::Empty, Payload::Form);
        self.call(method, &format!("{V1}{path}"), &[], payload, etag)
            .await?;
        Ok(())
    }

    /// A playlist's current `ETag`, which every write to it has to carry. Only a write reads
    /// it. Right after a playlist is created Tidal can answer its read with a `404` for a
    /// moment, so a failed read is reported as [`Stale`] for the write to be run again, and only
    /// a refused sign-in is reported as it is.
    async fn etag(&self, playlist_id: &str) -> Result<String> {
        Ok(self.etag_and_playlist(playlist_id).await?.0)
    }

    /// The playlist as [`Self::etag`] reads it, with the playlist object Tidal answered beside
    /// the `ETag`.
    async fn etag_and_playlist(&self, playlist_id: &str) -> Result<(String, Value)> {
        let response = self
            .call(
                Method::GET,
                &format!("{V1}/playlists/{}", escape::component(playlist_id)),
                &[],
                Payload::Empty,
                None,
            )
            .await
            .map_err(|error| match signed_out(&error) {
                true => error,
                false => error.context(Stale),
            })?;
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|etag| etag.to_str().ok())
            .map(str::to_owned)
            .context("tidal answered the playlist with no etag")?;
        let playlist = response
            .json()
            .await
            .context("cannot read the tidal playlist")?;
        Ok((etag, playlist))
    }

    /// Runs one write to a playlist, again after a growing wait while it finds the playlist
    /// [`Stale`]. That happens when the playlist changed in between, on another device say, when
    /// it was created moments ago, and when a write follows the last within moments, since for a
    /// little while after a change Tidal's reads all answer from before it. Each run reads the
    /// playlist afresh. The last run's failure is the edit's, stale or not.
    async fn edit_playlist<F, Fut>(&self, write: F) -> Result<()>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let mut attempt = 1;
        loop {
            match write().await {
                Err(error)
                    if attempt < EDIT_ATTEMPTS && error.downcast_ref::<Stale>().is_some() =>
                {
                    log::debug!(
                        "tidal: the playlist looked stale to a write, asking again: {error:#}"
                    );
                    tokio::time::sleep(EDIT_SETTLE * attempt).await;
                    attempt += 1;
                }
                done => return done,
            }
        }
    }

    /// Uploads a JPEG as an artwork and answers its id once Tidal has processed it. The file
    /// goes to the storage link Tidal hands out, with no token, and Tidal checks it by its MD5.
    async fn upload_artwork(&self, jpeg: Vec<u8>) -> Result<String> {
        let digest = Md5::digest(&jpeg);
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let created: Value = self
            .call(
                Method::POST,
                &format!("{OPENAPI}/artworks"),
                &[],
                Payload::Json(&json!({
                    "data": {
                        "type": "artworks",
                        "attributes": {
                            "mediaType": "IMAGE",
                            "sourceFile": { "md5Hash": hex, "size": jpeg.len() },
                        },
                    },
                })),
                None,
            )
            .await
            .context("cannot create the artwork")?
            .json()
            .await
            .context("cannot read the created artwork")?;
        let id = created
            .pointer("/data/id")
            .and_then(Value::as_str)
            .context("the created artwork has no id")?
            .to_owned();
        let link = created
            .pointer("/data/attributes/sourceFile/uploadLink")
            .context("the created artwork has no upload link")?;
        let href = link["href"]
            .as_str()
            .context("the upload link has no address")?;
        let method = link
            .pointer("/meta/method")
            .and_then(Value::as_str)
            .and_then(|method| method.parse().ok())
            .unwrap_or(Method::PUT);
        let mut upload = self
            .inner
            .http
            .request(method, href)
            .header(reqwest::header::CONTENT_TYPE, "image/jpeg");
        let signed = link.pointer("/meta/headers").and_then(Value::as_object);
        if !signed.is_some_and(|headers| headers.contains_key("content-md5")) {
            upload = upload.header("Content-MD5", STANDARD.encode(digest));
        }
        // The body sets its own length, and a second one would break the signature.
        for (name, value) in signed.into_iter().flatten() {
            if let Some(value) = value.as_str()
                && !name.eq_ignore_ascii_case("content-length")
            {
                upload = upload.header(name.as_str(), value);
            }
        }
        let sent = upload
            .body(jpeg)
            .send()
            .await
            .context("cannot upload the artwork")?;
        let status = sent.status();
        if !status.is_success() {
            let body = sent.text().await.unwrap_or_default();
            bail!("tidal's storage refused the artwork with {status}: {body}");
        }

        for _ in 0..ARTWORK_POLLS {
            let artwork = self
                .read(
                    OPENAPI,
                    &format!("/artworks/{}", escape::component(&id)),
                    &[],
                )
                .await?;
            let state = artwork
                .pointer("/data/attributes/sourceFile/status/technicalFileStatus")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match state {
                "OK" => return Ok(id),
                "ERROR" | "DELETED" => bail!("tidal could not process the artwork: {state}"),
                _ => tokio::time::sleep(ARTWORK_POLL).await,
            }
        }
        bail!("tidal took too long to process the artwork")
    }

    /// Moves rows one at a time, each named by its row id and placed in front of another row, or
    /// at the end, then reads the playlist until it shows the new order. Tidal answers a move that
    /// follows another within a second or so and then drops it, so a listing that never shows the
    /// move is reported as [`Stale`] for the edit to send it again, as is a listing that is not
    /// what the listener saw. Once `wrote` is set, a listing holding the same songs in another
    /// order counts as what the earlier attempt left, and the moves start from there.
    async fn move_items(
        &self,
        playlist_id: &str,
        seen: &[String],
        wanted: &[String],
        wrote: &AtomicBool,
    ) -> Result<()> {
        let rows = self.playlist_rows(playlist_id).await?;
        let shown: Vec<usize> = (0..rows.len())
            .filter(|&row| rows[row].1 == "tracks")
            .collect();
        let listed: Vec<Option<&str>> = shown.iter().map(|&row| rows[row].0.as_deref()).collect();
        let resumed: Vec<String>;
        let from = match music::order::confirm(&listed, seen) {
            Ok(()) => seen,
            Err(_) if wrote.load(Ordering::Relaxed) => {
                resumed = listed
                    .iter()
                    .map(|id| id.unwrap_or_default().to_owned())
                    .collect();
                &resumed
            }
            Err(error) => return Err(error.context(Stale)),
        };
        let steps = music::order::moves(from, wanted)?;
        let mut order: Vec<usize> = (0..rows.len()).collect();
        for placement in music::order::placements(rows.len(), &shown, &steps)? {
            let (id, kind, row) = &rows[order[placement.from]];
            let (Some(id), Some(row)) = (id, row) else {
                bail!("tidal listed a playlist row with no id");
            };
            let mut body = json!({
                "data": [{ "id": id, "type": kind, "meta": { "itemId": row } }],
            });
            if let Some(&successor) = order.get(placement.before) {
                let Some(successor) = &rows[successor].2 else {
                    bail!("tidal listed a playlist row with no id");
                };
                body["meta"] = json!({ "positionBefore": successor });
            }
            self.call(
                Method::PATCH,
                &format!(
                    "{OPENAPI}/playlists/{}/relationships/items",
                    escape::component(playlist_id)
                ),
                &[],
                Payload::Json(&body),
                None,
            )
            .await?;
            wrote.store(true, Ordering::Relaxed);
            music::order::move_item(&mut order, placement.from, placement.to());
        }
        let moved: Vec<Option<&str>> = order.iter().map(|&row| rows[row].0.as_deref()).collect();
        for read in 0..MOVE_READS {
            if read > 0 {
                tokio::time::sleep(EDIT_SETTLE).await;
            }
            let now = self.playlist_rows(playlist_id).await?;
            let now: Vec<Option<&str>> = now.iter().map(|(id, _, _)| id.as_deref()).collect();
            if now == moved {
                return Ok(());
            }
        }
        Err(Stale).context("tidal does not show the new order")
    }

    /// The rows of a playlist in order: the id of what each holds, `tracks` or `videos`, and the
    /// row's own id.
    async fn playlist_rows(
        &self,
        playlist_id: &str,
    ) -> Result<Vec<(Option<String>, &'static str, Option<String>)>> {
        let path = format!("/playlists/{}/items", escape::component(playlist_id));
        self.all(&path, &[], PAGE, |page| {
            wire::items(page)
                .iter()
                .map(|item| {
                    let wrapped = item.get("type").and_then(Value::as_str);
                    let item = wire::unwrap(item);
                    let held = item.get("type").and_then(Value::as_str);
                    let kind = match (wrapped, held) {
                        (Some("video"), _) | (_, Some("Music Video")) => "videos",
                        _ => "tracks",
                    };
                    (
                        item.get("id").and_then(wire::id),
                        kind,
                        wire::text(item, "itemUuid").map(str::to_owned),
                    )
                })
                .collect()
        })
        .await
        .context("cannot read the playlist")
    }

    /// Takes every copy of a track out of a playlist, naming each by the id of its row rather
    /// than its position. Positions are unsafe here, because Tidal applies a change a moment
    /// after answering for it and a position read just after an edit can name whatever track
    /// has moved into it. A row id only ever names its own row.
    ///
    /// Tidal's reads lag a moment behind a change too, so a track the listing does not show is
    /// taken for a stale listing. When the edit gives up on it, that is an error rather than a
    /// removal, since the playlist may hold the track all the same.
    async fn remove_copies(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        let path = format!("/playlists/{}/items", escape::component(playlist_id));
        let rows = self
            .all(&path, &[], PAGE, |page| {
                wire::items(page)
                    .iter()
                    .map(wire::unwrap)
                    .filter(|item| item.get("id").and_then(wire::id).as_deref() == Some(track_id))
                    .filter_map(|item| wire::text(item, "itemUuid").map(str::to_owned))
                    .collect()
            })
            .await
            .context("cannot read the playlist")?;
        if rows.is_empty() {
            return Err(Stale).context("the track is not in the playlist listing");
        }
        let data: Vec<Value> = rows
            .iter()
            .map(|row| json!({ "id": track_id, "type": "tracks", "meta": { "itemId": row } }))
            .collect();
        self.call(
            Method::DELETE,
            &format!(
                "{OPENAPI}/playlists/{}/relationships/items",
                escape::component(playlist_id)
            ),
            &[],
            Payload::Json(&json!({ "data": data })),
            None,
        )
        .await?;
        Ok(())
    }

    /// Every row of a listing, read through `read`, a page at a time up to `PAGES` pages.
    async fn all<T>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        size: usize,
        read: impl Fn(&Value) -> Vec<T>,
    ) -> Result<Vec<T>> {
        let mut rows = Vec::new();
        let limit = size.to_string();
        for page in 0..PAGES {
            let offset = (page * size).to_string();
            let mut asked: Vec<(&str, &str)> = query.to_vec();
            asked.extend([("limit", limit.as_str()), ("offset", offset.as_str())]);
            let answer = self.get(path, &asked).await?;
            rows.extend(read(&answer));
            if exhausted(&answer, page, size) {
                break;
            }
        }
        Ok(rows)
    }

    /// A listing handed out `size` rows at a time on a channel that stays open until the last
    /// page. Every page carries the total Tidal reports.
    fn paged<T: Send + 'static>(
        &self,
        path: String,
        query: Vec<(&'static str, &'static str)>,
        size: usize,
        read: fn(&Value) -> Vec<T>,
    ) -> Pages<T> {
        let (sink, pages) = tokio::sync::mpsc::channel(FAN);
        let client = self.clone();
        tokio::spawn(async move {
            let limit = size.to_string();
            for page in 0..PAGES {
                let offset = (page * size).to_string();
                let mut asked: Vec<(&str, &str)> = query.clone();
                asked.extend([("limit", limit.as_str()), ("offset", offset.as_str())]);
                let answer = match client.get(&path, &asked).await {
                    Ok(answer) => answer,
                    Err(error) => {
                        sink.send(Err(error)).await.ok();
                        return;
                    }
                };
                let last = exhausted(&answer, page, size);
                let sent = sink
                    .send(Ok(Page {
                        total: wire::count(&answer, "totalNumberOfItems"),
                        items: read(&answer),
                    }))
                    .await;
                if sent.is_err() || last {
                    return;
                }
            }
        });
        pages
    }

    async fn favorites_path(&self, kind: &str) -> String {
        format!(
            "/users/{}/favorites/{kind}",
            escape::component(&self.user_id().await)
        )
    }

    /// Stars or unstars something. `field` is the form field Tidal reads the id from.
    pub(crate) async fn favorite(
        &self,
        kind: &str,
        field: &str,
        id: &str,
        saved: bool,
    ) -> Result<()> {
        let path = self.favorites_path(kind).await;
        match saved {
            true => {
                self.send(Method::POST, &path, Some(&[(field, id)]), None)
                    .await
            }
            false => {
                self.send(
                    Method::DELETE,
                    &format!("{path}/{}", escape::component(id)),
                    None,
                    None,
                )
                .await
            }
        }
        .with_context(|| format!("cannot change the tidal favorite {id}"))
    }

    /// The first `limit` of an artist's releases of one kind, for a rail that only shows a few.
    /// `filter` is as [`Self::discography`] takes it, or `ALL` for albums, EPs and singles in one
    /// answer, and the twins are left for [`wire::distinct`] to fold.
    async fn releases(
        &self,
        artist_id: &str,
        filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<wire::Release>> {
        let limit = limit.to_string();
        let mut query = vec![("limit", limit.as_str())];
        query.extend(filter.map(|filter| ("filter", filter)));
        let page = self.get(&releases_path(artist_id), &query).await?;
        Ok(wire::release_list(&page))
    }

    /// The album `album_id` and the other versions Tidal's own page of it lists, five at most.
    /// Empty when the page cannot be read.
    async fn named_versions(&self, album_id: &str) -> Vec<wire::Release> {
        let mut query = WEB.to_vec();
        query.push(("albumId", album_id));
        self.get("/pages/album", &query)
            .await
            .map(|page| wire::page_versions(&page))
            .inspect_err(|error| log::debug!("tidal: versions of {album_id}: {error:#}"))
            .unwrap_or_default()
    }

    /// Every one of an artist's releases of one kind. No `filter` lists albums,
    /// `EPSANDSINGLES` the EPs and singles, and `COMPILATIONS` what Tidal lists as appearing on.
    /// The releases still hold their twins, which [`wire::distinct`] folds.
    async fn discography(
        &self,
        artist_id: &str,
        filter: Option<&str>,
    ) -> Result<Vec<wire::Release>> {
        let query: Vec<(&str, &str)> = filter
            .map(|filter| ("filter", filter))
            .into_iter()
            .collect();
        self.all(&releases_path(artist_id), &query, PAGE, wire::release_list)
            .await
    }

    /// The songs of `releases` by release id, [`BATCH`] releases to a request. It leaves out every
    /// release it did not get whole, for [`Self::songs_of`] to read one by one.
    async fn batched_songs(&self, releases: &[Album]) -> HashMap<ItemId, Vec<Track>> {
        let short: Vec<Album> = releases
            .iter()
            .filter(|release| release.track_count <= BATCH_SONGS)
            .cloned()
            .collect();
        let batches: Vec<Vec<Album>> = short.chunks(BATCH).map(<[Album]>::to_vec).collect();
        stream::iter(batches)
            .map(|batch| async move {
                let ids: Vec<&str> = batch.iter().map(|release| release.id.as_str()).collect();
                let ids = ids.join(",");
                let query = [("filter[id]", ids.as_str()), ("include", "items.artists")];
                self.read(OPENAPI, "/albums", &query)
                    .await
                    .map(|answer| wire::release_songs(&answer, &batch))
                    .inspect_err(|error| {
                        log::warn!(
                            "tidal: cannot read {} releases at once: {error:#}",
                            batch.len()
                        );
                    })
                    .unwrap_or_default()
            })
            .buffer_unordered(LOOKUPS)
            .flat_map(stream::iter)
            .collect()
            .await
    }

    /// The songs Tidal ranks for an artist, the most popular first.
    async fn ranked_songs(&self, artist_id: &str) -> Result<Vec<Track>> {
        let path = format!("/artists/{}/toptracks", escape::component(artist_id));
        self.all(&path, &[], ARTIST_TRACKS, wire::track_list)
            .await
            .context("cannot load the artist's tracks")
    }

    /// The songs of one release, none when Tidal no longer has it.
    async fn songs_of(&self, release: &Album) -> Result<Vec<Track>> {
        let path = format!("/albums/{}/tracks", escape::component(release.id.as_str()));
        match self.all(&path, &[], PAGE, wire::track_list).await {
            Err(error) if error.is::<Gone>() => {
                log::warn!("tidal: {} is listed but gone: {error:#}", release.id);
                Ok(Vec::new())
            }
            songs => songs,
        }
    }

    /// An artist's releases of one kind from `since` onwards, and whether there are older ones.
    /// `filter` is as [`Self::discography`] takes it.
    async fn discography_since(
        &self,
        artist_id: &str,
        filter: Option<&str>,
        since: Date,
    ) -> Result<(Vec<wire::Release>, bool)> {
        let path = releases_path(artist_id);
        let limit = RELEASES_PAGE.to_string();
        let mut releases = Vec::new();
        for page in 0..PAGES {
            let offset = (page * RELEASES_PAGE).to_string();
            let mut query = vec![("limit", limit.as_str()), ("offset", offset.as_str())];
            query.extend(filter.map(|filter| ("filter", filter)));
            let answer = self.get(&path, &query).await?;
            let (new, older) = wire::released_since(wire::release_list(&answer), since);
            releases.extend(new);
            if older {
                return Ok((releases, true));
            }
            if exhausted(&answer, page, RELEASES_PAGE) {
                break;
            }
        }
        Ok((releases, false))
    }

    /// What an artist put out from `since` onwards, and whether there are older releases. Any
    /// kind that cannot be read fails the whole, so a gap is never taken for an artist with
    /// nothing new.
    async fn releases_of(
        &self,
        artist_id: &str,
        since: Date,
        appearances: bool,
    ) -> Result<(ArtistCatalogue, bool)> {
        let guest = async {
            match appearances {
                true => {
                    self.discography_since(artist_id, Some("COMPILATIONS"), since)
                        .await
                }
                false => Ok((Vec::new(), false)),
            }
        };
        let ((mut albums, older), (singles, older_singles), (appears_on, older_guest)) =
            tokio::try_join!(
                self.discography_since(artist_id, None, since),
                self.discography_since(artist_id, Some("EPSANDSINGLES"), since),
                guest,
            )
            .with_context(|| format!("cannot load the new releases of artist {artist_id}"))?;
        albums.extend(singles);
        let catalogue = ArtistCatalogue {
            albums: wire::distinct(albums),
            appears_on: wire::distinct(appears_on),
            ..ArtistCatalogue::default()
        };
        Ok((catalogue, older || older_singles || older_guest))
    }

    /// An artist's biography without Tidal's markup. Many artists have none, which Tidal answers
    /// with a 404, so a missing one is not an error.
    async fn biography(&self, artist_id: &str) -> Option<String> {
        let bio = self
            .get(
                &format!("/artists/{}/bio", escape::component(artist_id)),
                &[],
            )
            .await
            .ok()?;
        wire::text(&bio, "text").map(wire::plain_bio)
    }

    /// How many accounts follow the artist, which the web player shows as fans. The v1 artist
    /// detail leaves it out, so it comes from the openapi artist. A failed read or a zero is no count.
    async fn followers(&self, artist_id: &str) -> Option<u64> {
        let standing = self.standing(artist_id).await.ok()?;
        standing.followers.filter(|count| *count > 0)
    }

    /// Up to `SUGGESTIONS` artists Tidal lists as similar.
    async fn similar_artists(&self, artist_id: &str) -> Result<Vec<SavedArtist>> {
        let page = self
            .get(
                &format!("/artists/{}/similar", escape::component(artist_id)),
                &[("limit", &SUGGESTIONS.to_string())],
            )
            .await?;
        Ok(wire::artist_list(&page))
    }

    /// One kind of search result. `types` is what Tidal is asked for, and `key` the list in its
    /// answer that holds them. An answer without that list is no results.
    async fn search_kind(&self, query: &str, types: &str, key: &str) -> Result<Value> {
        let mut found = self
            .get(
                "/search",
                &[("query", query), ("types", types), ("limit", SEARCH)],
            )
            .await
            .with_context(|| format!("cannot search tidal for {key}"))?;
        Ok(found.get_mut(key).map(Value::take).unwrap_or_default())
    }

    /// The mixes the listener saved, which Tidal keeps apart from playlists and lists a cursor
    /// at a time.
    async fn saved_mixes(&self) -> Result<Vec<Playlist>> {
        let mut mixes = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..PAGES {
            let mut query = vec![("limit", "50")];
            if let Some(cursor) = &cursor {
                query.push(("cursor", cursor.as_str()));
            }
            let page = self.get_v2("/favorites/mixes", &query).await?;
            mixes.extend(wire::items(&page).iter().filter_map(wire::mix));
            cursor = wire::text(&page, "cursor").map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(mixes)
    }

    /// Saves a mix to the listener's collection, or takes it out.
    async fn save_mix(&self, mix_id: &str, saved: bool) -> Result<()> {
        let change = match saved {
            true => "add",
            false => "remove",
        };
        self.call(
            Method::PUT,
            &format!("{V2}/favorites/mixes/{change}"),
            &[("mixIds", mix_id), ("onArtifactNotFound", "FAIL")],
            Payload::Empty,
            None,
        )
        .await
        .with_context(|| format!("cannot change the saved mix {mix_id}"))?;
        Ok(())
    }

    /// The listener's name as their profile shows it, which owns their playlists. It is empty
    /// when the profile cannot be read.
    pub(crate) async fn listener_name(&self) -> String {
        self.profile()
            .await
            .map(|profile| profile.display_name)
            .inspect_err(|error| log::debug!("tidal: no name for the listener: {error:#}"))
            .unwrap_or_default()
    }

    /// Marks the session as gone when Tidal refused to renew it.
    fn revoke_if_refused(&self, error: &anyhow::Error) {
        if auth::refused(error) {
            self.inner.revoked.store(true, Ordering::Relaxed);
        }
    }

    /// A mix, read from the page Tidal draws it on, which holds a header naming it and its
    /// tracks.
    async fn mix(&self, mix_id: &str) -> Result<PlaylistDetail> {
        let page = self
            .get(
                "/pages/mix",
                &[("mixId", mix_id), ("deviceType", "BROWSER")],
            )
            .await
            .with_context(|| format!("cannot load the tidal mix {mix_id}"))?;
        let modules: Vec<&Value> = page
            .get("rows")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|row| row.get("modules").and_then(Value::as_array))
            .flatten()
            .collect();
        let tracks: Vec<Track> = modules
            .iter()
            .filter(|module| wire::text(module, "type") == Some("TRACK_LIST"))
            .filter_map(|module| module.get("pagedList"))
            .flat_map(wire::track_list)
            .collect();
        let mut playlist = modules
            .iter()
            .find_map(|module| module.get("mix").and_then(wire::mix))
            .unwrap_or_else(|| Playlist {
                revision: None,
                id: ItemId::provider(format!("{}{mix_id}", wire::MIX)),
                name: wire::text(&page, "title").unwrap_or_default().to_owned(),
                owner: "TIDAL".to_owned(),
                owner_id: String::new(),
                owned: false,
                collaborative: false,
                blend: false,
                public: true,
                cover: None,
                cover_origin: music::CoverOrigin::Unknown,
                track_count: 0,
                modified_at: None,
                read_only: false,
            });
        playlist.track_count = u32::try_from(tracks.len()).unwrap_or(u32::MAX);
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

    /// The tracks of the mix Tidal keeps for a track, for a track whose station it will not
    /// serve directly.
    async fn track_mix(&self, track_id: &str) -> Result<Vec<Track>> {
        let mix = self
            .get(&format!("/tracks/{}/mix", escape::component(track_id)), &[])
            .await?;
        let mix_id = wire::text(&mix, "id").context("tidal named no mix for the track")?;
        Ok(self.mix(mix_id).await?.tracks)
    }

    /// The home feed as the web player draws it, in rows of cards that each hold one kind or a
    /// mix of kinds.
    async fn home_feed(&self) -> Result<HomeFeed> {
        let answer = self.get_v2("/home/feed/static", &WEB).await?;
        let user_id = self.user_id().await;
        let sections = wire::items(&answer)
            .iter()
            .filter_map(|module| {
                let items: Vec<GenreItem> = wire::items(module)
                    .iter()
                    .filter_map(|card| {
                        home_card(wire::text(card, "type")?, card.get("data")?, &user_id)
                    })
                    .collect();
                let title = wire::text(module, "title")?.to_owned();
                (!items.is_empty()).then_some(GenreSection {
                    title,
                    items,
                    more: None,
                })
            })
            .collect();
        Ok(HomeFeed {
            sections,
            ..HomeFeed::default()
        })
    }

    /// Resolves a track to a stream at `quality`, or the best below it the account and the track
    /// allow, and reads what Tidal says about its loudness on the way. A stream Sonora cannot
    /// play is asked for once more at `FALLBACK_QUALITY` before the track counts as unplayable.
    pub async fn playback(&self, track_id: &str, quality: Quality) -> Result<Playback> {
        let asked = audio_quality(quality);
        let track_path = format!("/tracks/{}", escape::component(track_id));
        let info_path = format!("{track_path}/playbackinfopostpaywall");
        let info = async |quality: &str| {
            self.get(
                &info_path,
                &[
                    ("audioquality", quality),
                    ("playbackmode", "STREAM"),
                    ("assetpresentation", "FULL"),
                ],
            )
            .await
            .with_context(|| format!("cannot play the tidal track {track_id}"))
        };
        let manifest = |answer: &Value| -> Result<Manifest> {
            if wire::text(answer, "assetPresentation") == Some("PREVIEW") {
                return Err(
                    anyhow::anyhow!("the tidal plan only plays a preview of {track_id}")
                        .context(music::Unsubscribed { upgrade: PLANS }),
                );
            }
            let mime = wire::text(answer, "manifestMimeType").unwrap_or_default();
            Manifest::read(
                mime,
                wire::text(answer, "manifest").context("tidal sent no manifest")?,
            )
        };
        let (answer, track) = tokio::join!(info(asked), self.get(&track_path, &[]));
        let mut answer = answer?;
        let manifest = match manifest(&answer) {
            Ok(manifest) => manifest,
            Err(error)
                if asked == FALLBACK_QUALITY
                    || wire::text(&answer, "assetPresentation") == Some("PREVIEW") =>
            {
                return Err(error);
            }
            Err(error) => {
                log::info!(
                    "tidal: {track_id} cannot play at {asked}, asking for {FALLBACK_QUALITY}: {error:#}"
                );
                answer = info(FALLBACK_QUALITY).await?;
                manifest(&answer).with_context(|| {
                    format!("the tidal track {track_id} has no stream sonora can play")
                })?
            }
        };
        let granted = wire::text(&answer, "audioQuality").unwrap_or("an unknown quality");
        let quality = match (
            wire::number(&answer, "bitDepth"),
            wire::number(&answer, "sampleRate"),
        ) {
            (Some(depth), Some(rate)) => format!("{granted} at {depth}-bit {rate} Hz"),
            _ => granted.to_owned(),
        };
        // Tidal's gains are read as ReplayGain 2.0, against -18 LUFS. The album's stand in for a
        // track that carries none, and the album peak is never below the track's, so it still
        // keeps a raised track from clipping.
        let peak = wire::decimal(&answer, "trackPeakAmplitude")
            .or_else(|| wire::decimal(&answer, "albumPeakAmplitude"));
        let loudness = wire::decimal(&answer, "trackReplayGain")
            .or_else(|| wire::decimal(&answer, "albumReplayGain"))
            .map(|gain| Loudness::replay_gain(gain as f32, peak.map(|peak| peak as f32)));
        let duration = track
            .ok()
            .and_then(|track| wire::number(&track, "duration"))
            .filter(|seconds| *seconds > 0)
            .map(Duration::from_secs);
        let encoding = encoding(&answer, manifest.codec());
        Ok(Playback {
            manifest,
            quality,
            duration,
            loudness,
            encoding,
        })
    }
}

#[async_trait]
impl MusicApi for TidalClient {
    /// False once Tidal has refused the session, so the app sends the listener back to sign in
    /// rather than reporting every track as unplayable.
    fn alive(&self) -> bool {
        !self.inner.revoked.load(Ordering::Relaxed)
    }

    async fn streamed(&self, stream: Stream) -> Result<()> {
        match plays::event(&stream) {
            Some(event) => plays::send(self, &event).await,
            None => Ok(()),
        }
    }

    fn share_url(&self, kind: MediaKind, id: &str) -> Option<String> {
        if let Some(mix) = id.strip_prefix(wire::MIX) {
            return Some(format!(
                "https://tidal.com/browse/mix/{}",
                escape::component(mix)
            ));
        }
        let kind = match kind {
            MediaKind::Track => "track",
            MediaKind::Album => "album",
            MediaKind::Artist => "artist",
            MediaKind::Playlist => "playlist",
        };
        Some(format!(
            "https://tidal.com/browse/{kind}/{}",
            escape::component(id)
        ))
    }

    /// The name and picture on the listener's Tidal profile, or their `@handle` when they gave
    /// no name. Tidal's `username` is the account's email, so it is never what the app shows.
    async fn profile(&self) -> Result<UserProfile> {
        let user_id = self.user_id().await;
        let public = self
            .public_profile(&user_id)
            .await
            .inspect_err(|error| {
                log::debug!("tidal: no public profile, reading the account instead: {error:#}");
            })
            .unwrap_or_default();
        let display_name = match wire::account_name(&public) {
            Some(name) => name,
            None => {
                let account = self
                    .get(&format!("/users/{}", escape::component(&user_id)), &[])
                    .await
                    .context("cannot load the tidal profile")?;
                wire::text(&account, "profileName")
                    .unwrap_or("Tidal")
                    .to_owned()
            }
        };
        Ok(UserProfile {
            page: Some(user_id.clone()),
            id: user_id,
            display_name,
            avatar: wire::avatar(&public, wire::PORTRAIT),
        })
    }

    async fn artist(&self, artist_id: &str) -> Result<Artist> {
        let detail_path = format!("/artists/{}", escape::component(artist_id));
        let top_path = format!("{detail_path}/toptracks");
        let (detail, top, albums, biography, followers) = tokio::join!(
            self.get(&detail_path, &[]),
            self.get(&top_path, &[("limit", "20")]),
            self.releases(artist_id, None, 50),
            self.biography(artist_id),
            self.followers(artist_id),
        );
        let detail = detail.context("cannot load the artist")?;
        Ok(Artist {
            upcoming_release: None,
            name: wire::text(&detail, "name").unwrap_or_default().to_owned(),
            cover_large: wire::portrait(&detail, wire::PORTRAIT_LARGE),
            banner: None,
            biography,
            monthly_listeners: None,
            followers,
            top_tracks: top.map(|page| wire::track_list(&page)).unwrap_or_default(),
            albums: music::newest_first(wire::distinct(albums.unwrap_or_default())),
        })
    }

    /// The releases the overview leaves out, which are the EPs and singles beside the albums
    /// and what Tidal lists the artist as appearing on. Tidal answers each listing newest first, so
    /// put together they are ordered again.
    async fn artist_catalogue(&self, artist_id: &str, _known: &[Track]) -> Result<ArtistCatalogue> {
        let (albums, singles, appears_on) = tokio::join!(
            self.discography(artist_id, None),
            self.discography(artist_id, Some("EPSANDSINGLES")),
            self.discography(artist_id, Some("COMPILATIONS")),
        );
        let mut albums = albums.context("cannot load the artist's albums")?;
        albums.extend(singles.unwrap_or_default());
        Ok(ArtistCatalogue {
            albums: music::newest_first(wire::distinct(albums)),
            top_tracks: Vec::new(),
            appears_on: wire::distinct(appears_on.unwrap_or_default()),
            ..ArtistCatalogue::default()
        })
    }

    async fn artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let tracks = self.ranked_songs(artist_id).await?;
        Ok(music::artist_songs(tracks, artist_id))
    }

    /// The track lists of the artist's releases, with what Tidal ranks among their songs and no
    /// release of theirs holds. It fails rather than answer with a part of them, apart from a
    /// release Tidal lists and no longer has.
    async fn all_artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let (ranked, albums, singles) = tokio::join!(
            self.ranked_songs(artist_id),
            self.discography(artist_id, None),
            self.discography(artist_id, Some("EPSANDSINGLES")),
        );
        let mut tracks = ranked?;
        let mut releases = albums.context("cannot load the artist's albums")?;
        releases.extend(singles.context("cannot load the artist's singles")?);
        let releases = wire::masters(releases);
        let mut songs = self.batched_songs(&releases).await;
        let unread: Vec<Album> = releases
            .iter()
            .filter(|release| !songs.contains_key(&release.id))
            .cloned()
            .collect();
        let read: Vec<_> = stream::iter(unread)
            .map(|release| async move {
                let songs = self.songs_of(&release).await?;
                anyhow::Ok((release.id, songs))
            })
            .buffer_unordered(LOOKUPS)
            .try_collect()
            .await
            .context("cannot load the songs of the artist's releases")?;
        songs.extend(read);
        let listed = releases
            .iter()
            .filter_map(|release| songs.remove(&release.id));
        tracks.extend(listed.flatten());
        Ok(music::discography(
            music::credited(tracks, artist_id),
            &releases,
        ))
    }

    async fn artist_profile(&self, artist_id: &str) -> Result<ArtistProfile> {
        let detail_path = format!("/artists/{}", escape::component(artist_id));
        let (detail, biography) =
            tokio::join!(self.get(&detail_path, &[]), self.biography(artist_id));
        let detail = detail.context("cannot load the artist")?;
        Ok(ArtistProfile {
            name: wire::text(&detail, "name").unwrap_or_default().to_owned(),
            cover_large: wire::portrait(&detail, wire::PORTRAIT_LARGE),
            biography,
        })
    }

    /// Answers from the portrait cache first and looks the rest up a few at a time. An artist
    /// Tidal will not answer for is left out.
    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>> {
        let mut images = HashMap::new();
        let mut missing = Vec::new();
        {
            let known = lock(&self.inner.portraits);
            for id in ids {
                match known.get(&id) {
                    Some(cover) => {
                        images.insert(id, cover.clone());
                    }
                    None => missing.push(id),
                }
            }
        }
        let found: Vec<(String, String)> = stream::iter(missing)
            .map(|id| async move {
                let detail = self
                    .get(&format!("/artists/{}", escape::component(&id)), &[])
                    .await
                    .ok()?;
                let cover = wire::portrait(&detail, wire::PORTRAIT)?;
                Some((id, cover))
            })
            .buffer_unordered(LOOKUPS)
            .filter_map(|found| async move { found })
            .collect()
            .await;
        let mut known = lock(&self.inner.portraits);
        for (id, cover) in found {
            known.insert(id.clone(), cover.clone());
            images.insert(id, cover);
        }
        Ok(images)
    }

    async fn saved_tracks(&self) -> Result<Vec<Track>> {
        let path = self.favorites_path("tracks").await;
        self.all(&path, LATEST, FAVORITES_PAGE, wire::track_list)
            .await
            .context("cannot load the favorite tracks")
    }

    async fn saved_tracks_paged(&self) -> Result<Pages<Track>> {
        let path = self.favorites_path("tracks").await;
        Ok(self.paged(path, LATEST.to_vec(), FAVORITES_PAGE, wire::track_list))
    }

    async fn set_track_saved(&self, track_id: &str, saved: bool) -> Result<()> {
        self.favorite("tracks", "trackIds", track_id, saved).await
    }

    async fn track(&self, track_id: &str) -> Result<Track> {
        let answer = self
            .get(&format!("/tracks/{}", escape::component(track_id)), &[])
            .await?;
        wire::track(&answer).with_context(|| format!("cannot read the tidal track {track_id}"))
    }

    async fn credits(&self, track_id: &str) -> Result<Vec<music::Credit>> {
        let answer = self
            .get(
                &format!("/tracks/{}/credits", escape::component(track_id)),
                &[],
            )
            .await?;
        Ok(wire::credits(&answer))
    }

    /// The listener's own playlists and the ones they follow, in one listing.
    async fn playlists(&self) -> Result<Vec<Playlist>> {
        let user_id = self.user_id().await;
        let path = format!(
            "/users/{}/playlistsAndFavoritePlaylists",
            escape::component(&user_id)
        );
        let (playlists, mixes, listener) = tokio::join!(
            self.all(&path, LATEST, PLAYLIST_PAGE, |page| {
                wire::items(page)
                    .iter()
                    .filter_map(|row| wire::playlist(row.get("playlist")?, &user_id))
                    .collect()
            }),
            self.saved_mixes(),
            self.listener_name(),
        );
        let mut playlists: Vec<Playlist> = playlists.context("cannot load the playlists")?;
        for playlist in &mut playlists {
            wire::credit(playlist, &listener);
        }
        match mixes {
            Ok(mixes) => playlists.extend(mixes),
            Err(error) => log::warn!("tidal: cannot load the saved mixes: {error:#}"),
        }
        Ok(playlists)
    }

    async fn create_playlist(&self, name: &str) -> Result<String> {
        let user_id = self.user_id().await;
        let created: Value = self
            .call(
                Method::POST,
                &format!("{V1}/users/{}/playlists", escape::component(&user_id)),
                &[],
                Payload::Form(&[("title", name), ("description", "")]),
                None,
            )
            .await
            .context("cannot create the playlist")?
            .json()
            .await
            .context("cannot read the created playlist")?;
        wire::text(&created, "uuid")
            .map(str::to_owned)
            .context("the created playlist came back with no id")
    }

    /// Sends the playlist's description back beside the new title, since Tidal may clear a
    /// description an edit leaves out.
    async fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<()> {
        let path = format!("/playlists/{}", escape::component(playlist_id));
        self.edit_playlist(|| async {
            let (etag, playlist) = self.etag_and_playlist(playlist_id).await?;
            let description = playlist
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let form = [("title", name), ("description", description)];
            self.send(Method::POST, &path, Some(&form), Some(&etag))
                .await
        })
        .await
        .context("cannot rename the playlist")
    }

    async fn delete_playlist(&self, playlist_id: &str) -> Result<()> {
        let path = format!("/playlists/{}", escape::component(playlist_id));
        self.edit_playlist(|| async {
            let etag = self.etag(playlist_id).await?;
            self.send(Method::DELETE, &path, None, Some(&etag)).await
        })
        .await
        .context("cannot delete the playlist")
    }

    async fn remove_playlist_from_library(&self, playlist_id: &str) -> Result<()> {
        match playlist_id.strip_prefix(wire::MIX) {
            Some(mix_id) => self.save_mix(mix_id, false).await,
            None => {
                self.favorite("playlists", "uuids", playlist_id, false)
                    .await
            }
        }
    }

    async fn add_playlist_to_library(&self, playlist_id: &str) -> Result<()> {
        match playlist_id.strip_prefix(wire::MIX) {
            Some(mix_id) => self.save_mix(mix_id, true).await,
            None => self.favorite("playlists", "uuids", playlist_id, true).await,
        }
    }

    async fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.add_tracks_to_playlist(playlist_id, &[track_id.to_owned()])
            .await
    }

    /// Adds the tracks in one write for each `ADD_CHUNK` of them. A chunk that fails stops the
    /// rest, and the chunks before it stay in.
    async fn add_tracks_to_playlist(&self, playlist_id: &str, track_ids: &[String]) -> Result<()> {
        let path = format!("/playlists/{}/items", escape::component(playlist_id));
        for chunk in track_ids.chunks(ADD_CHUNK) {
            let joined = chunk.join(",");
            let form = [
                ("trackIds", joined.as_str()),
                ("onDupes", "ADD"),
                ("onArtifactNotFound", "SKIP"),
            ];
            self.edit_playlist(|| async {
                let etag = self.etag(playlist_id).await?;
                self.send(Method::POST, &path, Some(&form), Some(&etag))
                    .await
            })
            .await
            .context("cannot add the tracks to the playlist")?;
        }
        Ok(())
    }

    async fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.edit_playlist(|| self.remove_copies(playlist_id, track_id))
            .await
            .context("cannot remove the track from the playlist")
    }

    async fn saved_albums(&self) -> Result<Vec<Album>> {
        let path = self.favorites_path("albums").await;
        self.all(&path, LATEST, FAVORITES_PAGE, wire::album_list)
            .await
            .context("cannot load the favorite albums")
    }

    async fn saved_albums_paged(&self) -> Result<Pages<Album>> {
        let path = self.favorites_path("albums").await;
        Ok(self.paged(path, LATEST.to_vec(), FAVORITES_PAGE, wire::album_list))
    }

    async fn set_album_saved(&self, album_id: &str, saved: bool) -> Result<()> {
        self.favorite("albums", "albumIds", album_id, saved).await
    }

    async fn saved_artists(&self) -> Result<Vec<SavedArtist>> {
        let path = self.favorites_path("artists").await;
        self.all(&path, LATEST, FAVORITES_PAGE, wire::artist_list)
            .await
            .context("cannot load the favorite artists")
    }

    async fn saved_artists_paged(&self) -> Result<Pages<SavedArtist>> {
        let path = self.favorites_path("artists").await;
        Ok(self.paged(path, LATEST.to_vec(), FAVORITES_PAGE, wire::artist_list))
    }

    async fn set_artist_saved(&self, artist_id: &str, saved: bool) -> Result<()> {
        self.favorite("artists", "artistIds", artist_id, saved)
            .await
    }

    async fn album(&self, album_id: &str) -> Result<AlbumDetail> {
        let detail_path = format!("/albums/{}", escape::component(album_id));
        let tracks_path = format!("{detail_path}/tracks");
        let (detail, tracks) = tokio::join!(
            self.get(&detail_path, &[]),
            self.all(&tracks_path, &[], PAGE, wire::track_list),
        );
        let detail = detail.with_context(|| format!("cannot load the album {album_id}"))?;
        let album =
            wire::album(&detail).with_context(|| format!("cannot read the album {album_id}"))?;
        let mut tracks = tracks.with_context(|| format!("cannot load the tracks of {album_id}"))?;
        album.date_tracks(&mut tracks);
        Ok(AlbumDetail {
            album,
            tracks,
            release_at: None,
        })
    }

    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        Ok(self.album(album_id).await?.tracks)
    }

    /// More from the album's artist first, topped up with a release or two from each of the
    /// artists Tidal lists as similar.
    async fn album_catalogue(
        &self,
        album_id: &str,
        artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        let Some(artist_id) = artist_id else {
            let named = self.named_versions(album_id).await;
            return Ok(AlbumCatalogue {
                versions: wire::versions(Vec::new(), named, album_id).shown,
                ..AlbumCatalogue::default()
            });
        };
        let (releases, similar, named) = tokio::join!(
            self.releases(artist_id, Some("ALL"), DISCOGRAPHY),
            self.similar_artists(artist_id),
            self.named_versions(album_id),
        );
        // Nothing read at all is an error rather than an empty rail, so the catalog does not
        // keep the empty answer for the rest of the session.
        let (releases, similar) = match (releases, similar) {
            (Err(error), Err(_)) => return Err(error.context("cannot read any recommendations")),
            (releases, similar) => {
                if let Err(error) = &releases {
                    log::warn!("tidal: cannot read more from artist {artist_id}: {error:#}");
                }
                (releases.unwrap_or_default(), similar.unwrap_or_default())
            }
        };
        let more_by = wire::full_length(releases.clone());
        let versions = wire::versions(releases, named, album_id);
        let mut liked = editions::distinct(wire::distinct(wire::without(more_by, &versions.ids)));
        if liked.len() < SUGGESTIONS {
            let lenders: Vec<String> = similar
                .iter()
                .take(SIMILAR_ARTISTS)
                .map(|artist| artist.id.to_string())
                .collect();
            let lent = stream::iter(lenders)
                .map(|id| {
                    let versions = &versions;
                    async move {
                        let releases = self.releases(&id, None, SIMILAR_LISTING).await?;
                        let others = wire::distinct(wire::without(releases, &versions.ids));
                        anyhow::Ok(
                            editions::distinct(others)
                                .into_iter()
                                .take(SIMILAR_RELEASES)
                                .collect::<Vec<_>>(),
                        )
                    }
                })
                .buffered(LOOKUPS)
                .collect::<Vec<_>>()
                .await;
            let mut seen: HashSet<ItemId> = liked.iter().map(|album| album.id.clone()).collect();
            liked.extend(
                lent.into_iter()
                    .flatten()
                    .flatten()
                    .filter(|album| seen.insert(album.id.clone())),
            );
            liked = editions::distinct(liked);
        }
        liked.truncate(SUGGESTIONS);
        Ok(AlbumCatalogue {
            versions: versions.shown,
            also_like: liked,
            similar,
        })
    }

    /// A playlist, or a mix wearing a playlist's id.
    async fn playlist(&self, playlist_id: &str) -> Result<PlaylistDetail> {
        if let Some(mix_id) = playlist_id.strip_prefix(wire::MIX) {
            return self.mix(mix_id).await;
        }
        let detail_path = format!("/playlists/{}", escape::component(playlist_id));
        let items_path = format!("{detail_path}/items");
        let (detail, tracks, listener) = tokio::join!(
            self.get(&detail_path, &[]),
            self.all(&items_path, &[], PAGE, wire::track_list),
            self.listener_name(),
        );
        let detail = detail.with_context(|| format!("cannot load the playlist {playlist_id}"))?;
        let tracks = tracks.with_context(|| format!("cannot load the playlist {playlist_id}"))?;
        let user_id = self.user_id().await;
        let mut playlist = wire::playlist(&detail, &user_id)
            .with_context(|| format!("cannot read the playlist {playlist_id}"))?;
        wire::credit(&mut playlist, &listener);
        if playlist.owner.is_empty() && !playlist.owner_id.is_empty() {
            match self.account(&playlist.owner_id).await {
                Ok(owner) => playlist.owner = owner.name,
                Err(error) => log::warn!("tidal: cannot name a playlist's owner: {error:#}"),
            }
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

    /// Read from the first page of tracks alone, which holds enough distinct covers for a
    /// mosaic, so a long playlist is not downloaded whole to draw four squares.
    async fn playlist_covers(&self, playlist_id: &str, wanted: usize) -> Result<Vec<String>> {
        let tracks = match playlist_id.strip_prefix(wire::MIX) {
            Some(mix_id) => self.mix(mix_id).await?.tracks,
            None => {
                let limit = PAGE.to_string();
                let page = self
                    .get(
                        &format!("/playlists/{}/items", escape::component(playlist_id)),
                        &[("limit", limit.as_str())],
                    )
                    .await?;
                wire::track_list(&page)
            }
        };
        Ok(distinct_covers(&tracks, wanted))
    }

    /// Leaves out what cannot play, which in a search is mostly Atmos copies listed beside the
    /// stereo track they duplicate.
    async fn search(&self, query: &str) -> Result<Vec<Track>> {
        let found = self.search_kind(query, "TRACKS", "tracks").await?;
        Ok(wire::track_list(&found)
            .into_iter()
            .filter(|track| track.playable)
            .collect())
    }

    async fn search_albums(&self, query: &str) -> Result<Vec<Album>> {
        let found = self.search_kind(query, "ALBUMS", "albums").await?;
        Ok(wire::distinct(wire::release_list(&found)))
    }

    async fn search_artists(&self, query: &str) -> Result<Vec<SavedArtist>> {
        let found = self.search_kind(query, "ARTISTS", "artists").await?;
        Ok(wire::artist_list(&found))
    }

    async fn search_playlists(&self, query: &str) -> Result<Vec<Playlist>> {
        let found = self.search_kind(query, "PLAYLISTS", "playlists").await?;
        let user_id = self.user_id().await;
        Ok(wire::items(&found)
            .iter()
            .filter_map(|row| wire::playlist(row, &user_id))
            .collect())
    }

    async fn home(&self) -> Result<HomeFeed> {
        self.home_feed()
            .await
            .context("cannot load the tidal home feed")
    }

    /// The `/genres` entries, then the page links of Explore such as moods and decades. A failure
    /// to read Explore leaves Browse with the genres alone.
    async fn genres(&self) -> Result<Vec<Genre>> {
        let (answer, explore) = tokio::join!(
            self.get("/genres", &[]),
            self.get("/pages/explore", &[("deviceType", "BROWSER")]),
        );
        let answer = answer.context("cannot load the tidal genres")?;
        let listed: Vec<Genre> = answer
            .as_array()
            .map(|genres| genres.iter().filter_map(wire::genre).collect())
            .unwrap_or_default();
        let links = explore
            .map(|page| wire::explore_links(&page))
            .inspect_err(|error| log::debug!("tidal: explore links: {error:#}"))
            .unwrap_or_default();
        Ok(wire::with_explore(listed, links))
    }

    /// A genre's shelves. A `pages/` id opens one of Tidal's own pages, and any other id is a
    /// `/genres` entry with its playlists, albums and tracks, one shelf each.
    async fn genre(&self, genre_id: &str) -> Result<GenreDetail> {
        if genre_id.starts_with(wire::PAGE) {
            return self.explore_page(genre_id).await;
        }
        let base = format!("/genres/{}", escape::component(genre_id));
        let shelf = [("limit", GENRE_SHELF)];
        let (playlists_path, albums_path, tracks_path) = (
            format!("{base}/playlists"),
            format!("{base}/albums"),
            format!("{base}/tracks"),
        );
        let (about, playlists, albums, tracks) = tokio::join!(
            self.get(&base, &[]),
            self.get(&playlists_path, &shelf),
            self.get(&albums_path, &shelf),
            self.get(&tracks_path, &shelf),
        );
        let about = about.with_context(|| format!("cannot load the tidal genre {genre_id}"))?;
        let user_id = self.user_id().await;
        Ok(GenreDetail {
            name: wire::text(&about, "name").unwrap_or(genre_id).to_owned(),
            featured: Vec::new(),
            sections: genre_sections(genre_id, playlists, albums, tracks, &user_id),
        })
    }

    /// The picture of an Explore page, which its links leave without one: its first album cover,
    /// else its first playlist's. A `/genres` entry has its own, so it is not looked up here.
    async fn genre_cover(&self, genre_id: &str) -> Result<Option<String>> {
        if !genre_id.starts_with(wire::PAGE) {
            return Ok(None);
        }
        Ok(self.explore_page(genre_id).await?.cover())
    }
}

#[async_trait]
impl NewReleases for TidalClient {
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
impl Radio for TidalClient {
    /// The track's station, or the mix Tidal keeps for it when the station is not served.
    async fn track_radio(
        &self,
        track_id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let radio = self
            .get(
                &format!("/tracks/{}/radio", escape::component(track_id)),
                &[("limit", RADIO)],
            )
            .await
            .map(|page| wire::track_list(&page));
        let tracks = match radio {
            Ok(tracks) if !tracks.is_empty() => tracks,
            Ok(_) | Err(_) => self.track_mix(track_id).await.unwrap_or_else(|error| {
                log::warn!("tidal: no track radio for {track_id}: {error:#}");
                Vec::new()
            }),
        };
        Ok((tracks, None))
    }
}

/// The openapi finds the ids under an ISRC, and each is read through v1 like every other track,
/// so it carries the same fields and is left out when it does not play in the account's country.
#[async_trait]
impl IsrcLookup for TidalClient {
    async fn by_isrc(&self, isrc: &Isrc) -> Result<Vec<Track>> {
        let found = self
            .read(OPENAPI, "/tracks", &[("filter[isrc]", isrc.as_str())])
            .await
            .context("cannot look an isrc up on tidal")?;
        let ids: Vec<&str> = found
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|row| wire::text(row, "id"))
            .take(ISRC_TRACKS)
            .collect();
        let mut tracks = Vec::with_capacity(ids.len());
        for id in ids {
            match self.track(id).await {
                Ok(track) => tracks.push(track),
                Err(error) => log::debug!("tidal: cannot read the isrc's track {id}: {error:#}"),
            }
        }
        Ok(tracks)
    }
}

#[async_trait]
impl CollectionRadio for TidalClient {
    fn seeds(&self) -> &'static [RadioSeed] {
        &[RadioSeed::Artist]
    }

    /// The artist's station. Tidal keeps none for an album or a playlist, so theirs is blended.
    async fn collection_radio(
        &self,
        _seed: RadioSeed,
        id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let page = self
            .get(
                &format!("/artists/{}/radio", escape::component(id)),
                &[("limit", RADIO)],
            )
            .await
            .context("cannot load the artist radio")?;
        Ok((wire::track_list(&page), None))
    }
}

#[async_trait]
impl PlaylistFolders for TidalClient {
    async fn playlist_outline(&self) -> Result<Vec<OutlineEntry>> {
        self.folder_entries(ROOT_FOLDER).await
    }
}

#[async_trait]
impl FolderEdits for TidalClient {
    /// Tidal makes a folder at the top level whatever parent it is told, so one meant for a
    /// folder is moved there after. A move that fails takes the new, still empty folder away
    /// again, so a retry leaves no stray copy behind.
    async fn create_folder(&self, name: &str, parent: Option<&ItemId>) -> Result<ItemId> {
        let created: Value = self
            .folder_write(
                "create-folder",
                &[("name", name), ("folderId", ROOT_FOLDER), ("trns", "")],
            )
            .await
            .context("cannot create the folder")?
            .json()
            .await
            .context("cannot read the created folder")?;
        let id = created
            .get("data")
            .and_then(|data| wire::text(data, "id"))
            .map(ItemId::provider)
            .context("the created folder came back with no id")?;
        if let Some(parent) = parent
            && let Err(error) = self
                .move_to_folder(&Filed::Folder(id.clone()), Some(parent))
                .await
        {
            if let Err(undo) = self.delete_folder(&id).await {
                log::warn!("tidal: cannot take away the folder left at the top: {undo:#}");
            }
            return Err(error);
        }
        Ok(id)
    }

    async fn rename_folder(&self, folder: &ItemId, name: &str) -> Result<()> {
        self.folder_write("rename", &[("trn", &folder_trn(folder)), ("name", name)])
            .await
            .context("cannot rename the folder")
            .map(|_| ())
    }

    async fn delete_folder(&self, folder: &ItemId) -> Result<()> {
        self.folder_write("remove", &[("trns", &folder_trn(folder))])
            .await
            .context("cannot delete the folder")
            .map(|_| ())
    }

    async fn move_to_folder(&self, entry: &Filed, folder: Option<&ItemId>) -> Result<()> {
        let trn = trn(entry)?;
        let folder = folder.map_or(ROOT_FOLDER, ItemId::as_str);
        self.folder_write("move", &[("folderId", folder), ("trns", &trn)])
            .await
            .context("cannot move into the folder")
            .map(|_| ())
    }

    fn files(&self, entry: &Filed) -> bool {
        trn(entry).is_ok()
    }
}

impl TidalClient {
    /// One change to the collection's folders, which Tidal takes as a `PUT` with its arguments
    /// in the query.
    async fn folder_write(
        &self,
        action: &str,
        query: &[(&str, &str)],
    ) -> Result<reqwest::Response> {
        self.call(
            Method::PUT,
            &format!("{V2}/my-collection/playlists/folders/{action}"),
            query,
            Payload::Empty,
            None,
        )
        .await
    }

    /// What sits directly in the collection folder `id`, a cursor at a time, each folder read
    /// in turn with what it holds.
    fn folder_entries<'a>(
        &'a self,
        id: &'a str,
    ) -> futures::future::BoxFuture<'a, Result<Vec<OutlineEntry>>> {
        Box::pin(async move {
            let mut rows = Vec::new();
            let mut cursor: Option<String> = None;
            for _ in 0..PAGES {
                let mut query = vec![("folderId", id), ("limit", "50")];
                if let Some(cursor) = &cursor {
                    query.push(("cursor", cursor.as_str()));
                }
                let page = self
                    .get_v2("/my-collection/playlists/folders", &query)
                    .await
                    .context("cannot read the playlist folders")?;
                rows.extend(wire::items(&page).iter().filter_map(wire::filed));
                cursor = wire::text(&page, "cursor").map(str::to_owned);
                if cursor.is_none() {
                    break;
                }
            }

            let mut entries = Vec::with_capacity(rows.len());
            for row in rows {
                entries.push(match row {
                    wire::Filed::Playlist(id) => OutlineEntry::Playlist(ItemId::provider(id)),
                    wire::Filed::Folder { id, name } => OutlineEntry::Folder(PlaylistFolder {
                        entries: self.folder_entries(&id).await?,
                        id: ItemId::provider(id),
                        name,
                    }),
                });
            }
            Ok(entries)
        })
    }
}

#[async_trait]
impl PlaylistCovers for TidalClient {
    /// Points the playlist's cover art at a freshly uploaded artwork, or at none, which Tidal
    /// takes as going back to its own cover.
    async fn edit_playlist_appearance(
        &self,
        playlist_id: &str,
        name: Option<&str>,
        image: Option<&[u8]>,
    ) -> Result<Option<String>> {
        let data = match image {
            Some(image) => {
                let jpeg = cover::square_jpeg(image, COVER_LIMITS)?;
                let artwork = self.upload_artwork(jpeg).await?;
                json!([{ "type": "artworks", "id": artwork }])
            }
            None => json!([]),
        };
        self.call(
            Method::PATCH,
            &format!(
                "{OPENAPI}/playlists/{}/relationships/coverArt",
                escape::component(playlist_id)
            ),
            &[],
            Payload::Json(&json!({ "data": data })),
            None,
        )
        .await
        .context("cannot change the playlist's cover")?;
        if let Some(name) = name {
            self.rename_playlist(playlist_id, name).await?;
        }
        Ok(music::features::current_cover(self, playlist_id).await)
    }
}

#[async_trait]
impl PlaylistOrder for TidalClient {
    async fn reorder_playlist(
        &self,
        playlist_id: &str,
        seen: &[String],
        wanted: &[String],
    ) -> Result<()> {
        music::order::moves(seen, wanted)?;
        let wrote = AtomicBool::new(false);
        self.edit_playlist(|| self.move_items(playlist_id, seen, wanted, &wrote))
            .await
            .context("cannot reorder the playlist")
    }
}

#[async_trait]
impl PlaylistVisibility for TidalClient {
    async fn set_playlist_public(&self, playlist_id: &str, public: bool) -> Result<()> {
        let change = match public {
            true => "set-public",
            false => "set-private",
        };
        self.call(
            Method::PUT,
            &format!("{V2}/playlists/{}/{change}", escape::component(playlist_id)),
            &[],
            Payload::Empty,
            None,
        )
        .await
        .context("cannot change the playlist's visibility")?;
        Ok(())
    }
}

impl TidalClient {
    /// A Tidal page such as a mood or a decade from Explore, as the shelves Tidal lays it out in.
    /// Its cards that link to another page are genres, which open the same way.
    async fn explore_page(&self, page_id: &str) -> Result<GenreDetail> {
        if page_id.split('/').any(|segment| segment == "..") {
            bail!("{page_id} is not a tidal page");
        }
        let path = page_id
            .split('/')
            .map(escape::component)
            .collect::<Vec<_>>()
            .join("/");
        let page = self
            .get(&format!("/{path}"), &[("deviceType", "BROWSER")])
            .await
            .with_context(|| format!("cannot load the tidal page {page_id}"))?;
        let user_id = self.user_id().await;
        Ok(GenreDetail {
            name: wire::text(&page, "title").unwrap_or(page_id).to_owned(),
            featured: Vec::new(),
            sections: wire::page_sections(&page, &user_id),
        })
    }
}

/// The three shelves of a `/genres` entry, each left out when Tidal has nothing on it. A shelf
/// that failed to load is dropped, since one missing kind is no reason to fail the whole genre.
fn genre_sections(
    genre_id: &str,
    playlists: Result<Value>,
    albums: Result<Value>,
    tracks: Result<Value>,
    user_id: &str,
) -> Vec<GenreSection> {
    let shelves = [
        (
            "nav-playlists",
            playlists.map(|page| {
                wire::items(&page)
                    .iter()
                    .filter_map(|row| wire::playlist(row, user_id))
                    .map(GenreItem::Playlist)
                    .collect::<Vec<_>>()
            }),
        ),
        (
            "nav-albums",
            albums.map(|page| {
                wire::distinct(wire::release_list(&page))
                    .into_iter()
                    .map(GenreItem::Album)
                    .collect::<Vec<_>>()
            }),
        ),
        (
            "nav-songs",
            tracks.map(|page| {
                wire::track_list(&page)
                    .into_iter()
                    .filter(|track| track.playable)
                    .map(GenreItem::Track)
                    .collect::<Vec<_>>()
            }),
        ),
    ];
    shelves
        .into_iter()
        .filter_map(|(title, items)| {
            let items = items
                .inspect_err(|error| log::debug!("tidal: genre {genre_id}: {error:#}"))
                .ok()?;
            (!items.is_empty()).then(|| GenreSection {
                title: title.to_owned(),
                items,
                more: None,
            })
        })
        .collect()
}

/// One card of the home feed, by the kind the feed says it is. Videos are left out.
fn home_card(kind: &str, data: &Value, user_id: &str) -> Option<GenreItem> {
    match kind {
        "ALBUM" => wire::album(data).map(GenreItem::Album),
        "PLAYLIST" => wire::playlist(data, user_id).map(GenreItem::Playlist),
        "MIX" => wire::mix(data).map(GenreItem::Playlist),
        "TRACK" => wire::track(data).map(GenreItem::Track),
        "ARTIST" => wire::artist(data).map(GenreItem::Artist),
        _ => None,
    }
}

/// The path of an api url, for an error message that should not carry the query.
fn path_of(url: &str) -> &str {
    let path = url
        .strip_prefix(V1)
        .or_else(|| url.strip_prefix(V2))
        .unwrap_or(url);
    path.split('?').next().unwrap_or(path)
}

/// The `audioquality` Tidal knows a level by, after it is moved onto one Tidal serves.
fn audio_quality(quality: Quality) -> &'static str {
    match quality.within(QUALITIES) {
        Quality::HiRes => "HI_RES_LOSSLESS",
        Quality::Lossless => "LOSSLESS",
        Quality::High | Quality::Normal => "HIGH",
        Quality::Low => "LOW",
    }
}

/// Whether a call failed because Tidal refused the sign-in, which no retry of a write mends.
fn signed_out(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<SignInFailure>())
}

/// Where an artist's releases are listed.
fn releases_path(artist_id: &str) -> String {
    format!("/artists/{}/albums", escape::component(artist_id))
}

/// Whether the page at `page` of `size` rows was the last of a listing. Tidal leaves rows it
/// cannot serve in this country out of a page, so a short page proves nothing and the total it
/// reports decides. A listing that reports none ends at the first empty page.
fn exhausted(answer: &Value, page: usize, size: usize) -> bool {
    match wire::count::<usize>(answer, "totalNumberOfItems") {
        Some(total) => (page + 1) * size >= total,
        None => wire::items(answer).is_empty(),
    }
}

/// The http client every Tidal request goes through, the stream downloads included. A read
/// that waits longer than `STALL` fails the request, so a dead connection surfaces as an error
/// rather than a track that never starts.
pub(crate) fn http() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT)
        .read_timeout(STALL)
        .build()
        .context("cannot build the tidal http client")
}

/// How a stream Tidal granted is encoded, from its codec and what the playback answer says of
/// it: FLAC at the bit depth and rate it names, AAC at the bit rate of its quality level.
fn encoding(answer: &Value, codec: &str) -> Option<Encoding> {
    let codec = codec.to_ascii_lowercase();
    if codec.starts_with("flac") {
        return Some(Encoding::Flac {
            depth: wire::count(answer, "bitDepth")?,
            rate: wire::count(answer, "sampleRate")?,
        });
    }
    if codec.starts_with("mp4a") {
        let kbps = match wire::text(answer, "audioQuality")? {
            "HIGH" => 320,
            "LOW" => 96,
            _ => return None,
        };
        return Some(Encoding::Aac { kbps });
    }
    Some(Encoding::Other)
}

/// The name Tidal's folder calls give a playlist or folder. A mix lists beside the playlists
/// but never goes into a folder.
fn trn(entry: &Filed) -> Result<String> {
    match entry {
        Filed::Playlist(id) if id.as_str().starts_with(wire::MIX) => {
            bail!("a mix cannot go into a folder")
        }
        Filed::Playlist(id) => Ok(format!("trn:playlist:{}", id.as_str())),
        Filed::Folder(id) => Ok(folder_trn(id)),
    }
}

fn folder_trn(folder: &ItemId) -> String {
    format!("trn:folder:{}", folder.as_str())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Encoding, encoding, genre_sections};

    #[test]
    fn a_genre_from_genres_keeps_its_three_shelves_in_order() {
        let playlists = Ok(json!({"items": [
            {"uuid": "p1", "title": "Rock Mix", "numberOfTracks": 3, "creator": {"id": 1, "name": "x"}}
        ]}));
        let albums = Ok(json!({"items": [
            {"id": 3, "title": "Al", "artists": [{"id": 1, "name": "A"}], "cover": "aa-bb", "releaseDate": "2026-01-02"}
        ]}));
        let tracks = Ok(json!({"items": [
            {"id": 9, "title": "Hush", "duration": 200, "allowStreaming": true, "streamReady": true,
             "artists": [{"id": 1, "name": "A"}], "album": {"id": 3, "title": "Al", "cover": "aa-bb"}}
        ]}));
        let sections = genre_sections("rock", playlists, albums, tracks, "1");
        let titles: Vec<&str> = sections
            .iter()
            .map(|section| section.title.as_str())
            .collect();
        assert_eq!(titles, ["nav-playlists", "nav-albums", "nav-songs"]);
    }

    #[test]
    fn a_genre_shelf_that_failed_or_is_empty_is_left_out() {
        let playlists = Ok(json!({"items": []}));
        let albums = Ok(json!({"items": [
            {"id": 3, "title": "Al", "artists": [{"id": 1, "name": "A"}], "cover": "aa-bb", "releaseDate": "2026-01-02"}
        ]}));
        let tracks = Err(anyhow::anyhow!("tidal refused the tracks"));
        let sections = genre_sections("rock", playlists, albums, tracks, "1");
        let titles: Vec<&str> = sections
            .iter()
            .map(|section| section.title.as_str())
            .collect();
        assert_eq!(titles, ["nav-albums"]);
    }

    #[test]
    fn flac_reports_the_depth_and_rate_tidal_names() {
        let answer =
            json!({"audioQuality": "HI_RES_LOSSLESS", "bitDepth": 24, "sampleRate": 96_000});
        assert_eq!(
            encoding(&answer, "flac"),
            Some(Encoding::Flac {
                depth: 24,
                rate: 96_000
            })
        );
        assert_eq!(encoding(&json!({"bitDepth": 16}), "FLAC"), None);
    }

    #[test]
    fn aac_reports_the_bit_rate_of_its_level() {
        let at = |level: &str| encoding(&json!({"audioQuality": level}), "mp4a.40.2");
        assert_eq!(at("HIGH"), Some(Encoding::Aac { kbps: 320 }));
        assert_eq!(at("LOW"), Some(Encoding::Aac { kbps: 96 }));
        assert_eq!(at("LOSSLESS"), None);
    }

    #[test]
    fn a_codec_with_no_name_here_is_other() {
        assert_eq!(encoding(&json!({}), "eac3"), Some(Encoding::Other));
    }
}
