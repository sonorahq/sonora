use anyhow::{Context as _, Result};
use gpui::{Context, Entity, Task};

use crate::{AppSettings, Io, Outcome, Toasts};

/// The name Sonora's entry goes by in the Windows Run key.
#[cfg(target_os = "windows")]
const RUN_VALUE: &str = "Sonora";
/// Where Windows looks for the programs to start at login.
#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager records a startup program the user turned off, which outranks the Run key.
#[cfg(target_os = "windows")]
const APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// The line that marks a desktop entry as one Sonora wrote, so only that one is ever removed.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const MARKER: &str = "X-Sonora-Autostart=true";

/// Keeps the system's launch-at-login entry in step with `AppSettings::launch_at_login`. Each
/// launch applies the setting once: on writes the entry again, so it follows Sonora to wherever an
/// update moved it, and off quietly removes one Sonora left behind. Writes land in the order they
/// were asked for. A write that fails flips the setting back and says so.
pub struct Autostart {
    settings: Entity<AppSettings>,
    io: Io,
    /// The value last handed to the system, or `None` before the first one this launch.
    applied: Option<bool>,
    /// Counts the writes asked for, so a failure only resets the switch when nothing newer is
    /// queued behind it.
    asked: u64,
    /// What the last successful write left the system holding, or `None` before one.
    held: Option<bool>,
    task: Option<Task<()>>,
}

impl Autostart {
    pub fn new(settings: Entity<AppSettings>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.observe(&settings, |this, _, cx| this.apply(cx)).detach();
        let mut this = Self {
            settings,
            io,
            applied: None,
            asked: 0,
            held: None,
            task: None,
        };
        this.apply(cx);
        this
    }

    /// Hands the setting to the system when it differs from the last value handed over. Nothing
    /// changes while `settings.toml` is broken, since the default would remove an entry the user
    /// turned on.
    fn apply(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings.read(cx);
        if !settings.writable() {
            return;
        }
        let on = settings.launch_at_login();
        if self.applied == Some(on) {
            return;
        }
        let launch = self.applied.is_none();
        self.applied = Some(on);
        self.asked += 1;
        let asked = self.asked;
        let previous = self.task.take();
        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            // the write before this one finishes first, so switching on then off cannot end on
            if let Some(previous) = previous {
                previous.await;
            }
            let done = crate::join(io.spawn(register(on, launch))).await;
            this.update(cx, |this, cx| this.report(on, launch, asked, done, cx))
                .ok();
        }));
    }

    /// Says when a write failed and flips the setting back, so the switch shows what the system
    /// still does. A failed disable only shows on when an earlier write is known to have enabled.
    /// Tidying a leftover at launch fails quietly, and the next launch tries again. A failure with
    /// a newer write queued behind it is only logged, since that write decides where things end.
    fn report(
        &mut self,
        on: bool,
        launch: bool,
        asked: u64,
        done: Result<()>,
        cx: &mut Context<Self>,
    ) {
        let Err(error) = done else {
            self.held = Some(on);
            return;
        };
        log::warn!("autostart: cannot update the login entry: {error:#}");
        if (launch && !on) || asked != self.asked {
            return;
        }
        Toasts::show(Outcome::Failed, "toast-autostart-failed", cx);
        let still = !on && self.held == Some(true);
        self.applied = Some(still);
        self.settings
            .update(cx, |settings, cx| settings.set_launch_at_login(still, cx));
    }
}

/// Adds Sonora's login entry when `on`, and removes it otherwise. Inside Flatpak the background
/// portal keeps the entry, since the sandbox cannot write the host's autostart folder. `launch`
/// marks the first write of a launch, which for off only tidies up and on Windows leaves a Task
/// Manager disable in place.
async fn register(on: bool, launch: bool) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if std::path::Path::new("/.flatpak-info").exists() {
        // asking the portal to drop autostart at every launch could prompt the user each time
        if launch && !on {
            return Ok(());
        }
        return portal(on).await;
    }
    let _ = launch;
    entry(on)?;
    #[cfg(target_os = "windows")]
    if on && !launch {
        approve();
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
async fn portal(on: bool) -> Result<()> {
    let reason = i18n::t!("autostart-reason");
    let answer = ashpd::desktop::background::Background::request()
        .reason(reason.as_ref())
        .auto_start(on)
        .send()
        .await
        .context("cannot reach the background portal")?
        .response()
        .context("the background portal refused")?;
    anyhow::ensure!(
        answer.auto_start() == on,
        "the background portal left autostart {}",
        answer.auto_start()
    );
    Ok(())
}

/// Writes or removes `~/.config/autostart/sonora.desktop`, launching the AppImage Sonora came
/// from when there is one. Only an entry carrying `MARKER` is removed, since GNOME Tweaks and
/// other tools copy the menu entry to this same name.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn entry(on: bool) -> Result<()> {
    let path = dirs::config_dir()
        .context("no config folder")?
        .join("autostart")
        .join("sonora.desktop");
    if !on {
        return remove_ours(&path);
    }
    let program = std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .map_or_else(|| std::env::current_exe().map(launcher), Ok)
        .context("cannot find the running program")?;
    let file = format!(
        "[Desktop Entry]\nType=Application\nName=Sonora\nIcon=sonora\nExec={}\n\
         X-GNOME-Autostart-enabled=true\n{MARKER}\n",
        exec_quoted(&program)
    );
    // the switch turns off after a failed write, so an older entry must not keep starting Sonora
    write(&path, &file).inspect_err(|_| {
        remove_ours(&path).ok();
    })
}

