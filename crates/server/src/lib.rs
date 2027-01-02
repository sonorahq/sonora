//! The web side of Sonora: an HTTP server that serves the installable PWA shell under `web/` and
//! this computer's audio files as seekable streams, plus the API the shell talks to.
//!
//! Bound to loopback unless told otherwise. Every stream link is an HMAC-signed, short-lived token
//! so an `<audio>` element can play it without a header the browser cannot send, and the API
//! demands a bearer token when one is configured. The playback authority is `server_core`'s
//! session: clients read a snapshot, send intents and hear every change on an event stream.

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}
pub mod clients;
pub mod library;
mod lyrics_api;
mod presence;
mod provider_devices;
mod range;
mod scrobbling;
pub mod sessions;
mod sign;
pub mod sources;
pub mod store;
mod wav;

use anyhow::Context as _;
use std::convert::Infallible;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use futures::TryStreamExt as _;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt as _, Empty, Full, Limited, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use music::features::{ByteRange, StreamResponse, Streams};
use music::{
    Analyzer, Ask, CaptureRead as PcmRead, CaptureStart, GenreItem, Meter, PlaybackConfig,
    PlaybackEvent, PlaybackEvents, PlaybackFactory, Track, TrackId, Tuning,
};
use ring::rand::{SecureRandom as _, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use server_core::{Intent, Session, Snapshot};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
use tokio::net::TcpListener;
use tokio_util::io::ReaderStream;

use range::Range;

/// The API contract this server speaks, bumped whenever a route or a JSON shape changes.
const PROTOCOL: u32 = 1;
/// What the PWA may load: its own files, media and fetches, nothing inline or remote.
const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
media-src 'self'; connect-src 'self'; manifest-src 'self'; worker-src 'self'; frame-ancestors 'none'; \
base-uri 'none'; form-action 'self'";
/// The most one intent or heartbeat JSON body may be, so a stuck client cannot hold memory.
const MAX_BODY_BYTES: usize = 64 * 1024;
/// Folder and file rows read from a local library folder while browsing.
type BoxListingScan = Option<(Vec<(String, String)>, Vec<(String, String)>)>;
/// How often an idle event stream sends a comment line so a middlebox keeps it open.
const SSE_KEEP_ALIVE: Duration = Duration::from_secs(15);
/// The largest cover the server reads or proxies for the page, so one file cannot exhaust memory.
const MAX_COVER_BYTES: u64 = 20 * 1024 * 1024;
/// How long a provider cover may take before the browser falls back to a generated cover.
const COVER_TIMEOUT: Duration = Duration::from_secs(10);
/// What a browser plays a local file's extension as, when it names audio.
const AUDIO: &[(&str, &str)] = &[
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/mp4"),
    ("aac", "audio/aac"),
    ("flac", "audio/flac"),
    ("ogg", "audio/ogg"),
    ("opus", "audio/ogg"),
    ("wav", "audio/wav"),
    ("aiff", "audio/aiff"),
];

const X_CONTENT_TYPE_OPTIONS: HeaderName = HeaderName::from_static("x-content-type-options");
const CONTENT_SECURITY_POLICY: HeaderName = HeaderName::from_static("content-security-policy");
const X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");

/// How the server is set up: where the library lives, how streams are signed and who may ask.
pub struct Config {
    /// Folder whose audio files the library route lists and the stream route serves.
    pub root: Arc<std::sync::Mutex<PathBuf>>,
    /// The shared equalizer curve every server-captured stream plays through.
    pub equalizer: Arc<std::sync::Mutex<music::equalizer::EqualizerWriter>>,
    /// Folder where pictures taken out of tags are kept while the server runs.
    pub covers: PathBuf,
    /// The current library: tracks, grouped albums and artists, replaced on refresh.
    pub library: Arc<std::sync::Mutex<library::Library>>,
    /// Pinned targets, recent plays and playlists kept in the server's database.
    pub store: Arc<store::LibraryStore>,
    /// Bearer token the API demands. `None` leaves the API open to whoever can reach the port.
    pub token: Option<String>,
    /// HMAC key for stream links, held in the process and never sent to a client.
    pub secret: Vec<u8>,
    /// How long a signed stream link stays valid.
    pub ttl: Duration,
    /// Providers that hand a track's bytes over themselves, proxied for the browser's player.
    /// This is the legacy Subsonic path; scoped source tracks use [`Config::sources`].
    pub streams: Option<Arc<dyn Streams>>,
    /// Tracks a remote provider signed in for, merged with the local scan on start and refresh.
    /// Legacy Subsonic tracks stay here; connected sources contribute through `sources`.
    pub provider_tracks: Vec<Track>,
    /// The engine factory a track without provider streams is captured through, as WAV PCM.
    pub capture: Option<Arc<dyn PlaybackFactory>>,
    /// Music services signed in from the backend CLI or environment, scoped so several can
    /// share one library.
    pub sources: Option<Arc<sources::Sources>>,
    /// The client that last started or controlled playback; other clients render the session
    /// without opening its audio stream, so only one device plays at a time.
    pub owner: Arc<std::sync::Mutex<Option<String>>>,
    /// Browser tabs and devices currently checking in, for the "Play on" picker.
    pub clients: Arc<clients::Clients>,
    /// The Sonora Session room this server is in, when it has one.
    pub sessions: Option<Arc<sessions::Sessions>>,
    /// Revision counter every event stream watches for presence, room and seek changes.
    pub updates: Arc<tokio::sync::watch::Sender<u64>>,
}

impl Config {
    /// The folder the local library is currently scanned from.
    pub fn root_path(&self) -> PathBuf {
        self.root
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Points the local library at another folder.
    pub fn set_root_path(&self, root: PathBuf) {
        *self
            .root
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = root;
    }
}

/// A heartbeat body: where the client's audio element is, in milliseconds.
#[derive(Debug, Deserialize)]
struct Heartbeat {
    #[serde(default)]
    position_ms: u64,
}

type Body = BoxBody<Bytes, std::io::Error>;

/// Accepts connections on `listener` forever, serving each one on its own task and expiring a
/// playing session whose client stopped sending heartbeats.
pub async fn serve(listener: TcpListener, config: Arc<Config>, session: Arc<Session>) {
    let expiry = session.clone();
    let clients = config.clients.clone();
    tokio::spawn(async move {
        let pace = (expiry.grace() / 2).clamp(Duration::from_millis(50), Duration::from_secs(5));
        let mut ticker = tokio::time::interval(pace);
        loop {
            ticker.tick().await;
            expiry.expire(Instant::now());
            clients.prune();
        }
    });
    let updates = config.updates.clone();
    let mut core = session.subscribe();
    tokio::spawn(async move {
        while core.changed().await.is_ok() {
            clients::bump(&updates);
        }
    });
    scrobbling::spawn_worker(config.clone(), session.clone());
    presence::spawn_discord(config.clone(), session.clone());
    provider_devices::start(config.sources.clone());
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                log::warn!("server: cannot accept a connection: {error}");
                continue;
            }
        };
        let config = config.clone();
        let session = session.clone();
        tokio::spawn(async move {
            let io = TokioIo::new(stream);
            let service = service_fn(move |req| {
                let config = config.clone();
                let session = session.clone();
                async move { Ok::<_, Infallible>(handle(req, &config, &session).await) }
            });
            if let Err(error) = http1::Builder::new().serve_connection(io, service).await {
                log::debug!("server: connection ended: {error}");
            }
        });
    }
}

/// Routes one request and copies the security headers onto its answer.
async fn handle(req: Request<Incoming>, config: &Config, session: &Arc<Session>) -> Response<Body> {
    let mut response = route(req, config, session).await;
    response
        .headers_mut()
        .insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

/// Picks the handler for `req`. POST reaches only the intent and heartbeat routes.
async fn route(req: Request<Incoming>, config: &Config, session: &Arc<Session>) -> Response<Body> {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);
    let head = method == Method::HEAD;

    if method == Method::POST {
        return match path.as_str() {
            "/api/intents" => intents(req, config, session).await,
            "/api/settings" => update_settings(req, config).await,
            "/api/settings/background" => update_background(req, config).await,
            "/api/clients" => register_client(req, config).await,
            "/api/clients/leave" => leave_client(req, config).await,
            "/api/clients/transfer" => transfer_client(req, config, session).await,
            "/api/sessions/action" => sessions_action(req, config, session).await,
            "/api/library" => library_action(req, config).await,
            "/api/sources/action" => source_action(req, config, session).await,
            "/api/scrobble/action" => scrobble_action(req, config).await,
            "/api/equalizer" => update_equalizer(req, config).await,
            "/api/playback-settings" => update_playback_settings(req, config).await,
            "/api/desktop-settings" => update_desktop_settings(req, config).await,
            "/api/connect/transfer" => transfer_device(req, config, session).await,
            "/api/tags" => set_track_tags(req, config, session).await,
            "/api/local/root" => update_local_root(req, config, session).await,
            "/api/radio/action" => radio_action(req, config, session).await,
            "/api/provider/action" => provider_action(req, config).await,
            "/api/heartbeat" => heartbeat(req, config, session).await,
            "/api/tracks/refresh" => refresh(req, config, session).await,
            _ => {
                let mut res = failure(StatusCode::METHOD_NOT_ALLOWED, "method not allowed", false);
                res.headers_mut()
                    .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
                res
            }
        };
    }
    if method != Method::GET && !head {
        let mut res = failure(StatusCode::METHOD_NOT_ALLOWED, "method not allowed", false);
        res.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD, POST"));
        return res;
    }

    if path == "/healthz" {
        json_response(
            StatusCode::OK,
            &json!({"version": env!("CARGO_PKG_VERSION"), "protocol": PROTOCOL}),
            head,
        )
    } else if path == "/api/strings" {
        strings(query.as_deref(), head)
    } else if path == "/api/settings" {
        read_settings(req.headers(), config, head)
    } else if path == "/api/settings/background" {
        read_background(req.headers(), config, head)
    } else if path == "/api/lyrics" {
        lyrics_lookup(req.headers(), query.as_deref(), config, head).await
    } else if path == "/api/song" {
        song_detail(req.headers(), query.as_deref(), config, session, head).await
    } else if path == "/api/home" {
        home_feed(req.headers(), config, session, head).await
    } else if path == "/api/album" {
        album_detail(req.headers(), query.as_deref(), config, session, head).await
    } else if path == "/api/playlist" {
        playlist_detail(req.headers(), query.as_deref(), config, session, head).await
    } else if path == "/api/editors-picks" {
        editors_picks_page(req.headers(), config, session, head).await
    } else if path == "/api/releases" {
        releases_page(req.headers(), query.as_deref(), config, head).await
    } else if path == "/api/user" {
        user_page(req.headers(), query.as_deref(), config, head).await
    } else if path == "/api/provider/folders" {
        provider_folders(req.headers(), config, head).await
    } else if path == "/api/search" {
        search_listing(req.headers(), query.as_deref(), config, head).await
    } else if path == "/api/equalizer" {
        read_equalizer(req.headers(), config, head)
    } else if path == "/api/playback-settings" {
        read_playback_settings(req.headers(), config, head)
    } else if path == "/api/desktop-settings" {
        read_desktop_settings(req.headers(), config, head)
    } else if path == "/api/connect" {
        connect_devices(req.headers(), config, head)
    } else if path == "/api/storage" {
        storage_listing(req.headers(), config, head).await
    } else if path == "/api/scrobble" {
        scrobble_listing(req.headers(), config, head)
    } else if path == "/api/tags" {
        track_tags(req.headers(), query.as_deref(), config, head).await
    } else if path == "/api/local/picker" {
        local_picker(req.headers(), query.as_deref(), config, head).await
    } else if path == "/api/local/folders" {
        local_folders(req.headers(), query.as_deref(), config, head).await
    } else if path == "/api/genres" {
        genres_listing(req.headers(), config, head).await
    } else if path == "/api/genre" {
        genre_page(req.headers(), query.as_deref(), config, session, head).await
    } else if path == "/api/radio/stations" {
        radio_stations_listing(req.headers(), config, session, head)
    } else if path == "/api/radio/export" {
        radio_export(req.headers(), query.as_deref(), config, head)
    } else if path == "/api/radio/station" {
        radio_station(req.headers(), query.as_deref(), config, session, head).await
    } else if path == "/api/tracks" {
        tracks(req.headers(), config, head)
    } else if path == "/api/library" {
        library_listing(req.headers(), config, head)
    } else if path == "/api/sources" {
        sources_listing(req.headers(), config, head)
    } else if path == "/api/state" {
        state(req.headers(), config, session, head)
    } else if path == "/api/events" {
        events(req.headers(), config, session)
    } else if path == "/api/intents" || path == "/api/heartbeat" {
        let mut res = failure(StatusCode::METHOD_NOT_ALLOWED, "method not allowed", head);
        res.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        res
    } else if let Some(token) = path.strip_prefix("/stream/") {
        match token.contains('/') {
            true => failure(StatusCode::NOT_FOUND, "not found", head),
            false => stream(req.headers(), token, config, head).await,
        }
    } else if let Some(token) = path.strip_prefix("/pcm/") {
        match token.contains('/') {
            true => failure(StatusCode::NOT_FOUND, "not found", head),
            false => pcm_stream(req.headers(), token, config, head).await,
        }
    } else if let Some(token) = path.strip_prefix("/cover/") {
        match token.contains('/') {
            true => failure(StatusCode::NOT_FOUND, "not found", head),
            false => cover(token, config, head).await,
        }
    } else if path == "/" {
        site("index.html", head)
            .unwrap_or_else(|| failure(StatusCode::NOT_FOUND, "not found", head))
    } else {
        site(path.trim_start_matches('/'), head)
            .unwrap_or_else(|| failure(StatusCode::NOT_FOUND, "not found", head))
    }
}

/// Serves the shell's localized strings for `?locale=`, falling back to the language's first tag
/// and then to en-US.
fn strings(query: Option<&str>, head: bool) -> Response<Body> {
    let locale = query.and_then(|query| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find_map(|(key, value)| {
                (key == "locale").then(|| {
                    percent_encoding::percent_decode_str(value)
                        .decode_utf8_lossy()
                        .into_owned()
                })
            })
    });
    let mut map: Map<String, Value> = strings_for(Some("en-US"))
        .iter()
        .map(|(key, value)| ((*key).to_owned(), Value::String((*value).to_owned())))
        .collect();
    for (key, value) in strings_for(locale.as_deref()) {
        map.insert((*key).to_owned(), Value::String((*value).to_owned()));
    }
    json_response(StatusCode::OK, &Value::Object(map), head)
}

/// Answers the appearance and language preferences the shell saved.
fn read_settings(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    match config.store.settings() {
        Ok(settings) => json_response(
            StatusCode::OK,
            &serde_json::to_value(settings).unwrap_or(Value::Null),
            head,
        ),
        Err(error) => {
            log::warn!("server: cannot read settings: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot read settings",
                head,
            )
        }
    }
}

/// Replaces the appearance and language preferences the shell saved.
async fn update_settings(req: Request<Incoming>, config: &Config) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let wanted: store::WebSettings = match json_body(req, "invalid settings").await {
        Ok(wanted) => wanted,
        Err(response) => return response,
    };
    match config.store.set_settings(wanted) {
        Ok(settings) => json_response(
            StatusCode::OK,
            &serde_json::to_value(settings).unwrap_or(Value::Null),
            false,
        ),
        Err(error) => {
            log::warn!("server: cannot save settings: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot save settings",
                false,
            )
        }
    }
}

#[derive(Deserialize)]
struct BackgroundBody {
    data: Option<String>,
}

/// Answers the saved background image data URL, or null when none is set.
fn read_background(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    match config.store.background() {
        Ok(data) => json_response(StatusCode::OK, &json!({"data": data}), head),
        Err(error) => {
            log::warn!("server: cannot read background: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot read background",
                head,
            )
        }
    }
}

/// Saves or clears the shell's background image.
async fn update_background(req: Request<Incoming>, config: &Config) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let body: BackgroundBody = match json_body(req, "invalid background").await {
        Ok(body) => body,
        Err(response) => return response,
    };
    match config.store.set_background(body.data) {
        Ok(data) => json_response(StatusCode::OK, &json!({"data": data}), false),
        Err(error) => {
            log::warn!("server: refused background: {error:#}");
            failure(StatusCode::BAD_REQUEST, "invalid background", false)
        }
    }
}

/// Everything the song page shows: the track's own facts, its provider credits and a station of
/// songs like it. Similar tracks learned here join the library so the queue can play them.
async fn song_detail(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    session: &Arc<Session>,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(id) = query_value(query, "track") else {
        return failure(StatusCode::BAD_REQUEST, "missing track", head);
    };
    let track = {
        let library = lock_library(config);
        library
            .tracks
            .iter()
            .find(|track| {
                track
                    .id
                    .as_ref()
                    .is_some_and(|track_id| track_id.to_string() == id)
            })
            .cloned()
    };
    let Some(track) = track else {
        return failure(StatusCode::NOT_FOUND, "unknown track", head);
    };
    let expires = now_unix().saturating_add(config.ttl.as_secs());
    let (mut credits, mut similar) = match (config.sources.as_ref(), track.id.as_ref()) {
        (Some(sources), Some(track_id)) => {
            let (credits, similar) =
                tokio::join!(sources.credits_for(track_id), sources.similar_for(track_id),);
            (
                credits.unwrap_or_else(|error| {
                    log::warn!("server: cannot read song credits: {error:#}");
                    Vec::new()
                }),
                similar.unwrap_or_else(|error| {
                    log::warn!("server: cannot read similar songs: {error:#}");
                    Vec::new()
                }),
            )
        }
        _ => (Vec::new(), Vec::new()),
    };
    if credits.is_empty() {
        credits = track
            .artist_refs
            .iter()
            .map(|artist| music::Credit {
                name: artist.name.clone(),
                role: "Main artist".to_owned(),
                id: artist.id.clone(),
                section: Some(music::CreditSection::Performance),
            })
            .collect();
    }
    similar.retain(|other| {
        other.playable
            && other
                .id
                .as_ref()
                .is_some_and(|other_id| track.id.as_ref() != Some(other_id))
    });
    similar.truncate(12);
    if similar.is_empty() {
        let library = lock_library(config);
        similar = library
            .tracks
            .iter()
            .filter(|other| {
                other.id.is_some()
                    && other.id != track.id
                    && other.playable
                    && ((!track.album.is_empty() && other.album == track.album)
                        || other.artist_refs.iter().any(|artist| {
                            artist.id.is_some()
                                && track.artist_refs.iter().any(|mine| mine.id == artist.id)
                        })
                        || (!track.genres.is_empty()
                            && other
                                .genres
                                .iter()
                                .any(|genre| track.genres.contains(genre))))
            })
            .take(12)
            .cloned()
            .collect();
    }
    if !similar.is_empty() {
        let mut library = lock_library(config);
        let mut changed = false;
        for track in &similar {
            let Some(track_id) = track.id.as_ref() else {
                continue;
            };
            if !library
                .tracks
                .iter()
                .any(|known| known.id.as_ref() == Some(track_id))
            {
                library.tracks.push(track.clone());
                changed = true;
            }
        }
        if changed {
            session.set_library(library.tracks.clone());
        }
    }
    let mut detail = track_value(config, &track, expires).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut detail {
        map.insert(
            "album_artist".to_owned(),
            json!(track.album_artist.to_string()),
        );
        map.insert("disc_number".to_owned(), json!(track.disc_number));
        map.insert("explicit".to_owned(), json!(track.explicit));
        map.insert("popularity".to_owned(), json!(track.popularity));
        map.insert("isrc".to_owned(), json!(track.meta.isrc));
        map.insert("bpm".to_owned(), json!(track.meta.bpm));
        map.insert("languages".to_owned(), json!(track.meta.languages));
        map.insert("tags".to_owned(), json!(track.meta.tags));
        map.insert("moods".to_owned(), json!(track.meta.moods));
        map.insert(
            "credits".to_owned(),
            serde_json::to_value(&credits).unwrap_or_else(|_| Value::Array(Vec::new())),
        );
    }
    let credits_value = serde_json::to_value(&credits).unwrap_or_else(|_| Value::Array(Vec::new()));
    let similar_value = tracks_json(config, &similar, expires);
    json_response(
        StatusCode::OK,
        &json!({
            "track": detail,
            "credits": credits_value,
            "similar": similar_value,
        }),
        head,
    )
}

/// The provider's browsing home: listen-again items, quick picks and mixed shelves. Tracks
/// learned here join the library so the queue can play them.
async fn home_feed(
    headers: &HeaderMap,
    config: &Config,
    session: &Arc<Session>,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(sources) = config.sources.as_ref() else {
        return json_response(
            StatusCode::OK,
            &json!({"listen_again": [], "quick_picks": [], "sections": []}),
            head,
        );
    };
    let feed = match sources.home().await {
        Ok(feed) => feed,
        Err(error) => {
            log::warn!("server: cannot load the home feed: {error:#}");
            return failure(StatusCode::BAD_GATEWAY, "cannot load home", head);
        }
    };
    let mut feed_tracks = Vec::new();
    let track_of = |item: &GenreItem| match item {
        GenreItem::Track(track) => Some(track.clone()),
        _ => None,
    };
    feed_tracks.extend(feed.listen_again.iter().filter_map(track_of));
    if let Some(picks) = feed.quick_picks.as_ref() {
        feed_tracks.extend(picks.iter().cloned());
    }
    for section in &feed.sections {
        feed_tracks.extend(section.items.iter().filter_map(track_of));
    }
    remember_tracks(config, session, &feed_tracks);

    let expires = now_unix().saturating_add(config.ttl.as_secs());
    let listen_again: Vec<Value> = feed
        .listen_again
        .iter()
        .filter_map(|item| home_item_json(config, item, expires))
        .collect();
    let quick_picks: Vec<Value> = feed
        .quick_picks
        .as_deref()
        .map(|tracks| tracks_json(config, tracks, expires))
        .unwrap_or_default();
    let sections: Vec<Value> = feed
        .sections
        .iter()
        .map(|section| {
            let items: Vec<Value> = section
                .items
                .iter()
                .filter_map(|item| home_item_json(config, item, expires))
                .collect();
            json!({
                "title": section.title,
                "more": section.more,
                "items": items,
            })
        })
        .collect();
    json_response(
        StatusCode::OK,
        &json!({
            "listen_again": listen_again,
            "quick_picks": quick_picks,
            "sections": sections,
        }),
        head,
    )
}

