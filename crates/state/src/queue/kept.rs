//! The queues kept while their owner is not the one listening, so each account comes back to its
//! own.

use logic::queue::{QueueKind, Stub};
use serde::{Deserialize, Serialize};

use super::Resume;
use crate::Origin;

/// How many queues wait beside the live one before the oldest is dropped.
const PARKED: usize = 32;

/// Whose queue it is. What is not known, as while the account is out of reach or in a queue an
/// older version saved, is left out and matches anything.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Owner {
    /// The slug of the account slot, or of the music folders.
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The channel or profile the sign-in acts as.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// The libraries of the server the account is limited to, in ascending order and empty for
    /// all of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub libraries: Option<Vec<i64>>,
}

impl Owner {
    /// Whether both can be the same owner, going by what is known of each.
    pub fn fits(&self, other: &Self) -> bool {
        fn agree<T: PartialEq>(one: &Option<T>, other: &Option<T>) -> bool {
            one.is_none() || other.is_none() || one == other
        }
        self.provider == other.provider
            && agree(&self.account, &other.account)
            && agree(&self.identity, &other.identity)
            && agree(&self.server, &other.server)
            && agree(&self.libraries, &other.libraries)
    }

    /// Fills in what is not known here from what `other` knows.
    fn learn(&mut self, other: &Self) {
        self.account = self.account.take().or_else(|| other.account.clone());
        self.identity = self.identity.take().or_else(|| other.identity.clone());
        self.server = self.server.take().or_else(|| other.server.clone());
        self.libraries = self.libraries.take().or_else(|| other.libraries.clone());
    }
}

/// One saved queue and its owner. It reads the queue an older version saved, and an older version
/// reads it back without the owner.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    owner: Owner,
    #[serde(flatten)]
    resume: Resume,
}

/// Every saved queue. It is stored as the live one alone, and the parked ones are written on their
/// own, since they change only as the owner does.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeptQueues {
    /// The queue in use, or the one the last run ended with until its owner is back.
    live: Option<Kept>,
    /// The queues of the other owners, the last one left first.
    #[serde(skip)]
    parked: Vec<Kept>,
    /// Whether `parked` has changed since it was last written.
    #[serde(skip)]
    moved: bool,
}

impl KeptQueues {
    /// The live queue as it was read from disk, joined by the `parked` ones. Parked queues that do
    /// not read are dropped.
    pub fn joined_by(mut self, parked: Option<&str>) -> Self {
        if let Some(live) = &mut self.live
            && live.owner.provider.is_empty()
        {
            live.owner.provider = live.resume.provider.clone();
        }
        if let Some(parked) = parked {
            self.parked = serde_json::from_str(parked)
                .inspect_err(|error| log::warn!("queue: cannot read the parked queues: {error}"))
                .unwrap_or_default();
        }
        self
    }

    /// The parked queues to write, or nothing while they are as they were last written.
    pub fn unsaved(&mut self) -> Option<serde_json::Result<String>> {
        std::mem::take(&mut self.moved).then(|| serde_json::to_string(&self.parked))
    }

    /// How far into its current song the live queue stopped, in seconds.
    pub fn position(&self) -> Option<f32> {
        self.live.as_ref().map(|live| live.resume.position)
    }

    /// Moves the live queue's position and says whether it was elsewhere.
    pub fn set_position(&mut self, position: f32) -> bool {
        match &mut self.live {
            Some(live) => std::mem::replace(&mut live.resume.position, position) != position,
            None => false,
        }
    }

