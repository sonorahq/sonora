//! Ranks what a search found against the library by the rules of `logic::search`, and gives every
//! hit the whole album or playlist it stands for, which the phone shows more of than a hit names.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};

use logic::search;
pub(crate) use logic::search::{ArtistHit, Catalog, SearchRows, salvaged};
use music::{Album, Playlist, Track, TrackId};

/// How many artists' portraits are remembered between searches.
const KEPT_PORTRAITS: usize = 512;

/// One result of a search.
#[derive(Clone, Debug)]
pub(crate) enum Hit {
    Song(Box<Track>),
    Artist(ArtistHit),
    Album(Box<Album>),
    Playlist(Box<Playlist>),
}

/// The portrait URLs and known misses for recent searches, in insertion order.
#[derive(Default)]
pub(crate) struct Portraits {
    pub urls: HashMap<String, String>,
    oldest_first: VecDeque<String>,
}

impl Portraits {
    /// Updates a portrait in place or evicts the oldest entry to make room for a new one.
    pub fn remember(&mut self, id: String, url: String) {
        match self.urls.entry(id) {
            Entry::Occupied(mut entry) => {
                entry.insert(url);
            }
            Entry::Vacant(entry) => {
                self.oldest_first.push_back(entry.key().clone());
                entry.insert(url);
                if self.oldest_first.len() > KEPT_PORTRAITS
                    && let Some(oldest) = self.oldest_first.pop_front()
                {
                    self.urls.remove(&oldest);
                }
            }
        }
    }
}

/// Ranks search hits using `kept` to skip provider songs the library already holds.
pub(crate) fn rank_kept(
    rows: SearchRows<'_>,
    kept: &dyn Fn(&TrackId) -> bool,
    catalog: &Catalog,
    portraits: &HashMap<String, String>,
    asked: &str,
) -> Vec<Hit> {
    let (albums, playlists) = (rows.albums, rows.playlists);
    search::rank_kept(rows, kept, &[], catalog, portraits, asked)
        .into_iter()
        .filter_map(|hit| match hit {
            search::Hit::Song(track) => Some(Hit::Song(track)),
            search::Hit::Artist(artist) => Some(Hit::Artist(artist)),
            search::Hit::Album(hit) => Some(Hit::Album(Box::new(album(hit, albums, catalog)))),
            search::Hit::Playlist(hit) => {
                playlist(&hit, playlists, catalog).map(|list| Hit::Playlist(Box::new(list)))
            }
            search::Hit::Radio(_) | search::Hit::Station(_) | search::Hit::Account(_) => None,
        })
        .collect()
}

/// The album a hit was made from, the library's before the service's. One drawn from a song is no
/// more than the song says of it.
fn album(hit: search::AlbumHit, saved: &[&[Album]], catalog: &Catalog) -> Album {
    saved
        .iter()
        .copied()
        .flatten()
        .chain(&catalog.albums)
        .find(|album| {
            (&album.id, &album.name, &album.artists) == (&hit.id, &hit.name, &hit.artists)
                && (&album.cover, album.year) == (&hit.cover, hit.year)
        })
        .cloned()
        .unwrap_or_else(|| Album {
            id: hit.id,
            name: hit.name,
            artists: hit.artists,
            artist_refs: hit.artist_refs,
            cover: hit.cover,
            year: hit.year,
            ..Album::default()
        })
}

