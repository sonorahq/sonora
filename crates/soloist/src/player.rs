//! Runs the paired Soloist daemon and plays through its local WebSocket. Sonora's queue picks
//! every song. [`super::desk`] decides what Soloist hears, and this module keeps the daemon, the
//! connection and the Connect starts going.

use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, ensure};
use futures::{SinkExt as _, StreamExt as _};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::daemon::{Daemon, RUNNING, launch};
use super::desk::{Bridge, Desk, Launch, Order, Requeue};
use super::{binary, data, key, prefs, recheck};
use music::connect::{Collection, QueuedTrack, Repeat};
use music::{PlaybackConfig, PlaybackEvent, PlaybackEvents, Player, TrackId};

/// How often the port file is looked for while the daemon starts.
const CONNECT_POLL: Duration = Duration::from_millis(250);
/// The file Soloist writes its WebSocket port to inside the data folder.
const PORT_FILE: &str = "ws.port";

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Opening = Pin<Box<dyn Future<Output = Socket> + Send>>;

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
                let flags = [
                    "--cache-size",
                    "512",
                    "--initial-volume",
                    &volume,
                    "--ws",
                    "127.0.0.1:0",
                ]
                .map(OsStr::new);
                let mut child = None;
                let refused = drive(
                    Supervised {
                        key: &key,
                        data: &data,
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
        within: Mutex::default(),
        lineup: Mutex::default(),
        _stop: stop,
    };
    (Box::new(player), Box::new(Events(heard)))
}

/// What the supervisor needs to keep a daemon running.
struct Supervised<'a> {
    key: &'a str,
    data: &'a Path,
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
    let data = supervised.data.to_owned();
    let (launched, mut launches) = watch::channel(0u64);
    let (stalls, stalled) = mpsc::unbounded_channel();
    let supervision = supervise(supervised, &launched, stalled);
    tokio::pin!(supervision);
    let mut socket: Option<Socket> = None;
    let mut opening: Option<Opening> = None;
    let (answers, mut answered) = mpsc::unbounded_channel();
    let (reorders, mut reordered) = mpsc::unbounded_channel();
    let started = Arc::new(AtomicU64::new(0));
    let writes = write(bridge, started.clone(), answers, reorders);
    let mut ticks = tokio::time::interval(interval);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = &mut stopped => return false,
            () = &mut supervision => return true,
            Ok(()) = launches.changed() => {
                socket = None;
                desk.lost();
                opening = Some(Box::pin(open(data.clone())));
            }
            opened = opened(&mut opening) => {
                opening = None;
                socket = Some(opened);
            }
            message = read(&mut socket) => match message {
                Some(text) => desk.message(&text),
                None => {
                    log::debug!("soloist: the websocket closed");
                    socket = None;
                    desk.lost();
                    opening = Some(Box::pin(open(data.clone())));
                }
            },
            Some(order) = orders.recv() => desk.order(order),
            Some((serial, result)) = answered.recv() => desk.launched(serial, result),
            Some((serial, result)) = reordered.recv() => desk.requeued(serial, result),
            _ = ticks.tick() => desk.tick(),
        }
        for launch in std::mem::take(&mut desk.launches) {
            started.store(launch.serial, Ordering::Relaxed);
            writes.send(Write::Start(launch)).ok();
        }
        for requeue in std::mem::take(&mut desk.requeues) {
            writes.send(Write::Requeue(requeue)).ok();
        }
        if std::mem::take(&mut desk.stalled) {
            stalls.send(()).ok();
        }
        let Some(open) = &mut socket else {
            desk.outbox.clear();
            continue;
        };
        for command in std::mem::take(&mut desk.outbox) {
            if let Err(error) = open.send(Message::text(command.to_string())).await {
                log::debug!("soloist: cannot send a command: {error}");
                socket = None;
                desk.lost();
                opening = Some(Box::pin(open_later(data.clone())));
                break;
            }
        }
    }
}

/// A Connect request to the paired device.
enum Write {
    Start(Launch),
    Requeue(Requeue),
}

