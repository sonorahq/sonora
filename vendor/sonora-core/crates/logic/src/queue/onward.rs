//! What plays after the current song: on its end, on a press of next or previous and once a queue
//! that ran out has something again.
//!
//! An app says which songs it can play right now through a `plays` rule, which gets the identity of
//! an occurrence and its track. A song that cannot is passed over while one ahead can. Without
//! any, the first the provider streams at all is taken, so the listener hears why it fails.

use music::Track;
use music::connect::Repeat;

use super::{Entry, Order, QueueKind, QueuePosition};
use crate::live::ListenMode;
use crate::origin::Provenance;

/// How a queue that ran out goes on.
#[derive(Clone, Debug, PartialEq)]
pub enum Onward {
    Play(Box<Track>),
    /// Nothing more comes.
    End,
}

/// Which of `tracks` a collection opens with: the first one that `plays`, or any of those when it
/// is `shuffled`. When none does it is one the provider streams at all.
pub fn opener(tracks: &[Track], shuffled: bool, plays: impl Fn(&Track) -> bool) -> Option<usize> {
    let places = |plays: &dyn Fn(&Track) -> bool| -> Vec<usize> {
        tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| track.playable && plays(track))
            .map(|(index, _)| index)
            .collect()
    };
    let mut openers = places(&plays);
    if openers.is_empty() {
        openers = places(&|_| true);
    }
    match shuffled {
        true => fastrand::choice(&openers).copied(),
        false => openers.first().copied(),
    }
}

impl<O: Provenance> Order<O> {
    /// The repeat mode as the listener set it.
    pub fn repeat(&self) -> Repeat {
        self.repeat
    }

    /// Changes the repeat mode. Repeating the whole queue drops the similar songs.
    pub fn set_repeat(&mut self, repeat: Repeat) {
        self.repeat = repeat;
        if !self.suggestions_allowed() {
            self.drop_similar();
        }
    }

    /// The repeat that next, previous and the end of a song follow, which internet radio stations
    /// have of their own.
    fn repeat_in_effect(&self) -> Repeat {
        self.listening().repeat(self.repeat)
    }

    fn listening(&self) -> ListenMode {
        ListenMode::of(self.current())
    }

    /// Whether next has a song to go to.
    pub fn can_next(&self) -> bool {
        let ahead = self.upcoming().filter(|track| track.playable).count();
        self.listening()
            .can_next(self.repeat, ahead, self.past.len(), self.current.is_some())
    }

    /// The song that follows the current one if nobody touches the queue, for an engine that
    /// fetches it early. Repeating one song names none, since the engine holds it already.
    pub fn up_next(&self, plays: impl Fn(&str, &Track) -> bool) -> Option<(&str, &Track)> {
        let ahead: Vec<_> = match self.repeat_in_effect() {
            Repeat::One => return None,
            // going round drops the recommendations
            Repeat::All if self.ahead() == 0 => self
                .past
                .iter()
                .chain(&self.current)
                .filter(|entry| !entry.recommended)
                .collect(),
            _ => self.upcoming.iter().collect(),
        };
        let next = ahead
            .iter()
            .find(|entry| entry.track.playable && plays(&entry.uid, &entry.track))
            .or_else(|| ahead.iter().find(|entry| entry.track.playable))?;
        Some((&next.uid, &next.track))
    }

    /// Moves on to the next song that plays, going round when the whole queue repeats. Without one
    /// the queue stays as it is.
    pub fn skip(&mut self, plays: impl Fn(&str, &Track) -> bool) -> Option<Track> {
        match self.repeat_in_effect() == Repeat::All && self.ahead() == 0 {
            true => self.restart(plays),
            false => self.pass(&plays),
        }
    }

    /// Starts the queue over from its first song that plays. Without one the queue stays as it is.
    pub fn restart(&mut self, plays: impl Fn(&str, &Track) -> bool) -> Option<Track> {
        let mut held = self.past.iter().chain(&self.current).chain(&self.upcoming);
        if !held.any(|entry| entry.track.playable && !entry.recommended) {
            return None;
        }
        self.rewind()?;
        self.settle(&plays)
    }

    /// Moves on because the current song ran out: to the same one again when it repeats, else to
    /// the next. Nothing means the queue ran out, and [`Order::go_on`] says how that goes on once
    /// the app has asked for what [`Order::wants`] names.
    pub fn ended(&mut self, plays: impl Fn(&str, &Track) -> bool) -> Option<Track> {
        if self.repeat_in_effect() == Repeat::One && self.current.is_some() {
            return self.current().cloned();
        }
        let next = self.carry_on(&plays);
        if next.is_none() {
            self.waiting = true;
            if self.asked.is_none() {
                // what failed for this song is worth one more try before the music stops
                self.seeded = None;
            }
        }
        next
    }

    /// Whether the queue ran out and waits for more songs.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// How a queue that ran out goes on, or `None` while it did not or an answer is on its way.
    /// Whoever calls this has asked for what [`Order::wants`] names first.
    pub fn go_on(&mut self, plays: impl Fn(&str, &Track) -> bool) -> Option<Onward> {
        if !self.waiting {
            return None;
        }
        if let Some(track) = self.carry_on(&plays) {
            return Some(Onward::Play(Box::new(track)));
        }
        if self.asked.is_some() {
            return None;
        }
        self.waiting = false;
        Some(Onward::End)
    }