fn home_item_json(config: &Config, item: &GenreItem, expires: u64) -> Option<Value> {
    match item {
        GenreItem::Track(track) => Some(json!({
            "type": "track",
            "track": track_value(config, track, expires)?,
        })),
        GenreItem::Album(album) => Some(json!({
            "type": "album",
            "album": album_value(config, album, expires),
        })),
        GenreItem::Playlist(playlist) => Some(json!({
            "type": "playlist",
            "playlist": playlist_value(config, playlist, expires),
        })),
        GenreItem::Artist(artist) => Some(json!({
            "type": "artist",
            "artist": {
                "id": artist.id.to_string(),
                "name": artist.name,
                "cover": signed_cover(config, artist.cover.as_deref(), expires),
            },
        })),
        GenreItem::Genre(genre) => Some(json!({
            "type": "genre",
            "genre": {
                "id": genre.id.to_string(),
                "name": genre.name,
                "cover": signed_cover(config, genre.cover.as_deref(), expires),
            },
        })),
        GenreItem::Station(station) => Some(json!({
            "type": "station",
            "station": {
                "id": station.id.to_string(),
                "name": station.name,
                "cover": signed_cover(config, station.cover.as_deref(), expires),
            },
        })),
    }
}

/// Adds provider tracks to the library and the playback session so intents can resolve them.
fn remember_tracks(config: &Config, session: &Arc<Session>, tracks: &[Track]) {
    let mut library = lock_library(config);
    let mut changed = false;
    for track in tracks {
        let Some(id) = track.id.as_ref() else {
            continue;
        };
        if !library
            .tracks
            .iter()
            .any(|known| known.id.as_ref() == Some(id))
        {
            library.tracks.push(track.clone());
            changed = true;
        }
    }
    if changed {
        session.set_library(library.tracks.clone());
    }
}

fn album_value(config: &Config, album: &music::Album, expires: u64) -> Value {
    let artist_ids: Vec<String> = album
        .artist_refs
        .iter()
        .filter_map(|artist| artist.id.as_ref().map(ToString::to_string))
        .collect();
    json!({
        "id": album.id.to_string(),
        "title": album.name,
        "artists": album.artists,
        "artist_ids": artist_ids,
        "cover": signed_cover(config, album.cover.as_deref(), expires),
        "year": album.year,
        "release_date": album.release_date.map(|date| date.to_string()),
        "release_type": album.release_type,
        "track_count": album.track_count,
    })
}

fn playlist_value(config: &Config, playlist: &music::Playlist, expires: u64) -> Value {
    json!({
        "id": playlist.id.to_string(),
        "name": playlist.name,
        "track_ids": [],
        "cover": signed_cover(config, playlist.cover.as_deref(), expires),
        "source": playlist.id.as_str().split(':').next().unwrap_or("provider"),
        "owned": playlist.owned,
        "public": playlist.public,
        "editable": playlist.owned,
    })
}

/// A provider album and its tracks, for album cards that came from the Home feed.
async fn album_detail(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    session: &Arc<Session>,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(id) = query_value(query, "item") else {
        return failure(StatusCode::BAD_REQUEST, "missing item", head);
    };
    let item = music::ItemId::read(id.as_str());
    let Some(sources) = config.sources.as_ref() else {
        return failure(StatusCode::NOT_FOUND, "unknown album", head);
    };
    match sources.album_for(&item).await {
        Ok(Some((album, tracks))) => {
            remember_tracks(config, session, &tracks);
            let expires = now_unix().saturating_add(config.ttl.as_secs());
            json_response(
                StatusCode::OK,
                &json!({
                    "album": album_value(config, &album, expires),
                    "tracks": tracks_json(config, &tracks, expires),
                }),
                head,
            )
        }
        Ok(None) => failure(StatusCode::NOT_FOUND, "unknown album", head),
        Err(error) => {
            log::warn!("server: cannot load album {item}: {error:#}");
            failure(StatusCode::BAD_GATEWAY, "cannot load album", head)
        }
    }
}

/// A provider playlist and its first page of tracks, for playlist cards from the Home feed.
async fn playlist_detail(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    session: &Arc<Session>,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(id) = query_value(query, "item") else {
        return failure(StatusCode::BAD_REQUEST, "missing item", head);
    };
    let item = music::ItemId::read(id.as_str());
    let Some(sources) = config.sources.as_ref() else {
        return failure(StatusCode::NOT_FOUND, "unknown playlist", head);
    };
    match sources.playlist_for(&item).await {
        Ok(Some((playlist, tracks))) => {
            remember_tracks(config, session, &tracks);
            let expires = now_unix().saturating_add(config.ttl.as_secs());
            json_response(
                StatusCode::OK,
                &json!({
                    "playlist": playlist_value(config, &playlist, expires),
                    "tracks": tracks_json(config, &tracks, expires),
                }),
                head,
            )
        }
        Ok(None) => failure(StatusCode::NOT_FOUND, "unknown playlist", head),
        Err(error) => {
            log::warn!("server: cannot load playlist {item}: {error:#}");
            failure(StatusCode::BAD_GATEWAY, "cannot load playlist", head)
        }
    }
}

/// The provider's Editors' Picks page: featured items, then shelves of fresh picks.
async fn editors_picks_page(
    headers: &HeaderMap,
    config: &Config,
    session: &Arc<Session>,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(sources) = config.sources.as_ref() else {
        return failure(
            StatusCode::NOT_FOUND,
            "no source offers Editors' Picks",
            head,
        );
    };
    match sources.editors_picks().await {
        Ok(Some(detail)) => {
            let mut tracks = Vec::new();
            for featured in &detail.featured {
                if let GenreItem::Track(track) = &featured.item {
                    tracks.push(track.clone());
                }
            }
            for section in &detail.sections {
                tracks.extend(section.items.iter().filter_map(|item| match item {
                    GenreItem::Track(track) => Some(track.clone()),
                    _ => None,
                }));
            }
            remember_tracks(config, session, &tracks);
            let expires = now_unix().saturating_add(config.ttl.as_secs());
            let featured: Vec<Value> = detail
                .featured
                .iter()
                .filter_map(|featured| {
                    Some(json!({
                        "badge": featured.badge,
                        "item": home_item_json(config, &featured.item, expires)?,
                    }))
                })
                .collect();
            let sections: Vec<Value> = detail
                .sections
                .iter()
                .map(|section| {
                    let items: Vec<Value> = section
                        .items
                        .iter()
                        .filter_map(|item| home_item_json(config, item, expires))
                        .collect();
                    json!({
                        "title": section.title,
                        "more": section.more,
                        "items": items,
                    })
                })
                .collect();
            json_response(
                StatusCode::OK,
                &json!({
                    "name": detail.name,
                    "featured": featured,
                    "sections": sections,
                }),
                head,
            )
        }
        Ok(None) => failure(
            StatusCode::NOT_FOUND,
            "no source offers Editors' Picks",
            head,
        ),
        Err(error) => {
            log::warn!("server: cannot load Editors' Picks: {error:#}");
            failure(StatusCode::BAD_GATEWAY, "cannot load Editors' Picks", head)
        }
    }
}

/// Releases from the listener's followed artists over the last six months.
async fn releases_page(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(sources) = config.sources.as_ref() else {
        return failure(StatusCode::NOT_FOUND, "no source lists new releases", head);
    };
    let appearances = query_value(query, "appearances").as_deref() == Some("true");
    let today = jiff::Timestamp::now()
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .date();
    let since = today.saturating_sub(jiff::Span::new().months(6));
    match sources.new_releases(since, appearances).await {
        Ok(Some(mut albums)) => {
            albums.sort_by(|one, other| {
                other
                    .release_date
                    .cmp(&one.release_date)
                    .then_with(|| other.added_at.cmp(&one.added_at))
            });
            let expires = now_unix().saturating_add(config.ttl.as_secs());
            let values: Vec<Value> = albums
                .iter()
                .map(|album| album_value(config, album, expires))
                .collect();
            json_response(
                StatusCode::OK,
                &json!({
                    "since": since.to_string(),
                    "albums": values,
                }),
                head,
            )
        }
        Ok(None) => failure(StatusCode::NOT_FOUND, "no source lists new releases", head),
        Err(error) => {
            log::warn!("server: cannot load new releases: {error:#}");
            failure(StatusCode::BAD_GATEWAY, "cannot load new releases", head)
        }
    }
}

/// The fields of one local file's tags as the tag editor reads and writes them.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct TagForm {
    title: String,
    artists: Vec<String>,
    album: String,
    album_artists: Vec<String>,
    track_number: String,
    track_total: String,
    disc_number: String,
    disc_total: String,
    date: String,
    genre: String,
    composer: String,
    publisher: String,
    isrc: String,
    comment: String,
    lyrics: String,
}

impl TagForm {
    fn from_tags(tags: music::TrackTags) -> Self {
        Self {
            title: tags.title,
            artists: tags.artists,
            album: tags.album,
            album_artists: tags.album_artists,
            track_number: tags.track_number,
            track_total: tags.track_total,
            disc_number: tags.disc_number,
            disc_total: tags.disc_total,
            date: tags.date,
            genre: tags.genre,
            composer: tags.composer,
            publisher: tags.publisher,
            isrc: tags.isrc,
            comment: tags.comment,
            lyrics: tags.lyrics,
        }
    }

    fn into_tags(self) -> music::TrackTags {
        music::TrackTags {
            title: self.title,
            artists: self.artists,
            album: self.album,
            album_artists: self.album_artists,
            track_number: self.track_number,
            track_total: self.track_total,
            disc_number: self.disc_number,
            disc_total: self.disc_total,
            date: self.date,
            genre: self.genre,
            composer: self.composer,
            publisher: self.publisher,
            isrc: self.isrc,
            comment: self.comment,
            lyrics: self.lyrics,
        }
    }
}

#[derive(Deserialize)]
struct TagUpdate {
    track: String,
    #[serde(default)]
    keep_dates: bool,
    #[serde(default)]
    tags: TagForm,
}

/// Resolves a local track id to the file it names inside the current library folder.
fn local_track_path(config: &Config, id: &str) -> Option<PathBuf> {
    let track_id = music::TrackId::from(id);
    let path = track_id.local()?.to_path_buf();
    let root = config.root_path();
    let path = match path.is_absolute() {
        true => path,
        false => root.join(path),
    };
    let file = std::fs::canonicalize(path).ok()?;
    let root = std::fs::canonicalize(root).ok()?;
    (file.starts_with(&root) && file.is_file()).then_some(file)
}

/// Reads the editable tags of one local audio file.
async fn track_tags(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(id) = query_value(query, "track") else {
        return failure(StatusCode::BAD_REQUEST, "missing track", head);
    };
    let Some(path) = local_track_path(config, &id) else {
        return failure(StatusCode::NOT_FOUND, "unknown local track", head);
    };
    let read = tokio::task::spawn_blocking(move || local::read_tags(&path))
        .await
        .ok()
        .and_then(std::result::Result::ok);
    match read {
        Some(tags) => {
            let value = serde_json::to_value(TagForm::from_tags(tags)).unwrap_or(Value::Null);
            json_response(StatusCode::OK, &value, head)
        }
        None => {
            log::warn!("server: cannot read the tags of local track {id}");
            failure(StatusCode::BAD_REQUEST, "cannot read tags", head)
        }
    }
}

/// Writes the tag editor's fields into one local file, then rescans the library.
async fn set_track_tags(
    req: Request<Incoming>,
    config: &Config,
    session: &Arc<Session>,
) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let update: TagUpdate = match json_body(req, "invalid tag edit").await {
        Ok(update) => update,
        Err(response) => return response,
    };
    let Some(path) = local_track_path(config, &update.track) else {
        return failure(StatusCode::NOT_FOUND, "unknown local track", false);
    };
    let track_id = music::TrackId::from(update.track.as_str());
    let tags = update.tags.into_tags();
    let keep_dates = update.keep_dates;
    let album_siblings = {
        let root = config.root_path();
        let library = lock_library(config);
        let album_id = library
            .tracks
            .iter()
            .find(|track| track.id.as_ref() == Some(&track_id))
            .and_then(|track| track.album_id.clone());
        album_id
            .into_iter()
            .flat_map(|album_id| {
                library
                    .tracks
                    .iter()
                    .filter(move |track| track.album_id.as_ref() == Some(&album_id))
                    .filter_map(|track| track.id.as_ref().and_then(music::TrackId::local))
                    .filter_map(|local| {
                        let local = if local.is_absolute() {
                            local.to_path_buf()
                        } else {
                            root.join(local)
                        };
                        std::fs::canonicalize(local).ok()
                    })
                    .filter(|sibling| sibling != &path)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let date = tags.date.clone();
    let written = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let date_changed = local::read_tags(&path)?.date != date;
        local::write_tags(&path, &tags, keep_dates)?;
        if date_changed {
            for sibling in album_siblings {
                local::write_tag_date(&sibling, &date, keep_dates)?;
            }
        }
        Ok(())
    })
    .await;
    match written {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            log::warn!("server: cannot write tags for {}: {error:#}", update.track);
            return failure(StatusCode::BAD_REQUEST, "cannot write tags", false);
        }
        Err(error) => {
            log::warn!("server: the tag write task failed: {error}");
            return failure(StatusCode::BAD_REQUEST, "cannot write tags", false);
        }
    }
    match rescan_library(config, session).await {
        Ok(value) => json_response(StatusCode::OK, &value, false),
        Err(error) => {
            log::warn!("server: cannot rescan after editing tags: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot list the library",
                false,
            )
        }
    }
}

/// Lists the folders of one server directory so the web UI can pick the library folder.
async fn local_picker(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let root = config.root_path();
    let requested = query_value(query, "path")
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.clone());
    let listing = tokio::task::spawn_blocking(move || {
        let current = std::fs::canonicalize(&requested).ok()?;
        if !current.is_dir() {
            return None;
        }
        let parent = current
            .parent()
            .map(|path| path.to_string_lossy().into_owned());
        let mut folders = Vec::new();
        for entry in std::fs::read_dir(&current).ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                folders.push((name, path.to_string_lossy().into_owned()));
            }
        }
        folders.sort_by_cached_key(|(name, _)| name.to_lowercase());
        Some((current.to_string_lossy().into_owned(), parent, folders))
    })
    .await
    .ok()
    .flatten();
    let Some((current, parent, folders)) = listing else {
        return failure(StatusCode::NOT_FOUND, "folder not found", head);
    };
    let folders: Vec<Value> = folders
        .into_iter()
        .map(|(name, path)| json!({"name": name, "path": path}))
        .collect();
    json_response(
        StatusCode::OK,
        &json!({
            "root": root.display().to_string(),
            "path": current,
            "parent": parent,
            "folders": folders,
        }),
        head,
    )
}

#[derive(Deserialize)]
struct RootUpdate {
    path: String,
}

/// Switches the local library folder, remembers the choice and rescans the library.
async fn update_local_root(
    req: Request<Incoming>,
    config: &Config,
    session: &Arc<Session>,
) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let update: RootUpdate = match json_body(req, "invalid folder").await {
        Ok(update) => update,
        Err(response) => return response,
    };
    let canonical = tokio::task::spawn_blocking(move || {
        let path = std::fs::canonicalize(&update.path).ok()?;
        path.is_dir().then_some(path)
    })
    .await
    .ok()
    .flatten();
    let Some(root) = canonical else {
        return failure(StatusCode::BAD_REQUEST, "invalid folder", false);
    };
    config.set_root_path(root.clone());
    if let Err(error) = config
        .store
        .set_library_root(Some(&root.display().to_string()))
    {
        log::warn!("server: cannot remember the library folder: {error:#}");
    }
    match rescan_library(config, session).await {
        Ok(value) => json_response(StatusCode::OK, &value, false),
        Err(error) => {
            log::warn!("server: cannot scan the new library folder: {error:#}");
            failure(
                StatusCode::BAD_GATEWAY,
                "cannot scan the library folder",
                false,
            )
        }
    }
}

/// Lists the subfolders and playable audio files directly inside one folder of the local library.
async fn local_folders(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let rel = query_value(query, "path").unwrap_or_default();
    let root = config.root_path();
    let rel_for_scan = rel.clone();
    let scanned = tokio::task::spawn_blocking(move || -> BoxListingScan {
        let root = std::fs::canonicalize(root).ok()?;
        let dir = if rel_for_scan.is_empty() {
            root.clone()
        } else {
            let relative = Path::new(&rel_for_scan);
            if relative.is_absolute()
                || !relative
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
            {
                return None;
            }
            let candidate = std::fs::canonicalize(root.join(relative)).ok()?;
            if !candidate.starts_with(&root) || !candidate.is_dir() {
                return None;
            }
            candidate
        };
        let mut folders = Vec::new();
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let relative = path.strip_prefix(&root).ok()?;
            let rel = relative
                .components()
                .filter_map(|part| match part {
                    Component::Normal(text) => Some(text.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/");
            let kind = entry.file_type().ok()?;
            if kind.is_dir() {
                folders.push((name, rel));
            } else if kind.is_file() && audio_mime(&name).is_some() {
                files.push((name, rel));
            }
        }
        folders.sort_by_cached_key(|(name, _)| name.to_lowercase());
        files.sort_by_cached_key(|(name, _)| name.to_lowercase());
        Some((folders, files))
    })
    .await
    .ok()
    .flatten();
    let Some((folders, files)) = scanned else {
        return failure(StatusCode::NOT_FOUND, "folder not found", head);
    };
    let expires = now_unix().saturating_add(config.ttl.as_secs());
    let library = lock_library(config);
    let tracks: Vec<Value> = files
        .iter()
        .filter_map(|(_, relative)| {
            let track = library.tracks.iter().find(|track| {
                track
                    .id
                    .as_ref()
                    .and_then(|id| id.local())
                    .is_some_and(|path| path.to_string_lossy() == relative.as_str())
            })?;
            track_value(config, track, expires)
        })
        .collect();
    drop(library);
    let parent = match rel.rsplit_once('/') {
        Some((above, _)) => Some(above.to_owned()),
        None if rel.is_empty() => None,
        None => Some(String::new()),
    };
    let folders: Vec<Value> = folders
        .into_iter()
        .map(|(name, path)| json!({"name": name, "path": path}))
        .collect();
    json_response(
        StatusCode::OK,
        &json!({
            "path": rel,
            "parent": parent,
            "folders": folders,
            "tracks": tracks,
        }),
        head,
    )
}

/// One provider account profile with its own playlist cards.
async fn user_page(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(id) = query_value(query, "id") else {
        return failure(StatusCode::BAD_REQUEST, "missing user", head);
    };
    let Some(sources) = config.sources.as_ref() else {
        return failure(StatusCode::NOT_FOUND, "unknown user", head);
    };
    match sources.user_for(id.as_str()).await {
        Ok(Some(detail)) => {
            let expires = now_unix().saturating_add(config.ttl.as_secs());
            let playlists: Vec<Value> = detail
                .shelves
                .iter()
                .filter(|shelf| {
                    matches!(
                        shelf.kind,
                        music::UserShelfKind::Playlists
                            | music::UserShelfKind::SavedPlaylists
                            | music::UserShelfKind::TopPlaylists
                    )
                })
                .flat_map(|shelf| shelf.items.iter())
                .filter_map(|item| match item {
                    GenreItem::Playlist(playlist) => {
                        Some(playlist_value(config, playlist, expires))
                    }
                    _ => None,
                })
                .collect();
            json_response(
                StatusCode::OK,
                &json!({
                    "id": detail.who.id,
                    "name": detail.who.name,
                    "avatar": signed_cover(config, detail.who.avatar.as_deref(), expires),
                    "followers": detail.followers,
                    "following": detail.following,
                    "playlists": playlists,
                }),
                head,
            )
        }
        Ok(None) => failure(StatusCode::NOT_FOUND, "unknown user", head),
        Err(error) => {
            log::warn!("server: cannot load user profile {id}: {error:#}");
            failure(StatusCode::BAD_GATEWAY, "cannot load user", head)
        }
    }
}

/// The provider's browse categories, each with a signed cover when it has one.
async fn genres_listing(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(sources) = config.sources.as_ref() else {
        return json_response(StatusCode::OK, &json!({"genres": []}), head);
    };
    match sources.genres().await {
        Ok(genres) => {
            let expires = now_unix().saturating_add(config.ttl.as_secs());
            let values: Vec<Value> = genres
                .iter()
                .map(|genre| {
                    json!({
                        "id": genre.id.to_string(),
                        "name": genre.name,
                        "cover": signed_cover(config, genre.cover.as_deref(), expires),
                    })
                })
                .collect();
            json_response(StatusCode::OK, &json!({"genres": values}), head)
        }
        Err(error) => {
            log::warn!("server: cannot load genres: {error:#}");
            failure(StatusCode::BAD_GATEWAY, "cannot load genres", head)
        }
    }
}

/// One provider category page with its featured picks and shelves.
async fn genre_page(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    session: &Arc<Session>,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(id) = query_value(query, "id") else {
        return failure(StatusCode::BAD_REQUEST, "missing genre", head);
    };
    let Some(sources) = config.sources.as_ref() else {
        return failure(StatusCode::NOT_FOUND, "unknown genre", head);
    };
    let item = music::ItemId::read(id.as_str());
    match sources.genre_for(&item).await {
        Ok(Some(detail)) => {
            let mut tracks = Vec::new();
            for featured in &detail.featured {
                if let GenreItem::Track(track) = &featured.item {
                    tracks.push(track.clone());
                }
            }
            for section in &detail.sections {
                tracks.extend(section.items.iter().filter_map(|item| match item {
                    GenreItem::Track(track) => Some(track.clone()),
                    _ => None,
                }));
            }
            remember_tracks(config, session, &tracks);
            let expires = now_unix().saturating_add(config.ttl.as_secs());
            let featured: Vec<Value> = detail
                .featured
                .iter()
                .filter_map(|featured| {
                    Some(json!({
                        "badge": featured.badge,
                        "item": home_item_json(config, &featured.item, expires)?,
                    }))
                })
                .collect();
            let sections: Vec<Value> = detail
                .sections
                .iter()
                .map(|section| {
                    let items: Vec<Value> = section
                        .items
                        .iter()
                        .filter_map(|item| home_item_json(config, item, expires))
                        .collect();
                    json!({
                        "title": section.title,
                        "more": section.more,
                        "items": items,
                    })
                })
                .collect();
            json_response(
                StatusCode::OK,
                &json!({
                    "name": detail.name,
                    "featured": featured,
                    "sections": sections,
                }),
                head,
            )
        }
        Ok(None) => failure(StatusCode::NOT_FOUND, "unknown genre", head),
        Err(error) => {
            log::warn!("server: cannot load genre {item}: {error:#}");
            failure(StatusCode::BAD_GATEWAY, "cannot load genre", head)
        }
    }
}

/// Finds the lyrics for one library track through the same sources the desktop app asks.
async fn lyrics_lookup(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(id) = query_value(query, "track") else {
        return failure(StatusCode::BAD_REQUEST, "missing track", head);
    };
    let track = {
        let library = lock_library(config);
        library
            .tracks
            .iter()
            .find(|track| {
                track
                    .id
                    .as_ref()
                    .is_some_and(|track_id| track_id.to_string() == id)
            })
            .cloned()
    };
    let Some(track) = track else {
        return failure(StatusCode::NOT_FOUND, "unknown track", head);
    };
    let answer = lyrics_api::lookup(track).await;
    json_response(StatusCode::OK, &answer, head)
}

fn query_value(query: Option<&str>, wanted: &str) -> Option<String> {
    query
        .and_then(|query| {
            query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .find_map(|(key, value)| {
                    (key == wanted).then(|| {
                        percent_encoding::percent_decode_str(value)
                            .decode_utf8_lossy()
                            .into_owned()
                    })
                })
        })
        .filter(|value| !value.is_empty())
}

/// Lists the library tracks, each with freshly signed stream and cover links.
fn tracks(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let library = lock_library(config);
    let expires = now_unix().saturating_add(config.ttl.as_secs());
    let listed: Vec<Track> = library
        .tracks
        .iter()
        .filter(|track| !track.id.as_ref().is_some_and(|id| id.station().is_some()))
        .cloned()
        .collect();
    let tracks = tracks_json(config, &listed, expires);
    json_response(StatusCode::OK, &json!({"tracks": tracks}), head)
}

/// Serves the whole library: tracks, grouped albums and artists with signed cover links.
fn library_listing(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let library = lock_library(config);
    match library_json(config, &library) {
        Ok(value) => json_response(StatusCode::OK, &value, head),
        Err(error) => {
            log::warn!("server: cannot build the library: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot list the library",
                head,
            )
        }
    }
}

/// A change to the saved library: pinning or one playlists edit.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum LibraryAction {
    SetPin {
        target: store::PinKind,
        id: String,
        pinned: bool,
    },
    CreatePlaylist {
        name: String,
    },
    RenamePlaylist {
        id: String,
        name: String,
    },
    DeletePlaylist {
        id: String,
    },
    AddToPlaylist {
        playlist_id: String,
        track_id: String,
    },
    RemoveFromPlaylist {
        playlist_id: String,
        index: usize,
    },
    MovePlaylistTrack {
        playlist_id: String,
        from: usize,
        to: usize,
    },
}

/// Applies one library action, saves it and answers the fresh library.
async fn library_action(req: Request<Incoming>, config: &Config) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let action: LibraryAction = match json_body(req, "invalid library action").await {
        Ok(action) => action,
        Err(response) => return response,
    };
    let outcome: std::result::Result<(), (&'static str, StatusCode)> = match action {
        LibraryAction::SetPin { target, id, pinned } => {
            if !target_exists(config, target, &id) {
                return failure(StatusCode::BAD_REQUEST, "unknown_pin_target", false);
            }
            config
                .store
                .set_pin(store::Pin { kind: target, id }, pinned)
                .map(|_| ())
                .map_err(|_| ("cannot save the pin", StatusCode::INTERNAL_SERVER_ERROR))
        }
        LibraryAction::CreatePlaylist { name } => config
            .store
            .create_playlist(&name)
            .map(|_| ())
            .map_err(|_| ("invalid_playlist", StatusCode::BAD_REQUEST)),
        LibraryAction::RenamePlaylist { id, name } => {
            match config.store.rename_playlist(&id, &name) {
                Ok(Some(_)) => Ok(()),
                Ok(None) => Err(("playlist_not_found", StatusCode::NOT_FOUND)),
                Err(_) => Err(("invalid_playlist", StatusCode::BAD_REQUEST)),
            }
        }
        LibraryAction::DeletePlaylist { id } => match config.store.delete_playlist(&id) {
            Ok(true) => {
                let _ = config.store.set_pin(
                    store::Pin {
                        kind: store::PinKind::Playlist,
                        id,
                    },
                    false,
                );
                Ok(())
            }
            Ok(false) => Err(("playlist_not_found", StatusCode::NOT_FOUND)),
            Err(_) => Err((
                "cannot delete the playlist",
                StatusCode::INTERNAL_SERVER_ERROR,
            )),
        },
        LibraryAction::AddToPlaylist {
            playlist_id,
            track_id,
        } => {
            if !track_exists(config, &track_id) {
                return failure(StatusCode::BAD_REQUEST, "unknown_track", false);
            }
            match config.store.add_playlist_track(&playlist_id, &track_id) {
                Ok(Some(_)) => Ok(()),
                Ok(None) => Err(("playlist_not_found", StatusCode::NOT_FOUND)),
                Err(_) => Err(("invalid_playlist", StatusCode::BAD_REQUEST)),
            }
        }
        LibraryAction::RemoveFromPlaylist { playlist_id, index } => {
            match config.store.remove_playlist_track(&playlist_id, index) {
                Ok(Some(_)) => Ok(()),
                Ok(None) => Err(("playlist_not_found", StatusCode::NOT_FOUND)),
                Err(_) => Err(("invalid_playlist_position", StatusCode::BAD_REQUEST)),
            }
        }
        LibraryAction::MovePlaylistTrack {
            playlist_id,
            from,
            to,
        } => match config.store.move_playlist_track(&playlist_id, from, to) {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(("playlist_not_found", StatusCode::NOT_FOUND)),
            Err(_) => Err(("invalid_playlist_position", StatusCode::BAD_REQUEST)),
        },
    };
    if let Err((message, status)) = outcome {
        return failure(status, message, false);
    }
    let library = lock_library(config);
    match library_json(config, &library) {
        Ok(value) => json_response(StatusCode::OK, &value, false),
        Err(error) => {
            log::warn!("server: cannot build the library: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot list the library",
                false,
            )
        }
    }
}

