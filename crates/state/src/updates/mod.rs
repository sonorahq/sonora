mod build;
mod install;
mod staged;

use std::io::Write as _;
use std::mem::DropGuard;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui::{Context, Entity, SharedString, Subscription, Task};
use i18n::t;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::task::AbortHandle;

use crate::{AppSettings, Io, Outcome, Toast, Toasts, join};
use install::{Install, hex};
use staged::Staged;

pub use staged::start_staged;

const RELEASES: &str = "https://api.github.com/repos/sonorahq/sonora/releases";
/// Where GitHub serves the assets of a release, under its tag.
const DOWNLOADS: &str = "https://github.com/sonorahq/sonora/releases/download";
const SUMS: &str = "SHA256SUMS";
/// The tag of the one nightly prerelease. The older `nightly` release is immutable and frozen, so
/// its tag can never be reused.
const NIGHTLY_TAG: &str = "nightly-build";
/// What the nightly workflow puts before the version label in the nightly release's title.
const NIGHTLY_TITLE: &str = "Nightly ";
/// How many leading hex digits of a commit hash the version row shows, as `git` abbreviates it.
const SHORT_COMMIT: usize = 7;
/// The steps a download counts its progress in, so it fits an atomic integer.
const PROGRESS_STEPS: f32 = 10_000.;
/// How many downloaded chunks may wait for the disk before the download waits too.
const KEPT_CHUNKS: usize = 16;
/// How often a running Sonora asks GitHub again, so a copy left open in the tray for days still
/// hears about a release.
const POLL: Duration = Duration::from_secs(6 * 60 * 60);
/// How long a look waits on GitHub before it counts as failed, so a stalled connection never
/// leaves a check loading.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(20);
/// Held while an update is prepared or cleared away.
static STAGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
pub(crate) const AGENT: &str = concat!(
    "sonora/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/sonorahq/sonora)"
);

/// The builds Sonora updates to. Stable follows tagged releases, and Nightly follows the build
/// of main the nightly workflow publishes every night.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Stable,
    Nightly,
}

impl Channel {
    pub const ALL: [Self; 2] = [Self::Stable, Self::Nightly];

    /// The channel the running build came from.
    pub fn running() -> Self {
        build::Build::current().channel
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }

    /// Reads a stored id. An empty or unknown one means the channel of the running build.
    pub fn from_id(id: &str) -> Self {
        match id {
            "stable" => Self::Stable,
            "nightly" => Self::Nightly,
            _ => Self::running(),
        }
    }

    pub fn label(self) -> SharedString {
        match self {
            Self::Stable => t!("update-channel-stable"),
            Self::Nightly => t!("update-channel-nightly"),
        }
    }

    fn url(self) -> String {
        match self {
            Self::Stable => format!("{RELEASES}/latest"),
            Self::Nightly => format!("{RELEASES}/tags/{NIGHTLY_TAG}"),
        }
    }

    /// Where the checksums of `version` are published, or `None` when it is no version. The
    /// address is built from the version's numbers alone, so text from a tampered manifest cannot
    /// lead it to another repository.
    fn sums(self, version: &str) -> Option<String> {
        let (major, minor, patch, _) = ordered(version)?;
        Some(match self {
            Self::Stable => format!("{DOWNLOADS}/v{major}.{minor}.{patch}/{SUMS}"),
            Self::Nightly => format!("{DOWNLOADS}/{NIGHTLY_TAG}/{SUMS}"),
        })
    }
}

/// The package's displayed version, falling back to the compiled version for portable copies.
pub fn version() -> &'static str {
    &build::Build::current().version
}

/// The shortened hash of the commit a nightly was built from, or `None` for a stable release
/// and for a build that does not know its commit.
pub fn commit() -> Option<&'static str> {
    let build = build::Build::current();
    if build.channel != Channel::Nightly {
        return None;
    }
    let commit = build.commit.as_deref()?;
    Some(commit.get(..SHORT_COMMIT).unwrap_or(commit))
}

