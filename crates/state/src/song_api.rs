use anyhow::Context as _;
use std::{
    collections::HashMap,
    io::{self, Read},
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex as StdMutex, RwLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures::{SinkExt, StreamExt};
use gpui::{App, Context, Entity, Task};
use music::{Lyrics as MusicLyrics, Track};
use serde::Serialize;
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufStream},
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
const MAX_CLIENTS: usize = 32;
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);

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

/// Owns the listener supervisor and the latest requested configuration.
struct ServerTask {
    commands: watch::Sender<Option<(u64, ServerConfig)>>,
    supervisor: JoinHandle<()>,
}

/// A playback snapshot and the revision at which it was published.
struct Versioned {
    revision: u64,
    snapshot: Arc<SongSnapshot>,
}

type Latest = Arc<RwLock<Versioned>>;
type Update = (u64, String);

pub struct SongApi {
    playback: Entity<Playback>,
    lyrics: Entity<Lyrics>,
    settings: Entity<AppSettings>,
    io: Io,
    enabled: bool,
    config: ServerConfig,
    snapshot: SongSnapshot,
    latest: Latest,
    artwork_cache: Arc<Mutex<Option<CachedArtwork>>>,
    outgoing: broadcast::Sender<Update>,
    revision: u64,
    /// Invalidates status reports from workers superseded by a restart or stop.
    generation: Arc<AtomicU64>,
    /// Serializes generation checks with status changes from start and stop.
    status_lock: Arc<StdMutex<()>>,
    /// Lets artwork sharing change without restarting the listener.
    share_artwork: Arc<AtomicBool>,
    status: SongApiStatus,
    status_tx: watch::Sender<SongApiStatus>,
    _status_task: Option<Task<()>>,
    server: Option<ServerTask>,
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
        let latest = Arc::new(RwLock::new(Versioned {
            revision: 0,
            snapshot: Arc::new(snapshot.clone()),
        }));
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
        let share_artwork = Arc::new(AtomicBool::new(config.share_artwork));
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
            revision: 0,
            generation: Arc::new(AtomicU64::new(0)),
            status_lock: Arc::new(StdMutex::new(())),
            share_artwork,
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
            let server = this.server.take();
            async move {
                if let Some(server) = server {
                    drop(server.commands);
                    let _ = server.supervisor.await;
                }
            }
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

        let relisten = config.host != self.config.host
            || config.port != self.config.port
            || config.token != self.config.token;
        self.share_artwork
            .store(config.share_artwork, Ordering::Relaxed);
        self.config = config;

