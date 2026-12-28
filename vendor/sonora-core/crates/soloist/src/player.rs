//! Runs the paired Soloist daemon and plays through its local WebSocket. Sonora's queue picks
//! every song. [`super::desk`] decides what Soloist hears, and this module keeps the daemon, the
//! connection and the Connect starts going.

use std::ffi::OsStr;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, ensure};
use futures::future::BoxFuture;
use futures::{SinkExt as _, StreamExt as _};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::daemon::{Daemon, RUNNING, launch};
use super::desk::{Bridge, Desk, Order, Write, Written};
use super::{binary, data, key, prefs, recheck};
use music::connect::{Collection, QueueWindow, Repeat};
use music::{PlaybackConfig, PlaybackEvent, PlaybackEvents, Player, TrackId};

/// How often the port file is looked for while the daemon starts.
const CONNECT_POLL: Duration = Duration::from_millis(250);
/// The file Soloist writes its WebSocket port to inside the data folder.
const PORT_FILE: &str = "ws.port";

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Writing = BoxFuture<'static, (u64, Written)>;

/// Starts Soloist and stops it when the player is dropped. `bridge` starts songs inside their
/// album or playlist through the provider's Connect session.
pub fn start(
    username: &str,
    config: &PlaybackConfig,
    bridge: Arc<dyn Bridge>,
) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
    let (stop, stopped) = oneshot::channel();
    let (orders, ordered) = mpsc::unbounded_channel();
    let (events, heard) = mpsc::unbounded_channel();
    let username = username.to_owned();
    let normalisation = config.tuning.normalisation;
    let gapless = config.tuning.gapless;
    let quality = config.tuning.ask.quality;
    let interval = config.position_interval;
    let volume = level(config.gain);
    let thread = std::thread::Builder::new()
        .name("soloist".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => return log::error!("soloist: cannot build its runtime: {error}"),
            };
            runtime.block_on(async move {
                let mut stopped = stopped;
                let _running = tokio::select! {
                    biased;
                    _ = &mut stopped => return,
                    running = RUNNING.lock() => running,
                };
                let Some(key) = key().filter(|_| super::set_up_for(&username)) else {
                    recheck();
                    events.send(PlaybackEvent::Refused).ok();
                    return;
                };
                let data = data();
                if let Err(error) = prefs::write(&data, normalisation, gapless, quality) {
                    log::warn!("soloist: cannot write the audio settings: {error:#}");
                }
                let desk = Desk::new(events.clone(), bridge.clone(), volume);
                let volume = volume.to_string();
                let host = loopback();
                let address = format!("{host}:0");
                let flags = [
                    "--cache-size",
                    "512",
                    "--initial-volume",
                    &volume,
                    "--ws",
                    &address,
                ]
                .map(OsStr::new);
                let mut child = None;
                let refused = drive(
                    Supervised {
                        key: &key,
                        data: &data,
                        host,
                        flags: &flags,
                        child: &mut child,
                    },
                    desk,
                    bridge,
                    ordered,
                    stopped,
                    interval,
                )
                .await;
                if refused {
                    events.send(PlaybackEvent::Refused).ok();
                }
                if let Some(mut child) = child {
                    child.stop().await;
                }
            });
        });
    if let Err(error) = thread {
        log::error!("soloist: cannot start its thread: {error}");
    }
    let player = Remote {
        orders,
        _stop: stop,
    };
    (Box::new(player), Box::new(Events(heard)))
}

/// What the supervisor needs to keep a daemon running.
struct Supervised<'a> {
    key: &'a str,
    data: &'a Path,
    /// Where its WebSocket listens.
    host: Ipv4Addr,
    flags: &'a [&'a OsStr],
    child: &'a mut Option<Daemon>,
}

