//! The core's log: a file for each of the last launches in the app's caches folder, and standard
//! error for a debugger. Nothing that signs the listener in is written to either.

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use log::{Level, LevelFilter, Log, Metadata, Record};
use music::redact;

use crate::{CoreError, Sonora};

/// How many launches before the current one keep their log, so a crash can still be read about
/// after a few more.
const KEPT: usize = 3;
/// How large the log of one launch may get, in bytes. Past that its older half goes.
const LIMIT: usize = 2 << 20;
/// How long a run of letters and digits has to be before an export takes it for a token.
const TOKEN: usize = 32;

/// The file of the running launch, for the export.
static CURRENT: Mutex<Option<PathBuf>> = Mutex::new(None);

struct Logger {
    file: Option<Mutex<Capped>>,
}

/// The file of the running launch, which stays under `limit`.
struct Capped {
    path: PathBuf,
    file: File,
    written: usize,
    limit: usize,
}

impl Capped {
    fn create(path: &Path, limit: usize) -> std::io::Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            file: File::create(path)?,
            written: 0,
            limit,
        })
    }

    /// Adds one line. One that would lead past the limit first has the older half of the file go,
    /// and when that fails the file starts over.
    fn add(&mut self, line: &str) -> std::io::Result<()> {
        if self.written > 0 && self.written + line.len() > self.limit {
            self.written = match self.halve() {
                Ok(left) => left,
                Err(_) => {
                    self.file = File::create(&self.path)?;
                    0
                }
            };
        }
        self.file.write_all(line.as_bytes())?;
        self.written += line.len();
        Ok(())
    }

    /// Keeps the newer half of the lines and answers how long that is. The old file stays until the
    /// new one is whole.
    fn halve(&mut self) -> std::io::Result<usize> {
        let bytes = std::fs::read(&self.path)?;
        let middle = bytes.len().saturating_sub(self.limit / 2);
        let from = bytes[middle..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |end| middle + end + 1);
        let fresh = self.path.with_extension("new");
        let mut file = File::create(&fresh)?;
        let note = b"earlier lines of this launch were dropped\n";
        file.write_all(note)?;
        file.write_all(&bytes[from..])?;
        std::fs::rename(&fresh, &self.path)?;
        self.file = file;
        Ok(note.len() + bytes.len() - from)
    }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let message = record.args().to_string();
        let line = format!("{seconds} {:5} {}\n", record.level(), redact(&message));
        eprint!("{line}");
        if let Some(file) = &self.file
            && let Ok(mut file) = file.lock()
        {
            file.add(&line).ok();
        }
    }

    fn flush(&self) {}
}

/// Starts logging to `path`, after the file of the last launch moved aside. A second call changes
/// nothing, and a file that cannot be made leaves only standard error.
pub(crate) fn start(path: &str) {
    let Ok(mut current) = CURRENT.lock() else {
        return;
    };
    if current.is_some() {
        return;
    }
    let path = PathBuf::from(path);
    rotate(&path);
    let file = Capped::create(&path, LIMIT).ok().map(Mutex::new);
    if log::set_boxed_logger(Box::new(Logger { file })).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
    *current = Some(path);
}

/// The log of the launch `back` launches ago, as in `core.2.log`.
fn earlier(path: &Path, back: usize) -> PathBuf {
    match back {
        0 => path.to_owned(),
        _ => path.with_extension(format!("{back}.log")),
    }
}

/// Moves every kept log one launch back, over the oldest.
fn rotate(path: &Path) {
    for back in (0..KEPT).rev() {
        std::fs::rename(earlier(path, back), earlier(path, back + 1)).ok();
    }
}

/// The kept logs in one text, the oldest launch first, without what looks like a secret.
fn collect(path: &Path) -> String {
    let mut whole = String::new();
    for back in (0..=KEPT).rev() {
        let Ok(bytes) = std::fs::read(earlier(path, back)) else {
            continue;
        };
        whole.push_str(&match back {
            0 => "This launch\n".to_owned(),
            1 => "1 launch ago\n".to_owned(),
            _ => format!("{back} launches ago\n"),
        });
        for line in String::from_utf8_lossy(&bytes).lines() {
            whole.push_str(&scrub(&redact(line)));
            whole.push('\n');
        }
        whole.push('\n');
    }
    whole
}

