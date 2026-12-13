//! Downloads and installs Soloist builds before their 90-day expiration.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail, ensure};

use super::archive;

/// Spotify's base URL for platform archives.
const CDN: &str = "https://soloist-builds.spotifycdn.com";

/// The hosts a download may be redirected to.
const HOSTS: [&str; 2] = ["spotifycdn.com", "spotify.com"];

const REDIRECTS: usize = 5;

/// Connection and total deadlines for the archive download.
const CONNECT_PATIENCE: Duration = Duration::from_secs(15);
const DOWNLOAD_PATIENCE: Duration = Duration::from_secs(10 * 60);

/// Maximum compressed archive size.
const ARCHIVE_LIMIT: usize = 64 * 1024 * 1024;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Lifetime of a Soloist build from its build date.
const LIFE: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// Refresh builds two weeks before expiration.
const KEEP: Duration = Duration::from_secs(76 * 24 * 60 * 60);

/// How long a program that just ran may stay locked before it is copied into place instead.
const SETTLE_PATIENCE: Duration = Duration::from_secs(15);
const SETTLE_FIRST: Duration = Duration::from_millis(100);
const SETTLE_LAST: Duration = Duration::from_secs(1);

/// Serializes installation and removal.
static STORE: Mutex<()> = Mutex::new(());

/// Removal counter used to discard downloads started before uninstall.
static REMOVALS: AtomicU64 = AtomicU64::new(0);

/// Exit code for an expired build.
pub(crate) const EXPIRED: i32 = 10;

/// How long a refresh waits after it found Spotify still publishing a refused build before it
/// downloads the current one again.
const REFUSED_RECHECK: Duration = DAY;

/// The build of the installed program, read from its `--version`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    pub version: String,
    /// Build timestamp when reported.
    built: Option<SystemTime>,
}

/// Checks Spotify's published build without replacing the installed program. The manual
/// updater lets the listener retry a refused build, while automatic refresh skips it.
pub async fn check_update(current: Build) -> Result<Option<Build>> {
    let latest = get(Download::Check).await?;
    match (latest.built, current.built) {
        (Some(latest_date), Some(current_date)) => {
            Ok((latest_date > current_date).then_some(latest))
        }
        _ => bail!("cannot compare soloist build dates"),
    }
}

impl Build {
    /// Whole days until expiration, when the build date is known.
    pub fn days_left(&self) -> Option<u64> {
        let end = self.built? + LIFE;
        let left = end.duration_since(SystemTime::now()).unwrap_or_default();
        Some(left.as_secs() / DAY.as_secs())
    }

    /// Whether the build takes `--audio-device`, which Soloist added in 1.4. An unreadable version
    /// counts as too old, since an unknown flag stops Soloist from starting.
    pub(crate) fn takes_audio_device(&self) -> bool {
        let mut parts = self.version.split('.').map(str::parse::<u32>);
        match (parts.next(), parts.next()) {
            (Some(Ok(major)), Some(Ok(minor))) => (major, minor) >= (1, 4),
            _ => false,
        }
    }

    /// Whether the build is old enough to replace.
    pub fn stale(&self) -> bool {
        self.age().is_some_and(|age| age >= KEEP)
    }

    fn expired(&self) -> bool {
        self.age().is_some_and(|age| age >= LIFE)
    }

    fn age(&self) -> Option<Duration> {
        SystemTime::now().duration_since(self.built?).ok()
    }
}

/// The archive Spotify publishes for this computer, or `None` where it builds none.
pub(crate) fn archive() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("soloist_release_x86_64.tar.gz"),
        ("linux", "aarch64") => Some("soloist_release_arm64.tar.gz"),
        ("linux", "arm") => Some("soloist_release_arm32.tar.gz"),
        ("macos", "aarch64") => Some("soloist_release_osx_arm64.tar.gz"),
        ("windows", "x86_64") => Some("soloist_release_windows_x86_64.zip"),
        _ => None,
    }
}

/// Keeps the installed binary outside the cache.
pub(crate) fn store() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("sonora")
        .join("soloist")
}

