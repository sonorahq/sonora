use std::cmp::Reverse;

use gpui::SharedString;
use music::{Arrival, Track};
use ui::Sort;

use super::TrackField;
use crate::shared::blend::Joined;
use crate::shared::text::{fold, holds};

/// Labels stored on a track for the optional metadata columns.
pub(super) fn words(track: &Track, field: TrackField) -> &[String] {
    match field {
        TrackField::Genre => &track.genres,
        TrackField::Mood => &track.meta.moods,
        TrackField::Tags => &track.meta.tags,
        _ => &[],
    }
}

/// Translates inferred moods while leaving provider and file labels as written.
pub(super) fn mood_label(mood: &str) -> SharedString {
    match mood.starts_with("mood-") {
        true => i18n::lookup(mood, None),
        false => mood.to_owned().into(),
    }
}

/// Puts `rows` in `direction` order by one field. Date added on a list that dates its rows
/// differently and date liked live outside the track, so the source orders those itself.
pub(super) fn by_field(
    tracks: Joined<'_, Track>,
    field: TrackField,
    direction: Sort,
    rows: &mut [usize],
) {
    let text =
        |row: usize, pick: fn(&Track) -> &str| fold(tracks.get(row).map(pick).unwrap_or_default());

    match field {
        TrackField::Title => ranked(rows, direction, |row| text(row, |track| &track.name)),
        TrackField::Artists => ranked(rows, direction, |row| text(row, |track| &track.artists)),
        TrackField::Album => ranked(rows, direction, |row| text(row, |track| &track.album)),
        TrackField::Genre | TrackField::Mood | TrackField::Tags => ranked(rows, direction, |row| {
            tracks
                .get(row)
                .map(|track| words(track, field))
                .unwrap_or_default()
                .iter()
                .map(|word| match field == TrackField::Mood {
                    true => fold(&mood_label(word)),
                    false => fold(word),
                })
                .collect::<Vec<_>>()
        }),
        TrackField::AddedAt | TrackField::PlayedAt => ranked(rows, direction, |row| {
            tracks.get(row).and_then(|track| track.added_at)
        }),
        TrackField::AddedBy => ranked(rows, direction, |row| text(row, contributor)),
        TrackField::Plays => ranked(rows, direction, |row| {
            tracks.get(row).and_then(|track| track.meta.playcount)
        }),
        TrackField::Bpm => {
            let bpm = |row| {
                tracks
                    .get(row)
                    .and_then(|track| track.meta.bpm)
                    .unwrap_or(f32::NEG_INFINITY)
            };
            rows.sort_by(|&a, &b| match direction {
                Sort::Ascending => bpm(a).total_cmp(&bpm(b)),
                Sort::Descending => bpm(b).total_cmp(&bpm(a)),
            });
        }
        TrackField::Year => ranked(rows, direction, |row| {
            tracks.get(row).and_then(|track| track.release_date)
        }),
        TrackField::Popularity => ranked(rows, direction, |row| {
            tracks.get(row).map(|track| track.popularity)
        }),
        TrackField::Duration => ranked(rows, direction, |row| {
            tracks.get(row).map(|track| track.duration)
        }),
        TrackField::Index | TrackField::Cover | TrackField::LikedAt | TrackField::Random => {
            ranked(rows, direction, |row| row)
        }
    }
}

/// Sorts `rows` by the key each one maps to, reading every key once. Rows whose keys tie keep
/// the order they came in, in either direction.
pub(super) fn ranked<K: Ord>(rows: &mut [usize], direction: Sort, key: impl Fn(usize) -> K) {
    match direction {
        Sort::Ascending => rows.sort_by_cached_key(|&row| key(row)),
        Sort::Descending => rows.sort_by_cached_key(|&row| Reverse(key(row))),
    }
}

/// Orders the rows of a list that comes in the order it was added, oldest first, so a
/// descending sort puts the latest addition on top whichever end the provider lists it at.
pub(super) fn by_arrival(arrival: Arrival, direction: Sort, rows: &mut [usize]) {
    rows.sort_unstable();
    let newest_first = matches!(arrival, Arrival::NewestFirst);
    let descending = matches!(direction, Sort::Descending);
    if newest_first != descending {
        rows.reverse();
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
        TrackField::Genre | TrackField::Tags => Some(match words(track, field).first() {
            Some(genre) => SharedString::from(genre.clone()),
            None => initial(""),
        }),
        TrackField::Mood => Some(match track.meta.moods.first() {
            Some(mood) => mood_label(mood),
            None => initial(""),
        }),
        TrackField::AddedBy => Some(initial(contributor(track))),
        _ => None,
    }
}

fn contributor(track: &Track) -> &str {
    track
        .meta
        .added_by
        .as_ref()
        .map(|added| added.name.as_str())
        .unwrap_or_default()
}

pub(crate) fn initial(text: &str) -> SharedString {
    text.chars()
        .next()
        .filter(|first| first.is_alphabetic())
        .map(|first| SharedString::from(first.to_uppercase().collect::<String>()))
        .unwrap_or_else(|| SharedString::from("#"))
}

pub(super) fn hits(track: &Track, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }

    [&*track.name, &*track.artists, &*track.album]
        .into_iter()
        .chain(std::iter::once(contributor(track)))
        .any(|field| holds(field, query))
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
