use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use anyhow::{Context as _, Result};
use rusqlite::{OptionalExtension as _, params};

use crate::{File, Pooled};

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS snapshots (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL,
        saved_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS local_files (
        path TEXT PRIMARY KEY,
        parent TEXT NOT NULL,
        mtime INTEGER NOT NULL,
        size INTEGER NOT NULL,
        track TEXT NOT NULL
    );
    DROP TABLE IF EXISTS local_folders;
    CREATE TABLE IF NOT EXISTS local_dirs (
        path TEXT PRIMARY KEY,
        parent TEXT NOT NULL,
        mtime INTEGER NOT NULL,
        cover TEXT,
        portrait TEXT
    );
    CREATE TABLE IF NOT EXISTS lyrics (
        key TEXT PRIMARY KEY,
        version INTEGER NOT NULL,
        stored INTEGER NOT NULL,
        value TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS lyrics_stored ON lyrics (stored DESC);";

const READ: &str = "SELECT value FROM snapshots WHERE key = ?";
const WRITE: &str = "INSERT INTO snapshots (key, value, saved_at) VALUES (?, ?, ?)
     ON CONFLICT(key) DO UPDATE SET value = excluded.value, saved_at = excluded.saved_at
     WHERE NOT ? OR excluded.saved_at > snapshots.saved_at";
/// Drops all but the most recently stored lyrics, walking `lyrics_stored` rather than sorting.
const TRIM_LYRICS: &str = "DELETE FROM lyrics WHERE key NOT IN
     (SELECT key FROM lyrics ORDER BY stored DESC LIMIT ?)";

/// The cache every part of the app shares, so they share its connections too.
static STANDARD: LazyLock<Cache> = LazyLock::new(|| {
    let dir = dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("sonora");
    Cache::at(dir.join("cache.sqlite"))
});

/// A key to text store for data the app can always fetch again. It lives in the cache directory
/// rather than in [`crate::Database`], so deleting it costs a reload and never a favorite, a play
/// or a playlist. Every call borrows a connection of its own from a small pool, which is what
/// makes it safe to use from any blocking thread, and it runs in write-ahead mode, so a write
/// costs no fsync and never holds up a reader.
#[derive(Clone)]
pub struct Cache {
    file: Arc<File>,
}

impl Cache {
    /// `$XDG_CACHE_HOME/sonora/cache.sqlite` and equivalent on Windows. Every caller gets the same
    /// one, so the file is prepared once and its connections are shared.
    pub fn standard() -> Self {
        STANDARD.clone()
    }

    pub fn at(path: PathBuf) -> Self {
        Self {
            file: Arc::new(File::new(path, SCHEMA, "the cache")),
        }
    }

    /// The value under `key` as `read` makes of it. `read` sees the text where sqlite holds it,
    /// so a snapshot of many megabytes is never copied before it is parsed.
    pub fn read<T>(&self, key: &str, read: impl FnOnce(&str) -> T) -> Result<Option<T>> {
        let connection = self.open()?;
        connection
            .prepare_cached(READ)
            .context("cannot read a cached value")?
            .query_row(params![key], |row| Ok(read(row.get_ref(0)?.as_str()?)))
            .optional()
            .context("cannot read a cached value")
    }

    /// The value under each of `keys`, in order, as `read` makes of it, read over one connection
    /// and from one snapshot of the file.
    pub fn read_all<T>(
        &self,
        keys: &[String],
        mut read: impl FnMut(&str) -> T,
    ) -> Result<Vec<Option<T>>> {
        let connection = self.open()?;
        let transaction = connection
            .unchecked_transaction()
            .context("cannot read cached values")?;
        let mut statement = transaction
            .prepare_cached(READ)
            .context("cannot read cached values")?;
        let values = keys
            .iter()
            .map(|key| {
                statement
                    .query_row(params![key], |row| Ok(read(row.get_ref(0)?.as_str()?)))
                    .optional()
                    .context("cannot read a cached value")
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(values)
    }

    pub fn write(&self, key: &str, value: &str, saved_at: i64) -> Result<()> {
        self.write_snapshot(key, value, saved_at, false)
    }

    /// Writes a snapshot only if its load started after any snapshot already stored for the key.
    pub fn write_newer(&self, key: &str, value: &str, started_at: i64) -> Result<()> {
        self.write_snapshot(key, value, started_at, true)
    }

    /// Writes every `(key, value)` of `entries` in one transaction, each only if its load started
    /// after any snapshot already stored for the key, as [`Self::write_newer`] does.
    pub fn write_all_newer(&self, entries: &[(String, String)], started_at: i64) -> Result<()> {
        let mut connection = self.open()?;
        let transaction = connection
            .transaction()
            .context("cannot start writing cached values")?;
        {
            let mut write = transaction
                .prepare_cached(WRITE)
                .context("cannot write a cached value")?;
            for (key, value) in entries {
                write
                    .execute(params![key, value, started_at, true])
                    .context("cannot write a cached value")?;
            }
        }
        transaction.commit().context("cannot save cached values")
    }

    fn write_snapshot(&self, key: &str, value: &str, saved_at: i64, ordered: bool) -> Result<()> {
        let connection = self.open()?;
        connection
            .prepare_cached(WRITE)
            .context("cannot write a cached value")?
            .execute(params![key, value, saved_at, ordered])
            .context("cannot write a cached value")?;
        Ok(())
    }

    /// Drops every key under `prefix`, which is how a whole provider is forgotten at once.
    pub fn forget(&self, prefix: &str) -> Result<()> {
        let connection = self.open()?;
        connection
            .execute(
                "DELETE FROM snapshots WHERE key LIKE ? || '%'",
                params![prefix],
            )
            .context("cannot drop cached values")?;
        Ok(())
    }

    /// The lyrics stored under `key` by format `version`, as the json they were written in.
    pub fn lyrics(&self, key: &str, version: u32) -> Result<Option<String>> {
        let connection = self.open()?;
        connection
            .prepare_cached("SELECT value FROM lyrics WHERE key = ? AND version = ?")
            .context("cannot read cached lyrics")?
            .query_row(params![key, version], |row| row.get(0))
            .optional()
            .context("cannot read cached lyrics")
    }

    /// Stores `entries` as `(key, stored_at, json)` in one transaction, then drops all but the
    /// `keep` most recently stored. An entry never replaces one stored after it, so an old
    /// answer moved in late cannot overwrite a newer one.
    pub fn keep_lyrics(
        &self,
        version: u32,
        entries: impl IntoIterator<Item = (String, i64, String)>,
        keep: usize,
    ) -> Result<()> {
        let mut connection = self.open()?;
        let transaction = connection
            .transaction()
            .context("cannot start writing lyrics")?;
        {
            let mut insert = transaction
                .prepare(
                    "INSERT INTO lyrics (key, version, stored, value) VALUES (?, ?, ?, ?)
                     ON CONFLICT(key) DO UPDATE SET version = excluded.version,
                         stored = excluded.stored, value = excluded.value
                     WHERE excluded.stored >= lyrics.stored",
                )
                .context("cannot prepare a lyrics write")?;
            for (key, stored, value) in entries {
                insert
                    .execute(params![key, version, stored, value])
                    .context("cannot write cached lyrics")?;
            }
        }
        transaction
            .execute(TRIM_LYRICS, params![keep as i64])
            .context("cannot trim cached lyrics")?;
        transaction.commit().context("cannot save cached lyrics")
    }

    /// Deletes every sheet stored by a format other than `version`, which a reader would skip
    /// anyway.
    pub fn drop_lyrics_except(&self, version: u32) -> Result<()> {
        let connection = self.open()?;
        connection
            .execute("DELETE FROM lyrics WHERE version <> ?", params![version])
            .context("cannot drop outdated cached lyrics")?;
        Ok(())
    }

    /// A connection with every cache table in place, lent from the pool until it is dropped. The
    /// local scan index reaches for this directly, the way local playlists do with
    /// [`crate::Database`].
    pub fn open(&self) -> Result<Pooled> {
        self.file.pooled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{plan, scratch};

    #[test]
    fn the_cache_writes_ahead_and_lends_its_connections_again() {
        let dir = scratch();
        let cache = Cache::at(dir.join("cache.sqlite"));
        {
            let connection = cache.open().unwrap();
            let mode: String = connection
                .pragma_query_value(None, "journal_mode", |row| row.get(0))
                .unwrap();
            let synchronous: i64 = connection
                .pragma_query_value(None, "synchronous", |row| row.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
            // NORMAL
            assert_eq!(synchronous, 1);
        }
        assert_eq!(cache.file.idle.lock().unwrap().len(), 1);
        let held = [cache.open().unwrap(), cache.open().unwrap()];
        assert!(cache.file.idle.lock().unwrap().is_empty());
        drop(held);
        assert_eq!(cache.file.idle.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_connection_left_in_a_transaction_is_not_lent_again() {
        let dir = scratch();
        let cache = Cache::at(dir.join("cache.sqlite"));
        let connection = cache.open().unwrap();
        connection.execute_batch("BEGIN").unwrap();
        drop(connection);
        assert!(cache.file.idle.lock().unwrap().is_empty());
    }

    #[test]
    fn values_are_read_and_written_together_in_order() {
        let dir = scratch();
        let cache = Cache::at(dir.join("cache.sqlite"));
        let entries = [("b", "2"), ("a", "1")].map(|(key, value)| (key.into(), value.into()));
        cache.write_all_newer(&entries, 10).unwrap();
        // an older load never replaces what a newer one stored
        let stale = [("a".to_owned(), "old".to_owned())];
        cache.write_all_newer(&stale, 5).unwrap();

        let keys = ["a", "missing", "b"].map(str::to_owned);
        let read = cache.read_all(&keys, str::to_owned).unwrap();
        assert_eq!(read, [Some("1".to_owned()), None, Some("2".to_owned())]);
    }

    #[test]
    fn trimming_lyrics_walks_the_stored_index() {
        let dir = scratch();
        let cache = Cache::at(dir.join("cache.sqlite"));
        let entries = (0..5).map(|at| (format!("song-{at}"), at, "{}".to_owned()));
        cache.keep_lyrics(1, entries, 2).unwrap();

        let connection = cache.open().unwrap();
        let kept: Vec<String> = connection
            .prepare("SELECT key FROM lyrics ORDER BY stored DESC")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(kept, ["song-4", "song-3"]);
        let plan = plan(&connection, TRIM_LYRICS);
        assert!(plan.contains("USING INDEX lyrics_stored"), "{plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
    }
}
