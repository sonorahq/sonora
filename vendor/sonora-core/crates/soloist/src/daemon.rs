//! Soloist process lifecycle and log handling.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Split};
use tokio::process::{Child, ChildStderr, ChildStdout, Command};
use tokio::sync::Mutex;

use super::{DEVICE, binary, cache};
use music::output::Route;

/// Grace period before forcing the child to exit.
const GRACE: Duration = Duration::from_secs(2);

/// Marker for verbose Soloist logs.
const INTERNAL: &str = " [f:";

/// PID file for the last Soloist process Sonora launched.
const PID: &str = "sonora.pid";

/// Deadline for a stale process to release the data folder.
const RELEASE: Duration = Duration::from_secs(2);

/// Polling interval after signalling a stale process.
const RELEASE_POLL: Duration = Duration::from_millis(100);

/// A PipeWire socket name nothing listens on. Soloist's PipeWire output fades every pause and
/// resume, so Soloist is pointed here and falls back to its PulseAudio output, which cuts and
/// starts cleanly and reaches PipeWire through its PulseAudio server.
#[cfg(target_os = "linux")]
const NO_PIPEWIRE: &str = "sonora-soloist-uses-pulseaudio";

/// Allows only one Soloist launch or pairing to use the data folder at a time.
pub(super) static RUNNING: Mutex<()> = Mutex::const_new(());

/// Serializes reaping even if the launch that started it is cancelled.
static REAPING: Mutex<()> = Mutex::const_new(());

/// Starts Soloist with a stored key and pipes its logs for redaction. Callers hold
/// [`RUNNING`] while launching, and any stale process is reaped off the runtime thread.
pub(super) async fn launch(key: &str, data: &Path, flags: &[&OsStr]) -> Result<Daemon> {
    let path = binary::daemon_path();
    let reaping = REAPING.lock().await;
    let (stale, program) = (data.to_owned(), path.clone());
    let reaped = tokio::task::spawn_blocking(move || {
        let _held = reaping;
        reap(&stale, &program);
        binary::prepare_daemon()
    });
    reaped
        .await
        .context("cannot prepare the soloist daemon")??;
    let mut command = Command::from(binary::command(&path));
    command.arg("--device-name").arg(DEVICE);
    if let Err(error) = entrust(&path, key, data).await {
        log::warn!("soloist: {error:#}, so the key goes on the command line");
        command.arg("--api-key").arg(key);
    }
    command
        .arg("--data-dir")
        .arg(data)
        .arg("--cache-dir")
        .arg(cache())
        .args(flags)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "linux")]
    command.env("PIPEWIRE_REMOTE", NO_PIPEWIRE);
    route(&mut command, &path).await;
    tie(&mut command);
    let mut child = command
        .spawn()
        .with_context(|| format!("cannot start {}", path.display()))?;
    if let Some(pid) = child.id()
        && let Err(error) = std::fs::write(data.join(PID), pid.to_string())
    {
        log::warn!("soloist: cannot record the program's pid: {error}");
    }
    Ok(Daemon {
        stdout: child
            .stdout
            .take()
            .map(|pipe| BufReader::new(pipe).split(b'\n')),
        stderr: child
            .stderr
            .take()
            .map(|pipe| BufReader::new(pipe).split(b'\n')),
        child,
        key: key.to_owned(),
    })
}

/// Points Soloist at the output device chosen in settings while it is connected. Soloist plays
/// through PulseAudio on Linux, so a sink goes in `PULSE_SINK`. A macOS or Windows device goes in
/// `--audio-device`, which only builds from 1.4 on take. With no device chosen, one that is gone
/// or one Soloist cannot share, it plays on the system's default.
async fn route(command: &mut Command, program: &Path) {
    let executable = program.to_owned();
    let routed = tokio::task::spawn_blocking(move || {
        let route = music::output::chosen_route()?;
        let build = match route {
            Route::Sink(_) => None,
            Route::Device(_) => binary::probe(&executable).ok(),
        };
        Some((route, build))
    });
    match routed.await.ok().flatten() {
        None => {}
        Some((Route::Sink(sink), _)) => {
            command.env("PULSE_SINK", sink);
        }
        Some((Route::Device(device), Some(build))) if build.takes_audio_device() => {
            command.arg("--audio-device").arg(device);
        }
        Some((Route::Device(_), build)) => log::warn!(
            "soloist: {} cannot pick an output device, so it plays on the default",
            build.map_or_else(|| program.display().to_string(), |build| build.version)
        ),
    }
}

/// Stores the key over stdin to keep it off the command line. Cancelling launch kills the
/// key setup process.
async fn entrust(program: &Path, key: &str, data: &Path) -> Result<()> {
    let mut child = Command::from(binary::command(program))
        .arg("setup-api-key")
        .arg("--data-dir")
        .arg(data)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("cannot start {}", program.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        // Read stderr for early startup failures.
        stdin.write_all(format!("{key}\n").as_bytes()).await.ok();
    }
    let output = child.wait_with_output().await?;
    ensure!(
        output.status.success(),
        "soloist did not store the api key: {}",
        String::from_utf8_lossy(&output.stderr)
            .replace(key, "<key>")
            .lines()
            .next()
            .unwrap_or_default()
    );
    Ok(())
}

