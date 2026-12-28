//! The listening history: every play made here and the ones a provider reports with their times,
//! kept in `state.sqlite` under the account they belong to.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use logic::history::LOCAL_LIMIT;
use music::{ArtistRef, ItemId, Plays, Track, TrackId};
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior, params, params_from_iter};
use storage::Database;

/// Every column of `plays`, in the order a [`Row`] holds them.
const COLUMNS: &str = "scope, provider, track_id, played_at, name, playable, artists, \
                       artist_refs, album, album_id, cover, duration_ms, explicit";

const COLUMN_COUNT: usize = 13;
/// How far apart two plays of one track may lie and still be one play, in milliseconds. A
/// provider times a play made here by when it heard of it, a moment after the log did.
const SAME_PLAY_MS: i64 = 5 * 60 * 1_000;

/// One `plays` row as stored, column by column, so a removed play goes back exactly as it was.
pub type Row = Vec<Value>;

/// The play log in `state.sqlite`. Every call blocks on it.
#[derive(Clone)]
pub struct Store {
    database: Database,
}

impl Store {
    pub fn new(database: Database) -> Self {
        Self { database }
    }

    fn open(&self) -> Result<Connection> {
        self.database
            .open()
            .context("cannot open listening history")
    }

    /// Writes down a play made here, `played_at` in milliseconds, and trims the log.
    pub fn save(&self, scope: &str, provider: &str, track: &Track, played_at: i64) -> Result<()> {
        insert(&self.open()?, scope, provider, track, played_at)?;
        self.prune(scope)
    }

    /// Writes the plays a provider reported with their times into the log, so they outlive the
    /// provider's own history, and returns the ones it did not hold yet. A play the log holds
    /// within [`SAME_PLAY_MS`], such as the provider's copy of one made here, a play removed from
    /// the history and one from before it was cleared stay out.
    fn keep(&self, scope: &str, provider: &str, plays: &[Track]) -> Result<Vec<Track>> {
        let mut connection = self.open()?;
        // It reads before it writes, so it takes the write lock up front rather than find its
        // snapshot stale once a removal or a clear lands in between.
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("cannot start keeping plays")?;
        let cleared: i64 = transaction
            .query_row(
                "SELECT cleared_at FROM play_horizons WHERE scope = ?",
                params![scope],
                |row| row.get(0),
            )
            .optional()
            .context("cannot read when the history was cleared")?
            .unwrap_or(i64::MIN);
        let mut kept = Vec::new();
        for track in plays {
            let (Some(track_id), Some(at)) =
                (track.id.as_ref().map(TrackId::to_string), track.added_at)
            else {
                continue;
            };
            let played_at = at.saturating_mul(1_000);
            if played_at <= cleared || known(&transaction, scope, provider, &track_id, played_at)? {
                continue;
            }
            if insert(&transaction, scope, provider, track, played_at)? {
                kept.push(track.clone());
            }
        }
        transaction.commit().context("cannot keep plays")?;
        if !kept.is_empty() {
            self.prune(scope)?;
        }
        Ok(kept)
    }

    /// Trims the account's log, and its removed plays, to the newest [`LOCAL_LIMIT`].
    fn prune(&self, scope: &str) -> Result<()> {
        let connection = self.open()?;
        connection
            .execute(
                "DELETE FROM plays
                 WHERE scope = ?1
                   AND rowid NOT IN (
                       SELECT rowid FROM plays
                       WHERE scope = ?1
                       ORDER BY played_at DESC
                       LIMIT ?2
                   )",
                params![scope, LOCAL_LIMIT as i64],
            )
            .context("cannot trim listening history")?;
        connection
            .execute(
                "DELETE FROM forgotten_plays
                 WHERE scope = ?1
                   AND rowid NOT IN (
                       SELECT rowid FROM forgotten_plays
                       WHERE scope = ?1
                       ORDER BY played_at DESC
                       LIMIT ?2
                   )",
                params![scope, LOCAL_LIMIT as i64],
            )
            .context("cannot trim removed plays")?;
        Ok(())
    }

    /// Runs one edit and says how it went.
    pub fn apply(&self, edit: Edit) -> Applied {
        match edit {
            Edit::Remove { scope, track } => {
                let rows = self.take(&scope, &track);
                Applied::Removed { scope, track, rows }
            }
            Edit::Restore(rows) => Applied::Restored(self.put(&rows)),
            Edit::Wipe(scope) => Applied::Wiped(self.wipe(&scope)),
        }
    }