/// Whether this copy of Sonora installs its own updates, which is when a channel can be chosen.
/// A copy a package manager installed, or a portable one, does not.
pub fn updates_itself() -> bool {
    Install::current().updates_itself()
}

/// Whether an update may download in the background and go in on the next start. A Windows install
/// for all users, or a Sonora run as administrator, only offers its updates.
pub fn stages_updates() -> bool {
    Install::current().stages()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub page: String,
    /// The asset this install updates from, when the release carries one.
    package: Option<Asset>,
    sums: Option<String>,
}

impl Release {
    fn installable(&self) -> bool {
        updates_itself() && self.package.is_some() && self.sums.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Quiet,
    Offered(Release),
    /// The listener asked to install the release, which is downloading.
    Fetching(Release),
    /// The release is downloaded and prepared, and goes in the next time Sonora starts.
    Ready(Release),
    Failed,
}

pub struct Updates {
    state: UpdateState,
    settings: Entity<AppSettings>,
    http: reqwest::Client,
    io: Io,
    task: Option<Task<()>>,
    /// The channel chosen in settings when Sonora last looked, so a different choice looks again.
    channel: Channel,
    /// Whether updates install themselves, as settings had it when Sonora last looked.
    automatic: bool,
    /// The version whose card the listener closed, which later looks leave quiet.
    dismissed: Option<String>,
    /// The loading toast of a look the listener asked for, which the look settles when it ends.
    checking: Option<usize>,
    /// When a look last heard back from GitHub, in Unix seconds.
    checked_at: Option<i64>,
    /// Whether the last look failed to hear back from GitHub.
    check_failed: bool,
    /// The newer version the last look found, which stays known after its card is closed.
    found: Option<String>,
    /// The version a look is downloading in the background, so a check asked for meanwhile says so.
    staging: Option<String>,
    /// How far the running download has got, in [`PROGRESS_STEPS`], written on tokio.
    progress: Arc<AtomicU32>,
    _settings: Subscription,
    _poll: Task<()>,
}

impl Updates {
    pub fn new(settings: Entity<AppSettings>, io: Io, cx: &mut Context<Self>) -> Self {
        let (channel, automatic) = wishes(&settings, cx);
        let watch = cx.observe(&settings, |this: &mut Self, settings, cx| {
            let (channel, automatic) = wishes(&settings, cx);
            if channel == this.channel && automatic == this.automatic {
                return;
            }
            let moved = channel != this.channel;
            this.channel = channel;
            this.automatic = automatic;
            this.task = None;
            this.staging = None;
            if moved {
                this.found = None;
                this.checked_at = None;
                this.check_failed = false;
            }
            this.state = UpdateState::Quiet;
            cx.notify();
            if moved || !automatic {
                forget(&this.io);
            }
            this.look(moved, cx);
            match (this.task.is_some(), this.checking) {
                (false, _) => this.report(Heard::Abandoned, cx),
                // A look the listener asked for carries on in the new one, which starts by asking.
                (true, Some(id)) => {
                    Toasts::settle(id, Toast::new(Outcome::Loading, "update-checking"), cx)
                }
                (true, None) => {}
            }
        });
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update(cx, |this, cx| this.look(false, cx)).is_err() {
                    break;
                }
            }
        });
        let mut updates = Self {
            state: UpdateState::Quiet,
            settings,
            http: music::tls::client(),
            io,
            task: None,
            channel,
            automatic,
            dismissed: None,
            checking: None,
            checked_at: None,
            check_failed: false,
            found: None,
            staging: None,
            progress: Arc::default(),
            _settings: watch,
            _poll: poll,
        };
        updates.look(false, cx);
        updates
    }

    pub fn state(&self) -> &UpdateState {
        &self.state
    }

    pub fn offered(&self) -> Option<&Release> {
        match &self.state {
            UpdateState::Offered(release) => Some(release),
            _ => None,
        }
    }

    pub fn installable(&self) -> bool {
        self.offered().is_some_and(Release::installable)
    }

    /// Whether a look the listener asked for is still waiting on GitHub.
    pub fn checking(&self) -> bool {
        self.checking.is_some()
    }

    /// When Sonora last heard back from GitHub, in Unix seconds, or `None` before the first look
    /// of this run has.
    pub fn checked_at(&self) -> Option<i64> {
        self.checked_at
    }

    /// Whether the last look could not reach GitHub or read its answer.
    pub fn check_failed(&self) -> bool {
        self.check_failed
    }

    /// The newer version the last look found, or `None` when it found the running build newest
    /// or no look has heard back yet.
    pub fn found(&self) -> Option<&str> {
        self.found.as_deref()
    }

    /// How far the running download has got, from 0 to 1, or `None` while nothing downloads or
    /// the server has not said how large the update is. It is written off the main thread, so a
    /// view that shows it redraws on its own while the state is [`UpdateState::Fetching`].
    pub fn progress(&self) -> Option<f32> {
        if !matches!(self.state, UpdateState::Fetching(_)) {
            return None;
        }
        match self.progress.load(Ordering::Relaxed) {
            0 => None,
            steps => Some(steps as f32 / PROGRESS_STEPS),
        }
    }

    /// Whether this copy can look for updates at all. A nightly a package manager installed
    /// follows the package manager instead.
    pub fn can_check(&self) -> bool {
        updates_itself() || Channel::running() == Channel::Stable
    }

    /// Looks for a newer build now because the listener asked, even with update checks turned
    /// off, and reports how the look went in a toast that loads until GitHub answers. A card the
    /// listener closed earlier comes back. An update that is downloading or ready only shows its
    /// card again.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        if self.checking.is_some() {
            return;
        }
        self.dismissed = None;
        if !self.can_check() {
            Toasts::show(Outcome::Info, "update-managed", cx);
            return;
        }
        if matches!(self.state, UpdateState::Fetching(_) | UpdateState::Ready(_)) {
            cx.notify();
            return;
        }
        self.checking = Some(Toasts::post(
            Toast::new(Outcome::Loading, "update-checking"),
            cx,
        ));
        if let Some(version) = self.staging.clone() {
            self.downloading(&version, cx);
        }
        cx.notify();
        if self.task.is_none() {
            self.look(true, cx);
        }
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if let UpdateState::Offered(release) | UpdateState::Ready(release) = &self.state {
            self.dismissed = Some(release.version.clone());
        }
        self.task = None;
        self.staging = None;
        self.state = UpdateState::Quiet;
        self.report(Heard::Abandoned, cx);
        cx.notify();
    }

    /// Turns the toast of a look the listener asked for into one that loads while the release it
    /// found downloads in the background, since the card only shows once it is ready.
    fn downloading(&mut self, version: &str, cx: &mut Context<Self>) {
        if let Some(id) = self.checking {
            Toasts::settle(
                id,
                Toast::new(Outcome::Loading, "update-downloading").name(version.to_owned()),
                cx,
            );
        }
    }

    /// Records what a look heard and settles the toast of a look the listener asked for: a
    /// success when the running build is the newest, a failure when GitHub could not be asked,
    /// and nothing when a release was found, since its card says so.
    fn report(&mut self, heard: Heard, cx: &mut Context<Self>) {
        match &heard {
            Heard::Latest | Heard::Found(_) => {
                self.checked_at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .map(|since| since.as_secs() as i64);
                self.check_failed = false;
                self.found = match &heard {
                    Heard::Found(version) => Some(version.clone()),
                    _ => None,
                };
            }
            Heard::Failed(_) => self.check_failed = true,
            Heard::Abandoned => {}
        }
        cx.notify();
        let Some(id) = self.checking.take() else {
            return;
        };
        match heard {
            Heard::Latest => Toasts::settle(
                id,
                Toast::new(Outcome::Done, "update-latest").name(version()),
                cx,
            ),
            Heard::Failed(error) => Toasts::settle(
                id,
                Toast::new(Outcome::Failed, "update-check-failed").detail(error),
                cx,
            ),
            Heard::Found(_) | Heard::Abandoned => Toasts::close(id, cx),
        }
    }

    /// Downloads the offered build, checks it against the release's checksums and puts it in
    /// place, then quits so the new build can start. A failure leaves the running build as it
    /// was and shows the failure instead of the offer.
    pub fn install(&mut self, cx: &mut Context<Self>) {
        let Some(release) = self.offered().cloned() else {
            return;
        };
        let (Some(package), Some(sums)) = (release.package.clone(), release.sums.clone()) else {
            return;
        };
        let version = release.version.clone();
        // The install takes over the task, so a look the listener asked for ends here.
        self.report(Heard::Abandoned, cx);
        self.state = UpdateState::Fetching(release);
        cx.notify();

        let http = self.http.clone();
        let io = self.io.clone();
        // A fresh counter, so an abandoned download that has not stopped yet writes where
        // nothing reads.
        let progress = Arc::new(AtomicU32::new(0));
        self.progress = progress.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let install = io.spawn(async move {
                let _staging = STAGING.lock().await;
                let (path, checksum) =
                    download(&http, &package, &sums, &version, &progress).await?;
                tokio::task::spawn_blocking(move || Install::current().apply(path, &checksum))
                    .await?
            });
            // Dropping this task abandons the install, so the tokio side stops with it rather
            // than putting in a release the listener walked away from.
            let _abandon =
                DropGuard::new(install.abort_handle(), |handle: AbortHandle| handle.abort());
            let applied = join(install).await;
            this.update(cx, |this, cx| this.finish(applied, cx)).ok();
        }));
    }

    /// Puts the update that is ready in place now instead of on the next start, then quits so
    /// the new build can start.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Ready(release) = &self.state else {
            return;
        };
        if self.task.is_some() {
            return;
        }
        let version = release.version.clone();
        let channel = self.channel;
        let http = self.http.clone();
        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let begun = join(io.spawn(async move {
                let staged = tokio::task::spawn_blocking(Staged::read)
                    .await?
                    .filter(|staged| staged.holds(&version, channel))
                    .context("the update is no longer staged")?;
                let held = staged.hold(&http).await?;
                tokio::task::spawn_blocking(move || staged.begin(&held)).await?
            }))
            .await;
            this.update(cx, |this, cx| this.finish(begun, cx)).ok();
        }));
    }

    /// Quits once an update is in place, or shows the failure and keeps the running build.
    fn finish(&mut self, applied: Result<()>, cx: &mut Context<Self>) {
        self.task = None;
        match applied {
            Ok(()) => cx.quit(),
            Err(error) => {
                log::warn!("updates: cannot install the new version: {error:#}");
                self.state = UpdateState::Failed;
                cx.notify();
            }
        }
    }

    /// Asks GitHub for the newest build on the chosen channel. `asked` marks a look the user
    /// started by switching channels, which runs even with update checks turned off. A copy a
    /// package manager installed follows its own build's channel, and a nightly one never looks.
    /// When updates install themselves, a release found is downloaded and prepared in the
    /// background and only shown once it is ready. A look while another runs, or while an
    /// update waits for the next start, does nothing.
    fn look(&mut self, asked: bool, cx: &mut Context<Self>) {
        let channel = match updates_itself() {
            true => self.channel,
            false if Channel::running() == Channel::Stable => Channel::Stable,
            false => return,
        };
        if !asked && !self.settings.read(cx).check_updates() {
            return;
        }
        if self.task.is_some()
            || matches!(self.state, UpdateState::Fetching(_) | UpdateState::Ready(_))
        {
            return;
        }
        let automatic = self.automatic;
        let http = self.http.clone();
        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let lookup = http.clone();
            let found = join(io.spawn(async move { latest(&lookup, channel).await })).await;
            let release = match found {
                Ok(Some(release)) => release,
                Ok(None) => {
                    this.update(cx, |this, cx| {
                        this.task = None;
                        this.report(Heard::Latest, cx);
                    })
                    .ok();
                    return;
                }
                Err(error) => {
                    log::warn!("updates: cannot ask github: {error:#}");
                    this.update(cx, |this, cx| {
                        this.task = None;
                        this.report(Heard::Failed(error.to_string()), cx);
                    })
                    .ok();
                    return;
                }
            };
            if !automatic || !release.installable() {
                this.update(cx, |this, cx| this.offer(release, cx)).ok();
                return;
            }
            this.update(cx, |this, cx| {
                this.staging = Some(release.version.clone());
                this.downloading(&release.version, cx);
            })
            .ok();
            let staging = release.clone();
            let staged = join(io.spawn(async move { stage(&http, &staging, channel).await })).await;
            this.update(cx, |this, cx| {
                this.staging = None;
                match staged {
                    Ok(staged) if this.channel == channel && this.automatic => {
                        // The manifest is written here rather than on tokio, so a look cancelled by
                        // a change in settings never leaves an update behind to install.
                        if let Err(error) = staged.write() {
                            log::warn!("updates: cannot stage {}: {error:#}", release.version);
                            this.offer(release, cx);
                            return;
                        }
                        log::info!("updates: {} is ready for the next start", staged.version);
                        this.task = None;
                        this.report(Heard::Found(release.version.clone()), cx);
                        if this.dismissed.as_deref() != Some(release.version.as_str()) {
                            this.state = UpdateState::Ready(release);
                            cx.notify();
                        }
                    }
                    // The change in settings that brought this about already cleared the update.
                    Ok(_) => {
                        this.task = None;
                        this.report(Heard::Abandoned, cx);
                    }
                    Err(error) => {
                        log::warn!("updates: cannot stage {}: {error:#}", release.version);
                        this.offer(release, cx);
                    }
                }
            })
            .ok();
        }));
    }

    /// Shows the card for `release` unless the listener already closed it once.
    fn offer(&mut self, release: Release, cx: &mut Context<Self>) {
        self.task = None;
        self.report(Heard::Found(release.version.clone()), cx);
        if self.dismissed.as_deref() == Some(release.version.as_str()) {
            return;
        }
        self.state = UpdateState::Offered(release);
        cx.notify();
    }
}

