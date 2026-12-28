//! Sorts, filters and searches the lists of the library and of a playlist, by the rules of the
//! desktop app's tables. The app asks which orders and filters fit a list and shows only those.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use logic::tables::{by_arrival, contributor, initial, ranked};
use logic::text::fold;
use music::{Album, Arrival, ItemId, Playlist, SavedArtist, Track, TrackId};

use crate::folders::PlaylistRow;

/// What a list can be ordered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum SortField {
    Title,
    Artist,
    Album,
    Genre,
    DateAdded,
    DateLiked,
    AddedBy,
    Length,
    Name,
    Owner,
    Year,
    Modified,
    Tracks,
    /// A shuffled order that holds still while the seed stays the same.
    Random,
}

/// The order the listener chose for a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Sorting {
    pub field: SortField,
    pub descending: bool,
}

/// Two ends of a range filter, both kept.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct Span {
    pub low: f64,
    pub high: f64,
}

impl Span {
    /// Whether `value` lies between the ends, with the half step of room the desktop gives.
    fn keeps(&self, value: f64) -> bool {
        value >= self.low - 0.5 && value <= self.high + 0.5
    }

    fn around(values: impl Iterator<Item = f64>) -> Option<Self> {
        values.fold(None, |span, value| match span {
            None => Some(Self {
                low: value,
                high: value,
            }),
            Some(Self { low, high }) => Some(Self {
                low: low.min(value),
                high: high.max(value),
            }),
        })
    }
}

/// The filters set on a list. One that does not fit the list is ignored.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct Sieve {
    /// The lengths of songs to keep, in seconds.
    pub duration: Option<Span>,
    pub years: Option<Span>,
    pub tracks: Option<Span>,
    pub hide_explicit: bool,
    pub favorites: bool,
    pub by_you: bool,
}

/// How the listener wants a list shown. No sorting leaves the order the list came in.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct Arrangement {
    pub sorting: Option<Sorting>,
    pub sieve: Sieve,
    /// Keys the random order.
    pub seed: u64,
}

/// An order a list can be put in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SortChoice {
    pub field: SortField,
    /// Whether the order starts from the far end when it is first chosen, as dates do.
    pub descends_first: bool,
    /// False for an order that has no other direction.
    pub directed: bool,
}

/// The orders and filters that make sense for a list. A range is the span its rows cover.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct Choices {
    pub sorts: Vec<SortChoice>,
    pub duration: Option<Span>,
    pub years: Option<Span>,
    pub tracks: Option<Span>,
    pub hide_explicit: bool,
    pub favorites: bool,
    pub by_you: bool,
}

impl Choices {
    fn sorted_by(fields: impl IntoIterator<Item = SortField>) -> Vec<SortChoice> {
        fields
            .into_iter()
            .map(|field| SortChoice {
                field,
                descends_first: matches!(
                    field,
                    SortField::DateAdded | SortField::DateLiked | SortField::Modified
                ),
                directed: field != SortField::Random,
            })
            .collect()
    }
}

/// The favorites of a catalog library and when each was made, where that is known.
pub(crate) type Likes<K> = HashMap<K, Option<i64>>;

/// What an order or a filter of songs needs besides the songs.
#[derive(Default)]
pub(crate) struct SongContext<'a> {
    /// Which end holds the latest addition, for a list that dates no rows.
    pub arrival: Option<Arrival>,
    /// The favorites, for a list that holds more than those.
    pub likes: Option<&'a Likes<TrackId>>,
}

fn holds(haystack: &str, needle: &str) -> bool {
    fold(haystack).contains(needle)
}

fn dealt(seed: u64, id: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    (seed, id).hash(&mut hasher);
    hasher.finish()
}