#[derive(Deserialize)]
struct RadioAction {
    kind: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    from: Option<usize>,
    #[serde(default)]
    to: Option<usize>,
}

#[derive(Deserialize)]
struct ProviderAction {
    kind: String,
    #[serde(default)]
    playlist_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    track_id: Option<String>,
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    from: Option<usize>,
    #[serde(default)]
    to: Option<usize>,
    #[serde(default)]
    public: Option<bool>,
    #[serde(default)]
    saved: Option<bool>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    folder_id: Option<String>,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    entry_kind: Option<String>,
    #[serde(default)]
    entry_id: Option<String>,
}

async fn search_listing(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let empty = json!({
        "tracks": [],
        "albums": [],
        "artists": [],
        "playlists": [],
    });
    let Some(query) = query_value(query, "q")
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
    else {
        return json_response(StatusCode::OK, &empty, head);
    };
    let Some(sources) = config.sources.as_ref() else {
        return json_response(StatusCode::OK, &empty, head);
    };
    if !sources.offers_search() {
        return json_response(StatusCode::OK, &empty, head);
    }
    let found = match sources.search_all(&query).await {
        Ok(Some(found)) => found,
        Ok(None) => return json_response(StatusCode::OK, &empty, head),
        Err(error) => {
            log::warn!("server: cannot search the provider: {error:#}");
            return failure(StatusCode::BAD_GATEWAY, "cannot search", head);
        }
    };
    let expires = now_unix().saturating_add(config.ttl.as_secs());
    let tracks = match found.tracks {
        Ok(rows) => tracks_json(config, &rows, expires),
        Err(error) => {
            log::warn!("server: search returned no songs: {error:#}");
            Vec::new()
        }
    };
    let albums: Vec<Value> = match found.albums {
        Ok(rows) => rows
            .iter()
            .map(|album| {
                let mut value = album_value(config, album, expires);
                value["saved"] = json!(sources.album_saved(&album.id));
                value
            })
            .collect(),
        Err(error) => {
            log::warn!("server: search returned no albums: {error:#}");
            Vec::new()
        }
    };
    let artists: Vec<Value> = match found.artists {
        Ok(rows) => rows
            .iter()
            .map(|artist| {
                json!({
                    "id": artist.id.to_string(),
                    "name": artist.name,
                    "cover": signed_cover(config, artist.cover.as_deref(), expires),
                    "followed": sources.artist_followed(&artist.id),
                })
            })
            .collect(),
        Err(error) => {
            log::warn!("server: search returned no artists: {error:#}");
            Vec::new()
        }
    };
    let playlists: Vec<Value> = match found.playlists {
        Ok(rows) => rows
            .iter()
            .map(|playlist| {
                let mut value = playlist_value(config, playlist, expires);
                value["editable"] = json!(playlist.owned && sources.offers_playlist_edits());
                value
            })
            .collect(),
        Err(error) => {
            log::warn!("server: search returned no playlists: {error:#}");
            Vec::new()
        }
    };
    json_response(
        StatusCode::OK,
        &json!({
            "query": query,
            "tracks": tracks,
            "albums": albums,
            "artists": artists,
            "playlists": playlists,
        }),
        head,
    )
}

async fn provider_folders(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(sources) = config.sources.as_ref() else {
        return json_response(StatusCode::OK, &json!({"entries": []}), head);
    };
    match sources.provider_playlist_outline().await {
        Ok(entries) => {
            let playlists = sources.playlists();
            let entries = outline_json(entries.as_deref().unwrap_or(&[]), &playlists);
            json_response(StatusCode::OK, &json!({"entries": entries}), head)
        }
        Err(error) => {
            log::warn!("server: cannot read the playlist folders: {error:#}");
            failure(
                StatusCode::BAD_GATEWAY,
                "cannot read the playlist folders",
                head,
            )
        }
    }
}

fn outline_json(
    entries: &[music::OutlineEntry],
    playlists: &[sources::SourcePlaylist],
) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| match entry {
            music::OutlineEntry::Playlist(id) => json!({
                "type": "playlist",
                "id": id.as_str(),
                "name": playlists
                    .iter()
                    .find(|playlist| playlist.id == id.as_str())
                    .map(|playlist| playlist.name.clone()),
            }),
            music::OutlineEntry::Folder(folder) => json!({
                "type": "folder",
                "id": folder.id.as_str(),
                "name": folder.name,
                "entries": outline_json(&folder.entries, playlists),
            }),
        })
        .collect()
}

async fn provider_action(req: Request<Incoming>, config: &Config) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let action: ProviderAction = match json_body(req, "invalid provider action").await {
        Ok(action) => action,
        Err(response) => return response,
    };
    let Some(sources) = config.sources.as_ref() else {
        return failure(StatusCode::NOT_FOUND, "no provider connected", false);
    };
    let mut created: Option<String> = None;
    let mut created_folder: Option<String> = None;
    let outcome: std::result::Result<(), (&'static str, StatusCode)> = match action.kind.as_str() {
        "create_playlist" => {
            let name = action.name.unwrap_or_default();
            if name.trim().is_empty() {
                Err(("invalid_playlist", StatusCode::BAD_REQUEST))
            } else {
                match sources.create_provider_playlist(name.trim()).await {
                    Ok(Some(id)) => {
                        created = Some(id);
                        Ok(())
                    }
                    Ok(None) => Err(("unsupported", StatusCode::NOT_FOUND)),
                    Err(error) => {
                        log::warn!("server: cannot create a provider playlist: {error:#}");
                        Err(("cannot_create_playlist", StatusCode::BAD_GATEWAY))
                    }
                }
            }
        }
        "rename_playlist" => {
            let Some(id) = action.playlist_id.as_deref() else {
                return failure(StatusCode::BAD_REQUEST, "missing playlist", false);
            };
            let name = action.name.unwrap_or_default();
            if name.trim().is_empty() {
                Err(("invalid_playlist", StatusCode::BAD_REQUEST))
            } else {
                let item = music::ItemId::read(id);
                match sources.rename_provider_playlist(&item, name.trim()).await {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(("unsupported", StatusCode::NOT_FOUND)),
                    Err(error) => {
                        log::warn!("server: cannot rename a provider playlist: {error:#}");
                        Err(("cannot_rename_playlist", StatusCode::BAD_GATEWAY))
                    }
                }
            }
        }
        "delete_playlist" => {
            let Some(id) = action.playlist_id.as_deref() else {
                return failure(StatusCode::BAD_REQUEST, "missing playlist", false);
            };
            let item = music::ItemId::read(id);
            match sources.delete_provider_playlist(&item).await {
                Ok(true) => Ok(()),
                Ok(false) => Err(("unsupported", StatusCode::NOT_FOUND)),
                Err(error) => {
                    log::warn!("server: cannot delete a provider playlist: {error:#}");
                    Err(("cannot_delete_playlist", StatusCode::BAD_GATEWAY))
                }
            }
        }
        "add_to_playlist" => {
            let (Some(playlist), Some(track)) =
                (action.playlist_id.as_deref(), action.track_id.as_deref())
            else {
                return failure(StatusCode::BAD_REQUEST, "missing playlist or track", false);
            };
            let playlist = music::ItemId::read(playlist);
            let track = TrackId::from(track);
            match sources.add_provider_playlist_track(&playlist, &track).await {
                Ok(true) => Ok(()),
                Ok(false) => Err(("unsupported", StatusCode::NOT_FOUND)),
                Err(error) => {
                    log::warn!("server: cannot add to a provider playlist: {error:#}");
                    Err(("cannot_add_to_playlist", StatusCode::BAD_GATEWAY))
                }
            }
        }
        "remove_from_playlist" => {
            let (Some(playlist), Some(index)) = (action.playlist_id.as_deref(), action.index)
            else {
                return failure(StatusCode::BAD_REQUEST, "missing playlist or index", false);
            };
            let playlist = music::ItemId::read(playlist);
            match sources
                .remove_provider_playlist_track_at(&playlist, index)
                .await
            {
                Ok(true) => Ok(()),
                Ok(false) => Err(("unsupported", StatusCode::NOT_FOUND)),
                Err(error) => {
                    log::warn!("server: cannot remove from a provider playlist: {error:#}");
                    Err(("cannot_remove_from_playlist", StatusCode::BAD_GATEWAY))
                }
            }
        }
        "move_playlist_track" => {
            let (Some(playlist), Some(from), Some(to)) =
                (action.playlist_id.as_deref(), action.from, action.to)
            else {
                return failure(
                    StatusCode::BAD_REQUEST,
                    "missing playlist or position",
                    false,
                );
            };
            let playlist = music::ItemId::read(playlist);
            match sources
                .move_provider_playlist_track(&playlist, from, to)
                .await
            {
                Ok(true) => Ok(()),
                Ok(false) => Err(("unsupported", StatusCode::NOT_FOUND)),
                Err(error) => {
                    log::warn!("server: cannot reorder a provider playlist: {error:#}");
                    Err(("cannot_reorder_playlist", StatusCode::BAD_GATEWAY))
                }
            }
        }
        "set_playlist_public" => {
            let (Some(playlist), Some(public)) = (action.playlist_id.as_deref(), action.public)
            else {
                return failure(
                    StatusCode::BAD_REQUEST,
                    "missing playlist or visibility",
                    false,
                );
            };
            let playlist = music::ItemId::read(playlist);
            match sources
                .set_provider_playlist_public(&playlist, public)
                .await
            {
                Ok(true) => Ok(()),
                Ok(false) => Err(("unsupported", StatusCode::NOT_FOUND)),
                Err(error) => {
                    log::warn!("server: cannot change playlist visibility: {error:#}");
                    Err(("cannot_update_visibility", StatusCode::BAD_GATEWAY))
                }
            }
        }
        "set_track_saved" | "set_album_saved" | "set_artist_saved" => {
            let (Some(id), Some(saved)) = (action.id.as_deref(), action.saved) else {
                return failure(StatusCode::BAD_REQUEST, "missing item or state", false);
            };
            let done = match action.kind.as_str() {
                "set_track_saved" => {
                    sources
                        .set_provider_track_saved(&TrackId::from(id), saved)
                        .await
                }
                "set_album_saved" => {
                    sources
                        .set_provider_album_saved(&music::ItemId::read(id), saved)
                        .await
                }
                _ => {
                    sources
                        .set_provider_artist_saved(&music::ItemId::read(id), saved)
                        .await
                }
            };
            match done {
                Ok(true) => Ok(()),
                Ok(false) => Err(("unsupported", StatusCode::NOT_FOUND)),
                Err(error) => {
                    log::warn!("server: cannot save on provider: {error:#}");
                    Err(("cannot_save", StatusCode::BAD_GATEWAY))
                }
            }
        }
        "create_folder" => {
            let name = action.name.unwrap_or_default();
            if name.trim().is_empty() {
                Err(("invalid_folder", StatusCode::BAD_REQUEST))
            } else {
                let parent = action.parent_id.as_deref().map(music::ItemId::read);
                match sources
                    .create_provider_folder(name.trim(), parent.as_ref())
                    .await
                {
                    Ok(Some(id)) => {
                        created_folder = Some(id.to_string());
                        Ok(())
                    }
                    Ok(None) => Err(("unsupported", StatusCode::NOT_FOUND)),
                    Err(error) => {
                        log::warn!("server: cannot create a provider folder: {error:#}");
                        Err(("cannot_create_folder", StatusCode::BAD_GATEWAY))
                    }
                }
            }
        }
        "rename_folder" => {
            let (Some(id), Some(name)) = (action.folder_id.as_deref(), action.name) else {
                return failure(StatusCode::BAD_REQUEST, "missing folder or name", false);
            };
            if name.trim().is_empty() {
                Err(("invalid_folder", StatusCode::BAD_REQUEST))
            } else {
                let folder = music::ItemId::read(id);
                match sources.rename_provider_folder(&folder, name.trim()).await {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(("unsupported", StatusCode::NOT_FOUND)),
                    Err(error) => {
                        log::warn!("server: cannot rename a provider folder: {error:#}");
                        Err(("cannot_rename_folder", StatusCode::BAD_GATEWAY))
                    }
                }
            }
        }
        "delete_folder" => {
            let Some(id) = action.folder_id.as_deref() else {
                return failure(StatusCode::BAD_REQUEST, "missing folder", false);
            };
            let folder = music::ItemId::read(id);
            match sources.delete_provider_folder(&folder).await {
                Ok(true) => Ok(()),
                Ok(false) => Err(("unsupported", StatusCode::NOT_FOUND)),
                Err(error) => {
                    log::warn!("server: cannot delete a provider folder: {error:#}");
                    Err(("cannot_delete_folder", StatusCode::BAD_GATEWAY))
                }
            }
        }
        "move_to_folder" => {
            let (Some(entry_id), Some(kind)) =
                (action.entry_id.as_deref(), action.entry_kind.as_deref())
            else {
                return failure(StatusCode::BAD_REQUEST, "missing folder entry", false);
            };
            let entry = match kind {
                "playlist" => music::Filed::Playlist(music::ItemId::read(entry_id)),
                "folder" => music::Filed::Folder(music::ItemId::read(entry_id)),
                _ => {
                    return failure(StatusCode::BAD_REQUEST, "invalid folder entry", false);
                }
            };
            let folder = action.folder_id.as_deref().map(music::ItemId::read);
            match sources
                .move_provider_entry_to_folder(&entry, folder.as_ref())
                .await
            {
                Ok(true) => Ok(()),
                Ok(false) => Err(("unsupported", StatusCode::NOT_FOUND)),
                Err(error) => {
                    log::warn!("server: cannot move a playlist folder entry: {error:#}");
                    Err(("cannot_move_folder_entry", StatusCode::BAD_GATEWAY))
                }
            }
        }
        _ => Err(("invalid_provider_action", StatusCode::BAD_REQUEST)),
    };
    if let Err((message, status)) = outcome {
        return failure(status, message, false);
    }
    let library = lock_library(config);
    match library_json(config, &library) {
        Ok(mut value) => {
            if let Some(created) = created {
                value["created_playlist"] = json!(created);
            }
            if let Some(created) = created_folder {
                value["created_folder"] = json!(created);
            }
            json_response(StatusCode::OK, &value, false)
        }
        Err(error) => {
            log::warn!("server: cannot build the library: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot list the library",
                false,
            )
        }
    }
}

fn new_station_id() -> String {
    let mut bytes = [0u8; 8];
    let _ = SystemRandom::new().fill(&mut bytes);
    format!("{:016x}", u64::from_le_bytes(bytes))
}

fn station_from_parts(
    id: String,
    name: Option<String>,
    address: Option<String>,
    homepage: Option<String>,
    cover: Option<String>,
) -> std::result::Result<music::RadioStation, &'static str> {
    let address = address.unwrap_or_default().trim().to_owned();
    let name = name.unwrap_or_default().trim().to_owned();
    if address.is_empty() || (!address.starts_with("http://") && !address.starts_with("https://")) {
        return Err("invalid_station_address");
    }
    if name.is_empty() {
        return Err("station_name_missing");
    }
    let optional = |value: Option<String>| {
        value
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    Ok(music::RadioStation {
        id,
        name,
        address,
        homepage: optional(homepage),
        cover: optional(cover),
        server_cover: None,
    })
}

fn radio_stations_json(config: &Config, stations: &[music::RadioStation]) -> Vec<Value> {
    let expires = now_unix().saturating_add(config.ttl.as_secs());
    stations
        .iter()
        .filter_map(|station| {
            let track = station.track();
            Some(json!({
                "id": station.id,
                "name": station.name,
                "address": station.address,
                "homepage": station.homepage,
                "cover": signed_cover(config, station.cover.as_deref(), expires),
                "track": track_value(config, &track, expires)?,
            }))
        })
        .collect()
}

fn sync_station_library(config: &Config, session: &Arc<Session>, stations: &[music::RadioStation]) {
    let mut library = lock_library(config);
    library
        .tracks
        .retain(|track| !track.id.as_ref().is_some_and(|id| id.station().is_some()));
    for station in stations {
        library.tracks.push(station.track());
    }
    session.set_library(library.tracks.clone());
}

fn radio_stations_listing(
    headers: &HeaderMap,
    config: &Config,
    _session: &Arc<Session>,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    match config.store.radio_stations() {
        Ok(stations) => json_response(
            StatusCode::OK,
            &json!({"stations": radio_stations_json(config, &stations)}),
            head,
        ),
        Err(error) => {
            log::warn!("server: cannot read radio stations: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot read stations",
                head,
            )
        }
    }
}