/// What a look heard back, which [`Updates::report`] records and tells the listener about.
enum Heard {
    /// The running build is the newest on its channel.
    Latest,
    /// A newer build is out, by its version, and its card is shown or on its way.
    Found(String),
    /// GitHub could not be asked, for the reason given.
    Failed(String),
    /// The look was cancelled before it heard anything.
    Abandoned,
}

/// The channel settings ask for and whether updates install themselves, which needs update
/// checks on, automatic installs on and a copy that may stage them.
fn wishes(settings: &Entity<AppSettings>, cx: &gpui::App) -> (Channel, bool) {
    let settings = settings.read(cx);
    let automatic = stages_updates() && settings.check_updates() && settings.auto_update();
    (settings.update_channel(), automatic)
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The newest build on `channel`, or `None` when the running build should stay.
async fn latest(http: &reqwest::Client, channel: Channel) -> Result<Option<Release>> {
    let published: Published = http
        .get(channel.url())
        .header("User-Agent", AGENT)
        .header("Accept", "application/vnd.github+json")
        .timeout(LOOKUP_TIMEOUT)
        .send()
        .await
        .context("cannot reach github")?
        .error_for_status()
        .context("github refused the release request")?
        .json()
        .await
        .context("cannot read the github release")?;

    let version = match channel {
        Channel::Stable => published.tag_name.trim_start_matches('v').to_owned(),
        Channel::Nightly => published
            .name
            .as_deref()
            .and_then(|name| name.strip_prefix(NIGHTLY_TITLE))
            .context("the nightly release names no version")?
            .to_owned(),
    };
    if !wanted(channel, &version) {
        return Ok(None);
    }
    let install = Install::current();
    let package = published
        .assets
        .iter()
        .find(|asset| install.wants(&asset.name))
        .cloned();
    let sums = published
        .assets
        .iter()
        .find(|asset| asset.name == SUMS)
        .map(|asset| asset.browser_download_url.clone());

    Ok(Some(Release {
        version,
        page: published.html_url,
        package,
        sums,
    }))
}

/// Deletes the staged update on tokio once no preparation is running.
fn forget(io: &Io) {
    io.spawn(async {
        let _staging = STAGING.lock().await;
        tokio::task::spawn_blocking(Staged::clear).await.ok();
    });
}

/// Downloads `release` and prepares it beside the running copy, unless an earlier run already
/// did. The result is not written down yet, which is left to the caller. A version an earlier
/// launch put in place without it starting is refused, so the card offers it instead.
/// One stage runs at a time, and a clear waits for it, since a look a change in settings
/// abandoned keeps running on tokio and prepares into the same place beside the running copy.
async fn stage(http: &reqwest::Client, release: &Release, channel: Channel) -> Result<Staged> {
    let _staging = STAGING.lock().await;
    let earlier = tokio::task::spawn_blocking(Staged::read).await?;
    if let Some(earlier) =
        earlier.filter(|earlier| earlier.version == release.version && earlier.channel == channel)
    {
        if earlier.tried {
            anyhow::bail!("an earlier launch could not start it");
        }
        if earlier
            .prepared
            .as_ref()
            .is_some_and(|prepared| prepared.exists())
        {
            return Ok(earlier);
        }
    }
    tokio::task::spawn_blocking(Staged::clear).await?;

    let package = release
        .package
        .as_ref()
        .context("the release has no package")?;
    let sums = release
        .sums
        .as_deref()
        .context("the release has no checksums")?;
    let (path, checksum) =
        download(http, package, sums, &release.version, &AtomicU32::new(0)).await?;
    let prepared = tokio::task::spawn_blocking(move || Install::current().prepare(path)).await??;
    Ok(Staged {
        version: release.version.clone(),
        channel,
        prepared: Some(prepared),
        checksum,
        tried: false,
    })
}

/// Fetches the checksums at `sums` and gives the one listed for the asset this install updates
/// from.
async fn listed(http: &reqwest::Client, sums: &str) -> Result<String> {
    let listed = http
        .get(sums)
        .header("User-Agent", AGENT)
        .send()
        .await
        .context("cannot reach the checksums")?
        .error_for_status()
        .context("the checksums are missing")?
        .text()
        .await
        .context("cannot read the checksums")?;
    let install = Install::current();
    listed
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| install.wants(name.trim()))
        .map(|(sum, _)| sum.trim().to_ascii_lowercase())
        .context("the release lists no checksum for the update")
}

