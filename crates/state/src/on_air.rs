//! What a radio station says it plays, laid over the station while it plays: the song and its
//! artist in place of the station's name, and the song's cover once a public catalogue has one.

use std::collections::HashMap;

use artwork::{ArtworkQuery, ArtworkSearch};
use gpui::{App, Task};
use music::Track;

use crate::{Io, join};

/// How many songs' covers are remembered. A station that runs all day names a few hundred songs,
/// and one that comes round again past this costs only another lookup.
const KEPT_COVERS: usize = 256;

/// The song a station names over the station itself, and the covers found for its songs.
#[derive(Default)]
pub(crate) struct OnAir {
    /// The station as listed, from before any song was laid over it.
    station: Option<Track>,
    /// What the station last said it plays.
    title: Option<String>,
    /// The cover found for each note the station sent, or `None` where no catalogue had one,
    /// so a song that comes round again costs no lookup.
    covers: HashMap<String, Option<String>>,
    search: ArtworkSearch,
    lookup: Option<Task<()>>,
}

/// A cover lookup that has to run for a note, with what it searches for.
pub(crate) struct Lookup {
    pub(crate) title: String,
    query: ArtworkQuery,
    search: ArtworkSearch,
}

impl OnAir {
    /// The track to show for `playing` once the station says it plays `title`, and the cover
    /// lookup that still has to run for it. `playing` may already carry an earlier song, so the
    /// station is kept from the first time it is seen.
    pub(crate) fn hear(
        &mut self,
        playing: &Track,
        title: Option<String>,
    ) -> (Track, Option<Lookup>) {
        let station = match &self.station {
            Some(station) if station.id == playing.id => station.clone(),
            _ => {
                self.station = Some(playing.clone());
                playing.clone()
            }
        };
        self.title = title.clone();
        self.lookup = None;
        let Some(title) = title else {
            return (station, None);
        };
        let mut shown = music::stations::on_air(&station, &title);
        if shown.name == station.name {
            return (shown, None);
        }
        if let Some(cover) = self.covers.get(&title) {
            shown.cover = cover.clone().or(shown.cover);
            return (shown, None);
        }
        // The station's name sits where the album goes, and a search would take it for one
        let searched = Track {
            name: shown.name.clone(),
            artists: shown.artists.clone(),
            ..Track::default()
        };
        let lookup = ArtworkQuery::for_track(&searched).map(|query| Lookup {
            title,
            query,
            search: self.search.clone(),
        });
        (shown, lookup)
    }

    /// Forgets the song laid over the station, and any cover still being looked up for it, as
    /// `track` starts or the station stops. Answers `track` bare of any song, which is the
    /// station as listed when it is the one that played.
    pub(crate) fn reset(&mut self, track: &Track) -> Track {
        self.title = None;
        self.lookup = None;
        match self.station.take() {
            Some(station) if station.id == track.id => station,
            _ => track.clone(),
        }
    }

    /// Forgets the covers found so far, as signing out does.
    pub(crate) fn forget_covers(&mut self) {
        self.covers = HashMap::new();
    }

    /// The station `id` as listed, from before a song was laid over it.
    pub(crate) fn bare(&self, id: &str) -> Option<&Track> {
        self.station.as_ref().filter(|station| station.has_id(id))
    }

    /// Keeps the lookup running until it answers or the station moves on.
    pub(crate) fn hold(&mut self, lookup: Task<()>) {
        self.lookup = Some(lookup);
    }

    /// Notes the cover found for `title`, and answers it when the station still plays that song.
    /// A failed search is not kept, so the song is looked up again when it next comes round.
    pub(crate) fn found(
        &mut self,
        title: &str,
        found: anyhow::Result<Option<String>>,
    ) -> Option<String> {
        let found = match found {
            Ok(found) => found,
            Err(error) => {
                log::debug!("radio: cannot look up the song's cover: {error:#}");
                return None;
            }
        };
        remember(&mut self.covers, title, found.clone());
        self.lookup = None;
        found.filter(|_| self.title.as_deref() == Some(title))
    }
}

impl Lookup {
    /// Searches the public catalogues for the song's cover off the UI thread.
    pub(crate) fn run(
        self,
        cx: &App,
    ) -> impl Future<Output = (String, anyhow::Result<Option<String>>)> + use<> {
        let Lookup {
            title,
            query,
            search,
        } = self;
        let searched = Io::global(cx).spawn(async move { search.find(&query).await });
        async move { (title, join(searched).await) }
    }
}

/// Notes the cover found for `title`, first letting another song's go once `KEPT_COVERS` are
/// held. Which one goes does not matter, since it only costs a lookup when it plays again.
fn remember(covers: &mut HashMap<String, Option<String>>, title: &str, found: Option<String>) {
    if covers.len() >= KEPT_COVERS && !covers.contains_key(title) {
        let evicted = covers.keys().next().cloned();
        if let Some(evicted) = evicted {
            covers.remove(&evicted);
        }
    }
    covers.insert(title.to_owned(), found);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_covers_stay_within_their_cap() {
        let mut covers = HashMap::new();
        for song in 0..KEPT_COVERS * 3 {
            remember(
                &mut covers,
                &format!("song {song}"),
                Some(format!("cover {song}")),
            );
        }
        assert_eq!(covers.len(), KEPT_COVERS);

        let last = format!("song {}", KEPT_COVERS * 3 - 1);
        assert_eq!(
            covers.get(&last),
            Some(&Some(format!("cover {}", KEPT_COVERS * 3 - 1)))
        );
        remember(&mut covers, &last, None);
        assert_eq!(covers.len(), KEPT_COVERS);
        assert_eq!(covers.get(&last), Some(&None));
    }
}