async fn radio_action(
    req: Request<Incoming>,
    config: &Config,
    session: &Arc<Session>,
) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let action: RadioAction = match json_body(req, "invalid radio action").await {
        Ok(action) => action,
        Err(response) => return response,
    };
    let mut stations = match config.store.radio_stations() {
        Ok(stations) => stations,
        Err(error) => {
            log::warn!("server: cannot read radio stations: {error:#}");
            return failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot read stations",
                false,
            );
        }
    };
    let outcome: std::result::Result<(), (&'static str, StatusCode)> = match action.kind.as_str() {
        "add" => station_from_parts(
            new_station_id(),
            action.name,
            action.address,
            action.homepage,
            action.cover,
        )
        .map(|station| stations.push(station))
        .map_err(|message| (message, StatusCode::BAD_REQUEST)),
        "edit" => {
            let Some(id) = action.id.as_ref() else {
                return failure(StatusCode::BAD_REQUEST, "missing_station", false);
            };
            match station_from_parts(
                id.clone(),
                action.name,
                action.address,
                action.homepage,
                action.cover,
            ) {
                Ok(station) => {
                    if let Some(kept) = stations.iter_mut().find(|known| known.id == station.id) {
                        *kept = station;
                        Ok(())
                    } else {
                        Err(("station_not_found", StatusCode::NOT_FOUND))
                    }
                }
                Err(message) => Err((message, StatusCode::BAD_REQUEST)),
            }
        }
        "remove" => {
            let Some(id) = action.id.as_ref() else {
                return failure(StatusCode::BAD_REQUEST, "missing_station", false);
            };
            let before = stations.len();
            stations.retain(|station| station.id != *id);
            if stations.len() == before {
                Err(("station_not_found", StatusCode::NOT_FOUND))
            } else {
                Ok(())
            }
        }
        "import" => {
            let drafts = music::stations::read_list(action.text.as_deref().unwrap_or_default());
            if drafts.is_empty() {
                Err(("no_stations_found", StatusCode::BAD_REQUEST))
            } else {
                for draft in drafts {
                    match station_from_parts(
                        new_station_id(),
                        Some(draft.name),
                        Some(draft.address),
                        draft.homepage,
                        draft.cover,
                    ) {
                        Ok(station) => stations.push(station),
                        Err(message) => {
                            log::warn!("server: skipping an invalid imported station: {message}");
                        }
                    }
                }
                Ok(())
            }
        }
        "move" => {
            let (Some(from), Some(to)) = (action.from, action.to) else {
                return failure(StatusCode::BAD_REQUEST, "missing_station_position", false);
            };
            if from >= stations.len() || to >= stations.len() {
                Err(("station_not_found", StatusCode::NOT_FOUND))
            } else {
                let moved = stations.remove(from);
                stations.insert(to, moved);
                Ok(())
            }
        }
        _ => Err(("invalid_radio_action", StatusCode::BAD_REQUEST)),
    };
    if let Err((message, status)) = outcome {
        return failure(status, message, false);
    }
    if let Err(error) = config.store.set_radio_stations(&stations) {
        log::warn!("server: cannot save radio stations: {error:#}");
        return failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "cannot save stations",
            false,
        );
    }
    sync_station_library(config, session, &stations);
    let fresh = config.store.radio_stations().unwrap_or(stations);
    json_response(
        StatusCode::OK,
        &json!({"stations": radio_stations_json(config, &fresh)}),
        false,
    )
}

fn radio_export(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let stations = match config.store.radio_stations() {
        Ok(stations) => stations,
        Err(error) => {
            log::warn!("server: cannot read radio stations: {error:#}");
            return failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot read stations",
                head,
            );
        }
    };
    let format = query_value(query, "format").unwrap_or_else(|| "m3u".to_owned());
    let pls = format.eq_ignore_ascii_case("pls");
    let (text, content_type, extension) = match pls {
        true => (
            music::stations::write_pls(&stations),
            "audio/x-scpls",
            "pls",
        ),
        false => (
            music::stations::write_list(&stations),
            "audio/x-mpegurl",
            "m3u",
        ),
    };
    let mut res = Response::new(full_bytes(text, head));
    *res.status_mut() = StatusCode::OK;
    let out = res.headers_mut();
    out.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(value) = HeaderValue::from_str(&format!(
        "attachment; filename=\"sonora-stations.{extension}\""
    )) {
        out.insert(header::CONTENT_DISPOSITION, value);
    }
    res
}

fn collection_seed_tracks(config: &Config, seed: &str, id: &music::ItemId) -> Vec<Track> {
    let library = lock_library(config);
    match seed {
        "album" => library
            .tracks
            .iter()
            .filter(|track| track.album_id.as_ref() == Some(id))
            .cloned()
            .collect(),
        "artist" => library
            .tracks
            .iter()
            .filter(|track| {
                track
                    .artist_refs
                    .iter()
                    .any(|artist| artist.id.as_ref() == Some(id))
            })
            .cloned()
            .collect(),
        "playlist" => {
            let Some(playlist) = config.store.playlists().ok().and_then(|playlists| {
                playlists
                    .into_iter()
                    .find(|playlist| playlist.id == id.as_str())
            }) else {
                return Vec::new();
            };
            let wanted: std::collections::HashSet<&str> =
                playlist.track_ids.iter().map(String::as_str).collect();
            library
                .tracks
                .iter()
                .filter(|track| {
                    track
                        .id
                        .as_ref()
                        .is_some_and(|id| wanted.contains(id.to_string().as_str()))
                })
                .cloned()
                .collect()
        }
        _ => Vec::new(),
    }
}

fn library_similar_tracks(
    config: &Config,
    seeds: &[Track],
    exclude: Option<&TrackId>,
) -> Vec<Track> {
    let library = lock_library(config);
    let albums: std::collections::HashSet<&str> = seeds
        .iter()
        .map(|seed| seed.album.as_ref())
        .filter(|album| !album.is_empty())
        .collect();
    let artists: std::collections::HashSet<&music::ItemId> = seeds
        .iter()
        .flat_map(|seed| {
            seed.artist_refs
                .iter()
                .filter_map(|artist| artist.id.as_ref())
        })
        .collect();
    let genres: std::collections::HashSet<&str> = seeds
        .iter()
        .flat_map(|seed| seed.genres.iter().map(String::as_str))
        .collect();
    library
        .tracks
        .iter()
        .filter(|track| {
            track.playable
                && track.id.is_some()
                && track.id.as_ref() != exclude
                && ((!track.album.is_empty() && albums.contains(track.album.as_ref()))
                    || track
                        .artist_refs
                        .iter()
                        .any(|artist| artist.id.as_ref().is_some_and(|id| artists.contains(id)))
                    || track
                        .genres
                        .iter()
                        .any(|genre| genres.contains(genre.as_str())))
        })
        .take(25)
        .cloned()
        .collect()
}

/// Builds a track, album, artist or playlist radio and returns the first tracks as signed links.
async fn radio_station(
    headers: &HeaderMap,
    query: Option<&str>,
    config: &Config,
    session: &Arc<Session>,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let Some(seed_name) = query_value(query, "seed") else {
        return failure(StatusCode::BAD_REQUEST, "missing seed", head);
    };
    let Some(item) = query_value(query, "item") else {
        return failure(StatusCode::BAD_REQUEST, "missing item", head);
    };
    let sources = config.sources.as_ref();
    let mut tracks: Vec<Track> = Vec::new();
    match seed_name.as_str() {
        "track" => {
            let track_id = TrackId::from(item.as_str());
            if let Some(sources) = sources {
                match sources.similar_for(&track_id).await {
                    Ok(found) => tracks = found,
                    Err(error) => log::warn!("server: cannot build track radio: {error:#}"),
                }
            }
            if tracks.is_empty() {
                let seed = {
                    let library = lock_library(config);
                    library
                        .tracks
                        .iter()
                        .find(|track| track.id.as_ref() == Some(&track_id))
                        .cloned()
                };
                if let Some(seed) = seed {
                    tracks = library_similar_tracks(config, &[seed], Some(&track_id));
                }
            }
            tracks.retain(|track| track.id.as_ref() != Some(&track_id));
        }
        "album" | "playlist" | "artist" => {
            let seed = match seed_name.as_str() {
                "album" => music::RadioSeed::Album,
                "playlist" => music::RadioSeed::Playlist,
                _ => music::RadioSeed::Artist,
            };
            let item_id = music::ItemId::read(item.as_str());
            if let Some(sources) = sources {
                match sources.radio_for(seed, &item_id).await {
                    Ok(found) => tracks = found,
                    Err(error) => log::warn!("server: cannot build collection radio: {error:#}"),
                }
            }
            if tracks.is_empty() {
                let seeds = collection_seed_tracks(config, &seed_name, &item_id);
                if let Some(sources) = sources {
                    for seed_track in seeds.iter().filter(|track| track.playable).take(3) {
                        let Some(id) = seed_track.id.as_ref() else {
                            continue;
                        };
                        if id.provider().is_none() {
                            continue;
                        }
                        if let Ok(found) = sources.similar_for(id).await {
                            tracks.extend(found);
                        }
                    }
                }
                if tracks.is_empty() && !seeds.is_empty() {
                    tracks = library_similar_tracks(config, &seeds, None);
                }
            }
        }
        _ => return failure(StatusCode::BAD_REQUEST, "invalid seed", head),
    }
    let mut seen = std::collections::HashSet::new();
    tracks.retain(|track| {
        track.playable && track.id.as_ref().is_some_and(|id| seen.insert(id.clone()))
    });
    tracks.truncate(50);
    remember_tracks(config, session, &tracks);
    let expires = now_unix().saturating_add(config.ttl.as_secs());
    json_response(
        StatusCode::OK,
        &json!({"tracks": tracks_json(config, &tracks, expires)}),
        head,
    )
}

fn target_exists(config: &Config, target: store::PinKind, id: &str) -> bool {
    match target {
        store::PinKind::Track => track_exists(config, id),
        store::PinKind::Album => {
            let library = lock_library(config);
            library
                .albums
                .iter()
                .any(|album| album.id.to_string() == id)
        }
        store::PinKind::Artist => {
            let library = lock_library(config);
            library
                .artists
                .iter()
                .any(|artist| artist.id.to_string() == id)
        }
        store::PinKind::Playlist => config
            .store
            .playlists()
            .is_ok_and(|playlists| playlists.iter().any(|playlist| playlist.id == id)),
    }
}

fn track_exists(config: &Config, id: &str) -> bool {
    let library = lock_library(config);
    library
        .tracks
        .iter()
        .any(|track| track.id.as_ref().is_some_and(|track_id| track_id == id))
}

/// Every provider track the library carries: the legacy Subsonic list plus connected sources.
fn provider_tracks(config: &Config) -> Vec<Track> {
    let mut tracks = config.provider_tracks.clone();
    if let Some(registry) = config.sources.as_ref() {
        tracks.extend(registry.tracks());
    }
    tracks
}

/// Re-scans the local folder and all provider tracks, replaces the library and answers its JSON.
async fn rescan_library(config: &Config, session: &Arc<Session>) -> anyhow::Result<Value> {
    let root = config.root_path();
    let covers = config.covers.clone();
    let providers = provider_tracks(config);
    let scanned = tokio::task::spawn_blocking(move || library::scan(&root, &covers, &providers))
        .await
        .context("the library scan task failed")??;
    session.set_library(scanned.tracks.clone());
    let mut stored = lock_library(config);
    *stored = scanned;
    library_json(config, &stored)
}

/// Re-scans the library folder, replaces the session's library and answers the fresh library.
async fn refresh(
    req: Request<Incoming>,
    config: &Config,
    session: &Arc<Session>,
) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    match rescan_library(config, session).await {
        Ok(value) => json_response(StatusCode::OK, &value, false),
        Err(error) => {
            log::warn!("server: cannot rescan the library: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot list the library",
                false,
            )
        }
    }
}

async fn storage_listing(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let root = config.root_path();
    let root_text = root.display().to_string();
    let covers = config.covers.clone();
    let state = config.store.path().to_path_buf();
    let state_text = state.display().to_string();
    let local_tracks = lock_library(config)
        .tracks
        .iter()
        .filter(|track| track.id.as_ref().is_some_and(music::TrackId::is_local))
        .count();
    let sizes = tokio::task::spawn_blocking(move || {
        let directory_size = |dir: &Path| -> u64 {
            let mut total = 0u64;
            let mut stack = vec![dir.to_path_buf()];
            while let Some(next) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&next) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if let Ok(meta) = entry.metadata() {
                        total = total.saturating_add(meta.len());
                    }
                }
            }
            total
        };
        let covers_bytes = directory_size(&covers);
        let mut state_bytes = 0u64;
        for suffix in ["", "-wal", "-shm"] {
            let path = PathBuf::from(format!("{}{suffix}", state.display()));
            if let Ok(meta) = std::fs::metadata(path) {
                state_bytes = state_bytes.saturating_add(meta.len());
            }
        }
        (covers_bytes, state_bytes, directory_size(&root))
    })
    .await
    .unwrap_or((0, 0, 0));
    json_response(
        StatusCode::OK,
        &json!({
            "root": root_text,
            "local_tracks": local_tracks,
            "library_bytes": sizes.2,
            "covers_bytes": sizes.0,
            "state_path": state_text,
            "state_bytes": sizes.1,
        }),
        head,
    )
}

fn read_playback_settings(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    match config.store.playback_settings() {
        Ok(settings) => json_response(
            StatusCode::OK,
            &serde_json::to_value(settings).unwrap_or(Value::Null),
            head,
        ),
        Err(error) => {
            log::warn!("server: cannot read playback settings: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot read playback settings",
                head,
            )
        }
    }
}

async fn update_playback_settings(req: Request<Incoming>, config: &Config) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let wanted: store::PlaybackSettings = match json_body(req, "invalid playback settings").await {
        Ok(wanted) => wanted,
        Err(response) => return response,
    };
    match config.store.set_playback_settings(wanted) {
        Ok(settings) => json_response(
            StatusCode::OK,
            &serde_json::to_value(settings).unwrap_or(Value::Null),
            false,
        ),
        Err(error) => {
            log::warn!("server: cannot save playback settings: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot save playback settings",
                false,
            )
        }
    }
}

fn read_desktop_settings(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    match config.store.desktop_settings() {
        Ok(settings) => json_response(
            StatusCode::OK,
            &serde_json::to_value(settings).unwrap_or(Value::Null),
            head,
        ),
        Err(error) => {
            log::warn!("server: cannot read desktop settings: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot read desktop settings",
                head,
            )
        }
    }
}

async fn update_desktop_settings(req: Request<Incoming>, config: &Config) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let wanted: store::DesktopSettings = match json_body(req, "invalid desktop settings").await {
        Ok(wanted) => wanted,
        Err(response) => return response,
    };
    match config.store.set_desktop_settings(wanted) {
        Ok(settings) => json_response(
            StatusCode::OK,
            &serde_json::to_value(settings).unwrap_or(Value::Null),
            false,
        ),
        Err(error) => {
            log::warn!("server: cannot save desktop settings: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot save desktop settings",
                false,
            )
        }
    }
}

fn connect_devices(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    json_response(StatusCode::OK, &provider_devices::devices_json(), head)
}

async fn transfer_device(
    req: Request<Incoming>,
    config: &Config,
    session: &Arc<Session>,
) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let wanted: provider_devices::Transfer = match json_body(req, "invalid device transfer").await {
        Ok(wanted) => wanted,
        Err(response) => return response,
    };
    match provider_devices::transfer(&wanted, config, session) {
        Ok(()) => json_response(StatusCode::OK, &provider_devices::devices_json(), false),
        Err(error) => failure(StatusCode::BAD_REQUEST, &error, false),
    }
}

fn read_equalizer(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    match config.store.equalizer() {
        Ok(settings) => json_response(
            StatusCode::OK,
            &serde_json::to_value(settings).unwrap_or(Value::Null),
            head,
        ),
        Err(error) => {
            log::warn!("server: cannot read the equalizer: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot read equalizer",
                head,
            )
        }
    }
}

async fn update_equalizer(req: Request<Incoming>, config: &Config) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let wanted: store::EqualizerSettings = match json_body(req, "invalid equalizer").await {
        Ok(wanted) => wanted,
        Err(response) => return response,
    };
    match config.store.set_equalizer(wanted) {
        Ok(settings) => {
            apply_equalizer(config, &settings);
            json_response(
                StatusCode::OK,
                &serde_json::to_value(settings).unwrap_or(Value::Null),
                false,
            )
        }
        Err(error) => {
            log::warn!("server: cannot save the equalizer: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot save equalizer",
                false,
            )
        }
    }
}

fn scrobble_listing(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    json_response(
        StatusCode::OK,
        &json!({"services": scrobbling::accounts_json()}),
        head,
    )
}

#[derive(Deserialize)]
struct ScrobbleRequest {
    action: String,
    service: String,
    #[serde(default)]
    fields: Value,
}

async fn scrobble_action(req: Request<Incoming>, config: &Config) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let body: ScrobbleRequest = match json_body(req, "invalid scrobble action").await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(service) = scrobbling::find(&body.service) else {
        return failure(StatusCode::NOT_FOUND, "unknown scrobble service", false);
    };
    match body.action.as_str() {
        "connect" => {
            let secret = scrobbling::secret_for(service.link(), &body.fields);
            match service.connect(secret).await {
                Ok(account) => {
                    if let Err(error) = scrobble::store(service.id(), &account) {
                        log::warn!("server: cannot store scrobble account: {error:#}");
                        return failure(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "cannot store scrobble account",
                            false,
                        );
                    }
                }
                Err(error) => {
                    log::warn!("server: cannot link {}: {error:#}", service.id());
                    return failure(
                        StatusCode::BAD_GATEWAY,
                        "cannot link scrobble service",
                        false,
                    );
                }
            }
        }
        "disconnect" => scrobble::forget(service.id()),
        _ => return failure(StatusCode::BAD_REQUEST, "invalid scrobble action", false),
    }
    json_response(
        StatusCode::OK,
        &json!({"services": scrobbling::accounts_json()}),
        false,
    )
}

#[derive(Deserialize)]
struct SourceRequest {
    source: String,
    action: String,
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    server: Option<String>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<String>,
}

/// Runs a source sign-in, guest session or disconnect from the web UI and rescans the library.
async fn source_action(
    req: Request<Incoming>,
    config: &Config,
    session: &Arc<Session>,
) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let body: SourceRequest = match json_body(req, "invalid source action").await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(sources) = config.sources.as_ref() else {
        return failure(StatusCode::NOT_FOUND, "no source to manage", false);
    };
    let action = match body.action.as_str() {
        "guest" => sources::SourceAction::Guest,
        "disconnect" => sources::SourceAction::Disconnect,
        "secret" => sources::SourceAction::Secret {
            secret: body.secret.unwrap_or_default(),
        },
        "credentials" => sources::SourceAction::Credentials {
            server: body.server.unwrap_or_default(),
            username: body.username.unwrap_or_default(),
            password: body.password.unwrap_or_default(),
        },
        "default" => sources::SourceAction::Default,
        _ => return failure(StatusCode::BAD_REQUEST, "invalid source action", false),
    };
    let status = match sources.act(&body.source, action).await {
        Ok(status) => status,
        Err(error) => {
            log::warn!("server: cannot change source {}: {error:#}", body.source);
            return failure(StatusCode::BAD_GATEWAY, "cannot update source", false);
        }
    };
    match rescan_library(config, session).await {
        Ok(mut value) => {
            value["source_status"] = serde_json::to_value(status).unwrap_or(Value::Null);
            json_response(StatusCode::OK, &value, false)
        }
        Err(error) => {
            log::warn!("server: cannot rescan after changing a source: {error:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot list the library",
                false,
            )
        }
    }
}

/// Lists the sources beside the local folder, for clients that do not load the whole library.
fn sources_listing(headers: &HeaderMap, config: &Config, head: bool) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    let library = lock_library(config);
    json_response(
        StatusCode::OK,
        &json!({"sources": sources_json(config, &library)}),
        head,
    )
}

fn lock_library(config: &Config) -> std::sync::MutexGuard<'_, library::Library> {
    config
        .library
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The whole library JSON a client renders from, with every link signed fresh.
fn library_json(config: &Config, library: &library::Library) -> anyhow::Result<Value> {
    let expires = now_unix().saturating_add(config.ttl.as_secs());
    let listed: Vec<Track> = library
        .tracks
        .iter()
        .filter(|track| !track.id.as_ref().is_some_and(|id| id.station().is_some()))
        .cloned()
        .collect();
    let tracks = tracks_json(config, &listed, expires);
    let albums: Vec<Value> = library
        .albums
        .iter()
        .map(|album| {
            let artist_ids: Vec<String> = album
                .artist_refs
                .iter()
                .filter_map(|artist| artist.id.as_ref().map(ToString::to_string))
                .collect();
            json!({
                "id": album.id.to_string(),
                "title": album.name,
                "artists": album.artists,
                "artist_ids": artist_ids,
                "cover": signed_cover(config, album.cover.as_deref(), expires),
                "year": album.year,
                "release_date": album.release_date.map(|date| date.to_string()),
                "track_count": album.track_count,
                "saved": config.sources.as_ref().is_some_and(|sources| sources.album_saved(&album.id)),
            })
        })
        .collect();
    let artists: Vec<Value> = library
        .artists
        .iter()
        .map(|artist| {
            json!({
                "id": artist.id.to_string(),
                "name": artist.name,
                "cover": signed_cover(config, artist.cover.as_deref(), expires),
                "followed": config.sources.as_ref().is_some_and(|sources| sources.artist_followed(&artist.id)),
            })
        })
        .collect();
    let pins = config.store.pins()?;
    let history: Vec<Value> = config
        .store
        .history()?
        .into_iter()
        .map(|entry| {
            let track = library.tracks.iter().find(|track| {
                track
                    .id
                    .as_ref()
                    .is_some_and(|id| id.to_string() == entry.id)
            });
            let cover = track.and_then(|track| track.cover.as_deref());
            json!({
                "id": entry.id,
                "title": entry.title,
                "artists": entry.artists,
                "album": entry.album,
                "duration_ms": entry.duration_ms,
                "playable": entry.playable,
                "played_at": entry.played_at,
                "cover": signed_cover(config, cover, expires),
            })
        })
        .collect();
    let mut playlists: Vec<Value> = config
        .store
        .playlists()?
        .into_iter()
        .map(|playlist| {
            let cover = playlist.track_ids.iter().find_map(|id| {
                library
                    .tracks
                    .iter()
                    .find(|track| {
                        track
                            .id
                            .as_ref()
                            .is_some_and(|track_id| track_id.to_string() == *id)
                    })
                    .and_then(|track| track.cover.as_deref())
            });
            json!({
                "id": playlist.id,
                "name": playlist.name,
                "track_ids": playlist.track_ids,
                "cover": signed_cover(config, cover, expires),
                "source": "local",
            })
        })
        .collect();
    if let Some(registry) = config.sources.as_ref() {
        for playlist in registry.playlists() {
            let cover = playlist.cover.clone().or_else(|| {
                playlist.track_ids.iter().find_map(|id| {
                    library
                        .tracks
                        .iter()
                        .find(|track| {
                            track
                                .id
                                .as_ref()
                                .is_some_and(|track_id| track_id.to_string() == *id)
                        })
                        .and_then(|track| track.cover.as_deref())
                        .map(str::to_owned)
                })
            });
            playlists.push(json!({
                "id": playlist.id,
                "name": playlist.name,
                "track_ids": playlist.track_ids,
                "cover": signed_cover(config, cover.as_deref(), expires),
                "source": playlist.source,
                "owned": playlist.owned,
                "public": playlist.public,
                "editable": playlist.owned && registry.offers_playlist_edits(),
            }));
        }
    }
    Ok(json!({
        "tracks": tracks,
        "albums": albums,
        "artists": artists,
        "pins": pins,
        "history": history,
        "playlists": playlists,
        "local_root": config.root_path().display().to_string(),
        "sources": sources_json(config, library),
        "account": account_value(config, expires),
        "features": feature_flags(config),
    }))
}