/// The positions of the songs the filters keep, in the chosen order.
pub(crate) fn songs(
    tracks: &[Track],
    wanted: &Arrangement,
    context: &SongContext<'_>,
) -> Vec<usize> {
    let sieve = &wanted.sieve;
    let liked = |track: &Track| track.id.as_ref().and_then(|id| context.likes?.get(id));
    let mut rows: Vec<usize> = tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| {
            !(sieve.hide_explicit && track.explicit)
                && sieve
                    .duration
                    .is_none_or(|span| span.keeps(track.duration.as_secs_f64()))
                && !(sieve.favorites && context.likes.is_some() && liked(track).is_none())
        })
        .map(|(row, _)| row)
        .collect();
    let Some(Sorting { field, descending }) = wanted.sorting else {
        return rows;
    };
    let at = |row: usize| &tracks[row];
    match field {
        SortField::Title | SortField::Name => {
            ranked(&mut rows, descending, |row| fold(&at(row).name))
        }
        SortField::Artist => ranked(&mut rows, descending, |row| fold(&at(row).artists)),
        SortField::Album => ranked(&mut rows, descending, |row| fold(&at(row).album)),
        SortField::Genre => ranked(&mut rows, descending, |row| {
            at(row)
                .genres
                .iter()
                .map(|genre| fold(genre))
                .collect::<Vec<_>>()
        }),
        SortField::DateAdded => match context.arrival {
            Some(arrival) => by_arrival(arrival, descending, &mut rows),
            None => ranked(&mut rows, descending, |row| at(row).added_at),
        },
        SortField::DateLiked => ranked(&mut rows, descending, |row| {
            liked(at(row)).copied().flatten()
        }),
        SortField::AddedBy => ranked(&mut rows, descending, |row| fold(contributor(at(row)))),
        SortField::Length => ranked(&mut rows, descending, |row| at(row).duration),
        SortField::Random => rows.sort_by_cached_key(|&row| {
            let id = &at(row).id;
            // a track with no id has nothing steady to hash, so its row stands in for one
            dealt(wanted.seed, (id, id.is_none().then_some(row)))
        }),
        SortField::Owner | SortField::Year | SortField::Modified | SortField::Tracks => {}
    }
    rows
}

/// The heading every song stands under in the chosen order, none for an order without headings.
pub(crate) fn song_headings(tracks: &[Track], wanted: &Arrangement) -> Vec<String> {
    let under: fn(&Track) -> String = match wanted.sorting.map(|sorting| sorting.field) {
        Some(SortField::Title | SortField::Name) => |track| initial(&track.name),
        Some(SortField::Artist) => |track| initial(&track.artists),
        Some(SortField::Album) => |track| initial(&track.album),
        Some(SortField::Genre) => {
            |track| track.genres.first().cloned().unwrap_or_else(|| initial(""))
        }
        Some(SortField::AddedBy) => |track| initial(contributor(track)),
        _ => return Vec::new(),
    };
    tracks.iter().map(under).collect()
}

/// The orders and filters `tracks` can be put through.
pub(crate) fn song_choices(tracks: &[Track], context: &SongContext<'_>) -> Choices {
    let any = |has: fn(&Track) -> bool| tracks.iter().any(has);
    let dated = context.arrival.is_some() || any(|track| track.added_at.is_some());
    let liked = context
        .likes
        .is_some_and(|likes| likes.values().any(Option::is_some));
    let fields = [
        (SortField::Title, true),
        (SortField::Artist, any(|track| !track.artists.is_empty())),
        (SortField::Album, any(|track| !track.album.is_empty())),
        (SortField::Genre, any(|track| !track.genres.is_empty())),
        (SortField::DateAdded, dated),
        (SortField::DateLiked, liked),
        (
            SortField::AddedBy,
            any(|track| track.meta.added_by.is_some()),
        ),
        (SortField::Length, true),
        (SortField::Random, true),
    ];
    Choices {
        sorts: Choices::sorted_by(
            fields
                .into_iter()
                .filter(|(_, fits)| *fits)
                .map(|(field, _)| field),
        ),
        duration: Span::around(tracks.iter().map(|track| track.duration.as_secs_f64())),
        hide_explicit: true,
        favorites: context.likes.is_some(),
        ..Choices::default()
    }
}

