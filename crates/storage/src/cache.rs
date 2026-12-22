use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use anyhow::{Context as _, Result};
use rusqlite::{Connection, OptionalExtension as _, params};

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
        portrait TEXT,
        banner TEXT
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

/// Stores data Sonora can fetch or reconstruct in the cache directory.
/// Calls borrow independent SQLite connections and use write-ahead logging where available.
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
            file: Arc::new(File::new(path, SCHEMA, Some(migrate), "the cache")),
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

    /// Every lyrics row whose key starts with `prefix` and ends with `suffix`, newest
    /// first, as `(key, json)`. A prefix is how an older key shape for the same track
    /// is found again after the key itself changed.
    pub fn lyrics_matching(
        &self,
        prefix: &str,
        suffix: &str,
        version: u32,
    ) -> Result<Vec<(String, String)>> {
        let connection = self.open()?;
        let mut statement = connection
            .prepare_cached(
                "SELECT key, value FROM lyrics WHERE version = ?
                 AND substr(key, 1, length(?)) = ?
                 AND substr(key, length(key) - length(?) + 1) = ?
                 ORDER BY stored DESC",
            )
            .context("cannot read cached lyrics")?;
        let rows = statement
            .query_map(params![version, prefix, prefix, suffix, suffix], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .context("cannot read cached lyrics")?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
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

/// Adds the banner column to an older folder index and drops its rows so the next scan lists
/// every folder once to pick up existing artist banners.
fn migrate(connection: &Connection) -> Result<()> {
    let has_banner: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('local_dirs') WHERE name = 'banner')",
        [],
        |row| row.get(0),
    )?;
    if !has_banner {
        connection.execute_batch(
            "BEGIN;
             ALTER TABLE local_dirs ADD COLUMN banner TEXT;
             DELETE FROM local_dirs;
             COMMIT;",
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Cache;

    #[test]
    fn matching_lyrics_keys_are_found_by_prefix_and_suffix() {
        let dir = std::env::temp_dir().join(format!("sonora-cache-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = Cache::at(dir.join("cache.sqlite"));
        cache
            .keep_lyrics(
                7,
                [
                    (
                        "local:local:/music/a.mp3:lyrics:abc".to_owned(),
                        10,
                        "old".to_owned(),
                    ),
                    (
                        "local:local:/music/a.mp3:lyrics:def".to_owned(),
                        20,
                        "new".to_owned(),
                    ),
                    (
                        "local:local:/music/b.mp3:lyrics:abc".to_owned(),
                        30,
                        "other".to_owned(),
                    ),
                    (
                        "translation:local:/music/a.mp3:xyz:google:fa".to_owned(),
                        40,
                        "fa".to_owned(),
                    ),
                    (
                        "translation:local:/music/a.mp3:xyz:google:en".to_owned(),
                        50,
                        "en".to_owned(),
                    ),
                ],
                500,
            )
            .unwrap();
        let legacy = cache
            .lyrics_matching("local:local:/music/a.mp3:lyrics:", "", 7)
            .unwrap();
        assert_eq!(
            legacy
                .iter()
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>(),
            ["new", "old"]
        );
        let translated = cache
            .lyrics_matching("translation:local:/music/a.mp3:", ":fa", 7)
            .unwrap();
        assert_eq!(translated.len(), 1);
        assert_eq!(translated[0].1, "fa");
        std::fs::remove_dir_all(dir).ok();
    }
}
