//! The headless playback session: the queue, what is supposed to be playing, and the one
//! authority every client asks. Clients render a [`Snapshot`] and send [`Intent`]s; the session
//! decides, publishes the new snapshot and saves what survives a restart.
//!
//! It holds no audio path yet. The browser's `<audio>` element plays the stream, reports when a
//! track ended and checkpoints its position and liveness with a heartbeat. A session left
//! playing with no heartbeat for longer than its grace pauses itself, so a closed tab or a dead
//! phone never leaves phantom playback behind.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use logic::queue::{Order, QueuePlacement, QueuePosition};
use music::connect::Repeat;
use music::{Track, TrackId};
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use storage::Database;
use tokio::sync::watch;

use crate::queue::{Entry, Intent, IntentError, Origin, Resume, Snapshot};

/// How long a playing session may go without a client heartbeat before it pauses itself.
pub const GRACE: Duration = Duration::from_secs(15);
/// The `app_state` key the saved queue sits under in the server's own database.
const QUEUE_KEY: &str = "server.queue";
/// The provider slug the local queue records its resume under.
const PROVIDER: &str = "local";
/// How much of the queue history a snapshot carries; the session keeps more.
const PAST_SHOWN: usize = 50;
/// How much of the upcoming queue a snapshot carries.
const UPCOMING_SHOWN: usize = 100;

/// What survives a restart besides the play order itself.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    queue: Option<Resume>,
    #[serde(default)]
    repeat: Repeat,
    #[serde(default)]
    shuffle: bool,
}

struct State {
    library: Vec<Track>,
    queue: Order<Origin>,
    playing: bool,
    position_ms: u64,
    repeat: Repeat,
    seq: u64,
    generation: u64,
    last_seen: Option<Instant>,
}

/// The one playback authority. Cheap to share across tasks with an `Arc`.
pub struct Session {
    state: Mutex<State>,
    database: Option<Database>,
    grace: Duration,
    changes: watch::Sender<Snapshot>,
}

impl Session {
    /// A session restored from `database` when one is given, empty otherwise, pausing itself
    /// after playing `grace` without a heartbeat.
    pub fn open(database: Option<Database>, grace: Duration) -> Self {
        let mut state = State {
            library: Vec::new(),
            queue: Order::new(false),
            playing: false,
            position_ms: 0,
            repeat: Repeat::Off,
            seq: 0,
            generation: 0,
            last_seen: None,
        };
        if let Some(database) = database.as_ref()
            && let Err(error) = restore(database, &mut state)
        {
            log::warn!("server: cannot restore the saved queue: {error:#}");
        }
        let snapshot = snapshot_of(&state);
        let (changes, _) = watch::channel(snapshot);
        Self {
            state: Mutex::new(state),
            database,
            grace,
            changes,
        }
    }

    /// A session stored in `path`, restored when the file holds one.
    pub fn open_at(path: impl Into<PathBuf>, grace: Duration) -> Self {
        Self::open(Some(Database::at(path.into())), grace)
    }

    /// A session with no file behind it; the queue lives as long as the process.
    pub fn in_memory() -> Self {
        Self::open(None, GRACE)
    }

    /// How long a playing session may go without a heartbeat before it pauses itself.
    pub fn grace(&self) -> Duration {
        self.grace
    }

    /// Sets the tracks a `play` intent resolves against. The queue keeps what it already holds.
    pub fn set_library(&self, library: Vec<Track>) {
        self.lock().library = library;
    }

    /// The current library, in scan order.
    pub fn library(&self) -> Vec<Track> {
        self.lock().library.clone()
    }

    /// The state as a client should render it.
    pub fn snapshot(&self) -> Snapshot {
        snapshot_of(&self.lock())
    }

    /// A receiver that fires on every state change, starting from the latest published snapshot.
    pub fn subscribe(&self) -> watch::Receiver<Snapshot> {
        self.changes.subscribe()
    }