/// Sends Connect requests one at a time, so a reorder never lands after a start that came later,
/// and drops a reorder made before the latest start, which would undo that start's queue.
/// Answers go back numbered as the desk numbered them.
fn write(
    bridge: Arc<dyn Bridge>,
    started: Arc<AtomicU64>,
    answers: mpsc::UnboundedSender<(u64, Result<()>)>,
    reorders: mpsc::UnboundedSender<(u64, Result<()>)>,
) -> mpsc::UnboundedSender<Write> {
    let (writes, mut writing) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(write) = writing.recv().await {
            let device = super::device_id().ok_or_else(|| anyhow!("soloist has no device id yet"));
            match write {
                Write::Start(Launch { serial, start }) => {
                    let result = match device {
                        Ok(device) => bridge.start(device, start).await,
                        Err(error) => Err(error),
                    };
                    answers.send((serial, result)).ok();
                }
                Write::Requeue(requeue) if requeue.after < started.load(Ordering::Relaxed) => {}
                Write::Requeue(Requeue {
                    serial,
                    previous,
                    next,
                    ..
                }) => {
                    let result = match device {
                        Ok(device) => bridge.requeue(device, previous, next).await,
                        Err(error) => Err(error),
                    };
                    reorders.send((serial, result)).ok();
                }
            }
        }
    });
    writes
}

/// Retries recoverable failures. Only consecutive login refusals end supervision. Every daemon it
/// starts moves `launched` on, so the connection is opened afresh. A daemon that stopped a song
/// as soon as Spotify started it, which `stalls` says, gives way to the build kept from before
/// the last update when there is one.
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
    } = supervised;
    let mut delay = RETRY_FIRST;
    let mut refreshed = false;
    let mut refused_before = false;
    loop {
        let started = Instant::now();
        // a port left by an earlier run would point the connection at nothing
        std::fs::remove_file(data.join(PORT_FILE)).ok();
        let exit = match launch(api_key, data, flags).await {
            Ok(daemon) => {
                launched.send_modify(|launches| *launches += 1);
                let daemon = child.insert(daemon);
                loop {
                    tokio::select! {
                        exit = daemon.wait(|_| {}) => break Ended::Exit(exit.map_err(anyhow::Error::from)),
                        Some(()) = stalls.recv() => {
                            let earlier = tokio::task::spawn_blocking(binary::earlier).await;
                            if let Ok(Some(earlier)) = earlier {
                                break Ended::Stalled(earlier);
                            }
                        }
                    }
                }
            }
            Err(error) => Ended::Exit(Err(error)),
        };
        let exit = match exit {
            Ended::Exit(exit) => exit,
            Ended::Stalled(earlier) => {
                if let Some(daemon) = child.as_mut() {
                    daemon.stop().await;
                }
                *child = None;
                match tokio::task::spawn_blocking(binary::roll_back).await {
                    Ok(Ok(_)) => log::warn!(
                        "soloist: going back to {} since this build stops songs",
                        earlier.version
                    ),
                    Ok(Err(error)) => {
                        log::warn!("soloist: cannot go back to {}: {error:#}", earlier.version)
                    }
                    Err(error) => {
                        log::warn!("soloist: cannot go back to {}: {error}", earlier.version)
                    }
                }
                continue;
            }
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

/// How a daemon's run ended.
enum Ended {
    /// It exited, or a sign-in refusal ended it with no status.
    Exit(Result<Option<std::process::ExitStatus>>),
    /// It stopped a song as soon as Spotify started it, and the earlier build named here is
    /// there to take over.
    Stalled(binary::Build),
}

/// Connects to the daemon's WebSocket once it has written its port, retrying until it answers.
async fn open(data: PathBuf) -> Socket {
    loop {
        if let Some(port) = port(&data) {
            match tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}")).await {
                Ok((socket, _)) => return socket,
                Err(error) => log::debug!("soloist: cannot connect to the websocket: {error}"),
            }
        }
        tokio::time::sleep(CONNECT_POLL).await;
    }
}

/// Connects again after a pause, for a connection that just failed while the daemon runs.
async fn open_later(data: PathBuf) -> Socket {
    tokio::time::sleep(CONNECT_POLL).await;
    open(data).await
}

fn port(data: &Path) -> Option<u16> {
    std::fs::read_to_string(data.join(PORT_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Waits for the connection under way, or forever when none is.
async fn opened(opening: &mut Option<Opening>) -> Socket {
    match opening {
        Some(opening) => opening.await,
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
    /// The collection the next load plays inside, as [`Player::within`] last named it.
    within: Mutex<Option<Collection>>,
    /// What the queue plays after the current track, as [`Player::lineup`] last named it.
    lineup: Mutex<Vec<QueuedTrack>>,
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
        let within = self.within.lock().unwrap().take();
        let lineup = self.lineup.lock().unwrap().clone();
        // a load no thread takes would stay loading for good, so it fails instead
        self.orders
            .send(Order::Load {
                id: track_id.clone(),
                at,
                playing,
                within,
                lineup,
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
        *self.within.lock().unwrap() = collection.cloned();
    }

    fn lineup(&self, upcoming: Vec<QueuedTrack>) {
        *self.lineup.lock().unwrap() = upcoming.clone();
        self.send(Order::Lineup(upcoming));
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
