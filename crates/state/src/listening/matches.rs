//! The songs a session shares from another provider than the one signed in here, as found on
//! this one. Each member plays the session on its own provider, finds every other member's
//! tracks there, and hands the session back the track it was shared as, so a member of the
//! first provider never hears its own song return as another release.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::future::join_all;
use logic::matching::{self, Here, Hit};
use music::features::IsrcLookup;
use music::{MusicApi, SongRef, Track, TrackId};

use super::wire::{Carried, Shared};

/// How many songs one lookup looks for before what it found is applied, so the track playing
/// does not wait for the whole queue.
const BATCH: usize = 4;
/// How long one song may be looked for before the lookup counts as failed, so a provider that
/// never answers does not leave the listener waiting on it.
const TIMEOUT: Duration = Duration::from_secs(10);
/// How long a failed lookup waits before it goes out again, by how many times it has failed. A
/// song whose lookups all failed counts as one this provider does not have.
const BACKOFF: &[Duration] = &[
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(20),
];

/// A track of another provider, as the session names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Foreign {
    provider: String,
    id: TrackId,
}

/// A song to look for here, and the track the session carries it as.
pub(super) struct Wanted {
    foreign: Foreign,
    carried: Carried,
}

/// What the session plays, as far as it can play here.
pub(super) enum Localised {
    /// Every track is this provider's, and the upcoming ones not found here are left out.
    Ready(Shared),
    /// The track playing is still being looked for, and goes as the session shares it.
    Pending(Track),
    /// Nothing here is the song playing in the session.
    Missing(Track),
    /// The song could not be looked for at all, so whether this provider has it is unknown.
    Unchecked(Track),
}

/// What looking for one song came back with. A lookup that failed is told apart from a song
/// this provider does not have, since it is still there to be found once the provider answers.
pub(super) enum Found {
    /// The song as it plays here, with what vouches for the match, boxed to keep the outcome of
    /// a lookup small.
    Here(Box<Hit>),
    /// Nothing on this provider is the song.
    Missing,
    /// The lookup itself failed, or took too long.
    Failed,
}

/// What every foreign track of the session was found as here.
#[derive(Default)]
pub(super) struct Matches {
    /// `None` marks a song looked for and not found, so it is not looked for again.
    found: HashMap<Foreign, Option<Track>>,
    /// The session's copy of each track found here, by its id here.
    shared_as: HashMap<TrackId, Carried>,
    /// How many times a song's lookup failed, and when the next one may go out.
    failed: HashMap<Foreign, (usize, Instant)>,
    /// The songs given up on after every lookup for them failed, which the listener hears as
    /// something else than a song this provider does not have.
    gave_up: HashSet<Foreign>,
}

impl Wanted {
    /// The song the session shares, as the member that shared it named it.
    pub fn song(&self) -> &Track {
        &self.carried.track
    }
}

impl Matches {
    pub fn clear(&mut self) {
        self.found.clear();
        self.shared_as.clear();
        self.failed.clear();
        self.gave_up.clear();
    }

    /// The foreign tracks of `state` not looked for yet, the one playing first, no more than
    /// `BATCH`. `session` is the session's provider and `here` the one signed in here.
    pub fn wanted(&self, state: &Shared, session: &str, here: &str) -> Vec<Wanted> {
        let mut seen = HashSet::new();
        state
            .track
            .iter()
            .chain(&state.upcoming)
            .filter_map(|carried| {
                let foreign = foreign(carried, session, here)?;
                let left = !self.found.contains_key(&foreign) && self.due(&foreign);
                (left && seen.insert(foreign.clone())).then(|| Wanted {
                    foreign,
                    carried: carried.clone(),
                })
            })
            .take(BATCH)
            .collect()
    }

