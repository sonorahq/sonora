use music::{Album, Playlist, SavedArtist, Station, Track};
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
    let leaving = match origin.whence {
        Whence::Saved => Leaving::Liked,
        Whence::Playlist => Leaving::Playlist(origin.id.clone()),
        _ => return None,
    };
    Some(DragOrigin::new(leaving))
}

/// What a song dragged with `tag` leaves when it moves, as `origin_tag` put it.
pub(crate) fn leaving(tag: &DragOrigin) -> Option<Leaving> {
    tag.get::<Leaving>().cloned()
}
