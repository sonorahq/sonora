//! The list of what is downloaded, in the desktop app's own tables with two more beside them.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use rusqlite::{Connection, OptionalExtension as _, params};
use storage::Database;

use super::{CollectionKind, Set};
use crate::guard::attempt;

/// `songs` holds each downloaded track, since the desktop's table has only its id, and whether
/// its cover and lyrics were fetched too. `covers` pairs a cover's address with its large one.
const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS songs (
        provider TEXT NOT NULL,
        track_id TEXT NOT NULL,
        value TEXT NOT NULL,
        dressed INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (provider, track_id)
    );
    CREATE TABLE IF NOT EXISTS covers (
        small TEXT PRIMARY KEY,
        large TEXT NOT NULL
    );";

type Job = Box<dyn FnOnce(&mut Connection) -> Result<()> + Send>;

/// The database behind a thread of its own, which takes one job after another. A change is on the
/// disk before anything asked for after it is read.
pub(super) struct Store {
    jobs: Sender<Job>,
}

/// A downloaded track as it is stored.
pub(super) struct Row {
    pub track: music::Track,
    pub single: bool,
    pub done: bool,
    pub dressed: bool,
    /// When it was asked for, in seconds. The songs of one request share it.
    pub added: i64,
}

/// Everything stored for one account.
#[derive(Default)]
pub(super) struct Restored {
    pub tracks: Vec<Row>,
    pub sets: Vec<(CollectionKind, String, Set)>,
}

impl Store {
    pub fn new(file: PathBuf) -> Self {
        let (jobs, incoming) = channel();
        let started = std::thread::Builder::new()
            .name("sonora-downloads".into())
            .spawn(move || work(file, &incoming));
        if let Err(error) = started {
            log::error!("downloads: nothing will be listed: {error}");
        }
        Self { jobs }
    }

    fn write(
        &self,
        what: &'static str,
        job: impl FnOnce(&mut Connection) -> Result<()> + Send + 'static,
    ) {
        self.jobs
            .send(Box::new(move |connection| job(connection).context(what)))
            .ok();
    }

    /// Reads something once everything written before is in.
    pub fn read<T: Send + 'static>(
        &self,
        read: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Receiver<T> {
        let (sender, answer) = channel();
        self.jobs
            .send(Box::new(move |connection| {
                sender.send(read(connection)?).ok();
                Ok(())
            }))
            .ok();
        answer
    }

    pub fn flag(&self, key: &'static str) -> Option<i64> {
        self.read(move |connection| {
            let mut statement = connection.prepare("SELECT value FROM flags WHERE key = ?")?;
            Ok(statement.query_row([key], |row| row.get(0)).optional()?)
        })
        .recv()
        .ok()
        .flatten()
    }

    pub fn set_flag(&self, key: &'static str, value: i64) {
        self.write("cannot keep a setting", move |connection| {
            connection.execute(
                "INSERT OR REPLACE INTO flags (key, value) VALUES (?, ?)",
                params![key, value],
            )?;
            Ok(())
        });
    }