    /// Keeps what looking for `wanted` came back with. A failed lookup is kept for later,
    /// until it has failed as often as `BACKOFF` allows.
    pub fn record(&mut self, wanted: Wanted, found: Found) {
        let track = match found {
            Found::Here(hit) => Some(hit.track),
            Found::Missing => None,
            Found::Failed => {
                let tries = self.tries(&wanted.foreign) + 1;
                match BACKOFF.get(tries - 1) {
                    Some(wait) => {
                        let next = Instant::now() + *wait;
                        self.failed.insert(wanted.foreign, (tries, next));
                        return;
                    }
                    // a provider that keeps failing is taken to be one without the song,
                    // rather than hold the session's queue up for the rest of the session
                    None => {
                        self.gave_up.insert(wanted.foreign.clone());
                        None
                    }
                }
            }
        };
        self.failed.remove(&wanted.foreign);
        if let Some(id) = track.as_ref().and_then(|track| track.id.clone()) {
            self.shared_as.insert(id, wanted.carried);
        }
        self.found.insert(wanted.foreign, track);
    }

    /// Whether a song whose lookup failed may be looked for again by now.
    fn due(&self, foreign: &Foreign) -> bool {
        self.failed
            .get(foreign)
            .is_none_or(|(_, next)| *next <= Instant::now())
    }

    /// Whether the song was given up on because its lookups kept failing, rather than answered
    /// for by the provider.
    fn unchecked(&self, carried: &Carried, session: &str, here: &str) -> bool {
        foreign(carried, session, here).is_some_and(|foreign| self.gave_up.contains(&foreign))
    }

    /// How many times looking for `foreign` failed in a row.
    fn tries(&self, foreign: &Foreign) -> usize {
        self.failed.get(foreign).map_or(0, |(tries, _)| *tries)
    }

    /// `state` with this provider's track in place of every foreign one.
    pub fn localise(&self, state: &Shared, session: &str, here: &str) -> Localised {
        let track = match &state.track {
            Some(carried) => match self.here(carried, session, here) {
                Some(Some(track)) => Some(track),
                Some(None) => {
                    return match self.unchecked(carried, session, here) {
                        true => Localised::Unchecked(carried.track.clone()),
                        false => Localised::Missing(carried.track.clone()),
                    };
                }
                None => return Localised::Pending(carried.track.clone()),
            },
            None => None,
        };
        let (upcoming, queued): (Vec<_>, Vec<_>) = state
            .upcoming
            .iter()
            .enumerate()
            .filter_map(|(index, carried)| {
                let track = self.here(carried, session, here)??;
                Some((track, state.queued.contains(&index)))
            })
            .unzip();
        Localised::Ready(Shared {
            track,
            upcoming,
            queued: queued
                .into_iter()
                .enumerate()
                .filter_map(|(index, queued)| queued.then_some(index))
                .collect(),
            ..state.clone()
        })
    }

    /// The id here of the session's `carried`, once it is known.
    pub fn here_id(&self, carried: &Carried, session: &str, here: &str) -> Option<TrackId> {
        self.here(carried, session, here)??.id.clone()
    }

    /// The track the session carries a track found here as, so it goes back unchanged.
    pub fn shared_as(&self, id: &TrackId) -> Option<&Carried> {
        self.shared_as.get(id)
    }

