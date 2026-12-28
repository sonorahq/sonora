//! What a tap leads to, told before the player has taken it in.
//!
//! The player is a task of its own that may be busy when a tap comes, as while Apple's player takes
//! the audio output over. So the way in to it works out what the tap will change from what was told
//! last and answers at once. Every tap has a number, and what the player tells names the last one it
//! has carried out, so the listener's side knows which report is news and which is from before.

use std::time::{Duration, Instant, SystemTime};

use super::{
    Command, Handle, LONGEST_COUNT, Origin, Playback, Queue, QueuedAs, RESTART_AFTER, Repeat,
    Shown, Sleep, SleepTimer, Status, Stock, millis,
};
use crate::models::Track;
use crate::session::Accounts;

/// How long a tap may go unanswered before the next one starts from what the player told again.
const PATIENCE: Duration = Duration::from_secs(3);

/// What the last tap was answered with.
pub(super) struct Foreseen {
    playback: Playback,
    /// How far the song is from the current one of the queue told last, or nothing when the tap
    /// changed the queue in a way only the player knows.
    at: Option<isize>,
    since: Instant,
}

/// Whether a track of the account `slug` plays right now. Without its service only a download
/// does. One whose account is still being opened counts, since its load waits for that.
pub(super) fn plays(
    accounts: &Accounts,
    stock: &dyn Stock,
    slug: &str,
    id: Option<&str>,
    playable: bool,
) -> bool {
    let reached = || !accounts.is_away(slug) || accounts.is_opening(slug);
    playable && (stock.online() && reached() || id.is_some_and(|id| stock.has(slug, id)))
}

/// Which of `tracks` a collection opens with, by the rules of `logic::queue::opener`.
pub(super) fn opener(
    accounts: &Accounts,
    stock: &dyn Stock,
    slug: &str,
    tracks: &[music::Track],
    shuffled: bool,
) -> usize {
    logic::queue::opener(tracks, shuffled, |track| {
        let id = track.id.as_ref().map(ToString::to_string);
        plays(accounts, stock, slug, id.as_deref(), track.playable)
    })
    .unwrap_or_default()
}

/// Whether "previous" starts a song over that is at `at`, past an opening that is skipped.
pub(super) fn restarts(at: Duration, opening: Duration, has_previous: bool) -> bool {
    at > opening + RESTART_AFTER || !has_previous
}

impl Playback {
    fn wants_play(&self) -> bool {
        matches!(self.status, Status::Playing | Status::Loading)
    }

    /// Counts the position on while it plays.
    fn count(&mut self, elapsed: Duration) {
        if self.status == Status::Playing {
            self.position_ms =
                (self.position_ms + millis(elapsed.min(LONGEST_COUNT))).min(self.duration_ms);
        }
    }

    /// Turns to `track`, which has yet to load.
    fn turn(&mut self, track: Track) {
        (self.position_ms, self.duration_ms) = (0, track.duration_ms);
        self.status = Status::Loading;
        self.track = Some(track);
        (self.quality, self.lossless) = (None, false);
        self.skipped.clear();
    }
}

impl Queue {
    /// The song `at` places from the current one, and why it is there when it is another.
    fn around(&self, at: isize) -> Option<(&Track, Option<QueuedAs>)> {
        let song = match at {
            0 => return Some((self.current.as_ref()?, None)),
            1.. => self.upcoming.get(at as usize - 1),
            _ => self
                .past
                .get(self.past.len().checked_sub(at.unsigned_abs())?),
        }?;
        Some((&song.track, Some(song.reason)))
    }

    /// The places behind `at`, nearest first.
    fn behind(&self, at: isize) -> impl Iterator<Item = isize> + Clone + use<> {
        at + 1..=self.upcoming.len() as isize
    }

    /// The nearest song before `at` that its service streams.
    fn before(&self, at: isize) -> Option<isize> {
        let first = -(self.past.len() as isize);
        (first..at)
            .rev()
            .find(|at| self.around(*at).is_some_and(|(track, _)| track.playable))
    }
}

impl Handle {
    /// Sends what the listener tapped and answers at once with what it will lead to. The number in
    /// it comes back in what the player tells from then on. What only the player can know, such as
    /// where a queue starts over, stays as it was until then.
    pub fn tap(&self, command: Command) -> Playback {
        let mut shown = self.shown();
        let ahead = shown.foreseen.take();
        let ahead = ahead.filter(|ahead| {
            ahead.playback.tap > shown.playback.tap && ahead.since.elapsed() < PATIENCE
        });
        let (mut playback, at, since) = match ahead {
            Some(ahead) => (ahead.playback, ahead.at, Some(ahead.since)),
            None => (shown.playback.clone(), Some(0), shown.since),
        };
        playback.count(since.map_or(Duration::ZERO, |since| since.elapsed()));
        // The button means what it showed, whatever happened to the song since.
        let command = match command {
            Command::Toggle if playback.track.is_none() => Command::Toggle,
            Command::Toggle if playback.wants_play() => Command::Pause,
            Command::Toggle => Command::Resume,
            command => command,
        };
        let command = match command {
            Command::PlayAny {
                slug,
                tracks,
                origin,
                shuffled,
                ..
            } => {
                let shuffles = shuffled || playback.shuffle;
                let opener = Some(opener(
                    &self.accounts,
                    &*self.stock,
                    &slug,
                    &tracks,
                    shuffles,
                ));
                Command::PlayAny {
                    slug,
                    tracks,
                    origin,
                    shuffled,
                    opener,
                }
            }
            command => command,
        };
        let at = self.foresee(&shown, &mut playback, at, &command);
        playback.tap = self.taps.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        shown.foreseen = Some(Foreseen {
            playback: playback.clone(),
            at,
            since: Instant::now(),
        });
        // Sent with the lock held, so that the player gets the taps in the order of their numbers.
        self.send(Command::Tapped(playback.tap, Box::new(command)));
        playback
    }

