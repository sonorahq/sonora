mod cache;

use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result};
use rusqlite::Connection;

pub use cache::Cache;

/// How many finished connections one database keeps open for the next caller. A burst of
/// parallel readers opens more, and the ones past this are closed as they come back.
const IDLE: usize = 4;
/// The page cache of each connection, in KiB, which sqlite takes as a negative `cache_size`.
const CACHE_KIB: i64 = 8 * 1024;
/// How large the write-ahead log may stay once a checkpoint emptied it. One large snapshot
/// grows the log for its write, and this hands the space back afterwards.
const LOG_LIMIT: i64 = 16 * 1024 * 1024;

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS app_state (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS plays (
        scope TEXT NOT NULL,
        provider TEXT NOT NULL,
        track_id TEXT NOT NULL,
        played_at INTEGER NOT NULL,
        name TEXT NOT NULL,
        playable INTEGER NOT NULL,
        artists TEXT NOT NULL,
        artist_refs TEXT NOT NULL,
        album TEXT NOT NULL,
        album_id TEXT,
        cover TEXT,
        duration_ms INTEGER NOT NULL,
        explicit INTEGER NOT NULL,
        PRIMARY KEY (scope, provider, track_id, played_at)
    );
    CREATE INDEX IF NOT EXISTS plays_scope_time
        ON plays (scope, played_at DESC);
    CREATE TABLE IF NOT EXISTS flags (
        key TEXT PRIMARY KEY,
        value INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS playlists (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        modified_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS playlist_tracks (
        playlist_id TEXT NOT NULL,
        track_id TEXT NOT NULL,
        position INTEGER NOT NULL,
        PRIMARY KEY (playlist_id, track_id)
    );
    CREATE INDEX IF NOT EXISTS playlist_tracks_order
        ON playlist_tracks (playlist_id, position);
    CREATE TABLE IF NOT EXISTS playlist_covers (
        playlist_id TEXT PRIMARY KEY,
        path TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS favorites (
        track_id TEXT PRIMARY KEY,
        added_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS favorite_albums (
        album_id TEXT PRIMARY KEY,
        added_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS favorite_artists (
        artist_id TEXT PRIMARY KEY,
        added_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS downloads (
        provider TEXT NOT NULL,
        track_id TEXT NOT NULL,
        single INTEGER NOT NULL,
        done INTEGER NOT NULL,
        added_at INTEGER NOT NULL,
        PRIMARY KEY (provider, track_id)
    );
    CREATE INDEX IF NOT EXISTS downloads_provider_added
        ON downloads (provider, added_at);
    CREATE TABLE IF NOT EXISTS downloaded_sets (
        provider TEXT NOT NULL,
        kind TEXT NOT NULL,
        set_id TEXT NOT NULL,
        value TEXT NOT NULL,
        added_at INTEGER NOT NULL,
        PRIMARY KEY (provider, kind, set_id)
    );
    CREATE INDEX IF NOT EXISTS downloaded_sets_provider_added
        ON downloaded_sets (provider, added_at);
    CREATE TABLE IF NOT EXISTS scrobble_backlog (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        service TEXT NOT NULL,
        play TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS scrobble_backlog_service
        ON scrobble_backlog (service, id);
    CREATE TABLE IF NOT EXISTS radio_stations (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        address TEXT NOT NULL,
        homepage TEXT,
        cover TEXT,
        added_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS radio_station_covers (
        station TEXT PRIMARY KEY,
        cover TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS radio_station_order (
        station TEXT PRIMARY KEY,
        position INTEGER NOT NULL
    );";

#[derive(Clone)]
pub struct Database {
    file: Arc<File>,
}

impl Database {
    pub fn standard() -> Self {
        let data = dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("sonora");
        Self::at(data.join("state.sqlite"))
    }

    pub fn at(path: PathBuf) -> Self {
        Self {
            file: Arc::new(File::new(path, SCHEMA, "app state")),
        }
    }

    /// Opens `state.sqlite` in write-ahead mode with `synchronous=NORMAL`, so a commit appends to
    /// the log without an fsync and readers never wait on a writer. A commit survives the app
    /// crashing, and only a power loss can drop the last few. A file that could not switch to
    /// write-ahead mode keeps full syncs, since its rollback journal is unsafe without them.
    pub fn open(&self) -> Result<Connection> {
        self.file.connect()
    }
}

/// One database file as this process uses it. The first connection creates its folder, switches
/// it to write-ahead logging and applies the schema; later ones only open the file and set it up,
/// so a caller that opens a connection per call pays for no more than that.
pub(crate) struct File {
    path: PathBuf,
    schema: &'static str,
    /// Names the database in the errors a caller sees.
    what: &'static str,
    /// `None` until a connection prepared the file, then whether it runs in write-ahead mode.
    prepared: Mutex<Option<bool>>,
    /// Connections a [`Pooled`] gave back, ready for the next caller.
    idle: Mutex<Vec<Connection>>,
}

impl File {
    pub(crate) fn new(path: PathBuf, schema: &'static str, what: &'static str) -> Self {
        Self {
            path,
            schema,
            what,
            prepared: Mutex::new(None),
            idle: Mutex::new(Vec::new()),
        }
    }

    /// A new connection of its own, set up for this file. The first one this process opens
    /// prepares the file, and any other caller waits for that to finish.
    pub(crate) fn connect(&self) -> Result<Connection> {
        let mut prepared = self.prepared.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(ahead) = *prepared {
            drop(prepared);
            let connection = self.open()?;
            configure(&connection, ahead, self.what)?;
            return Ok(connection);
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create the {} directory", self.what))?;
        }
        let connection = self.open()?;
        // The journal mode is stored in the file, so switching once per process is enough. A
        // switch that fails leaves the rollback journal in place.
        let ahead = match connection
            .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))
        {
            Ok(mode) if mode.eq_ignore_ascii_case("wal") => true,
            Ok(mode) => {
                log::warn!("storage: {} stays in {mode} journal mode", self.what);
                false
            }
            Err(error) => {
                log::warn!("storage: cannot switch {} to WAL: {error}", self.what);
                false
            }
        };
        connection
            .execute_batch(self.schema)
            .with_context(|| format!("cannot prepare {}", self.what))?;
        configure(&connection, ahead, self.what)?;
        *prepared = Some(ahead);
        Ok(connection)
    }

    /// A connection from the pool, or a new one when every pooled connection is lent out, so
    /// readers on several threads never queue behind one another.
    pub(crate) fn pooled(self: &Arc<Self>) -> Result<Pooled> {
        let idle = self
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        let connection = match idle {
            Some(connection) => connection,
            None => self.connect()?,
        };
        Ok(Pooled {
            connection: Some(connection),
            file: self.clone(),
        })
    }

    fn open(&self) -> Result<Connection> {
        let connection =
            Connection::open(&self.path).with_context(|| format!("cannot open {}", self.what))?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .with_context(|| format!("cannot configure {}", self.what))?;
        Ok(connection)
    }
}

/// A connection lent from a database's pool, which goes back to the pool when this is dropped.
/// One left inside a transaction is closed instead, so the next caller never inherits it.
pub struct Pooled {
    connection: Option<Connection>,
    file: Arc<File>,
}

impl Deref for Pooled {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.connection.as_ref().expect("a lent connection")
    }
}

impl DerefMut for Pooled {
    fn deref_mut(&mut self) -> &mut Connection {
        self.connection.as_mut().expect("a lent connection")
    }
}

impl Drop for Pooled {
    fn drop(&mut self) {
        let Some(connection) = self.connection.take() else {
            return;
        };
        if !connection.is_autocommit() {
            return;
        }
        let mut idle = self
            .file
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if idle.len() < IDLE {
            idle.push(connection);
        }
    }
}

/// Sets up one connection. Write-ahead mode commits without an fsync, which only a power loss can
/// undo, and keeps its log from staying large. Temporary tables and sorts stay in memory.
fn configure(connection: &Connection, ahead: bool, what: &str) -> Result<()> {
    let configured = (|| {
        if ahead {
            connection.pragma_update(None, "synchronous", "NORMAL")?;
            connection.pragma_update(None, "journal_size_limit", LOG_LIMIT)?;
        }
        connection.pragma_update(None, "temp_store", "MEMORY")?;
        connection.pragma_update(None, "cache_size", -CACHE_KIB)
    })();
    configured.with_context(|| format!("cannot configure {what}"))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A fresh folder under the system temp dir, one per call.
    pub(crate) fn scratch() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sonora-storage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The details of `EXPLAIN QUERY PLAN` for `sql`, one step a line.
    pub(crate) fn plan(connection: &Connection, sql: &str) -> String {
        let mut statement = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let unbound = vec![rusqlite::types::Null; statement.parameter_count()];
        let steps = statement
            .query_map(rusqlite::params_from_iter(unbound), |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        steps.join("\n")
    }

    #[test]
    fn app_state_writes_ahead_and_lists_downloads_in_order_from_an_index() {
        let dir = scratch();
        let database = Database::at(dir.join("state.sqlite"));
        let connection = database.open().unwrap();
        let mode: String = connection
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        let synchronous: i64 = connection
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        assert_eq!(synchronous, 1);

        for (sql, index) in [
            (
                "SELECT track_id, single, done FROM downloads WHERE provider = ? ORDER BY added_at",
                "downloads_provider_added",
            ),
            (
                "SELECT kind, set_id, value FROM downloaded_sets WHERE provider = ? \
                 ORDER BY added_at",
                "downloaded_sets_provider_added",
            ),
        ] {
            let plan = plan(&connection, sql);
            assert!(plan.contains(&format!("USING INDEX {index}")), "{plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
    }

    #[test]
    fn a_second_connection_skips_preparing_the_file_but_is_set_up_the_same() {
        let dir = scratch();
        let database = Database::at(dir.join("nested").join("state.sqlite"));
        database.open().unwrap();
        assert_eq!(*database.file.prepared.lock().unwrap(), Some(true));
        let connection = database.open().unwrap();
        let synchronous: i64 = connection
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .unwrap();
        let temp_store: i64 = connection
            .pragma_query_value(None, "temp_store", |row| row.get(0))
            .unwrap();
        assert_eq!(synchronous, 1);
        // MEMORY
        assert_eq!(temp_store, 2);
    }
}
