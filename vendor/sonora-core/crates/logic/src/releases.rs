//! The releases of the artists a listener follows: one feed merged out of what each artist put
//! out, newest first, and grouped by the week or the month it came out in.

use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;

use jiff::{Span, Timestamp, civil::Date, tz::TimeZone};
use music::{Album, ArtistCatalogue, ArtistRef, ItemId, ReleaseDate, ReleaseType, SavedArtist};

/// How many more months each load of older releases reaches back.
pub const MONTHS_PER_LOAD: i32 = 6;
/// How many of the newest releases are stored apart from the feed, for a shelf that shows them
/// without reading it.
pub const LATEST: usize = 20;

/// The kinds of release the feed can be filtered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReleaseKind {
    Album,
    /// Singles and EPs, which providers file together.
    Single,
    Compilation,
    /// A release by someone else that a followed artist guests on.
    AppearsOn,
}

impl ReleaseKind {
    /// Every kind, in the order the filter lists them.
    pub const ALL: [Self; 4] = [
        Self::Album,
        Self::Single,
        Self::Compilation,
        Self::AppearsOn,
    ];

    /// The kind of an artist's own release.
    pub fn of(release_type: ReleaseType) -> Self {
        match release_type {
            ReleaseType::Single | ReleaseType::Ep => Self::Single,
            ReleaseType::Compilation => Self::Compilation,
            ReleaseType::Album | ReleaseType::Audiobook | ReleaseType::Podcast => Self::Album,
        }
    }
}

/// One release in the feed, with the day it came out as `YYYY-MM-DD`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRelease {
    pub album: Album,
    pub kind: ReleaseKind,
    pub day: ReleaseDate,
}

/// The stretch of time a group of the feed's releases came out in, seen from today. Weeks
/// start on Monday.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReleasePeriod {
    ThisWeek,
    LastWeek,
    /// A calendar month before last week, or the part of the current month before it.
    Month {
        year: i16,
        month: i8,
    },
}

/// The releases that came out in one period, as indices into the feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseGroup {
    pub period: ReleasePeriod,
    pub releases: Vec<usize>,
}

/// Keeps confirmed edits visible until the provider's followed list catches up.
pub fn reconcile_follows(
    artists: &mut Vec<SavedArtist>,
    changes: &mut HashMap<ItemId, Option<SavedArtist>>,
) {
    if changes.is_empty() {
        return;
    }
    let listed: HashSet<&ItemId> = artists.iter().map(|artist| &artist.id).collect();
    changes.retain(|id, change| listed.contains(id) != change.is_some());
    artists.retain(|artist| !matches!(changes.get(&artist.id), Some(None)));
    artists.extend(changes.values().flatten().cloned());
}

pub fn today() -> Date {
    Timestamp::now()
        .to_zoned_datetime(TimeZone::system())
        .date()
}

/// Keeps each cutoff anchored to today, including when a shorter month clamps the day.
pub fn history(today: Date, months: i32) -> RangeInclusive<Date> {
    today.saturating_sub(Span::new().months(months))..=today
}

/// The releases of the given kinds, grouped by the period they came out in, newest first.
pub fn groups(releases: &[NewRelease], kinds: &HashSet<ReleaseKind>) -> Vec<ReleaseGroup> {
    grouped(releases, kinds, today())
}

/// What [`groups`] gives, seen from `today`. The feed is already sorted newest first, so a period's
/// releases sit next to each other.
pub fn grouped(
    releases: &[NewRelease],
    kinds: &HashSet<ReleaseKind>,
    today: Date,
) -> Vec<ReleaseGroup> {
    let monday = today.saturating_sub(Span::new().days(today.weekday().to_monday_zero_offset()));
    let last_monday = monday.saturating_sub(Span::new().weeks(1));
    let mut groups: Vec<ReleaseGroup> = Vec::new();
    for (index, release) in releases.iter().enumerate() {
        if !kinds.contains(&release.kind) {
            continue;
        }
        let Some(day) = release.day.full_day() else {
            continue;
        };
        let period = match day {
            day if day >= monday => ReleasePeriod::ThisWeek,
            day if day >= last_monday => ReleasePeriod::LastWeek,
            day => ReleasePeriod::Month {
                year: day.year(),
                month: day.month(),
            },
        };
        match groups.last_mut() {
            Some(last) if last.period == period => last.releases.push(index),
            _ => groups.push(ReleaseGroup {
                period,
                releases: vec![index],
            }),
        }
    }
    groups
}

