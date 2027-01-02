//! The shapes the headless session exchanges with its clients over JSON: where a queued track
//! came from, what the play order currently holds, the snapshot every client applies whole, and
//! the intents a client sends back.

use std::fmt;
use std::sync::Arc;

use logic::queue::QueuePosition;
use music::connect::Repeat;
use music::{ItemId, RadioSeed, Track, TrackId};
use serde::{Deserialize, Serialize};

/// A queue as it is saved for the next launch, typed to this crate's origin.
pub type Resume = logic::queue::Resume<Origin>;

/// What kind of collection a queued track came from, matching the desktop's saved shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Whence {
    Album,
    Playlist,
    Artist,
    /// The radio of a track, whose id the origin carries.
    Radio,
    /// The radio of a whole album, playlist or artist, whose id the origin carries.
    #[serde(rename = "collection-radio")]
    CollectionRadio(RadioSeed),
    /// A station of the provider's own, which plays on without end.
    Station,
    Saved,
    Local,
}

/// The collection a queued track came from. Two origins are the same when kind and id match.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Origin {
    pub whence: Whence,
    pub id: ItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Arc<str>>,
}

impl PartialEq for Origin {
    fn eq(&self, other: &Self) -> bool {
        self.whence == other.whence && self.id == other.id
    }
}

impl Eq for Origin {}

impl logic::origin::Provenance for Origin {
    fn source(&self) -> Option<logic::origin::Origin> {
        let whence = match self.whence {
            Whence::Album => logic::origin::Whence::Album,
            Whence::Playlist => logic::origin::Whence::Playlist,
            Whence::Artist => logic::origin::Whence::Artist,
            Whence::Radio => logic::origin::Whence::Radio,
            Whence::CollectionRadio(seed) => logic::origin::Whence::CollectionRadio(seed),
            Whence::Station => logic::origin::Whence::Station,
            Whence::Saved => logic::origin::Whence::Saved,
            Whence::Local => logic::origin::Whence::Local,
        };
        Some(logic::origin::Origin {
            whence,
            id: self.id.clone(),
            name: self.name.clone(),
        })
    }

    fn radio_of(seed: &Track) -> Self {
        let id = seed
            .id
            .as_ref()
            .and_then(ItemId::of_track)
            .unwrap_or_default();
        Self {
            whence: Whence::Radio,
            id,
            name: Some(seed.name.clone().into()),
        }
    }
}

impl Origin {
    /// The origin of a queue started from this computer's files.
    pub fn local() -> Self {
        Self {
            whence: Whence::Local,
            id: ItemId::default(),
            name: None,
        }
    }
}

/// One occurrence in the play order as a client sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Stable identity of this occurrence, kept as it moves through the queue.
    pub uid: String,
    pub id: Option<TrackId>,
    pub name: String,
    pub artists: String,
    pub album: String,
    pub duration_ms: u64,
    pub playable: bool,
}

impl Entry {
    pub fn of(uid: &str, track: &Track) -> Self {
        Self {
            uid: uid.to_owned(),
            id: track.id.clone(),
            name: track.name.clone(),
            artists: track.artists.to_string(),
            album: track.album.to_string(),
            duration_ms: u64::try_from(track.duration.as_millis()).unwrap_or(u64::MAX),
            playable: track.playable,
        }
    }
}

/// The whole playback state, applied by a client at once and never as a delta.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Monotonic counter over the session's state changes; a client ignores anything older.
    pub seq: u64,
    /// Bumped every time a client must load the current track again: a play, a skip, a restart.
    /// While it stays the same, clients leave the playing audio alone.
    pub generation: u64,
    pub playing: bool,
    pub position_ms: u64,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub past: Vec<Entry>,
    pub current: Option<Entry>,
    pub upcoming: Vec<Entry>,
}

/// Where a [`Intent::Select`] points in the play order.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "part", rename_all = "snake_case")]
pub enum Position {
    Past { index: usize },
    Current,
    Upcoming { index: usize },
}

impl Position {
    pub fn into_position(self) -> QueuePosition {
        match self {
            Self::Past { index } => QueuePosition::Past(index),
            Self::Current => QueuePosition::Current,
            Self::Upcoming { index } => QueuePosition::Upcoming(index),
        }
    }
}

/// What a client asks the session to do. Every intent must be safe to send twice.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Intent {
    /// Start the library from the track with this id, queued as a collection.
    Play {
        id: TrackId,
    },
    /// Start this ordered run of library tracks at `start`, as an album's or artist's Play button
    /// does.
    PlayCollection {
        ids: Vec<TrackId>,
        #[serde(default)]
        start: usize,
    },
    Pause,
    Resume,
    /// Manual skip; ignores repeat-one.
    Next,
    Previous,
    /// The client's audio element reached the end of `id`; ignored when it is no longer current
    /// or the session is paused.
    Ended {
        id: TrackId,
    },
    Select {
        position: Position,
    },
    /// Queues tracks right after the current song, keeping their order.
    PlayNext {
        ids: Vec<TrackId>,
    },
    /// Appends tracks after the hand-queued run.
    AddToQueue {
        ids: Vec<TrackId>,
    },
    /// Removes the upcoming occurrence at `index`.
    RemoveUpcoming {
        index: usize,
    },
    /// Moves the upcoming occurrence at `from` to `to`.
    MoveUpcoming {
        from: usize,
        to: usize,
    },
    /// Drops everything queued and still to come; recommendations stay.
    ClearUpcoming,
    SetShuffle {
        on: bool,
    },
    SetRepeat {
        repeat: Repeat,
    },
}

/// Why the session refused an intent. The code is what the HTTP API reports.
#[derive(Debug, PartialEq, Eq)]
pub enum IntentError {
    UnknownTrack,
    EmptyQueue,
    UnknownPosition,
}

impl IntentError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnknownTrack => "unknown_track",
            Self::EmptyQueue => "empty_queue",
            Self::UnknownPosition => "unknown_position",
        }
    }
}

impl fmt::Display for IntentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for IntentError {}

#[cfg(test)]
mod tests {
    use music::TrackId;
    use music::connect::Repeat;
    use serde_json::json;

    use super::Intent;

    #[test]
    fn intents_read_from_the_documented_json() {
        let play: Intent =
            serde_json::from_value(json!({"kind": "play", "id": "local:album/song.flac"})).unwrap();
        match play {
            Intent::Play { id } => assert_eq!(id, TrackId::Local("album/song.flac".into())),
            other => panic!("expected a play intent, got {other:?}"),
        }
        let repeat: Intent =
            serde_json::from_value(json!({"kind": "set_repeat", "repeat": "one"})).unwrap();
        match repeat {
            Intent::SetRepeat { repeat } => assert_eq!(repeat, Repeat::One),
            other => panic!("expected a repeat intent, got {other:?}"),
        }
        assert!(serde_json::from_value::<Intent>(json!({"kind": "nope"})).is_err());
    }
}