/// Path to the platform executable.
pub(crate) fn path() -> PathBuf {
    store().join(program())
}

/// Windows locks the running image, so the daemon uses a separate copy of the installed build.
pub(super) fn daemon_path() -> PathBuf {
    if cfg!(windows) {
        store().join("running").join(program())
    } else {
        path()
    }
}

/// Copies the current installed build after the previous daemon has stopped, on Windows only.
pub(super) fn prepare_daemon() -> Result<()> {
    if cfg!(windows) {
        let _held = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = store().join("running");
        std::fs::create_dir_all(&folder).context("cannot create the soloist daemon folder")?;
        let staging = tempfile::tempdir_in(folder).context("cannot stage the soloist daemon")?;
        let part = staging.path().join(program());
        std::fs::copy(path(), &part).context("cannot copy the installed soloist for launch")?;
        settle(&part, &daemon_path())?;
    }
    Ok(())
}

/// Hides the Windows console and uses the Nix loader when configured.
pub(crate) fn command(program: &Path) -> Command {
    #[cfg(target_os = "linux")]
    if let Some(launcher) = option_env!("SONORA_SOLOIST_LAUNCHER") {
        let mut command = Command::new(launcher);
        command.arg(program);
        return command;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut command = Command::new(program);
        command.creation_flags(CREATE_NO_WINDOW);
        command
    }
    #[cfg(not(windows))]
    Command::new(program)
}

/// Runs the installed binary to read its version. Blocks on the process.
pub fn installed() -> Option<Build> {
    let path = path();
    if !path.is_file() {
        return None;
    }
    probe(&path)
        .inspect_err(|error| log::warn!("soloist: the installed program is unusable: {error:#}"))
        .ok()
}

/// Downloads the build Spotify publishes now and installs it once it runs, whatever its version.
pub fn fetch() -> impl Future<Output = Result<Build>> {
    update(false)
}

/// Starts an installation. An automatic update skips builds Sonora went back from.
/// Removal invalidates the request even if it happens before the future is polled.
pub fn update(automatic: bool) -> impl Future<Output = Result<Build>> {
    get(if automatic {
        Download::Refresh
    } else {
        Download::Install
    })
}

/// Puts the build kept from before the last update back in place of the installed one, and
/// remembers the installed version so a refresh leaves it alone. Called with the daemon stopped.
/// Blocks on disk I/O and on the builds it runs.
pub(crate) fn roll_back() -> Result<Build> {
    let _held = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let earlier = earlier().context("no earlier soloist build to go back to")?;
    let current = probe(&path())?;
    let (path, previous) = (path(), previous_path());
    let swap = store().join(format!("soloist-swap{}", std::env::consts::EXE_SUFFIX));
    settle(&path, &swap)?;
    if let Err(error) = settle(&previous, &path) {
        settle(&swap, &path).ok();
        return Err(error);
    }
    settle(&swap, &previous)?;
    std::fs::write(refused_path(), &current.version)
        .context("cannot remember the refused build")?;
    Ok(earlier)
}

/// The build kept from before the last update, when it still runs and is neither the installed
/// version nor one Sonora went back from. Blocks on the builds it runs.
pub(crate) fn earlier() -> Option<Build> {
    let previous = previous_path();
    if !previous.is_file() {
        return None;
    }
    let earlier = probe(&previous).ok()?;
    let current = probe(&path()).ok()?;
    let refused = refused();
    (earlier.version != current.version && refused.as_deref() != Some(&earlier.version))
        .then_some(earlier)
}

/// Whether to check the release, install it explicitly, or refresh automatically.
#[derive(PartialEq, Eq)]
enum Download {
    Check,
    Install,
    Refresh,
}