fn feature_flags(config: &Config) -> Value {
    match config.sources.as_ref() {
        Some(sources) => json!({
            "editors_picks": sources.offers_editors_picks(),
            "new_releases": sources.offers_new_releases(),
            "account_page": sources.offers_account_pages(),
            "playlist_edits": sources.offers_playlist_edits(),
            "saves": sources.offers_saves(),
            "folders": sources.offers_folders(),
            "folder_edits": sources.offers_folder_edits(),
            "search": sources.offers_search(),
        }),
        None => json!({
            "editors_picks": false,
            "new_releases": false,
            "account_page": false,
            "playlist_edits": false,
            "saves": false,
            "folders": false,
            "folder_edits": false,
            "search": false,
        }),
    }
}

fn account_value(config: &Config, expires: u64) -> Value {
    let Some(sources) = config.sources.as_ref() else {
        return Value::Null;
    };
    let Some(account) = sources.account() else {
        return Value::Null;
    };
    json!({
        "id": account.id,
        "name": account.display_name,
        "avatar": signed_cover(config, account.avatar.as_deref(), expires),
        "page": sources.offers_account_pages(),
    })
}

/// The local source first, then every connected provider the source registry watches.
fn sources_json(config: &Config, library: &library::Library) -> Vec<Value> {
    let local_tracks = library
        .tracks
        .iter()
        .filter(|track| track.id.as_ref().is_some_and(|id| id.local().is_some()))
        .count();
    let mut sources = vec![json!({
        "id": "local",
        "connected": true,
        "guest": false,
        "account": null,
        "tracks": local_tracks,
        "detail": config.root_path().display().to_string(),
    })];
    if let Some(registry) = config.sources.as_ref() {
        sources.extend(
            registry
                .statuses()
                .into_iter()
                .map(|status| serde_json::to_value(status).unwrap_or(Value::Null)),
        );
    }
    sources
}

/// The tracks JSON: ids in `TrackId` form with freshly signed stream and cover links.
fn tracks_json(config: &Config, tracks: &[Track], expires: u64) -> Vec<Value> {
    tracks
        .iter()
        .filter_map(|track| track_value(config, track, expires))
        .collect()
}

fn track_value(config: &Config, track: &Track, expires: u64) -> Option<Value> {
    let id = track.id.as_ref()?;
    let mime = match id.local() {
        Some(path) => {
            let rel = path.to_string_lossy();
            audio_mime(&rel).unwrap_or("application/octet-stream")
        }
        None if id.station().is_some() => "audio/mpeg",
        None => "application/octet-stream",
    };
    let token = sign::sign(&config.secret, &id.to_string(), expires);
    let scoped_capture = config
        .sources
        .as_ref()
        .is_some_and(|sources| sources.has_capture(id));
    let base = match id.local().is_some() || id.station().is_some() {
        true => "/stream",
        false if scoped_capture => "/pcm",
        false if config.streams.is_some() => "/stream",
        false if config.capture.is_some() => "/pcm",
        false => "/stream",
    };
    let artist_ids: Vec<String> = track
        .artist_refs
        .iter()
        .filter_map(|artist| artist.id.as_ref().map(ToString::to_string))
        .collect();
    let duration_ms = u64::try_from(track.duration.as_millis()).unwrap_or(u64::MAX);
    Some(json!({
        "id": serde_json::to_value(id).unwrap_or(Value::Null),
        "title": track.name,
        "artists": track.artists.to_string(),
        "artist_ids": artist_ids,
        "album": track.album.to_string(),
        "album_artist": track.album_artist.to_string(),
        "album_id": track.album_id.as_ref().map(ToString::to_string),
        "track_number": track.track_number,
        "disc_number": track.disc_number,
        "year": track.release_date.map(|date| date.year()),
        "release_date": track.release_date.map(|date| date.to_string()),
        "genres": track.genres,
        "duration_ms": duration_ms,
        "playable": track.playable,
        "mime": mime,
        "liked": config.sources.as_ref().is_some_and(|sources| sources.track_liked(id)),
        "cover": signed_cover(config, track.cover.as_deref(), expires),
        "stream": format!("{base}/{token}"),
        "expires": expires,
    }))
}

/// Signs a cover reference the page can put in an `<img>` without an authorization header.
fn signed_cover(config: &Config, cover: Option<&str>, expires: u64) -> Option<String> {
    let cover = cover.map(str::trim).filter(|cover| !cover.is_empty())?;
    let token = sign::sign(&config.secret, cover, expires);
    Some(format!("/cover/{token}"))
}

/// Answers the whole playback state a client renders before subscribing to changes.
fn state(
    headers: &HeaderMap,
    config: &Config,
    session: &Arc<Session>,
    head: bool,
) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", head);
    }
    json_response(
        StatusCode::OK,
        &envelope_value(config, session, &session.snapshot()),
        head,
    )
}

/// Applies one intent from a client and answers the resulting snapshot.
async fn intents(
    req: Request<Incoming>,
    config: &Config,
    session: &Arc<Session>,
) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let client = client_id(req.headers());
    let intent: Intent = match json_body(req, "invalid intent").await {
        Ok(intent) => intent,
        Err(response) => return response,
    };
    let takes_playback = matches!(
        &intent,
        Intent::Play { .. }
            | Intent::PlayCollection { .. }
            | Intent::Resume
            | Intent::Next
            | Intent::Previous
            | Intent::Select { .. }
    );
    let previous_owner = takes_playback.then(|| replace_owner(&config.owner, client));
    let before = session.snapshot();
    match session.apply(intent) {
        Ok(snapshot) => {
            let before_id = before.current.as_ref().and_then(|entry| entry.id.as_ref());
            let after_id = snapshot
                .current
                .as_ref()
                .and_then(|entry| entry.id.as_ref());
            if after_id.is_some()
                && (after_id != before_id || snapshot.generation != before.generation)
                && let Some(entry) = snapshot.current.as_ref()
                && let Err(error) = config.store.record_play(entry)
            {
                log::warn!("server: cannot record a recent play: {error:#}");
            }
            json_response(
                StatusCode::OK,
                &envelope_value(config, session, &snapshot),
                false,
            )
        }
        Err(error) => {
            if let Some(previous) = previous_owner {
                replace_owner(&config.owner, previous);
            }
            failure(StatusCode::BAD_REQUEST, error.code(), false)
        }
    }
}

/// Records where a client's audio is and that its page is alive, so the session knows not to
/// pause itself for a lost client.
async fn heartbeat(
    req: Request<Incoming>,
    config: &Config,
    session: &Arc<Session>,
) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let beat: Heartbeat = match json_body(req, "invalid heartbeat").await {
        Ok(beat) => beat,
        Err(response) => return response,
    };
    session.heartbeat(beat.position_ms);
    no_content()
}

#[derive(Deserialize)]
struct ClientHello {
    name: String,
    #[serde(default)]
    kind: String,
}

/// Remembers a browser client's name and kind so the "Play on" picker can name it.
async fn register_client(req: Request<Incoming>, config: &Config) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let Some(id) = client_id(req.headers()) else {
        return failure(StatusCode::BAD_REQUEST, "missing client", false);
    };
    let hello: ClientHello = match json_body(req, "invalid client").await {
        Ok(hello) => hello,
        Err(response) => return response,
    };
    config.clients.register(&id, &hello.name, &hello.kind);
    no_content()
}

/// Drops a browser client as soon as its page goes away instead of waiting for its lease.
async fn leave_client(req: Request<Incoming>, config: &Config) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    if let Some(id) = client_id(req.headers()) {
        config.clients.remove(&id);
    }
    no_content()
}

#[derive(Deserialize)]
struct Transfer {
    client: String,
}

/// Moves playback to another connected client, keeping the track and play state.
async fn transfer_client(
    req: Request<Incoming>,
    config: &Config,
    session: &Arc<Session>,
) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let transfer: Transfer = match json_body(req, "invalid transfer").await {
        Ok(transfer) => transfer,
        Err(response) => return response,
    };
    let target = transfer.client.trim();
    if !config.clients.has(target) {
        return failure(StatusCode::BAD_REQUEST, "unknown_client", false);
    }
    let previous = replace_owner(&config.owner, Some(target.to_owned()));
    if previous.as_deref() != Some(target) {
        config.clients.touch(target);
        clients::bump(&config.updates);
    }
    json_response(
        StatusCode::OK,
        &envelope_value(config, session, &session.snapshot()),
        false,
    )
}

#[derive(Deserialize)]
struct SessionAction {
    action: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    member: Option<String>,
}

/// Starts, joins, leaves or edits the Sonora Session this server is in.
async fn sessions_action(
    req: Request<Incoming>,
    config: &Config,
    session: &Arc<Session>,
) -> Response<Body> {
    if !authorized(req.headers(), config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let client = client_id(req.headers());
    let action: SessionAction = match json_body(req, "invalid session action").await {
        Ok(action) => action,
        Err(response) => return response,
    };
    let Some(sessions) = config.sessions.as_ref() else {
        return failure(StatusCode::BAD_REQUEST, "sessions_unavailable", false);
    };
    let outcome = match action.action.as_str() {
        "start" => sessions.start(client),
        "join" => sessions.join(action.code.as_deref().unwrap_or(""), client),
        "leave" => {
            sessions.leave();
            Ok(())
        }
        "kick" => {
            sessions.kick(action.member.as_deref().unwrap_or(""));
            Ok(())
        }
        _ => Err("invalid_action".to_owned()),
    };
    match outcome {
        Ok(()) => json_response(
            StatusCode::OK,
            &envelope_value(config, session, &session.snapshot()),
            false,
        ),
        Err(error) => failure(StatusCode::BAD_REQUEST, &error, false),
    }
}

fn no_content() -> Response<Body> {
    let mut res = Response::new(empty());
    *res.status_mut() = StatusCode::NO_CONTENT;
    res.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
    res
}

/// Streams the current envelope once, then after every core, presence or Sessions change, with a
/// comment line every keep-alive interval so a proxy does not close an idle stream.
fn events(headers: &HeaderMap, config: &Config, session: &Arc<Session>) -> Response<Body> {
    if !authorized(headers, config) {
        return failure(StatusCode::UNAUTHORIZED, "unauthorized", false);
    }
    let owner = config.owner.clone();
    let clients = config.clients.clone();
    let sessions = config.sessions.clone();
    let session = session.clone();
    let updates = config.updates.subscribe();
    let first = Some(envelope_parts(
        &owner,
        &clients,
        sessions.as_ref(),
        &session.snapshot(),
    ));
    let stream = futures::stream::unfold(
        (updates, first, session, owner, clients, sessions),
        move |(mut updates, mut first, session, owner, clients, sessions)| async move {
            if let Some(value) = first.take() {
                return Some((
                    Ok::<_, std::io::Error>(Frame::data(Bytes::from(state_value_frame(&value)))),
                    (updates, first, session, owner, clients, sessions),
                ));
            }
            let wait = tokio::time::sleep(SSE_KEEP_ALIVE);
            tokio::pin!(wait);
            tokio::select! {
                changed = updates.changed() => match changed {
                    Ok(()) => {
                        let snapshot = session.snapshot();
                        let value = envelope_parts(
                            &owner,
                            &clients,
                            sessions.as_ref(),
                            &snapshot,
                        );
                        Some((
                            Ok(Frame::data(Bytes::from(state_value_frame(&value)))),
                            (updates, first, session, owner, clients, sessions),
                        ))
                    }
                    Err(_) => None,
                },
                _ = &mut wait => Some((
                    Ok(Frame::data(Bytes::from_static(b": keep-alive\n\n"))),
                    (updates, first, session, owner, clients, sessions),
                )),
            }
        },
    );
    let mut res = Response::new(StreamBody::new(stream).boxed());
    *res.status_mut() = StatusCode::OK;
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(X_ACCEL_BUFFERING, HeaderValue::from_static("no"));
    res
}

/// Reads a bounded JSON body from `req`, or returns the refusal response to send instead.
async fn json_body<T: serde::de::DeserializeOwned>(
    req: Request<Incoming>,
    what: &str,
) -> Result<T, Response<Body>> {
    let limited = Limited::new(req.into_body(), MAX_BODY_BYTES);
    let bytes = match limited.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => {
            return Err(failure(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request too large",
                false,
            ));
        }
    };
    serde_json::from_slice(&bytes).map_err(|_| failure(StatusCode::BAD_REQUEST, what, false))
}

fn snapshot_value(owner: &Arc<std::sync::Mutex<Option<String>>>, snapshot: &Snapshot) -> Value {
    let mut value = serde_json::to_value(snapshot).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        let owner = owner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        map.insert("owner".to_owned(), owner.map_or(Value::Null, Value::String));
    }
    value
}

fn envelope_value(config: &Config, _session: &Arc<Session>, snapshot: &Snapshot) -> Value {
    envelope_parts(
        &config.owner,
        &config.clients,
        config.sessions.as_ref(),
        snapshot,
    )
}

fn envelope_parts(
    owner: &Arc<std::sync::Mutex<Option<String>>>,
    clients: &Arc<clients::Clients>,
    sessions: Option<&Arc<sessions::Sessions>>,
    snapshot: &Snapshot,
) -> Value {
    let mut value = snapshot_value(owner, snapshot);
    if let Value::Object(map) = &mut value {
        map.insert("clients".to_owned(), json!(clients.list()));
        match sessions {
            Some(sessions) => {
                map.insert("session".to_owned(), sessions.status_value());
                map.insert(
                    "seek".to_owned(),
                    sessions.seek_value().unwrap_or(Value::Null),
                );
            }
            None => {
                map.insert("session".to_owned(), json!({"available": false}));
                map.insert("seek".to_owned(), Value::Null);
            }
        }
    }
    value
}

fn state_value_frame(value: &Value) -> String {
    let seq = value.get("seq").and_then(Value::as_u64).unwrap_or_default();
    let data = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned());
    format!("id: {seq}\nevent: state\ndata: {data}\n\n")
}

/// The browser tab or device that sent one request, kept in memory per page load so duplicate
/// tabs are still different listeners.
fn client_id(headers: &HeaderMap) -> Option<String> {
    let value = headers.get("x-sonora-client")?.to_str().ok()?.trim();
    (!value.is_empty() && value.len() <= 128).then(|| value.to_owned())
}

/// Swaps the client that owns playback and answers who owned it before.
fn replace_owner(
    slot: &Arc<std::sync::Mutex<Option<String>>>,
    owner: Option<String>,
) -> Option<String> {
    let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    std::mem::replace(&mut *guard, owner)
}

/// Serves a signed cover: a local image in the library or cover cache, or a provider cover
/// fetched through this server so the page's own-origin image policy still holds.
async fn cover(token: &str, config: &Config, head: bool) -> Response<Body> {
    let sign::Verified::Valid { rel: target, .. } = sign::verify(&config.secret, token, now_unix())
    else {
        return failure(StatusCode::FORBIDDEN, "cover link invalid or expired", head);
    };
    if let Some(local) = target.strip_prefix("file://") {
        local_cover(local, config, head).await
    } else if target.starts_with("http://") || target.starts_with("https://") {
        remote_cover(&target, head).await
    } else {
        failure(StatusCode::FORBIDDEN, "cover link invalid or expired", head)
    }
}

/// Reads one local picture after making sure it sits inside the library folder or the cover cache.
async fn local_cover(local: &str, config: &Config, head: bool) -> Response<Body> {
    let path = PathBuf::from(local);
    let file = match tokio::fs::canonicalize(&path).await {
        Ok(file) => file,
        Err(_) => return failure(StatusCode::NOT_FOUND, "not found", head),
    };
    let mut allowed = Vec::new();
    if let Ok(root) = tokio::fs::canonicalize(config.root_path()).await {
        allowed.push(root);
    }
    if let Ok(covers) = tokio::fs::canonicalize(&config.covers).await {
        allowed.push(covers);
    }
    if !allowed.iter().any(|root| file.starts_with(root)) {
        return failure(StatusCode::FORBIDDEN, "cover link invalid or expired", head);
    }
    let metadata = match tokio::fs::metadata(&file).await {
        Ok(metadata) => metadata,
        Err(_) => return failure(StatusCode::NOT_FOUND, "not found", head),
    };
    if !metadata.is_file() {
        return failure(StatusCode::NOT_FOUND, "not found", head);
    }
    if metadata.len() > MAX_COVER_BYTES {
        return failure(StatusCode::PAYLOAD_TOO_LARGE, "cover too large", head);
    }
    let Some(mime) = cover_mime(&file) else {
        return failure(StatusCode::NOT_FOUND, "not found", head);
    };
    match tokio::fs::read(&file).await {
        Ok(bytes) => cover_response(Bytes::from(bytes), mime, head),
        Err(_) => failure(StatusCode::NOT_FOUND, "not found", head),
    }
}

/// Fetches a provider cover URL the server itself signed, rejecting redirects and huge bodies.
async fn remote_cover(url: &str, head: bool) -> Response<Body> {
    let client = match reqwest::Client::builder()
        .timeout(COVER_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            log::warn!("server: cannot build the cover client: {error}");
            return failure(StatusCode::BAD_GATEWAY, "cannot load the cover", head);
        }
    };
    let response = match client.get(url).send().await {
        Ok(response) => response,
        Err(error) => {
            log::warn!("server: cannot fetch a provider cover: {error}");
            return failure(StatusCode::BAD_GATEWAY, "cannot load the cover", head);
        }
    };
    if !response.status().is_success() {
        log::warn!(
            "server: a provider cover answered {}",
            response.status().as_u16()
        );
        return failure(StatusCode::BAD_GATEWAY, "cannot load the cover", head);
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_COVER_BYTES)
    {
        return failure(StatusCode::BAD_GATEWAY, "cannot load the cover", head);
    }
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .filter(|value| value.starts_with("image/"))
        .unwrap_or("image/jpeg")
        .to_owned();
    let bytes = match response.bytes().await {
        Ok(bytes) if bytes.len() as u64 <= MAX_COVER_BYTES => bytes,
        Ok(_) => return failure(StatusCode::BAD_GATEWAY, "cannot load the cover", head),
        Err(error) => {
            log::warn!("server: cannot read a provider cover: {error}");
            return failure(StatusCode::BAD_GATEWAY, "cannot load the cover", head);
        }
    };
    cover_response(bytes, &content_type, head)
}

/// Builds a cover answer with its MIME type, length and private cache policy.
fn cover_response(bytes: Bytes, content_type: &str, head: bool) -> Response<Body> {
    let length = bytes.len().to_string();
    let mut response = Response::new(full_bytes(bytes, head));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&length).expect("a length is a header value"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    response
}

/// The MIME type of a local cover file, or `None` for anything the page should not load as one.
fn cover_mime(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "avif" => Some("image/avif"),
        _ => None,
    }
}

/// Serves a signed track link with byte ranges, or a 416 when the range starts past its end.
async fn stream(headers: &HeaderMap, token: &str, config: &Config, head: bool) -> Response<Body> {
    let sign::Verified::Valid { rel: track, .. } = sign::verify(&config.secret, token, now_unix())
    else {
        return failure(
            StatusCode::FORBIDDEN,
            "stream link invalid or expired",
            head,
        );
    };
    match TrackId::from(track.as_str()) {
        TrackId::Local(path) => local_stream(headers, &path, config, head).await,
        TrackId::Provider(id) => provider_stream(headers, &id, config, head).await,
        TrackId::Station(address) => station_stream(&address, head).await,
    }
}

/// Tunes in to an internet radio station and proxies its audio to the browser, stripping any
/// ICY metadata the station weaves into the stream.
async fn station_stream(address: &str, head: bool) -> Response<Body> {
    let tuned = match sound::radio::tune(address, None).await {
        Ok(tuned) => tuned,
        Err(error) => {
            log::warn!("server: cannot tune in to a radio station: {error:#}");
            return failure(StatusCode::BAD_GATEWAY, "cannot play the station", head);
        }
    };
    let mut audio = tuned.audio();
    let content_type = audio
        .media_type()
        .filter(|kind| !kind.is_empty())
        .unwrap_or("audio/mpeg")
        .to_owned();
    let mut res = Response::new(if head {
        empty()
    } else {
        let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
        tokio::task::spawn_blocking(move || {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match std::io::Read::read(&mut audio, &mut buf) {
                    Ok(0) => break,
                    Ok(read) => {
                        if sender
                            .blocking_send(Ok(Bytes::copy_from_slice(&buf[..read])))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = sender.blocking_send(Err(std::io::Error::other(error.to_string())));
                        break;
                    }
                }
            }
        });
        let stream = futures::stream::unfold(receiver, |mut receiver| async move {
            receiver
                .recv()
                .await
                .map(|chunk| (chunk.map(Frame::data), receiver))
        });
        StreamBody::new(stream).boxed()
    });
    *res.status_mut() = StatusCode::OK;
    let out = res.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&content_type) {
        out.insert(header::CONTENT_TYPE, value);
    }
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    out.insert(X_ACCEL_BUFFERING, HeaderValue::from_static("no"));
    res
}

/// Proxies a track the provider answers itself, forwarding its 200, 206 or 416 with `Range`.
async fn provider_stream(
    headers: &HeaderMap,
    id: &str,
    config: &Config,
    head: bool,
) -> Response<Body> {
    let Some(streams) = config.streams.as_ref() else {
        return failure(StatusCode::NOT_FOUND, "not found", head);
    };
    let answer = streams
        .open_stream(id, Ask::default(), byte_range(headers))
        .await;
    let response = match answer {
        Ok(response) => response,
        Err(error) => {
            log::warn!("server: cannot open a provider stream: {error:#}");
            return failure(StatusCode::BAD_GATEWAY, "cannot stream the track", head);
        }
    };
    let status = match response.status().as_u16() {
        200 => StatusCode::OK,
        206 => StatusCode::PARTIAL_CONTENT,
        416 => StatusCode::RANGE_NOT_SATISFIABLE,
        other => {
            log::warn!("server: a provider stream answered {other}");
            return failure(StatusCode::BAD_GATEWAY, "cannot stream the track", head);
        }
    };
    let content_type = response.content_type().map(str::to_owned);
    let content_range = response.content_range().map(str::to_owned);
    let content_length = response.content_length();
    let ranges = streams.supports_ranges();

    let empty_body = head || status == StatusCode::RANGE_NOT_SATISFIABLE;
    let body = match empty_body {
        true => empty(),
        false => provider_body(response),
    };
    let mut res = Response::new(body);
    *res.status_mut() = status;
    let out = res.headers_mut();
    if let Some(content_type) = content_type
        && let Ok(value) = HeaderValue::from_str(&content_type)
    {
        out.insert(header::CONTENT_TYPE, value);
    }
    if let Some(content_range) = content_range
        && let Ok(value) = HeaderValue::from_str(&content_range)
    {
        out.insert(header::CONTENT_RANGE, value);
    }
    if let Some(content_length) = content_length
        && let Ok(value) = HeaderValue::from_str(&content_length.to_string())
    {
        out.insert(header::CONTENT_LENGTH, value);
    }
    if ranges {
        out.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    }
    out.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    res
}