    /// Deletes the plays of `track` in the second the list shows for it, and returns the rows
    /// it deleted. They are remembered as removed, so a provider still reporting them cannot
    /// bring them back.
    fn take(&self, scope: &str, track: &Track) -> Result<Vec<Row>> {
        let (Some(track_id), Some(played_at)) =
            (track.id.as_ref().map(TrackId::to_string), track.added_at)
        else {
            return Ok(Vec::new());
        };
        let played_at = played_at.saturating_mul(1_000);
        let window = params![scope, track_id, played_at, played_at.saturating_add(1_000)];
        let mut connection = self.open()?;
        let transaction = connection
            .transaction()
            .context("cannot start removing a play")?;
        let rows = {
            let mut query = transaction
                .prepare(&format!(
                    "SELECT {COLUMNS} FROM plays
                     WHERE scope = ? AND track_id = ? AND played_at >= ? AND played_at < ?"
                ))
                .context("cannot prepare a play read")?;
            query
                .query_map(window, |row| {
                    (0..COLUMN_COUNT)
                        .map(|column| row.get::<_, Value>(column))
                        .collect::<rusqlite::Result<Row>>()
                })
                .context("cannot read a play")?
                .collect::<rusqlite::Result<Vec<_>>>()
                .context("cannot decode a play")?
        };
        transaction
            .execute(
                "INSERT OR IGNORE INTO forgotten_plays (scope, provider, track_id, played_at)
                 SELECT scope, provider, track_id, played_at FROM plays
                 WHERE scope = ? AND track_id = ? AND played_at >= ? AND played_at < ?",
                window,
            )
            .context("cannot remember a removed play")?;
        transaction
            .execute(
                "DELETE FROM plays
                 WHERE scope = ? AND track_id = ? AND played_at >= ? AND played_at < ?",
                window,
            )
            .context("cannot remove a play")?;
        transaction.commit().context("cannot remove a play")?;
        Ok(rows)
    }

    /// Writes back rows that [`Self::take`] returned. A row already there is kept as it is.
    fn put(&self, rows: &[Row]) -> Result<()> {
        let mut connection = self.open()?;
        let transaction = connection
            .transaction()
            .context("cannot start restoring plays")?;
        let insert = format!(
            "INSERT OR IGNORE INTO plays ({COLUMNS}) VALUES ({})",
            vec!["?"; COLUMN_COUNT].join(", ")
        );
        for row in rows {
            transaction
                .execute(&insert, params_from_iter(row))
                .context("cannot restore a play")?;
            transaction
                .execute(
                    "DELETE FROM forgotten_plays
                     WHERE scope = ? AND provider = ? AND track_id = ? AND played_at = ?",
                    params_from_iter(&row[..4]),
                )
                .context("cannot restore a play")?;
        }
        transaction.commit().context("cannot restore plays")?;
        Ok(())
    }

    /// Deletes every play of the account and notes when, so a provider still reporting older
    /// plays cannot bring them back.
    fn wipe(&self, scope: &str) -> Result<()> {
        let mut connection = self.open()?;
        let transaction = connection
            .transaction()
            .context("cannot start clearing listening history")?;
        transaction
            .execute("DELETE FROM plays WHERE scope = ?", params![scope])
            .context("cannot clear listening history")?;
        transaction
            .execute(
                "DELETE FROM forgotten_plays WHERE scope = ?",
                params![scope],
            )
            .context("cannot clear removed plays")?;
        transaction
            .execute(
                "INSERT INTO play_horizons (scope, cleared_at) VALUES (?1, ?2)
                 ON CONFLICT (scope) DO UPDATE SET cleared_at = excluded.cleared_at",
                params![scope, now()],
            )
            .context("cannot note when the history was cleared")?;
        transaction
            .commit()
            .context("cannot clear listening history")
    }

