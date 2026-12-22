use gpui::SharedString;
use logic::tables::contributor;
pub(super) use logic::tables::{by_arrival, hits, ranked};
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
        TrackField::Title => Some(initial(&track.name)),
        TrackField::Artists => Some(initial(&track.artists)),
        TrackField::Album => Some(initial(&track.album)),
        TrackField::Genre => Some(match track.genres.first() {
            Some(genre) => SharedString::from(genre.clone()),
            None => initial(""),
        }),
        TrackField::AddedBy => Some(initial(contributor(track))),
        _ => None,
    }
}

fn genres_of<'a>(tracks: Joined<'a, Track>, index: usize) -> &'a [String] {
    tracks
        .get(index)
        .map(|track| track.genres.as_slice())
        .unwrap_or_default()
}

pub(crate) fn initial(text: &str) -> SharedString {
    text.chars()
        .next()
        .filter(|first| first.is_alphabetic())
        .map(|first| SharedString::from(first.to_uppercase().collect::<String>()))
        .unwrap_or_else(|| SharedString::from("#"))
}

#[cfg(test)]
mod tests {
    use super::initial;

    #[test]
    fn letters_bucket_under_their_uppercase_form() {
        assert_eq!(initial("bark at the moon"), "B");
        assert_eq!(initial("Bark at the Moon"), "B");
    }

    #[test]
    fn cyrillic_keeps_its_own_letter() {
        assert_eq!(initial("прощай"), "П");
        assert_eq!(initial("Ялта"), "Я");
    }

    #[test]
    fn digits_punctuation_and_emptiness_share_one_bucket() {
        assert_eq!(initial("99 Luftballons"), "#");
        assert_eq!(initial("!!!"), "#");
        assert_eq!(initial(" leading space"), "#");
        assert_eq!(initial(""), "#");
    }

    #[test]
    fn multi_char_uppercase_is_kept_whole() {
        assert_eq!(initial("ßeta"), "SS");
    }
}