/// Streams the asset into the update folder while hashing it, and keeps it only when the hash
/// matches the one the release lists. Returns the file, which is deleted when the path is
/// dropped, and that hash. How far it has got goes into `progress` in [`PROGRESS_STEPS`] whenever
/// the server says how large the asset is.
async fn download(
    http: &reqwest::Client,
    package: &Asset,
    sums: &str,
    version: &str,
    progress: &AtomicU32,
) -> Result<(tempfile::TempPath, String)> {
    let expected = listed(http, sums).await?;

    let mut response = http
        .get(&package.browser_download_url)
        .header("User-Agent", AGENT)
        .send()
        .await
        .context("cannot reach the update")?
        .error_for_status()
        .context("the update is missing")?;

    // The disk and the hash take each chunk on a blocking thread, so a slow disk never holds up
    // an async worker. A few chunks queue between them while the network runs ahead.
    let (chunks, queued) = tokio::sync::mpsc::channel(KEPT_CHUNKS);
    let prefix = format!("sonora-{version}-");
    let suffix = format!("-{}", package.name);
    let keeper = tokio::task::spawn_blocking(move || keep(queued, &prefix, &suffix));
    let total = response.content_length().filter(|total| *total > 0);
    let mut received = 0_u64;
    while let Some(chunk) = response.chunk().await.context("cannot read the update")? {
        received += chunk.len() as u64;
        // a keeper that stopped taking chunks failed, and says why below
        if chunks.send(chunk).await.is_err() {
            break;
        }
        if let Some(total) = total {
            let done = (received as f32 / total as f32).min(1.);
            progress.store((done * PROGRESS_STEPS) as u32, Ordering::Relaxed);
        }
    }
    drop(chunks);
    let (path, checksum) = keeper.await.context("the update keeper failed")??;
    if checksum != expected {
        anyhow::bail!("the update does not match its checksum");
    }
    Ok((path, checksum))
}

