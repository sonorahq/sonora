//! The session as the server last described it, and what this app tells it of the queue here.

use std::time::Duration;

use logic::origin::Provenance;
use logic::queue::Order;
use music::{Track, TrackId, TrackMeta, picture};

use crate::wire::{Capability, Member};

/// How many upcoming tracks are shared. The server keeps no more than this either.
pub(crate) const UPCOMING: usize = 100;
/// How many of the collection's upcoming tracks are shared after the ones queued by hand. The
/// rest follow as playback reaches them, so starting a song from a big library does not hand the
/// session all of it.
const WINDOW: usize = 20;
/// How far playback here may stray from the session's before it is moved back in step.
pub const DRIFT: Duration = Duration::from_millis(250);
/// How far it may stray when the session pauses or resumes, or a track here has just loaded,
/// which is when a seek goes unheard or nearly so.
pub const NUDGE: Duration = Duration::from_millis(80);
/// How near its end the track here may be for the session's move to the next one to wait for
/// it to play out here, rather than cut it short with a load. It is also how long that wait may
/// last.
pub const LATE: Duration = Duration::from_secs(5);

/// How many digits a session code has.
pub const CODE_LENGTH: usize = 6;
/// How often playback here is compared with the session's.
pub const CHECK: Duration = Duration::from_secs(2);
/// How many times a dropped connection is tried again before the session is given up.
pub const RETRIES: u32 = 8;
/// How long the session's song may be looked for here before the listener is told that nothing
/// came of it. A lookup of its own gives up far sooner, so reaching this means no lookup
/// answered at all.
pub const LOOKING: Duration = Duration::from_secs(30);

/// What playback here looked like when it was last shared or brought in step, so a change made
/// here can be told apart from one the session made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub track: Option<TrackId>,
    pub playing: bool,
    /// The shared upcoming tracks, and whether each was queued by hand.
    pub upcoming: Vec<(TrackId, bool)>,
}

/// What playback here is held for, which the controls say while they are off.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// The song is still being looked for on this service, which is worth saying, since a
    /// lookup that answers nothing would otherwise read as a dead button.
    Looking,
    /// Nothing more will come of it here: this service does not have the song, it could not be
    /// looked for, or it would not load. The hold lasts until the session moves on.
    MovingOn,
}

/// The session the listener is in, as the server last described it.
#[derive(Clone, Debug)]
pub struct Room {
    pub code: String,
    /// The slug of the provider the session was started on.
    pub provider: String,
    pub members: Vec<Member>,
    /// What the session asks of every member by now. A member joining on another provider adds
    /// [`Capability::CrossProvider`] to it, and nothing ever takes one away.
    pub needs: Vec<Capability>,
    /// The id the server knows this app by.
    pub you: String,
}

impl Room {
    /// The end of the code, for the log. Two members can still match their logs by it, while whoever
    /// reads one cannot join.
    pub fn tag(&self) -> &str {
        tag(&self.code)
    }

    /// Whether the session's members each play from their own provider, finding the others'
    /// songs on it. Otherwise every member plays from `provider` for now.
    pub fn cross_provider(&self) -> bool {
        self.needs.contains(&Capability::CrossProvider)
    }

    /// Whether someone listening on another service could join as they are. They could once
    /// every app in the session finds the others' songs on its own service, which an app or a
    /// server too old to say does not.
    pub fn takes_any_provider(&self) -> bool {
        self.members
            .iter()
            .all(|member| member.can(Capability::CrossProvider))
    }

    /// Whether this app hosts the session, so leaving it ends it for everyone.
    pub fn hosting(&self) -> bool {
        self.members
            .iter()
            .any(|member| member.host && member.id == self.you)
    }

    pub fn host(&self) -> Option<&Member> {
        self.members.iter().find(|member| member.host)
    }

    pub fn is_you(&self, member: &Member) -> bool {
        member.id == self.you
    }
}

/// The capabilities of `needs` this app knows. The server only lets this app into a session
/// whose needs it listed, so a name left out here is one the server passed on from a client
/// newer than this one, and no rule of this session.
pub fn asked_for(needs: &[String]) -> Vec<Capability> {
    needs
        .iter()
        .filter_map(|name| match Capability::read(name) {
            Some(feature) => Some(feature),
            None => {
                log::warn!(
                    "listening: the session asks for {name}, which this app knows nothing of"
                );
                None
            }
        })
        .collect()
}

/// The last two digits of a session's `code`, all a log may hold of it.
pub fn tag(code: &str) -> &str {
    let start = code
        .char_indices()
        .rev()
        .nth(1)
        .map_or(0, |(start, _)| start);
    &code[start..]
}

/// Whether a track means anything to the other members, which a file on this disk and a station of
/// this network do not.
pub fn shareable(track: &Track) -> bool {
    track.id.as_ref().is_some_and(|id| !id.is_private())
}

/// What the session is told of `track`: the fields that let the other members find and show it,
/// so a field added to `Track` later never reaches the server unseen. The cover goes only when
/// it is public, since a self-hosted server's carries the credentials that fetch it. `public_art`
/// speaks for the account that plays and not for a station, whose logo can be kept on a server.
pub fn outgoing(track: &Track, public_art: bool) -> Track {
    Track {
        id: track.id.clone(),
        name: track.name.clone(),
        playable: track.playable,
        artists: track.artists.clone(),
        artist_refs: track.artist_refs.clone(),
        album: track.album.clone(),
        album_artist: track.album_artist.clone(),
        album_id: track.album_id.clone(),
        cover: track
            .cover
            .clone()
            .filter(|cover| public_art && !(is_station(track) && cover.contains('?')))
            .filter(|cover| picture::accepts(cover)),
        duration: track.duration,
        explicit: track.explicit,
        meta: TrackMeta {
            isrc: track.meta.isrc.clone(),
            ..TrackMeta::default()
        }
        .into(),
        ..Track::default()
    }
}

fn is_station(track: &Track) -> bool {
    track.id.as_ref().is_some_and(TrackId::is_station)
}

/// The upcoming tracks of `queue` a session sees: those queued by hand and the next `WINDOW` of
/// the collection's, no more than `UPCOMING` in all, each with whether it was queued by hand.
pub fn shared_upcoming<O: Provenance>(queue: &Order<O>) -> Vec<(Track, bool)> {
    queue
        .shared_upcoming(WINDOW)
        .take(UPCOMING)
        .map(|(track, queued)| (track.clone(), queued))
        .collect()
}

/// The ids of what [`shared_upcoming`] lists, read from the queue without copying a track. A
/// mark is taken on every position report while in a session, and needs only these.
pub fn upcoming_ids<O: Provenance>(queue: &Order<O>) -> Vec<(TrackId, bool)> {
    queue
        .shared_upcoming(WINDOW)
        .take(UPCOMING)
        .filter_map(|(track, queued)| Some((track.id.clone()?, queued)))
        .collect()
}

/// Which of the upcoming tracks were queued by hand, by index, the way a state carries it.
pub fn marked(queued: Vec<bool>) -> Vec<usize> {
    queued
        .into_iter()
        .enumerate()
        .filter_map(|(index, queued)| queued.then_some(index))
        .collect()
}

/// The ids of `tracks`, and whether each was queued by hand.
pub fn ids(tracks: &[(Track, bool)]) -> Vec<(TrackId, bool)> {
    tracks
        .iter()
        .filter_map(|(track, queued)| Some((track.id.clone()?, *queued)))
        .collect()
}

/// How far two positions lie from each other, whichever is ahead.
pub fn apart(a: Duration, b: Duration) -> Duration {
    a.abs_diff(b)
}