/// Removes the desktop entry at `path` only when it carries `MARKER`.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn remove_ours(path: &std::path::Path) -> Result<()> {
    match std::fs::read(path) {
        Ok(file)
            if file
                .windows(MARKER.len())
                .any(|bytes| bytes == MARKER.as_bytes()) =>
        {
            remove(path)
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).context("cannot read the autostart entry")
        }
        _ => Ok(()),
    }
}

/// Writes or removes a LaunchAgent that opens Sonora at login.
#[cfg(target_os = "macos")]
fn entry(on: bool) -> Result<()> {
    const LABEL: &str = "dev.nolight.sonora";

    let path = dirs::home_dir()
        .context("no home folder")?
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"));
    if !on {
        return remove(&path);
    }
    let program = std::env::current_exe().context("cannot find the running program")?;
    let program = program
        .to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let file = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{program}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
</dict>
</plist>
"#
    );
    // the switch turns off after a failed write, so an older agent must not keep starting Sonora
    write(&path, &file).inspect_err(|_| {
        remove(&path).ok();
    })
}

/// Sets or deletes Sonora's value under the current user's Run key.
#[cfg(target_os = "windows")]
fn entry(on: bool) -> Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
    };

    /// The status a delete returns when there was nothing to delete.
    const NOT_FOUND: u32 = 2;

    let wide = |text: &std::ffi::OsStr| -> Vec<u16> { text.encode_wide().chain(Some(0)).collect() };
    let key = wide(RUN_KEY.as_ref());
    let name = wide(RUN_VALUE.as_ref());
    // SAFETY: every string is NUL-terminated, and the data length is the buffer's size in bytes.
    let status = match on {
        false => unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) },
        true => {
            let program = std::env::current_exe().context("cannot find the running program")?;
            let mut command = std::ffi::OsString::from("\"");
            command.push(program);
            command.push("\"");
            let data = wide(&command);
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            }
        }
    };
    match status {
        0 => Ok(()),
        NOT_FOUND if !on => Ok(()),
        status => Err(std::io::Error::from_raw_os_error(status as i32))
            .context("cannot update the Run key"),
    }
}

/// Clears a startup disable that Task Manager recorded for Sonora, since it outranks the Run key.
/// Only an enable the user asks for calls this, so a launch never undoes their choice there.
#[cfg(target_os = "windows")]
fn approve() {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyValueW};

    let wide = |text: &str| -> Vec<u16> {
        std::ffi::OsStr::new(text)
            .encode_wide()
            .chain(Some(0))
            .collect()
    };
    let (key, name) = (wide(APPROVED_KEY), wide(RUN_VALUE));
    // SAFETY: both strings are NUL-terminated. Nothing there to delete is the usual case.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
}

/// Writes the entry unless it already holds `file`, since macOS announces a rewritten LaunchAgent
/// as a new background item.
#[cfg(not(target_os = "windows"))]
fn write(path: &std::path::Path, file: &str) -> Result<()> {
    if std::fs::read(path).is_ok_and(|held| held == file.as_bytes()) {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).context("cannot create the autostart folder")?;
    }
    std::fs::write(path, file).context("cannot write the autostart entry")
}

#[cfg(not(target_os = "windows"))]
fn remove(path: &std::path::Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).context("cannot remove the autostart entry")
        }
        _ => Ok(()),
    }
}

/// Quotes a path for a desktop entry's `Exec` key: the quoting rule escapes `"`, `` ` ``, `$` and
/// `\` with a backslash, the string rule then doubles every backslash and spells line breaks as
/// `\n` and `\r`, and `%` is doubled.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn exec_quoted(program: &std::path::Path) -> String {
    let mut quoted = String::from("\"");
    for letter in program.to_string_lossy().chars() {
        match letter {
            '"' | '`' | '$' => quoted.extend(['\\', '\\', letter]),
            '\\' => quoted.push_str(r"\\\\"),
            '%' => quoted.push_str("%%"),
            '\n' => quoted.push_str(r"\n"),
            '\r' => quoted.push_str(r"\r"),
            _ => quoted.push(letter),
        }
    }
    quoted.push('"');
    quoted
}

/// The launcher beside a binary that nixpkgs' `wrapProgram` renamed to `.name-wrapped`, since only
/// the launcher sets the audio and GStreamer environment Sonora needs. Any other path comes back
/// as it is.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn launcher(program: std::path::PathBuf) -> std::path::PathBuf {
    let wrapper = program
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix('.')?.strip_suffix("-wrapped"))
        .map(|name| program.with_file_name(name));
    match wrapper {
        Some(wrapper) if wrapper.is_file() => wrapper,
        _ => program,
    }
}