/// Keeps the daemon running and talks to each one it starts until the player is dropped. Says
/// whether it stopped because Soloist can no longer sign in.
async fn drive(
    supervised: Supervised<'_>,
    mut desk: Desk,
    bridge: Arc<dyn Bridge>,
    mut orders: mpsc::UnboundedReceiver<Order>,
    mut stopped: oneshot::Receiver<()>,
    interval: Duration,
) -> bool {
    let (data, host) = (supervised.data.to_owned(), supervised.host);
    let (launched, mut launches) = watch::channel(0u64);
    let (stalls, stalled) = mpsc::unbounded_channel();
    let supervision = supervise(supervised, &launched, stalled);
    tokio::pin!(supervision);
    let mut socket: Option<Socket> = None;
    let mut opening: Option<BoxFuture<'static, Socket>> = None;
    let mut writing: Option<Writing> = None;
    let mut jam = bridge.jam();
    jam.mark_changed();
    let mut controls = bridge.jam_controls();
    let current = Arc::new(AtomicU64::new(0));
    let mut ticks = tokio::time::interval(interval);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        current.store(desk.serial(), Ordering::Relaxed);
        if writing.is_none() {
            writing = desk
                .take_write()
                .map(|write| send(bridge.clone(), current.clone(), write));
        }
        let mut reconnect = None;
        tokio::select! {
            biased;
            _ = &mut stopped => return false,
            () = &mut supervision => return true,
            // ahead of the orders, so what the app does about a Jam finds the desk knowing of it
            Ok(()) = jam.changed() => {
                let joined = *jam.borrow_and_update();
                desk.set_jam(joined);
            }
            Some(command) = controls.recv() => desk.control(command),
            Ok(()) = launches.changed() => reconnect = Some(Duration::ZERO),
            opened = ready(&mut opening) => {
                opening = None;
                socket = Some(opened);
            }
            message = read(&mut socket) => match message {
                Some(text) => desk.message(&text),
                None => {
                    log::debug!("soloist: the websocket closed");
                    reconnect = Some(Duration::ZERO);
                }
            },
            Some(order) = orders.recv() => desk.order(order),
            result = ready(&mut writing) => {
                writing = None;
                desk.written(result);
            }
            _ = ticks.tick() => desk.tick(),
        }
        if std::mem::take(&mut desk.stalled) {
            stalls.send(()).ok();
        }
        let commands = std::mem::take(&mut desk.outbox);
        if reconnect.is_none()
            && let Some(open) = &mut socket
        {
            for command in commands {
                if let Err(error) = open.send(Message::text(command.to_string())).await {
                    log::debug!("soloist: cannot send a command: {error}");
                    reconnect = Some(CONNECT_POLL);
                    break;
                }
            }
        }
        if let Some(delay) = reconnect {
            socket = None;
            desk.lost();
            opening = Some(Box::pin(open(data.clone(), host, delay)));
        }
    }
}

/// Sends one Connect command while the event loop keeps reading the socket. A command whose
/// playback changed before its first send, as a Stop does, is dropped unsent.
fn send(
    bridge: Arc<dyn Bridge>,
    current: Arc<AtomicU64>,
    (serial, write): (u64, Write),
) -> Writing {
    Box::pin(async move {
        let reply = match write {
            Write::Start(_) | Write::Jump { .. } => Written::Play as fn(Result<()>) -> Written,
            Write::Queue { .. } => Written::Queue,
        };
        if current.load(Ordering::Relaxed) != serial {
            return (
                serial,
                reply(Err(anyhow!("the request went stale before it was sent"))),
            );
        }
        let result = match super::device_id() {
            Some(device) => bridge.write(device, write).await,
            None => Err(anyhow!("soloist has no device id yet")),
        };
        (serial, reply(result))
    })
}

/// Restarts failed daemons, signalling each new launch, and rolls back after a playback stall.
async fn supervise(
    supervised: Supervised<'_>,
    launched: &watch::Sender<u64>,
    mut stalls: mpsc::UnboundedReceiver<()>,
) {
    const RETRY_FIRST: Duration = Duration::from_secs(5);
    const RETRY_LAST: Duration = Duration::from_secs(60);

    let Supervised {
        key: api_key,
        data,
        flags,
        child,
        ..
    } = supervised;
    let mut delay = RETRY_FIRST;
    let mut refreshed = false;
    let mut refused_before = false;
    'launch: loop {
        let started = Instant::now();
        // a port left by an earlier run would point the connection at nothing
        std::fs::remove_file(data.join(PORT_FILE)).ok();
        let exit = match launch(api_key, data, flags).await {
            Ok(daemon) => {
                launched.send_modify(|launches| *launches += 1);
                let daemon = child.insert(daemon);
                loop {
                    tokio::select! {
                        exit = daemon.wait(|_| {}) => break exit.map_err(anyhow::Error::from),
                        Some(()) = stalls.recv() => {
                            if let Ok(Some(_)) = tokio::task::spawn_blocking(binary::earlier).await {
                                daemon.stop().await;
                                *child = None;
                                match tokio::task::spawn_blocking(binary::roll_back)
                                    .await.map_err(anyhow::Error::from).flatten()
                                {
                                    Ok(build) => log::warn!(
                                        "soloist: going back to {} since this build stops songs",
                                        build.version
                                    ),
                                    Err(error) => log::warn!("soloist: cannot roll back after a stall: {error:#}"),
                                }
                                continue 'launch;
                            }
                        }
                    }
                }
            }
            Err(error) => Err(error),
        };
        if started.elapsed() >= RETRY_LAST {
            delay = RETRY_FIRST;
            refreshed = false;
            refused_before = false;
        }
        let refused = matches!(exit, Ok(None));
        if refused && refused_before {
            return;
        }
        refused_before = refused;

        if let Some(daemon) = child.as_mut()
            && !matches!(exit, Ok(Some(_)))
        {
            daemon.stop().await;
        }
        *child = None;
        match exit {
            Ok(Some(status)) if status.code() == Some(binary::EXPIRED) && !refreshed => {
                match binary::fetch().await {
                    Ok(_) => {
                        refreshed = true;
                        continue;
                    }
                    Err(error) => log::warn!("soloist: cannot update the daemon: {error:#}"),
                }
            }
            Ok(Some(status)) => log::warn!("soloist: the daemon stopped: {status}"),
            Ok(None) => {}
            Err(error) => log::warn!("soloist: {error:#}"),
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(RETRY_LAST);
    }
}

