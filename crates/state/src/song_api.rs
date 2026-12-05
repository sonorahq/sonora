use anyhow::Context as _;
use std::{
    collections::HashMap,
    io::{self, Read},
    net::{IpAddr, SocketAddr},
    sync::{Arc, RwLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures::{SinkExt, StreamExt};
use gpui::{App, Context, Entity, Task};
use music::{Lyrics as MusicLyrics, Track};
use serde::Serialize;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufStream},
    net::{TcpListener, TcpStream},
    sync::{broadcast, watch, Mutex},
    task::{JoinHandle, JoinSet},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::server::{Request as WebSocketRequest, create_response},
        http::Version,
        protocol::Role,
    },
};

use crate::{AppSettings, Io, Lyrics, Playback, PlaybackEvent, PlaybackState};

const EVENT_BUFFER: usize = 64;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_ARTWORK_BYTES: usize = 10 * 1024 * 1024;

/// The state of the locally hosted Song API listener.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SongApiStatus {
    Stopped,
    Starting,
    Running { address: String },
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ServerConfig {
    host: String,
    port: u16,
    token: String,
    share_artwork: bool,
}

pub struct SongApi {
    playback: Entity<Playback>,
    lyrics: Entity<Lyrics>,
    settings: Entity<AppSettings>,
    io: Io,
    enabled: bool,
    config: ServerConfig,
    snapshot: SongSnapshot,
    latest: Arc<RwLock<Arc<SongSnapshot>>>,
    artwork_cache: Arc<Mutex<Option<CachedArtwork>>>,
    outgoing: broadcast::Sender<String>,
    status: SongApiStatus,
    status_tx: watch::Sender<SongApiStatus>,
    _status_task: Option<Task<()>>,
    server: Option<JoinHandle<()>>,
}

impl SongApi {
    pub fn new(
        playback: Entity<Playback>,
        lyrics: Entity<Lyrics>,
        settings: Entity<AppSettings>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = snapshot(&playback, &lyrics, cx);
        let latest = Arc::new(RwLock::new(Arc::new(snapshot.clone())));
        let artwork_cache = Arc::new(Mutex::new(None));
        let (outgoing, _) = broadcast::channel(EVENT_BUFFER);
        let (status_tx, mut status_rx) = watch::channel(SongApiStatus::Stopped);

        let status_task = cx.spawn(async move |this, cx| {
            while status_rx.changed().await.is_ok() {
                let status = status_rx.borrow().clone();
                if this
                    .update(cx, |this, cx| {
                        this.status = status;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });

        let config = ServerConfig::from_settings(&settings, cx);
        let mut this = Self {
            playback: playback.clone(),
            lyrics: lyrics.clone(),
            settings: settings.clone(),
            io,
            enabled: false,
            config,
            snapshot,
            latest,
            artwork_cache,
            outgoing,
            status: SongApiStatus::Stopped,
            status_tx,
            _status_task: Some(status_task),
            server: None,
        };

        cx.observe(&playback, |this, _, cx| this.publish(cx))
            .detach();
        cx.subscribe(&playback, |this, _, event: &PlaybackEvent, cx| {
            if matches!(event, PlaybackEvent::Seeked) {
                this.publish_with_hint(Some("seek"), cx);
            }
        })
        .detach();
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.publish(cx)).detach();
        cx.observe(&lyrics, |this, _, cx| this.publish(cx)).detach();
        cx.observe(&settings, |this, _, cx| this.settings_changed(cx))
            .detach();
        cx.on_app_quit(|this, _| {
            if let Some(server) = this.server.take() {
                server.abort();
            }
            async {}
        })
        .detach();

        if settings.read(cx).song_api_auto_start() {
            this.set_enabled(true, cx);
        }
        this
    }

    /// Whether the listener is enabled in this running instance.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn status(&self) -> &SongApiStatus {
        &self.status
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        self.config = ServerConfig::from_settings(&self.settings, cx);
        if enabled {
            self.start();
        } else {
            self.stop();
        }
        cx.notify();
    }

    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let config = ServerConfig::from_settings(&self.settings, cx);
        if config == self.config {
            return;
        }
        self.config = config;
        if self.enabled {
            self.start();
        }
    }