fn playlist(
    hit: &search::PlaylistHit,
    saved: &[&[Playlist]],
    catalog: &Catalog,
) -> Option<Playlist> {
    let found = saved.iter().copied().flatten().chain(&catalog.playlists);
    found
        .into_iter()
        .find(|list| {
            (&list.id, &list.name, &list.owner, &list.cover)
                == (&hit.id, &hit.name, &hit.owner, &hit.cover)
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use logic::search::Kind;
    use music::{ArtistRef, ItemId};

    use super::*;

    impl Hit {
        fn kind(&self) -> Kind {
            match self {
                Hit::Song(_) => Kind::Song,
                Hit::Artist(_) => Kind::Artist,
                Hit::Album(_) => Kind::Album,
                Hit::Playlist(_) => Kind::Playlist,
            }
        }
    }

    fn ranked(
        tracks: &[&[Track]],
        albums: &[&[Album]],
        catalog: &Catalog,
        portraits: &HashMap<String, String>,
        asked: &str,
    ) -> Vec<Hit> {
        let kept = |id: &TrackId| {
            tracks
                .iter()
                .copied()
                .flatten()
                .any(|track| track.id.as_ref() == Some(id))
        };
        rank_kept(
            SearchRows {
                tracks,
                albums,
                playlists: &[],
            },
            &kept,
            catalog,
            portraits,
            asked,
        )
    }

    fn rank(library: &[Track], albums: &[Album], catalog: &[Track], asked: &str) -> Vec<Hit> {
        let catalog = Catalog {
            tracks: catalog.to_vec(),
            ..Catalog::default()
        };

        ranked(&[library], &[albums], &catalog, &HashMap::new(), asked)
    }

    fn track(name: &str, artists: &str, album: &str) -> Track {
        Track {
            id: Some(TrackId::from(format!("{name}:{artists}"))),
            name: name.to_owned(),
            playable: true,
            artists: artists.into(),
            artist_refs: artists
                .split(", ")
                .map(|name| ArtistRef {
                    name: name.to_owned(),
                    id: None,
                    channel: false,
                })
                .collect(),
            album: album.into(),
            album_id: Some(ItemId::provider(album)),
            ..Default::default()
        }
    }

    fn liked(name: &str, artists: &str, album: &str, popularity: u32) -> Track {
        Track {
            popularity,
            ..track(name, artists, album)
        }
    }

    fn rhapsody() -> Track {
        track("Bohemian Rhapsody", "Queen", "A Night at the Opera")
    }

    fn dora() -> Track {
        track("Дорога", "Дора", "Дорадура")
    }

    fn titles(hits: &[Hit]) -> Vec<&str> {
        hits.iter()
            .filter_map(|hit| match hit {
                Hit::Song(track) => Some(track.name.as_str()),
                _ => None,
            })
            .collect()
    }

    fn count(hits: &[Hit], kind: Kind) -> usize {
        hits.iter().filter(|hit| hit.kind() == kind).count()
    }

    #[test]
    fn whole_string_query_matches() {
        let hits = rank(&[rhapsody()], &[], &[], "bohemian rhapsody");
        assert_eq!(titles(&hits), ["Bohemian Rhapsody"]);
    }

    #[test]
    fn title_and_artist_terms_match_in_any_order() {
        let hits = rank(&[rhapsody()], &[], &[], "queen bohemian");
        assert_eq!(titles(&hits), ["Bohemian Rhapsody"]);
    }

    #[test]
    fn every_term_must_match() {
        let hits = rank(&[rhapsody()], &[], &[], "queen zeppelin");
        assert!(hits.is_empty());
    }

    #[test]
    fn unmatched_catalog_entries_survive() {
        let hits = rank(&[], &[], &[dora()], "dora");
        assert_eq!(titles(&hits), ["Дорога"]);
        assert_eq!(count(&hits, Kind::Artist), 1);
        assert_eq!(count(&hits, Kind::Album), 1);
    }

    #[test]
    fn saved_track_is_listed_once() {
        let saved = rhapsody();
        let library = [saved.clone()];
        let hits = rank(&library, &[], &[saved], "queen");
        assert_eq!(titles(&hits), ["Bohemian Rhapsody"]);
    }

    #[test]
    fn catalog_keeps_the_order_it_answered_with() {
        let catalog = [
            track("First", "Nobody", "One"),
            track("Second", "Nobody", "Two"),
            track("Third", "Nobody", "Three"),
        ];
        let hits = rank(&[], &[], &catalog, "lyric phrase");
        assert_eq!(titles(&hits), ["First", "Second", "Third"]);
    }

    #[test]
    fn library_exact_title_outranks_the_catalog_top() {
        let hits = rank(&[rhapsody()], &[], &[dora()], "bohemian rhapsody");
        assert_eq!(titles(&hits), ["Bohemian Rhapsody", "Дорога"]);
    }

    #[test]
    fn a_library_hit_holds_its_place_when_the_catalog_answers() {
        let library = [rhapsody()];
        assert_eq!(
            titles(&rank(&library, &[], &[], "bohe")),
            ["Bohemian Rhapsody"]
        );
        assert_eq!(
            titles(&rank(&library, &[], &[dora()], "bohe")),
            ["Bohemian Rhapsody", "Дорога"]
        );
    }

    #[test]
    fn a_weak_library_hit_still_beats_the_catalog_top() {
        let hits = rank(&[rhapsody()], &[], &[dora()], "hapsod");
        assert_eq!(titles(&hits), ["Bohemian Rhapsody", "Дорога"]);
    }

    #[test]
    fn popularity_breaks_ties() {
        let library = [
            liked("Fever", "Bullet For My Valentine", "Fever", 10),
            liked("Fever", "Peggy Lee", "Black Coffee", 80),
        ];
        let hits = rank(&library, &[], &[], "fever");
        let Some(Hit::Song(first)) = hits.first() else {
            panic!("expected a song first");
        };
        assert_eq!(&*first.artists, "Peggy Lee");
    }

    #[test]
    fn library_songs_are_counted_for_artists() {
        let hits = rank(&[rhapsody()], &[], &[rhapsody()], "queen");
        let Some(Hit::Artist(artist)) = hits.iter().find(|hit| hit.kind() == Kind::Artist) else {
            panic!("expected an artist hit");
        };
        assert_eq!(artist.saved, 1);
    }

    #[test]
    fn artists_with_the_same_name_keep_separate_ids() {
        let mut first = track("One", "Echo", "First");
        Arc::make_mut(&mut first.artist_refs)[0].id = Some(ItemId::provider("artist-one"));
        let mut second = track("Two", "Echo", "Second");
        Arc::make_mut(&mut second.artist_refs)[0].id = Some(ItemId::provider("artist-two"));

        let hits = rank(&[], &[], &[first, second], "echo");
        let ids: Vec<_> = hits
            .iter()
            .filter_map(|hit| match hit {
                Hit::Artist(artist) => artist.id.as_ref().map(ItemId::as_str),
                _ => None,
            })
            .collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"artist-one"));
        assert!(ids.contains(&"artist-two"));
    }

    #[test]
    fn artist_pictures_come_from_portraits() {
        let mut portrait = track("One", "Echo", "First");
        Arc::make_mut(&mut portrait.artist_refs)[0].id = Some(ItemId::provider("artist-one"));
        portrait.cover = Some("https://album-cover".into());

        let portraits = HashMap::from([("artist-one".to_owned(), "https://portrait".to_owned())]);
        let hits = ranked(&[&[portrait]], &[], &Catalog::default(), &portraits, "echo");

        let Some(Hit::Artist(artist)) = hits.iter().find(|hit| hit.kind() == Kind::Artist) else {
            panic!("expected an artist hit");
        };
        assert_eq!(artist.cover.as_deref(), Some("https://portrait"));
    }
}
