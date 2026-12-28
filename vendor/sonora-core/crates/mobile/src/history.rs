//! The plays made on this phone and the ones a provider reports with their times, kept in a
//! database of the desktop app's own shape and by its rules. A cover is kept without the sign-in it
//! may carry, which is why the phone writes the rows itself.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use logic::history::{LOCAL_LIMIT, dedupe, merge_recent};
use music::{ArtistRef, ItemId, Plays, Track, TrackId};
use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior, params};
use serde::Deserialize;
use storage::Database;

use crate::covers::Covers;
use crate::guard::attempt;

/// How far apart two plays of one track may lie and still be one play, in milliseconds. A
/// provider times a play made here by when it heard of it, a moment after the log did.
const SAME_PLAY_MS: i64 = 5 * 60 * 1_000;
/// Every table that holds something of one account.
const TABLES: [&str; 3] = ["plays", "forgotten_plays", "play_horizons"];

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// Whose plays a row holds, as the desktop app writes it: the slug of the account and the profile
/// signed in to it. An account whose profile is not known yet goes by its slug alone, which is how
/// the first versions of the app wrote every row.
pub(crate) fn scope(slug: &str, profile: Option<&str>) -> String {
    profile.map_or_else(|| slug.to_owned(), |profile| format!("{slug}:{profile}"))
}

/// The slug of the account a scope belongs to.
fn slug_of(scope: &str) -> &str {
    scope.split_once(':').map_or(scope, |(slug, _)| slug)
}

/// The plays as the database holds them. A row belongs to a [`scope`], and its cover is stored
/// without the sign-in it may carry. Every method blocks on the disk.
struct Store {
    database: Database,
    covers: Arc<Covers>,
}

impl Store {
    fn open(&self) -> Result<Connection> {
        self.database
            .open()
            .context("cannot open listening history")
    }

    fn save(&self, scope: &str, track: &Track, played_at: i64) -> Result<()> {
        self.insert(&self.open()?, scope, track, played_at)?;
        self.prune(scope)
    }

    /// Writes one play into the log, unless it holds that play already, and says whether it did.
    fn insert(
        &self,
        connection: &Connection,
        scope: &str,
        track: &Track,
        played_at: i64,
    ) -> Result<bool> {
        let Some(track_id) = track.id.as_ref().map(TrackId::to_string) else {
            return Ok(false);
        };
        let artist_refs = serde_json::to_string(&track.artist_refs)
            .context("cannot encode listening history artists")?;
        let slug = slug_of(scope);
        let cover = track
            .cover
            .as_deref()
            .map(|cover| self.covers.bare(slug, cover));
        let added = connection
            .prepare_cached(
                "INSERT OR IGNORE INTO plays (
                    scope, provider, track_id, played_at, name, playable, artists,
                    artist_refs, album, album_id, cover, duration_ms, explicit
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )
            .and_then(|mut statement| {
                statement.execute(params![
                    scope,
                    slug,
                    track_id,
                    played_at,
                    track.name,
                    track.playable,
                    track.artists,
                    artist_refs,
                    track.album,
                    track.album_id.as_ref().map(ItemId::as_str),
                    cover,
                    track.duration.as_millis().min(i64::MAX as u128) as i64,
                    track.explicit,
                ])
            })
            .context("cannot save listening history")?;
        Ok(added > 0)
    }

    /// Writes the plays a provider reported with their times into the log, so they outlive the
    /// provider's own history. A play the log holds within `SAME_PLAY_MS`, a play removed from
    /// the history and one from before it was cleared stay out.
    fn keep(&self, scope: &str, plays: &[Track]) -> Result<()> {
        let mut connection = self.open()?;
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
        let mut kept = false;
        for track in plays {
            let (Some(track_id), Some(at)) =
                (track.id.as_ref().map(TrackId::to_string), track.added_at)
            else {
                continue;
            };
            let played_at = at.saturating_mul(1_000);
            if played_at <= cleared || known(&transaction, scope, &track_id, played_at)? {
                continue;
            }
            kept |= self.insert(&transaction, scope, track, played_at)?;
        }
        transaction.commit().context("cannot keep plays")?;
        match kept {
            true => self.prune(scope),
            false => Ok(()),
        }
    }