/// The positions of the songs an in-page search finds.
pub(crate) fn find_songs<'a>(
    tracks: impl Iterator<Item = Option<&'a Track>>,
    query: &str,
) -> Vec<u32> {
    let query = fold(query.trim());
    let hit = |track: &Track| {
        [
            &*track.name,
            &*track.artists,
            &*track.album,
            contributor(track),
        ]
        .into_iter()
        .any(|field| holds(field, &query))
    };
    places(tracks.map(|track| track.is_some_and(hit)))
}

/// The positions in a list where `hits` holds.
fn places(hits: impl Iterator<Item = bool>) -> Vec<u32> {
    hits.enumerate()
        .filter(|(_, hit)| *hit)
        .map(|(row, _)| row as u32)
        .collect()
}

/// The positions of the albums the filters keep, in the chosen order.
pub(crate) fn albums(
    albums: &[Album],
    wanted: &Arrangement,
    likes: Option<&Likes<ItemId>>,
) -> Vec<usize> {
    let sieve = &wanted.sieve;
    let liked = |album: &Album| likes?.get(&album.id);
    let mut rows: Vec<usize> = albums
        .iter()
        .enumerate()
        .filter(|(_, album)| {
            !(sieve.favorites && likes.is_some() && liked(album).is_none())
                && sieve
                    .years
                    .is_none_or(|span| album.year != 0 && span.keeps(album.year.into()))
                && sieve.tracks.is_none_or(|span| {
                    album.track_count != 0 && span.keeps(album.track_count.into())
                })
        })
        .map(|(row, _)| row)
        .collect();
    let Some(Sorting { field, descending }) = wanted.sorting else {
        return rows;
    };
    let at = |row: usize| &albums[row];
    match field {
        SortField::Album | SortField::Title | SortField::Name => {
            ranked(&mut rows, descending, |row| fold(&at(row).name));
        }
        SortField::Artist => ranked(&mut rows, descending, |row| fold(&at(row).artists)),
        SortField::Year => ranked(&mut rows, descending, |row| {
            (at(row).year, at(row).release_date)
        }),
        SortField::DateAdded => ranked(&mut rows, descending, |row| at(row).added_at),
        SortField::DateLiked => ranked(&mut rows, descending, |row| {
            liked(at(row)).copied().flatten()
        }),
        SortField::Tracks => ranked(&mut rows, descending, |row| at(row).track_count),
        SortField::Random => rows.sort_by_cached_key(|&row| dealt(wanted.seed, &at(row).id)),
        SortField::Genre
        | SortField::AddedBy
        | SortField::Length
        | SortField::Owner
        | SortField::Modified => {}
    }
    rows
}

/// The heading every album stands under in the chosen order, none for an order without headings.
pub(crate) fn album_headings(albums: &[Album], wanted: &Arrangement) -> Vec<String> {
    let under: fn(&Album) -> String = match wanted.sorting.map(|sorting| sorting.field) {
        Some(SortField::Album | SortField::Title | SortField::Name) => |album| initial(&album.name),
        Some(SortField::Artist) => |album| initial(&album.artists),
        Some(SortField::Year) => |album| match album.year {
            0 => "Unknown".to_owned(),
            year => year.to_string(),
        },
        _ => return Vec::new(),
    };
    albums.iter().map(under).collect()
}

pub(crate) fn album_choices(albums: &[Album], likes: Option<&Likes<ItemId>>) -> Choices {
    let liked = likes.is_some_and(|likes| likes.values().any(Option::is_some));
    let fields = [
        (SortField::Album, true),
        (SortField::Artist, true),
        (SortField::Year, true),
        (
            SortField::DateAdded,
            albums.iter().any(|album| album.added_at.is_some()),
        ),
        (SortField::DateLiked, liked),
        (SortField::Tracks, true),
        (SortField::Random, true),
    ];
    Choices {
        sorts: Choices::sorted_by(
            fields
                .into_iter()
                .filter(|(_, fits)| *fits)
                .map(|(field, _)| field),
        ),
        years: Span::around(
            albums
                .iter()
                .filter(|album| album.year > 0)
                .map(|album| album.year.into()),
        ),
        tracks: counts(albums.iter().map(|album| album.track_count)),
        favorites: likes.is_some(),
        ..Choices::default()
    }
}

