//! Soloist, Spotify's own headless player, as app state: whether it plays, and the setup that
//! turns it on.
//!
//! Spotify uses the built-in player until the listener sets Soloist up. The setup walks
//! through three steps in order: consent to downloading the program from Spotify, the
//! listener's API key, and pairing the program with the account. Pairing signs the program in
//! with Sonora's own sign-in, and only when that fails does it wait to be picked in one of
//! Spotify's apps. Once all three are done the playback engine is rebuilt on Soloist. The
//! `soloist` crate runs the pairing, and this entity keeps track of where it stands.

use std::time::Duration;

use gpui::{App, Context, Entity, EventEmitter, Task};
use soloist::{self, Build, Trouble};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

use crate::{Io, Outcome, Session, SessionEvent, SessionState, Toasts};

/// How long pairing waits before it says a firewall may be in the way. Picking the device in a
/// Spotify app takes less when the app can see it.
const BLOCKED_AFTER: Duration = Duration::from_secs(20);

/// A step of the setup dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoloistStep {
    /// Asking whether to download the program from Spotify.
    Consent,
    /// Downloading it.
    Fetching,
    /// Taking the API key.
    Key,
    /// The program is being signed in with Sonora's own sign-in, or, when [`Soloist::manual`]
    /// says so, waits on the account's device list to be picked in a Spotify app.
    Pairing,
}

/// Where Soloist stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoloistState {
    /// Reading the disk, which is only a moment after sign-in.
    Looking,
    /// Not set up. Spotify plays through Sonora's own engine.
    Off,
    /// The setup dialog is open on this step.
    Setup(SoloistStep),
    /// Set up, with the build of the program installed. It plays unless the listener switched
    /// it off, which [`Soloist::in_use`] tells.
    Ready(Build),
}

/// Result of the version check in settings, or progress installing the checked release.
#[derive(Default)]
pub enum SoloistUpdate {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Build),
    Installing,
    Failed,
}

/// Why the last step of the setup did not go through, for the dialog to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoloistProblem {
    /// The program could not be downloaded or does not run here, with the error.
    Download(String),
    /// Spotify turned the API key down.
    Key,
    /// The device was picked from an app signed into another account, the one named here.
    Account(String),
    /// Nobody picked the device in time.
    Waited,
    /// Pairing failed some other way, with the error.
    Pairing(String),
}

/// Sent when Soloist starts or stops being what plays, so the engine is rebuilt.
pub struct SoloistSwitched;

/// Soloist as app state.
pub struct Soloist {
    state: SoloistState,
    problem: Option<SoloistProblem>,
    /// The build of the installed program, when one is installed, set up or not.
    build: Option<Build>,
    update: SoloistUpdate,
    version_task: Option<Task<()>>,
    removing: bool,
    /// Whether the engine was last told to play through Soloist.
    in_use: bool,
    session: Entity<Session>,
    io: Io,
    task: Option<Task<()>>,
    /// The port the pairing program listens on, once pairing has waited `BLOCKED_AFTER`. A
    /// firewall that keeps the Spotify app off it is the usual reason nobody picks the device.
    blocked: Option<u16>,
    /// Waits for that port and that long.
    hint: Option<Task<()>>,
    /// Whether pairing could not sign the program in with Sonora's own sign-in and waits for
    /// a Spotify app to pick it.
    manual: bool,
    /// The download the listener asked for, kept apart from `task` so closing the dialog or
    /// looking at the disk again does not lose what it brings.
    download: Option<Task<()>>,
    /// Whether Spotify denied this account an audio key during this run.
    denied: bool,
    /// Whether the setup was offered unasked this run, which happens once.
    asked: bool,
    /// Whether the dialog on show is that offer, so it says why it came up.
    offered: bool,
}

impl EventEmitter<SoloistSwitched> for Soloist {}

/// Cancels the Tokio pairing operation when its UI task is dropped.
struct CancelPairing(AbortHandle);