    /// Applies one intent and publishes the resulting snapshot. Refusals leave the state alone.
    pub fn apply(&self, intent: Intent) -> Result<Snapshot, IntentError> {
        let mut state = self.lock();
        let mut persist = false;
        let mut changed = true;
        let outcome: Result<(), IntentError> = match intent {
            Intent::Play { id } => {
                let found = state
                    .library
                    .iter()
                    .position(|track| track.id.as_ref() == Some(&id));
                match found {
                    None => Err(IntentError::UnknownTrack),
                    Some(index) => {
                        let library = std::mem::take(&mut state.library);
                        let started =
                            state
                                .queue
                                .start(library.clone(), index, Some(Origin::local()));
                        state.library = library;
                        match started {
                            Some(_) => {
                                state.playing = true;
                                state.position_ms = 0;
                                state.generation += 1;
                                persist = true;
                                Ok(())
                            }
                            None => Err(IntentError::UnknownTrack),
                        }
                    }
                }
            }
            Intent::PlayCollection { ids, start } => {
                let mut selected = Vec::with_capacity(ids.len());
                let mut known = true;
                for id in &ids {
                    match state
                        .library
                        .iter()
                        .find(|track| track.id.as_ref() == Some(id))
                    {
                        Some(track) => selected.push(track.clone()),
                        None => {
                            known = false;
                            break;
                        }
                    }
                }
                if !known || selected.is_empty() {
                    Err(IntentError::UnknownTrack)
                } else if start >= selected.len() {
                    Err(IntentError::UnknownPosition)
                } else {
                    match state.queue.start(selected, start, Some(Origin::local())) {
                        Some(_) => {
                            state.playing = true;
                            state.position_ms = 0;
                            state.generation += 1;
                            persist = true;
                            Ok(())
                        }
                        None => Err(IntentError::UnknownTrack),
                    }
                }
            }
            Intent::Pause => {
                state.playing = false;
                Ok(())
            }
            Intent::Resume => match state.queue.current().is_some() {
                true => {
                    state.playing = true;
                    Ok(())
                }
                false => Err(IntentError::EmptyQueue),
            },
            Intent::Next => {
                let rewind = state.repeat == Repeat::All;
                skip(&mut state, rewind);
                persist = true;
                Ok(())
            }
            Intent::Previous => {
                previous(&mut state);
                persist = true;
                Ok(())
            }
            Intent::Ended { id } => {
                let current = state.queue.current().and_then(|track| track.id.as_ref());
                if !state.playing || current != Some(&id) {
                    changed = false;
                } else {
                    match state.repeat {
                        Repeat::One => restart(&mut state),
                        Repeat::Off => skip(&mut state, false),
                        Repeat::All => skip(&mut state, true),
                    }
                    persist = true;
                }
                Ok(())
            }
            Intent::Select { position } => match state.queue.select(position.into_position()) {
                Some(_) => {
                    state.playing = true;
                    state.position_ms = 0;
                    state.generation += 1;
                    persist = true;
                    Ok(())
                }
                None => Err(IntentError::UnknownPosition),
            },
            Intent::PlayNext { ids } => match enqueue(&mut state, &ids, QueuePlacement::Next) {
                Ok(()) => {
                    persist = true;
                    Ok(())
                }
                Err(error) => Err(error),
            },
            Intent::AddToQueue { ids } => match enqueue(&mut state, &ids, QueuePlacement::End) {
                Ok(()) => {
                    persist = true;
                    Ok(())
                }
                Err(error) => Err(error),
            },
            Intent::RemoveUpcoming { index } => {
                match state.queue.remove(QueuePosition::Upcoming(index)) {
                    Some(_) => {
                        persist = true;
                        Ok(())
                    }
                    None => Err(IntentError::UnknownPosition),
                }
            }
            Intent::MoveUpcoming { from, to } => {
                let len = state.queue.upcoming().len();
                if from >= len || to >= len {
                    Err(IntentError::UnknownPosition)
                } else {
                    let moved = from != to && state.queue.move_upcoming(from, to);
                    changed = moved;
                    persist = moved;
                    Ok(())
                }
            }
            Intent::ClearUpcoming => {
                let removed = state.queue.clear_upcoming();
                changed = !removed.is_empty();
                persist = changed;
                Ok(())
            }
            Intent::SetShuffle { on } => {
                state.queue.set_shuffle(on);
                persist = true;
                Ok(())
            }
            Intent::SetRepeat { repeat } => {
                state.repeat = repeat;
                persist = true;
                Ok(())
            }
        };
        outcome?;
        state.last_seen = Some(Instant::now());
        if changed {
            state.seq += 1;
            let snapshot = snapshot_of(&state);
            self.changes.send_replace(snapshot.clone());
            if persist && let Some(database) = self.database.as_ref() {
                save(database, &state);
            }
            Ok(snapshot)
        } else {
            Ok(snapshot_of(&state))
        }
    }