fn counts(tracks: impl Iterator<Item = u32>) -> Option<Span> {
    Span::around(tracks.filter(|count| *count > 0).map(f64::from))
}

/// The positions of `names` in the order the listener chose for a list of playlists. Only an order
/// by name reaches the folders in it, since a folder has no owner, count or date of its own.
pub(crate) fn folders(names: &[&str], wanted: &Arrangement) -> Vec<usize> {
    let mut rows: Vec<usize> = (0..names.len()).collect();
    if let Some(Sorting {
        field: SortField::Name | SortField::Title,
        descending,
    }) = wanted.sorting
    {
        ranked(&mut rows, descending, |row| fold(names[row]));
    }
    rows
}

/// The positions of the playlists the filters keep, in the chosen order.
pub(crate) fn playlists(playlists: &[Playlist], wanted: &Arrangement) -> Vec<usize> {
    let sieve = &wanted.sieve;
    let mut rows: Vec<usize> = playlists
        .iter()
        .enumerate()
        .filter(|(_, list)| {
            (!sieve.by_you || list.owned)
                && sieve
                    .tracks
                    .is_none_or(|span| list.track_count > 0 && span.keeps(list.track_count.into()))
        })
        .map(|(row, _)| row)
        .collect();
    let Some(Sorting { field, descending }) = wanted.sorting else {
        return rows;
    };
    let at = |row: usize| &playlists[row];
    match field {
        SortField::Name | SortField::Title => {
            ranked(&mut rows, descending, |row| fold(&at(row).name))
        }
        SortField::Owner => ranked(&mut rows, descending, |row| fold(&at(row).owner)),
        SortField::Modified | SortField::DateAdded => {
            ranked(&mut rows, descending, |row| at(row).modified_at)
        }
        SortField::Tracks => ranked(&mut rows, descending, |row| at(row).track_count),
        _ => {}
    }
    rows
}

pub(crate) fn playlist_choices(playlists: &[Playlist]) -> Choices {
    let dated = playlists.iter().any(|list| list.modified_at.is_some());
    let counted = counts(playlists.iter().map(|list| list.track_count));
    let fields = [
        (SortField::Name, true),
        (SortField::Owner, true),
        (SortField::Modified, dated),
        (SortField::Tracks, counted.is_some()),
    ];
    Choices {
        sorts: Choices::sorted_by(
            fields
                .into_iter()
                .filter(|(_, fits)| *fits)
                .map(|(field, _)| field),
        ),
        tracks: counted,
        by_you: true,
        ..Choices::default()
    }
}

/// The positions of the artists the filters keep, in the chosen order.
pub(crate) fn artists(
    artists: &[SavedArtist],
    wanted: &Arrangement,
    likes: Option<&Likes<ItemId>>,
) -> Vec<usize> {
    let liked = |artist: &SavedArtist| likes?.get(&artist.id);
    let mut rows: Vec<usize> = artists
        .iter()
        .enumerate()
        .filter(|(_, artist)| {
            !(wanted.sieve.favorites && likes.is_some() && liked(artist).is_none())
        })
        .map(|(row, _)| row)
        .collect();
    let Some(Sorting { field, descending }) = wanted.sorting else {
        return rows;
    };
    let at = |row: usize| &artists[row];
    match field {
        SortField::Name | SortField::Title | SortField::Artist => {
            ranked(&mut rows, descending, |row| fold(&at(row).name));
        }
        SortField::DateAdded => ranked(&mut rows, descending, |row| at(row).added_at),
        SortField::DateLiked => ranked(&mut rows, descending, |row| {
            liked(at(row)).copied().flatten()
        }),
        SortField::Random => rows.sort_by_cached_key(|&row| dealt(wanted.seed, &at(row).id)),
        _ => {}
    }
    rows
}