        if self.enabled && relisten {
            self.start();
        }
    }

    /// Requests a listener restart. A persistent supervisor owns every shutdown wait.
    fn start(&mut self) {
        let generation = {
            let _guard = self
                .status_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            self.status_tx.send_replace(SongApiStatus::Starting);
            generation
        };

        self.share_artwork
            .store(self.config.share_artwork, Ordering::Relaxed);
        let command = Some((generation, self.config.clone()));

        if let Some(server) = &self.server {
            server.commands.send_replace(command);
            return;
        }

        let (commands, receiver) = watch::channel(command);
        let supervisor = self.io.spawn(run_server_supervisor(
            receiver,
            self.latest.clone(),
            self.artwork_cache.clone(),
            self.share_artwork.clone(),
            self.outgoing.clone(),
            self.status_tx.clone(),
            self.generation.clone(),
            self.status_lock.clone(),
        ));
        self.server = Some(ServerTask {
            commands,
            supervisor,
        });
    }

    /// Stops the listener without cancelling the supervisor that owns its shutdown wait.
    fn stop(&mut self) {
        let _guard = self
            .status_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(server) = &self.server {
            server.commands.send_replace(None);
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
        self.revision += 1;
        let revision = self.revision;

        if let Ok(mut latest) = self.latest.write() {
            *latest = Versioned {
                revision,
                snapshot: Arc::new(next.clone()),
            };
        }

        let message = ApiMessage {
            event,
            server_time_ms: now_ms(),
            data: next,
        };
        match serde_json::to_string(&message) {
            Ok(encoded) => {
                let _ = self.outgoing.send((revision, encoded));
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

/// Keeps shutdown ownership outside the replaceable listener task. A newer command is
/// applied only after the previous listener has been aborted and joined.
async fn run_server_supervisor(
    mut commands: watch::Receiver<Option<(u64, ServerConfig)>>,
    latest: Latest,
    artwork_cache: Arc<Mutex<Option<CachedArtwork>>>,
    share_artwork: Arc<AtomicBool>,
    outgoing: broadcast::Sender<Update>,
    status: watch::Sender<SongApiStatus>,
    current_generation: Arc<AtomicU64>,
    status_lock: Arc<StdMutex<()>>,
) {
    enum Event {
        CommandChanged,
        ListenerExited,
    }

    let mut command = commands.borrow_and_update().clone();
    let mut listener: Option<JoinHandle<()>> = None;

    loop {
        if let Some((generation, config)) = command.take() {
            let report = {
                let status = status.clone();
                let current = current_generation.clone();
                let status_lock = status_lock.clone();
                move |value: SongApiStatus| {
                    let _guard = status_lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if current.load(Ordering::SeqCst) == generation {
                        status.send_replace(value);
                    }
                }
            };

            listener = Some(tokio::spawn(run_server(
                config,
                latest.clone(),
                artwork_cache.clone(),
                share_artwork.clone(),
                outgoing.clone(),
                report,
            )));
        }

        let event = if let Some(active) = listener.as_mut() {
            tokio::select! {
                changed = commands.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    Event::CommandChanged
                }
                result = active => {
                    if let Err(error) = result {
                        log::error!("song-api: listener task failed: {error}");
                    }
                    Event::ListenerExited
                }
            }
        } else {
            if commands.changed().await.is_err() {
                break;
            }
            Event::CommandChanged
        };

        match event {
            Event::CommandChanged => {
                command = commands.borrow_and_update().clone();
                if let Some(previous) = listener.take() {
                    previous.abort();
                    let _ = previous.await;
                }
            }
            Event::ListenerExited => {
                listener = None;
            }
        }
    }

    if let Some(listener) = listener {
        listener.abort();
        let _ = listener.await;
    }
}

async fn run_server(
    config: ServerConfig,
    latest: Latest,
    artwork_cache: Arc<Mutex<Option<CachedArtwork>>>,
    share_artwork: Arc<AtomicBool>,
    outgoing: broadcast::Sender<Update>,
    report: impl Fn(SongApiStatus) + Send + 'static,
) {
    let address = match bind_address(&config.host, config.port) {
        Ok(address) => address,
        Err(reason) => {
            log::error!("song-api: {reason}");
            report(SongApiStatus::Failed(reason));
            return;
        }
    };
    let listener = match TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(error) => {
            let reason = format!("Cannot bind {address}: {error}");
            log::error!("song-api: {reason}");
            report(SongApiStatus::Failed(reason));
            return;
        }
    };

    report(SongApiStatus::Running {
        address: address.to_string(),
    });
    let limit = Arc::new(tokio::sync::Semaphore::new(MAX_CLIENTS));
    let mut clients = JoinSet::new();

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, peer)) => {
                        let Ok(permit) = limit.clone().try_acquire_owned() else {
                            continue;
                        };
                        let latest = latest.clone();
                        let artwork_cache = artwork_cache.clone();
                        let share_artwork = share_artwork.clone();
                        let outgoing = outgoing.clone();
                        let token = config.token.clone();
                        let peer_loopback = peer_is_loopback(peer);
                        clients.spawn(async move {
                            let _permit = permit;
                            if let Err(error) = handle_connection(
                                stream,
                                peer_loopback,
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
                        report(SongApiStatus::Failed(reason));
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
    /// The original address is only used internally by the artwork endpoint.
    #[serde(skip)]
    artwork_source: Option<String>,
    duration_ms: u64,
}

impl From<Track> for TrackMetadata {
    fn from(track: Track) -> Self {
        let artwork_source = track.cover.map(|cover| cover.to_string());
        let artwork = artwork_source.as_deref().and_then(public_artwork);

        Self {
            id: track.id.as_ref().map(ToString::to_string),
            title: track.name,
            artist: track.artists.to_string(),
            album: track.album.to_string(),
            artwork,
            artwork_source,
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
    let state = match playback.steered(cx) {
        Some(remote) if remote.state.playing => "playing",
        Some(remote) if remote.state.track.is_some() => "paused",
        Some(_) => "stopped",
        None => match playback.state() {
            PlaybackState::Playing => "playing",
            PlaybackState::Paused => "paused",
            PlaybackState::Loading => "loading",
            PlaybackState::Idle => "stopped",
            PlaybackState::Failed(_) => "error",
        },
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

/// Returns an artwork URL only when it is a plain public HTTP(S) URL with no embedded credentials.
fn public_artwork(source: &str) -> Option<String> {
    let url = reqwest::Url::parse(source).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then(|| source.to_owned())
}

/// Whether a host name identifies this computer's loopback interface.
fn loopback_host(host: &str) -> bool {
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

/// Whether a browser Origin belongs to a page served from this computer.
fn origin_allowed(origin: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(origin) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.host_str().is_some_and(loopback_host)
}

/// Whether the Host header names this computer, preventing DNS-rebinding host names.
fn host_allowed(authority: &str) -> bool {
    let host = match authority.strip_prefix('[') {
        Some(rest) => {
            let Some((host, suffix)) = rest.split_once(']') else {
                return false;
            };
            if !suffix.is_empty() && !suffix.starts_with(':') {
                return false;
            }
            host
        }
        None => authority.split_once(':').map_or(authority, |(host, _)| host),
    };
    loopback_host(host)
}

/// Reads one bounded HTTP header line without buffering bytes beyond the remaining budget.
async fn read_header_line(
    stream: &mut BufStream<TcpStream>,
    line: &mut String,
    budget: usize,
) -> anyhow::Result<usize> {
    let mut total = 0;
    loop {
        let (chunk, complete) = {
            let available = stream.fill_buf().await?;
            if available.is_empty() {
                return Ok(total);
            }
            let length = available
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(available.len(), |index| index + 1);
            anyhow::ensure!(
                length <= budget.saturating_sub(total),
                "HTTP headers exceed the size limit"
            );
            let chunk = available[..length].to_vec();
            let complete = chunk.last() == Some(&b'\n');
            (chunk, complete)
        };
        stream.consume(chunk.len());
        total += chunk.len();
        line.push_str(std::str::from_utf8(&chunk).context("HTTP headers are not valid UTF-8")?);
        if complete {
            return Ok(total);
        }
    }
}

/// Reads the request line and all headers within one shared byte budget.
async fn read_request_head(
    stream: &mut BufStream<TcpStream>,
) -> anyhow::Result<Option<(String, HashMap<String, String>)>> {
    let mut request_line = String::new();
    let read = read_header_line(stream, &mut request_line, MAX_HEADER_BYTES).await?;
    if read == 0 {
        return Ok(None);
    }
    anyhow::ensure!(request_line.ends_with('\n'), "incomplete HTTP request line");

    let mut header_bytes = read;
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let read = read_header_line(
            stream,
            &mut line,
            MAX_HEADER_BYTES - header_bytes,
        )
        .await?;
        anyhow::ensure!(read != 0, "incomplete HTTP headers");
        header_bytes += read;
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }

    Ok(Some((request_line, headers)))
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

fn latest_snapshot(latest: &RwLock<Versioned>) -> Arc<SongSnapshot> {
    latest_versioned(latest).1
}

/// Reads the current snapshot and revision together.
fn latest_versioned(latest: &RwLock<Versioned>) -> (u64, Arc<SongSnapshot>) {
    match latest.read() {
        Ok(latest) => (latest.revision, latest.snapshot.clone()),
        Err(_) => (
            0,
            Arc::new(SongSnapshot {
                track: None,
                playback: PlaybackInfo {
                    state: "stopped",
                    position_ms: 0,
                    duration_ms: 0,
                },
                lyrics: None,
            }),
        ),
    }
}

fn peer_is_loopback(peer: SocketAddr) -> bool {
    match peer.ip() {
        IpAddr::V4(address) => address.is_loopback(),
        IpAddr::V6(address) => {
            address.is_loopback()
                || address
                    .to_ipv4_mapped()
                    .is_some_and(|mapped| mapped.is_loopback())
        }
    }
}

async fn handle_connection(
    stream: TcpStream,
    peer_loopback: bool,
    latest: Latest,
    outgoing: broadcast::Sender<Update>,
    token: String,
    share_artwork: Arc<AtomicBool>,
    artwork_cache: Arc<Mutex<Option<CachedArtwork>>>,
) -> anyhow::Result<()> {
    let mut stream = BufStream::new(stream);
    let head = tokio::time::timeout(HEADER_TIMEOUT, read_request_head(&mut stream))
        .await
        .context("timed out reading HTTP headers")??;
    let Some((request_line, headers)) = head else {
        return Ok(());
    };

    let mut request = request_line.split_whitespace();
    let method = request.next().unwrap_or_default();
    let target = request.next().unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let query_token = query_value(query, "token");

    // Without a token, allow only loopback clients and pages running on this computer.
    if token.is_empty()
        && (!peer_loopback
            || headers
                .get("origin")
                .is_some_and(|origin| !origin_allowed(origin))
            || headers
                .get("host")
                .is_none_or(|host| !host_allowed(host)))
    {
        return Ok(respond(
            &mut stream,
            "403 Forbidden",
            "application/json",
            r#"{"error":"origin_not_allowed"}"#,
        )
        .await?);
    }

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
        tokio::time::timeout(WRITE_TIMEOUT, async {
            stream.write_all(handshake.as_bytes()).await?;
            stream.flush().await
        })
        .await
        .context("timed out writing the WebSocket handshake")??;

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
        if !share_artwork.load(Ordering::Relaxed) {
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
            .and_then(|track| track.artwork_source.clone());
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
    let bytes = match source.strip_prefix("file://") {
        Some(path) => {
            // Local artwork addresses are literal paths, not escaped URLs.
            let path = std::path::PathBuf::from(path);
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
        None => {
            let url = reqwest::Url::parse(source).context("invalid artwork address")?;
            anyhow::ensure!(
                matches!(url.scheme(), "http" | "https"),
                "unsupported artwork address scheme"
            );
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
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    tokio::time::timeout(WRITE_TIMEOUT, async {
        stream.write_all(header.as_bytes()).await?;
        stream.write_all(body).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "timed out writing an HTTP response"))?
}

/// Sends one WebSocket message, dropping clients that stop reading for too long.
async fn send_within<S>(sender: &mut S, message: Message) -> anyhow::Result<()>
where
    S: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    tokio::time::timeout(WRITE_TIMEOUT, sender.send(message))
        .await
        .context("timed out writing to a WebSocket client")??;
    Ok(())
}

/// Streams updates without allowing buffered events to roll a client back behind its snapshot.
async fn serve_websocket<S>(
    socket: tokio_tungstenite::WebSocketStream<S>,
    latest: Latest,
    outgoing: broadcast::Sender<Update>,
) -> anyhow::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut sender, mut receiver) = socket.split();
    // Subscribe before reading the snapshot so no update can fall between those operations.
    let mut events = outgoing.subscribe();
    let (mut seen, snapshot) = latest_versioned(&latest);
    let initial = ApiMessage {
        event: "snapshot",
        server_time_ms: now_ms(),
        data: (*snapshot).clone(),
    };
    send_within(
        &mut sender,
        Message::Text(serde_json::to_string(&initial)?.into()),
    )
    .await?;

    enum SocketInput {
        Event(Result<Update, broadcast::error::RecvError>),
        Client(Option<Result<Message, tokio_tungstenite::tungstenite::Error>>),
    }

    loop {
        let incoming = tokio::select! {
            incoming = events.recv() => SocketInput::Event(incoming),
            incoming = receiver.next() => SocketInput::Client(incoming),
        };

        match incoming {
            SocketInput::Event(Ok((revision, message))) => {
                if revision <= seen {
                    continue;
                }
                seen = revision;
                send_within(&mut sender, Message::Text(message.into())).await?;
            }
            SocketInput::Event(Err(broadcast::error::RecvError::Lagged(_))) => {
                let (revision, snapshot) = latest_versioned(&latest);
                seen = revision;
                let current = ApiMessage {
                    event: "snapshot",
                    server_time_ms: now_ms(),
                    data: (*snapshot).clone(),
                };
                send_within(
                    &mut sender,
                    Message::Text(serde_json::to_string(&current)?.into()),
                )
                .await?;
            }
            SocketInput::Event(Err(broadcast::error::RecvError::Closed)) => break,
            SocketInput::Client(Some(Ok(Message::Ping(payload)))) => {
                send_within(&mut sender, Message::Pong(payload)).await?;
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
                artwork_source: None,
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

    #[test]
    fn tokenless_mode_recognizes_loopback_peers() {
        for address in [
            "127.0.0.1:8750",
            "[::1]:8750",
            "[::ffff:127.0.0.1]:8750",
        ] {
            assert!(
                peer_is_loopback(address.parse().unwrap()),
                "{address} should be loopback"
            );
        }

        assert!(!peer_is_loopback("192.0.2.1:8750".parse().unwrap()));
        assert!(!peer_is_loopback("[2001:db8::1]:8750".parse().unwrap()));
    }
}
