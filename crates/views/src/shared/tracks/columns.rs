use gpui::{Pixels, TextAlign, px};
use ui::rank::{ESSENTIAL, HANDY, NICE, SPARE, USEFUL};
use ui::{ColumnSpec, Sort, Width};

use crate::shared::cells::{DATE, NUMBER};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrackField {
    Index,
    Cover,
    Title,
    Artists,
    Album,
    Genre,
    AddedAt,
    LikedAt,
    AddedBy,
    PlayedAt,
    Plays,
    OwnPlays,
    Duration,
    Random,
}

const LENGTH: Pixels = px(84.);
const CREDITED: Pixels = px(144.);
const CONTRIBUTOR: Pixels = px(168.);
const FILED: Pixels = px(132.);
const ALBUM_LENGTH: Pixels = px(120.);
const ALBUM_PLAYS: Pixels = px(108.);

const COLUMN: ColumnSpec<TrackField> = ColumnSpec::filling(TrackField::Index);

const INDEX: ColumnSpec<TrackField> = ColumnSpec::numbering(TrackField::Index, NUMBER);

const COVER: ColumnSpec<TrackField> = ColumnSpec::artwork(TrackField::Cover);

const TITLE: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::Title,
    key: "title",
    header: "column-title",
    width: Width::Fill(0.515),
    rank: ESSENTIAL,
    ..COLUMN
};

/// The artists of a track, off until the listener turns the column on. While it is off, or once a
/// narrow table has no room for it, the artists draw under the title. Compact rows have no room
/// there, so they show the column until the listener hides it.
const ARTISTS: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::Artists,
    key: "artists",
    header: "column-artist",
    width: Width::Fill(0.212),
    rank: HANDY,
    folds: true,
    optional: true,
    ..COLUMN
};

const ALBUM: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::Album,
    key: "album",
    header: "column-album",
    width: Width::Fill(0.273),
    rank: SPARE,
    ..COLUMN
};

/// The genres a track is filed under, shown once the listener turns the column on. It ranks with
/// the album and sits after it, so a narrow table drops the genres first.
const GENRE: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::Genre,
    key: "genre",
    header: "column-genre",
    width: Width::Fixed(FILED),
    rank: SPARE,
    optional: true,
    ..COLUMN
};

const ADDED_AT: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::AddedAt,
    key: "added-at",
    header: "column-date-added",
    width: Width::Fixed(DATE),
    rank: NICE,
    first: Sort::Descending,
    ..COLUMN
};

/// The day a favorite was made, for a shelf that lists its whole catalog and so dates each row by
/// when it joined. It stays off until the listener turns it on, and sorts from the sort menu.
const LIKED_AT: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::LikedAt,
    key: "liked-at",
    header: "column-date-liked",
    optional: true,
    ..ADDED_AT
};

const ADDED_BY: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::AddedBy,
    key: "added-by",
    header: "column-added-by",
    width: Width::Fixed(CONTRIBUTOR),
    rank: NICE,
    ..COLUMN
};

const CREDITED_AT: ColumnSpec<TrackField> = ColumnSpec {
    width: Width::Fixed(CREDITED),
    ..ADDED_AT
};

const PLAYS: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::Plays,
    key: "plays",
    header: "column-plays",
    width: Width::Fixed(DATE),
    rank: NICE,
    ..COLUMN
};

/// The provider's play count of a song. A playlist may list its tracks without the count, so it
/// is loaded only once the listener turns the column on or sorts by it.
const LISTED_PLAYS: ColumnSpec<TrackField> = ColumnSpec {
    optional: true,
    ..PLAYS
};

/// How often the listener played a song, after Last.fm when it is linked and after the
/// listening history otherwise.
const OWN_PLAYS: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::OwnPlays,
    key: "own-plays",
    header: "column-own-plays",
    optional: true,
    ..PLAYS
};

const DURATION: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::Duration,
    key: "duration",
    header: "column-length",
    icon: Some("icons/clock.svg"),
    align: TextAlign::Right,
    width: Width::Fixed(LENGTH),
    rank: USEFUL,
    rigid: true,
    ..COLUMN
};

const PLAYED_AT: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::PlayedAt,
    key: "played-at",
    header: "column-played-at",
    width: Width::Fixed(px(168.)),
    rank: NICE,
    ..COLUMN
};

const ALBUM_TITLE: ColumnSpec<TrackField> = ColumnSpec {
    width: Width::Fill(0.665),
    ..TITLE
};

