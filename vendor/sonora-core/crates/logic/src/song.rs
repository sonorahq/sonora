//! What a song's own page tells about the song.

use std::ops::Range;

use music::Track;

/// How many songs of its album the page lists around the open one at most.
const AROUND: usize = 9;

/// What kind of song `track` is: its genres, moods and tags. One named twice, whatever its case,
/// is there once.
pub fn kinds(track: &Track) -> Vec<&str> {
    let mut kinds: Vec<&str> = Vec::new();
    let named = track
        .genres
        .iter()
        .chain(&track.meta.moods)
        .chain(&track.meta.tags);
    for kind in named.map(|kind| kind.trim()) {
        let known = kinds
            .iter()
            .any(|held| held.to_lowercase() == kind.to_lowercase());
        if !kind.is_empty() && !known {
            kinds.push(kind);
        }
    }
    kinds
}

/// Who the album of `track` is credited to, where that is somebody the song itself does not name,
/// as on a compilation.
pub fn album_artist(track: &Track) -> Option<&str> {
    let own = match track.artist_refs.is_empty() {
        true => track.album_artist == track.artists,
        false => track
            .artist_refs
            .iter()
            .any(|artist| *artist.name == *track.album_artist),
    };
    (!track.album_artist.is_empty() && !own).then_some(&*track.album_artist)
}

/// Which of the `count` songs of an album its page lists around the one at `at`, which stands in
/// their middle unless it is near either end.
pub fn around(at: usize, count: usize) -> Range<usize> {
    if count <= AROUND {
        return 0..count;
    }
    let start = at.saturating_sub(AROUND / 2).min(count - AROUND);
    start..start + AROUND
}

#[cfg(test)]
mod tests {
    use super::*;
    use music::{ArtistRef, TrackMeta};

    #[test]
    fn a_kind_named_twice_is_there_once() {
        let track = Track {
            genres: vec!["House".into(), " ".into()],
            meta: TrackMeta {
                tags: vec!["house ".into(), "late night".into()],
                ..TrackMeta::default()
            }
            .into(),
            ..Track::default()
        };
        assert_eq!(kinds(&track), ["House", "late night"]);
    }

    #[test]
    fn an_album_artist_counts_only_when_the_song_is_by_others() {
        let track = |album_artist: &str| Track {
            artists: "Ada, Bo".into(),
            artist_refs: ["Ada", "Bo"]
                .map(|name| ArtistRef {
                    name: name.into(),
                    ..ArtistRef::default()
                })
                .into(),
            album_artist: album_artist.into(),
            ..Track::default()
        };
        assert_eq!(album_artist(&track("Bo")), None);
        assert_eq!(album_artist(&track("")), None);
        assert_eq!(
            album_artist(&track("Various Artists")),
            Some("Various Artists")
        );
    }

    #[test]
    fn a_long_album_is_listed_around_the_open_song() {
        assert_eq!(around(3, AROUND), 0..AROUND);
        assert_eq!(around(10, 30), 6..15);
        // near either end the window stops at the album's edge and stays as long
        assert_eq!(around(1, 30), 0..AROUND);
        assert_eq!(around(29, 30), 30 - AROUND..30);
    }
}