/// Merges the releases in the date window and reports whether any precede it. An artist's own
/// release wins over the same one listed as an appearance.
pub fn merge<'a>(
    gathered: impl Iterator<Item = &'a (SavedArtist, ArtistCatalogue)> + Clone,
    window: RangeInclusive<Date>,
) -> (Vec<NewRelease>, bool) {
    let mut placed = HashSet::new();
    let mut releases: Vec<NewRelease> = Vec::new();
    let mut has_older = false;
    let own = gathered.clone().flat_map(|(artist, catalogue)| {
        catalogue
            .albums
            .iter()
            .map(move |album| (artist, album, ReleaseKind::of(album.release_type)))
    });
    let guest = gathered.flat_map(|(artist, catalogue)| {
        catalogue
            .appears_on
            .iter()
            .map(move |album| (artist, album, ReleaseKind::AppearsOn))
    });
    for (artist, album, kind) in own.chain(guest) {
        if album.id.is_empty() {
            continue;
        }
        let Some(released) = album.release_date else {
            continue;
        };
        let Some(day) = released.full_day() else {
            continue;
        };
        if !placed.insert(&album.id) {
            continue;
        }
        has_older |= day < *window.start();
        if !window.contains(&day) {
            continue;
        }
        let credited = ArtistRef {
            name: artist.name.clone(),
            id: Some(artist.id.clone()),
            ..Default::default()
        };
        releases.push(NewRelease {
            album: album.clone().credit(&credited),
            kind,
            day: released,
        });
    }
    releases.sort_by(|left, right| {
        right
            .day
            .cmp(&left.day)
            .then_with(|| left.album.name.cmp(&right.album.name))
            .then_with(|| left.album.id.cmp(&right.album.id))
    });
    (releases, has_older)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn album(id: &str, name: &str, date: &str, release_type: ReleaseType) -> Album {
        Album {
            id: ItemId::provider(id),
            name: name.to_owned(),
            release_date: ReleaseDate::parse(date),
            release_type,
            ..Default::default()
        }
    }

    fn artist(id: &str) -> SavedArtist {
        SavedArtist {
            id: ItemId::provider(id),
            name: id.to_uppercase(),
            ..Default::default()
        }
    }

    #[test]
    fn confirmed_follows_override_a_stale_provider_listing() {
        let mut changes = HashMap::from([
            (ItemId::provider("added"), Some(artist("added"))),
            (ItemId::provider("removed"), None),
        ]);
        let mut listed = vec![artist("removed")];
        reconcile_follows(&mut listed, &mut changes);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id.as_str(), "added");
        assert_eq!(changes.len(), 2);

        reconcile_follows(&mut listed, &mut changes);
        assert_eq!(listed.len(), 1);
        assert!(changes.is_empty());
    }

    fn ids(releases: &[NewRelease]) -> Vec<&str> {
        releases
            .iter()
            .map(|release| release.album.id.as_str())
            .collect()
    }

    #[test]
    fn a_day_needs_a_full_date() {
        let day_of = |value| ReleaseDate::parse(value).and_then(ReleaseDate::full_day);
        assert_eq!(day_of("2024-05-17"), Some(date(2024, 5, 17)));
        assert_eq!(day_of("2024-05-17T00:00:00Z"), Some(date(2024, 5, 17)));
        assert_eq!(day_of("2024"), None);
        assert_eq!(day_of("2024-05"), None);
        assert_eq!(day_of(""), None);
        assert_eq!(day_of("2024-13-01"), None);
        assert_eq!(day_of("2024-05-00"), None);
        assert_eq!(day_of("2024-02-30"), None);
        assert_eq!(day_of("May 17, 2024"), None);
    }

    #[test]
    fn the_feed_runs_newest_first_and_by_name_within_a_day() {
        let gathered = [
            (
                artist("a"),
                ArtistCatalogue {
                    albums: vec![
                        album("old", "Old", "2020-01-01", ReleaseType::Album),
                        album("zed", "Zed", "2024-05-17", ReleaseType::Single),
                        album("earlier", "Earlier", "2024-05-16", ReleaseType::Single),
                        album("future", "Future", "2024-11-18", ReleaseType::Album),
                    ],
                    ..Default::default()
                },
            ),
            (
                artist("b"),
                ArtistCatalogue {
                    albums: vec![album("abc", "Abc", "2024-05-17", ReleaseType::Album)],
                    ..Default::default()
                },
            ),
        ];

        let today = date(2024, 11, 17);
        let (recent, has_older) = merge(gathered.iter(), history(today, MONTHS_PER_LOAD));
        assert_eq!(ids(&recent), ["abc", "zed"]);
        assert!(has_older);
        let (earlier, has_older) = merge(gathered.iter(), history(today, 2 * MONTHS_PER_LOAD));
        assert_eq!(ids(&earlier), ["abc", "zed", "earlier"]);
        assert!(has_older);
        let (empty, has_older) =
            merge(gathered.iter(), history(date(2025, 5, 19), MONTHS_PER_LOAD));
        assert!(empty.is_empty());
        assert!(has_older);
        let (all, has_older) = merge(gathered.iter(), history(today, 60));
        assert_eq!(ids(&all), ["abc", "zed", "earlier", "old"]);
        assert!(!has_older);
        let month_end = date(2024, 8, 31);
        assert_eq!(*history(month_end, 6).start(), date(2024, 2, 29));
        assert_eq!(*history(month_end, 12).start(), date(2023, 8, 31));
    }

    #[test]
    fn a_release_without_a_full_date_is_left_out() {
        let gathered = [(
            artist("a"),
            ArtistCatalogue {
                albums: vec![
                    album("year", "Year", "2005", ReleaseType::Album),
                    album("day", "Day", "2005-03-01", ReleaseType::Album),
                ],
                ..Default::default()
            },
        )];

        let (releases, _) = merge(gathered.iter(), Date::MIN..=Date::MAX);
        assert_eq!(ids(&releases), ["day"]);
    }

    #[test]
    fn a_shared_release_is_listed_once_and_as_its_own_artists() {
        let shared = album("duet", "Duet", "2024-01-01", ReleaseType::Single);
        let gathered = [
            (
                artist("guest"),
                ArtistCatalogue {
                    appears_on: vec![shared.clone()],
                    ..Default::default()
                },
            ),
            (
                artist("host"),
                ArtistCatalogue {
                    albums: vec![shared],
                    ..Default::default()
                },
            ),
        ];

        let (releases, _) = merge(gathered.iter(), Date::MIN..=Date::MAX);
        assert_eq!(ids(&releases), ["duet"]);
        assert_eq!(releases[0].kind, ReleaseKind::Single);
        assert_eq!(releases[0].album.artists, "HOST");
    }

    #[test]
    fn eps_count_as_singles() {
        assert_eq!(ReleaseKind::of(ReleaseType::Ep), ReleaseKind::Single);
        assert_eq!(
            ReleaseKind::of(ReleaseType::Compilation),
            ReleaseKind::Compilation
        );
    }

    #[test]
    fn groups_split_at_monday_and_by_month_before_last_week() {
        let gathered = [(
            artist("a"),
            ArtistCatalogue {
                albums: vec![
                    album("sunday", "Sunday", "2024-11-17", ReleaseType::Single),
                    album("monday", "Monday", "2024-11-11", ReleaseType::Album),
                    album("friday", "Friday", "2024-11-08", ReleaseType::Single),
                    album(
                        "sunday-before",
                        "Sunday before",
                        "2024-11-03",
                        ReleaseType::Album,
                    ),
                    album("first", "First", "2024-11-01", ReleaseType::Compilation),
                    album("october", "October", "2024-10-25", ReleaseType::Single),
                ],
                ..Default::default()
            },
        )];
        let (releases, _) = merge(gathered.iter(), Date::MIN..=Date::MAX);
        // 2024-11-17 is a Sunday, so this week began on the 11th and last week on the 4th.
        let today = date(2024, 11, 17);
        let shape = |kinds: &HashSet<ReleaseKind>| {
            grouped(&releases, kinds, today)
                .into_iter()
                .map(|group| {
                    let ids: Vec<_> = group
                        .releases
                        .iter()
                        .map(|&index| releases[index].album.id.as_str().to_owned())
                        .collect();
                    (group.period, ids)
                })
                .collect::<Vec<_>>()
        };
        let november = ReleasePeriod::Month {
            year: 2024,
            month: 11,
        };
        let october = ReleasePeriod::Month {
            year: 2024,
            month: 10,
        };

        let all: HashSet<_> = ReleaseKind::ALL.into_iter().collect();
        assert_eq!(
            shape(&all),
            [
                (
                    ReleasePeriod::ThisWeek,
                    vec!["sunday".to_owned(), "monday".to_owned()]
                ),
                (ReleasePeriod::LastWeek, vec!["friday".to_owned()]),
                (
                    november,
                    vec!["sunday-before".to_owned(), "first".to_owned()]
                ),
                (october, vec!["october".to_owned()]),
            ]
        );

        let singles: HashSet<_> = [ReleaseKind::Single].into_iter().collect();
        assert_eq!(
            shape(&singles),
            [
                (ReleasePeriod::ThisWeek, vec!["sunday".to_owned()]),
                (ReleasePeriod::LastWeek, vec!["friday".to_owned()]),
                (october, vec!["october".to_owned()]),
            ]
        );
    }
}