    /// A reader that gives each track playing or queued here the session's own copy of it,
    /// pairing them in order with `shared`. Two session tracks that were found here as the
    /// same song, as an original and its remaster can be, each go back as themselves rather
    /// than both as whichever was found last.
    pub fn pairing<'a>(
        &'a self,
        shared: Option<&'a Shared>,
        session: &str,
        here: &str,
    ) -> Pairing<'a> {
        Pairing {
            matches: self,
            session: shared
                .into_iter()
                .flat_map(|state| state.track.iter().chain(&state.upcoming))
                .map(|carried| (self.here_id(carried, session, here), carried, false))
                .collect(),
        }
    }

    /// The upcoming tracks to share, given the ones in the queue here. While the queue here
    /// opens with the session's upcoming tracks this provider has, in the same order and marks,
    /// the session keeps the ones not found here as well, so a member who lacks a song does not
    /// take it from everyone else's queue, and whatever plays on here follows them. A queue
    /// changed here goes as it is.
    pub fn keep_unfound(
        &self,
        sent: Vec<(Carried, bool)>,
        shared: &Shared,
        session: &str,
        here: &str,
    ) -> Vec<(Carried, bool)> {
        match self.tail(&sent, shared, session, here) {
            Some(tail) => listed(shared).chain(tail).collect(),
            None => sent,
        }
    }

    /// The session's own upcoming tracks with whatever plays on here after them, for the host
    /// moving the session on. The session's queue stands, since it holds the songs this
    /// provider does not have, and a queue changed here adds nothing to it.
    pub fn with_tail(
        &self,
        sent: &[(Carried, bool)],
        shared: &Shared,
        session: &str,
        here: &str,
    ) -> Vec<(Carried, bool)> {
        let tail = self.tail(sent, shared, session, here).unwrap_or_default();
        listed(shared).chain(tail).collect()
    }

    /// The tracks of `sent` that play on after the session's upcoming ones, as the collection
    /// here reaches past what the session knows of it. `None` when `sent` no longer opens with
    /// the session's upcoming songs this provider has, which means the queue here was changed.
    fn tail(
        &self,
        sent: &[(Carried, bool)],
        shared: &Shared,
        session: &str,
        here: &str,
    ) -> Option<Vec<(Carried, bool)>> {
        let key = |carried: &Carried, queued: bool| {
            (carried.from(session).to_owned(), carried.id.clone(), queued)
        };
        let playable: Vec<_> = shared
            .upcoming
            .iter()
            .enumerate()
            .filter(|(_, carried)| matches!(self.here(carried, session, here), Some(Some(_))))
            .map(|(index, carried)| key(carried, shared.queued.contains(&index)))
            .collect();
        let follows = sent
            .iter()
            .map(|(carried, queued)| key(carried, *queued))
            .take(playable.len())
            .eq(playable.iter().cloned());
        follows.then(|| sent[playable.len()..].to_vec())
    }

    /// What `carried` plays as here: `Some(None)` when it was not found, and `None` while it is
    /// being looked for. A track of this provider plays as itself.
    fn here(&self, carried: &Carried, session: &str, here: &str) -> Option<Option<Carried>> {
        match foreign(carried, session, here) {
            Some(foreign) => Some(
                self.found
                    .get(&foreign)?
                    .clone()
                    .map(|track| Carried::new(track, here)),
            ),
            None => Some(Some(carried.clone())),
        }
    }
}

/// The session's own copy of each track playing or queued here, handed out in play order.
pub(super) struct Pairing<'a> {
    matches: &'a Matches,
    /// Every track of the session's state, with the id it goes under here and whether it has
    /// been handed out already.
    session: Vec<(Option<TrackId>, &'a Carried, bool)>,
}

impl Pairing<'_> {
    /// The session's copy of the track `id` here: the first one of its state not handed out
    /// yet that was found as this track, else whatever this track was last found as.
    pub fn take(&mut self, id: &TrackId) -> Option<Carried> {
        let next = self
            .session
            .iter_mut()
            .find(|(found, _, taken)| !*taken && found.as_ref() == Some(id));
        match next {
            Some((_, carried, taken)) => {
                *taken = true;
                Some((*carried).clone())
            }
            None => self.matches.shared_as(id).cloned(),
        }
    }
}

/// Looks for every song of `wanted` on the provider `here` signed in here, at once. A song that
/// cannot be looked for at all counts as one this provider does not have, while a lookup that
/// failed or ran past `TIMEOUT` is one to try again.
pub(super) async fn find(
    wanted: Vec<Wanted>,
    here: &'static str,
    api: Arc<dyn MusicApi>,
    isrc: Option<Arc<dyn IsrcLookup>>,
) -> Vec<(Wanted, Found)> {
    let place = Here {
        provider: music::credentials::kind(here),
        api: api.as_ref(),
        isrc: isrc.as_deref(),
    };
    let found = join_all(wanted.iter().map(|wanted| async {
        // no origin: another account of the same provider keeps its ids apart from this one's
        let Some(song) = SongRef::of(&wanted.carried) else {
            return Found::Missing;
        };
        match tokio::time::timeout(TIMEOUT, matching::find(&song, place)).await {
            Ok(Ok(Some(hit))) => Found::Here(Box::new(hit)),
            Ok(Ok(None)) => Found::Missing,
            Ok(Err(error)) => {
                log::warn!("listening: cannot look for {}: {error:#}", song.title);
                Found::Failed
            }
            Err(_) => {
                log::warn!("listening: looking for {} took too long", song.title);
                Found::Failed
            }
        }
    }))
    .await;
    wanted.into_iter().zip(found).collect()
}

