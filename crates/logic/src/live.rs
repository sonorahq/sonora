//! The rules of a queue of internet radio stations, which plays like the dial of a radio rather
//! than like a list of songs. A station never ends and has no place in it to come back to, so
//! the queue goes round, keeps its order and never takes songs in among its stations.

use music::connect::Repeat;
use music::{Track, TrackId};

/// How the track that plays is listened to, which every rule below is read from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListenMode {
    /// Songs, which end, seek, shuffle and repeat.
    #[default]
    Songs,
    /// Internet radio stations, heard as they are broadcast.
    Live,
    /// Podcast episodes, each listened through once in the order given. Shuffle and repeat
    /// wait for the songs that play next.
    Episodes,
}

impl ListenMode {
    /// How `track` is listened to. Nothing playing counts as songs.
    pub fn of(track: Option<&Track>) -> Self {
        match track.is_some_and(Track::is_episode) {
            true => Self::Episodes,
            false => Self::of_id(track.and_then(|track| track.id.as_ref())),
        }
    }

    pub fn of_id(id: Option<&TrackId>) -> Self {
        match id.is_some_and(TrackId::is_station) {
            true => Self::Live,
            false => Self::Songs,
        }
    }

    pub fn live(self) -> bool {
        self == Self::Live
    }

    /// The repeat next and previous follow. Stations go round like a dial, whatever repeat the
    /// songs use, and that repeat is kept for when songs play again.
    pub fn repeat(self, chosen: Repeat) -> Repeat {
        match self {
            Self::Songs => chosen,
            Self::Live => Repeat::All,
            Self::Episodes => Repeat::Off,
        }
    }

    /// Whether shuffle and repeat may be changed. Stations and episodes keep the order they are
    /// listed in.
    pub fn reorders(self) -> bool {
        self == Self::Songs
    }

    /// Whether the track has a place to hold: one pause keeps, seek moves, previous goes back
    /// to the start of, and the next launch resumes at. A station has none, since what it sent
    /// is gone, so pause stops it and play tunes in to where the broadcast is by then.
    pub fn holds_place(self) -> bool {
        self != Self::Live
    }

    /// Whether a track may be fetched before its turn. A station fetched ahead would download
    /// its broadcast for as long as it waited.
    pub fn fetches_ahead(self) -> bool {
        self != Self::Live
    }

    /// Whether next has somewhere to go, with `ahead` tracks to come, `behind` played, and
    /// `current` when one plays. Stations go round as long as there is another one.
    pub fn can_next(self, repeat: Repeat, ahead: usize, behind: usize, current: bool) -> bool {
        match self {
            Self::Live => ahead > 0 || behind > 0,
            Self::Songs => ahead > 0 || (repeat == Repeat::All && (current || behind > 0)),
            Self::Episodes => ahead > 0,
        }
    }

    /// Whether previous on the first of the queue goes round to the last one rather than
    /// restarting it.
    pub fn wraps_back(self) -> bool {
        self == Self::Live
    }
}

/// Whether `tracks` would put songs and stations in one queue, among themselves or next to
/// `current`. That never happens, since a song queued behind a station would never play.
pub fn mixes(tracks: &[Track], current: Option<&Track>) -> bool {
    let stations = tracks
        .iter()
        .filter(|track| ListenMode::of(Some(track)).live())
        .count();
    if stations != 0 && stations != tracks.len() {
        return true;
    }
    match (tracks.first(), current) {
        // episodes queue among songs freely, so only a station on one side and not the other mixes
        (Some(first), Some(current)) => {
            ListenMode::of(Some(first)).live() != ListenMode::of(Some(current)).live()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode() -> Track {
        Track {
            meta: music::TrackMeta {
                episode: true,
                ..Default::default()
            }
            .into(),
            ..Track::default()
        }
    }

    #[test]
    fn an_episode_is_heard_once_in_order_and_queues_among_songs() {
        let mode = ListenMode::of(Some(&episode()));
        assert_eq!(mode.repeat(Repeat::One), Repeat::Off);
        assert!(!mode.reorders());
        assert!(mode.holds_place());
        assert!(!mode.can_next(Repeat::All, 0, 3, true));
        assert!(!mixes(&[episode()], Some(&Track::default())));
        assert!(!mixes(&[Track::default(), episode()], None));
    }
}