    /// Steps back to the last played song the provider streams. Internet radio stations go round
    /// to the last one from the first.
    pub fn previous(&mut self) -> Option<Track> {
        if self.past.is_empty() && self.listening().wraps_back() {
            let last = self
                .upcoming
                .iter()
                .rposition(|entry| entry.track.playable)?;
            return self.select(QueuePosition::Upcoming(last));
        }
        let index = self.past.iter().rposition(|entry| entry.track.playable)?;
        self.select(QueuePosition::Past(index))
    }

    /// Moves on without a press. An internet radio station that ended at once would only end again,
    /// so a queue of them never goes round by itself.
    fn carry_on(&mut self, plays: &impl Fn(&str, &Track) -> bool) -> Option<Track> {
        match self.listening().live() {
            true => self.pass(plays),
            false => self.skip(plays),
        }
    }

    /// Moves on past what cannot play, without going round.
    fn pass(&mut self, plays: &impl Fn(&str, &Track) -> bool) -> Option<Track> {
        if !self.upcoming.iter().any(|entry| entry.track.playable) {
            return None;
        }
        self.advance()?;
        self.settle(plays)
    }

    /// Passes over the songs from the current one on that do not play.
    fn settle(&mut self, plays: &impl Fn(&str, &Track) -> bool) -> Option<Track> {
        let here = |entry: &Entry<O>| entry.track.playable && plays(&entry.uid, &entry.track);
        let any = self.current.iter().chain(&self.upcoming).any(here);
        while !self.current.as_ref().is_some_and(|entry| match any {
            true => here(entry),
            false => entry.track.playable,
        }) {
            self.advance()?;
        }
        self.current().cloned()
    }

    /// Notes that another song is the current one. Reaching the similar songs means that autoplay
    /// took over from the station the queue followed.
    pub(super) fn moved(&mut self) {
        self.waiting = false;
        if self
            .current
            .as_ref()
            .is_some_and(|entry| entry.kind == QueueKind::Suggested)
        {
            self.leave_station();
        }
    }
}

#[cfg(test)]
mod tests {
    use music::connect::Repeat;
    use music::{Track, TrackId};

    use super::super::{Onward, Order, opener};

    fn song(id: &str) -> Track {
        Track {
            id: Some(TrackId::from(id)),
            name: id.to_owned(),
            playable: !id.starts_with('x'),
            ..Default::default()
        }
    }

    fn queue(ids: &[&str]) -> Order<()> {
        let mut order = Order::new(false);
        order.start(ids.iter().map(|id| song(id)).collect(), 0, None);
        order
    }

    fn all(_: &str, _: &Track) -> bool {
        true
    }

    fn name(track: Option<Track>) -> String {
        track.map(|track| track.name).unwrap_or_default()
    }

    #[test]
    fn songs_that_cannot_play_are_passed_over_while_one_can() {
        let mut order = queue(&["a", "x", "b", "kept", "c"]);
        let kept = |_: &str, track: &Track| track.name == "kept";
        assert_eq!(order.up_next(kept).unwrap().1.name, "kept");
        assert_eq!(name(order.skip(kept)), "kept");
        // nothing ahead was kept, so the next one the provider streams is tried
        assert_eq!(name(order.skip(kept)), "c");
    }

    #[test]
    fn a_queue_without_a_playable_song_ahead_stays_where_it_is() {
        let mut order = queue(&["a", "x"]);
        assert_eq!(order.skip(all), None);
        assert_eq!(order.current().unwrap().name, "a");
        assert_eq!(order.upcoming().len(), 1);
        assert!(!order.can_next());

        let mut order = queue(&["x", "x"]);
        order.set_repeat(Repeat::All);
        assert_eq!(order.skip(all), None);
        assert_eq!(order.upcoming().len(), 1);
    }

    #[test]
    fn repeat_decides_what_an_end_leads_to() {
        let mut order = queue(&["a", "b"]);
        order.set_repeat(Repeat::One);
        assert_eq!(order.up_next(all), None);
        assert_eq!(name(order.ended(all)), "a");
        assert_eq!(name(order.skip(all)), "b");
        order.set_repeat(Repeat::All);
        assert_eq!(order.up_next(all).unwrap().1.name, "a");
        assert_eq!(name(order.ended(all)), "a");
        order.set_repeat(Repeat::Off);
        order.skip(all);
        assert_eq!(order.ended(all), None);
    }

    #[test]
    fn internet_radio_goes_round_on_a_press_but_not_when_a_station_ends() {
        let stations = ["one", "two"].map(|name| Track {
            id: Some(TrackId::Station(name.to_owned())),
            ..song(name)
        });
        let mut order = Order::<()>::new(false);
        order.start(stations.to_vec(), 0, None);
        assert_eq!(name(order.previous()), "two");
        assert_eq!(name(order.skip(all)), "one");
        order.skip(all);
        assert_eq!(order.ended(all), None);
        assert_eq!(order.go_on(all), Some(Onward::End));
    }

    #[test]
    fn a_collection_opens_with_a_song_that_plays() {
        let songs = ["x", "a", "b"].map(song);
        assert_eq!(opener(&songs, false, |_| true), Some(1));
        assert_eq!(opener(&songs, false, |track| track.name == "b"), Some(2));
        assert_eq!(opener(&songs, true, |track| track.name == "b"), Some(2));
        assert_eq!(opener(&songs, false, |_| false), Some(1));
        assert_eq!(opener(&songs[..1], false, |_| true), None);
    }
}