/// Streams a provider's body through to the browser, one chunk at a time.
fn provider_body(response: StreamResponse) -> Body {
    let stream = futures::stream::unfold((response, false), |(mut response, done)| async move {
        if done {
            return None;
        }
        match response.chunk().await {
            Ok(Some(chunk)) => Some((
                Ok::<_, std::io::Error>(Frame::data(chunk)),
                (response, false),
            )),
            Ok(None) => None,
            Err(error) => {
                log::warn!("server: a provider stream broke: {error}");
                let broken = std::io::Error::other("provider stream broke");
                Some((Err(broken), (response, true)))
            }
        }
    });
    StreamBody::new(stream).boxed()
}

/// The provider range a browser asked for, when it is one simple range the provider can take.
/// Suffix, multi and malformed ranges fall back to the whole track.
fn byte_range(headers: &HeaderMap) -> Option<ByteRange> {
    let header = headers.get(header::RANGE)?.to_str().ok()?.trim();
    let spec = header.strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (from, to) = spec.split_once('-')?;
    let start = from.trim().parse::<u64>().ok()?;
    let end = match to.trim() {
        "" => None,
        text => Some(text.parse::<u64>().ok()?),
    };
    if end.is_some_and(|end| end < start) {
        return None;
    }
    Some(ByteRange { start, end })
}

/// The engine settings a server capture runs with: flat equalizer, full gain, normalisation off.
/// Creates the shared equalizer writer for the stored curve and settings.
pub fn equalizer_writer(settings: &store::EqualizerSettings) -> music::equalizer::EqualizerWriter {
    music::equalizer::EqualizerWriter::new(
        settings.enabled,
        true,
        music::equalizer::Curve::bands_with_preamp(&settings.bands, settings.preamp_db),
    )
}

fn apply_equalizer(config: &Config, settings: &store::EqualizerSettings) {
    let curve = music::equalizer::Curve::bands_with_preamp(&settings.bands, settings.preamp_db);
    let mut writer = config
        .equalizer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    writer.set_curve(curve, music::equalizer::Edit::Glide);
    writer.set_enabled(settings.enabled);
}

fn capture_config(config: &Config) -> PlaybackConfig {
    let equalizer = config
        .equalizer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reader();
    let playback = config.store.playback_settings().unwrap_or_default();
    PlaybackConfig {
        tuning: Tuning {
            normalisation: playback.normalisation,
            gapless: playback.gapless,
            ..Tuning::default()
        },
        position_interval: Duration::from_millis(250),
        gain: 1.0,
        equalizer,
        meter: Meter::default(),
        analyzer: Analyzer::default(),
        vault: None,
    }
}

/// Serves a track whose provider cannot hand over bytes directly by capturing its engine on the
/// server and encoding it as a 48 kHz stereo PCM16 WAV. Byte ranges are mapped to a track reload
/// at the matching playback position, so seeking needs no whole-file render.
async fn pcm_stream(
    headers: &HeaderMap,
    token: &str,
    config: &Config,
    head: bool,
) -> Response<Body> {
    let sign::Verified::Valid { rel: track, .. } = sign::verify(&config.secret, token, now_unix())
    else {
        return failure(
            StatusCode::FORBIDDEN,
            "stream link invalid or expired",
            head,
        );
    };
    let id = match TrackId::from(track.as_str()) {
        TrackId::Local(path) => {
            let rel = path.to_string_lossy().into_owned();
            let root = config.root_path();
            let resolved = tokio::task::spawn_blocking(move || resolve(&root, &rel)).await;
            match resolved.ok().flatten() {
                Some(absolute) => TrackId::Local(absolute),
                None => return failure(StatusCode::NOT_FOUND, "not found", head),
            }
        }
        other => other,
    };
    let (capture, id) = match config
        .sources
        .as_ref()
        .and_then(|sources| sources.capture_for(&id))
    {
        Some((factory, raw)) => (Some(factory), raw),
        None => (config.capture.clone(), id),
    };
    let Some(factory) = capture.as_ref() else {
        return failure(StatusCode::NOT_FOUND, "not found", head);
    };
    let Some(mut started) = factory.start_capture(capture_config(config)) else {
        return failure(StatusCode::NOT_FOUND, "not found", head);
    };
    if let Err(error) = started.player.load_paused_at(&id, Duration::ZERO) {
        log::warn!("server: cannot prepare the captured track: {error:#}");
        return failure(StatusCode::BAD_GATEWAY, "cannot play the track", head);
    }
    let Some(duration) = await_duration(started.events.as_mut()).await else {
        return failure(StatusCode::BAD_GATEWAY, "cannot play the track", head);
    };
    let data_len = wav::data_len(duration);
    if data_len == 0 {
        return failure(
            StatusCode::BAD_GATEWAY,
            "the track has no known length",
            head,
        );
    }
    let total = wav::HEADER_LEN + data_len;
    let requested = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    let (status, start, count, content_range) = match range::parse(requested, total) {
        Range::Unsatisfiable => {
            let mut res = Response::new(empty());
            *res.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            let out = res.headers_mut();
            out.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            out.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/wav"));
            out.insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
            out.insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{total}"))
                    .expect("a content range is a header value"),
            );
            return res;
        }
        Range::Full => (StatusCode::OK, 0u64, total, None),
        Range::Partial { start, end } => (
            StatusCode::PARTIAL_CONTENT,
            start,
            end - start + 1,
            Some(format!("bytes {start}-{end}/{total}")),
        ),
    };
    let (seek, skip) = match start >= wav::HEADER_LEN {
        true => {
            let data = start - wav::HEADER_LEN;
            let frames = data / wav::FRAME_BYTES;
            (
                Duration::from_secs_f64(frames as f64 / f64::from(wav::RATE)),
                (data % wav::FRAME_BYTES) as usize,
            )
        }
        false => (Duration::ZERO, 0),
    };

    let body = match head {
        true => empty(),
        false => {
            let playing = match seek.is_zero() {
                true => {
                    started.player.play();
                    Ok(())
                }
                false => started.player.load(&id, seek, false).map_err(|error| {
                    log::warn!("server: cannot seek the captured track: {error:#}");
                }),
            };
            if playing.is_err() {
                return failure(StatusCode::BAD_GATEWAY, "cannot play the track", head);
            }
            let header = wav::header(data_len);
            let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
            tokio::spawn(async move {
                stream_pcm(started, sender, header, start, count, skip).await;
            });
            let stream = futures::stream::unfold(receiver, |mut receiver| async move {
                receiver
                    .recv()
                    .await
                    .map(|chunk| (chunk.map(Frame::data), receiver))
            });
            StreamBody::new(stream).boxed()
        }
    };

    let mut res = Response::new(body);
    *res.status_mut() = status;
    let out = res.headers_mut();
    out.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/wav"));
    out.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    out.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&count.to_string()).expect("a length is a header value"),
    );
    out.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    if let Some(content_range) = content_range {
        out.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&content_range).expect("a content range is a header value"),
        );
    }
    res
}

/// Waits for the engine to announce the loaded track's length, or gives up when it refuses.
async fn await_duration(events: &mut dyn PlaybackEvents) -> Option<Duration> {
    let waiting = async {
        loop {
            match events.next().await? {
                PlaybackEvent::Length { duration, .. } => return Some(duration),
                PlaybackEvent::Unavailable { .. }
                | PlaybackEvent::Gated
                | PlaybackEvent::Refused
                | PlaybackEvent::Throttled { .. }
                | PlaybackEvent::Unsubscribed { .. } => return None,
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(15), waiting)
        .await
        .ok()
        .flatten()
}

/// What forwarding one capture read should do next.
enum Step {
    Continue,
    Ended,
    Disconnected,
}

/// Encodes one captured block, honouring a mid-frame start skip and the byte budget, and sends
/// it. `remaining` and `skip` advance with what was sent.
async fn push_pcm(
    read: PcmRead,
    sender: &tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    remaining: &mut u64,
    skip: &mut usize,
) -> Step {
    match read {
        PcmRead::Samples(samples) => {
            if samples.is_empty() {
                return Step::Continue;
            }
            let mut bytes = Vec::new();
            wav::encode(&samples, &mut bytes);
            if *skip > 0 {
                let drop = (*skip).min(bytes.len());
                bytes.drain(..drop);
                *skip -= drop;
            }
            if bytes.len() as u64 > *remaining {
                bytes.truncate(*remaining as usize);
            }
            if bytes.is_empty() {
                return Step::Continue;
            }
            *remaining -= bytes.len() as u64;
            match sender.send(Ok(Bytes::from(bytes))).await {
                Ok(()) => Step::Continue,
                Err(_) => Step::Disconnected,
            }
        }
        PcmRead::Paused => {
            tokio::task::yield_now().await;
            Step::Continue
        }
        PcmRead::Ended => Step::Ended,
    }
}

/// Pulls the captured engine and sends WAV bytes until `count` are delivered (padding silence
/// when the track ends short) or the client goes away.
async fn stream_pcm(
    started: CaptureStart,
    sender: tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    header: [u8; 44],
    start: u64,
    count: u64,
    mut skip: usize,
) {
    let CaptureStart {
        player: _player,
        mut events,
        mut samples,
    } = started;
    let mut written = 0u64;
    let header_end = start.saturating_add(count).min(wav::HEADER_LEN);
    if start < header_end {
        let chunk = Bytes::copy_from_slice(&header[start as usize..header_end as usize]);
        written += chunk.len() as u64;
        if sender.send(Ok(chunk)).await.is_err() {
            return;
        }
    }
    let mut remaining = count - written;
    let mut ended = false;
    'stream: while remaining > 0 {
        if ended {
            match tokio::time::timeout(Duration::from_millis(500), samples.read(4096)).await {
                Ok(read) => match push_pcm(read, &sender, &mut remaining, &mut skip).await {
                    Step::Continue => {}
                    Step::Ended => break 'stream,
                    Step::Disconnected => return,
                },
                Err(_) => break 'stream,
            }
            continue;
        }
        let read = {
            let reading = samples.read(4096);
            let event = events.next();
            tokio::pin!(reading);
            tokio::pin!(event);
            tokio::select! {
                biased;
                read = &mut reading => Some(read),
                event = &mut event => {
                    match event {
                        Some(PlaybackEvent::Ended { .. }) => ended = true,
                        Some(PlaybackEvent::Unavailable { .. })
                        | Some(PlaybackEvent::Gated)
                        | Some(PlaybackEvent::Refused)
                        | Some(PlaybackEvent::Throttled { .. })
                        | Some(PlaybackEvent::Unsubscribed { .. })
                        | None => ended = true,
                        _ => {}
                    }
                    None
                }
            }
        };
        let Some(read) = read else {
            continue;
        };
        match push_pcm(read, &sender, &mut remaining, &mut skip).await {
            Step::Continue => {}
            Step::Ended => break 'stream,
            Step::Disconnected => return,
        }
    }
    if remaining > 0 {
        let zeros = [0u8; 16 * 1024];
        while remaining > 0 {
            let n = remaining.min(zeros.len() as u64) as usize;
            if sender
                .send(Ok(Bytes::copy_from_slice(&zeros[..n])))
                .await
                .is_err()
            {
                return;
            }
            remaining -= n as u64;
        }
    }
}

/// Serves a local file track with byte ranges from disk.
async fn local_stream(
    headers: &HeaderMap,
    path: &Path,
    config: &Config,
    head: bool,
) -> Response<Body> {
    let Some(rel) = path.to_str().map(str::to_owned) else {
        return failure(StatusCode::NOT_FOUND, "not found", head);
    };
    let mime = mime_of(&rel);
    let root = config.root_path();
    let resolved = tokio::task::spawn_blocking(move || resolve(&root, &rel)).await;
    let Some(path) = resolved.ok().flatten() else {
        return failure(StatusCode::NOT_FOUND, "not found", head);
    };
    let file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(error) => {
            log::warn!("server: cannot open a track: {error}");
            return failure(StatusCode::NOT_FOUND, "not found", head);
        }
    };
    let len = match file.metadata().await {
        Ok(meta) => meta.len(),
        Err(error) => {
            log::warn!("server: cannot read a track's length: {error}");
            return failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot read the track",
                head,
            );
        }
    };
    let requested = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    let (status, start, count, content_range) = match range::parse(requested, len) {
        Range::Unsatisfiable => {
            let mut res = Response::new(empty());
            *res.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            let headers = res.headers_mut();
            headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
            headers.insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{len}"))
                    .expect("a content range is a header value"),
            );
            return res;
        }
        Range::Full => (StatusCode::OK, 0, len, None),
        Range::Partial { start, end } => (
            StatusCode::PARTIAL_CONTENT,
            start,
            end - start + 1,
            Some(format!("bytes {start}-{end}/{len}")),
        ),
    };

    let body = match head || count == 0 {
        true => empty(),
        false => {
            let mut file = file;
            if start > 0
                && let Err(error) = file.seek(std::io::SeekFrom::Start(start)).await
            {
                log::warn!("server: cannot seek a track: {error}");
                return failure(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "cannot read the track",
                    head,
                );
            }
            let reader = file.take(count);
            let stream = ReaderStream::new(reader).map_ok(Frame::data);
            StreamBody::new(stream).boxed()
        }
    };

    let mut res = Response::new(body);
    *res.status_mut() = status;
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&count.to_string()).expect("a length is a header value"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    if let Some(content_range) = content_range {
        headers.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&content_range).expect("a content range is a header value"),
        );
    }
    res
}

/// Serves one embedded shell file by name, with its MIME type and the no-cache policy so an
/// update deploys on the next load and offline use comes from the service worker's own cache.
fn site(name: &str, head: bool) -> Option<Response<Body>> {
    let (_, bytes) = assets::FILES.iter().find(|(file, _)| *file == name)?;
    let mime = mime_of(name);
    let mut res = Response::new(full_bytes(*bytes, head));
    *res.status_mut() = StatusCode::OK;
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&bytes.len().to_string()).expect("a length is a header value"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if name.ends_with(".html") {
        headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    }
    Some(res)
}

fn authorized(headers: &HeaderMap, config: &Config) -> bool {
    let Some(token) = config.token.as_deref() else {
        return true;
    };
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some(presented) = value.strip_prefix("Bearer ") else {
        return false;
    };
    same_bytes(presented.as_bytes(), token.as_bytes())
}

/// Compares two secrets without stopping at the first differing byte.
fn same_bytes(one: &[u8], other: &[u8]) -> bool {
    if one.len() != other.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left, right) in one.iter().zip(other) {
        difference |= left ^ right;
    }
    difference == 0
}

fn strings_for(locale: Option<&str>) -> &'static [(&'static str, &'static str)] {
    let wanted = locale.unwrap_or("en-US");
    let exact = assets::STRINGS
        .iter()
        .find(|(tag, _)| tag.eq_ignore_ascii_case(wanted));
    let head = wanted.split('-').next().unwrap_or(wanted);
    let language = || {
        assets::STRINGS.iter().find(|(tag, _)| {
            tag.split('-')
                .next()
                .is_some_and(|tag| tag.eq_ignore_ascii_case(head))
        })
    };
    exact
        .or_else(language)
        .or_else(|| assets::STRINGS.iter().find(|(tag, _)| *tag == "en-US"))
        .map_or(&[], |(_, rows)| *rows)
}

fn mime_of(name: &str) -> &'static str {
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("");
    match extension.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        _ => audio_mime(name).unwrap_or("application/octet-stream"),
    }
}

/// The MIME type a browser plays a local file's extension as, when it names audio.
fn audio_mime(name: &str) -> Option<&'static str> {
    let extension = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    AUDIO
        .iter()
        .find(|(known, _)| *known == extension)
        .map(|(_, mime)| *mime)
}

/// A file under the library folder by its slash-separated relative path, or `None` when the path
/// climbs out, is absolute or lands on something that is not a file once symlinks are resolved.
fn resolve(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\0') {
        return None;
    }
    let relative = Path::new(rel);
    if relative.is_absolute()
        || !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let root = std::fs::canonicalize(root).ok()?;
    let file = std::fs::canonicalize(root.join(relative)).ok()?;
    (file.starts_with(&root) && file.is_file()).then_some(file)
}

fn full_bytes(bytes: impl Into<Bytes>, head: bool) -> Body {
    if head {
        return empty();
    }
    let bytes: Bytes = bytes.into();
    Full::new(bytes).map_err(|never| match never {}).boxed()
}

fn empty() -> Body {
    Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed()
}