/// The address the daemon's WebSocket listens on. The daemon takes commands from whoever connects, a
/// page in the browser included, so on Linux, where all of `127.0.0.0/8` is this computer, every run
/// picks an address a page cannot guess.
fn loopback() -> Ipv4Addr {
    match cfg!(target_os = "linux") {
        true => Ipv4Addr::new(
            127,
            fastrand::u8(1..255),
            fastrand::u8(..),
            fastrand::u8(1..255),
        ),
        false => Ipv4Addr::LOCALHOST,
    }
}

/// Connects to the daemon's WebSocket once it has written its port, retrying until it answers.
async fn open(data: PathBuf, host: Ipv4Addr, delay: Duration) -> Socket {
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    loop {
        if let Some(port) = port(&data) {
            match tokio_tungstenite::connect_async(format!("ws://{host}:{port}")).await {
                Ok((socket, _)) => return socket,
                Err(error) => log::debug!("soloist: cannot connect to the websocket: {error}"),
            }
        }
        tokio::time::sleep(CONNECT_POLL).await;
    }
}

fn port(data: &Path) -> Option<u16> {
    std::fs::read_to_string(data.join(PORT_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Waits for an operation under way, or forever when none is.
async fn ready<T>(operation: &mut Option<BoxFuture<'static, T>>) -> T {
    match operation {
        Some(operation) => operation.await,
        None => std::future::pending().await,
    }
}

/// The next text message, `None` once the connection is gone, or never while there is none.
async fn read(socket: &mut Option<Socket>) -> Option<String> {
    let Some(socket) = socket else {
        return std::future::pending().await;
    };
    loop {
        match socket.next().await? {
            Ok(Message::Text(text)) => return Some(text.as_str().to_owned()),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// Soloist's volume, from 0 to 100, for a linear gain.
fn level(gain: f32) -> u8 {
    (gain.clamp(0.0, 1.0).cbrt() * 100.0).round() as u8
}

/// The player Sonora drives. Each call becomes an order for the Soloist thread, and dropping it
/// stops the daemon.
struct Remote {
    orders: mpsc::UnboundedSender<Order>,
    _stop: oneshot::Sender<()>,
}

impl Remote {
    fn send(&self, order: Order) {
        self.orders.send(order).ok();
    }

    fn load(&self, track_id: &TrackId, at: Duration, playing: bool) -> Result<()> {
        let id = track_id.require_provider()?;
        ensure!(
            id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "invalid Spotify track ID"
        );
        // a load no thread takes would stay loading for good, so it fails instead
        self.orders
            .send(Order::Load {
                id: track_id.clone(),
                at,
                playing,
            })
            .map_err(|_| anyhow!("soloist has stopped"))
    }
}

impl Player for Remote {
    fn load(&self, track_id: &TrackId, at: Duration, _seamless: bool) -> Result<()> {
        Remote::load(self, track_id, at, true)
    }

    fn load_paused_at(&self, track_id: &TrackId, at: Duration) -> Result<()> {
        Remote::load(self, track_id, at, false)
    }

    fn preload(&self, _track_id: &TrackId, _segue: bool) -> Result<()> {
        Ok(())
    }

    /// Soloist opens the default output as it starts and stays on it under WASAPI. Elsewhere it
    /// plays through a sound server that moves its stream to the new default.
    fn keeps_device(&self) -> bool {
        cfg!(windows)
    }

    fn takes_device_at_start(&self) -> bool {
        true
    }

    fn within(&self, collection: Option<&Collection>) {
        self.send(Order::Context(collection.cloned()));
    }

    fn lineup(&self, queue: QueueWindow) {
        self.send(Order::Lineup(queue));
    }

    fn repeat(&self, mode: Repeat) {
        self.send(Order::Repeat(mode));
    }

    fn play(&self) {
        self.send(Order::Play);
    }

    fn pause(&self) {
        self.send(Order::Pause);
    }

    fn stop(&self) {
        self.send(Order::Stop);
    }

    fn seek(&self, position: Duration) {
        self.send(Order::Seek(position));
    }

    fn set_gain(&self, gain: f32) {
        self.send(Order::Volume(level(gain)));
    }
}

struct Events(mpsc::UnboundedReceiver<PlaybackEvent>);

#[async_trait::async_trait]
impl PlaybackEvents for Events {
    async fn next(&mut self) -> Option<PlaybackEvent> {
        self.0.recv().await
    }
}
