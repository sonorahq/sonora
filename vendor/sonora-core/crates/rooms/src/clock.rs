//! The server's clock as this app reads it, which is what playback of a whole room is kept in step
//! by.

use std::collections::VecDeque;

use crate::link;

/// How many readings of the server's clock are kept. The one that took the shortest round trip
/// is trusted.
const SAMPLES: usize = 8;

/// The latest readings of the server's clock.
#[derive(Default)]
pub struct Clock {
    /// Round trips and clock offsets of the latest pings, in milliseconds.
    readings: VecDeque<(u64, i64)>,
}

impl Clock {
    /// Notes a reading of the server's clock taken by a ping sent at `t`.
    pub fn sample(&mut self, t: u64, now: u64) {
        let here = link::now();
        let trip = here.saturating_sub(t);
        let offset = now as i64 + (trip / 2) as i64 - here as i64;
        self.readings.push_back((trip, offset));
        if self.readings.len() > SAMPLES {
            self.readings.pop_front();
        }
    }

    /// The round trip and the offset of the trusted reading once enough of them are in to settle
    /// on one.
    pub fn settled(&self) -> Option<(u64, i64)> {
        (self.readings.len() >= SAMPLES)
            .then(|| self.trusted())
            .flatten()
    }

    /// Half the round trip of the clock reading that is trusted: how long a message takes to
    /// reach the server, in milliseconds.
    pub fn one_way(&self) -> u64 {
        self.trusted().map_or(0, |(trip, _)| trip) / 2
    }

    /// The server's clock now, going by the reading with the shortest round trip.
    pub fn now(&self) -> u64 {
        let offset = self.trusted().map_or(0, |(_, offset)| offset);
        link::now().saturating_add_signed(offset)
    }

    pub fn clear(&mut self) {
        self.readings.clear();
    }

    fn trusted(&self) -> Option<(u64, i64)> {
        self.readings.iter().min_by_key(|(trip, _)| *trip).copied()
    }
}
