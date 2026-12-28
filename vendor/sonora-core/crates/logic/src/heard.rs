//! Which parts of a track a play was heard in, for a provider that counts a play from where it
//! began, paused and jumped.

use std::time::{Duration, SystemTime};

use music::Stretch;

/// How far a position may be off from where the last one leads before it is a seek. Positions
/// arrive about a second apart and never exactly on time.
const SLACK: Duration = Duration::from_secs(2);

/// The stretches of the play under way. A new play starts with a new one.
#[derive(Debug, Default)]
pub struct Heard {
    stretches: Vec<Stretch>,
    open: bool,
}

impl Heard {
    /// Takes in where playback is and whether it moves. A pause ends the stretch under way, and a
    /// position the clock does not lead to is a seek, which ends it where it was last heard and
    /// begins another.
    pub fn follow(&mut self, playing: bool, position: Duration, now: SystemTime) {
        if let Some(last) = self.stretches.last_mut().filter(|_| self.open) {
            let passed = now.duration_since(last.ended).unwrap_or_default();
            let jumped =
                position + SLACK < last.to || position > last.to.saturating_add(passed + SLACK);
            if !jumped {
                last.to = last.to.max(position);
                last.ended = now;
            }
            self.open = playing && !jumped;
        }
        if playing && !self.open {
            self.stretches.push(Stretch {
                from: position,
                to: position,
                began: now,
                ended: now,
            });
            self.open = true;
        }
    }

    /// Ends the play and answers the stretches it was heard in, in the order they were heard.
    /// One that got nowhere, as a load or a quick seek leaves behind, is dropped.
    pub fn finish(&mut self) -> Vec<Stretch> {
        let mut stretches = std::mem::take(self).stretches;
        stretches.retain(|stretch| stretch.to > stretch.from);
        stretches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Follows `(playing, position, clock)` in seconds and answers `(from, to, began, ended)`.
    fn heard(steps: &[(bool, u64, u64)]) -> Vec<(u64, u64, u64, u64)> {
        let start = SystemTime::UNIX_EPOCH;
        let mut heard = Heard::default();
        for (playing, position, clock) in steps {
            heard.follow(
                *playing,
                Duration::from_secs(*position),
                start + Duration::from_secs(*clock),
            );
        }
        let since = |time: SystemTime| time.duration_since(start).unwrap().as_secs();
        heard
            .finish()
            .iter()
            .map(|stretch| {
                (
                    stretch.from.as_secs(),
                    stretch.to.as_secs(),
                    since(stretch.began),
                    since(stretch.ended),
                )
            })
            .collect()
    }

    #[test]
    fn a_pause_splits_a_play_without_moving_it() {
        let steps = [(true, 0, 0), (true, 5, 5), (false, 9, 9), (false, 9, 60)];
        let resumed = [(true, 9, 70), (true, 12, 73)];
        assert_eq!(
            heard(&[&steps[..], &resumed[..]].concat()),
            [(0, 9, 0, 9), (9, 12, 70, 73)]
        );
    }

    #[test]
    fn a_seek_either_way_starts_a_stretch_where_it_landed() {
        assert_eq!(
            heard(&[
                (true, 0, 0),
                (true, 10, 10),
                (true, 100, 11),
                (true, 105, 16),
                (true, 20, 17),
                (true, 25, 22),
            ]),
            [(0, 10, 0, 10), (100, 105, 11, 16), (20, 25, 17, 22)]
        );
    }

    #[test]
    fn a_stall_and_an_empty_stretch_are_no_seeks() {
        assert_eq!(
            heard(&[(true, 0, 0), (true, 4, 30), (false, 5, 31), (true, 5, 32)]),
            [(0, 5, 0, 31)]
        );
    }
}
