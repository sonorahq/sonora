use music::{Album, Playlist, SavedArtist, Shape, Station, Track};
use state::{Hit, Leaving, Origin, Whence};
use ui::{DragOrigin, Pin, PinKind};

pub(crate) trait Pinned {
    fn pin(&self) -> Option<Pin>;
}

impl Pinned for Track {
    /// A song's pin, or a station's for a radio station.
    fn pin(&self) -> Option<Pin> {
        let id = self.id.as_ref()?;
        if id.is_station() {
            return state::station_pin(self);
        }

        Some(
            Pin::new(PinKind::Song, id.to_string(), self.name.clone())
                .cover(self.cover.as_deref().map(str::to_owned)),
        )
    }
}

impl Pinned for Album {
    fn pin(&self) -> Option<Pin> {
        let cover = self.cover_large.clone().or_else(|| self.cover.clone());

        Some(Pin::new(PinKind::Album, self.id.to_string(), self.name.clone()).cover(cover))
    }
}

impl Pinned for Playlist {
    fn pin(&self) -> Option<Pin> {
        Some(
            Pin::new(PinKind::Playlist, self.id.to_string(), self.name.clone())
                .cover(self.cover.clone()),
        )
    }
}

impl Pinned for SavedArtist {
    fn pin(&self) -> Option<Pin> {
        Some(
            Pin::new(PinKind::Artist, self.id.to_string(), self.name.clone())
                .cover(self.cover.clone()),
        )
    }
}

impl Pinned for Station {
    fn pin(&self) -> Option<Pin> {
        Some(
            Pin::new(PinKind::Station, self.id.to_string(), self.name.clone())
                .cover(self.cover.clone()),
        )
    }
}

impl Pinned for Hit {
    fn pin(&self) -> Option<Pin> {
        let (kind, id, name, cover) = match self {
            Self::Song(track) => return track.pin(),
            Self::Radio(station) => return state::station_pin(&station.track()),
            Self::Station(station) => return station.pin(),
            Self::Account(_) => return None,
            Self::Artist(artist) => (
                PinKind::Artist,
                artist.id.clone()?,
                artist.name.clone(),
                artist.cover.clone(),
            ),
            Self::Album(album) => (
                PinKind::Album,
                album.id.clone(),
                album.name.clone(),
                album.cover.clone(),
            ),
            Self::Playlist(playlist) => (
                PinKind::Playlist,
                playlist.id.clone(),
                playlist.name.clone(),
                playlist.cover.clone(),
            ),
        };

        Some(Pin::new(kind, id.to_string(), name).cover(cover))
    }
}

/// The drag tag for a song picked up from `origin`: what a move takes it out of, the favorites
/// or a playlist, else `None`.
pub(crate) fn origin_tag(origin: &Origin) -> Option<DragOrigin> {
    matches!(origin.whence, Whence::Saved | Whence::Playlist)
        .then(|| DragOrigin::new(origin.clone()))
}

/// What a song dragged with `tag` leaves when it moves, as `origin_tag` put it.
pub(crate) fn leaving(tag: &DragOrigin, shape: Shape) -> Option<Leaving> {
    let origin = tag.get::<Origin>()?;
    match origin.whence {
        Whence::Saved if origin.id.as_str() == Pin::LIKED_ID || shape == Shape::Saved => {
            Some(Leaving::Liked)
        }
        Whence::Playlist => Some(Leaving::Playlist(origin.id.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_drop_moves_catalog_favorites_but_copies_catalog_songs() {
        let catalog = Shape::Catalog(music::Catalog::Fixed);
        let favorites = origin_tag(&state::liked_origin()).unwrap();
        let songs = origin_tag(&Origin::saved()).unwrap();
        assert!(matches!(leaving(&favorites, catalog), Some(Leaving::Liked)));
        assert!(leaving(&songs, catalog).is_none());
        assert!(matches!(
            leaving(&songs, Shape::Saved),
            Some(Leaving::Liked)
        ));
        assert!(origin_tag(&Origin::local()).is_none());
        let playlist = Origin::playlist(music::ItemId::provider("list"));
        let tag = origin_tag(&playlist).unwrap();
        assert!(matches!(leaving(&tag, catalog), Some(Leaving::Playlist(id)) if id == playlist.id));
    }
}
