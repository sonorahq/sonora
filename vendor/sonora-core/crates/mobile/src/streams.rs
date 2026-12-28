//! Tells the account a track belongs to how it was played once playback leaves it, so a play on the
//! phone counts for the account as one on the desktop does.

use std::time::{Duration, Instant, SystemTime};

use logic::heard::Heard;
use music::connect::Collection;
use music::{Cause, Stream};

use crate::player::{Origin, OriginKind};

/// How close to its end a track has to be left to count as played through, the desktop app's own
/// figure.
const NEAR_END: Duration = Duration::from_secs(3);

/// The play under way and why the one before it ended.
pub(crate) struct Streams {
    playing: Option<Playing>,
    left: Cause,
}

struct Playing {
    /// The account that hears of it.
    slug: String,
    track_id: String,
    context: Option<Collection>,
    started: SystemTime,
    began: Cause,
    shuffle: bool,
    /// How long it played before `since`. Pauses and the distance a seek jumped are left out.
    listened: Duration,
    /// When the stretch playing now began, or nothing during a pause.
    since: Option<Instant>,
    /// The parts of the track it played.
    heard: Heard,
}

impl Streams {
    pub fn new() -> Self {
        Self {
            playing: None,
            left: Cause::Listener,
        }
    }

    /// Notes that a track is heard. A track that is already noted goes on, so every report that
    /// the engine plays may come here.
    pub fn begin(&mut self, slug: &str, track_id: &str, origin: Option<&Origin>, shuffle: bool) {
        if self
            .playing
            .as_ref()
            .is_some_and(|playing| playing.slug == slug && playing.track_id == track_id)
        {
            return;
        }
        self.playing = Some(Playing {
            slug: slug.to_owned(),
            track_id: track_id.to_owned(),
            context: origin.and_then(collection),
            started: SystemTime::now(),
            began: self.left,
            shuffle,
            listened: Duration::ZERO,
            since: None,
            heard: Heard::default(),
        });
    }

    /// Runs or stops the clock of the play under way, which is at `position` in the track.
    pub fn listening(&mut self, on: bool, position: Duration) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        playing.heard.follow(on, position, SystemTime::now());
        match (on, playing.since) {
            (true, None) => playing.since = Some(Instant::now()),
            (false, Some(since)) => {
                playing.listened += since.elapsed();
                playing.since = None;
            }
            _ => {}
        }
    }

    /// How long the play under way was heard so far.
    pub fn listened(&self) -> Duration {
        let running = |playing: &Playing| {
            playing
                .since
                .map_or(Duration::ZERO, |since| since.elapsed())
        };
        self.playing.as_ref().map_or(Duration::ZERO, |playing| {
            playing.listened + running(playing)
        })
    }

    /// Adds time to what the play under way was heard for.
    #[cfg(test)]
    pub fn credit(&mut self, listened: Duration) {
        self.playing.as_mut().unwrap().listened += listened;
    }

    /// Ends the play under way and answers it with the account to tell. `position` and `length`
    /// say where in the track it was left.
    pub fn end(
        &mut self,
        left: Cause,
        position: Duration,
        length: Duration,
    ) -> Option<(String, Stream)> {
        self.listening(false, position);
        let mut playing = self.playing.take()?;
        self.left = match !length.is_zero() && position + NEAR_END >= length {
            true => Cause::Finished,
            false => left,
        };
        let stream = Stream {
            track_id: playing.track_id,
            context: playing.context,
            started: playing.started,
            ended: SystemTime::now(),
            played: playing.listened,
            stretches: playing.heard.finish(),
            began: playing.began,
            stopped: self.left,
            shuffle: playing.shuffle,
        };
        Some((playing.slug, stream))
    }

    /// Drops the play under way without telling anyone when it is of `slug`, which signed out.
    pub fn forget(&mut self, slug: &str) {
        if self
            .playing
            .take_if(|playing| playing.slug == slug)
            .is_some()
        {
            self.left = Cause::Listener;
        }
    }
}

/// The collection a provider knows an origin as, or nothing for one it has no name for.
fn collection(origin: &Origin) -> Option<Collection> {
    match origin.kind {
        OriginKind::Album => Some(Collection::Album(origin.id.clone())),
        OriginKind::Playlist => Some(Collection::Playlist(origin.id.clone())),
        OriginKind::Library => Some(Collection::Saved),
        OriginKind::Artist
        | OriginKind::Search
        | OriginKind::Home
        | OriginKind::Radio
        | OriginKind::Station => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LENGTH: Duration = Duration::from_secs(200);

    fn origin(kind: OriginKind) -> Origin {
        Origin {
            kind,
            id: "id".into(),
            name: "name".into(),
        }
    }

    #[test]
    fn a_play_left_early_was_skipped_and_the_next_one_says_so() {
        let mut streams = Streams::new();
        streams.begin("spotify", "one", Some(&origin(OriginKind::Album)), true);
        streams.listening(true, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(20));
        let (_, first) = streams
            .end(Cause::Skipped, Duration::from_secs(40), LENGTH)
            .unwrap();
        assert_eq!(
            (first.began, first.stopped),
            (Cause::Listener, Cause::Skipped)
        );
        assert_eq!(first.context, Some(Collection::Album("id".into())));
        assert!(first.shuffle && first.played >= Duration::from_millis(20));

        streams.begin("spotify", "two", None, false);
        let (_, second) = streams
            .end(Cause::Skipped, LENGTH - Duration::from_secs(1), LENGTH)
            .unwrap();
        assert_eq!(
            (second.began, second.stopped),
            (Cause::Skipped, Cause::Finished)
        );
        assert_eq!((second.context, second.played), (None, Duration::ZERO));
        assert!(
            streams
                .end(Cause::Listener, Duration::ZERO, LENGTH)
                .is_none()
        );
    }

    #[test]
    fn the_same_id_of_another_account_is_another_play() {
        let mut streams = Streams::new();
        streams.begin("subsonic", "one", None, false);
        streams.begin("jellyfin", "one", None, false);
        let (slug, _) = streams.end(Cause::Skipped, Duration::ZERO, LENGTH).unwrap();
        assert_eq!(slug, "jellyfin");
    }

    #[test]
    fn a_pause_adds_nothing_and_keeps_the_play() {
        let mut streams = Streams::new();
        streams.begin("spotify", "one", Some(&origin(OriginKind::Library)), false);
        streams.listening(true, Duration::ZERO);
        streams.listening(false, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(50));
        streams.begin("spotify", "one", None, false);
        streams.listening(true, Duration::ZERO);
        let (_, stream) = streams
            .end(Cause::Listener, Duration::from_secs(1), LENGTH)
            .unwrap();
        assert!(stream.played < Duration::from_millis(50));
        assert_eq!(stream.context, Some(Collection::Saved));
    }
}