    /// Trims the account's log, and its removed plays, to the newest `LOCAL_LIMIT`.
    fn prune(&self, scope: &str) -> Result<()> {
        let connection = self.open()?;
        for table in ["plays", "forgotten_plays"] {
            connection
                .execute(
                    &format!(
                        "DELETE FROM {table}
                         WHERE scope = ?1
                           AND rowid NOT IN (
                               SELECT rowid FROM {table}
                               WHERE scope = ?1
                               ORDER BY played_at DESC
                               LIMIT ?2
                           )"
                    ),
                    params![scope, LOCAL_LIMIT as i64],
                )
                .context("cannot trim listening history")?;
        }
        Ok(())
    }

    /// Deletes the plays of a track in the second the list shows for it, or all of them without
    /// one. They are remembered as removed, so a provider still reporting them cannot bring them
    /// back.
    fn take(&self, scope: &str, track_id: &str, at: Option<i64>) -> Result<()> {
        let from = at.map_or(i64::MIN, |at| at.saturating_mul(1_000));
        let window = params![
            scope,
            track_id,
            from,
            at.map_or(i64::MAX, |_| from.saturating_add(1_000))
        ];
        let mut connection = self.open()?;
        let transaction = connection
            .transaction()
            .context("cannot start removing a play")?;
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
        transaction.commit().context("cannot remove a play")
    }