/// Writes every chunk `queued` brings into a new file of the update folder while hashing it, and
/// gives the file and its SHA-256 once the download closes the queue. It blocks on the disk.
fn keep(
    mut queued: tokio::sync::mpsc::Receiver<impl AsRef<[u8]>>,
    prefix: &str,
    suffix: &str,
) -> Result<(tempfile::TempPath, String)> {
    let folder = staged::folder().unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&folder).context("cannot make the update folder")?;
    let mut file = tempfile::Builder::new()
        .prefix(prefix)
        .suffix(suffix)
        .tempfile_in(&folder)
        .context("cannot keep the update")?;
    let mut hasher = Sha256::new();
    while let Some(chunk) = queued.blocking_recv() {
        hasher.update(chunk.as_ref());
        file.write_all(chunk.as_ref())
            .context("cannot keep the update")?;
    }
    Ok((file.into_temp_path(), hex(&hasher.finalize())))
}

/// Whether `offered` on `channel` should replace the running build. Within the running build's
/// own channel only a newer build counts. From the other channel any build does, since choosing
/// that channel asks to move to it.
fn wanted(channel: Channel, offered: &str) -> bool {
    if channel != Channel::running() {
        return true;
    }
    match (ordered(offered), ordered(version())) {
        (Some(offered), Some(running)) => offered > running,
        _ => false,
    }
}

