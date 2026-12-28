//! How downloads run: how many at once, how the queue slows down when a provider asks it to and
//! how fast it is going.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use music::{ItemId, Track};

/// How many tracks download at once. Two keep the line busy without starving a track that is
/// playing.
pub const AT_ONCE: usize = 2;
/// How long the queue first rests after a provider refuses a download for asking too much. Each
/// refusal in a row doubles it, up to `LONGEST_REST`.
const FIRST_REST: Duration = Duration::from_secs(15);
const LONGEST_REST: Duration = Duration::from_secs(60);
/// Downloads in a row that work before a gap a refusal widened narrows again, never below the
/// provider's own.
const SPEED_UP_AFTER: u8 = 8;
/// How many finished downloads the pace is read from.
const PACE_WINDOW: usize = 12;
/// How long after its last download the pace still counts, since a rest in between would
/// otherwise promise a speed that is gone.
const PACE_FRESH: Duration = Duration::from_secs(5 * 60);
/// How often every downloaded playlist is listed again, so tracks added elsewhere download too.
pub const SYNC_EVERY: Duration = Duration::from_secs(60 * 60);
/// How long a change made in Sonora waits before its playlists are listed again, so a run of
/// likes or adds costs one listing.
pub const SYNC_SETTLE: Duration = Duration::from_secs(5);

/// Where one track stands on its way to being downloaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Asked for and waiting its turn, or waiting for the network.
    Waiting,
    Running,
    Done,
    /// The last try did not work. The next sign-in tries again.
    Failed,
}

/// What a download in the list of running ones is of, with the album or playlist it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    Album(ItemId),
    Playlist(ItemId),
    Song,
}

impl Subject {
    pub fn is_song(&self) -> bool {
        matches!(self, Self::Song)
    }
}

/// Whether a track can be downloaded at all. It has to play and be a song of the streaming
/// provider rather than a file on disk or a station.
pub fn downloadable(track: &Track) -> bool {
    track.playable && track.provider_id().is_some()
}

/// How long the queue rests after `refusals` refusals in a row.
fn rest(refusals: u32) -> Duration {
    FIRST_REST
        .saturating_mul(1 << refusals.saturating_sub(1).min(8))
        .min(LONGEST_REST)
}

/// How fast the queue of downloads may go. A provider that asks for room between downloads names a
/// gap, which doubles with every refusal and narrows again once downloads work. `initial` is that
/// gap in every call, zero for a provider that asks for none.
#[derive(Default)]
pub struct Pace {
    /// When the next download may start, after a provider refused the last ones or asks for
    /// room between them.
    resting: Option<Instant>,
    /// How many downloads in a row the provider refused for asking too much, which sets how
    /// long the queue rests.
    refusals: u32,
    /// The current interval and successes since the last pacing change.
    gap: Option<Duration>,
    successes: u8,
    /// When the latest downloads finished, for the pace the list of running ones reports.
    finished_at: VecDeque<Instant>,
}

impl Pace {
    /// When the next download may start, while that is still to come.
    pub fn resting(&self) -> Option<Instant> {
        self.resting.filter(|until| *until > Instant::now())
    }

    /// The room left between two downloads now.
    pub fn gap(&self, initial: Duration) -> Duration {
        self.gap.unwrap_or(initial)
    }

    /// Notes that a download started, which holds the next one back by `gap`.
    pub fn started(&mut self, gap: Duration) {
        if !gap.is_zero() {
            self.resting = Some(Instant::now() + gap);
        }
    }

    /// Notes a download that worked.
    pub fn finished(&mut self, initial: Duration) {
        self.refusals = 0;
        if !initial.is_zero() {
            self.successes += 1;
            if self.successes == SPEED_UP_AFTER {
                let gap = self.gap.unwrap_or(initial);
                self.gap = Some((gap * 3 / 4).max(initial));
                self.successes = 0;
            }
        }
        self.finished_at.push_back(Instant::now());
        if self.finished_at.len() > PACE_WINDOW {
            self.finished_at.pop_front();
        }
    }

    /// Notes a download the provider refused for asking too much, and returns how long the queue
    /// rests now.
    pub fn refused(&mut self, initial: Duration) -> Duration {
        self.refusals = self.refusals.saturating_add(1);
        let wait = rest(self.refusals);
        self.successes = 0;
        if !initial.is_zero() {
            let gap = self.gap.unwrap_or(initial);
            self.gap = Some((gap * 2).clamp(initial, initial * 4));
        }
        self.resting = Some(Instant::now() + wait);
        wait
    }

    /// Notes a download that failed for another reason.
    pub fn failed(&mut self) {
        self.successes = 0;
    }

    /// Songs a minute, read from the latest downloads. `None` until three have finished, and once
    /// the last one is too long ago to say anything.
    pub fn rate(&self) -> Option<f32> {
        let (first, last) = (self.finished_at.front()?, self.finished_at.back()?);
        let span = last.duration_since(*first).as_secs_f32();
        if self.finished_at.len() < 3 || span <= 0. || last.elapsed() > PACE_FRESH {
            return None;
        }
        Some((self.finished_at.len() - 1) as f32 / span * 60.)
    }

    /// How much is left of a rest the provider asked for by refusing a download. The short gap
    /// between two downloads does not count.
    pub fn paused(&self) -> Option<Duration> {
        if self.refusals == 0 {
            return None;
        }
        self.resting
            .map(|until| until.saturating_duration_since(Instant::now()))
            .filter(|left| !left.is_zero())
    }

    /// Lets the queue start afresh, keeping only what the reported pace is read from.
    pub fn reset(&mut self) {
        self.resting = None;
        self.refusals = 0;
        self.gap = None;
        self.successes = 0;
    }
}