    /// Makes `resume` the live queue of `owner` and says whether anything changed. A live queue of
    /// someone else is parked, and one `owner` had parked is replaced. An owner known less of now,
    /// as while the account is out of reach, stays the one it was.
    pub fn record(&mut self, mut owner: Owner, resume: Option<Resume>) -> bool {
        match self.live_fits(&owner) {
            true => self.live.iter().for_each(|live| owner.learn(&live.owner)),
            false => self.park(),
        }
        let parked = self.parked.len();
        self.parked.retain(|kept| kept.owner != owner);
        self.moved |= self.parked.len() != parked;

        let next = resume.map(|mut resume| {
            carry(self.live.as_ref().map(|live| &live.resume), &mut resume);
            Kept { owner, resume }
        });
        let changed = self.live != next;
        self.live = next;
        changed || self.moved
    }

    /// Sets the live queue aside for its owner to come back to.
    pub fn park(&mut self) {
        let Some(live) = self.live.take() else {
            return;
        };
        self.parked.retain(|kept| kept.owner != live.owner);
        self.parked.insert(0, live);
        self.parked.truncate(PARKED);
        self.moved = true;
    }

    /// Whether the live queue can be that of `owner`. It can while there is none.
    pub fn live_fits(&self, owner: &Owner) -> bool {
        self.live.as_ref().is_none_or(|live| live.owner.fits(owner))
    }

    /// The live queue and then the parked ones.
    fn all(&self) -> impl Iterator<Item = &Kept> {
        self.live.iter().chain(&self.parked)
    }

    /// Where among [`Self::all`] the queue of `owner` is, the best known match first.
    fn find(&self, owner: &Owner) -> Option<usize> {
        self.all()
            .position(|kept| kept.owner == *owner)
            .or_else(|| self.all().position(|kept| kept.owner.fits(owner)))
    }

    /// The queue saved for `owner`.
    pub fn of(&self, owner: &Owner) -> Option<&Resume> {
        let at = self.find(owner)?;
        self.all().nth(at).map(|kept| &kept.resume)
    }

    /// Makes the queue [`Self::of`] finds for `owner` the live one, parking what was live.
    pub fn take(&mut self, owner: &Owner) {
        let live = usize::from(self.live.is_some());
        let parked = match self.find(owner) {
            Some(at) if at < live => return,
            Some(at) => Some(self.parked.remove(at - live)),
            None => None,
        };
        self.park();
        self.moved |= parked.is_some();
        self.live = parked;
    }

    /// Drops every queue of the account slot `slug`, whoever was signed in to it.
    pub fn forget(&mut self, slug: &str) {
        self.live.take_if(|live| live.owner.provider == slug);
        self.parked.retain(|kept| kept.owner.provider != slug);
        self.moved = true;
    }
}

/// Carries the position over from the previous record while the same track is current on the
/// same provider.
fn carry(previous: Option<&Resume>, next: &mut Resume) {
    let playing = |resume: &Resume| resume.current.as_ref().map(|stub| stub.id.clone());
    let same = previous.filter(|old| old.provider == next.provider);
    next.position = same
        .filter(|old| playing(old) == playing(next))
        .map_or(0., |old| old.position);
}

/// Has `playing`, a song that sounds on as `saved` comes back, play on in it. A queue that reaches
/// the song through songs of this computer alone goes on from there, since those may have played
/// meanwhile, and any other one follows the song from where it stopped. Nothing comes back while
/// one of the two is a radio station, since a station has a queue to itself.
pub fn board(mut saved: Resume, mut playing: Stub, origin: Option<Origin>) -> Option<Resume> {
    if saved
        .current
        .as_ref()
        .is_some_and(|stub| stub.id == playing.id)
    {
        return Some(saved);
    }
    let ahead = saved.upcoming.iter().position(|stub| stub.id == playing.id);
    if let Some(at) = ahead.filter(|at| {
        let mut passed = saved.current.iter().chain(&saved.upcoming[..*at]);
        passed.all(|stub| stub.id.plays_locally())
    }) {
        let rest = saved.upcoming.split_off(at + 1);
        let current = saved.upcoming.pop();
        saved.past.extend(saved.current.take());
        saved.past.append(&mut saved.upcoming);
        saved.current = current;
        saved.upcoming = rest;
        return Some(saved);
    }

    let live = |stub: &Stub| stub.id.station().is_some();
    let mut kept = saved
        .past
        .iter()
        .chain(&saved.current)
        .chain(&saved.upcoming);
    if live(&playing) || kept.any(live) {
        return None;
    }
    playing.kind = QueueKind::Queued;
    playing.replay = false;
    playing.spot = None;
    playing.from = origin.map(|origin| {
        saved.origins.push(origin);
        saved.origins.len() - 1
    });
    if let Some(next) = saved.current.replace(playing) {
        saved.upcoming.insert(0, next);
    }
    Some(saved)
}