const ALBUM_PLAYCOUNT: ColumnSpec<TrackField> = ColumnSpec {
    width: Width::Fixed(ALBUM_PLAYS),
    ..PLAYS
};

const ALBUM_DURATION: ColumnSpec<TrackField> = ColumnSpec {
    width: Width::Fixed(ALBUM_LENGTH),
    ..DURATION
};

/// A shuffled order. It has no cells to draw, so it stays out of the column menu and is offered
/// in the Sort menu alone, see `TrackSource::sorts_by`.
const RANDOM: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::Random,
    key: "random",
    header: "column-random",
    optional: true,
    ..COLUMN
};

pub(crate) const LIBRARY_COLUMNS: &[ColumnSpec<TrackField>] = &[
    INDEX, COVER, TITLE, ARTISTS, ALBUM, GENRE, ADDED_AT, DURATION,
];

/// The listener's own playlists, which can also show how often each song was played.
pub(crate) const PLAYLIST_COLUMNS: &[ColumnSpec<TrackField>] = &[
    INDEX,
    COVER,
    TITLE,
    ARTISTS,
    ALBUM,
    GENRE,
    ADDED_AT,
    LISTED_PLAYS,
    OWN_PLAYS,
    DURATION,
];

/// The songs of the library page, which alone can date the favorites apart from the catalog.
pub(crate) const SONGS_COLUMNS: &[ColumnSpec<TrackField>] = &[
    INDEX, COVER, TITLE, ARTISTS, ALBUM, GENRE, ADDED_AT, LIKED_AT, DURATION, RANDOM,
];

pub(crate) const PLAYLIST_COLUMNS_SHARED: &[ColumnSpec<TrackField>] = &[
    INDEX,
    COVER,
    TITLE,
    ARTISTS,
    ALBUM,
    GENRE,
    CREDITED_AT,
    LISTED_PLAYS,
    OWN_PLAYS,
    DURATION,
];

pub(crate) const PLAYLIST_COLUMNS_BLEND: &[ColumnSpec<TrackField>] = &[
    INDEX,
    COVER,
    TITLE,
    ARTISTS,
    ALBUM,
    GENRE,
    ADDED_BY,
    LISTED_PLAYS,
    OWN_PLAYS,
    DURATION,
];

/// Internet radio stations, which have a name and a logo and none of a song's other columns.
pub(crate) const STATION_COLUMNS: &[ColumnSpec<TrackField>] = &[INDEX, COVER, TITLE];

pub(crate) const HISTORY_COLUMNS: &[ColumnSpec<TrackField>] = &[
    INDEX, COVER, TITLE, ARTISTS, ALBUM, GENRE, PLAYED_AT, DURATION,
];

pub(crate) const ARTIST_COLUMNS: &[ColumnSpec<TrackField>] = &[
    INDEX,
    COVER,
    TITLE,
    ARTISTS.ranked(SPARE),
    ALBUM.ranked(HANDY),
    PLAYS,
    DURATION,
];

pub(crate) const ARTIST_COLUMNS_LEAN: &[ColumnSpec<TrackField>] = &[
    INDEX,
    COVER,
    TITLE,
    ARTISTS.ranked(SPARE),
    ALBUM.ranked(HANDY),
    DURATION,
];

pub(crate) const ALBUM_COLUMNS: &[ColumnSpec<TrackField>] =
    &[INDEX, ALBUM_TITLE, ALBUM_PLAYCOUNT, ALBUM_DURATION];

pub(crate) const ALBUM_COLUMNS_LEAN: &[ColumnSpec<TrackField>] =
    &[INDEX, ALBUM_TITLE, ALBUM_DURATION];

pub(crate) fn playlist_columns(blend: bool, shared: bool) -> &'static [ColumnSpec<TrackField>] {
    match (blend, shared) {
        (true, _) => PLAYLIST_COLUMNS_BLEND,
        (false, true) => PLAYLIST_COLUMNS_SHARED,
        (false, false) => PLAYLIST_COLUMNS,
    }
}

pub(crate) fn artist_columns(playcounts: bool) -> &'static [ColumnSpec<TrackField>] {
    match playcounts {
        true => ARTIST_COLUMNS,
        false => ARTIST_COLUMNS_LEAN,
    }
}

pub(crate) fn album_columns(playcounts: bool) -> &'static [ColumnSpec<TrackField>] {
    match playcounts {
        true => ALBUM_COLUMNS,
        false => ALBUM_COLUMNS_LEAN,
    }
}