/// Hides every word of `line` that could sign somebody in or name them: long runs of letters and
/// digits, whatever follows `Bearer`, and mail addresses. It hides an id now and then, which a log
/// that leaves the phone can do without.
fn scrub(line: &str) -> String {
    let part = |c: char| c.is_ascii_alphanumeric() || "-_.+~@%/".contains(c);
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    let mut bearer = false;
    while !rest.is_empty() {
        let end = rest.find(|c| !part(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        if !word.is_empty() {
            match bearer {
                true => out.push_str("<token>"),
                false => out.push_str(&veil(word)),
            }
            bearer = word.eq_ignore_ascii_case("bearer");
        }
        let gap = after.find(part).unwrap_or(after.len());
        out.push_str(&after[..gap]);
        rest = &after[gap..];
    }
    out
}

/// One word of a line, or each part of a path, with a token or a mail address hidden.
fn veil(word: &str) -> String {
    let secret = |part: &str| {
        part.len() >= TOKEN
            && part.contains(|c: char| c.is_ascii_digit())
            && part.contains(|c: char| c.is_ascii_alphabetic())
    };
    word.split('/')
        .map(|part| match part.split_once('@') {
            Some((name, host)) if !name.is_empty() && host.contains('.') => "<mail>",
            _ if secret(part) => "<token>",
            _ => part,
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[uniffi::export]
impl Sonora {
    /// Writes the logs of the last launches into the file `path`, for the listener to send on.
    pub fn export_log(&self, path: String) -> Result<(), CoreError> {
        let current = CURRENT.lock().ok().and_then(|current| current.clone());
        let text = current.map_or_else(String::new, |current| collect(&current));
        std::fs::write(path, text).map_err(|error| CoreError::Failed {
            message: error.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_hides_tokens_and_keeps_the_rest() {
        let token = "eyJhbGciOiJFUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJB";
        assert_eq!(
            scrub(&format!("sent {token}, refused")),
            "sent <token>, refused"
        );
        assert_eq!(
            scrub("Authorization: Bearer abc123"),
            "Authorization: Bearer <token>"
        );
        assert_eq!(
            scrub("signed in as some.one@example.org"),
            "signed in as <mail>"
        );
        let plain =
            "1766400000 WARN  player: cannot load dQw4w9WgXcQ: https://a.example/rest/stream (404)";
        assert_eq!(scrub(plain), plain);
    }

    #[test]
    fn a_log_that_grows_too_long_keeps_its_newer_lines() {
        let folder = std::env::temp_dir().join(format!("sonora-log-limit-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("core.log");
        let mut log = Capped::create(&path, 1_000).unwrap();
        for line in 0..500 {
            log.add(&format!("line {line}\n")).unwrap();
            let length = std::fs::metadata(&path).unwrap().len() as usize;
            assert!(
                length <= 1_000 && length == log.written,
                "{length} bytes after line {line}"
            );
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let files = std::fs::read_dir(&folder).unwrap().count();
        std::fs::remove_dir_all(&folder).ok();
        let mut lines = text.lines();
        assert_eq!(
            lines.next(),
            Some("earlier lines of this launch were dropped")
        );
        let numbers: Vec<usize> = lines
            .map(|line| line.strip_prefix("line ").unwrap().parse().unwrap())
            .collect();
        assert!(numbers.len() > 40 && numbers.last() == Some(&499));
        assert!(
            numbers.windows(2).all(|pair| pair[0] + 1 == pair[1]),
            "no line is cut or missing in between"
        );
        assert_eq!(files, 1);
    }

    #[test]
    fn a_new_launch_keeps_the_logs_before_it() {
        let folder = std::env::temp_dir().join(format!("sonora-log-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("core.log");
        for launch in 1..=5 {
            rotate(&path);
            std::fs::write(&path, format!("launch {launch}\n")).unwrap();
        }
        let text = collect(&path);
        std::fs::remove_dir_all(&folder).ok();
        let launches: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("launch "))
            .collect();
        assert_eq!(launches, ["launch 2", "launch 3", "launch 4", "launch 5"]);
    }
}