fn get(mode: Download) -> impl Future<Output = Result<Build>> {
    let removals = REMOVALS.load(Ordering::Relaxed);
    async move {
        ensure!(
            REMOVALS.load(Ordering::Relaxed) == removals,
            "soloist was removed before the download began"
        );
        if mode == Download::Refresh {
            let waited = tokio::fs::metadata(refused_path())
                .await
                .and_then(|refused| refused.modified())
                .ok()
                .and_then(|checked| checked.elapsed().ok())
                .is_none_or(|elapsed| elapsed >= REFUSED_RECHECK);
            ensure!(
                waited,
                "spotify still published the refused build less than a day ago"
            );
        }
        let name = archive().context("spotify builds no soloist for this computer")?;
        let url = format!("{CDN}/{name}");
        log::info!("soloist: fetching {name} from spotify");
        let bytes = download(&url).await?;
        tokio::task::spawn_blocking(move || install(&bytes, name, removals, mode)).await?
    }
}

async fn download(url: &str) -> Result<Vec<u8>> {
    let redirects = reqwest::redirect::Policy::custom(|attempt| {
        let trusted = attempt.url().scheme() == "https"
            && attempt.url().host_str().is_some_and(|host| {
                HOSTS
                    .iter()
                    .any(|known| host == *known || host.ends_with(&format!(".{known}")))
            });
        match trusted && attempt.previous().len() <= REDIRECTS {
            true => attempt.follow(),
            false => attempt.error("the soloist download was sent somewhere unexpected"),
        }
    });
    let http = reqwest::Client::builder()
        .redirect(redirects)
        .connect_timeout(CONNECT_PATIENCE)
        .timeout(DOWNLOAD_PATIENCE)
        .build()
        .context("cannot build an http client")?;
    let mut response = http
        .get(url)
        .send()
        .await
        .context("cannot reach spotify's download server")?
        .error_for_status()
        .context("spotify's download server refused the request")?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .context("cannot read the soloist archive")?
    {
        ensure!(
            bytes.len() + chunk.len() <= ARCHIVE_LIMIT,
            "the soloist archive is too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Uninstalls Soloist and invalidates downloads in flight. Blocks on disk I/O.
pub(super) fn uninstall() -> Result<()> {
    let _held = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    REMOVALS.fetch_add(1, Ordering::Relaxed);
    super::clear(&store())
}

/// Probes Spotify's archive, and keeps the previous executable when installing.
fn install(bytes: &[u8], name: &str, removals: u64, mode: Download) -> Result<Build> {
    let program = archive::extract(bytes, name, &program())?;
    let _held = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    ensure!(
        REMOVALS.load(Ordering::Relaxed) == removals,
        "soloist was removed while it downloaded"
    );
    let folder = store();
    std::fs::create_dir_all(&folder)
        .with_context(|| format!("cannot create {}", folder.display()))?;
    let staging = tempfile::tempdir_in(&folder).context("cannot stage the program")?;
    let part = staging.path().join(self::program());
    std::fs::write(&part, program).with_context(|| format!("cannot write {}", part.display()))?;
    runnable(&part)?;
    let build = probe(&part)?;
    if mode == Download::Check {
        return Ok(build);
    }
    let retrying_refused = refused().as_deref() == Some(&build.version);
    if retrying_refused && mode == Download::Refresh {
        // the next refresh waits a day from now before it downloads again
        std::fs::write(refused_path(), &build.version).ok();
        bail!(
            "spotify still publishes soloist {}, which stopped songs here",
            build.version
        );
    }
    keep(&build);
    settle(&part, &path())?;
    if retrying_refused {
        std::fs::remove_file(refused_path()).ok();
    }
    log::info!("soloist: {} is installed", build.version);
    Ok(build)
}

/// Copies the installed build aside as the earlier one before `build` replaces it, when it
/// still runs and is another version.
fn keep(build: &Build) {
    let path = path();
    let Ok(current) = probe(&path) else {
        return;
    };
    if current.version == build.version {
        return;
    }
    if let Err(error) = std::fs::copy(&path, previous_path()) {
        log::warn!("soloist: cannot keep build {}: {error}", current.version);
    }
}

/// Where the build kept from before the last update lives.
fn previous_path() -> PathBuf {
    store().join(format!("soloist-previous{}", std::env::consts::EXE_SUFFIX))
}

/// The file naming the version Sonora went back from. Its time says when a refresh last found
/// Spotify publishing it.
fn refused_path() -> PathBuf {
    store().join("refused")
}

fn refused() -> Option<String> {
    let refused = std::fs::read_to_string(refused_path()).ok()?;
    let refused = refused.trim();
    (!refused.is_empty()).then(|| refused.to_owned())
}

/// Moves the probed program into place. Antivirus on Windows holds a program that just ran
/// open while it scans it, so a locked file is retried for a while and then copied instead.
fn settle(part: &Path, path: &Path) -> Result<()> {
    let started = Instant::now();
    let mut wait = SETTLE_FIRST;
    let error = loop {
        match std::fs::rename(part, path) {
            Ok(()) => return Ok(()),
            Err(error) if locked(&error) && started.elapsed() < SETTLE_PATIENCE => {
                std::thread::sleep(wait);
                wait = (wait * 2).min(SETTLE_LAST);
            }
            Err(error) => break error,
        }
    };
    if !locked(&error) {
        return Err(error)
            .with_context(|| format!("cannot move the program into {}", path.display()));
    }
    log::warn!("soloist: the new program stayed locked, copying it instead: {error}");
    std::fs::copy(part, path)
        .map(drop)
        .with_context(|| format!("cannot copy the program into {}", path.display()))
}

/// Whether Windows refused a file because another process has it open.
fn locked(error: &std::io::Error) -> bool {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    cfg!(windows)
        && matches!(
            error.raw_os_error(),
            Some(ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION)
        )
}

#[cfg(unix)]
fn runnable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .with_context(|| format!("cannot make {} runnable", path.display()))
}

#[cfg(not(unix))]
fn runnable(_path: &Path) -> Result<()> {
    Ok(())
}

/// Runs the program for its version and fails when it does not run or its build is too old.
pub(super) fn probe(path: &Path) -> Result<Build> {
    let output = command(path)
        .arg("--version")
        .output()
        .with_context(|| format!("cannot run {}", path.display()))?;
    if output.status.code() == Some(EXPIRED) {
        bail!("the soloist build is too old to run");
    }
    ensure!(
        output.status.success(),
        "soloist exited with {} when asked for its version{}",
        output.status,
        complaint(&output.stderr)
    );
    let build = read(&String::from_utf8_lossy(&output.stdout));
    ensure!(!build.expired(), "the soloist build is too old to run");
    Ok(build)
}

/// Parses the build line, leaving version and age unknown when it is unreadable.
fn read(output: &str) -> Build {
    let version = output
        .split_whitespace()
        .find(|word| word.contains('.') && word.starts_with(|first: char| first.is_ascii_digit()))
        .unwrap_or_default()
        .to_owned();
    let built = output
        .split_whitespace()
        .skip_while(|word| *word != "build")
        .nth(1)
        .and_then(|word| word.parse::<u64>().ok())
        .filter(|epoch| (1_500_000_000..4_100_000_000).contains(epoch))
        .map(|epoch| UNIX_EPOCH + Duration::from_secs(epoch));
    Build { version, built }
}

/// Returns the first stderr line for launch diagnostics.
fn complaint(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| format!(": {line}"))
        .unwrap_or_default()
}

/// Platform executable name.
fn program() -> String {
    format!("soloist{}", std::env::consts::EXE_SUFFIX)
}

#[cfg(test)]
mod tests {
    use super::read;

    #[test]
    fn audio_device_needs_soloist_1_4() {
        let takes = |line: &str| read(line).takes_audio_device();
        assert!(!takes(
            "soloist 1.3.10.2 build 1790000000 (20260920) (linux/x86_64)"
        ));
        assert!(takes(
            "soloist 1.4.0.33 build 1796213020 (20261202) (linux/x86_64)"
        ));
        assert!(takes(
            "soloist 2.0.0.7 build 1796623275 (20261207) (linux/x86_64)"
        ));
        assert!(!takes("soloist"));
    }
}