    /// Changes `playback` the way `command` will and answers where in the queue that leaves it.
    fn foresee(
        &self,
        shown: &Shown,
        playback: &mut Playback,
        at: Option<isize>,
        command: &Command,
    ) -> Option<isize> {
        let queue = &shown.queue;
        match command {
            Command::Pause | Command::Aside if playback.wants_play() => {
                playback.status = Status::Paused
            }
            Command::Resume if playback.track.is_some() && !playback.wants_play() => {
                playback.status = Status::Loading
            }
            Command::Next => {
                let next = self.after(queue, at?);
                // The last song of a queue that repeats leads back to one only the player knows.
                return match next {
                    Some(next) => self.turn(queue, playback, next),
                    None if playback.repeat == Repeat::All => None,
                    None => at,
                };
            }
            Command::Previous => {
                let opening = if at == Some(0) {
                    shown.opening
                } else {
                    Duration::ZERO
                };
                if restarts(
                    Duration::from_millis(playback.position_ms),
                    opening,
                    playback.has_previous,
                ) {
                    playback.position_ms = millis(opening);
                    return at;
                }
                return self.foresee(shown, playback, at, &Command::StepBack);
            }
            Command::StepBack => {
                return match queue.before(at?) {
                    Some(before) => self.turn(queue, playback, before),
                    None => at,
                };
            }
            Command::Jump(uid) => {
                let past = -(queue.past.len() as isize);
                let song = queue
                    .past
                    .iter()
                    .position(|song| song.uid == *uid)
                    .map(|index| past + index as isize);
                let song = song.or_else(|| {
                    Some(queue.upcoming.iter().position(|song| song.uid == *uid)? as isize + 1)
                });
                if let Some(song) =
                    song.filter(|song| queue.around(*song).is_some_and(|(track, _)| track.playable))
                {
                    self.turn(queue, playback, song);
                }
                // Songs queued by hand are kept when a jump passes them, which moves the rest.
                return None;
            }
            Command::Shuffle(on) if playback.shuffle != *on => {
                playback.shuffle = *on;
                return None;
            }
            Command::Repeat(repeat) => {
                playback.repeat = *repeat;
                playback.has_next = *repeat == Repeat::All && playback.track.is_some()
                    || at.map_or(playback.has_next, |at| self.after(queue, at).is_some());
            }
            Command::Autoplay(on) => playback.autoplay = *on,
            Command::Sleep(sleep) => {
                playback.sleep = sleep.map(|sleep| match sleep {
                    Sleep::EndOfTrack => SleepTimer::EndOfTrack,
                    Sleep::After(after) => {
                        let end =
                            (SystemTime::now() + after).duration_since(SystemTime::UNIX_EPOCH);
                        SleepTimer::At {
                            millis: end.map_or(0, millis),
                        }
                    }
                });
            }
            Command::Play {
                slug,
                tracks,
                index,
                origin,
            } => return self.start(playback, slug, tracks, *index, origin, at),
            Command::PlayAny {
                slug,
                tracks,
                origin,
                shuffled,
                opener,
            } => {
                playback.shuffle |= shuffled;
                return self.start(
                    playback,
                    slug,
                    tracks,
                    opener.unwrap_or_default(),
                    origin,
                    at,
                );
            }
            Command::Radio(tuned) => {
                return self.start(
                    playback,
                    &tuned.slug,
                    &tuned.opener,
                    0,
                    &Some(tuned.origin.clone()),
                    at,
                );
            }
            _ => {}
        }
        at
    }

    /// The place of the song that "next" goes to from `at`. It passes over what does not play, as
    /// long as something behind it does.
    fn after(&self, queue: &Queue, at: isize) -> Option<isize> {
        let songs = queue
            .behind(at)
            .filter(|at| queue.around(*at).is_some_and(|(track, _)| track.playable));
        let here = |at: &isize| {
            queue.around(*at).is_some_and(|(track, _)| {
                plays(
                    &self.accounts,
                    &*self.stock,
                    &track.provider,
                    Some(&track.id),
                    track.playable,
                )
            })
        };
        songs.clone().find(here).or_else(|| songs.clone().next())
    }

    /// Turns `playback` to the song of the queue at `at`.
    fn turn(&self, queue: &Queue, playback: &mut Playback, at: isize) -> Option<isize> {
        let (track, reason) = queue.around(at)?;
        playback.turn(track.clone());
        // Only the collection's origin is told, so for any other song what shows it waits for the player.
        if reason == Some(QueuedAs::Context) {
            playback.origin = queue.source.clone();
        }
        playback.has_previous = queue.before(at).is_some();
        playback.has_next = playback.repeat == Repeat::All || self.after(queue, at).is_some();
        Some(at)
    }

    /// Turns `playback` to the song at `index` of a queue that is started with `tracks`. A song
    /// that is not streamed changes nothing.
    fn start(
        &self,
        playback: &mut Playback,
        slug: &str,
        tracks: &[music::Track],
        index: usize,
        origin: &Option<Origin>,
        at: Option<isize>,
    ) -> Option<isize> {
        let Some(track) = tracks.get(index).filter(|track| track.playable) else {
            return at;
        };
        playback.turn(self.accounts.copier(slug).track(track));
        playback.origin = origin.clone();
        playback.has_previous = index > 0 && !playback.shuffle;
        playback.has_next = match playback.shuffle {
            true => tracks.len() > 1,
            false => tracks[index + 1..].iter().any(|track| track.playable),
        } || playback.repeat == Repeat::All;
        None
    }
}