    /// The plays of the account, newest first, each with the second it was played at in `added_at`.
    pub fn load(&self, scope: &str) -> Result<Vec<Track>> {
        let connection = self.open()?;
        let mut query = connection
            .prepare(
                "SELECT track_id, played_at, name, playable, artists, artist_refs, album,
                        album_id, cover, duration_ms, explicit
                 FROM plays
                 WHERE scope = ?
                 ORDER BY played_at DESC
                 LIMIT ?",
            )
            .context("cannot prepare listening history read")?;
        let rows = query
            .query_map(params![scope, LOCAL_LIMIT as i64], |row| {
                let refs = row.get_ref(5)?.as_str()?;
                let artist_refs: Arc<[ArtistRef]> = serde_json::from_str(refs).unwrap_or_default();
                let played_at: i64 = row.get(1)?;
                let duration: i64 = row.get(9)?;
                Ok(Track {
                    id: Some(TrackId::from(row.get::<_, String>(0)?)),
                    name: row.get(2)?,
                    playable: row.get(3)?,
                    artists: row.get(4)?,
                    artist_refs,
                    album: row.get(6)?,
                    album_id: row.get::<_, Option<String>>(7)?.map(|id| ItemId::read(&id)),
                    cover: row.get(8)?,
                    duration: std::time::Duration::from_millis(duration.max(0) as u64),
                    added_at: Some(played_at / 1_000),
                    explicit: row.get(10)?,
                    ..Default::default()
                })
            })
            .context("cannot read listening history")?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .context("cannot decode listening history")
    }
}

/// A write to the play log. Edits run in batches, one batch at a time and in the order they
/// were made, so an undo never lands before the removal it reverses.
pub enum Edit {
    /// Deletes one play and keeps its rows so it can be put back.
    Remove {
        scope: String,
        track: Box<Track>,
    },
    Restore(Vec<Row>),
    Wipe(String),
}

/// How an [`Edit`] went.
pub enum Applied {
    Removed {
        scope: String,
        track: Box<Track>,
        rows: Result<Vec<Row>>,
    },
    Restored(Result<()>),
    Wiped(Result<()>),
}

/// Keeps the plays of a provider that dates them in the log, which the list reads, and takes
/// them out of `plays`. Returns the plays the log did not hold yet. A log that cannot be written
/// leaves `plays` whole, to be shown as the provider's.
pub fn remember(
    store: &Store,
    scope: &str,
    provider: Option<&str>,
    plays: &mut Plays,
) -> Vec<Track> {
    let Some(provider) = provider.filter(|_| plays.dated) else {
        return Vec::new();
    };
    match store.keep(scope, provider, &plays.tracks) {
        Ok(kept) => {
            plays.tracks.clear();
            kept
        }
        Err(error) => {
            log::warn!("history: cannot keep the provider's plays: {error:#}");
            Vec::new()
        }
    }
}

/// Writes one play into the log, unless it holds that play already, and says whether it did.
fn insert(
    connection: &Connection,
    scope: &str,
    provider: &str,
    track: &Track,
    played_at: i64,
) -> Result<bool> {
    let Some(track_id) = track.id.as_ref().map(TrackId::to_string) else {
        return Ok(false);
    };
    let artist_refs = serde_json::to_string(&track.artist_refs)
        .context("cannot encode listening history artists")?;
    let added = connection
        .prepare_cached(
            "INSERT OR IGNORE INTO plays (
                scope, provider, track_id, played_at, name, playable, artists,
                artist_refs, album, album_id, cover, duration_ms, explicit
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .and_then(|mut statement| {
            statement.execute(params![
                scope,
                provider,
                track_id,
                played_at,
                track.name,
                track.playable,
                track.artists,
                artist_refs,
                track.album,
                track.album_id.as_ref().map(ItemId::as_str),
                track.cover,
                track.duration.as_millis().min(i64::MAX as u128) as i64,
                track.explicit,
            ])
        })
        .context("cannot save listening history")?;
    Ok(added > 0)
}

/// Whether the log holds a play of the track within [`SAME_PLAY_MS`] of `played_at`, or held
/// one there that was removed.
fn known(
    connection: &Connection,
    scope: &str,
    provider: &str,
    track_id: &str,
    played_at: i64,
) -> Result<bool> {
    let near = params![
        scope,
        provider,
        track_id,
        played_at.saturating_sub(SAME_PLAY_MS),
        played_at.saturating_add(SAME_PLAY_MS),
    ];
    connection
        .prepare_cached(
            "SELECT EXISTS (
                 SELECT 1 FROM plays
                 WHERE scope = ?1 AND provider = ?2 AND track_id = ?3
                   AND played_at BETWEEN ?4 AND ?5
             ) OR EXISTS (
                 SELECT 1 FROM forgotten_plays
                 WHERE scope = ?1 AND provider = ?2 AND track_id = ?3
                   AND played_at BETWEEN ?4 AND ?5
             )",
        )
        .and_then(|mut statement| statement.query_row(near, |row| row.get(0)))
        .context("cannot look for a play in the history")
}

/// Now, in milliseconds since the epoch, the way the log dates plays.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}