/// The heading every artist stands under in the chosen order, none for an order without headings.
pub(crate) fn artist_headings(artists: &[SavedArtist], wanted: &Arrangement) -> Vec<String> {
    match wanted.sorting.map(|sorting| sorting.field) {
        Some(SortField::Name | SortField::Title | SortField::Artist) => {
            artists.iter().map(|artist| initial(&artist.name)).collect()
        }
        _ => Vec::new(),
    }
}

pub(crate) fn artist_choices(artists: &[SavedArtist], likes: Option<&Likes<ItemId>>) -> Choices {
    let liked = likes.is_some_and(|likes| likes.values().any(Option::is_some));
    let fields = [
        (SortField::Name, true),
        (
            SortField::DateAdded,
            artists.iter().any(|artist| artist.added_at.is_some()),
        ),
        (SortField::DateLiked, liked),
        (SortField::Random, true),
    ];
    Choices {
        sorts: Choices::sorted_by(
            fields
                .into_iter()
                .filter(|(_, fits)| *fits)
                .map(|(field, _)| field),
        ),
        favorites: likes.is_some(),
        ..Choices::default()
    }
}

/// The positions of the albums an in-page search finds, by name, artist or year.
#[uniffi::export]
pub fn find_albums(albums: Vec<crate::Album>, query: String) -> Vec<u32> {
    let query = fold(query.trim());
    places(albums.iter().map(|album| {
        holds(&album.name, &query)
            || holds(&album.artists, &query)
            || (album.year > 0 && album.year.to_string().contains(&query))
    }))
}

/// The positions of the playlists and folders an in-page search finds, by name or owner. A folder
/// is found by the playlists in it too.
#[uniffi::export]
pub fn find_playlists(rows: Vec<PlaylistRow>, query: String) -> Vec<u32> {
    let query = fold(query.trim());
    places(rows.iter().map(|row| match row {
        PlaylistRow::Playlist { playlist } => {
            holds(&playlist.name, &query) || holds(&playlist.owner, &query)
        }
        PlaylistRow::Folder { folder } => {
            holds(&folder.name, &query) || folder.inside.iter().any(|words| holds(words, &query))
        }
    }))
}

