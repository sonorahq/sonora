//! Where the seek bar and the lyrics put the song while the listener holds the bar, and until
//! whatever plays the song has followed them there.

use std::time::{Duration, Instant};

use music::TrackId;

/// How far before a seek target the engine may land and still be shown at the target. A decoder
/// settles on the packet holding the target, a few tens of milliseconds early at most. Showing
/// the target keeps a lyric clicked at its first word on that line, not the one before.
const SNAP: Duration = Duration::from_millis(100);
/// How far past where it can have played to since the seek a report may name the song.
const SLACK: Duration = Duration::from_millis(300);
/// How long after a seek a report from somewhere else is taken for one from before it. Past it
/// the seek is given up on and the song is wherever its player says.
const PATIENCE: Duration = Duration::from_secs(2);

/// Where the listener holds the seek bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scrub {
    pub at: Duration,
    /// Whether the bar has been moved since it was taken hold of, which tells a drag from a press.
    pub dragged: bool,
}

/// The place in the shown song everything that follows it stands at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub at: Duration,
    /// Whether the song carries the place on by itself, which neither a pause nor a held seek bar
    /// lets it.
    pub flows: bool,
    /// The hold on the seek bar the place comes from, if one is on.
    pub scrub: Option<Scrub>,
}

impl Place {
    /// The place for a song at `live`, which a held seek bar outranks until it lets go.
    pub(crate) fn of(scrub: Option<Scrub>, live: Duration, playing: bool) -> Self {
        Self {
            at: scrub.map_or(live, |scrub| scrub.at),
            flows: playing && scrub.is_none(),
            scrub,
        }
    }
}

/// The hold on the seek bar. It belongs to the song it was taken on, and moves nothing once
/// another one plays.
#[derive(Default)]
pub(crate) struct Grasp {
    /// The song held and where, which is nowhere until the bar is first put somewhere.
    held: Option<(Option<TrackId>, Option<Scrub>)>,
}

impl Grasp {
    /// Takes hold of the bar of `song`.
    pub(crate) fn take(&mut self, song: Option<TrackId>) {
        self.held = Some((song, None));
    }

    /// Moves the held bar to `at` and says whether that changed anything. Nothing moves while
    /// nobody holds the bar or once the hold is on another song than `song`.
    pub(crate) fn move_to(&mut self, at: Duration, song: Option<&TrackId>) -> bool {
        let Some((of, scrub)) = &mut self.held else {
            return false;
        };
        if of.as_ref() != song || scrub.is_some_and(|scrub| scrub.at == at) {
            return false;
        }
        *scrub = Some(Scrub {
            at,
            dragged: scrub.is_some(),
        });
        true
    }

    /// Where the bar of `song` is held.
    pub(crate) fn on(&self, song: Option<&TrackId>) -> Option<Scrub> {
        let (of, scrub) = self.held.as_ref()?;
        scrub.filter(|_| of.as_ref() == song)
    }

    /// Whether anybody holds the bar, of whichever song.
    pub(crate) fn taken(&self) -> bool {
        self.held.is_some()
    }

    /// Lets go of the bar.
    pub(crate) fn let_go(&mut self) {
        self.held = None;
    }
}

/// A seek the player of the song was asked for and has not confirmed yet.
#[derive(Clone, Copy)]
pub(crate) struct Sought {
    pub(crate) target: Duration,
    asked: Instant,
    /// Whether the player already said it carried the seek out, while naming the place before it.
    /// The first report from the new place then stands for that answer.
    pub(crate) answered: bool,
}

impl Sought {
    pub(crate) fn new(target: Duration) -> Self {
        Self {
            target,
            asked: Instant::now(),
            answered: false,
        }
    }

    /// Whether a report of `at` can come from after the seek. One that cannot was sent before the
    /// player heard of it, and nothing may show it.
    pub(crate) fn led_to(&self, at: Duration) -> bool {
        self.led_to_after(at, self.asked.elapsed())
    }

    fn led_to_after(&self, at: Duration, since: Duration) -> bool {
        since >= PATIENCE
            || (at + SNAP >= self.target && at <= self.target + since.saturating_add(SLACK))
    }

    /// Where to show a song that landed at `at`, which is the target when it stopped just short.
    pub(crate) fn landed(&self, at: Duration) -> Duration {
        match at < self.target && self.target - at < SNAP {
            true => self.target,
            false => at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> TrackId {
        TrackId::Provider(id.to_owned())
    }

    fn secs(at: f32) -> Duration {
        Duration::from_secs_f32(at)
    }

    #[test]
    fn a_held_bar_outranks_the_playing_song_until_it_lets_go() {
        let (one, live) = (song("one"), secs(12.));
        let mut grasp = Grasp::default();
        assert!(!grasp.move_to(secs(80.), Some(&one)), "nobody holds it yet");

        grasp.take(Some(one.clone()));
        assert_eq!(Place::of(grasp.on(Some(&one)), live, true).at, live);
        assert!(grasp.move_to(secs(80.), Some(&one)));
        let pressed = Place::of(grasp.on(Some(&one)), live, true);
        assert_eq!((pressed.at, pressed.flows), (secs(80.), false));
        assert!(pressed.scrub.is_some_and(|scrub| !scrub.dragged));

        assert!(!grasp.move_to(secs(80.), Some(&one)), "it did not move");
        assert!(grasp.move_to(secs(40.), Some(&one)));
        assert!(grasp.on(Some(&one)).is_some_and(|scrub| scrub.dragged));

        grasp.let_go();
        let free = Place::of(grasp.on(Some(&one)), live, true);
        assert_eq!((free.at, free.flows), (live, true));
    }

    #[test]
    fn a_hold_ends_with_its_song() {
        let (one, two) = (song("one"), song("two"));
        let mut grasp = Grasp::default();
        grasp.take(Some(one.clone()));
        grasp.move_to(secs(80.), Some(&one));

        assert_eq!(grasp.on(Some(&two)), None);
        assert!(!grasp.move_to(secs(20.), Some(&two)));
        assert_eq!(grasp.on(None), None);
    }

    #[test]
    fn a_report_from_before_the_seek_is_told_from_one_after_it() {
        let ahead = Sought::new(secs(80.));
        let soon = secs(0.2);
        assert!(!ahead.led_to_after(secs(12.2), soon));
        assert!(ahead.led_to_after(secs(79.95), soon), "a packet early");
        assert!(ahead.led_to_after(secs(80.1), soon));

        let back = Sought::new(secs(5.));
        assert!(!back.led_to_after(secs(12.2), soon));
        assert!(back.led_to_after(secs(6.), secs(1.)), "it played on");
        assert!(back.led_to_after(secs(12.2), PATIENCE), "it never landed");
    }

    #[test]
    fn landing_just_short_of_the_target_shows_the_target() {
        let sought = Sought::new(secs(10.));
        assert_eq!(sought.landed(secs(9.95)), secs(10.));
        assert_eq!(sought.landed(secs(9.5)), secs(9.5));
        assert_eq!(sought.landed(secs(10.2)), secs(10.2));
    }
}