/// The session's upcoming tracks as it carries them, each with whether it was queued by hand.
fn listed(shared: &Shared) -> impl Iterator<Item = (Carried, bool)> + '_ {
    shared
        .upcoming
        .iter()
        .enumerate()
        .map(|(index, carried)| (carried.clone(), shared.queued.contains(&index)))
}

/// The foreign track `carried` names, or `None` for a track of this provider, a file or a
/// station.
fn foreign(carried: &Carried, session: &str, here: &str) -> Option<Foreign> {
    let provider = carried.from(session);
    let id = carried.id.clone()?;
    (provider != here && !id.plays_locally()).then(|| Foreign {
        provider: provider.to_owned(),
        id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track {
            id: Some(TrackId::Provider(id.into())),
            name: id.into(),
            playable: true,
            ..Track::default()
        }
    }

    fn carried(id: &str, provider: &str) -> Carried {
        Carried::new(track(id), provider)
    }

    fn state(track: Carried, upcoming: Vec<Carried>, queued: Vec<usize>) -> Shared {
        Shared {
            track: Some(track),
            upcoming,
            queued,
            playing: true,
            position: 0,
            at: 0,
        }
    }

    fn ids(state: &Shared) -> Vec<String> {
        state
            .upcoming
            .iter()
            .map(|carried| carried.name.clone())
            .collect()
    }

    /// Matches where a Spotify session's songs `a`, `b` and `c` were looked for on Deezer, and
    /// `b` was not found.
    /// A lookup that found `name` here, however it was matched.
    fn hit(name: &str) -> Found {
        Found::Here(Box::new(Hit {
            track: track(name),
            proof: matching::Proof::Isrc,
            drift: None,
            score: None,
        }))
    }

    fn found_but_b() -> (Matches, Shared) {
        let shared = state(
            carried("a", "spotify"),
            vec![carried("b", "spotify"), carried("c", "spotify")],
            vec![1],
        );
        let mut matches = Matches::default();
        for wanted in matches.wanted(&shared, "spotify", "deezer") {
            let found = match wanted.carried.name.as_str() {
                "b" => Found::Missing,
                name => hit(&format!("{name}-dz")),
            };
            matches.record(wanted, found);
        }
        (matches, shared)
    }

    #[test]
    fn the_playing_song_waits_for_its_lookup() {
        let shared = state(carried("a", "spotify"), vec![], vec![]);
        let matches = Matches::default();
        assert!(matches!(
            matches.localise(&shared, "spotify", "deezer"),
            Localised::Pending(track) if track.name == "a"
        ));
        // a member that names no provider plays from the session's, which is this one
        let old = Shared {
            track: Some(Carried {
                provider: None,
                ..carried("a", "spotify")
            }),
            ..shared
        };
        assert!(matches!(
            matches.localise(&old, "deezer", "deezer"),
            Localised::Ready(_)
        ));
    }

    #[test]
    fn a_song_not_found_leaves_the_queue_and_its_mark_follows_the_rest() {
        let (matches, shared) = found_but_b();
        let Localised::Ready(local) = matches.localise(&shared, "spotify", "deezer") else {
            panic!("every song was looked for");
        };
        assert_eq!(local.track.as_ref().unwrap().name, "a-dz");
        assert_eq!(ids(&local), ["c-dz"]);
        assert_eq!(local.queued, [0]);
    }

    #[test]
    fn a_playing_song_not_found_is_missing() {
        let (matches, shared) = found_but_b();
        let stuck = Shared {
            track: Some(carried("b", "spotify")),
            ..shared
        };
        assert!(matches!(
            matches.localise(&stuck, "spotify", "deezer"),
            Localised::Missing(track) if track.name == "b"
        ));
    }

    #[test]
    fn an_untouched_queue_goes_back_with_the_songs_missing_here() {
        let (matches, shared) = found_but_b();
        let c = TrackId::Provider("c-dz".into());
        let sent = vec![(matches.shared_as(&c).unwrap().clone(), true)];
        let kept = matches.keep_unfound(sent, &shared, "spotify", "deezer");
        let names: Vec<_> = kept.iter().map(|(c, q)| (c.name.as_str(), *q)).collect();
        assert_eq!(names, [("b", false), ("c", true)]);
    }

    #[test]
    fn a_queue_changed_here_goes_as_it_is() {
        let (matches, shared) = found_but_b();
        let sent = vec![(carried("d", "deezer"), true)];
        let kept = matches.keep_unfound(sent, &shared, "spotify", "deezer");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0.from("spotify"), "deezer");
    }

    /// The collection here plays on past what the session knows of it, and those songs follow
    /// the session's own, so the session's queue never runs dry while one plays here.
    #[test]
    fn the_songs_after_the_session_s_queue_follow_it() {
        let (matches, shared) = found_but_b();
        let c = TrackId::Provider("c-dz".into());
        let sent = vec![
            (matches.shared_as(&c).unwrap().clone(), true),
            (carried("e-dz", "deezer"), false),
        ];
        let kept = matches.keep_unfound(sent, &shared, "spotify", "deezer");
        let names: Vec<_> = kept.iter().map(|(c, q)| (c.name.as_str(), *q)).collect();
        assert_eq!(names, [("b", false), ("c", true), ("e-dz", false)]);
    }

    /// A failed lookup is not an answer about the song, so it goes out again rather than leave
    /// the song missing for the rest of the session.
    #[test]
    fn a_failed_lookup_is_tried_again_and_then_given_up_on() {
        let shared = state(carried("a", "spotify"), vec![], vec![]);
        let mut matches = Matches::default();
        for _ in 0..BACKOFF.len() {
            let wanted = matches.wanted(&shared, "spotify", "deezer");
            assert_eq!(wanted.len(), 1, "a failed lookup is still wanted");
            matches.record(wanted.into_iter().next().unwrap(), Found::Failed);
            // the next one waits for its backoff
            assert!(matches.wanted(&shared, "spotify", "deezer").is_empty());
            matches
                .failed
                .values_mut()
                .for_each(|(_, next)| *next = Instant::now());
        }
        let wanted = matches.wanted(&shared, "spotify", "deezer");
        matches.record(wanted.into_iter().next().unwrap(), Found::Failed);
        assert!(
            matches.wanted(&shared, "spotify", "deezer").is_empty(),
            "a provider that keeps failing counts as one without the song"
        );
        assert!(matches!(
            matches.localise(&shared, "spotify", "deezer"),
            Localised::Unchecked(_)
        ));
    }

    /// Two releases of one song can be found here as the same track. Each session track still
    /// goes back as itself, so a member that shared the original is not moved to the remaster.
    #[test]
    fn each_session_track_goes_back_as_itself() {
        let shared = state(
            carried("original", "spotify"),
            vec![carried("remaster", "spotify")],
            vec![],
        );
        let mut matches = Matches::default();
        for wanted in matches.wanted(&shared, "spotify", "deezer") {
            matches.record(wanted, hit("one-dz"));
        }
        let one = TrackId::Provider("one-dz".into());
        assert_eq!(matches.shared_as(&one).unwrap().name, "remaster");
        let mut pairing = matches.pairing(Some(&shared), "spotify", "deezer");
        assert_eq!(pairing.take(&one).unwrap().name, "original");
        assert_eq!(pairing.take(&one).unwrap().name, "remaster");
        // a song the session does not have goes as whatever it was last found as
        assert_eq!(pairing.take(&one).unwrap().name, "remaster");
    }
}
