//! The pages of albums, playlists and artists: what a link opens, what a page's header says and
//! which rows it shows while a change to them is on its way.

use std::collections::HashSet;

use music::{
    Album, ArtistRef, Contributor, ItemId, MediaKind, Playlist, ReleaseType, Track, TrackId,
};

/// A page a link opens, as the pointer resting on the link names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Peek {
    Album(ItemId),
    Artist(ItemId),
    /// A playlist and how many rows it says it has, `0` when the link does not know.
    Playlist(ItemId, u32),
}

impl Peek {
    pub fn id(&self) -> &ItemId {
        match self {
            Peek::Album(id) | Peek::Artist(id) | Peek::Playlist(id, _) => id,
        }
    }

    pub fn kind(&self) -> MediaKind {
        match self {
            Peek::Album(_) => MediaKind::Album,
            Peek::Artist(_) => MediaKind::Artist,
            Peek::Playlist(..) => MediaKind::Playlist,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Collection {
    Album,
    Playlist,
}

/// Whether the tracks on a page can be dragged into a new order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reorder {
    /// Not a playlist the listener edits, or one not fully loaded yet, so there is no order of
    /// theirs to change.
    Off,
    /// The listener's own playlist, on a provider that keeps no order Sonora can change. A
    /// move is turned away with a message rather than kept on this device alone.
    Unsupported,
    /// The listener's playlist whose provider orders it by its own rules, as a Navidrome smart
    /// playlist sorts by its rules. A move is turned away with a message naming the rules.
    Ruled,
    /// The rows can be moved, and the provider keeps the new order.
    On,
}

impl Reorder {
    /// What a playlist page allows, from the playlist, whether its provider keeps a new order and
    /// whether every page of it is loaded, since a move is counted against the whole playlist.
    pub fn of(playlist: Option<&Playlist>, ordered: bool, whole: bool) -> Self {
        let Some(playlist) = playlist else {
            return Self::Off;
        };
        if !playlist.owned && !playlist.collaborative {
            return Self::Off;
        }
        if playlist.read_only {
            return Self::Ruled;
        }
        match (ordered, whole) {
            (false, _) => Self::Unsupported,
            (true, true) => Self::On,
            (true, false) => Self::Off,
        }
    }
}

/// The rows a playlist page leaves out while their removal waits for its toast to go, each
/// with the place it had among the rows still shown when it left.
#[derive(Default)]
pub struct Withheld(Vec<(usize, Track)>);

impl Withheld {
    /// Appends `rows` to `shown`, keeping back the ones whose track `hidden` names.
    pub fn keep_back(
        &mut self,
        shown: &mut Vec<Track>,
        rows: impl IntoIterator<Item = Track>,
        hidden: &HashSet<TrackId>,
    ) {
        for row in rows {
            match row.id.as_ref().is_some_and(|id| hidden.contains(id)) {
                true => self.0.push((shown.len(), row)),
                false => shown.push(row),
            }
        }
    }

    /// Puts the kept-back rows of `tracks` into `shown` where they were. Every row goes back,
    /// the last one kept back first so each place counts the rows it was counted with, and the
    /// rows of other tracks are then kept back again from the whole list. A place past the end
    /// of `shown`, left by rows that went since, lands at the end.
    pub fn restore(&mut self, shown: &mut Vec<Track>, tracks: &HashSet<TrackId>) {
        let mut still = HashSet::new();
        for (place, row) in self.0.drain(..).rev() {
            if let Some(id) = row.id.as_ref().filter(|id| !tracks.contains(*id)) {
                still.insert(id.clone());
            }
            shown.insert(place.min(shown.len()), row);
        }
        let rows = std::mem::take(shown);
        self.keep_back(shown, rows, &still);
    }

    /// Lets go of the rows of `tracks`, which the provider has dropped.
    pub fn forget(&mut self, tracks: &HashSet<TrackId>) {
        self.0
            .retain(|(_, row)| !row.id.as_ref().is_some_and(|id| tracks.contains(id)));
    }
}

/// What stands at the top of an album or playlist page.
pub struct Header {
    pub kind: Collection,
    /// What kind of release an album is, `None` for a playlist.
    pub release: Option<ReleaseType>,
    pub title: String,
    pub artist: Option<String>,
    pub artist_refs: Vec<ArtistRef>,
    pub owner: Option<Contributor>,
    pub release_date: Option<music::ReleaseDate>,
    /// The instant the album's countdown ends, in Unix seconds.
    pub release_at: Option<i64>,
    /// The owner's name when the provider gives no id to link it to.
    pub owner_name: Option<String>,
    /// Zero when the provider does not report a count.
    pub track_count: u32,
    pub cover: Option<String>,
    /// Artwork already available while this page loads a better image.
    pub cover_preview: Option<String>,
}

pub fn album_header(album: &Album) -> Header {
    Header {
        kind: Collection::Album,
        release: Some(album.release_type),
        title: album.name.clone(),
        artist: Some(album.artists.clone()),
        artist_refs: album.artist_refs.clone(),
        owner: None,
        release_date: album
            .release_date
            .or_else(|| music::ReleaseDate::from_parts(album.year, 0, 0)),
        release_at: None,
        owner_name: None,
        track_count: album.track_count,
        cover: album.cover_large.clone().or_else(|| album.cover.clone()),
        cover_preview: album.cover.clone().filter(|cover| {
            album
                .cover_large
                .as_ref()
                .is_some_and(|large| large != cover)
        }),
    }
}

pub fn playlist_header(playlist: &Playlist) -> Header {
    let owner = match playlist.owner_id.is_empty() {
        true => None,
        false => Some(Contributor {
            id: playlist.owner_id.clone(),
            name: playlist.owner.clone(),
            avatar: None,
        }),
    };
    let owner_name = match owner.is_some() {
        true => None,
        false => Some(playlist.owner.clone()).filter(|name| !name.is_empty()),
    };

    Header {
        kind: Collection::Playlist,
        release: None,
        title: playlist.name.clone(),
        artist: None,
        artist_refs: Vec::new(),
        owner,
        release_date: None,
        release_at: None,
        owner_name,
        track_count: playlist.track_count,
        cover: playlist.cover.clone(),
        cover_preview: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playlist(owned: bool) -> Playlist {
        Playlist {
            revision: None,
            id: ItemId::provider("p"),
            name: "Mix".into(),
            owner: String::new(),
            owner_id: String::new(),
            owned,
            collaborative: false,
            blend: false,
            public: false,
            cover: None,
            cover_origin: music::CoverOrigin::Unknown,
            track_count: 3,
            modified_at: None,
            read_only: false,
        }
    }

    #[test]
    fn an_owned_playlist_moves_where_the_provider_keeps_order() {
        let owned = playlist(true);
        assert_eq!(Reorder::of(Some(&owned), true, true), Reorder::On);
    }

    #[test]
    fn a_provider_without_playlist_writes_shows_the_read_only_state() {
        let owned = playlist(true);
        assert_eq!(Reorder::of(Some(&owned), false, true), Reorder::Unsupported);
        assert_eq!(
            Reorder::of(Some(&owned), false, false),
            Reorder::Unsupported
        );
    }

    #[test]
    fn a_followed_or_half_loaded_playlist_does_not_move() {
        let followed = playlist(false);
        assert_eq!(Reorder::of(Some(&followed), true, true), Reorder::Off);
        let owned = playlist(true);
        assert_eq!(Reorder::of(Some(&owned), true, false), Reorder::Off);
        assert_eq!(Reorder::of(None, true, true), Reorder::Off);

        let mut shared = playlist(false);
        shared.collaborative = true;
        assert_eq!(Reorder::of(Some(&shared), true, true), Reorder::On);
    }

    #[test]
    fn an_undone_removal_puts_rows_back_in_their_places() {
        let row = |name: &str| Track {
            id: Some(TrackId::from(name)),
            ..Default::default()
        };
        let names = |rows: &[Track]| -> Vec<String> {
            rows.iter()
                .filter_map(|row| row.id.as_ref().map(ToString::to_string))
                .collect()
        };
        let set = |ids: &[&str]| ids.iter().map(|&id| TrackId::from(id)).collect();
        let mut withheld = Withheld::default();
        let mut shown = Vec::new();
        let listed = ["a", "b", "c", "d", "e", "c"].map(row);
        withheld.keep_back(&mut shown, listed, &set(&["c"]));
        assert_eq!(names(&shown), ["a", "b", "d", "e"]);

        // a second removal while the toast is up, counted from the rows left by the first
        let rows = std::mem::take(&mut shown);
        withheld.keep_back(&mut shown, rows, &set(&["a", "e"]));
        assert_eq!(names(&shown), ["b", "d"]);

        // re-adding the first removed track alone puts it back among the rows still shown
        withheld.restore(&mut shown, &set(&["c"]));
        assert_eq!(names(&shown), ["b", "c", "d", "c"]);

        withheld.restore(&mut shown, &set(&["a", "e"]));
        assert_eq!(names(&shown), ["a", "b", "c", "d", "e", "c"]);
    }
}
