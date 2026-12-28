//! The messages traded with the Sonora Session server, one JSON object per WebSocket text frame.
//! The server keeps the same types in its own repository, so a field added on either side has to
//! be optional until both know it.

use std::collections::HashSet;
use std::ops::Deref;

use music::{LONGEST_TRACK, Track, fitted, picture, stations};
use serde::{Deserialize, Serialize};

use crate::room::{UPCOMING, marked, shareable};

/// The protocol this client speaks.
pub const VERSION: u32 = 1;

/// What a Session may ask of every app in it: a rule all of them have to follow for the session
/// to work at all, rather than something one app can simply go without. It is the app's own
/// doing, not the provider's, so it is nothing like [`music::features`]. The names are what
/// travels on the wire, and the server matches them without reading them, so a new one needs no
/// server of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    /// The app finds a song shared from another service on the one signed in here, so the
    /// members of a session need not listen on the same service.
    CrossProvider,
}

impl Capability {
    /// Everything this app can do, as the server is told.
    pub fn supported() -> Vec<String> {
        [Self::CrossProvider]
            .iter()
            .map(|capability| capability.as_str().to_owned())
            .collect()
    }

    /// The name the wire goes by.
    fn as_str(self) -> &'static str {
        match self {
            Self::CrossProvider => "cross-provider",
        }
    }

    /// The capability `name` spells, or `None` for one this app knows nothing of. The server
    /// only admits an app that listed everything the session asks, so a session this app is in
    /// never asks for one.
    pub fn read(name: &str) -> Option<Self> {
        [Self::CrossProvider]
            .into_iter()
            .find(|capability| capability.as_str() == name)
    }
}

/// What the client asks of the server.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Opens a session on `provider` with this client as its host. `features` is what this app
    /// can do, which is what the session may come to ask of everyone in it.
    Create {
        version: u32,
        name: String,
        image: Option<String>,
        provider: String,
        features: Vec<String>,
    },
    /// Joins the session `code` names. This client keeps the provider it listens on where every
    /// member can find the others' songs, else it joins on the session's own, which has to be
    /// among `providers`.
    Join {
        version: u32,
        code: String,
        name: String,
        image: Option<String>,
        providers: Vec<String>,
        /// The provider this client listens on, which the others see beside its face.
        provider: Option<String>,
        features: Vec<String>,
    },
    /// What plays here now. `seq` counts this client's own states, which the server echoes.
    State { state: Box<Shared>, seq: u64 },
    /// This client listens on `provider` now, after a switch in a session that spans several.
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
pub enum Reply {
    /// This client is in the session now. `needs` is what the session asks of every member. A
    /// server that knows nothing of it leaves it out, and every member then plays from
    /// `provider`.
    Joined {
        code: String,
        provider: String,
        #[serde(default)]
        needs: Vec<String>,
        you: String,
        members: Vec<Member>,
        state: Option<Shared>,
    },
    /// Who is in the session, and what it asks of them, since a member joining on another
    /// provider adds to it.
    Members {
        members: Vec<Member>,
        #[serde(default)]
        needs: Vec<String>,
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

impl Reply {
    /// The reply without what this app must not open. Another member or the server picks the
    /// pictures and the tracks, which could point at a file here or at this listener's own network.
    pub fn vetted(mut self) -> Self {
        if let Self::Error {
            provider: Some(provider),
            ..
        } = &mut self
        {
            fitted::name(provider);
        }
        let (members, state) = match &mut self {
            Self::Joined { members, state, .. } => (Some(members), state.as_mut()),
            Self::Members { members, .. } => (Some(members), None),
            Self::State { state, .. } => (None, Some(state)),
            _ => (None, None),
        };
        for member in members.into_iter().flatten() {
            fitted::name(&mut member.name);
            member.image.take_if(|image| !picture::accepts(image));
            member
                .image
                .as_deref()
                .into_iter()
                .for_each(picture::distrust);
        }
        let Some(state) = state else {
            return self;
        };
        state.keep_open();
        let reach = u64::try_from(LONGEST_TRACK.as_millis()).unwrap_or(u64::MAX);
        state.position = state.position.min(reach);
        for Carried { track, .. } in state.track.iter_mut().chain(&mut state.upcoming) {
            track.cover.take_if(|cover| !picture::accepts(cover));
            track
                .cover
                .as_deref()
                .into_iter()
                .for_each(picture::distrust);
            track.duration = music::length(track.duration);
            // no app shares who added a track, and it would carry one more picture
            track.meta.edit(|meta| meta.added_by = None);
            *track = std::mem::take(track).fitted();
        }
        self
    }
}

/// Why the server turned a request down.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    NotFound,
    Provider,
    Full,
    RateLimited,
    Busy,
    /// This address already started as many live sessions as one may.
    TooMany,
    Version,
    /// The session asks something of its members this app did not list among its features.
    Unsupported,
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
    /// What their app can do, which an older app or server leaves out. The names are read by
    /// [`Capability`], the one thing that knows what they mean.
    #[serde(default)]
    features: Vec<String>,
}

impl Member {
    /// Whether their app can do `capability`.
    pub fn can(&self, capability: Capability) -> bool {
        self.features
            .iter()
            .any(|listed| Capability::read(listed) == Some(capability))
    }
}

/// Playback as one member shares it.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Shared {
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
pub struct Carried {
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
    /// Drops the local files, the stations on a private network and what lies past
    /// [`UPCOMING`], the marks of the songs queued
    /// by hand following their tracks. The stations left are noted as shared.
    fn keep_open(&mut self) {
        self.track.take_if(|track| !shareable(track));
        self.upcoming.truncate(UPCOMING);
        let queued: HashSet<usize> = self.queued.drain(..).collect();
        let (upcoming, marks): (Vec<_>, Vec<_>) = std::mem::take(&mut self.upcoming)
            .into_iter()
            .enumerate()
            .filter(|(_, track)| shareable(track))
            .map(|(index, track)| (track, queued.contains(&index)))
            .unzip();
        self.upcoming = upcoming;
        self.queued = marked(marks);
        self.track
            .iter()
            .chain(&self.upcoming)
            .filter_map(|track| track.id.as_ref()?.station())
            .for_each(stations::note_shared);
    }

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

