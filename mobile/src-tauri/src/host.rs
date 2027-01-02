//! Starts the core and passes on what it reports: to the page as one `core` event, and to the system's
//! media controls.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use sonora_core::{
    AccountWatcher, DownloadsListener, LibraryListener, Listener, Playback, PlayerNotice, Problem,
    Queue, SessionNotice, SignInProblem, Sonora, SonoraAccountWatcher, Status, Together, Track,
};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter as _, Manager as _, State};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::phone::{NowPlaying, Phone};
use crate::suggestions::Suggestions;
use crate::{Core, covers, pages, saves};

/// How far the position may stray from where the system counts it before it is told again.
const DRIFT: Duration = Duration::from_millis(1500);

/// Starts the core, hands it to the commands and brings every kept account back.
pub(crate) fn start(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let data = app.path().app_data_dir()?;
    let caches = app.path().app_cache_dir()?;
    std::fs::create_dir_all(&data)?;
    std::fs::create_dir_all(&caches)?;

    let (sender, playing) = unbounded_channel();
    let host = Arc::new(Host {
        app: app.clone(),
        media: sender,
        told: Mutex::new(None),
        queue: Mutex::default(),
    });
    app.manage(Lineup(host.clone()));
    let core = Sonora::start(
        caches.join("sonora.log").to_string_lossy().into_owned(),
        data.to_string_lossy().into_owned(),
        host.clone(),
    )?;
    app.manage(Core(core.clone()));
    app.manage(Suggestions::default());

    core.watch_accounts(host.clone());
    core.watch_library(host.clone());
    core.watch_downloads(host.clone());
    core.watch_sonora_account(host.clone());
    core.follow_sonora_account(true);

    for account in core.accounts() {
        let (core, host) = (core.clone(), host.clone());
        tauri::async_runtime::spawn(async move {
            core.restore(account.slug).await.ok();
            host.tell("accounts", Value::Null);
        });
    }
    let phone = app.state::<Phone>().inner().clone();
    saves::serve(app, core.clone(), phone.clone(), &caches);
    tauri::async_runtime::spawn(show(
        core.clone(),
        phone.clone(),
        caches.join("playing"),
        playing,
    ));
    phone.listen(app.clone());
    pages::serve(core, phone);
    app.manage(Started);
    Ok(())
}

/// Managed once everything the commands reach is there.
struct Started;

/// Answers once the core has started. The page often loads before that, above all on the first launch,
/// and a command that finds no core fails for good, so the page calls this before any other.
#[tauri::command]
pub(crate) async fn started(app: AppHandle) {
    while app.try_state::<Started>().is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// What answers the page's question for the queue.
pub(crate) struct Lineup(Arc<Host>);

/// The queue as the core last reported it. One that is restored before the page listens would be lost
/// to it otherwise.
#[tauri::command]
pub(crate) fn queue_now(lineup: State<'_, Lineup>) -> Option<Queue> {
    lineup.0.queue().clone()
}

/// What hears the core. Its calls come from the core's own threads and must not wait.
struct Host {
    app: AppHandle,
    media: UnboundedSender<Playback>,
    /// The playback the system was told last, and when.
    told: Mutex<Option<(Playback, Instant)>>,
    queue: Mutex<Option<Queue>>,
}

impl Host {
    fn tell(&self, kind: &str, value: impl Serialize) {
        let sent = self
            .app
            .emit("core", json!({ "kind": kind, "value": value }));
        if let Err(error) = sent {
            log::warn!("host: the page did not hear of {kind}: {error}");
        }
    }

    fn queue(&self) -> MutexGuard<'_, Option<Queue>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn show(&self, playback: Playback) {
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        *told = Some((playback.clone(), Instant::now()));
        self.media.send(playback).ok();
    }
}

impl Listener for Host {
    fn playback(&self, playback: Playback) {
        self.tell("playback", &playback);
        self.show(playback);
    }

    fn progress(&self, position_ms: u64, duration_ms: u64) {
        self.tell(
            "progress",
            json!({ "positionMs": position_ms, "durationMs": duration_ms }),
        );
        let strayed = {
            let told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
            told.as_ref().and_then(|(playback, at)| {
                let run = match playback.status {
                    Status::Playing => at.elapsed(),
                    _ => Duration::ZERO,
                };
                let counted = Duration::from_millis(playback.position_ms) + run;
                let apart = counted.abs_diff(Duration::from_millis(position_ms));
                (apart > DRIFT).then(|| Playback {
                    position_ms,
                    duration_ms,
                    ..playback.clone()
                })
            })
        };
        if let Some(playback) = strayed {
            self.show(playback);
        }
    }

    fn queue(&self, queue: Queue) {
        *Host::queue(self) = Some(queue.clone());
        self.tell("queue", queue);
    }