#[uniffi::export]
pub fn find_artists(artists: Vec<crate::ArtistCard>, query: String) -> Vec<u32> {
    let query = fold(query.trim());
    places(artists.iter().map(|artist| holds(&artist.name, &query)))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn track(name: &str, seconds: u64) -> Track {
        Track {
            id: Some(TrackId::from(name)),
            name: name.to_owned(),
            duration: Duration::from_secs(seconds),
            ..Track::default()
        }
    }

    fn by(field: SortField, descending: bool) -> Arrangement {
        Arrangement {
            sorting: Some(Sorting { field, descending }),
            ..Arrangement::default()
        }
    }

    #[test]
    fn titles_sort_without_minding_case_and_ties_hold_still() {
        let tracks = [track("beta", 1), track("Alpha", 2), track("alpha", 3)];
        let context = SongContext::default();
        assert_eq!(
            songs(&tracks, &by(SortField::Title, false), &context),
            [1, 2, 0]
        );
        assert_eq!(
            songs(&tracks, &by(SortField::Title, true), &context),
            [0, 1, 2]
        );
    }

    #[test]
    fn an_undated_list_sorts_by_the_end_new_songs_arrive_at() {
        let tracks = [track("a", 1), track("b", 1), track("c", 1)];
        let order = |arrival, descending| {
            let context = SongContext {
                arrival: Some(arrival),
                likes: None,
            };
            songs(&tracks, &by(SortField::DateAdded, descending), &context)
        };
        assert_eq!(order(Arrival::NewestFirst, true), [0, 1, 2]);
        assert_eq!(order(Arrival::NewestFirst, false), [2, 1, 0]);
        assert_eq!(order(Arrival::OldestFirst, true), [2, 1, 0]);
    }

    #[test]
    fn a_range_keeps_both_of_its_ends() {
        let tracks = [
            track("a", 59),
            track("b", 60),
            track("c", 180),
            track("d", 181),
        ];
        let sieve = Sieve {
            duration: Some(Span {
                low: 60.,
                high: 180.,
            }),
            ..Sieve::default()
        };
        let wanted = Arrangement {
            sieve,
            ..Arrangement::default()
        };
        assert_eq!(songs(&tracks, &wanted, &SongContext::default()), [1, 2]);
    }

    #[test]
    fn the_favorites_filter_needs_a_list_with_more_than_favorites() {
        let tracks = [track("a", 1), track("b", 1)];
        let wanted = Arrangement {
            sieve: Sieve {
                favorites: true,
                ..Sieve::default()
            },
            ..Arrangement::default()
        };
        let likes = Likes::from([(TrackId::from("b"), Some(5))]);
        assert_eq!(
            songs(
                &tracks,
                &wanted,
                &SongContext {
                    arrival: None,
                    likes: Some(&likes)
                }
            ),
            [1]
        );
        assert_eq!(songs(&tracks, &wanted, &SongContext::default()), [0, 1]);
    }

    #[test]
    fn a_random_order_holds_until_the_seed_changes() {
        let tracks: Vec<Track> = (0..40).map(|at| track(&at.to_string(), 1)).collect();
        let deal = |seed| {
            songs(
                &tracks,
                &Arrangement {
                    seed,
                    ..by(SortField::Random, false)
                },
                &SongContext::default(),
            )
        };
        assert_eq!(deal(1), deal(1));
        assert_ne!(deal(1), deal(2));
    }

    #[test]
    fn only_the_orders_a_list_has_data_for_are_offered() {
        let fields = |tracks: &[Track], context: &SongContext<'_>| -> Vec<SortField> {
            song_choices(tracks, context)
                .sorts
                .iter()
                .map(|choice| choice.field)
                .collect()
        };
        let bare = [track("a", 1)];
        assert_eq!(
            fields(&bare, &SongContext::default()),
            [SortField::Title, SortField::Length, SortField::Random]
        );
        let arrival = SongContext {
            arrival: Some(Arrival::NewestFirst),
            likes: None,
        };
        assert!(fields(&bare, &arrival).contains(&SortField::DateAdded));
    }

    #[test]
    fn an_album_of_an_unknown_year_leaves_with_a_year_filter() {
        let album = |year| Album {
            year,
            ..Album::default()
        };
        let sieve = Sieve {
            years: Some(Span {
                low: 1990.,
                high: 2000.,
            }),
            ..Sieve::default()
        };
        let wanted = Arrangement {
            sieve,
            ..Arrangement::default()
        };
        assert_eq!(
            albums(&[album(0), album(1995), album(2001)], &wanted, None),
            [1]
        );
    }

    #[test]
    fn headings_follow_the_order_and_are_left_out_where_it_has_none() {
        let album = |name: &str, artists: &str, year| Album {
            name: name.into(),
            artists: artists.into(),
            year,
            ..Album::default()
        };
        let rows = [
            album("homesick", "A Day To Remember", 2009),
            album("99", "Architects", 0),
        ];
        let under = |field| album_headings(&rows, &by(field, false));
        assert_eq!(under(SortField::Album), ["H", "#"]);
        assert_eq!(under(SortField::Artist), ["A", "A"]);
        assert_eq!(under(SortField::Year), ["2009", "Unknown"]);
        assert!(under(SortField::DateAdded).is_empty());
        assert!(album_headings(&rows, &Arrangement::default()).is_empty());
    }

    #[test]
    fn a_page_search_reads_name_artist_and_album() {
        let mut tracks = [track("Halo", 1), track("Other", 1), track("Third", 1)];
        tracks[1].artists = "Halogen".into();
        assert_eq!(find_songs(tracks.iter().map(Some), " HALO "), [0, 1]);
    }
}
