//! The messages traded with the Sonora Session server, one JSON object per WebSocket text frame.
//! The server keeps the same types in its own repository, so a field added on either side has to
//! be optional until both know it.

use std::ops::Deref;

use music::Track;
use serde::{Deserialize, Serialize};

/// The protocol this client speaks.
pub(crate) const VERSION: u32 = 1;

/// What the client asks of the server.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Request {
    /// Opens a session on `provider` with this client as its host. `matching` says this client
    /// finds a song shared from another provider on its own one, which lets members of any
    /// provider in.
    Create {
        version: u32,
        name: String,
        image: Option<String>,
        provider: String,
        matching: bool,
    },
    /// Joins the session `code` names, which has to play from one of `providers` unless both
    /// the session and this client are `matching`.
    Join {
        version: u32,
        code: String,
        name: String,
        image: Option<String>,
        providers: Vec<String>,
        /// The provider this client listens on, which the others see beside its face.
        provider: Option<String>,
        matching: bool,
    },
    /// What plays here now. `seq` counts this client's own states, which the server echoes.
    State { state: Box<Shared>, seq: u64 },
    /// This client listens on `provider` now, after a switch in a `matching` session.
    Provider { provider: String },
    /// Leaves the session, which ends it for everyone when the host leaves.
    Leave,
    /// Removes a member from the session this client hosts.
    Kick { member: String },
    /// Asks for the server's clock. `t` is this client's own, in milliseconds.
    Ping { t: u64 },
}

/// What the server tells the client.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Reply {
    /// This client is in the session now. A server that knows nothing of `matching` leaves it
    /// out, and every member then plays from `provider`.
    Joined {
        code: String,
        provider: String,
        #[serde(default)]
        matching: bool,
        you: String,
        members: Vec<Member>,
        state: Option<Shared>,
    },
    Members {
        members: Vec<Member>,
    },
    /// What plays in the session now, as member `by` set it in their state `seq`.
    State {
        state: Shared,
        by: String,
        seq: u64,
    },
    Pong {
        t: u64,
        now: u64,
    },
    /// The host ended the session.
    Ended,
    /// The host removed this client from the session.
    Kicked,
    Error {
        reason: Reason,
        #[serde(default)]
        provider: Option<String>,
    },
}

/// Why the server turned a request down.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reason {
    NotFound,
    Provider,
    Full,
    RateLimited,
    Busy,
    /// This address already started as many live sessions as one may.
    TooMany,
    Version,
    Invalid,
    #[serde(other)]
    Unknown,
}

/// A person in a session, as the server lists them.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Member {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub image: Option<String>,
    pub host: bool,
    /// The slug of the provider they listen on, when their app and the server said.
    #[serde(default)]
    pub provider: Option<String>,
}

/// Playback as one member shares it.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Shared {
    /// The track playing, or `None` while the member plays nothing that can be shared, such as a
    /// local file.
    pub track: Option<Carried>,
    #[serde(default)]
    pub upcoming: Vec<Carried>,
    /// Which of `upcoming` were queued by hand, by index. A member or server that knows nothing
    /// of it leaves it out, and every upcoming track is then taken to be the collection's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<usize>,
    pub playing: bool,
    /// Where the track was, in milliseconds, at `at`.
    pub position: u64,
    /// The server's clock in milliseconds when the state reached it.
    #[serde(default)]
    pub at: u64,
}

/// A track as the session carries it: the sharer's own model, and the slug of the provider it
/// is from. A member that names none plays from the session's provider, as every member did
/// before sessions let several providers in.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Carried {
    #[serde(flatten)]
    pub track: Track,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

impl Carried {
    pub fn new(track: Track, provider: &str) -> Self {
        Self {
            track,
            provider: Some(provider.to_owned()),
        }
    }

    /// The slug of the provider the track is from, `session` when the sharer named none.
    pub fn from<'a>(&'a self, session: &'a str) -> &'a str {
        self.provider.as_deref().unwrap_or(session)
    }
}

impl Deref for Carried {
    type Target = Track;

    fn deref(&self) -> &Track {
        &self.track
    }
}

impl Shared {
    /// The shareable upcoming tracks, each with whether it was queued by hand. A file on another
    /// member's disk means nothing here.
    pub fn upcoming_marked(&self) -> Vec<(Track, bool)> {
        self.upcoming
            .iter()
            .enumerate()
            .filter(|(_, carried)| carried.id.as_ref().is_some_and(|id| !id.is_local()))
            .map(|(index, carried)| (carried.track.clone(), self.queued.contains(&index)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use music::{TrackId, TrackMeta};

    use super::*;

    /// The server reads a track's id at the top of its object to keep local files out, and an
    /// older member reads the object as a plain track, so the provider sits beside the fields.
    #[test]
    fn a_carried_track_stays_a_flat_track_object() {
        let track = Track {
            id: Some(TrackId::Provider("4uLU6hMCjMI75M1A2tKUQC".into())),
            name: "Blue Monday".into(),
            duration: Duration::from_millis(447_500),
            meta: TrackMeta {
                isrc: Some("GBAAP0300011".into()),
                ..TrackMeta::default()
            }
            .into(),
            ..Track::default()
        };
        let text = serde_json::to_value(Carried::new(track.clone(), "spotify")).unwrap();
        assert_eq!(text["id"], "4uLU6hMCjMI75M1A2tKUQC");
        assert_eq!(text["provider"], "spotify");
        assert_eq!(text["isrc"], "GBAAP0300011");
        assert_eq!(
            serde_json::from_value::<Track>(text.clone()).unwrap(),
            track
        );
        let read: Carried = serde_json::from_value(text).unwrap();
        assert_eq!(read.from("deezer"), "spotify");
        assert_eq!(read.track, track);
    }
}