impl Drop for CancelPairing {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Soloist {
    pub fn new(session: Entity<Session>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, session, event, cx| match event {
            SessionEvent::SignedIn if session.read(cx).offers_soloist() => {
                this.in_use = session
                    .read(cx)
                    .soloist_account()
                    .is_some_and(soloist::ready_for);
                this.look(cx);
            }
            SessionEvent::SignedOut => {
                this.clear_update();
                this.close(cx);
            }
            _ => {}
        })
        .detach();

        Self {
            state: SoloistState::Off,
            problem: None,
            build: None,
            update: SoloistUpdate::Idle,
            version_task: None,
            removing: false,
            in_use: false,
            session,
            io,
            task: None,
            blocked: None,
            hint: None,
            manual: false,
            download: None,
            denied: false,
            asked: false,
            offered: false,
        }
    }

    pub fn state(&self) -> &SoloistState {
        &self.state
    }

    pub fn version_update(&self) -> &SoloistUpdate {
        &self.update
    }

    /// Uses the version button to check for a release or install a checked download.
    pub fn update_version(&mut self, cx: &mut Context<Self>) {
        self.run_update(false, cx);
    }

    /// Shares installation and status handling with the automatic refresh near expiry.
    fn run_update(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if !matches!(self.state, SoloistState::Ready(_))
            || self.version_task.is_some()
            || self.removing
        {
            return;
        }
        let install = automatic || matches!(self.update, SoloistUpdate::Available(_));
        self.update = if install {
            SoloistUpdate::Installing
        } else {
            SoloistUpdate::Checking
        };
        let download = install.then(|| soloist::update(automatic));
        let work = self.io.spawn(async move {
            let before = tokio::task::spawn_blocking(soloist::installed).await?;
            let result = match (download, before.clone()) {
                (Some(download), _) => download.await.map(Some),
                (None, Some(build)) => soloist::check_update(build).await,
                _ => Err(anyhow::anyhow!("cannot read the installed soloist build")),
            };
            Ok::<_, anyhow::Error>((before, result))
        });
        self.version_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await.map_err(anyhow::Error::from).flatten();
            this.update(cx, |this, cx| {
                this.version_task = None;
                if this.removing {
                    return;
                }
                let show = !matches!(this.update, SoloistUpdate::Idle);
                let (before, outcome) =
                    result.unwrap_or_else(|error| (this.build.clone(), Err(error)));
                let installed = outcome
                    .as_ref()
                    .ok()
                    .filter(|_| install)
                    .and_then(Option::as_ref);
                if show || installed.is_some() {
                    let changed = installed.is_some_and(|build| Some(build) != before.as_ref());
                    this.build = installed.cloned().or(before);
                    let switched = match this.state {
                        // Discard a disk read that may have started before the install.
                        SoloistState::Looking => {
                            this.look(cx);
                            false
                        }
                        SoloistState::Setup(_) => true,
                        _ => this.settle(cx),
                    };
                    if changed && this.in_use && !switched {
                        cx.emit(SoloistSwitched);
                    }
                }
                let status = outcome.map_or_else(
                    |error| {
                        log::warn!("soloist: cannot check or install the update: {error:#}");
                        if automatic {
                            SoloistUpdate::Idle
                        } else {
                            SoloistUpdate::Failed
                        }
                    },
                    |release| match release {
                        Some(build) if !install => SoloistUpdate::Available(build),
                        _ => SoloistUpdate::Current,
                    },
                );
                if show {
                    this.update = status;
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn clear_update(&mut self) {
        if matches!(self.update, SoloistUpdate::Checking) {
            self.version_task = None;
        }
        // The installer owns a disk change shared by every session. Keep its completion alive.
        self.update = SoloistUpdate::Idle;
    }

    /// What went wrong in the step before the one on show.
    pub fn problem(&self) -> Option<&SoloistProblem> {
        self.problem.as_ref()
    }

    /// Whether Soloist is worth showing: the current provider can play through it on this
    /// computer and has an account. Settings draws its row on this alone.
    pub fn shown(&self, cx: &App) -> bool {
        self.session.read(cx).offers_soloist()
    }

    /// Whether the program is on disk, set up or not, so there is something to remove.
    pub fn installed(&self) -> bool {
        self.build.is_some()
    }

    /// The TCP port a firewall has to let in for pairing, along with mDNS, once pairing has
    /// waited long enough for that to be worth saying.
    pub fn blocked_port(&self) -> Option<u16> {
        self.blocked
    }

    /// Whether pairing waits for the device to be picked in a Spotify app, because it could not
    /// sign the program in with Sonora's own sign-in.
    pub fn manual(&self) -> bool {
        self.manual
    }

    /// Whether the setup dialog came up by itself, for an account Spotify denies audio keys.
    pub fn offered(&self) -> bool {
        self.offered
    }

    /// Whether Soloist is set up and switched on.
    pub fn in_use(&self) -> bool {
        self.in_use
    }

    /// Whether Soloist is what plays the current provider right now: it is set up, switched on
    /// and the provider on show is the one it plays.
    pub fn plays(&self, cx: &App) -> bool {
        self.in_use && self.shown(cx)
    }

    /// Reads what is on disk: whether the setup is complete and which build is installed. A
    /// build close to its end is replaced quietly, since the listener agreed to the download
    /// when they set it up.
    pub fn look(&mut self, cx: &mut Context<Self>) {
        if self.removing || matches!(self.state, SoloistState::Setup(_)) {
            return;
        }
        self.clear_update();
        self.state = SoloistState::Looking;
        cx.notify();

        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let looked = io
                .spawn_blocking(|| (soloist::installed(), soloist::wanted()))
                .await;
            let (build, wanted) = looked.unwrap_or((None, false));
            this.update(cx, |this, cx| {
                this.task = None;
                let stale = build.as_ref().is_some_and(Build::stale);
                this.build = build;
                this.settle(cx);
                if stale && this.in_use {
                    this.run_update(true, cx);
                }
                if wanted || this.denied {
                    this.offer(cx);
                }
            })
            .ok();
        }));
    }

    /// Spotify denied the account an audio key, so nothing plays through Sonora's own engine. The
    /// setup is offered for it, once a run.
    pub(crate) fn refused(&mut self, cx: &mut Context<Self>) {
        self.denied = true;
        self.offer(cx);
    }

    /// Opens the setup unasked, the way the Widevine module is offered: once a run, for an
    /// account Spotify denies keys, while Soloist is not set up. Closing it leaves the setup to
    /// the settings until the next run.
    fn offer(&mut self, cx: &mut Context<Self>) {
        if self.asked || self.state != SoloistState::Off || !self.shown(cx) {
            return;
        }
        self.asked = true;
        self.begin(cx);
        self.offered = true;
    }

    /// Switches Soloist on or off while keeping its setup. The engine is rebuilt on whichever
    /// player that leaves.
    pub fn set_used(&mut self, on: bool, cx: &mut Context<Self>) {
        if !matches!(self.state, SoloistState::Ready(_)) || on == self.in_use {
            return;
        }
        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let switched = io.spawn_blocking(move || soloist::enable(on)).await;
            this.update(cx, |this, cx| {
                this.task = None;
                match switched {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => log::warn!("soloist: cannot switch: {error:#}"),
                    Err(error) => log::warn!("soloist: cannot switch: {error}"),
                }
                this.settle(cx);
            })
            .ok();
        }));
    }

    /// Opens the setup dialog: on the download when the program is not here yet, on its progress
    /// when it is on its way, and on the key when it is here. A setup that is only switched off
    /// is switched back on instead.
    pub fn begin(&mut self, cx: &mut Context<Self>) {
        if self.removing || matches!(self.state, SoloistState::Setup(_)) {
            return;
        }
        if matches!(self.state, SoloistState::Ready(_)) && !self.in_use {
            return self.set_used(true, cx);
        }
        self.task = None;
        self.problem = None;
        self.offered = false;
        // a download the listener started before closing the dialog is still on its way
        self.state = SoloistState::Setup(match (&self.download, &self.build) {
            (Some(_), _) => SoloistStep::Fetching,
            (None, Some(_)) => SoloistStep::Key,
            (None, None) => SoloistStep::Consent,
        });
        cx.notify();
    }

    /// The listener's yes to the download: fetches the program from Spotify and moves on to
    /// the key.
    pub fn download(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        self.state = SoloistState::Setup(SoloistStep::Fetching);
        cx.notify();

        let fetched = self.io.spawn(soloist::fetch());
        self.download = Some(cx.spawn(async move |this, cx| {
            let fetched = fetched.await;
            this.update(cx, |this, cx| {
                this.download = None;
                let fetched = match fetched {
                    Ok(fetched) => fetched.map_err(|error| format!("{error:#}")),
                    Err(error) => Err(error.to_string()),
                };
                // a dialog closed meanwhile stays closed, and the program is kept all the same
                let waiting = this.state == SoloistState::Setup(SoloistStep::Fetching);
                match fetched {
                    Ok(build) => {
                        this.build = Some(build);
                        if waiting {
                            this.state = SoloistState::Setup(SoloistStep::Key);
                        }
                    }
                    Err(error) => {
                        log::warn!("soloist: cannot download the program: {error}");
                        if waiting {
                            this.problem = Some(SoloistProblem::Download(error));
                            this.state = SoloistState::Setup(SoloistStep::Consent);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Takes the API key and starts pairing. The key is only stored once Spotify has taken it,
    /// which it does when the program signs in.
    pub fn submit(&mut self, key: String, cx: &mut Context<Self>) {
        if self.state != SoloistState::Setup(SoloistStep::Key) || key.trim().is_empty() {
            return;
        }
        self.problem = None;
        self.state = SoloistState::Setup(SoloistStep::Pairing);
        cx.notify();

        let account = match self.session.read(cx).state() {
            SessionState::SignedIn(profile) => Some(profile.id.clone()),
            _ => None,
        };
        let signer = self
            .session
            .read(cx)
            .client()
            .map(|client| -> soloist::Signer {
                Box::new(move |pairing| {
                    Box::pin(async move { client.pairing_code(&pairing).await })
                })
            });
        let (listening, port) = oneshot::channel();
        let (manual, waiting) = oneshot::channel();
        let pairing = self
            .io
            .spawn(soloist::pair(key, account, signer, listening, manual));
        let cancel = CancelPairing(pairing.abort_handle());
        self.hint = Some(cx.spawn(async move |this, cx| {
            let (Ok(port), Ok(())) = (port.await, waiting.await) else {
                return;
            };
            let shown = this.update(cx, |this, cx| {
                let pairing = this.state == SoloistState::Setup(SoloistStep::Pairing);
                this.manual = pairing;
                cx.notify();
                pairing
            });
            let Ok(true) = shown else {
                return;
            };
            cx.background_executor().timer(BLOCKED_AFTER).await;
            this.update(cx, |this, cx| {
                if this.state == SoloistState::Setup(SoloistStep::Pairing) {
                    this.blocked = Some(port);
                    cx.notify();
                }
            })
            .ok();
        }));
        self.task = Some(cx.spawn(async move |this, cx| {
            let _cancel = cancel;
            let paired = pairing.await;
            let paired = paired.unwrap_or_else(|error| Err(Trouble::Failed(error.to_string())));
            this.update(cx, |this, cx| {
                this.task = None;
                this.hint = None;
                this.blocked = None;
                this.manual = false;
                match paired {
                    Ok(()) => {
                        // A pairing that replaces one already in use changes nothing `settle`
                        // can see, and the engine still has to start over on the new sign-in.
                        if !this.settle(cx) {
                            cx.emit(SoloistSwitched);
                        }
                        Toasts::show(Outcome::Done, "toast-soloist-ready", cx);
                    }
                    Err(trouble) => {
                        log::warn!("soloist: pairing failed: {trouble:?}");
                        this.problem = Some(match trouble {
                            Trouble::Key => SoloistProblem::Key,
                            Trouble::Account(account) => SoloistProblem::Account(account),
                            Trouble::Waited => SoloistProblem::Waited,
                            Trouble::Failed(error) => SoloistProblem::Pairing(error),
                        });
                        this.state = SoloistState::Setup(SoloistStep::Key);
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }

    /// Goes back from pairing to the key, as when the listener wants to paste another one.
    pub fn back(&mut self, cx: &mut Context<Self>) {
        if self.state != SoloistState::Setup(SoloistStep::Pairing) {
            return;
        }
        self.stop_pairing();
        self.state = SoloistState::Setup(SoloistStep::Key);
        cx.notify();
    }

    /// Closes the setup dialog wherever it stands. A pairing under way is stopped. A download
    /// under way carries on, so the program is there the next time the setup opens.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.stop_pairing();
        self.problem = None;
        self.offered = false;
        if !self.removing {
            self.settle(cx);
        }
    }

    /// Removes the setup and the program, which restores the built-in player. Soloist is
    /// switched off and its program stopped first, since a running program holds its own files.
    /// A removal that fails leaves whatever is still on disk, with Remove still on offer.
    pub fn remove(&mut self, cx: &mut Context<Self>) {
        if self.removing {
            return;
        }
        self.clear_update();
        self.stop_pairing();
        self.download = None;
        self.removing = true;
        self.state = SoloistState::Looking;
        cx.notify();

        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let removed: anyhow::Result<()> = async {
                // Let the engine release the daemon before waiting for it to stop.
                io.spawn_blocking(|| soloist::enable(false)).await??;
                this.update(cx, |this, cx| {
                    this.settle(cx);
                    this.state = SoloistState::Looking;
                })
                .ok();
                io.spawn(soloist::stopped()).await?;
                io.spawn_blocking(|| {
                    let removed = soloist::remove();
                    if removed.is_err() {
                        soloist::reload();
                    }
                    removed
                })
                .await?
            }
            .await;
            let build = io.spawn_blocking(soloist::installed).await.ok().flatten();
            this.update(cx, |this, cx| {
                this.task = None;
                this.removing = false;
                if let Err(error) = removed {
                    log::warn!("soloist: cannot remove the setup: {error:#}");
                    Toasts::with_detail(
                        Outcome::Failed,
                        "toast-soloist-remove-failed",
                        None,
                        format!("{error:#}"),
                        cx,
                    );
                } else {
                    // Uninstall has invalidated any download that is still in flight.
                    this.version_task = None;
                }
                this.build = build;
                this.settle(cx);
            })
            .ok();
        }));
    }

    fn stop_pairing(&mut self) {
        if self.state == SoloistState::Setup(SoloistStep::Pairing) {
            self.task = None;
            self.hint = None;
            self.blocked = None;
            self.manual = false;
        }
    }

    /// Takes the state from what is on disk and tells the engine when Soloist started or
    /// stopped being what plays. Answers whether it told the engine.
    fn settle(&mut self, cx: &mut Context<Self>) -> bool {
        let paired = self
            .session
            .read(cx)
            .soloist_account()
            .is_some_and(soloist::set_up_for);
        let ready = paired && soloist::enabled();
        self.state = match (&self.build, paired) {
            (Some(build), true) => SoloistState::Ready(build.clone()),
            _ => SoloistState::Off,
        };
        let switched = std::mem::replace(&mut self.in_use, ready) != ready;
        if switched {
            cx.emit(SoloistSwitched);
        }
        cx.notify();
        switched
    }
}