/// Reaps a verified stale process before reusing its data folder. Blocks for up to [`RELEASE`]
/// and, on Windows, on the processes that look the stale one up.
fn reap(data: &Path, program: &Path) {
    let pid = std::fs::read_to_string(data.join(PID))
        .ok()
        .and_then(|pid| pid.trim().parse::<u32>().ok());
    if let Some(pid) = pid {
        let legacy = binary::path();
        let stopped = if ended(pid, program, data) {
            Some(program)
        } else if cfg!(windows) && ended(pid, &legacy, data) {
            Some(legacy.as_path())
        } else {
            None
        };
        if let Some(program) = stopped {
            log::info!("soloist: ended a program an earlier run left behind (pid {pid})");
            // Wait for the signalled process to release the data folder.
            let deadline = Instant::now() + RELEASE;
            while alive(pid, program) && Instant::now() < deadline {
                std::thread::sleep(RELEASE_POLL);
            }
        }
    }
    std::fs::remove_file(data.join(PID)).ok();
}

/// Whether process `pid` still runs the program.
#[cfg(windows)]
fn alive(pid: u32, program: &Path) -> bool {
    let Some(name) = program.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    binary::command(Path::new("tasklist"))
        .args([
            "/NH",
            "/FI",
            &format!("PID eq {pid}"),
            "/FI",
            &format!("IMAGENAME eq {name}"),
        ])
        .output()
        .is_ok_and(|output| {
            String::from_utf8_lossy(&output.stdout)
                .to_lowercase()
                .contains(&name.to_lowercase())
        })
}

#[cfg(unix)]
fn alive(pid: u32, _program: &Path) -> bool {
    // SAFETY: signal 0 sends nothing, it only asks whether the process exists.
    libc::pid_t::try_from(pid).is_ok_and(|pid| unsafe { libc::kill(pid, 0) } == 0)
}