    /// The server passes a track on unread, so what another member put there is checked here.
    #[test]
    fn pictures_that_must_not_load_are_dropped_from_a_reply() {
        let reply = |cover: &str| {
            let track = serde_json::json!({
                "id": "1", "name": "Blue Monday", "cover": cover,
                "added_by": { "id": "x", "name": "x", "avatar": cover },
            });
            let text = serde_json::json!({
                "type": "joined", "code": "ABC", "provider": "spotify", "you": "1",
                "members": [{ "id": "1", "name": "Ada", "image": cover, "host": true }],
                "state": { "track": track, "upcoming": [track], "playing": true, "position": 0 },
            });
            let reply = serde_json::from_value::<Reply>(text).unwrap().vetted();
            let Reply::Joined { members, state, .. } = reply else {
                panic!("not a joined reply");
            };
            let state = state.unwrap();
            let tracks = state.track.iter().chain(&state.upcoming);
            assert!(tracks.clone().all(|track| track.meta.added_by.is_none()));
            let mut pictures = vec![members[0].image.clone()];
            pictures.extend(tracks.map(|track| track.cover.as_deref().map(str::to_owned)));
            pictures
        };
        let open = "https://i.scdn.co/image/1";
        assert_eq!(reply(open), vec![Some(open.to_owned()); 3]);
        for shut in [
            "http://192.168.1.1/",
            r"file://\\203.0.113.7\share\cover.png",
        ] {
            assert_eq!(reply(shut), vec![None; 3], "{shut}");
        }
    }

    /// The server is not trusted to keep files and private stations out, so they are dropped here.
    #[test]
    fn tracks_that_must_not_open_are_dropped_from_a_reply() {
        let track = |id: &str| serde_json::json!({ "id": id, "name": id });
        let reply = |playing: &str| {
            let text = serde_json::json!({
                "type": "state", "by": "1", "seq": 1,
                "state": {
                    "track": track(playing),
                    "upcoming": [
                        track("station:http://192.168.1.1/"),
                        track("a"),
                        track(r"local:\\203.0.113.7\share\a.mp3"),
                        track("station:http://ice1.somafm.com/live"),
                    ],
                    "queued": [0, 3], "playing": true, "position": 0,
                },
            });
            match serde_json::from_value::<Reply>(text).unwrap().vetted() {
                Reply::State { state, .. } => state,
                _ => panic!("not a state"),
            }
        };
        for shut in ["station:http://localhost:631/", "local:/etc/passwd"] {
            assert!(reply(shut).track.is_none(), "{shut}");
        }
        let state = reply("station:http://ice1.somafm.com/live");
        assert!(state.track.is_some());
        let names: Vec<_> = state
            .upcoming
            .iter()
            .map(|track| track.name.as_str())
            .collect();
        assert_eq!(names, ["a", "station:http://ice1.somafm.com/live"]);
        assert_eq!(state.queued, [1]);
    }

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