#[cfg(test)]
mod tests {
    use music::TrackId;

    use super::*;

    fn owner(provider: &str, account: &str, libraries: &[i64]) -> Owner {
        Owner {
            provider: provider.to_owned(),
            account: Some(account.to_owned()),
            libraries: Some(libraries.to_vec()),
            ..Owner::default()
        }
    }

    fn stub(id: &str) -> Stub {
        Stub {
            id: id.into(),
            ..Stub::default()
        }
    }

    fn resume(provider: &str, playing: &str, position: f32) -> Resume {
        Resume {
            provider: provider.to_owned(),
            position,
            current: Some(stub(playing)),
            ..Resume::default()
        }
    }

    fn found(queues: &KeptQueues, owner: &Owner) -> Option<(String, f32)> {
        let resume = queues.of(owner)?;
        Some((resume.current.as_ref()?.id.to_string(), resume.position))
    }

    /// Writes the queues and reads them back, as a relaunch does.
    fn relaunched(mut queues: KeptQueues) -> KeptQueues {
        let live = serde_json::to_string(&queues).unwrap();
        let parked = queues.unsaved().unwrap().unwrap();
        serde_json::from_str::<KeptQueues>(&live)
            .unwrap()
            .joined_by(Some(&parked))
    }

    #[test]
    fn every_account_and_library_comes_back_to_its_own_queue() {
        let owners = [
            owner("tidal", "ann", &[]),
            owner("subsonic", "ann", &[]),
            owner("subsonic", "ann", &[1]),
            owner("subsonic", "bob", &[1]),
        ];
        let mut queues = KeptQueues::default();
        for (index, owner) in owners.iter().enumerate() {
            queues.take(owner);
            queues.record(
                owner.clone(),
                Some(resume(&owner.provider, &index.to_string(), 0.)),
            );
            queues.set_position(index as f32 + 10.);
        }

        let mut queues = relaunched(queues);
        for (index, owner) in owners.iter().enumerate() {
            queues.take(owner);
            let expected = Some((index.to_string(), index as f32 + 10.));
            assert_eq!(found(&queues, owner), expected);
            assert_eq!(queues.position(), Some(index as f32 + 10.));
        }
    }

    #[test]
    fn a_queue_from_an_older_version_goes_to_its_provider() {
        let old = r#"{"provider":"tidal","position":42.5,"current":{"id":"a","name":"A"}}"#;
        let queues = serde_json::from_str::<KeptQueues>(old)
            .unwrap()
            .joined_by(None);

        let expected = Some(("a".to_owned(), 42.5));
        assert_eq!(found(&queues, &owner("tidal", "ann", &[])), expected);
        assert_eq!(found(&queues, &owner("subsonic", "ann", &[])), None);
    }

    #[test]
    fn an_older_version_reads_the_live_queue() {
        let mut queues = KeptQueues::default();
        queues.record(owner("tidal", "ann", &[]), Some(resume("tidal", "a", 0.)));
        queues.set_position(42.5);

        let read: Resume = serde_json::from_str(&serde_json::to_string(&queues).unwrap()).unwrap();
        assert_eq!(read, resume("tidal", "a", 42.5));
    }

