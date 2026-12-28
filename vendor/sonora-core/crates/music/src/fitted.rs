//! Names cut to a length that can be drawn. A file's tags, a session member and a server on the
//! listener's own network can call a song anything, and measuring a name of a few hundred kilobytes
//! made of combining marks holds the window for minutes, again at each launch while it is saved.

use std::sync::Arc;

use crate::{Album, ArtistRef, Playlist, SavedArtist, Track};

/// The most bytes a name keeps, as the official session server allows.
const LONGEST: usize = 1024;
/// The most bytes a biography keeps, more than any service writes.
const LONGEST_PROSE: usize = 20_000;
/// The most artists, genres or other marks one item keeps.
const MOST: usize = 100;

/// Cuts `name` down to [`LONGEST`] bytes.
pub fn name(name: &mut String) {
    if name.len() > LONGEST {
        name.truncate(name.floor_char_boundary(LONGEST));
    }
}

/// Cuts a text of several paragraphs, such as a biography, down to [`LONGEST_PROSE`] bytes.
pub fn prose(mut text: String) -> String {
    text.truncate(text.floor_char_boundary(LONGEST_PROSE));
    text
}

fn shared(text: &mut Arc<str>) {
    if text.len() > LONGEST {
        *text = text[..text.floor_char_boundary(LONGEST)].into();
    }
}

fn list(names: &mut Vec<String>) {
    names.truncate(MOST);
    names.iter_mut().for_each(name);
}

fn is_long(artists: &[ArtistRef]) -> bool {
    artists.len() > MOST || artists.iter().any(|artist| artist.name.len() > LONGEST)
}

fn credited(artists: &[ArtistRef]) -> Vec<ArtistRef> {
    let mut kept = artists[..artists.len().min(MOST)].to_vec();
    kept.iter_mut().for_each(|artist| name(&mut artist.name));
    kept
}

impl Track {
    /// The track with every name cut to a length that can be drawn.
    pub fn fitted(mut self) -> Self {
        if self.name.len() > LONGEST {
            name(&mut self.name);
            self.subtitle_len = 0;
        }
        for text in [&mut self.artists, &mut self.album, &mut self.album_artist] {
            shared(text);
        }
        if is_long(&self.artist_refs) {
            self.artist_refs = credited(&self.artist_refs).into();
        }
        list(&mut self.genres);
        if !self.meta.is_empty() {
            self.meta.edit(|meta| {
                list(&mut meta.tags);
                list(&mut meta.moods);
                list(&mut meta.languages);
                meta.work.iter_mut().for_each(name);
            });
        }
        self
    }
}

impl Album {
    /// The album with every name cut to a length that can be drawn.
    pub fn fitted(mut self) -> Self {
        for text in [&mut self.name, &mut self.artists, &mut self.label] {
            name(text);
        }
        if is_long(&self.artist_refs) {
            self.artist_refs = credited(&self.artist_refs);
        }
        list(&mut self.copyrights);
        self
    }
}

impl Playlist {
    /// The playlist with every name cut to a length that can be drawn.
    pub fn fitted(mut self) -> Self {
        name(&mut self.name);
        name(&mut self.owner);
        self
    }
}

impl SavedArtist {
    /// The artist with the name cut to a length that can be drawn.
    pub fn fitted(mut self) -> Self {
        name(&mut self.name);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_of_any_length_comes_out_drawable() {
        let endless = "e\u{301}".repeat(100_000);
        let artist = ArtistRef {
            name: endless.clone(),
            ..ArtistRef::default()
        };
        let track = Track {
            name: endless.clone(),
            subtitle_len: 40_000,
            artists: endless.as_str().into(),
            artist_refs: vec![artist; 500].into(),
            genres: vec![endless; 500],
            ..Track::default()
        }
        .fitted();
        assert!(track.name.len() <= LONGEST && track.artists.len() <= LONGEST);
        assert_eq!(track.subtitle_len, 0);
        assert_eq!((track.artist_refs.len(), track.genres.len()), (MOST, MOST));
        assert!(
            track
                .artist_refs
                .iter()
                .all(|artist| artist.name.len() <= LONGEST)
        );
    }
}
