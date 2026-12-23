use gpui::SharedString;
pub(super) use logic::tables::{by_arrival, hits, ranked};
use logic::tables::{contributor, initial};
use music::Track;
use ui::Sort;

use super::TrackField;
use crate::shared::blend::Joined;
use crate::shared::text::fold;

/// Puts `rows` in `direction` order by one field. Date added on a list that dates its rows
/// differently and date liked live outside the track, so the source orders those itself.
pub(super) fn by_field(
    tracks: Joined<'_, Track>,
    field: TrackField,
    direction: Sort,
    rows: &mut [usize],
) {
    let descending = matches!(direction, Sort::Descending);
    let text =
        |row: usize, pick: fn(&Track) -> &str| fold(tracks.get(row).map(pick).unwrap_or_default());

    match field {
        TrackField::Title => ranked(rows, descending, |row| text(row, |track| &track.name)),
        TrackField::Artists => ranked(rows, descending, |row| text(row, |track| &track.artists)),
        TrackField::Album => ranked(rows, descending, |row| text(row, |track| &track.album)),
        TrackField::Genre => ranked(rows, descending, |row| {
            genres_of(tracks, row)
                .iter()
                .map(|genre| fold(genre))
                .collect::<Vec<_>>()
        }),
        TrackField::AddedAt | TrackField::PlayedAt => ranked(rows, descending, |row| {
            tracks.get(row).and_then(|track| track.added_at)
        }),
        TrackField::AddedBy => ranked(rows, descending, |row| text(row, contributor)),
        TrackField::Plays => ranked(rows, descending, |row| {
            tracks.get(row).and_then(|track| track.meta.playcount)
        }),
        TrackField::Duration => ranked(rows, descending, |row| {
            tracks.get(row).map(|track| track.duration)
        }),
        TrackField::Index | TrackField::Cover | TrackField::LikedAt | TrackField::Random => {
            ranked(rows, descending, |row| row)
        }
    }
}

pub(super) fn group(
    tracks: Joined<'_, Track>,
    field: TrackField,
    row: usize,
) -> Option<SharedString> {
    let track = tracks.get(row)?;

    match field {
        TrackField::Title => Some(initial(&track.name).into()),
        TrackField::Artists => Some(initial(&track.artists).into()),
        TrackField::Album => Some(initial(&track.album).into()),
        TrackField::Genre => Some(match track.genres.first() {
            Some(genre) => SharedString::from(genre.clone()),
            None => initial("").into(),
        }),
        TrackField::AddedBy => Some(initial(contributor(track)).into()),
        _ => None,
    }
}

fn genres_of<'a>(tracks: Joined<'a, Track>, index: usize) -> &'a [String] {
    tracks
        .get(index)
        .map(|track| track.genres.as_slice())
        .unwrap_or_default()
}