    pub fn covers(&self) -> Vec<(String, String)> {
        self.read(|connection| {
            let mut statement = connection.prepare("SELECT small, large FROM covers")?;
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.filter_map(Result::ok).collect())
        })
        .recv()
        .unwrap_or_default()
    }

    pub fn pair_covers(&self, small: String, large: String) {
        self.write("cannot list a cover", move |connection| {
            connection.execute(
                "INSERT OR REPLACE INTO covers (small, large) VALUES (?, ?)",
                [small, large],
            )?;
            Ok(())
        });
    }

    pub fn unpair_covers(&self, gone: Vec<String>) {
        self.write("cannot drop covers", move |connection| {
            let transaction = connection.transaction()?;
            for small in gone {
                transaction.execute("DELETE FROM covers WHERE small = ?", [small])?;
            }
            Ok(transaction.commit()?)
        });
    }

    /// What is stored for the account at `place`, in the order it was asked for.
    pub fn restore(&self, place: String) -> Receiver<Restored> {
        self.read(move |connection| {
            let mut statement = connection.prepare(
                "SELECT songs.value, single, done, dressed, added_at FROM downloads
                 JOIN songs USING (provider, track_id) WHERE provider = ? ORDER BY added_at, downloads.rowid",
            )?;
            let rows = statement.query_map([&place], |row| {
                Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
            })?;
            let tracks = rows
                .filter_map(Result::ok)
                .filter_map(|(value, single, done, dressed, added)| {
                    Some(Row { track: parsed(&value)?, single, done, dressed, added })
                })
                .collect();
            let mut statement = connection.prepare(
                "SELECT kind, set_id, value FROM downloaded_sets WHERE provider = ? ORDER BY added_at, rowid",
            )?;
            let rows = statement
                .query_map([&place], |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get::<_, String>(2)?)))?;
            let sets = rows
                .filter_map(Result::ok)
                .filter_map(|(kind, id, value)| Some((CollectionKind::named(&kind)?, id, parsed(&value)?)))
                .collect();
            Ok(Restored { tracks, sets })
        })
    }

    /// The covers of everything stored, whatever account it belongs to.
    pub fn covers_in_use(&self) -> Receiver<Vec<String>> {
        self.read(|connection| {
            let mut found = Vec::new();
            let mut statement = connection.prepare("SELECT value FROM songs")?;
            for value in statement
                .query_map([], |row| row.get::<_, String>(0))?
                .flatten()
            {
                found.extend(
                    parsed::<music::Track>(&value)
                        .and_then(|track| track.cover)
                        .map(|cover| cover.to_string()),
                );
            }
            let mut statement = connection.prepare("SELECT value FROM downloaded_sets")?;
            for value in statement
                .query_map([], |row| row.get::<_, String>(0))?
                .flatten()
            {
                found.extend(
                    parsed::<Set>(&value).and_then(|set| set.head.cover().map(str::to_owned)),
                );
            }
            Ok(found)
        })
    }

    /// Lists tracks that are to be downloaded. One that is listed keeps what is known about it.
    pub fn enlist(&self, place: String, tracks: Vec<(music::Track, bool)>) {
        self.write("cannot list the downloads", move |connection| {
            let transaction = connection.transaction()?;
            let at = now();
            for (track, single) in tracks {
                let Some(id) = track.provider_id() else { continue };
                transaction.execute(
                    "INSERT INTO downloads (provider, track_id, single, done, added_at) VALUES (?1, ?2, ?3, 0, ?4)
                     ON CONFLICT (provider, track_id) DO UPDATE SET single = single OR excluded.single",
                    params![place, id, single, at],
                )?;
                transaction.execute(
                    "INSERT OR IGNORE INTO songs (provider, track_id, value) VALUES (?, ?, ?)",
                    params![place, id, serde_json::to_string(&track)?],
                )?;
            }
            Ok(transaction.commit()?)
        });
    }

    pub fn done(&self, place: String, id: String) {
        self.write("cannot list a finished download", move |connection| {
            connection.execute(
                "UPDATE downloads SET done = 1 WHERE provider = ? AND track_id = ?",
                [place, id],
            )?;
            Ok(())
        });
    }

    /// Notes that the cover and the lyrics of a track are there too.
    pub fn dressed(&self, place: String, id: String) {
        self.write("cannot list a cover", move |connection| {
            connection.execute(
                "UPDATE songs SET dressed = 1 WHERE provider = ? AND track_id = ?",
                [place, id],
            )?;
            Ok(())
        });
    }

    pub fn forget(&self, place: String, ids: Vec<String>) {
        self.write("cannot take downloads off the list", move |connection| {
            let transaction = connection.transaction()?;
            for id in ids {
                for table in ["downloads", "songs"] {
                    let sql = format!("DELETE FROM {table} WHERE provider = ? AND track_id = ?");
                    transaction.execute(&sql, [&place, &id])?;
                }
            }
            Ok(transaction.commit()?)
        });
    }

    pub fn forget_everything(&self) {
        self.write("cannot clear the list", |connection| {
            Ok(connection.execute_batch(
                "DELETE FROM downloads; DELETE FROM songs; DELETE FROM downloaded_sets;",
            )?)
        });
    }

    /// Writes an album or a playlist, which keeps its place among the others when it is there.
    pub fn keep_set(&self, place: String, kind: CollectionKind, id: String, set: Set) {
        self.write("cannot list a downloaded collection", move |connection| {
            connection.execute(
                "INSERT INTO downloaded_sets (provider, kind, set_id, value, added_at) VALUES (?, ?, ?, ?, ?)
                 ON CONFLICT (provider, kind, set_id) DO UPDATE SET value = excluded.value",
                params![place, kind.name(), id, serde_json::to_string(&set)?, now()],
            )?;
            Ok(())
        });
    }

    pub fn forget_set(&self, place: String, kind: CollectionKind, id: String) {
        self.write("cannot take a collection off the list", move |connection| {
            connection.execute(
                "DELETE FROM downloaded_sets WHERE provider = ? AND kind = ? AND set_id = ?",
                params![place, kind.name(), id],
            )?;
            Ok(())
        });
    }
}

fn parsed<T: serde::de::DeserializeOwned>(value: &str) -> Option<T> {
    serde_json::from_str(value)
        .inspect_err(|error| log::warn!("downloads: a stored entry is unreadable: {error}"))
        .ok()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

fn work(file: PathBuf, jobs: &Receiver<Job>) {
    let opened = Database::at(file).open().and_then(|connection| {
        connection
            .execute_batch(SCHEMA)
            .context("cannot prepare the list")?;
        Ok(connection)
    });
    let mut connection = match opened {
        Ok(connection) => connection,
        Err(error) => return log::error!("downloads: no list: {error:#}"),
    };
    while let Ok(job) = jobs.recv() {
        if let Some(Err(error)) = attempt(|| job(&mut connection)) {
            log::warn!("downloads: {error:#}");
        }
    }
}
