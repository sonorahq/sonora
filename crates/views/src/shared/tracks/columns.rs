use gpui::{Pixels, TextAlign, px};
use ui::rank::{ESSENTIAL, HANDY, NICE, SPARE, USEFUL};
use ui::{ColumnSpec, Sort, Width};

use crate::shared::cells::{DATE, NUMBER, YEAR};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrackField {
    Index,
    Cover,
    Title,
    Artists,
    Album,
    Genre,
    Year,
    AddedAt,
    LikedAt,
    AddedBy,
    PlayedAt,
    Plays,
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

/// The release year, with all available date components used for sorting.
const RELEASE_YEAR: ColumnSpec<TrackField> = ColumnSpec {
    field: TrackField::Year,
    key: "year",
    header: "column-year",
    align: TextAlign::Right,
    width: Width::Fixed(YEAR),
    rank: HANDY,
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

const OPTIONAL_ADDED_AT: ColumnSpec<TrackField> = ColumnSpec {
    optional: true,
    ..ADDED_AT
};

/// The day a track was favorited. The column stays off until the listener turns it on.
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

/// The artists of an album's track. They stay off in compact rows too and never fold, since the
/// title names the ones the album does not credit while the column is out.
const ALBUM_ARTISTS: ColumnSpec<TrackField> = ColumnSpec {
    folds: false,
    ..ARTISTS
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

pub(crate) const PLAYLIST_COLUMNS: &[ColumnSpec<TrackField>] = &[
    INDEX,
    COVER,
    TITLE,
    ARTISTS,
    ALBUM,
    GENRE,
    RELEASE_YEAR,
    ADDED_AT,
    LIKED_AT,
    DURATION,
    RANDOM,
];

/// The songs of the library page.
pub(crate) const SONGS_COLUMNS: &[ColumnSpec<TrackField>] = &[
    INDEX,
    COVER,
    TITLE,
    ARTISTS,
    ALBUM,
    GENRE,
    RELEASE_YEAR,
    ADDED_AT,
    LIKED_AT,
    DURATION,
    RANDOM,
];

pub(crate) const PLAYLIST_COLUMNS_SHARED: &[ColumnSpec<TrackField>] = &[
    INDEX,
    COVER,
    TITLE,
    ARTISTS,
    ALBUM,
    GENRE,
    RELEASE_YEAR,
    CREDITED_AT,
    LIKED_AT,
    DURATION,
    RANDOM,
];

pub(crate) const PLAYLIST_COLUMNS_BLEND: &[ColumnSpec<TrackField>] = &[
    INDEX,
    COVER,
    TITLE,
    ARTISTS,
    ALBUM,
    GENRE,
    RELEASE_YEAR,
    ADDED_BY,
    OPTIONAL_ADDED_AT,
    LIKED_AT,
    DURATION,
    RANDOM,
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

pub(crate) const ALBUM_COLUMNS: &[ColumnSpec<TrackField>] = &[
    INDEX,
    ALBUM_TITLE,
    ALBUM_ARTISTS,
    GENRE,
    RELEASE_YEAR,
    OPTIONAL_ADDED_AT,
    LIKED_AT,
    ALBUM_PLAYCOUNT,
    ALBUM_DURATION,
    RANDOM,
];

pub(crate) const ALBUM_COLUMNS_LEAN: &[ColumnSpec<TrackField>] = &[
    INDEX,
    ALBUM_TITLE,
    ALBUM_ARTISTS,
    GENRE,
    RELEASE_YEAR,
    OPTIONAL_ADDED_AT,
    LIKED_AT,
    ALBUM_DURATION,
    RANDOM,
];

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_album_opens_without_its_artist_column_in_compact_rows_too() {
        for columns in [ALBUM_COLUMNS, ALBUM_COLUMNS_LEAN] {
            let artists = columns
                .iter()
                .find(|spec| spec.field == TrackField::Artists)
                .expect("an album offers its artists");
            assert!(artists.off_by_default(true));
            assert!(artists.off_by_default(false));
        }
    }
}