    fn start(&mut self) {
        if let Some(server) = self.server.take() {
            server.abort();
        }

        let config = self.config.clone();
        let latest = self.latest.clone();
        let artwork_cache = self.artwork_cache.clone();
        let share_artwork = config.share_artwork;
        let outgoing = self.outgoing.clone();
        let status = self.status_tx.clone();
        status.send_replace(SongApiStatus::Starting);

        self.server = Some(self.io.spawn(async move {
            let address = match bind_address(&config.host, config.port) {
                Ok(address) => address,
                Err(reason) => {
                    log::error!("song-api: {reason}");
                    status.send_replace(SongApiStatus::Failed(reason));
                    return;
                }
            };
            let listener = match TcpListener::bind(address).await {
                Ok(listener) => listener,
                Err(error) => {
                    let reason = format!("Cannot bind {address}: {error}");
                    log::error!("song-api: {reason}");
                    status.send_replace(SongApiStatus::Failed(reason));
                    return;
                }
            };

            status.send_replace(SongApiStatus::Running {
                address: address.to_string(),
            });
            let mut clients = JoinSet::new();

            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _)) => {
                                let latest = latest.clone();
                                let artwork_cache = artwork_cache.clone();
                                let outgoing = outgoing.clone();
                                let token = config.token.clone();
                                clients.spawn(async move {
                                    if let Err(error) = handle_connection(
                                        stream,
                                        latest,
                                        outgoing,
                                        token,
                                        share_artwork,
                                        artwork_cache,
                                    ).await {
                                        log::debug!("song-api: client disconnected: {error:#}");
                                    }
                                });
                            }
                            Err(error) => {
                                let reason = format!("Listener failed: {error}");
                                log::error!("song-api: {reason}");
                                status.send_replace(SongApiStatus::Failed(reason));
                                return;
                            }
                        }
                    }
                    joined = clients.join_next(), if !clients.is_empty() => {
                        if let Some(Err(error)) = joined {
                            log::debug!("song-api: client task failed: {error}");
                        }
                    }
                }
            }
        }));
    }

    fn stop(&mut self) {
        if let Some(server) = self.server.take() {
            server.abort();
        }
        self.status_tx.send_replace(SongApiStatus::Stopped);
    }

    fn publish(&mut self, cx: &mut Context<Self>) {
        self.publish_with_hint(None, cx);
    }

    fn publish_with_hint(&mut self, hint: Option<&'static str>, cx: &mut Context<Self>) {
        let next = snapshot(&self.playback, &self.lyrics, cx);
        if next == self.snapshot {
            return;
        }

        let event = hint.unwrap_or_else(|| event_for(&self.snapshot, &next));
        self.snapshot = next.clone();

        if let Ok(mut latest) = self.latest.write() {
            *latest = Arc::new(next.clone());
        }

        let message = ApiMessage {
            event,
            server_time_ms: now_ms(),
            data: next,
        };
        match serde_json::to_string(&message) {
            Ok(encoded) => {
                let _ = self.outgoing.send(encoded);
            }
            Err(error) => log::warn!("song-api: cannot encode playback update: {error}"),
        }
    }
}