fn json_response(status: StatusCode, value: &Value, head: bool) -> Response<Body> {
    let bytes = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let len = bytes.len();
    let mut res = Response::new(full_bytes(bytes, head));
    *res.status_mut() = status;
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&len.to_string()).expect("a length is a header value"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn failure(status: StatusCode, message: &str, head: bool) -> Response<Body> {
    json_response(status, &json!({"error": message}), head)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use tokio::io::AsyncWriteExt as _;

    use super::*;

    const SECRET: &[u8] = b"a secret only the test holds";

    struct Reply {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl Reply {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(known, _)| known == name)
                .map(|(_, value)| value.as_str())
        }
    }

    fn live_parts() -> (Arc<clients::Clients>, Arc<tokio::sync::watch::Sender<u64>>) {
        let updates = Arc::new(tokio::sync::watch::channel(0u64).0);
        let clients = Arc::new(clients::Clients::new(updates.clone()));
        (clients, updates)
    }

    async fn start(root: PathBuf, token: Option<&str>) -> SocketAddr {
        start_with_grace(root, token, server_core::GRACE).await
    }

    async fn start_with_grace(root: PathBuf, token: Option<&str>, grace: Duration) -> SocketAddr {
        let covers = root.join(".covers");
        let library = library::scan(&root, &covers, &[]).unwrap();
        let store = Arc::new(store::LibraryStore::open(root.join(".server-state.sqlite")));
        let session = Arc::new(Session::open(None, grace));
        session.set_library(library.tracks.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (clients, updates) = live_parts();
        let config = Arc::new(Config {
            root: Arc::new(std::sync::Mutex::new(root)),
            equalizer: Arc::new(std::sync::Mutex::new(equalizer_writer(
                &store::EqualizerSettings::default(),
            ))),
            covers,
            library: Arc::new(std::sync::Mutex::new(library)),
            store,
            token: token.map(str::to_owned),
            secret: SECRET.to_vec(),
            ttl: Duration::from_secs(3600),
            streams: None,
            provider_tracks: Vec::new(),
            capture: None,
            sources: None,
            owner: Arc::new(std::sync::Mutex::new(None)),
            clients,
            sessions: None,
            updates,
        });
        tokio::spawn(serve(listener, config, session));
        addr
    }

    async fn start_capture(root: PathBuf) -> SocketAddr {
        let covers = root.join(".covers");
        let library = library::scan(&root, &covers, &[]).unwrap();
        let store = Arc::new(store::LibraryStore::open(root.join(".server-state.sqlite")));
        let session = Arc::new(Session::in_memory());
        session.set_library(library.tracks.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (clients, updates) = live_parts();
        let config = Arc::new(Config {
            root: Arc::new(std::sync::Mutex::new(root)),
            equalizer: Arc::new(std::sync::Mutex::new(equalizer_writer(
                &store::EqualizerSettings::default(),
            ))),
            covers,
            library: Arc::new(std::sync::Mutex::new(library)),
            store,
            token: None,
            secret: SECRET.to_vec(),
            ttl: Duration::from_secs(3600),
            streams: None,
            provider_tracks: Vec::new(),
            capture: Some(local::playback_factory()),
            sources: None,
            owner: Arc::new(std::sync::Mutex::new(None)),
            clients,
            sessions: None,
            updates,
        });
        tokio::spawn(serve(listener, config, session));
        addr
    }

    /// A quarter second of a 440 Hz tone as the same PCM16 WAV the server's capture produces.
    fn tone_wav() -> Vec<u8> {
        let frames = 12_000usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for index in 0..frames {
            let seconds = index as f32 / 48_000.0;
            let value = (seconds * 440.0 * std::f32::consts::TAU).sin() * 0.5;
            samples.push(value);
            samples.push(value);
        }
        let mut file = wav::header(samples.len() as u64 * 2).to_vec();
        wav::encode(&samples, &mut file);
        file
    }

    async fn start_with_provider(
        root: PathBuf,
        streams: Arc<dyn Streams>,
        provider_tracks: Vec<Track>,
    ) -> SocketAddr {
        let covers = root.join(".covers");
        let library = library::scan(&root, &covers, &provider_tracks).unwrap();
        let store = Arc::new(store::LibraryStore::open(root.join(".server-state.sqlite")));
        let session = Arc::new(Session::in_memory());
        session.set_library(library.tracks.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (clients, updates) = live_parts();
        let config = Arc::new(Config {
            root: Arc::new(std::sync::Mutex::new(root)),
            equalizer: Arc::new(std::sync::Mutex::new(equalizer_writer(
                &store::EqualizerSettings::default(),
            ))),
            covers,
            library: Arc::new(std::sync::Mutex::new(library)),
            store,
            token: None,
            secret: SECRET.to_vec(),
            ttl: Duration::from_secs(3600),
            streams: Some(streams),
            provider_tracks,
            capture: None,
            sources: None,
            owner: Arc::new(std::sync::Mutex::new(None)),
            clients,
            sessions: None,
            updates,
        });
        tokio::spawn(serve(listener, config, session));
        addr
    }

    struct FakeSource {
        state: std::sync::Mutex<FakeSourceState>,
    }

    struct FakeSourceState {
        connected: bool,
        guest: bool,
        account: Option<String>,
    }

    impl FakeSource {
        fn new() -> Self {
            Self {
                state: std::sync::Mutex::new(FakeSourceState {
                    connected: false,
                    guest: false,
                    account: None,
                }),
            }
        }

        fn remote_track() -> music::Track {
            music::Track {
                id: Some(TrackId::Provider("youtube:remote-1".to_owned())),
                name: "Remote Song".to_owned(),
                artists: "Remote Artist".into(),
                album: "Remote Album".into(),
                playable: true,
                ..music::Track::default()
            }
        }
    }

    #[async_trait::async_trait]
    impl sources::SourceProvider for FakeSource {
        fn id(&self) -> &'static str {
            "youtube"
        }

        fn status(&self) -> sources::SourceStatus {
            let state = self.state.lock().unwrap();
            sources::SourceStatus {
                id: self.id(),
                connected: state.connected,
                guest: state.guest,
                account: state.account.clone(),
                tracks: usize::from(state.connected),
            }
        }

        fn tracks(&self) -> Vec<music::Track> {
            match self.state.lock().unwrap().connected {
                true => vec![Self::remote_track()],
                false => Vec::new(),
            }
        }

        fn playlists(&self) -> Vec<sources::SourcePlaylist> {
            match self.state.lock().unwrap().connected {
                true => vec![sources::SourcePlaylist {
                    id: "youtube:playlist-1".to_owned(),
                    source: "youtube",
                    name: "Remote Playlist".to_owned(),
                    cover: None,
                    track_ids: vec!["youtube:remote-1".to_owned()],
                    owned: true,
                    public: false,
                }],
                false => Vec::new(),
            }
        }

        fn capture(&self, _raw: &str) -> Option<(Arc<dyn music::PlaybackFactory>, TrackId)> {
            None
        }

        async fn restore(&self) -> anyhow::Result<()> {
            Ok(())
        }

        async fn connect_guest(&self) -> anyhow::Result<sources::SourceStatus> {
            let mut state = self.state.lock().unwrap();
            state.connected = true;
            state.guest = true;
            state.account = None;
            drop(state);
            Ok(self.status())
        }

        async fn connect_secret(&self, secret: String) -> anyhow::Result<sources::SourceStatus> {
            if secret != "good-cookie" {
                anyhow::bail!("the test source refused the secret");
            }
            let mut state = self.state.lock().unwrap();
            state.connected = true;
            state.guest = false;
            state.account = Some("Test Account".to_owned());
            drop(state);
            Ok(self.status())
        }

        async fn disconnect(&self) -> anyhow::Result<sources::SourceStatus> {
            let mut state = self.state.lock().unwrap();
            state.connected = false;
            state.guest = false;
            state.account = None;
            drop(state);
            Ok(self.status())
        }
    }

    async fn start_with_sources(root: PathBuf, sources: Arc<sources::Sources>) -> SocketAddr {
        let covers = root.join(".covers");
        let library = library::scan(&root, &covers, &sources.tracks()).unwrap();
        let store = Arc::new(store::LibraryStore::open(root.join(".server-state.sqlite")));
        let session = Arc::new(Session::in_memory());
        session.set_library(library.tracks.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (clients, updates) = live_parts();
        let config = Arc::new(Config {
            root: Arc::new(std::sync::Mutex::new(root)),
            equalizer: Arc::new(std::sync::Mutex::new(equalizer_writer(
                &store::EqualizerSettings::default(),
            ))),
            covers,
            library: Arc::new(std::sync::Mutex::new(library)),
            store,
            token: None,
            secret: SECRET.to_vec(),
            ttl: Duration::from_secs(3600),
            streams: None,
            provider_tracks: Vec::new(),
            capture: None,
            sources: Some(sources),
            owner: Arc::new(std::sync::Mutex::new(None)),
            clients,
            sessions: None,
            updates,
        });
        tokio::spawn(serve(listener, config, session));
        addr
    }

    async fn post(addr: SocketAddr, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let length = body.len().to_string();
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut raw = format!("POST {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n");
        raw.push_str("content-type: application/json\r\n");
        raw.push_str(&format!("content-length: {length}\r\n"));
        for (name, value) in headers {
            raw.push_str(&format!("{name}: {value}\r\n"));
        }
        raw.push_str("\r\n");
        raw.push_str(body);
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).await.unwrap();
        parse(&bytes)
    }

    async fn read_event(
        stream: &mut tokio::net::TcpStream,
        headers_seen: &mut bool,
        buffered: &mut Vec<u8>,
    ) -> Value {
        loop {
            if !*headers_seen {
                if let Some(end) = buffered.windows(4).position(|window| window == b"\r\n\r\n") {
                    buffered.drain(..end + 4);
                    *headers_seen = true;
                    continue;
                }
            } else if let Some(end) = buffered.windows(2).position(|window| window == b"\n\n") {
                let block: Vec<u8> = buffered.drain(..end + 2).collect();
                let text = String::from_utf8_lossy(&block);
                let data = text
                    .lines()
                    .find_map(|line| line.strip_prefix("data: "))
                    .expect("an event carries data");
                return serde_json::from_str(data).unwrap();
            }
            let mut chunk = [0u8; 4096];
            let read = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut chunk))
                .await
                .expect("an event arrives in time")
                .unwrap();
            assert!(read > 0, "the event stream closed early");
            buffered.extend_from_slice(&chunk[..read]);
        }
    }

    async fn request(
        addr: SocketAddr,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
    ) -> Reply {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut raw =
            format!("{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n");
        for (name, value) in headers {
            raw.push_str(&format!("{name}: {value}\r\n"));
        }
        raw.push_str("\r\n");
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).await.unwrap();
        parse(&bytes)
    }

    fn parse(bytes: &[u8]) -> Reply {
        let split = bytes
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("a response carries a head");
        let head = std::str::from_utf8(&bytes[..split]).expect("the head is UTF-8");
        let body = bytes[split + 4..].to_vec();
        let mut lines = head.split("\r\n");
        let status = lines
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let headers = lines
            .filter_map(|line| line.split_once(": "))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned()))
            .collect();
        Reply {
            status,
            headers,
            body,
        }
    }

    #[tokio::test]
    async fn health_and_shell_carry_their_headers() {
        let dir = tempfile::tempdir().unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;

        let health = request(addr, "GET", "/healthz", &[]).await;
        assert_eq!(health.status, 200);
        let parsed: Value = serde_json::from_slice(&health.body).unwrap();
        assert_eq!(parsed["protocol"], json!(PROTOCOL));
        assert!(parsed["version"].is_string());

        let index = request(addr, "GET", "/", &[]).await;
        assert_eq!(index.status, 200);
        assert_eq!(
            index.header("content-type"),
            Some("text/html; charset=utf-8")
        );
        assert!(index.header("content-security-policy").is_some());
        assert_eq!(index.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(index.header("cache-control"), Some("no-cache"));
        assert!(
            String::from_utf8_lossy(&index.body)
                .to_ascii_lowercase()
                .contains("<!doctype html>")
        );

        let script = request(addr, "GET", "/app.js", &[]).await;
        assert_eq!(script.status, 200);
        assert_eq!(
            script.header("content-type"),
            Some("text/javascript; charset=utf-8")
        );

        let manifest = request(addr, "GET", "/manifest.webmanifest", &[]).await;
        assert_eq!(manifest.status, 200);
        assert_eq!(
            manifest.header("content-type"),
            Some("application/manifest+json")
        );

        let worker = request(addr, "GET", "/sw.js", &[]).await;
        assert_eq!(worker.status, 200);
        let source = String::from_utf8(worker.body).unwrap();
        assert!(!source.contains("__BUILD_VERSION__"));
        assert!(source.contains("sonora-shell-"));
    }

    #[tokio::test]
    async fn strings_follow_the_locale_and_fall_back() {
        let dir = tempfile::tempdir().unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;

        let spanish = request(addr, "GET", "/api/strings?locale=es", &[]).await;
        let parsed: Value = serde_json::from_slice(&spanish.body).unwrap();
        assert_eq!(parsed["web-connected"], "Conectado");

        let regional = request(addr, "GET", "/api/strings?locale=es-GT", &[]).await;
        let parsed: Value = serde_json::from_slice(&regional.body).unwrap();
        assert_eq!(parsed["web-connected"], "Conectado");

        let unknown = request(addr, "GET", "/api/strings?locale=xx", &[]).await;
        let parsed: Value = serde_json::from_slice(&unknown.body).unwrap();
        assert_eq!(parsed["web-connected"], "Connected");
    }

    #[tokio::test]
    async fn library_lists_audio_only_and_streams_the_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("song.mp3"), b"0123456789").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"not audio").unwrap();
        let addr = start(dir.path().to_path_buf(), Some("open sesamo")).await;

        let denied = request(addr, "GET", "/api/tracks", &[]).await;
        assert_eq!(denied.status, 401);

        let listed = request(
            addr,
            "GET",
            "/api/tracks",
            &[("authorization", "Bearer open sesamo")],
        )
        .await;
        assert_eq!(listed.status, 200);
        let parsed: Value = serde_json::from_slice(&listed.body).unwrap();
        let tracks = parsed["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0]["title"], "song");
        assert_eq!(tracks[0]["id"], json!("local:song.mp3"));
        assert_eq!(tracks[0]["mime"], "audio/mpeg");
        let stream = tracks[0]["stream"].as_str().unwrap();

        let full = request(addr, "GET", stream, &[]).await;
        assert_eq!(full.status, 200);
        assert_eq!(full.body, b"0123456789");
        assert_eq!(full.header("accept-ranges"), Some("bytes"));
        assert_eq!(full.header("content-length"), Some("10"));
        assert_eq!(full.header("content-type"), Some("audio/mpeg"));

        let head = request(addr, "HEAD", stream, &[]).await;
        assert_eq!(head.status, 200);
        assert_eq!(head.header("content-length"), Some("10"));
        assert!(head.body.is_empty());
    }

    #[tokio::test]
    async fn ranges_probe_seek_suffix_and_refuse_past_the_end() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("song.mp3"), b"0123456789").unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;
        let token = sign::sign(SECRET, "local:song.mp3", now_unix() + 60);
        let stream = format!("/stream/{token}");

        let probe = request(addr, "GET", &stream, &[("range", "bytes=0-1")]).await;
        assert_eq!(probe.status, 206);
        assert_eq!(probe.body, b"01");
        assert_eq!(probe.header("content-range"), Some("bytes 0-1/10"));
        assert_eq!(probe.header("content-length"), Some("2"));

        let middle = request(addr, "GET", &stream, &[("range", "bytes=2-5")]).await;
        assert_eq!(middle.status, 206);
        assert_eq!(middle.body, b"2345");
        assert_eq!(middle.header("content-range"), Some("bytes 2-5/10"));

        let tail = request(addr, "GET", &stream, &[("range", "bytes=-3")]).await;
        assert_eq!(tail.status, 206);
        assert_eq!(tail.body, b"789");
        assert_eq!(tail.header("content-range"), Some("bytes 7-9/10"));

        let past = request(addr, "GET", &stream, &[("range", "bytes=10-20")]).await;
        assert_eq!(past.status, 416);
        assert_eq!(past.header("content-range"), Some("bytes */10"));
        assert_eq!(past.header("content-length"), Some("0"));
        assert!(past.body.is_empty());
    }

    #[tokio::test]
    async fn bad_expired_and_traversal_links_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("library");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("song.mp3"), b"0123456789").unwrap();
        std::fs::write(dir.path().join("outside.mp3"), b"secret").unwrap();
        let addr = start(root, None).await;

        let tampered = format!(
            "/stream/{}x",
            sign::sign(SECRET, "local:song.mp3", now_unix() + 60)
        );
        assert_eq!(request(addr, "GET", &tampered, &[]).await.status, 403);

        let expired = format!("/stream/{}", sign::sign(SECRET, "local:song.mp3", 1));
        assert_eq!(request(addr, "GET", &expired, &[]).await.status, 403);

        let outside = format!(
            "/stream/{}",
            sign::sign(SECRET, "local:../outside.mp3", now_unix() + 60)
        );
        assert_eq!(request(addr, "GET", &outside, &[]).await.status, 404);

        let missing = format!(
            "/stream/{}",
            sign::sign(SECRET, "local:nope.mp3", now_unix() + 60)
        );
        assert_eq!(request(addr, "GET", &missing, &[]).await.status, 404);
    }

    #[tokio::test]
    async fn unknown_paths_are_404_and_other_methods_405() {
        let dir = tempfile::tempdir().unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;

        assert_eq!(request(addr, "GET", "/nope", &[]).await.status, 404);
        let denied = request(addr, "POST", "/healthz", &[]).await;
        assert_eq!(denied.status, 405);
        assert_eq!(denied.header("allow"), Some("GET, HEAD"));
        let wrong_way = request(addr, "GET", "/api/intents", &[]).await;
        assert_eq!(wrong_way.status, 405);
        assert_eq!(wrong_way.header("allow"), Some("POST"));
    }

    #[tokio::test]
    async fn state_intents_and_heartbeat_drive_the_session() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"0123456789").unwrap();
        std::fs::write(dir.path().join("b.mp3"), b"abcdefghij").unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;

        let initial = request(addr, "GET", "/api/state", &[]).await;
        assert_eq!(initial.status, 200);
        let state: Value = serde_json::from_slice(&initial.body).unwrap();
        assert_eq!(state["playing"], json!(false));
        assert_eq!(state["current"], Value::Null);

        let played = post(
            addr,
            "/api/intents",
            &[],
            r#"{"kind":"play","id":"local:a.mp3"}"#,
        )
        .await;
        assert_eq!(played.status, 200);
        let state: Value = serde_json::from_slice(&played.body).unwrap();
        assert_eq!(state["playing"], json!(true));
        assert_eq!(state["current"]["id"], json!("local:a.mp3"));
        assert_eq!(state["upcoming"][0]["id"], json!("local:b.mp3"));
        assert_eq!(state["generation"], json!(1));

        let paused = post(addr, "/api/intents", &[], r#"{"kind":"pause"}"#).await;
        let state: Value = serde_json::from_slice(&paused.body).unwrap();
        assert_eq!(state["playing"], json!(false));

        let resumed = post(addr, "/api/intents", &[], r#"{"kind":"resume"}"#).await;
        let state: Value = serde_json::from_slice(&resumed.body).unwrap();
        assert_eq!(state["playing"], json!(true));

        let next = post(addr, "/api/intents", &[], r#"{"kind":"next"}"#).await;
        let state: Value = serde_json::from_slice(&next.body).unwrap();
        assert_eq!(state["current"]["id"], json!("local:b.mp3"));
        assert_eq!(state["generation"], json!(2));

        let previous = post(addr, "/api/intents", &[], r#"{"kind":"previous"}"#).await;
        let state: Value = serde_json::from_slice(&previous.body).unwrap();
        assert_eq!(state["current"]["id"], json!("local:a.mp3"));

        let repeat = post(
            addr,
            "/api/intents",
            &[],
            r#"{"kind":"set_repeat","repeat":"one"}"#,
        )
        .await;
        let state: Value = serde_json::from_slice(&repeat.body).unwrap();
        assert_eq!(state["repeat"], json!("one"));

        let shuffled = post(
            addr,
            "/api/intents",
            &[],
            r#"{"kind":"set_shuffle","on":true}"#,
        )
        .await;
        let state: Value = serde_json::from_slice(&shuffled.body).unwrap();
        assert_eq!(state["shuffle"], json!(true));

        let unknown = post(
            addr,
            "/api/intents",
            &[],
            r#"{"kind":"play","id":"local:nope.mp3"}"#,
        )
        .await;
        assert_eq!(unknown.status, 400);
        let refused: Value = serde_json::from_slice(&unknown.body).unwrap();
        assert_eq!(refused["error"], json!("unknown_track"));

        let invalid = post(addr, "/api/intents", &[], "not json").await;
        assert_eq!(invalid.status, 400);
        let refused: Value = serde_json::from_slice(&invalid.body).unwrap();
        assert_eq!(refused["error"], json!("invalid intent"));

        let beat = post(addr, "/api/heartbeat", &[], r#"{"position_ms":4321}"#).await;
        assert_eq!(beat.status, 204);
        assert!(beat.body.is_empty());
        let answered = request(addr, "GET", "/api/state", &[]).await;
        let state: Value = serde_json::from_slice(&answered.body).unwrap();
        assert_eq!(state["position_ms"], json!(4321));
    }

    #[tokio::test]
    async fn playback_owner_moves_only_with_playback_intents() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"0123456789").unwrap();
        std::fs::write(dir.path().join("b.mp3"), b"abcdefghij").unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;

        let phone = [("x-sonora-client", "phone")];
        let desktop = [("x-sonora-client", "desktop")];
        let played = post(
            addr,
            "/api/intents",
            &phone,
            r#"{"kind":"play","id":"local:a.mp3"}"#,
        )
        .await;
        let state: Value = serde_json::from_slice(&played.body).unwrap();
        assert_eq!(state["owner"], json!("phone"));

        let skipped = post(addr, "/api/intents", &desktop, r#"{"kind":"next"}"#).await;
        let state: Value = serde_json::from_slice(&skipped.body).unwrap();
        assert_eq!(state["owner"], json!("desktop"));

        let repeated = post(
            addr,
            "/api/intents",
            &phone,
            r#"{"kind":"set_repeat","repeat":"one"}"#,
        )
        .await;
        let state: Value = serde_json::from_slice(&repeated.body).unwrap();
        assert_eq!(state["owner"], json!("desktop"));

        let refused = post(
            addr,
            "/api/intents",
            &phone,
            r#"{"kind":"play","id":"local:missing.mp3"}"#,
        )
        .await;
        assert_eq!(refused.status, 400);
        let state: Value =
            serde_json::from_slice(&request(addr, "GET", "/api/state", &[]).await.body).unwrap();
        assert_eq!(state["owner"], json!("desktop"));
    }

    #[tokio::test]
    async fn settings_round_trip_and_reject_unknown_choices() {
        let dir = tempfile::tempdir().unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;
        let defaults: Value =
            serde_json::from_slice(&request(addr, "GET", "/api/settings", &[]).await.body).unwrap();
        assert_eq!(defaults["theme"], json!("system"));
        assert_eq!(defaults["density"], json!("regular"));
        assert_eq!(defaults["background_opacity"], json!(60));
        assert_eq!(defaults["background_blur"], json!(0));

        let saved = post(
            addr,
            "/api/settings",
            &[],
            r#"{"language":"es","theme":"neon","font":"mono","rounding":"round","density":"compact","background_opacity":140,"background_blur":50,"unknown":1}"#,
        )
        .await;
        assert_eq!(saved.status, 200);
        let saved: Value = serde_json::from_slice(&saved.body).unwrap();
        assert_eq!(saved["language"], json!("es"));
        assert_eq!(saved["theme"], json!("system"));
        assert_eq!(saved["font"], json!("mono"));
        assert_eq!(saved["rounding"], json!("round"));
        assert_eq!(saved["density"], json!("compact"));
        assert_eq!(saved["background_opacity"], json!(100));
        assert_eq!(saved["background_blur"], json!(24));

        let restarted = {
            let state = request(addr, "GET", "/api/settings", &[]).await;
            serde_json::from_slice::<Value>(&state.body).unwrap()
        };
        assert_eq!(restarted["language"], json!("es"));
        assert_eq!(restarted["density"], json!("compact"));
    }

    #[tokio::test]
    async fn background_round_trips_and_refuses_non_images() {
        let dir = tempfile::tempdir().unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;
        let image = "data:image/png;base64,iVBORw0KGgo=";
        let saved = post(
            addr,
            "/api/settings/background",
            &[],
            &json!({"data": image}).to_string(),
        )
        .await;
        assert_eq!(saved.status, 200);
        let read: Value = serde_json::from_slice(
            &request(addr, "GET", "/api/settings/background", &[])
                .await
                .body,
        )
        .unwrap();
        assert_eq!(read["data"], json!(image));

        let refused = post(
            addr,
            "/api/settings/background",
            &[],
            r#"{"data":"data:text/html;base64,PGgxPg=="}"#,
        )
        .await;
        assert_eq!(refused.status, 400);
        let cleared = post(addr, "/api/settings/background", &[], r#"{"data":null}"#).await;
        assert_eq!(cleared.status, 200);
        let read: Value = serde_json::from_slice(
            &request(addr, "GET", "/api/settings/background", &[])
                .await
                .body,
        )
        .unwrap();
        assert_eq!(read["data"], Value::Null);
    }

    #[tokio::test]
    async fn clients_register_transfer_and_leave() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"0123456789").unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;

        let phone = [("x-sonora-client", "phone")];
        let desktop = [("x-sonora-client", "desktop")];
        let registered = post(
            addr,
            "/api/clients",
            &phone,
            r#"{"name":"iPhone","kind":"phone"}"#,
        )
        .await;
        assert_eq!(registered.status, 204);
        let registered = post(
            addr,
            "/api/clients",
            &desktop,
            r#"{"name":"Mac","kind":"desktop"}"#,
        )
        .await;
        assert_eq!(registered.status, 204);

        let state: Value =
            serde_json::from_slice(&request(addr, "GET", "/api/state", &[]).await.body).unwrap();
        assert_eq!(state["clients"].as_array().unwrap().len(), 2);
        assert_eq!(state["session"]["available"], json!(false));

        let played = post(
            addr,
            "/api/intents",
            &phone,
            r#"{"kind":"play","id":"local:a.mp3"}"#,
        )
        .await;
        assert_eq!(played.status, 200);

        let moved = post(
            addr,
            "/api/clients/transfer",
            &phone,
            r#"{"client":"desktop"}"#,
        )
        .await;
        assert_eq!(moved.status, 200);
        let state: Value = serde_json::from_slice(&moved.body).unwrap();
        assert_eq!(state["owner"], json!("desktop"));

        let refused = post(
            addr,
            "/api/clients/transfer",
            &phone,
            r#"{"client":"missing"}"#,
        )
        .await;
        assert_eq!(refused.status, 400);

        let left = post(addr, "/api/clients/leave", &desktop, "").await;
        assert_eq!(left.status, 204);
        let state: Value =
            serde_json::from_slice(&request(addr, "GET", "/api/state", &[]).await.body).unwrap();
        assert_eq!(state["clients"].as_array().unwrap().len(), 1);

        let unavailable = post(
            addr,
            "/api/sessions/action",
            &phone,
            r#"{"action":"start"}"#,
        )
        .await;
        assert_eq!(unavailable.status, 400);
        let refused: Value = serde_json::from_slice(&unavailable.body).unwrap();
        assert_eq!(refused["error"], json!("sessions_unavailable"));
    }

    #[tokio::test]
    async fn playback_api_demands_the_token_when_one_is_set() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"x").unwrap();
        let addr = start(dir.path().to_path_buf(), Some("open sesamo")).await;

        assert_eq!(request(addr, "GET", "/api/state", &[]).await.status, 401);
        assert_eq!(
            post(addr, "/api/intents", &[], r#"{"kind":"pause"}"#)
                .await
                .status,
            401
        );
        assert_eq!(
            post(addr, "/api/heartbeat", &[], r#"{"position_ms":1}"#)
                .await
                .status,
            401
        );

        let played = post(
            addr,
            "/api/intents",
            &[("authorization", "Bearer open sesamo")],
            r#"{"kind":"play","id":"local:a.mp3"}"#,
        )
        .await;
        assert_eq!(played.status, 200);
        let listed = request(
            addr,
            "GET",
            "/api/state",
            &[("authorization", "Bearer open sesamo")],
        )
        .await;
        assert_eq!(listed.status, 200);
        let beat = post(
            addr,
            "/api/heartbeat",
            &[("authorization", "Bearer open sesamo")],
            r#"{"position_ms":2}"#,
        )
        .await;
        assert_eq!(beat.status, 204);
    }

    #[tokio::test]
    async fn events_push_the_snapshot_then_each_change() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"x").unwrap();
        std::fs::write(dir.path().join("b.mp3"), b"y").unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;

        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET /api/events HTTP/1.1\r\nhost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut buffered = Vec::new();
        let mut headers_seen = false;
        let first = read_event(&mut stream, &mut headers_seen, &mut buffered).await;
        assert_eq!(first["seq"], json!(0));
        assert_eq!(first["playing"], json!(false));

        let played = post(
            addr,
            "/api/intents",
            &[],
            r#"{"kind":"play","id":"local:a.mp3"}"#,
        )
        .await;
        assert_eq!(played.status, 200);
        let second = read_event(&mut stream, &mut headers_seen, &mut buffered).await;
        assert_eq!(second["seq"], json!(1));
        assert_eq!(second["current"]["id"], json!("local:a.mp3"));

        drop(stream);
    }

    #[tokio::test]
    async fn refresh_picks_up_files_added_to_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"x").unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;
        let first = request(addr, "GET", "/api/tracks", &[]).await;
        let parsed: Value = serde_json::from_slice(&first.body).unwrap();
        assert_eq!(parsed["tracks"].as_array().unwrap().len(), 1);

        std::fs::write(dir.path().join("b.mp3"), b"y").unwrap();
        let refreshed = post(addr, "/api/tracks/refresh", &[], "").await;
        assert_eq!(refreshed.status, 200);
        let parsed: Value = serde_json::from_slice(&refreshed.body).unwrap();
        let tracks = parsed["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[1]["id"], json!("local:b.mp3"));

        let played = post(
            addr,
            "/api/intents",
            &[],
            r#"{"kind":"play","id":"local:b.mp3"}"#,
        )
        .await;
        assert_eq!(played.status, 200);
    }

    #[tokio::test]
    async fn a_playing_session_pauses_itself_without_heartbeats() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"x").unwrap();
        let addr =
            start_with_grace(dir.path().to_path_buf(), None, Duration::from_millis(300)).await;

        post(
            addr,
            "/api/intents",
            &[],
            r#"{"kind":"play","id":"local:a.mp3"}"#,
        )
        .await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        let state: Value =
            serde_json::from_slice(&request(addr, "GET", "/api/state", &[]).await.body).unwrap();
        assert_eq!(state["playing"], json!(false));

        post(
            addr,
            "/api/intents",
            &[],
            r#"{"kind":"play","id":"local:a.mp3"}"#,
        )
        .await;
        for _ in 0..5 {
            tokio::time::sleep(Duration::from_millis(60)).await;
            assert_eq!(
                post(addr, "/api/heartbeat", &[], r#"{"position_ms":1}"#)
                    .await
                    .status,
                204
            );
        }
        let state: Value =
            serde_json::from_slice(&request(addr, "GET", "/api/state", &[]).await.body).unwrap();
        assert_eq!(state["playing"], json!(true));
    }

    /// A provider that answers through a throwaway local HTTP responder, so the fake's response
    /// is a real `reqwest::Response` carrying the provider's range semantics.
    struct FakeStreams {
        body: Vec<u8>,
        seen: std::sync::Mutex<Vec<Option<ByteRange>>>,
    }

    #[async_trait::async_trait]
    impl Streams for FakeStreams {
        async fn open_stream(
            &self,
            _track_id: &str,
            _ask: Ask,
            range: Option<ByteRange>,
        ) -> anyhow::Result<StreamResponse> {
            self.seen.lock().unwrap().push(range);
            let _ = rustls::crypto::ring::default_provider().install_default();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let body = self.body.clone();
            tokio::spawn(async move {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = [0u8; 4096];
                let read = stream.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..read]);
                let asked = head
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("range"))
                    .map(|(_, value)| value.trim().to_owned());
                let total = body.len() as u64;
                let (status, extra, slice): (&str, String, &[u8]) = match asked.as_deref() {
                    Some(text) if text.starts_with("bytes=") => {
                        let spec = &text["bytes=".len()..];
                        let (from, to) = spec.split_once('-').unwrap();
                        let start: u64 = from.parse().unwrap();
                        if start >= total {
                            (
                                "416 Range Not Satisfiable",
                                format!("Content-Range: bytes */{total}\r\n"),
                                &[],
                            )
                        } else {
                            let end = match to {
                                "" => total - 1,
                                value => value.parse::<u64>().unwrap().min(total - 1),
                            };
                            (
                                "206 Partial Content",
                                format!("Content-Range: bytes {start}-{end}/{total}\r\n"),
                                &body[start as usize..=end as usize],
                            )
                        }
                    }
                    _ => ("200 OK", String::new(), &body),
                };
                let mut response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: audio/flac\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
                    slice.len()
                )
                .into_bytes();
                response.extend_from_slice(slice);
                stream.write_all(&response).await.ok();
            });
            let client = reqwest::Client::new();
            let mut asking = client.get(format!("http://{addr}/track"));
            if let Some(range) = range {
                asking = asking.header("range", range.header_value());
            }
            let response = asking.send().await?;
            Ok(StreamResponse::from_response(response))
        }

        fn supports_ranges(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn provider_tracks_proxy_through_streams_with_ranges() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("local.mp3"), b"xyz").unwrap();
        let fake = Arc::new(FakeStreams {
            body: b"0123456789".to_vec(),
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let remote = Track {
            id: Some(TrackId::Provider("remote-1".to_owned())),
            name: "Remote Song".to_owned(),
            playable: true,
            ..Track::default()
        };
        let addr = start_with_provider(dir.path().to_path_buf(), fake.clone(), vec![remote]).await;

        let listed = request(addr, "GET", "/api/tracks", &[]).await;
        assert_eq!(listed.status, 200);
        let parsed: Value = serde_json::from_slice(&listed.body).unwrap();
        let tracks = parsed["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 2);
        let remote = tracks
            .iter()
            .find(|track| track["id"] == json!("remote-1"))
            .expect("the provider track is listed");
        assert_eq!(remote["title"], json!("Remote Song"));
        let stream = remote["stream"].as_str().unwrap().to_owned();

        let full = request(addr, "GET", &stream, &[]).await;
        assert_eq!(full.status, 200);
        assert_eq!(full.body, b"0123456789");
        assert_eq!(full.header("content-type"), Some("audio/flac"));
        assert_eq!(full.header("accept-ranges"), Some("bytes"));
        assert_eq!(full.header("content-length"), Some("10"));

        let partial = request(addr, "GET", &stream, &[("range", "bytes=0-3")]).await;
        assert_eq!(partial.status, 206);
        assert_eq!(partial.body, b"0123");
        assert_eq!(partial.header("content-range"), Some("bytes 0-3/10"));
        assert_eq!(partial.header("content-length"), Some("4"));

        let refused = request(addr, "GET", &stream, &[("range", "bytes=10-")]).await;
        assert_eq!(refused.status, 416);
        assert_eq!(refused.header("content-range"), Some("bytes */10"));
        assert!(refused.body.is_empty());

        let suffix = request(addr, "GET", &stream, &[("range", "bytes=-3")]).await;
        assert_eq!(suffix.status, 200);
        assert_eq!(suffix.body, b"0123456789");

        let head = request(addr, "HEAD", &stream, &[]).await;
        assert_eq!(head.status, 200);
        assert_eq!(head.header("content-length"), Some("10"));
        assert!(head.body.is_empty());

        let seen = fake.seen.lock().unwrap();
        assert_eq!(
            seen.as_slice(),
            &[
                None,
                Some(ByteRange {
                    start: 0,
                    end: Some(3)
                }),
                Some(ByteRange {
                    start: 10,
                    end: None
                }),
                None,
                None,
            ]
        );
    }

    #[tokio::test]
    async fn refresh_keeps_provider_tracks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"x").unwrap();
        let fake = Arc::new(FakeStreams {
            body: b"0123456789".to_vec(),
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let remote = Track {
            id: Some(TrackId::Provider("remote-1".to_owned())),
            name: "Remote Song".to_owned(),
            playable: true,
            ..Track::default()
        };
        let addr = start_with_provider(dir.path().to_path_buf(), fake, vec![remote]).await;
        std::fs::write(dir.path().join("b.mp3"), b"y").unwrap();
        let refreshed = post(addr, "/api/tracks/refresh", &[], "").await;
        assert_eq!(refreshed.status, 200);
        let parsed: Value = serde_json::from_slice(&refreshed.body).unwrap();
        let ids: Vec<&str> = parsed["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|track| track["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["local:a.mp3", "local:b.mp3", "remote-1"]);
    }

    #[tokio::test]
    async fn pcm_route_captures_a_local_wav_with_ranges() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tone.wav"), tone_wav()).unwrap();
        let addr = start_capture(dir.path().to_path_buf()).await;
        let token = sign::sign(SECRET, "local:tone.wav", now_unix() + 60);
        let path = format!("/pcm/{token}");

        let full = request(addr, "GET", &path, &[]).await;
        assert_eq!(full.status, 200);
        assert_eq!(full.header("content-type"), Some("audio/wav"));
        assert_eq!(full.header("accept-ranges"), Some("bytes"));
        let total = wav::HEADER_LEN + wav::data_len(Duration::from_millis(250));
        let total_text = total.to_string();
        assert_eq!(full.header("content-length"), Some(total_text.as_str()));
        assert_eq!(full.body.len() as u64, total);
        assert_eq!(&full.body[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(full.body[40..44].try_into().unwrap()),
            (total - 44) as u32
        );
        assert!(full.body[44..].iter().any(|byte| *byte != 0));

        let probe = request(addr, "GET", &path, &[("range", "bytes=0-1")]).await;
        assert_eq!(probe.status, 206);
        assert_eq!(probe.body, b"RI");
        let range_text = format!("bytes 0-1/{total}");
        assert_eq!(probe.header("content-range"), Some(range_text.as_str()));

        let data = request(addr, "GET", &path, &[("range", "bytes=44-99")]).await;
        assert_eq!(data.status, 206);
        assert_eq!(data.body.len(), 56);
        assert_eq!(data.body, &full.body[44..100]);

        let mid_frame = request(addr, "GET", &path, &[("range", "bytes=45-100")]).await;
        assert_eq!(mid_frame.status, 206);
        assert_eq!(mid_frame.body, &full.body[45..101]);

        let seeked = request(addr, "GET", &path, &[("range", "bytes=19444-19451")]).await;
        assert_eq!(seeked.status, 206);
        assert_eq!(seeked.body.len(), 8);
        let seek_range = format!("bytes 19444-19451/{total}");
        assert_eq!(seeked.header("content-range"), Some(seek_range.as_str()));
        assert!(seeked.body.iter().any(|byte| *byte != 0));
        assert_ne!(seeked.body, &full.body[44..52]);

        let past_range = format!("bytes={total}-");
        let past = request(addr, "GET", &path, &[("range", &past_range)]).await;
        assert_eq!(past.status, 416);
        let empty_range = format!("bytes */{total}");
        assert_eq!(past.header("content-range"), Some(empty_range.as_str()));
        assert!(past.body.is_empty());

        let head = request(addr, "HEAD", &path, &[]).await;
        assert_eq!(head.status, 200);
        assert_eq!(head.header("content-length"), Some(total_text.as_str()));
        assert!(head.body.is_empty());

        let bad = format!("/pcm/{}x", token);
        assert_eq!(request(addr, "GET", &bad, &[]).await.status, 403);
    }

    #[tokio::test]
    async fn library_exposes_grouped_metadata_and_serves_signed_covers() {
        let dir = tempfile::tempdir().unwrap();
        let album = dir.path().join("Artist").join("Album (2020)");
        std::fs::create_dir_all(&album).unwrap();
        let art = [0xFF, 0xD8, 0xFF, 0xD9];
        std::fs::write(album.join("cover.jpg"), art).unwrap();
        std::fs::write(album.join("01 - First.wav"), tone_wav()).unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;

        let listed = request(addr, "GET", "/api/library", &[]).await;
        assert_eq!(listed.status, 200);
        let parsed: Value = serde_json::from_slice(&listed.body).unwrap();
        let tracks = parsed["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 1);
        let track = &tracks[0];
        assert_eq!(track["title"], "First");
        assert_eq!(track["artists"], "Artist");
        assert_eq!(track["album"], "Album");
        assert!(track["duration_ms"].as_u64().unwrap() >= 200);
        assert!(
            track["album_id"]
                .as_str()
                .unwrap()
                .starts_with("local-album:")
        );
        assert_eq!(track["artist_ids"].as_array().unwrap().len(), 1);
        let stream = track["stream"].as_str().unwrap();
        assert!(stream.starts_with("/stream/"));

        let albums = parsed["albums"].as_array().unwrap();
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0]["title"], "Album");
        assert_eq!(albums[0]["year"], 2020);
        assert_eq!(albums[0]["track_count"], 1);
        let artists = parsed["artists"].as_array().unwrap();
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0]["name"], "Artist");

        let cover = track["cover"].as_str().unwrap();
        assert!(cover.starts_with("/cover/"));
        let served = request(addr, "GET", cover, &[]).await;
        assert_eq!(served.status, 200);
        assert_eq!(served.header("content-type"), Some("image/jpeg"));
        assert_eq!(served.body, art);
        let head = request(addr, "HEAD", cover, &[]).await;
        assert_eq!(head.status, 200);
        assert_eq!(head.header("content-length"), Some("4"));
        assert!(head.body.is_empty());

        let tampered = format!("{cover}x");
        assert_eq!(request(addr, "GET", &tampered, &[]).await.status, 403);
        let outside = tempfile::tempdir().unwrap();
        let outside_art = outside.path().join("private.jpg");
        std::fs::write(&outside_art, art).unwrap();
        let token = sign::sign(
            SECRET,
            &format!("file://{}", outside_art.display()),
            now_unix() + 60,
        );
        let refused = request(addr, "GET", &format!("/cover/{token}"), &[]).await;
        assert_eq!(refused.status, 403);
    }

    #[tokio::test]
    async fn remote_covers_are_proxied_through_a_signed_link() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = upstream.accept().await.unwrap();
            let mut buffer = [0u8; 2048];
            let _ = stream.read(&mut buffer).await;
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 4\r\nConnection: close\r\n\r\nPNG!",
                )
                .await
                .unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;
        let url = format!("http://{upstream_addr}/art.png");
        let token = sign::sign(SECRET, &url, now_unix() + 60);
        let served = request(addr, "GET", &format!("/cover/{token}"), &[]).await;
        assert_eq!(served.status, 200);
        assert_eq!(served.header("content-type"), Some("image/png"));
        assert_eq!(served.body, b"PNG!");
    }

    #[tokio::test]
    async fn library_actions_persist_pins_and_playlists() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.wav"), tone_wav()).unwrap();
        std::fs::write(dir.path().join("b.wav"), tone_wav()).unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;
        let listed: Value =
            serde_json::from_slice(&request(addr, "GET", "/api/library", &[]).await.body).unwrap();
        let tracks: Vec<String> = listed["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|track| track["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(tracks.len(), 2);
        let album = listed["albums"][0]["id"].as_str().unwrap().to_owned();

        let pinned = post(
            addr,
            "/api/library",
            &[],
            &json!({"kind": "set_pin", "target": "album", "id": album, "pinned": true}).to_string(),
        )
        .await;
        assert_eq!(pinned.status, 200);
        let state: Value = serde_json::from_slice(&pinned.body).unwrap();
        assert_eq!(state["pins"][0]["kind"], "album");
        assert_eq!(state["pins"][0]["id"], album);

        let created = post(
            addr,
            "/api/library",
            &[],
            &json!({"kind": "create_playlist", "name": "Viaje"}).to_string(),
        )
        .await;
        assert_eq!(created.status, 200);
        let state: Value = serde_json::from_slice(&created.body).unwrap();
        let playlist = state["playlists"][0]["id"].as_str().unwrap().to_owned();
        assert_eq!(state["playlists"][0]["name"], "Viaje");

        for track in &tracks {
            let added = post(
                addr,
                "/api/library",
                &[],
                &json!({
                    "kind": "add_to_playlist",
                    "playlist_id": playlist,
                    "track_id": track,
                })
                .to_string(),
            )
            .await;
            assert_eq!(added.status, 200);
        }
        let moved = post(
            addr,
            "/api/library",
            &[],
            &json!({
                "kind": "move_playlist_track",
                "playlist_id": playlist,
                "from": 1,
                "to": 0,
            })
            .to_string(),
        )
        .await;
        let state: Value = serde_json::from_slice(&moved.body).unwrap();
        let ids: Vec<&str> = state["playlists"][0]["track_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| id.as_str().unwrap())
            .collect();
        assert_eq!(ids, [tracks[1].as_str(), tracks[0].as_str()]);

        let removed = post(
            addr,
            "/api/library",
            &[],
            &json!({
                "kind": "remove_from_playlist",
                "playlist_id": playlist,
                "index": 0,
            })
            .to_string(),
        )
        .await;
        let state: Value = serde_json::from_slice(&removed.body).unwrap();
        assert_eq!(state["playlists"][0]["track_ids"], json!([tracks[0]]));

        let deleted = post(
            addr,
            "/api/library",
            &[],
            &json!({"kind": "delete_playlist", "id": playlist}).to_string(),
        )
        .await;
        assert_eq!(deleted.status, 200);
        let state: Value = serde_json::from_slice(&deleted.body).unwrap();
        assert!(state["playlists"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn queue_intents_edit_upcoming_and_record_history() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.wav"), tone_wav()).unwrap();
        std::fs::write(dir.path().join("b.wav"), tone_wav()).unwrap();
        let addr = start(dir.path().to_path_buf(), None).await;
        let listed: Value =
            serde_json::from_slice(&request(addr, "GET", "/api/library", &[]).await.body).unwrap();
        let a = listed["tracks"][0]["id"].as_str().unwrap().to_owned();
        let b = listed["tracks"][1]["id"].as_str().unwrap().to_owned();

        let started = post(
            addr,
            "/api/intents",
            &[],
            &json!({"kind": "play_collection", "ids": [a], "start": 0}).to_string(),
        )
        .await;
        assert_eq!(started.status, 200);
        let snapshot: Value = serde_json::from_slice(&started.body).unwrap();
        assert_eq!(snapshot["current"]["id"], a);

        let queued = post(
            addr,
            "/api/intents",
            &[],
            &json!({"kind": "add_to_queue", "ids": [b]}).to_string(),
        )
        .await;
        let snapshot: Value = serde_json::from_slice(&queued.body).unwrap();
        assert_eq!(snapshot["upcoming"][0]["id"], b);
        let extra = post(
            addr,
            "/api/intents",
            &[],
            &json!({"kind": "add_to_queue", "ids": [a]}).to_string(),
        )
        .await;
        let snapshot: Value = serde_json::from_slice(&extra.body).unwrap();
        assert_eq!(snapshot["upcoming"][0]["id"], b);
        assert_eq!(snapshot["upcoming"][1]["id"], a);

        let moved = post(
            addr,
            "/api/intents",
            &[],
            &json!({"kind": "move_upcoming", "from": 1, "to": 0}).to_string(),
        )
        .await;
        let snapshot: Value = serde_json::from_slice(&moved.body).unwrap();
        assert_eq!(snapshot["upcoming"][0]["id"], a);
        assert_eq!(snapshot["upcoming"][1]["id"], b);

        let removed = post(
            addr,
            "/api/intents",
            &[],
            &json!({"kind": "remove_upcoming", "index": 0}).to_string(),
        )
        .await;
        let snapshot: Value = serde_json::from_slice(&removed.body).unwrap();
        assert_eq!(snapshot["upcoming"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["upcoming"][0]["id"], b);

        let selected = post(
            addr,
            "/api/intents",
            &[],
            &json!({"kind": "select", "position": {"part": "upcoming", "index": 0}}).to_string(),
        )
        .await;
        let snapshot: Value = serde_json::from_slice(&selected.body).unwrap();
        assert_eq!(snapshot["current"]["id"], b);

        let state: Value =
            serde_json::from_slice(&request(addr, "GET", "/api/library", &[]).await.body).unwrap();
        let history: Vec<&str> = state["history"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_str().unwrap())
            .collect();
        assert_eq!(history, [b.as_str(), a.as_str()]);
    }

    #[tokio::test]
    async fn sources_connect_disconnect_and_rescan_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeSource::new());
        let registry = Arc::new(sources::Sources::new(vec![fake]));
        let addr = start_with_sources(dir.path().to_path_buf(), registry.clone()).await;

        let listed: Value =
            serde_json::from_slice(&request(addr, "GET", "/api/library", &[]).await.body).unwrap();
        let youtube = listed["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|source| source["id"] == json!("youtube"))
            .unwrap();
        assert_eq!(youtube["connected"], json!(false));
        assert_eq!(listed["tracks"].as_array().unwrap().len(), 0);

        let guest = registry
            .act("youtube", sources::SourceAction::Guest)
            .await
            .unwrap();
        assert!(guest.connected);
        assert!(guest.guest);
        let refreshed = post(addr, "/api/tracks/refresh", &[], "").await;
        assert_eq!(refreshed.status, 200);
        let connected: Value = serde_json::from_slice(&refreshed.body).unwrap();
        let youtube = connected["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|source| source["id"] == json!("youtube"))
            .unwrap();
        assert_eq!(youtube["connected"], json!(true));
        assert_eq!(youtube["guest"], json!(true));
        let tracks = connected["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0]["id"], json!("youtube:remote-1"));
        assert_eq!(tracks[0]["title"], json!("Remote Song"));
        let playlists = connected["playlists"].as_array().unwrap();
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0]["id"], json!("youtube:playlist-1"));
        assert_eq!(playlists[0]["name"], json!("Remote Playlist"));
        assert_eq!(playlists[0]["source"], json!("youtube"));
        assert_eq!(playlists[0]["track_ids"], json!(["youtube:remote-1"]));

        let played = post(
            addr,
            "/api/intents",
            &[],
            &json!({"kind": "play_collection", "ids": ["youtube:remote-1"], "start": 0})
                .to_string(),
        )
        .await;
        assert_eq!(played.status, 200);

        assert!(
            registry
                .act(
                    "youtube",
                    sources::SourceAction::Secret {
                        secret: "wrong".to_owned(),
                    },
                )
                .await
                .is_err()
        );

        let disconnected = registry
            .act("youtube", sources::SourceAction::Disconnect)
            .await
            .unwrap();
        assert!(!disconnected.connected);
        let refreshed = post(addr, "/api/tracks/refresh", &[], "").await;
        assert_eq!(refreshed.status, 200);
        let disconnected: Value = serde_json::from_slice(&refreshed.body).unwrap();
        assert_eq!(disconnected["tracks"].as_array().unwrap().len(), 0);
        assert_eq!(disconnected["playlists"].as_array().unwrap().len(), 0);
        let youtube = disconnected["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|source| source["id"] == json!("youtube"))
            .unwrap();
        assert_eq!(youtube["connected"], json!(false));

        let signed_in = registry
            .act(
                "youtube",
                sources::SourceAction::Secret {
                    secret: "good-cookie".to_owned(),
                },
            )
            .await
            .unwrap();
        assert!(signed_in.connected);
        assert!(!signed_in.guest);
        assert_eq!(signed_in.account.as_deref(), Some("Test Account"));
        let refreshed = post(addr, "/api/tracks/refresh", &[], "").await;
        assert_eq!(refreshed.status, 200);
        let signed_in: Value = serde_json::from_slice(&refreshed.body).unwrap();
        assert_eq!(signed_in["tracks"].as_array().unwrap().len(), 1);
        assert_eq!(signed_in["playlists"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn resolve_refuses_paths_that_climb_out() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("song.mp3"), b"x").unwrap();
        assert!(resolve(dir.path(), "song.mp3").is_some());
        assert!(resolve(dir.path(), "../song.mp3").is_none());
        assert!(resolve(dir.path(), "/song.mp3").is_none());
        assert!(resolve(dir.path(), "").is_none());
        assert!(resolve(dir.path(), "song.mp3/inside").is_none());
    }
}