/// Splits a version into its release numbers and, for a nightly label such as
/// `0.44.2-nightly.20261026`, the date it was built. A stable version has 0 for the date.
fn ordered(version: &str) -> Option<(u64, u64, u64, u64)> {
    let (core, rest) = version
        .trim()
        .split_once(['-', '+'])
        .unwrap_or_else(|| (version.trim(), ""));
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let date = rest
        .strip_prefix("nightly.")
        .and_then(|date| date.parse().ok())
        .unwrap_or(0);
    Some((parts.next()??, parts.next()??, parts.next()??, date))
}

#[cfg(test)]
mod tests {
    use super::*;
    use install::Held;

    #[test]
    fn a_tampered_version_stays_in_the_release_folder() {
        assert_eq!(
            Channel::Stable
                .sums("9.9.9-/../../../../../evil/repo")
                .as_deref(),
            Some("https://github.com/sonorahq/sonora/releases/download/v9.9.9/SHA256SUMS")
        );
        assert_eq!(Channel::Stable.sums("../../evil"), None);
    }

    #[test]
    fn a_file_changed_after_its_download_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("update");
        std::fs::write(&path, "update").unwrap();
        let checksum = hex(&Sha256::digest("update"));
        assert!(Held::open(&path, &checksum).is_ok());

        std::fs::write(&path, "tampered").unwrap();
        assert!(Held::open(&path, &checksum).is_err());
    }

    #[test]
    fn an_update_on_a_network_share_is_refused() {
        assert_eq!(
            install::local_path(r"\\?\C:\Users\me\Sonora-Setup.exe").unwrap(),
            std::path::PathBuf::from(r"C:\Users\me\Sonora-Setup.exe")
        );
        assert!(install::local_path(r"\\?\UNC\localhost@8080\share\Sonora-Setup.exe").is_err());
        assert!(install::local_path(r"\\server\share\Sonora-Setup.exe").is_err());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_held_update_cannot_be_changed() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("setup");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("update");
        std::fs::write(&path, "update").unwrap();
        let _held = Held::open(&path, &hex(&Sha256::digest("update"))).unwrap();

        assert!(std::fs::write(&path, "tampered").is_err());
        assert!(std::fs::rename(&path, folder.join("aside")).is_err());
        assert!(std::fs::rename(&folder, root.path().join("aside")).is_err());
        assert!(std::fs::remove_file(&path).is_err());
    }
}