    fn problem(&self, problem: Problem) {
        self.tell("problem", problem);
    }

    fn notice(&self, notice: PlayerNotice) {
        self.tell("notice", notice);
    }

    fn session(&self, together: Together) {
        self.tell("session", together);
    }

    fn session_notice(&self, notice: SessionNotice) {
        self.tell("sessionNotice", notice);
    }

    fn session_follows(&self, slug: String) {
        self.tell("sessionFollows", slug);
    }
}

impl AccountWatcher for Host {
    fn returned(&self, slug: String) {
        self.tell("accounts", slug);
    }

    fn lapsed(&self, slug: String, problem: SignInProblem) {
        self.tell("lapsed", json!({ "slug": slug, "problem": problem }));
    }
}

impl LibraryListener for Host {
    fn changed(&self, provider: String) {
        self.tell("library", provider);
    }
}

impl DownloadsListener for Host {
    fn changed(&self) {
        self.tell("downloads", Value::Null);
    }

    fn progressed(&self) {
        self.tell("downloadsProgress", Value::Null);
    }
}

impl SonoraAccountWatcher for Host {
    fn changed(&self) {
        self.tell("sonoraAccount", Value::Null);
    }

    fn history_changed(&self) {
        self.tell("history", Value::Null);
    }

    fn dismissed(&self) {
        self.tell("sonoraDismissed", Value::Null);
    }

    fn elsewhere(&self) {
        self.tell("devices", Value::Null);
    }

    fn volume(&self, percent: u8) {
        let phone = self.app.state::<Phone>().inner().clone();
        tauri::async_runtime::spawn(async move { phone.volume(percent).await });
    }
}

/// Keeps the system's media controls on what plays. The cover follows once it has arrived, unless
/// another song plays by then, and nothing waits for it.
async fn show(
    core: Arc<Sonora>,
    phone: Phone,
    art: std::path::PathBuf,
    mut playing: UnboundedReceiver<Playback>,
) {
    std::fs::create_dir_all(&art).ok();
    let (sender, mut arrived) = unbounded_channel::<(String, Option<Vec<u8>>)>();
    let mut now: Option<Playback> = None;
    // The cover on show with its file, and the one on its way.
    let mut shown: Option<(String, String)> = None;
    let mut wanted: Option<(String, JoinHandle<()>)> = None;
    loop {
        tokio::select! {
            next = playing.recv() => {
                let Some(mut playback) = next else { break };
                // Of several that piled up only the last still holds.
                while let Ok(next) = playing.try_recv() {
                    playback = next;
                }
                let address = address(&core, &playback);
                let file = file(&shown, &address);
                let missing = address.filter(|_| file.is_none());
                phone.now_playing(NowPlaying::of(&playback, file)).await;
                now = Some(playback);

                if wanted.as_ref().map(|(of, _)| of) == missing.as_ref() {
                    continue;
                }
                if let Some((_, fetch)) = wanted.take() {
                    fetch.abort();
                }
                if let Some(address) = missing {
                    let (core, sender, of) = (core.clone(), sender.clone(), address.clone());
                    let fetch = tauri::async_runtime::spawn(async move {
                        let bytes = covers::picture(&core, of.clone()).await;
                        sender.send((of, bytes)).ok();
                    });
                    wanted = Some((address, fetch));
                }
            }
            Some((address, bytes)) = arrived.recv() => {
                // One that was called off may have been sent already.
                if wanted.as_ref().is_none_or(|(of, _)| *of != address) {
                    continue;
                }
                wanted = None;
                // Two names in turn, so the picture on show is never half written.
                let name = match shown.as_ref().is_some_and(|(_, file)| file.ends_with("a")) {
                    true => "b",
                    false => "a",
                };
                let path = art.join(name);
                let written = bytes.is_some_and(|bytes| std::fs::write(&path, bytes).is_ok());
                let Some(playback) = now.as_ref().filter(|_| written) else {
                    continue;
                };
                let file = path.to_string_lossy().into_owned();
                shown = Some((address, file.clone()));
                phone.now_playing(NowPlaying::of(playback, Some(file))).await;
            }
        }
    }
}

/// The file of the cover at `address`, when that is the one on show.
fn file(shown: &Option<(String, String)>, address: &Option<String>) -> Option<String> {
    let (of, file) = shown.as_ref()?;
    (Some(of) == address.as_ref()).then(|| file.clone())
}

/// Where the large cover of the song that plays lies.
fn address(core: &Sonora, playback: &Playback) -> Option<String> {
    cover(core, playback.track.as_ref()?)
}

/// The large cover of a song.
fn cover(core: &Sonora, track: &Track) -> Option<String> {
    let cover = track.cover.clone()?;
    Some(core.cover_large(track.provider.clone(), cover))
}
