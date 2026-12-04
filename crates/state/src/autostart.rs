use anyhow::{Context as _, Result};
use gpui::{Context, Entity, Task};

use crate::{AppSettings, Io, Outcome, Toasts};

/// The name Sonora's entry goes by in the Windows Run key.
#[cfg(target_os = "windows")]
const RUN_VALUE: &str = "Sonora";
/// Where Windows looks for the programs to start at login.
#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Keeps the system's launch-at-login entry in step with `AppSettings::launch_at_login`. Nothing
/// is touched until the setting is first turned on, and while it stays on each launch writes the
/// entry again, so it follows Sonora to wherever an update moved it. An entry that cannot be
/// written turns the setting back off and says so.
pub struct Autostart {
    settings: Entity<AppSettings>,
    io: Io,
    applied: bool,
    task: Option<Task<()>>,
}

impl Autostart {
    pub fn new(settings: Entity<AppSettings>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.observe(&settings, |this, _, cx| this.apply(cx)).detach();
        let mut this = Self {
            settings,
            io,
            applied: false,
            task: None,
        };
        this.apply(cx);
        this
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let on = self.settings.read(cx).launch_at_login();
        if on == self.applied {
            return;
        }
        self.applied = on;
        // shortcut: a toggle flipped back before the last write lands can race it, fine for a switch
        // clicked by hand; serialise the writes if that ever shows up
        self.task = Some(self.io.load(
            register(on),
            move |this: &mut Self, done, cx| {
                let Err(error) = done else {
                    return;
                };
                log::warn!("autostart: cannot update the login entry: {error:#}");
                Toasts::show(Outcome::Failed, "toast-autostart-failed", cx);
                if on {
                    this.applied = false;
                    this.settings
                        .update(cx, |settings, cx| settings.set_launch_at_login(false, cx));
                }
            },
            cx,
        ));
    }
}

/// Adds Sonora's login entry when `on`, and removes it otherwise. Inside Flatpak the background
/// portal keeps the entry, since the sandbox cannot write the host's autostart folder.
async fn register(on: bool) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if std::path::Path::new("/.flatpak-info").exists() {
        return portal(on).await;
    }
    entry(on)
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
/// from when there is one.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn entry(on: bool) -> Result<()> {
    let path = dirs::config_dir()
        .context("no config folder")?
        .join("autostart")
        .join("sonora.desktop");
    if !on {
        return remove(&path);
    }
    let program = std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .map_or_else(std::env::current_exe, Ok)
        .context("cannot find the running program")?;
    let file = format!(
        "[Desktop Entry]\nType=Application\nName=Sonora\nIcon=sonora\nExec={}\n\
         X-GNOME-Autostart-enabled=true\n",
        exec_quoted(&program)
    );
    write(&path, &file)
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
    write(&path, &file)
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

#[cfg(not(target_os = "windows"))]
fn write(path: &std::path::Path, file: &str) -> Result<()> {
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
/// `\` with a backslash, the string rule then doubles every backslash, and `%` is doubled.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn exec_quoted(program: &std::path::Path) -> String {
    let mut quoted = String::from("\"");
    for letter in program.to_string_lossy().chars() {
        match letter {
            '"' | '`' | '$' => quoted.extend(['\\', '\\', letter]),
            '\\' => quoted.push_str(r"\\\\"),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(letter),
        }
    }
    quoted.push('"');
    quoted
}