/// Matches the executable and the full `--data-dir` argument.
fn started_with(line: &str, program: &Path, data: &Path) -> bool {
    // Compare paths case-insensitively on Windows only.
    let fold = |text: &str| match cfg!(windows) {
        true => text.to_lowercase(),
        false => text.to_owned(),
    };
    let line = fold(&line.replace('"', ""));
    let flag = fold(&format!("--data-dir {}", data.to_string_lossy()));
    line.contains(&fold(&program.to_string_lossy()))
        && line.match_indices(&flag).any(|(at, _)| {
            line[at + flag.len()..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
        })
}

/// Reads a verified process's command line via PowerShell.
#[cfg(windows)]
fn command_line(pid: u32) -> Option<String> {
    let output = binary::command(Path::new("powershell"))
        .args([
            "-NoProfile",
            "-Command",
            // Force UTF-8 because PowerShell defaults to the OEM code page.
            &format!(
                "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
                 (Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').CommandLine"
            ),
        ])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Kills the process only if its command line and image match this installation.
#[cfg(windows)]
fn ended(pid: u32, program: &Path, data: &Path) -> bool {
    let Some(name) = program.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let ours = alive(pid, program)
        && command_line(pid).is_some_and(|line| started_with(&line, program, data));
    ours && binary::command(Path::new("taskkill"))
        .args([
            "/F",
            "/PID",
            &pid.to_string(),
            "/FI",
            &format!("IMAGENAME eq {name}"),
        ])
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Reads the Linux command line, converting NUL separators to spaces.
#[cfg(target_os = "linux")]
fn command_line(pid: libc::pid_t) -> Option<String> {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(String::from_utf8_lossy(&line).replace('\0', " "))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn command_line(pid: libc::pid_t) -> Option<String> {
    let output = std::process::Command::new("ps")
        .args(["-ww", "-p", &pid.to_string(), "-o", "command="])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Matches the executable and data folder before killing the process, including under Nix.
#[cfg(unix)]
fn ended(pid: u32, program: &Path, data: &Path) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    let ours = command_line(pid).is_some_and(|line| started_with(&line, program, data));
    // SAFETY: `kill` only sends a signal, and the pid was just checked to run our program.
    ours && unsafe { libc::kill(pid, libc::SIGKILL) } == 0
}

/// On Linux, stop Soloist when its launching thread exits and refuse to start if the app
/// exited before the child could install the parent-death signal.
#[cfg(target_os = "linux")]
fn tie(command: &mut Command) {
    // SAFETY: No pointers are passed to these process-control operations, and the pre-exec
    // closure does not allocate or take locks.
    unsafe {
        let parent = libc::getpid();
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // A parent that died before prctl cannot send us the signal retroactively or
            // receive a spawn error on the exec pipe.
            if libc::getppid() != parent {
                libc::_exit(libc::EXIT_FAILURE);
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn tie(_command: &mut Command) {}

/// Waits for the daemon and any outstanding reaping to release the data folder.
pub async fn stopped() {
    drop(RUNNING.lock().await);
    drop(REAPING.lock().await);
}

/// Owns the child and both pipes. A final refusal is read before reporting the exit.
pub(super) struct Daemon {
    child: Child,
    stdout: Option<Split<BufReader<ChildStdout>>>,
    stderr: Option<Split<BufReader<ChildStderr>>>,
    key: String,
}

impl Daemon {
    /// Watches until exit. A reported login refusal returns no exit status.
    pub(super) async fn wait(
        &mut self,
        mut on_line: impl FnMut(&str),
    ) -> std::io::Result<Option<ExitStatus>> {
        while self.stdout.is_some() || self.stderr.is_some() {
            let line = tokio::select! {
                line = next_line(&mut self.stdout) => line,
                line = next_line(&mut self.stderr) => line,
            };
            if let Some(line) = line {
                let line = line.replace(&self.key, "<key>");
                if line.contains(INTERNAL) {
                    log::trace!("soloist: {line}");
                } else {
                    log::debug!("soloist: {line}");
                }
                on_line(&line);
                if line.contains("login failed") {
                    return Ok(None);
                }
            }
        }
        self.child.wait().await.map(Some)
    }

    /// Gives the child time to close its sign-in store before killing it.
    pub(super) async fn stop(&mut self) {
        #[cfg(unix)]
        interrupt(&self.child);
        #[cfg(not(unix))]
        self.child.start_kill().ok();
        let drained = tokio::time::timeout(GRACE, async {
            while self.wait(|_| {}).await?.is_none() {}
            Ok::<_, std::io::Error>(())
        })
        .await;
        if !matches!(drained, Ok(Ok(()))) {
            self.child.kill().await.ok();
        }
    }
}

/// Reads a pipe until EOF and disables its branch once it is drained.
async fn next_line<R: tokio::io::AsyncBufRead + Unpin>(
    pipe: &mut Option<Split<R>>,
) -> Option<String> {
    let Some(lines) = pipe else {
        return std::future::pending().await;
    };
    match lines.next_segment().await {
        Ok(Some(bytes)) => {
            let bytes = bytes.strip_suffix(b"\r").unwrap_or(&bytes);
            Some(String::from_utf8_lossy(bytes).into_owned())
        }
        result => {
            if let Err(error) = result {
                log::debug!("soloist: cannot read a daemon pipe: {error}");
            }
            *pipe = None;
            None
        }
    }
}

#[cfg(unix)]
fn interrupt(child: &Child) {
    let Some(pid) = child.id().and_then(|pid| libc::pid_t::try_from(pid).ok()) else {
        return;
    };
    // SAFETY: The PID belongs to a child this process still owns.
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{BufRead as _, BufReader as BlockingReader, Write as _};
    use std::os::unix::process::CommandExt as _;

    // The helper starts with Sonora's normal pre-exec hook but waits before installing it.
    // The outer test ends the launching process during that wait.
    #[tokio::test]
    async fn a_child_does_not_start_after_its_launcher_exits() {
        const LAUNCHER: &str = "SONORA_TEST_SOLOIST_LAUNCHER";
        if std::env::var_os(LAUNCHER).is_some() {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", "printf 'soloist-executed\\n'"]);
            // SAFETY: Between fork and exec the hook only calls write and read.
            unsafe {
                command.pre_exec(|| {
                    let ready = b"soloist-pre-exec\n";
                    libc::write(libc::STDOUT_FILENO, ready.as_ptr().cast(), ready.len());
                    let mut release = 0u8;
                    libc::read(libc::STDIN_FILENO, (&mut release as *mut u8).cast(), 1);
                    Ok(())
                });
            }
            let mut command = Command::from(command);
            tie(&mut command);
            let _ = command.spawn();
            return;
        }

        let mut launcher = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "daemon::tests::a_child_does_not_start_after_its_launcher_exits",
                "--nocapture",
                // One test thread puts the test's name in front of the first line.
                "--test-threads=2",
            ])
            .env(LAUNCHER, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = launcher.stdout.take().unwrap();
        let mut input = launcher.stdin.take().unwrap();
        let (line, lines) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            for text in BlockingReader::new(stdout).lines().map_while(Result::ok) {
                if line.send(text).is_err() {
                    break;
                }
            }
        });
        let ready = loop {
            match lines.recv_timeout(Duration::from_secs(5)) {
                Ok(text) if text == "soloist-pre-exec" => break true,
                Ok(_) => {}
                Err(_) => break false,
            }
        };
        // This is the test's own subprocess. Its fake child is still blocked on our pipe.
        let _ = launcher.kill();
        launcher.wait().unwrap();
        assert!(ready, "the test helper never reached pre-exec");
        input.write_all(b"1").unwrap();

        let mut executed = false;
        loop {
            match lines.recv_timeout(Duration::from_secs(5)) {
                Ok(text) => executed |= text == "soloist-executed",
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(error) => panic!("the test helper did not exit: {error}"),
            }
        }
        reader.join().unwrap();
        assert!(
            !executed,
            "Soloist ran after its launcher died during pre-exec"
        );
    }
}