impl ServerConfig {
    fn from_settings(settings: &Entity<AppSettings>, cx: &App) -> Self {
        let settings = settings.read(cx);
        Self {
            host: settings.song_api_host().to_owned(),
            port: settings.song_api_port(),
            token: settings.song_api_token().to_owned(),
            share_artwork: settings.song_api_share_artwork(),
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct SongSnapshot {
    track: Option<TrackMetadata>,
    playback: PlaybackInfo,
    lyrics: Option<LyricsSnapshot>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct TrackMetadata {
    id: Option<String>,
    title: String,
    artist: String,
    album: String,
    artwork: Option<String>,
    duration_ms: u64,
}

impl From<Track> for TrackMetadata {
    fn from(track: Track) -> Self {
        Self {
            id: track.id.as_ref().map(ToString::to_string),
            title: track.name,
            artist: track.artists.to_string(),
            album: track.album.to_string(),
            artwork: track.cover.map(|cover| cover.to_string()),
            duration_ms: millis(track.duration),
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct PlaybackInfo {
    state: &'static str,
    position_ms: u64,
    duration_ms: u64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct LyricsSnapshot {
    source: String,
    instrumental: bool,
    word_synced: bool,
    content: LyricsContent,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
enum LyricsContent {
    Plain {
        text: String,
        romanized: Option<String>,
    },
    Synced {
        lines: Vec<LineSnapshot>,
    },
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct LineSnapshot {
    start_ms: u64,
    end_ms: Option<u64>,
    text: String,
    romanized: Option<String>,
    words: Vec<WordSnapshot>,
    secondary: Vec<LaneSnapshot>,
    voice: &'static str,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct LaneSnapshot {
    start_ms: u64,
    end_ms: Option<u64>,
    text: String,
    romanized: Option<String>,
    words: Vec<WordSnapshot>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct WordSnapshot {
    start_ms: u64,
    end_ms: u64,
    text: String,
}

#[derive(Serialize)]
struct ApiMessage {
    event: &'static str,
    server_time_ms: u64,
    data: SongSnapshot,
}

fn snapshot(playback: &Entity<Playback>, lyrics: &Entity<Lyrics>, cx: &App) -> SongSnapshot {
    let playback = playback.read(cx);
    let track = playback.shown_track(cx);
    let (position, duration) = playback.shown_time(cx);
    let state = match (track.is_some(), playback.state()) {
        (false, _) => "stopped",
        (_, PlaybackState::Playing) => "playing",
        (_, PlaybackState::Paused) => "paused",
        (_, PlaybackState::Loading) => "loading",
        (_, PlaybackState::Idle) => "stopped",
        (_, PlaybackState::Failed(_)) => "error",
    };
    let lyrics = lyrics.read(cx).current().map(lyrics_snapshot);

    SongSnapshot {
        track: track.map(TrackMetadata::from),
        playback: PlaybackInfo {
            state,
            position_ms: millis(position),
            duration_ms: millis(duration),
        },
        lyrics,
    }
}

fn lyrics_snapshot(hit: &music::LyricsHit) -> LyricsSnapshot {
    let content = match &hit.lyrics {
        MusicLyrics::Plain { text, romanized } => LyricsContent::Plain {
            text: text.clone(),
            romanized: romanized.as_ref().map(|text| text.text.clone()),
        },
        MusicLyrics::Synced { lines } => LyricsContent::Synced {
            lines: lines.iter().map(line_snapshot).collect(),
        },
    };

    LyricsSnapshot {
        source: hit.source.to_owned(),
        instrumental: hit.instrumental,
        word_synced: hit.lyrics.worded(),
        content,
    }
}

fn line_snapshot(line: &music::LyricsLine) -> LineSnapshot {
    LineSnapshot {
        start_ms: millis(line.start),
        end_ms: line.end.map(millis),
        text: line.text.clone(),
        romanized: line.romanized.as_ref().map(|text| text.text.clone()),
        words: line
            .words
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(word_snapshot)
            .collect(),
        secondary: line.secondary.iter().map(lane_snapshot).collect(),
        voice: match line.voice {
            music::Voice::Lead => "lead",
            music::Voice::Counter => "counter",
        },
    }
}

fn lane_snapshot(lane: &music::LyricsLane) -> LaneSnapshot {
    LaneSnapshot {
        start_ms: millis(lane.start),
        end_ms: lane.end.map(millis),
        text: lane.text.clone(),
        romanized: lane.romanized.as_ref().map(|text| text.text.clone()),
        words: lane
            .words
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(word_snapshot)
            .collect(),
    }
}

fn word_snapshot(word: &music::LyricsWord) -> WordSnapshot {
    WordSnapshot {
        start_ms: millis(word.start),
        end_ms: millis(word.end),
        text: word.text.clone(),
    }
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis().min(u64::MAX as u128) as u64
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(millis)
        .unwrap_or_default()
}

fn same_track(left: &Option<TrackMetadata>, right: &Option<TrackMetadata>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
        (Some(left), Some(right)) => match (&left.id, &right.id) {
            (Some(left), Some(right)) => left == right,
            _ => left.title == right.title && left.artist == right.artist,
        },
    }
}

fn event_for(previous: &SongSnapshot, next: &SongSnapshot) -> &'static str {
    if previous.playback.state != "stopped" && next.playback.state == "stopped" {
        return "stop";
    }
    if previous.track.is_some() && next.track.is_none() {
        return "stop";
    }
    if !same_track(&previous.track, &next.track) {
        return "track_changed";
    }
    match (previous.playback.state, next.playback.state) {
        (old, "paused") if old != "paused" => return "pause",
        ("paused", "playing") => return "resume",
        _ => {}
    }
    if previous
        .playback
        .position_ms
        .abs_diff(next.playback.position_ms)
        > 1_200
    {
        return "seek";
    }
    if previous.lyrics != next.lyrics {
        return "lyrics_changed";
    }
    "position"
}

fn bind_address(host: &str, port: u16) -> Result<SocketAddr, String> {
    let ip = host
        .parse::<IpAddr>()
        .map_err(|error| format!("Invalid bind address: {error}"))?;
    if port == 0 {
        return Err("The Song API port must be between 1 and 65535".to_owned());
    }
    Ok(SocketAddr::new(ip, port))
}

fn latest_snapshot(latest: &RwLock<Arc<SongSnapshot>>) -> Arc<SongSnapshot> {
    latest
        .read()
        .map(|snapshot| snapshot.clone())
        .unwrap_or_else(|_| {
            Arc::new(SongSnapshot {
                track: None,
                playback: PlaybackInfo {
                    state: "stopped",
                    position_ms: 0,
                    duration_ms: 0,
                },
                lyrics: None,
            })
        })
}

async fn handle_connection(
    stream: TcpStream,
    latest: Arc<RwLock<Arc<SongSnapshot>>>,
    outgoing: broadcast::Sender<String>,
    token: String,
    share_artwork: bool,
    artwork_cache: Arc<Mutex<Option<CachedArtwork>>>,
) -> anyhow::Result<()> {
    let mut stream = BufStream::new(stream);
    let mut request_line = String::new();
    if stream.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }

    let mut header_bytes = request_line.len();
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let read = stream.read_line(&mut line).await?;
        if read == 0 {
            anyhow::bail!("incomplete HTTP headers");
        }
        header_bytes += read;
        anyhow::ensure!(
            header_bytes <= MAX_HEADER_BYTES,
            "HTTP headers exceed the size limit"
        );
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }

    let mut request = request_line.split_whitespace();
    let method = request.next().unwrap_or_default();
    let target = request.next().unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let query_token = query_value(query, "token");

    if method == "OPTIONS" {
        return Ok(respond(&mut stream, "204 No Content", "application/json", "").await?);
    }

    let header_token = headers
        .get("authorization")
        .and_then(|header| header.strip_prefix("Bearer "));
    if !authorized(&token, header_token, query_token.as_deref()) {
        return Ok(respond(
            &mut stream,
            "401 Unauthorized",
            "application/json",
            r#"{"error":"unauthorized"}"#,
        )
        .await?);
    }

    let websocket = headers
        .get("upgrade")
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    if path == "/ws" && method == "GET" && websocket {
        let mut builder = WebSocketRequest::builder()
            .method(method)
            .uri(target)
            .version(Version::HTTP_11);
        for (name, value) in &headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let request = match builder.body(()) {
            Ok(request) => request,
            Err(_) => {
                return Ok(respond(
                    &mut stream,
                    "400 Bad Request",
                    "application/json",
                    r#"{"error":"invalid_websocket_request"}"#,
                )
                .await?);
            }
        };
        let response = match create_response(&request) {
            Ok(response) => response,
            Err(_) => {
                return Ok(respond(
                    &mut stream,
                    "400 Bad Request",
                    "application/json",
                    r#"{"error":"invalid_websocket_handshake"}"#,
                )
                .await?);
            }
        };
        let mut handshake = format!("{:?} {}\r\n", response.version(), response.status());
        for (name, value) in response.headers() {
            handshake.push_str(name.as_str());
            handshake.push_str(": ");
            handshake.push_str(value.to_str()?);
            handshake.push_str("\r\n");
        }
        handshake.push_str("\r\n");
        stream.write_all(handshake.as_bytes()).await?;
        stream.flush().await?;

        let socket = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
        return serve_websocket(socket, latest, outgoing).await;
    }

    if method != "GET" {
        return Ok(respond(
            &mut stream,
            "405 Method Not Allowed",
            "application/json",
            r#"{"error":"method_not_allowed"}"#,
        )
        .await?);
    }

    if path == "/api/v1/artwork" {
        if !share_artwork {
            return Ok(respond(
                &mut stream,
                "403 Forbidden",
                "application/json",
                r#"{"error":"artwork_sharing_disabled"}"#,
            )
            .await?);
        }
        let source = latest_snapshot(&latest)
            .track
            .as_ref()
            .and_then(|track| track.artwork.clone());
        let Some(source) = source else {
            return Ok(respond(
                &mut stream,
                "404 Not Found",
                "application/json",
                r#"{"error":"artwork_unavailable"}"#,
            )
            .await?);
        };

        return match cached_artwork(&source, &artwork_cache).await {
            Ok(artwork) => {
                respond_bytes(
                    &mut stream,
                    "200 OK",
                    artwork.content_type,
                    artwork.bytes.as_ref(),
                )
                .await?;
                Ok(())
            }
            Err(error) => {
                log::debug!("song-api: cannot share current artwork: {error:#}");
                Ok(respond(
                    &mut stream,
                    "502 Bad Gateway",
                    "application/json",
                    r#"{"error":"artwork_unavailable"}"#,
                )
                .await?)
            }
        };
    }

    let body = match path {
        "/api/v1/current" => serde_json::to_string(&*latest_snapshot(&latest))?,
        "/api/v1/lyrics" => serde_json::to_string(&latest_snapshot(&latest).lyrics)?,
        "/api/v1/health" => r#"{"ok":true}"#.to_owned(),
        _ => {
            return Ok(respond(
                &mut stream,
                "404 Not Found",
                "application/json",
                r#"{"error":"not_found"}"#,
            )
            .await?);
        }
    };
    Ok(respond(
        &mut stream,
        "200 OK",
        "application/json; charset=utf-8",
        &body,
    )
    .await?)
}

#[derive(Clone)]
struct CachedArtwork {
    source: String,
    content_type: &'static str,
    bytes: Arc<[u8]>,
}

async fn cached_artwork(
    source: &str,
    cache: &Mutex<Option<CachedArtwork>>,
) -> anyhow::Result<CachedArtwork> {
    let mut cached = cache.lock().await;
    if let Some(artwork) = cached.as_ref().filter(|artwork| artwork.source == source) {
        return Ok(artwork.clone());
    }

    let artwork = fetch_artwork(source).await?;
    *cached = Some(artwork.clone());
    Ok(artwork)
}

async fn fetch_artwork(source: &str) -> anyhow::Result<CachedArtwork> {
    let url = reqwest::Url::parse(source).context("invalid artwork address")?;
    let bytes = match url.scheme() {
        "file" => {
            let path = url
                .to_file_path()
                .map_err(|_| anyhow::anyhow!("invalid local artwork path"))?;
            tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
                let mut file = std::fs::File::open(path)?;
                let mut bytes = Vec::new();
                file.by_ref()
                    .take((MAX_ARTWORK_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)?;
                anyhow::ensure!(
                    bytes.len() <= MAX_ARTWORK_BYTES,
                    "artwork exceeds the size limit"
                );
                Ok(bytes)
            })
            .await??
        }
        "http" | "https" => {
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()?;
            let mut response = client
                .get(url)
                .send()
                .await
                .map_err(reqwest::Error::without_url)?;
            anyhow::ensure!(
                response.status().is_success(),
                "artwork source returned an unsuccessful status"
            );
            anyhow::ensure!(
                response
                    .content_length()
                    .is_none_or(|length| length <= MAX_ARTWORK_BYTES as u64),
                "artwork exceeds the size limit"
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(reqwest::Error::without_url)?
            {
                anyhow::ensure!(
                    bytes.len().saturating_add(chunk.len()) <= MAX_ARTWORK_BYTES,
                    "artwork exceeds the size limit"
                );
                bytes.extend_from_slice(&chunk);
            }
            bytes
        }
        _ => anyhow::bail!("unsupported artwork address scheme"),
    };

    let content_type = artwork_content_type(&bytes)?;
    Ok(CachedArtwork {
        source: source.to_owned(),
        content_type,
        bytes: bytes.into(),
    })
}

fn artwork_content_type(bytes: &[u8]) -> anyhow::Result<&'static str> {
    Ok(match image::guess_format(bytes)? {
        image::ImageFormat::Jpeg => "image/jpeg",
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Gif => "image/gif",
        image::ImageFormat::WebP => "image/webp",
        image::ImageFormat::Bmp => "image/bmp",
        image::ImageFormat::Tiff => "image/tiff",
        image::ImageFormat::Ico => "image/vnd.microsoft.icon",
        _ => anyhow::bail!("unsupported artwork format"),
    })
}

async fn respond(
    stream: &mut BufStream<TcpStream>,
    status: &str,
    content_type: &str,
    body: &str,
) -> io::Result<()> {
    respond_bytes(stream, status, content_type, body.as_bytes()).await
}

async fn respond_bytes(
    stream: &mut BufStream<TcpStream>,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Headers: Authorization, Content-Type\r\n\
         Access-Control-Allow-Methods: GET, OPTIONS\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

async fn serve_websocket<S>(
    socket: tokio_tungstenite::WebSocketStream<S>,
    latest: Arc<RwLock<Arc<SongSnapshot>>>,
    outgoing: broadcast::Sender<String>,
) -> anyhow::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut sender, mut receiver) = socket.split();
    let mut events = outgoing.subscribe();
    let initial = ApiMessage {
        event: "snapshot",
        server_time_ms: now_ms(),
        data: (*latest_snapshot(&latest)).clone(),
    };
    sender
        .send(Message::Text(serde_json::to_string(&initial)?.into()))
        .await?;

    enum SocketInput {
        Event(Result<String, broadcast::error::RecvError>),
        Client(Option<Result<Message, tokio_tungstenite::tungstenite::Error>>),
    }

    loop {
        let incoming = tokio::select! {
            incoming = events.recv() => SocketInput::Event(incoming),
            incoming = receiver.next() => SocketInput::Client(incoming),
        };

        match incoming {
            SocketInput::Event(Ok(message)) => {
                sender.send(Message::Text(message.into())).await?;
            }
            SocketInput::Event(Err(broadcast::error::RecvError::Lagged(_))) => {
                let current = ApiMessage {
                    event: "snapshot",
                    server_time_ms: now_ms(),
                    data: (*latest_snapshot(&latest)).clone(),
                };
                sender
                    .send(Message::Text(serde_json::to_string(&current)?.into()))
                    .await?;
            }
            SocketInput::Event(Err(broadcast::error::RecvError::Closed)) => break,
            SocketInput::Client(Some(Ok(Message::Ping(payload)))) => {
                sender.send(Message::Pong(payload)).await?;
            }
            SocketInput::Client(Some(Ok(Message::Close(_)))) | SocketInput::Client(None) => break,
            SocketInput::Client(Some(Err(error))) => return Err(error.into()),
            SocketInput::Client(Some(Ok(_))) => {}
        }
    }
    Ok(())
}

fn authorized(expected: &str, header: Option<&str>, query: Option<&str>) -> bool {
    expected.is_empty()
        || header.is_some_and(|value| constant_time_eq(expected.as_bytes(), value.as_bytes()))
        || query.is_some_and(|value| constant_time_eq(expected.as_bytes(), value.as_bytes()))
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        difference |= usize::from(
            left.get(index).copied().unwrap_or_default()
                ^ right.get(index).copied().unwrap_or_default(),
        );
    }
    difference == 0
}

fn query_value(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|part| {
        let (name, value) = part.split_once('=')?;
        (name == key).then(|| percent_decode(value))
    })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                decoded.push(((high << 4) | low) as u8);
                index += 3;
                continue;
            }
        }
        decoded.push(if bytes[index] == b'+' {
            b' '
        } else {
            bytes[index]
        });
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artwork_content_type_accepts_common_image_formats() {
        assert_eq!(
            artwork_content_type(b"\x89PNG\r\n\x1a\n").unwrap(),
            "image/png"
        );
        assert_eq!(artwork_content_type(b"GIF89a").unwrap(), "image/gif");
    }

    #[test]
    fn artwork_content_type_rejects_non_images() {
        assert!(artwork_content_type(b"not an image").is_err());
    }

    #[test]
    fn bind_address_rejects_invalid_ips_and_zero_ports() {
        assert_eq!(
            bind_address("127.0.0.1", 8750).unwrap().to_string(),
            "127.0.0.1:8750"
        );
        assert!(bind_address("localhost", 8750).is_err());
        assert!(bind_address("127.0.0.1", 0).is_err());
    }

    #[test]
    fn synchronized_lyrics_keep_word_timestamps_in_milliseconds() {
        let hit = music::LyricsHit {
            source: "test",
            trust: 1,
            lyrics: MusicLyrics::Synced {
                lines: vec![music::LyricsLine {
                    start: Duration::from_millis(3_000),
                    end: Some(Duration::from_millis(5_000)),
                    text: "hello world".to_owned(),
                    words: Some(vec![
                        music::LyricsWord {
                            start: Duration::from_millis(3_200),
                            end: Duration::from_millis(3_700),
                            text: "hello".to_owned(),
                        },
                        music::LyricsWord {
                            start: Duration::from_millis(3_700),
                            end: Duration::from_millis(4_800),
                            text: "world".to_owned(),
                        },
                    ]),
                    ..Default::default()
                }]
                .into(),
            },
            instrumental: false,
            title: "Test".to_owned(),
            artist: "Artist".to_owned(),
            album: None,
            duration: Some(Duration::from_secs(10)),
            writers: Vec::new(),
        };

        let LyricsContent::Synced { lines } = lyrics_snapshot(&hit).content else {
            panic!("expected synchronized lyrics");
        };
        assert_eq!(lines[0].start_ms, 3_000);
        assert_eq!(lines[0].words[0].start_ms, 3_200);
        assert_eq!(lines[0].words[1].end_ms, 4_800);
    }

    #[test]
    fn authentication_accepts_bearer_and_query_tokens() {
        assert!(authorized("secret", Some("secret"), None));
        assert!(authorized("secret", None, Some("secret")));
        assert!(!authorized("secret", Some("wrong"), None));
        assert!(authorized("", None, None));
    }

    #[test]
    fn authentication_comparison_checks_length_and_content() {
        assert!(constant_time_eq(b"token", b"token"));
        assert!(!constant_time_eq(b"token", b"tokens"));
        assert!(!constant_time_eq(b"token", b"other"));
    }

    #[test]
    fn websocket_query_tokens_are_percent_decoded() {
        assert_eq!(
            query_value("token=a%2Bb%20c", "token").as_deref(),
            Some("a+b c")
        );
    }

    #[test]
    fn websocket_handshake_produces_a_valid_upgrade_response() {
        let request = WebSocketRequest::builder()
            .method("GET")
            .uri("/ws")
            .version(Version::HTTP_11)
            .header("Host", "127.0.0.1:8750")
            .header("Connection", "keep-alive, Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(())
            .unwrap();

        let response = create_response(&request).unwrap();
        assert_eq!(response.status().as_u16(), 101);
        assert_eq!(
            response.headers().get("Sec-WebSocket-Accept").unwrap(),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn event_names_follow_playback_transitions() {
        let empty = SongSnapshot {
            track: None,
            playback: PlaybackInfo {
                state: "stopped",
                position_ms: 0,
                duration_ms: 0,
            },
            lyrics: None,
        };
        let playing = SongSnapshot {
            track: Some(TrackMetadata {
                id: Some("track-1".to_owned()),
                title: "Song".to_owned(),
                artist: "Artist".to_owned(),
                album: "Album".to_owned(),
                artwork: None,
                duration_ms: 180_000,
            }),
            playback: PlaybackInfo {
                state: "playing",
                position_ms: 0,
                duration_ms: 180_000,
            },
            lyrics: None,
        };
        let paused = SongSnapshot {
            playback: PlaybackInfo {
                state: "paused",
                position_ms: 1_000,
                duration_ms: 180_000,
            },
            ..playing.clone()
        };

        assert_eq!(event_for(&empty, &playing), "track_changed");
        assert_eq!(event_for(&playing, &paused), "pause");
        assert_eq!(event_for(&paused, &playing), "resume");
        assert_eq!(event_for(&playing, &empty), "stop");
        let stopped = SongSnapshot {
            playback: PlaybackInfo {
                state: "stopped",
                position_ms: 0,
                duration_ms: 180_000,
            },
            ..playing.clone()
        };
        assert_eq!(event_for(&playing, &stopped), "stop");
        let seeked = SongSnapshot {
            playback: PlaybackInfo {
                state: "playing",
                position_ms: 20_000,
                duration_ms: 180_000,
            },
            ..playing.clone()
        };
        assert_eq!(event_for(&playing, &seeked), "seek");
    }
}