    /// Records where the client's audio is and that its page is still alive.
    pub fn heartbeat(&self, position_ms: u64) {
        let mut state = self.lock();
        state.position_ms = position_ms;
        state.last_seen = Some(Instant::now());
    }

    /// Pauses a session that has been playing `grace` without a heartbeat. Answers whether it
    /// paused.
    pub fn expire(&self, now: Instant) -> bool {
        let mut state = self.lock();
        if !state.playing {
            return false;
        }
        let Some(seen) = state.last_seen else {
            return false;
        };
        if now.saturating_duration_since(seen) <= self.grace {
            return false;
        }
        state.playing = false;
        state.seq += 1;
        let snapshot = snapshot_of(&state);
        self.changes.send_replace(snapshot);
        true
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Queues the library tracks named by `ids` at `placement`, keeping every one of them.
fn enqueue(
    state: &mut State,
    ids: &[TrackId],
    placement: QueuePlacement,
) -> Result<(), IntentError> {
    let mut selected = Vec::with_capacity(ids.len());
    for id in ids {
        match state
            .library
            .iter()
            .find(|track| track.id.as_ref() == Some(id))
        {
            Some(track) => selected.push(track.clone()),
            None => return Err(IntentError::UnknownTrack),
        }
    }
    if selected.is_empty() {
        return Err(IntentError::UnknownTrack);
    }
    state
        .queue
        .insert(selected, Some(Origin::local()), placement);
    Ok(())
}

/// Advances to the next track, rewinding for repeat-all when `rewind` is set, and stopping at
/// the end of the queue otherwise.
fn skip(state: &mut State, rewind: bool) {
    if state.queue.advance().is_some() {
        state.playing = true;
        state.position_ms = 0;
        state.generation += 1;
        return;
    }
    if rewind && state.queue.rewind().is_some() {
        state.playing = true;
        state.position_ms = 0;
        state.generation += 1;
        return;
    }
    state.queue.finish();
    state.playing = false;
    state.position_ms = 0;
}

/// Goes back one track, or restarts the current one when history has nothing playable.
fn previous(state: &mut State) {
    if state.queue.previous().is_some() {
        state.playing = true;
        state.position_ms = 0;
        state.generation += 1;
    } else if state.queue.current().is_some() {
        state.position_ms = 0;
        state.generation += 1;
    }
}

/// Starts the current track over, which repeat-one does at the end of a track.
fn restart(state: &mut State) {
    state.playing = true;
    state.position_ms = 0;
    state.generation += 1;
}

/// Builds the bounded snapshot a client renders from the live session state.
fn snapshot_of(state: &State) -> Snapshot {
    let queue = &state.queue;
    let mut past: Vec<Entry> = queue
        .past_uids()
        .zip(queue.past())
        .map(|(uid, track)| Entry::of(uid, track))
        .collect();
    if past.len() > PAST_SHOWN {
        past.drain(..past.len() - PAST_SHOWN);
    }
    let current = queue
        .current_uid()
        .zip(queue.current())
        .map(|(uid, track)| Entry::of(uid, track));
    let upcoming: Vec<Entry> = queue
        .upcoming_uids()
        .zip(queue.upcoming())
        .take(UPCOMING_SHOWN)
        .map(|(uid, track)| Entry::of(uid, track))
        .collect();
    Snapshot {
        seq: state.seq,
        generation: state.generation,
        playing: state.playing,
        position_ms: state.position_ms,
        shuffle: queue.shuffle(),
        repeat: state.repeat,
        past,
        current,
        upcoming,
    }
}

/// Reads the saved queue from the server's `app_state` row into `state`.
fn restore(database: &Database, state: &mut State) -> Result<()> {
    let connection = database.open().context("cannot open the state database")?;
    let value: Option<String> = connection
        .query_row(
            "SELECT value FROM app_state WHERE key = ?1",
            params![QUEUE_KEY],
            |row| row.get(0),
        )
        .optional()
        .context("cannot read the saved queue")?;
    let Some(value) = value else {
        return Ok(());
    };
    let saved: Saved = serde_json::from_str(&value).context("cannot parse the saved queue")?;
    state.queue = Order::new(saved.shuffle);
    state.repeat = saved.repeat;
    if let Some(resume) = saved.queue {
        state.queue.revive(resume);
    }
    Ok(())
}

/// Writes the queue's resume and repeat mode, logging instead of failing playback on an error.
fn save(database: &Database, state: &State) {
    let saved = Saved {
        queue: state.queue.record(PROVIDER),
        repeat: state.repeat,
        shuffle: state.queue.shuffle(),
    };
    let value = match serde_json::to_string(&saved) {
        Ok(value) => value,
        Err(error) => {
            log::warn!("server: cannot encode the queue: {error}");
            return;
        }
    };
    let written = (|| -> Result<()> {
        let connection = database.open()?;
        connection.execute(
            "INSERT INTO app_state (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![QUEUE_KEY, value],
        )?;
        Ok(())
    })();
    if let Err(error) = written {
        log::warn!("server: cannot save the queue: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use music::connect::Repeat;
    use music::{Track, TrackId};

    use super::{GRACE, Session, snapshot_of};
    use crate::queue::{Intent, IntentError, Position};

    fn track(name: &str) -> Track {
        Track {
            id: Some(TrackId::Local(format!("{name}.mp3").into())),
            name: name.to_owned(),
            playable: true,
            ..Track::default()
        }
    }

    fn id(name: &str) -> TrackId {
        TrackId::Local(format!("{name}.mp3").into())
    }

    fn library() -> Vec<Track> {
        vec![track("a"), track("b"), track("c")]
    }

    fn playing() -> Session {
        let session = Session::in_memory();
        session.set_library(library());
        session.apply(Intent::Play { id: id("a") }).unwrap();
        session
    }

    fn current(snapshot: &crate::queue::Snapshot) -> Option<String> {
        snapshot
            .current
            .as_ref()
            .and_then(|entry| entry.id.as_ref())
            .map(|id| id.to_string())
    }

    #[test]
    fn play_skip_and_history_move_the_current_track() {
        let session = playing();
        let snapshot = session.snapshot();
        assert_eq!(current(&snapshot), Some("local:a.mp3".to_owned()));
        assert!(snapshot.playing);
        assert_eq!(snapshot.upcoming.len(), 2);
        let generation = snapshot.generation;

        let paused = session.apply(Intent::Pause).unwrap();
        assert!(!paused.playing);
        let resumed = session.apply(Intent::Resume).unwrap();
        assert!(resumed.playing);

        let next = session.apply(Intent::Next).unwrap();
        assert_eq!(current(&next), Some("local:b.mp3".to_owned()));
        assert_eq!(next.generation, generation + 1);
        assert_eq!(next.past.len(), 1);

        let back = session.apply(Intent::Previous).unwrap();
        assert_eq!(current(&back), Some("local:a.mp3".to_owned()));

        let selected = session
            .apply(Intent::Select {
                position: Position::Upcoming { index: 1 },
            })
            .unwrap();
        assert_eq!(current(&selected), Some("local:c.mp3".to_owned()));
    }

    #[test]
    fn play_collection_queues_only_the_given_ids_in_order() {
        let session = Session::in_memory();
        session.set_library(library());
        let snapshot = session
            .apply(Intent::PlayCollection {
                ids: vec![id("c"), id("a")],
                start: 0,
            })
            .unwrap();
        assert_eq!(current(&snapshot), Some("local:c.mp3".to_owned()));
        assert!(snapshot.playing);
        assert!(snapshot.past.is_empty());
        let upcoming: Vec<_> = snapshot
            .upcoming
            .iter()
            .map(|entry| entry.id.as_ref().unwrap().to_string())
            .collect();
        assert_eq!(upcoming, ["local:a.mp3"]);

        let later = session
            .apply(Intent::PlayCollection {
                ids: vec![id("a"), id("c")],
                start: 1,
            })
            .unwrap();
        assert_eq!(current(&later), Some("local:c.mp3".to_owned()));
        assert_eq!(
            later.past[0].id.as_ref().unwrap().to_string(),
            "local:a.mp3"
        );

        let before = session.snapshot();
        assert_eq!(
            session.apply(Intent::PlayCollection {
                ids: vec![id("a"), id("missing")],
                start: 0,
            }),
            Err(IntentError::UnknownTrack)
        );
        assert_eq!(
            session.apply(Intent::PlayCollection {
                ids: vec![id("a")],
                start: 2,
            }),
            Err(IntentError::UnknownPosition)
        );
        assert_eq!(session.snapshot(), before);
    }

    #[test]
    fn queue_editing_intents_keep_order_and_errors() {
        let session = Session::in_memory();
        session.set_library(vec![track("a"), track("b"), track("c"), track("d")]);
        session
            .apply(Intent::PlayCollection {
                ids: vec![id("a"), id("b")],
                start: 0,
            })
            .unwrap();
        let upcoming = |snapshot: &crate::queue::Snapshot| -> Vec<String> {
            snapshot
                .upcoming
                .iter()
                .map(|entry| entry.id.as_ref().unwrap().to_string())
                .collect()
        };

        let queued = session
            .apply(Intent::AddToQueue { ids: vec![id("c")] })
            .unwrap();
        assert_eq!(upcoming(&queued), ["local:c.mp3", "local:b.mp3"]);

        let next = session
            .apply(Intent::PlayNext { ids: vec![id("d")] })
            .unwrap();
        assert_eq!(
            upcoming(&next),
            ["local:d.mp3", "local:c.mp3", "local:b.mp3"]
        );

        let removed = session.apply(Intent::RemoveUpcoming { index: 1 }).unwrap();
        assert_eq!(upcoming(&removed), ["local:d.mp3", "local:b.mp3"]);

        let moved = session
            .apply(Intent::MoveUpcoming { from: 0, to: 1 })
            .unwrap();
        assert_eq!(upcoming(&moved), ["local:b.mp3", "local:d.mp3"]);

        let cleared = session.apply(Intent::ClearUpcoming).unwrap();
        assert!(cleared.upcoming.is_empty());

        let before = session.snapshot();
        assert_eq!(
            session.apply(Intent::AddToQueue { ids: Vec::new() }),
            Err(IntentError::UnknownTrack)
        );
        assert_eq!(
            session.apply(Intent::AddToQueue {
                ids: vec![id("missing")]
            }),
            Err(IntentError::UnknownTrack)
        );
        assert_eq!(
            session.apply(Intent::RemoveUpcoming { index: 0 }),
            Err(IntentError::UnknownPosition)
        );
        assert_eq!(
            session.apply(Intent::MoveUpcoming { from: 0, to: 4 }),
            Err(IntentError::UnknownPosition)
        );
        assert_eq!(session.snapshot(), before);
    }

    #[test]
    fn refusals_leave_state_alone() {
        let session = playing();
        let before = session.snapshot();
        assert_eq!(
            session.apply(Intent::Play { id: id("missing") }),
            Err(IntentError::UnknownTrack)
        );
        assert_eq!(
            session.apply(Intent::Select {
                position: Position::Upcoming { index: 99 }
            }),
            Err(IntentError::UnknownPosition)
        );
        assert_eq!(session.snapshot(), before);

        let empty = Session::in_memory();
        assert_eq!(empty.apply(Intent::Resume), Err(IntentError::EmptyQueue));
    }

    #[test]
    fn ended_respects_every_repeat_mode_and_ignores_stale_ids() {
        let session = Session::in_memory();
        session.set_library(vec![track("a"), track("b")]);
        session.apply(Intent::Play { id: id("a") }).unwrap();

        // repeat off: a ends, b plays; b ends and there is nothing left.
        let after_a = session.apply(Intent::Ended { id: id("a") }).unwrap();
        assert_eq!(current(&after_a), Some("local:b.mp3".to_owned()));
        let ended = session.apply(Intent::Ended { id: id("b") }).unwrap();
        assert_eq!(current(&ended), None);
        assert!(!ended.playing);

        // repeat all: b ends and the queue rewinds to a.
        session.apply(Intent::Play { id: id("a") }).unwrap();
        session.apply(Intent::Ended { id: id("a") }).unwrap();
        session
            .apply(Intent::SetRepeat {
                repeat: Repeat::All,
            })
            .unwrap();
        let rewound = session.apply(Intent::Ended { id: id("b") }).unwrap();
        assert_eq!(current(&rewound), Some("local:a.mp3".to_owned()));

        // repeat one: a ends and the same track restarts with a new generation.
        session
            .apply(Intent::SetRepeat {
                repeat: Repeat::One,
            })
            .unwrap();
        let before = session.snapshot();
        let restarted = session.apply(Intent::Ended { id: id("a") }).unwrap();
        assert_eq!(current(&restarted), Some("local:a.mp3".to_owned()));
        assert_eq!(restarted.generation, before.generation + 1);
        assert_eq!(restarted.position_ms, 0);
        assert_eq!(restarted.seq, before.seq + 1);

        // a stale ended for another track changes nothing at all.
        let stale = session.apply(Intent::Ended { id: id("b") }).unwrap();
        assert_eq!(stale.seq, restarted.seq);
        // paused sessions ignore ended too.
        session.apply(Intent::Pause).unwrap();
        let paused = session.snapshot();
        let ignored = session.apply(Intent::Ended { id: id("a") }).unwrap();
        assert_eq!(ignored.seq, paused.seq);
    }

    #[test]
    fn next_stops_at_the_end_and_rewinds_only_for_repeat_all() {
        let session = Session::in_memory();
        session.set_library(vec![track("a"), track("b")]);
        session.apply(Intent::Play { id: id("a") }).unwrap();
        session.apply(Intent::Next).unwrap();
        let stopped = session.apply(Intent::Next).unwrap();
        assert_eq!(current(&stopped), None);
        assert!(!stopped.playing);

        session.apply(Intent::Play { id: id("a") }).unwrap();
        session.apply(Intent::Next).unwrap();
        session
            .apply(Intent::SetRepeat {
                repeat: Repeat::All,
            })
            .unwrap();
        let rewound = session.apply(Intent::Next).unwrap();
        assert_eq!(current(&rewound), Some("local:a.mp3".to_owned()));
    }

    #[test]
    fn shuffle_reaches_the_snapshot_and_the_order() {
        let session = playing();
        assert!(!session.snapshot().shuffle);
        let shuffled = session.apply(Intent::SetShuffle { on: true }).unwrap();
        assert!(shuffled.shuffle);
        let order = session.lock();
        assert!(order.queue.shuffle());
    }

    #[test]
    fn heartbeat_expires_a_forgotten_client_after_grace() {
        let session = playing();
        session.heartbeat(1_500);
        assert_eq!(session.snapshot().position_ms, 1_500);
        let now = std::time::Instant::now();
        assert!(!session.expire(now + GRACE - std::time::Duration::from_millis(100)));
        assert!(session.expire(now + GRACE + std::time::Duration::from_secs(1)));
        let snapshot = session.snapshot();
        assert!(!snapshot.playing);
        // a paused session never expires again
        assert!(!session.expire(now + GRACE + std::time::Duration::from_secs(60)));
    }

    #[test]
    fn subscribers_hear_every_change_and_nothing_else() {
        let session = Session::in_memory();
        session.set_library(vec![track("a"), track("b")]);
        let mut receiver = session.subscribe();
        let first = receiver.borrow_and_update().clone();
        assert_eq!(first.seq, 0);
        session.apply(Intent::Play { id: id("a") }).unwrap();
        assert!(receiver.has_changed().unwrap());
        let second = receiver.borrow_and_update().clone();
        assert_eq!(second.seq, 1);
        assert_eq!(current(&second), Some("local:a.mp3".to_owned()));
        session.heartbeat(42);
        assert!(!receiver.has_changed().unwrap());
    }

    #[test]
    fn queue_repeat_and_shuffle_survive_a_restart_paused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite");
        {
            let session = Session::open_at(path.clone(), GRACE);
            session.set_library(library());
            session.apply(Intent::Play { id: id("b") }).unwrap();
            session
                .apply(Intent::SetRepeat {
                    repeat: Repeat::All,
                })
                .unwrap();
            session.apply(Intent::SetShuffle { on: true }).unwrap();
            session.apply(Intent::Next).unwrap();
        }
        let session = Session::open_at(path, GRACE);
        session.set_library(library());
        let snapshot = session.snapshot();
        assert!(!snapshot.playing);
        assert_eq!(snapshot.repeat, Repeat::All);
        assert!(snapshot.shuffle);
        // b played, then the shuffled next track became current; it survives as current.
        assert!(snapshot.current.is_some());
        assert!(current(&snapshot).is_some_and(|text| text.starts_with("local:")));
    }

    #[test]
    fn saved_snapshot_bounds_the_queue_windows() {
        let session = Session::in_memory();
        let tracks: Vec<Track> = (0..150).map(|n| track(&format!("t{n:03}"))).collect();
        session.set_library(tracks);
        session.apply(Intent::Play { id: id("t000") }).unwrap();
        let built = snapshot_of(&session.lock());
        assert_eq!(built.upcoming.len(), 100);
    }
}
