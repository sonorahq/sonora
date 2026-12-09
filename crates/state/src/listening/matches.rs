//! The songs a session shares from another provider than the one signed in here, as found on
//! this one. Each member plays the session on its own provider, finds every other member's
//! tracks there, and hands the session back the track it was shared as, so a member of the
//! first provider never hears its own song return as another release.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures::future::join_all;
use logic::matching::{self, Here};
use music::features::IsrcLookup;
use music::{MusicApi, SongRef, Track, TrackId};

use super::wire::{Carried, Shared};

/// How many songs one lookup looks for before what it found is applied, so the track playing
/// does not wait for the whole queue.
const BATCH: usize = 4;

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
    /// The track playing is still being looked for.
    Pending,
    /// Nothing here is the song playing in the session.
    Missing(Track),
}

/// What every foreign track of the session was found as here.
#[derive(Default)]
pub(super) struct Matches {
    /// `None` marks a song looked for and not found, so it is not looked for again.
    found: HashMap<Foreign, Option<Track>>,
    /// The session's copy of each track found here, by its id here.
    shared_as: HashMap<TrackId, Carried>,
}

impl Matches {
    pub fn clear(&mut self) {
        self.found.clear();
        self.shared_as.clear();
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
                (!self.found.contains_key(&foreign) && seen.insert(foreign.clone())).then(|| {
                    Wanted {
                        foreign,
                        carried: carried.clone(),
                    }
                })
            })
            .take(BATCH)
            .collect()
    }

    /// Keeps what a lookup found for `wanted`.
    pub fn record(&mut self, wanted: Wanted, track: Option<Track>) {
        if let Some(id) = track.as_ref().and_then(|track| track.id.clone()) {
            self.shared_as.insert(id, wanted.carried);
        }
        self.found.insert(wanted.foreign, track);
    }

    /// `state` with this provider's track in place of every foreign one.
    pub fn localise(&self, state: &Shared, session: &str, here: &str) -> Localised {
        let track = match &state.track {
            Some(carried) => match self.here(carried, session, here) {
                Some(Some(track)) => Some(track),
                Some(None) => return Localised::Missing(carried.track.clone()),
                None => return Localised::Pending,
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

    /// The upcoming tracks to share, given the ones in the queue here. While those are the
    /// session's upcoming tracks this provider has, in the same order and marks, the session
    /// keeps the ones not found here as well, so a member who lacks a song does not take it
    /// from everyone else's queue. A queue changed here goes as it is.
    pub fn keep_unfound(
        &self,
        sent: Vec<(Carried, bool)>,
        shared: &Shared,
        session: &str,
        here: &str,
    ) -> Vec<(Carried, bool)> {
        let key = |carried: &Carried, queued: bool| {
            (carried.from(session).to_owned(), carried.id.clone(), queued)
        };
        let playable = shared
            .upcoming
            .iter()
            .enumerate()
            .filter(|(_, carried)| matches!(self.here(carried, session, here), Some(Some(_))))
            .map(|(index, carried)| key(carried, shared.queued.contains(&index)));
        let same = sent
            .iter()
            .map(|(carried, queued)| key(carried, *queued))
            .eq(playable);
        if !same {
            return sent;
        }
        shared
            .upcoming
            .iter()
            .enumerate()
            .map(|(index, carried)| (carried.clone(), shared.queued.contains(&index)))
            .collect()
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

/// Looks for every song of `wanted` on the provider `here` signed in here, at once. A song that
/// cannot be looked for, or whose search failed, counts as not found.
pub(super) async fn find(
    wanted: Vec<Wanted>,
    here: &'static str,
    api: Arc<dyn MusicApi>,
    isrc: Option<Arc<dyn IsrcLookup>>,
) -> Vec<(Wanted, Option<Track>)> {
    let place = Here {
        provider: music::credentials::kind(here),
        api: api.as_ref(),
        isrc: isrc.as_deref(),
    };
    let found = join_all(wanted.iter().map(|wanted| async {
        // no origin: another account of the same provider keeps its ids apart from this one's
        let song = SongRef::of(&wanted.carried)?;
        matching::find(&song, place)
            .await
            .inspect_err(|error| log::warn!("listening: cannot look for {}: {error:#}", song.title))
            .ok()
            .flatten()
    }))
    .await;
    wanted.into_iter().zip(found).collect()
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
    fn found_but_b() -> (Matches, Shared) {
        let shared = state(
            carried("a", "spotify"),
            vec![carried("b", "spotify"), carried("c", "spotify")],
            vec![1],
        );
        let mut matches = Matches::default();
        for wanted in matches.wanted(&shared, "spotify", "deezer") {
            let here = match wanted.carried.name.as_str() {
                "b" => None,
                name => Some(track(&format!("{name}-dz"))),
            };
            matches.record(wanted, here);
        }
        (matches, shared)
    }

    #[test]
    fn the_playing_song_waits_for_its_lookup() {
        let shared = state(carried("a", "spotify"), vec![], vec![]);
        let matches = Matches::default();
        assert!(matches!(
            matches.localise(&shared, "spotify", "deezer"),
            Localised::Pending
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
}
