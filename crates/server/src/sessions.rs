//! Sonora Sessions from the web server: one WebSocket to the sessions server, one room at a
//! time, with the room's playback applied to the same [`Session`] every browser drives.
//!
//! A web server is one listener: browsers on this server share its room membership, and each
//! session state the server shares is built from the core session's current track and upcoming
//! queue. The provider's own ids travel in the native track shape, unscoped, so the desktop app
//! and the web shell can hear each other when both listen on YouTube Music.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::{SinkExt as _, StreamExt as _};
use music::{Track, TrackId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use server_core::{Intent, Session, Snapshot};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

use crate::clients::bump;
use crate::library::Library;
use crate::sources::Sources;

/// The server the native app uses when nothing overrides it.
pub const OFFICIAL: &str = "wss://sessions.sonorahq.org/ws";
/// Where another server can be named, as the desktop app's own variable does.
const VARIABLE: &str = "SONORA_SESSION_SERVER";
/// The sessions wire protocol this server speaks.
const VERSION: u32 = 1;
/// How many digits a session code has.
const CODE_LENGTH: usize = 6;
/// How often the server asks for the sessions clock, which also keeps the socket alive.
const PING: Duration = Duration::from_secs(5);
/// How long opening the socket may take.
const CONNECT: Duration = Duration::from_secs(10);
/// How many reconnects a joined room tries before giving up.
const RETRIES: u32 = 8;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Shared {
    #[serde(default)]
    track: Option<Carried>,
    #[serde(default)]
    upcoming: Vec<Carried>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    queued: Vec<usize>,
    playing: bool,
    #[serde(default)]
    position: u64,
    #[serde(default)]
    at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Carried {
    #[serde(flatten)]
    track: Track,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct Member {
    id: String,
    name: String,
    #[serde(default)]
    image: Option<String>,
    host: bool,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    features: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Reply {
    Joined {
        code: String,
        provider: String,
        #[serde(default)]
        #[allow(dead_code)]
        needs: Vec<String>,
        you: String,
        members: Vec<Member>,
        #[serde(default)]
        state: Option<Shared>,
    },
    Members {
        members: Vec<Member>,
        #[serde(default)]
        #[allow(dead_code)]
        needs: Vec<String>,
    },
    State {
        state: Shared,
        by: String,
        #[serde(default)]
        seq: u64,
    },
    Pong {
        #[serde(default)]
        #[allow(dead_code)]
        t: u64,
        #[serde(default)]
        #[allow(dead_code)]
        now: u64,
    },
    Ended,
    Kicked,
    Error {
        reason: String,
        #[serde(default)]
        #[allow(dead_code)]
        provider: Option<String>,
    },
}

#[derive(Clone)]
struct Room {
    code: String,
    provider: String,
    you: String,
    members: Vec<Member>,
    hosting: bool,
}

struct State {
    link: Option<mpsc::UnboundedSender<String>>,
    room: Option<Room>,
    asking: bool,
    reconnecting: bool,
    error: Option<String>,
    pending_client: Option<String>,
    seq: u64,
    echoed: u64,
    shared: Option<Shared>,
    seek: Option<(u64, u64)>,
    next_seek: u64,
    known_seq: u64,
    known_generation: u64,
    base: Option<(Instant, u64, bool)>,
    retries: u32,
}

/// The web server's one Sonora Session. Cheap to share through `Arc`.
pub struct Sessions {
    session: Arc<Session>,
    catalog: Arc<Mutex<Library>>,
    sources: Option<Arc<Sources>>,
    owner: Arc<Mutex<Option<String>>>,
    updates: Arc<watch::Sender<u64>>,
    state: Mutex<State>,
}

impl Sessions {
    /// Builds the manager and starts its half-second playback reporter.
    pub fn new(
        session: Arc<Session>,
        catalog: Arc<Mutex<Library>>,
        sources: Option<Arc<Sources>>,
        owner: Arc<Mutex<Option<String>>>,
        updates: Arc<watch::Sender<u64>>,
    ) -> Arc<Self> {
        let sessions = Arc::new(Self {
            session,
            catalog,
            sources,
            owner,
            updates,
            state: Mutex::new(State {
                link: None,
                room: None,
                asking: false,
                reconnecting: false,
                error: None,
                pending_client: None,
                seq: 0,
                echoed: 0,
                shared: None,
                seek: None,
                next_seek: 0,
                known_seq: 0,
                known_generation: 0,
                base: None,
                retries: 0,
            }),
        });
        let weak = Arc::downgrade(&sessions);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(500));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                let Some(this) = weak.upgrade() else {
                    break;
                };
                this.tick();
            }
        });
        sessions
    }

    /// The JSON the web shell reads for its Sessions sheet.
    pub fn status_value(&self) -> Value {
        let available = self.provider().is_some();
        let state = self.lock();
        let room = state.room.as_ref();
        let members: Vec<Value> = room
            .map(|room| {
                room.members
                    .iter()
                    .map(|member| {
                        json!({
                            "id": member.id,
                            "name": member.name,
                            "image": member.image,
                            "host": member.host,
                            "you": member.id == room.you,
                            "provider": member.provider,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        json!({
            "available": available,
            "server": self.server_url(),
            "asking": state.asking,
            "reconnecting": state.reconnecting,
            "error": state.error,
            "code": room.map(|room| room.code.clone()),
            "provider": room.map(|room| room.provider.clone()),
            "hosting": room.map(|room| room.hosting).unwrap_or(false),
            "you": room.map(|room| room.you.clone()),
            "members": members,
        })
    }

    /// The position a remote member asked this room to play from, with a serial the page uses to
    /// apply it once.
    pub fn seek_value(&self) -> Option<Value> {
        let state = self.lock();
        state
            .seek
            .map(|(id, position_ms)| json!({"id": id, "position_ms": position_ms}))
    }

    /// Starts a session on the signed-in source, naming this listener's account.
    pub fn start(self: &Arc<Self>, client: Option<String>) -> Result<(), String> {
        let (provider, account) = self.provider().ok_or_else(|| "unavailable".to_owned())?;
        let name = account.unwrap_or_else(|| "Sonora web".to_owned());
        let request = json!({
            "type": "create",
            "version": VERSION,
            "name": name,
            "image": Value::Null,
            "provider": provider,
            "features": [],
        });
        self.open(request, client)
    }

    /// Joins the room `code` names on the signed-in source.
    pub fn join(self: &Arc<Self>, code: &str, client: Option<String>) -> Result<(), String> {
        let code: String = code.trim().to_owned();
        if code.len() != CODE_LENGTH || !code.chars().all(|ch| ch.is_ascii_digit()) {
            return Err("invalid_code".to_owned());
        }
        let (provider, account) = self.provider().ok_or_else(|| "unavailable".to_owned())?;
        let name = account.unwrap_or_else(|| "Sonora web".to_owned());
        if self.lock().room.is_some() {
            self.leave();
        }
        let request = json!({
            "type": "join",
            "version": VERSION,
            "code": code,
            "name": name,
            "image": Value::Null,
            "providers": [provider],
            "provider": provider,
            "features": [],
        });
        self.open(request, client)
    }

    /// Leaves the room, which ends it for everyone when this listener hosts it.
    pub fn leave(&self) {
        {
            let mut state = self.lock();
            if state.room.is_none() && !state.asking {
                return;
            }
            if let Some(link) = &state.link {
                let _ = link.send(json!({"type": "leave"}).to_string());
            }
            state.room = None;
            state.link = None;
            state.asking = false;
            state.reconnecting = false;
            state.pending_client = None;
            state.shared = None;
            state.error = None;
            state.retries = 0;
            state.seek = None;
        }
        bump(&self.updates);
    }

    /// Removes a member from the room this listener hosts.
    pub fn kick(&self, member: &str) {
        let state = self.lock();
        if state
            .room
            .as_ref()
            .is_some_and(|room| room.hosting && !member.trim().is_empty())
            && let Some(link) = &state.link
        {
            let _ = link.send(json!({"type": "kick", "member": member}).to_string());
        }
    }

    fn open(self: &Arc<Self>, request: Value, client: Option<String>) -> Result<(), String> {
        let rx = {
            let mut state = self.lock();
            if state.asking {
                return Err("busy".to_owned());
            }
            if state.room.is_some() {
                return Err("already_in_session".to_owned());
            }
            state.asking = true;
            state.reconnecting = false;
            state.error = None;
            state.pending_client = client;
            state.shared = None;
            state.seq = 0;
            state.echoed = 0;
            state.retries = 0;
            state.link = None;
            let (tx, rx) = mpsc::unbounded_channel();
            state.link = Some(tx);
            rx
        };
        bump(&self.updates);
        let first = request.to_string();
        let owner = Arc::clone(self);
        tokio::spawn(async move {
            owner.run_link(first, rx).await;
        });
        Ok(())
    }

    async fn run_link(self: Arc<Self>, first: String, mut rx: mpsc::UnboundedReceiver<String>) {
        let mut pending_first = Some(first);
        let mut retries = 0u32;
        loop {
            let url = self.server_url();
            let connected =
                tokio::time::timeout(CONNECT, tokio_tungstenite::connect_async(url.as_str())).await;
            let socket = match connected {
                Ok(Ok((socket, _))) => socket,
                _ => {
                    if let Some((request, wait)) = self.link_lost() {
                        pending_first = Some(request);
                        retries = retries.saturating_add(1);
                        if retries > RETRIES {
                            self.reset("unreachable");
                            return;
                        }
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    return;
                }
            };
            let (mut sink, mut stream) = socket.split();
            if let Some(first) = pending_first.take()
                && sink.send(Message::Text(first.into())).await.is_err()
            {
                if let Some((request, wait)) = self.link_lost() {
                    pending_first = Some(request);
                    tokio::time::sleep(wait).await;
                    continue;
                }
                return;
            }
            let mut ping = tokio::time::interval(PING);
            ping.tick().await;
            loop {
                tokio::select! {
                    outgoing = rx.recv() => match outgoing {
                        Some(text) => {
                            if sink.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                        }
                        None => {
                            let _ = sink.close().await;
                            return;
                        }
                    },
                    incoming = stream.next() => match incoming {
                        Some(Ok(Message::Text(text))) => self.on_text(&text),
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                        Some(Ok(_)) => {}
                    },
                    _ = ping.tick() => {
                        let ping = json!({"type": "ping", "t": now_ms()}).to_string();
                        if sink.send(Message::Text(ping.into())).await.is_err() {
                            break;
                        }
                    }
                }
            }
            if let Some((request, wait)) = self.link_lost() {
                pending_first = Some(request);
                tokio::time::sleep(wait).await;
                continue;
            }
            return;
        }
    }

    /// Called when a socket dies. A room is retried with a fresh join; a start or join that
    /// never landed is reported and let go.
    fn link_lost(&self) -> Option<(String, Duration)> {
        let room = {
            let mut state = self.lock();
            if let Some(room) = state.room.clone() {
                state.asking = false;
                state.reconnecting = true;
                state.retries = state.retries.saturating_add(1);
                let wait = Duration::from_secs((1u64 << (state.retries - 1).min(4)).max(1));
                Some((room, wait))
            } else {
                if state.asking {
                    state.asking = false;
                    state.link = None;
                    state.error = Some("unreachable".to_owned());
                    drop(state);
                    bump(&self.updates);
                }
                return None;
            }
        };
        let (room, wait) = room?;
        if self.lock().retries > RETRIES {
            self.reset("lost");
            return None;
        }
        let Some((provider, account)) = self.provider() else {
            self.reset("unavailable");
            return None;
        };
        let name = account.unwrap_or_else(|| "Sonora web".to_owned());
        let request = json!({
            "type": "join",
            "version": VERSION,
            "code": room.code,
            "name": name,
            "image": Value::Null,
            "providers": [provider],
            "provider": provider,
            "features": [],
        });
        bump(&self.updates);
        Some((request.to_string(), wait))
    }

    fn on_text(&self, text: &str) {
        match serde_json::from_str::<Reply>(text) {
            Ok(reply) => self.on_reply(reply),
            Err(error) => log::warn!("sessions: unreadable reply: {error}"),
        }
    }

    fn on_reply(&self, reply: Reply) {
        match reply {
            Reply::Joined {
                code,
                provider,
                needs: _,
                you,
                members,
                state: shared,
            } => {
                let hosting = members.iter().any(|member| member.id == you && member.host);
                let pending = {
                    let mut state = self.lock();
                    state.asking = false;
                    state.reconnecting = false;
                    state.retries = 0;
                    state.error = None;
                    let pending = state.pending_client.take();
                    state.room = Some(Room {
                        code,
                        provider,
                        you,
                        members,
                        hosting,
                    });
                    state.echoed = state.seq;
                    pending
                };
                if let Some(client) = pending {
                    set_owner(&self.owner, Some(client));
                }
                match shared {
                    Some(shared) if shared.track.is_some() => self.apply_remote(shared),
                    _ => {
                        let snapshot = self.session.snapshot();
                        self.publish_snapshot_at(&snapshot, snapshot.position_ms, Instant::now());
                    }
                }
                bump(&self.updates);
            }
            Reply::Members { members, needs: _ } => {
                let mut state = self.lock();
                if let Some(room) = &mut state.room {
                    room.hosting = members
                        .iter()
                        .any(|member| member.id == room.you && member.host);
                    room.members = members;
                }
                drop(state);
                bump(&self.updates);
            }
            Reply::State {
                state: shared,
                by,
                seq,
            } => {
                let mine = {
                    let mut state = self.lock();
                    match state.room.as_ref().map(|room| room.you.as_str()) {
                        Some(you) if you == by.as_str() => {
                            state.echoed = state.echoed.max(seq);
                            state.shared = Some(shared.clone());
                            true
                        }
                        _ => false,
                    }
                };
                if !mine {
                    self.apply_remote(shared);
                }
            }
            Reply::Pong { .. } => {}
            Reply::Ended => self.reset("ended"),
            Reply::Kicked => self.reset("kicked"),
            Reply::Error {
                reason,
                provider: _,
            } => {
                let was_asking = {
                    let state = self.lock();
                    state.asking || state.reconnecting || state.room.is_none()
                };
                if was_asking {
                    self.reset(&reason);
                } else {
                    log::warn!("sessions: the server refused a request: {reason}");
                }
            }
        }
    }

    /// Applies what another member shared to the core playback session.
    fn apply_remote(&self, shared: Shared) {
        let Some((provider, _)) = self.provider() else {
            return;
        };
        let room_provider = self
            .lock()
            .room
            .as_ref()
            .map(|room| room.provider.clone())
            .unwrap_or_else(|| provider.clone());
        if room_provider != provider {
            return;
        }
        let current_id = shared
            .track
            .as_ref()
            .and_then(|carried| self.scoped_id(&provider, &room_provider, carried));
        let snapshot = self.session.snapshot();
        if let Some(current_id) = current_id {
            let same_current = snapshot
                .current
                .as_ref()
                .and_then(|entry| entry.id.as_ref())
                == Some(&current_id);
            if !same_current {
                let mut ids = vec![current_id];
                let mut seen = HashSet::new();
                seen.insert(ids[0].clone());
                for carried in &shared.upcoming {
                    if let Some(id) = self.scoped_id(&provider, &room_provider, carried)
                        && seen.insert(id.clone())
                    {
                        ids.push(id);
                    }
                }
                if self
                    .session
                    .apply(Intent::PlayCollection { ids, start: 0 })
                    .is_ok()
                    && !shared.playing
                {
                    let _ = self.session.apply(Intent::Pause);
                }
            } else {
                let now = self.session.snapshot();
                if shared.playing && !now.playing {
                    let _ = self.session.apply(Intent::Resume);
                } else if !shared.playing && now.playing {
                    let _ = self.session.apply(Intent::Pause);
                }
            }
            self.session.heartbeat(shared.position);
        } else if snapshot.playing {
            let _ = self.session.apply(Intent::Pause);
        }
        let final_snapshot = self.session.snapshot();
        let mut state = self.lock();
        if state.room.is_none() {
            return;
        }
        state.next_seek = state.next_seek.wrapping_add(1);
        state.seek = Some((state.next_seek, shared.position));
        state.shared = Some(shared.clone());
        state.known_seq = final_snapshot.seq;
        state.known_generation = final_snapshot.generation;
        state.base = Some((Instant::now(), shared.position, shared.playing));
        drop(state);
        bump(&self.updates);
    }

    /// Publishes local playback changes and seeks, while leaving positions another member just
    /// set alone.
    fn tick(&self) {
        let ready = {
            let state = self.lock();
            state.room.is_some() && state.link.is_some() && !state.asking && !state.reconnecting
        };
        if !ready {
            return;
        }
        let snapshot = self.session.snapshot();
        let now = Instant::now();
        let position = {
            let mut state = self.lock();
            if state.room.is_none() || state.link.is_none() || state.asking || state.reconnecting {
                return;
            }
            if snapshot.seq != state.known_seq {
                let position = match state.base {
                    Some((since, pos, playing))
                        if snapshot.generation == state.known_generation
                            && snapshot.position_ms == pos =>
                    {
                        if playing {
                            pos.saturating_add(now.duration_since(since).as_millis() as u64)
                        } else {
                            pos
                        }
                    }
                    _ => snapshot.position_ms,
                };
                state.known_seq = snapshot.seq;
                state.known_generation = snapshot.generation;
                Some(position)
            } else if let Some((since, pos, playing)) = state.base {
                let expected = if playing {
                    pos.saturating_add(now.duration_since(since).as_millis() as u64)
                } else {
                    pos
                };
                if snapshot.position_ms != pos {
                    let jumped = snapshot.position_ms.abs_diff(expected) > 1_500;
                    state.base = Some((now, snapshot.position_ms, snapshot.playing));
                    jumped.then_some(snapshot.position_ms)
                } else if snapshot.playing != playing {
                    state.base = Some((now, expected, snapshot.playing));
                    Some(expected)
                } else {
                    None
                }
            } else {
                state.base = Some((now, snapshot.position_ms, snapshot.playing));
                Some(snapshot.position_ms)
            }
        };
        if let Some(position) = position {
            self.publish_snapshot_at(&snapshot, position, now);
        }
    }

    fn publish_snapshot_at(&self, snapshot: &Snapshot, position: u64, now: Instant) {
        let shared = self.shared_from_snapshot(snapshot, position);
        let mut state = self.lock();
        if state.room.is_none() || state.link.is_none() {
            return;
        }
        state.seq = state.seq.wrapping_add(1);
        let seq = state.seq;
        let text = json!({"type": "state", "state": shared, "seq": seq}).to_string();
        let Some(link) = &state.link else {
            return;
        };
        if link.send(text).is_err() {
            return;
        }
        state.shared = Some(shared);
        state.known_seq = snapshot.seq;
        state.known_generation = snapshot.generation;
        state.base = Some((now, position, snapshot.playing));
    }

    fn shared_from_snapshot(&self, snapshot: &Snapshot, position: u64) -> Shared {
        let Some((provider, _)) = self.provider() else {
            return Shared {
                track: None,
                upcoming: Vec::new(),
                queued: Vec::new(),
                playing: snapshot.playing,
                position,
                at: 0,
            };
        };
        let carry = |id: &Option<TrackId>| -> Option<Carried> {
            let id = id.as_ref()?;
            let track = self.carried_track(&provider, id)?;
            Some(Carried {
                track,
                provider: Some(provider.clone()),
            })
        };
        let track = snapshot.current.as_ref().and_then(|entry| carry(&entry.id));
        let upcoming = snapshot
            .upcoming
            .iter()
            .filter_map(|entry| carry(&entry.id))
            .collect();
        Shared {
            track,
            upcoming,
            queued: Vec::new(),
            playing: snapshot.playing,
            position,
            at: 0,
        }
    }

    /// One of our scoped provider tracks with its provider's own id and an unscoped native body.
    fn carried_track(&self, provider: &str, id: &TrackId) -> Option<Track> {
        let TrackId::Provider(text) = id else {
            return None;
        };
        let raw = text.strip_prefix(&format!("{provider}:"))?;
        let mut track = self.find_track(id)?;
        track.id = Some(TrackId::Provider(raw.to_owned()));
        Some(track)
    }

    /// A track another member shared, scoped back to this server's library when it has it.
    fn scoped_id(&self, provider: &str, room_provider: &str, carried: &Carried) -> Option<TrackId> {
        let slug = carried.provider.as_deref().unwrap_or(room_provider);
        if slug != provider {
            return None;
        }
        let raw = carried.track.id.as_ref()?.to_string();
        if raw.starts_with("local:") || raw.starts_with("station:") {
            return None;
        }
        let id = if raw.starts_with(&format!("{provider}:")) {
            TrackId::Provider(raw)
        } else {
            TrackId::Provider(format!("{provider}:{raw}"))
        };
        self.find_track(&id).map(|_| id)
    }

    fn find_track(&self, id: &TrackId) -> Option<Track> {
        let library = self
            .catalog
            .lock()
            .unwrap_or_else(|poisoned: PoisonError<_>| poisoned.into_inner());
        library
            .tracks
            .iter()
            .find(|track| track.id.as_ref() == Some(id))
            .cloned()
    }

    /// The signed-in source sessions can play from, with the account name when there is one.
    fn provider(&self) -> Option<(String, Option<String>)> {
        let sources = self.sources.as_ref()?;
        sources
            .statuses()
            .into_iter()
            .find(|status| status.connected)
            .map(|status| (status.id.to_owned(), status.account))
    }

    fn server_url(&self) -> String {
        let typed = std::env::var(VARIABLE).unwrap_or_else(|_| OFFICIAL.to_owned());
        socket(&typed).unwrap_or_else(|| OFFICIAL.to_owned())
    }

    fn reset(&self, error: &str) {
        {
            let mut state = self.lock();
            state.room = None;
            state.link = None;
            state.asking = false;
            state.reconnecting = false;
            state.pending_client = None;
            state.shared = None;
            state.seek = None;
            state.retries = 0;
            state.error = Some(error.to_owned());
        }
        bump(&self.updates);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn socket(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return None;
    }
    let mut written = if typed.contains("://") {
        typed.to_owned()
    } else {
        format!("wss://{typed}")
    };
    if let Some((scheme, rest)) = written.split_once("://") {
        match scheme {
            "http" => written = format!("ws://{rest}"),
            "https" => written = format!("wss://{rest}"),
            "ws" | "wss" => {}
            _ => return None,
        }
    }
    let after = written.split_once("://")?.1;
    let host_end = after.find('/').unwrap_or(after.len());
    if host_end == 0 {
        return None;
    }
    let path = &after[host_end..];
    if path.is_empty() || path == "/" {
        written.push_str("/ws");
    }
    Some(written)
}

fn set_owner(owner: &Arc<Mutex<Option<String>>>, value: Option<String>) {
    let mut guard = owner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = value;
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}