    #[test]
    fn signing_out_forgets_every_queue_of_the_slot() {
        let (ann, bob) = (owner("tidal", "ann", &[]), owner("tidal", "bob", &[]));
        let other = owner("deezer", "ann", &[]);
        let mut queues = KeptQueues::default();
        for owner in [&ann, &other, &bob] {
            queues.record(owner.clone(), Some(resume(&owner.provider, "a", 0.)));
        }

        queues.forget("tidal");
        assert_eq!(found(&queues, &ann), None);
        assert_eq!(found(&queues, &bob), None);
        assert!(found(&queues, &other).is_some());
    }

    #[test]
    fn the_saved_position_follows_the_same_track() {
        let ann = owner("tidal", "ann", &[]);
        let mut queues = KeptQueues::default();
        queues.record(ann.clone(), Some(resume("tidal", "a", 7.)));
        assert_eq!(queues.position(), Some(0.));

        queues.set_position(42.);
        queues.record(ann.clone(), Some(resume("tidal", "a", 0.)));
        assert_eq!(queues.position(), Some(42.));

        queues.record(ann, Some(resume("tidal", "b", 0.)));
        assert_eq!(queues.position(), Some(0.));
    }

    #[test]
    fn another_provider_never_inherits_a_position() {
        let mut queues = KeptQueues::default();
        queues.record(owner("tidal", "ann", &[]), Some(resume("tidal", "a", 0.)));
        queues.set_position(42.);
        queues.record(owner("deezer", "ann", &[]), Some(resume("deezer", "a", 0.)));
        assert_eq!(queues.position(), Some(0.));
    }

    fn ids(resume: &Resume) -> Vec<String> {
        resume
            .past
            .iter()
            .chain(&resume.current)
            .chain(&resume.upcoming)
            .map(|stub| stub.id.to_string())
            .collect()
    }

    #[test]
    fn a_playing_song_goes_on_in_the_queue_it_was_left_in() {
        let saved = Resume {
            upcoming: ["local:b", "local:c", "d"].map(stub).to_vec(),
            ..resume("tidal", "local:a", 0.)
        };

        let held = board(saved, stub("local:c"), None).unwrap();
        assert_eq!(ids(&held), ["local:a", "local:b", "local:c", "d"]);
        assert_eq!(held.current.unwrap().id, TrackId::from("local:c"));
    }

    #[test]
    fn a_playing_song_never_moves_another_queue_on() {
        let saved = Resume {
            upcoming: ["b", "local:c"].map(stub).to_vec(),
            ..resume("tidal", "a", 0.)
        };

        for playing in ["local:x", "local:c"] {
            let held = board(saved.clone(), stub(playing), None).unwrap();
            assert_eq!(ids(&held), [playing, "a", "b", "local:c"]);
            assert_eq!(held.current.unwrap().id, TrackId::from(playing));
        }
    }

    #[test]
    fn a_playing_station_never_joins_another_queue() {
        let station = |address: &str| Stub {
            id: TrackId::Station(address.into()),
            ..Stub::default()
        };
        let playing = station("https://radio.example/live");
        let tuned = Resume {
            current: Some(station("https://radio.example/other")),
            ..Resume::default()
        };
        for saved in [resume("tidal", "a", 0.), tuned] {
            assert_eq!(board(saved, playing.clone(), None), None);
        }
    }

    #[test]
    fn a_queue_changed_offline_stays_with_its_account() {
        let (ann, bob) = (owner("tidal", "ann", &[]), owner("tidal", "bob", &[]));
        let offline = Owner {
            provider: "tidal".to_owned(),
            ..Owner::default()
        };
        let mut queues = KeptQueues::default();
        queues.record(ann.clone(), Some(resume("tidal", "a", 0.)));
        queues.record(offline, Some(resume("tidal", "b", 0.)));

        assert!(!queues.live_fits(&bob));
        assert_eq!(found(&queues, &bob), None);
        assert_eq!(found(&queues, &ann), Some(("b".to_owned(), 0.)));
    }
}