    /// Deletes every play of the account and notes when, so a provider still reporting older
    /// plays cannot bring them back.
    fn wipe(&self, scope: &str) -> Result<()> {
        let mut connection = self.open()?;
        let transaction = connection
            .transaction()
            .context("cannot start clearing listening history")?;
        for table in ["plays", "forgotten_plays"] {
            transaction
                .execute(
                    &format!("DELETE FROM {table} WHERE scope = ?"),
                    params![scope],
                )
                .context("cannot clear listening history")?;
        }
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

    /// Hands the rows that name no profile to `profile`, the first one signed in to `slug` since
    /// rows name one.
    fn claim(&self, slug: &str, profile: &str) -> Result<()> {
        let scope = scope(slug, Some(profile));
        let mut connection = self.open()?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("cannot start handing plays over")?;
        let mut moved = 0;
        for table in TABLES {
            moved += transaction
                .execute(
                    &format!("UPDATE OR IGNORE {table} SET scope = ?2 WHERE scope = ?1"),
                    params![slug, scope],
                )
                .context("cannot hand plays over")?;
            // What stays behind is there under the profile already.
            transaction
                .execute(
                    &format!("DELETE FROM {table} WHERE scope = ?"),
                    params![slug],
                )
                .context("cannot drop plays that were handed over")?;
        }
        transaction.commit().context("cannot hand plays over")?;
        match moved {
            0 => Ok(()),
            _ => self.prune(&scope),
        }
    }

    /// Every play of the account, newest first, with the second it was played at in `added_at`.
    fn load(&self, scope: &str) -> Result<Vec<Track>> {
        let connection = self.open()?;
        let mut query = connection
            .prepare(
                "SELECT track_id, played_at, name, playable, artists, artist_refs, album,
                        album_id, cover, duration_ms, explicit
                 FROM plays
                 WHERE scope = ?
                 ORDER BY played_at DESC, rowid DESC
                 LIMIT ?",
            )
            .context("cannot prepare listening history read")?;
        let rows = query
            .query_map(params![scope, LOCAL_LIMIT as i64], |row| {
                let refs = row.get_ref(5)?.as_str()?;
                let artist_refs: Arc<[ArtistRef]> = serde_json::from_str(refs).unwrap_or_default();
                let played_at: i64 = row.get(1)?;
                let duration: i64 = row.get(9)?;
                let cover: Option<String> = row.get(8)?;
                Ok(Track {
                    id: Some(TrackId::from(row.get::<_, String>(0)?)),
                    name: row.get(2)?,
                    playable: row.get(3)?,
                    artists: row.get(4)?,
                    artist_refs,
                    album: row.get(6)?,
                    album_id: row.get::<_, Option<String>>(7)?.map(|id| ItemId::read(&id)),
                    cover: cover
                        .and_then(|cover| self.covers.restored(slug_of(scope), &cover))
                        .map(Arc::from),
                    duration: Duration::from_millis(duration.max(0) as u64),
                    added_at: Some(played_at / 1_000),
                    explicit: row.get(10)?,
                    ..Default::default()
                })
            })
            .context("cannot read listening history")?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .context("cannot decode listening history")
    }

    /// How often a song was played and in which second last.
    fn plays_of(&self, scope: &str, track_id: &str) -> Result<(u32, Option<i64>)> {
        self.open()?
            .query_row(
                "SELECT COUNT(*), MAX(played_at) / 1000 FROM plays
                 WHERE scope = ?1 AND track_id = ?2",
                params![scope, track_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .context("cannot count the plays of a song")
    }

    /// Takes in the list an earlier version of the app kept in `file`, and deletes it.
    fn adopt(&self, file: &Path) -> Result<()> {
        #[derive(Deserialize)]
        struct Entry {
            provider: String,
            at: i64,
            track: Track,
        }
        let Ok(bytes) = std::fs::read(file) else {
            return Ok(());
        };
        let entries: Vec<Entry> = serde_json::from_slice(&bytes).unwrap_or_default();
        let mut connection = self.open()?;
        let transaction = connection.transaction()?;
        for Entry {
            provider,
            at,
            track,
        } in &entries
        {
            self.insert(&transaction, provider, track, at.saturating_mul(1_000))?;
        }
        transaction.commit()?;
        std::fs::remove_file(file).context("cannot delete the old history")
    }
}

/// Whether the log holds a play of the track within `SAME_PLAY_MS` of `played_at`, or held one
/// there that was removed.
fn known(connection: &Connection, scope: &str, track_id: &str, played_at: i64) -> Result<bool> {
    let near = params![
        scope,
        track_id,
        played_at.saturating_sub(SAME_PLAY_MS),
        played_at.saturating_add(SAME_PLAY_MS),
    ];
    connection
        .prepare_cached(
            "SELECT EXISTS (
                 SELECT 1 FROM plays
                 WHERE scope = ?1 AND track_id = ?2 AND played_at BETWEEN ?3 AND ?4
             ) OR EXISTS (
                 SELECT 1 FROM forgotten_plays
                 WHERE scope = ?1 AND track_id = ?2 AND played_at BETWEEN ?3 AND ?4
             )",
        )
        .and_then(|mut statement| statement.query_row(near, |row| row.get(0)))
        .context("cannot look for a play in the history")
}

/// How far a provider's own history has been read past its newest page, which is all a refresh
/// reads again.
#[derive(Default)]
struct Paging {
    /// The plays read past the newest page as the list was scrolled to its end, newest first.
    older: Vec<Track>,
    /// Where the page after the last one read starts, while there is one.
    next: Option<String>,
}

/// A play log as a page shows it.
pub(crate) struct Log {
    /// The plays, newest first. `added_at` is when each was made, where that is known.
    pub plays: Vec<Track>,
    /// Whether the provider holds older plays than these.
    pub more: bool,
}

type Job = Box<dyn FnOnce(&Store) + Send>;

/// The listening history of every profile, by [`scope`]. One thread of its own runs every read and
/// write in the order they were asked for, so a play is never written after the clear that followed
/// it.
pub(crate) struct History {
    jobs: Sender<Job>,
    paging: Mutex<HashMap<String, Paging>>,
}

impl History {
    /// Opens the history kept beside `file`, the list an earlier version wrote, which is taken
    /// in once.
    pub fn open(file: PathBuf, covers: Arc<Covers>) -> Self {
        let store = Store {
            database: Database::at(file.with_file_name("state.sqlite")),
            covers,
        };
        let (jobs, asked) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("history".into())
            .spawn(move || {
                if let Some(Err(error)) = attempt(|| store.adopt(&file)) {
                    log::warn!("history: the old list is not taken in: {error:#}");
                }
                for job in asked {
                    attempt(|| job(&store));
                }
            })
            .inspect_err(|error| log::error!("history: cannot start: {error}"))
            .ok();
        Self {
            jobs,
            paging: Mutex::default(),
        }
    }

    /// Queues a write whose failure is only logged.
    fn write(&self, what: &'static str, job: impl FnOnce(&Store) -> Result<()> + Send + 'static) {
        self.jobs
            .send(Box::new(move |store| {
                if let Err(error) = job(store) {
                    log::warn!("history: cannot {what}: {error:#}");
                }
            }))
            .ok();
    }

    /// Runs `job` after everything asked for before it and answers with what it found.
    async fn ask<T: Send + 'static>(
        &self,
        job: impl FnOnce(&Store) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (answer, answered) = tokio::sync::oneshot::channel();
        self.jobs
            .send(Box::new(move |store| {
                answer.send(job(store)).ok();
            }))
            .ok();
        answered.await.context("the history has stopped")?
    }

    fn paging(&self) -> MutexGuard<'_, HashMap<String, Paging>> {
        self.paging.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gives `profile` the plays an earlier version kept for the account `slug` without saying
    /// whose they were. There are none left once a profile has them.
    pub fn claim(&self, slug: &str, profile: &str) {
        let (slug, profile) = (slug.to_owned(), profile.to_owned());
        self.write("hand the plays over", move |store| {
            store.claim(&slug, &profile)
        });
    }

    /// Writes down that `track` plays now.
    pub fn note(&self, scope: &str, track: Track) {
        let (scope, at) = (scope.to_owned(), now());
        self.write("save a play", move |store| store.save(&scope, &track, at));
    }

    /// Drops every play of one song.
    pub fn remove(&self, scope: &str, id: &str) {
        let (scope, id) = (scope.to_owned(), id.to_owned());
        self.write("remove a song", move |store| store.take(&scope, &id, None));
    }

    /// Forgets how far the service's own history of the account `slug` was read, which signed out.
    /// The plays stay for the day its profile signs in again, as the desktop app keeps them.
    pub fn leave(&self, slug: &str) {
        self.paging().retain(|scope, _| slug_of(scope) != slug);
    }

    /// The songs of a profile's plays, newest first.
    #[cfg(test)]
    pub fn names(&self, scope: &str) -> Vec<String> {
        let (scope, (answer, answered)) = (scope.to_owned(), mpsc::channel());
        self.jobs
            .send(Box::new(move |store| {
                answer.send(store.load(&scope)).unwrap_or_default()
            }))
            .ok();
        answered
            .recv()
            .unwrap()
            .unwrap()
            .into_iter()
            .map(|track| track.name)
            .collect()
    }

    #[cfg(test)]
    pub fn settle(&self) {
        let (done, waited) = mpsc::channel();
        self.jobs
            .send(Box::new(move |_| done.send(()).unwrap_or_default()))
            .ok();
        waited.recv().ok();
    }

    /// The plays of a profile the log holds, newest first, without asking its provider.
    pub async fn logged(&self, scope: &str) -> Result<Vec<Track>> {
        let scope = scope.to_owned();
        self.ask(move |store| store.load(&scope)).await
    }

    /// How often a profile played a song and in which second last, as far as the log goes.
    pub async fn plays_of(&self, scope: &str, track_id: &str) -> Result<(u32, Option<i64>)> {
        let (scope, track_id) = (scope.to_owned(), track_id.to_owned());
        self.ask(move |store| store.plays_of(&scope, &track_id))
            .await
    }

    /// The log with `newest`, the newest page of what the provider itself remembers, folded in. A
    /// provider that dates its plays has them kept in the log.
    pub async fn opened(&self, scope: &str, newest: Plays) -> Result<Log> {
        let Plays {
            tracks,
            next,
            dated,
        } = newest;
        {
            let mut paging = self.paging();
            let paging = paging.entry(scope.to_owned()).or_default();
            // A refresh reads the newest page only and keeps its place among the older ones.
            if paging.older.is_empty() {
                paging.next = next;
            }
        }
        self.folded(scope, tracks, dated).await
    }

    /// Where the provider's next page of older plays starts, unless the oldest one is in.
    pub fn next_page(&self, scope: &str) -> Option<String> {
        self.paging().get(scope)?.next.clone()
    }

    /// Takes in the page of older plays that `next_page` pointed at.
    pub async fn read_on(&self, scope: &str, newest: Plays, page: Plays) -> Result<Log> {
        {
            let mut paging = self.paging();
            let paging = paging.entry(scope.to_owned()).or_default();
            paging.next = page.next;
            if !page.dated {
                paging.older.extend(page.tracks.iter().cloned());
            }
        }
        if page.dated {
            let (scope, tracks) = (scope.to_owned(), page.tracks);
            self.ask(move |store| store.keep(&scope, &tracks)).await?;
        }
        self.folded(scope, newest.tracks, newest.dated).await
    }

    async fn folded(&self, scope: &str, mut recent: Vec<Track>, dated: bool) -> Result<Log> {
        let owned = scope.to_owned();
        let (mut plays, mut recent) = self
            .ask(move |store| {
                if dated {
                    match store.keep(&owned, &recent) {
                        Ok(()) => recent.clear(),
                        Err(error) => {
                            log::warn!("history: cannot keep the provider's plays: {error:#}")
                        }
                    }
                }
                Ok((store.load(&owned)?, recent))
            })
            .await?;
        if !dated {
            // The provider's word for when a song joined something else is not when it was played.
            recent.iter_mut().for_each(|track| track.added_at = None);
        }
        let mut paging = self.paging();
        let paging = paging.entry(scope.to_owned()).or_default();
        recent.extend(paging.older.iter().cloned().map(|track| Track {
            added_at: None,
            ..track
        }));
        dedupe(&mut plays);
        let plays = merge_recent(Ok(recent), plays, LOCAL_LIMIT);
        if plays.len() >= LOCAL_LIMIT {
            paging.next = None;
        }
        Ok(Log {
            plays,
            more: paging.next.is_some(),
        })
    }

    /// Removes the play of a track made in the second `at`.
    pub async fn remove_play(&self, scope: &str, track_id: &str, at: i64) -> Result<()> {
        let (scope, track_id) = (scope.to_owned(), track_id.to_owned());
        self.ask(move |store| store.take(&scope, &track_id, Some(at)))
            .await
    }

    /// Removes every play of a profile from this device.
    pub async fn clear(&self, scope: &str) -> Result<()> {
        self.paging().remove(scope);
        let scope = scope.to_owned();
        self.ask(move |store| store.wipe(&scope)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, at: Option<i64>) -> Track {
        Track {
            id: Some(TrackId::from(id)),
            name: id.to_owned(),
            playable: true,
            added_at: at,
            ..Default::default()
        }
    }

    fn page(tracks: Vec<Track>, next: Option<&str>, dated: bool) -> Plays {
        Plays {
            tracks,
            next: next.map(str::to_owned),
            dated,
        }
    }

    fn ids(log: &Log) -> Vec<String> {
        log.plays
            .iter()
            .filter_map(|track| track.id.as_ref().map(TrackId::to_string))
            .collect()
    }

    /// A history in a folder of its own.
    fn fresh(name: &str) -> (History, PathBuf) {
        let folder =
            std::env::temp_dir().join(format!("sonora-history-{name}-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("history.json");
        (
            History::open(file.clone(), Arc::new(Covers::in_memory())),
            file,
        )
    }

    #[tokio::test]
    async fn a_songs_plays_are_counted_with_the_last_of_them() {
        let (history, _) = fresh("counts");
        let heard = page(
            vec![song("a", Some(9_000)), song("a", Some(5_000))],
            None,
            true,
        );
        history.opened("youtube", heard).await.unwrap();
        history.note("youtube", song("b", None));
        history.note("apple", song("a", None));
        let plays = history.plays_of("youtube", "a").await.unwrap();
        assert_eq!(plays, (2, Some(9_000)));
        assert_eq!(history.plays_of("youtube", "c").await.unwrap(), (0, None));
    }

    #[tokio::test]
    async fn every_play_is_listed_and_the_providers_songs_follow() {
        let (history, _) = fresh("folds");
        for id in ["a", "b", "a"] {
            history.note("youtube", song(id, None));
            std::thread::sleep(Duration::from_millis(3));
        }
        history.note("apple", song("other", None));
        let heard = page(vec![song("b", Some(9)), song("c", Some(9))], None, false);
        let log = history.opened("youtube", heard).await.unwrap();
        // The two plays of one song within a second are one line of the list.
        assert_eq!(ids(&log)[0], "a");
        assert_eq!(ids(&log).last().unwrap(), "c");
        assert_eq!(log.plays.last().unwrap().added_at, None);
        assert!(!log.more);
    }

    #[tokio::test]
    async fn dated_plays_are_kept_once_and_not_after_a_removal() {
        let (history, _) = fresh("dated");
        let heard = || {
            page(
                vec![song("a", Some(1_000_000)), song("b", Some(999_000))],
                None,
                true,
            )
        };
        assert_eq!(
            ids(&history.opened("deezer", heard()).await.unwrap()),
            ["a", "b"]
        );
        // The provider times the same play a little later the next time.
        let again = page(vec![song("a", Some(1_000_100))], None, true);
        assert_eq!(
            ids(&history.opened("deezer", again).await.unwrap()),
            ["a", "b"]
        );
        history.remove_play("deezer", "a", 1_000_000).await.unwrap();
        assert_eq!(
            ids(&history.opened("deezer", heard()).await.unwrap()),
            ["b"]
        );
        history.remove("deezer", "b");
        assert!(
            history
                .opened("deezer", heard())
                .await
                .unwrap()
                .plays
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_cleared_history_stays_clear_until_something_plays() {
        let (history, _) = fresh("clear");
        let heard = || page(vec![song("a", Some(1_000_000))], None, true);
        history.opened("deezer", heard()).await.unwrap();
        history.clear("deezer").await.unwrap();
        assert!(
            history
                .opened("deezer", heard())
                .await
                .unwrap()
                .plays
                .is_empty()
        );
        std::thread::sleep(Duration::from_millis(3));
        history.note("deezer", song("a", None));
        assert_eq!(
            history.opened("deezer", heard()).await.unwrap().plays.len(),
            1
        );
    }

    #[tokio::test]
    async fn older_pages_follow_and_a_refresh_keeps_them() {
        let (history, _) = fresh("pages");
        let newest = || page(vec![song("a", None)], Some("two"), false);
        assert!(history.opened("youtube", newest()).await.unwrap().more);
        assert_eq!(history.next_page("youtube").as_deref(), Some("two"));
        let log = history
            .read_on(
                "youtube",
                newest(),
                page(vec![song("b", None)], None, false),
            )
            .await
            .unwrap();
        assert_eq!(
            (ids(&log), log.more),
            (vec!["a".to_owned(), "b".to_owned()], false)
        );
        let log = history.opened("youtube", newest()).await.unwrap();
        assert_eq!(
            (ids(&log), log.more),
            (vec!["a".to_owned(), "b".to_owned()], false)
        );
    }

    #[test]
    fn the_log_is_trimmed_to_its_limit() {
        let (_, file) = fresh("trim");
        let store = Store {
            database: Database::at(file.with_file_name("trim.sqlite")),
            covers: Arc::new(Covers::in_memory()),
        };
        let plays: Vec<Track> = (0..LOCAL_LIMIT as i64 + 3)
            .map(|at| song(&at.to_string(), Some(at)))
            .collect();
        store.keep("deezer", &plays).unwrap();
        let kept = store.load("deezer").unwrap();
        assert_eq!(kept.len(), LOCAL_LIMIT);
        assert_eq!(kept.last().unwrap().added_at, Some(3));
    }

    #[tokio::test]
    async fn the_old_list_is_taken_in_once_and_covers_are_stored_bare() {
        let (_, file) = fresh("adopt");
        let folder = file.with_file_name("old");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("history.json");
        let cover = "https://a.example/rest/getCoverArt?u=ada&t=tok&s=salt&id=1";
        let track = Track {
            cover: Some(cover.into()),
            ..song("a", None)
        };
        let entry = serde_json::json!([{ "provider": "subsonic", "at": 5, "track": track }]);
        std::fs::write(&file, entry.to_string()).unwrap();
        let history = History::open(file.clone(), Arc::new(Covers::in_memory()));
        let log = history.opened("subsonic", Plays::default()).await.unwrap();
        assert_eq!(log.plays[0].added_at, Some(5));
        assert_eq!(log.plays[0].cover.as_deref(), Some(cover));
        assert!(!file.exists());
        let stored = std::fs::read(folder.join("state.sqlite")).unwrap();
        assert!(!String::from_utf8_lossy(&stored).contains("salt&"));
    }

    #[tokio::test]
    async fn plays_that_name_no_profile_go_to_the_first_one_signed_in() {
        let (history, _) = fresh("claim");
        let heard = || {
            page(
                vec![song("old", Some(1_000_000)), song("gone", Some(999_000))],
                None,
                true,
            )
        };
        history.opened("deezer", heard()).await.unwrap();
        history.remove("deezer", "gone");
        history.note("deezer-2", song("beside", None));
        history.claim("deezer", "ada");
        history.claim("deezer", "bob");
        assert_eq!(history.names("deezer:ada"), ["old"]);
        assert!(history.names("deezer:bob").is_empty() && history.names("deezer").is_empty());
        assert_eq!(
            history.names("deezer-2"),
            ["beside"],
            "another account of the service keeps its own"
        );
        // What was removed before the update stays out after it.
        assert_eq!(
            ids(&history.opened("deezer:ada", heard()).await.unwrap()),
            ["old"]
        );
    }

    #[tokio::test]
    async fn a_cleared_history_stays_clear_for_the_profile_that_takes_it_over() {
        let (history, _) = fresh("horizon");
        let heard = || page(vec![song("a", Some(1_000_000))], None, true);
        history.clear("deezer").await.unwrap();
        history.claim("deezer", "ada");
        assert!(
            history
                .opened("deezer:ada", heard())
                .await
                .unwrap()
                .plays
                .is_empty()
        );
        assert_eq!(
            history
                .opened("deezer:bob", heard())
                .await
                .unwrap()
                .plays
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn a_sign_out_keeps_the_plays_and_forgets_how_far_was_read() {
        let (history, _) = fresh("leave");
        for scope in ["youtube:ada", "youtube:bob"] {
            history
                .opened(scope, page(vec![], Some("two"), false))
                .await
                .unwrap();
        }
        history.note("youtube:ada", song("a", None));
        history.leave("youtube");
        assert_eq!(
            (
                history.next_page("youtube:ada"),
                history.next_page("youtube:bob")
            ),
            (None, None)
        );
        assert_eq!(history.names("youtube:ada"), ["a"]);
        assert!(history.names("youtube:bob").is_empty());
    }
}
