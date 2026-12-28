//! The songs of an artist as one list: every album as it is heard, the newest first, and each song
//! once although services put it on a single, an album and three editions of that album.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::{Album, ItemId, ReleaseDate, ReleaseType, Track, TrackId, editions};

/// The duration tolerance for recognizing the same recording across releases.
const SAME_SONG: Duration = Duration::from_secs(5);

/// The words that name and join guests in a title.
const JOINS: &[&str] = &["and", "feat", "featuring", "ft", "with", "x"];

/// Which kind of release keeps a song that several of them hold, first choice first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Standing {
    Album,
    Ep,
    Single,
    Compilation,
    /// A release that is not among the artist's own.
    Guest,
}

impl From<ReleaseType> for Standing {
    fn from(kind: ReleaseType) -> Self {
        match kind {
            ReleaseType::Album => Self::Album,
            ReleaseType::Ep => Self::Ep,
            ReleaseType::Single => Self::Single,
            ReleaseType::Compilation | ReleaseType::Audiobook | ReleaseType::Podcast => {
                Self::Compilation
            }
        }
    }
}

/// A release as far as the order of its songs needs it.
struct Shelf {
    standing: Standing,
    /// Whether it is another edition of a release that stands for it.
    repeat: bool,
    explicit: bool,
    date: Option<ReleaseDate>,
}

/// Every song among `tracks` once, newest release first and each release in disc and track order.
/// `releases` are the artist's own. Of those that came out on one day albums go first, and then the
/// order they are given in decides. A song on several of
/// them stays on its album, so albums are whole and a single or a deluxe edition lists only what the
/// album lacks. Every song is dated by its release, since services date some by an earlier single.
/// Pass every copy of a song, since the one that comes first is not the one to keep.
pub fn discography(tracks: Vec<Track>, releases: &[Album]) -> Vec<Track> {
    let repeats = editions::repeats(releases);
    let mut shelves: Vec<Shelf> = releases
        .iter()
        .map(|album| Shelf {
            standing: album.release_type.into(),
            repeat: repeats.contains(&album.id),
            explicit: album.explicit,
            date: released(album),
        })
        .collect();
    let mut places: HashMap<ItemId, usize> = HashMap::new();
    for (place, album) in releases.iter().enumerate() {
        places.entry(album.id.clone()).or_insert(place);
    }
    let dated: Vec<bool> = shelves.iter().map(|shelf| shelf.date.is_some()).collect();
    let mut plays: HashMap<TrackId, u64> = HashMap::new();
    let mut copies: Vec<(usize, Track)> = Vec::with_capacity(tracks.len());
    for track in tracks {
        let mut open = || {
            shelves.push(Shelf {
                standing: Standing::Guest,
                repeat: false,
                explicit: false,
                date: None,
            });
            shelves.len() - 1
        };
        let place = match &track.album_id {
            Some(id) => *places.entry(id.clone()).or_insert_with(open),
            None => open(),
        };
        // the newest of its songs says when a release without a date of its own came out
        if !dated.get(place).copied().unwrap_or(false) {
            shelves[place].date = shelves[place].date.max(track.release_date);
        }
        if let (Some(id), Some(count)) = (&track.id, track.meta.playcount) {
            plays.insert(id.clone(), count);
        }
        copies.push((place, track));
    }

    copies.sort_by_key(|(place, track)| {
        let shelf = &shelves[*place];
        (
            shelf.standing,
            shelf.repeat,
            shelf.date.is_none(),
            shelf.date,
            !shelf.explicit,
            *place,
            track.track_number == 0,
        )
    });
    let mut songs = distinct(copies, |(_, track)| track);
    songs.sort_by_key(|(place, track)| {
        let shelf = &shelves[*place];
        (Reverse(shelf.date), shelf.standing, *place, heard_at(track))
    });
    songs
        .into_iter()
        .map(|(place, mut track)| {
            track.release_date = shelves[place].date;
            let counted = track.id.as_ref().and_then(|id| plays.get(id)).copied();
            if track.meta.playcount.is_none() && counted.is_some() {
                track.meta.edit(|meta| meta.playcount = counted);
            }
            track
        })
        .collect()
}

fn released(album: &Album) -> Option<ReleaseDate> {
    album
        .release_date
        .or_else(|| ReleaseDate::from_parts(album.year, 0, 0))
}

/// Where a song stands on its release. One without a number goes to the end of its disc.
fn heard_at(track: &Track) -> (u32, bool, u32) {
    let number = track.track_number;
    (track.disc_number.max(1), number == 0, number)
}

/// Those of `tracks` that name the artist, or name no artist by an id at all.
pub fn credited(mut tracks: Vec<Track>, artist_id: &str) -> Vec<Track> {
    tracks.retain(|track| {
        let named = track
            .artist_refs
            .iter()
            .filter_map(|artist| artist.id.as_ref().map(ItemId::as_str));
        named.clone().next().is_none() || named.into_iter().any(|id| id == artist_id)
    });
    tracks
}

/// Keeps playable songs credited to the artist in their supplied order, collapsing repeat
/// ids and matching titles of similar duration across releases. Remaster labels do not
/// distinguish songs.
pub fn artist_songs(tracks: Vec<Track>, artist_id: &str) -> Vec<Track> {
    distinct(credited(tracks, artist_id), |track| track)
}

/// What tells a song that is kept from another of the same title.
struct Kept {
    length: Duration,
    title: String,
    artists: Vec<String>,
}

impl Kept {
    fn of(track: &Track, title: String) -> Self {
        let artists = track.artist_refs.iter();
        Self {
            length: track.duration,
            title,
            artists: artists.map(|artist| artist.name.to_lowercase()).collect(),
        }
    }

    /// Whether both are one song. An album may name a guest in the title and its other edition in
    /// the credits alone, while a new take with a guest credits one the first take does not.
    fn is(&self, other: &Self) -> bool {
        !self.length.is_zero()
            && !other.length.is_zero()
            && self.length.abs_diff(other.length) <= SAME_SONG
            && (self.title == other.title || (self.credits(other) && other.credits(self)))
    }

    /// Whether this copy names all artists the `other` does, those its title alone names included.
    fn credits(&self, other: &Self) -> bool {
        let mut guests = other.title[without_guests(&other.title).len()..].to_owned();
        for name in self.artists.iter().filter(|name| !name.is_empty()) {
            guests = guests.replace(name, " ");
        }
        // what is left is a guest this copy does not credit, or a word such as "remix"
        let mut left = guests.split(|letter: char| !letter.is_alphanumeric());
        left.all(|word| word.is_empty() || JOINS.contains(&word))
            && other
                .artists
                .iter()
                .all(|name| self.artists.contains(name) || self.title.contains(name.as_str()))
    }
}

/// Whether two tracks are one song, by title, guests and length. Remaster labels make no other song.
pub fn same_song(a: &Track, b: &Track) -> bool {
    let (one, other) = (song_title(&a.name), song_title(&b.name));
    without_guests(&one) == without_guests(&other) && Kept::of(a, one).is(&Kept::of(b, other))
}

/// The playable songs of `items`, each where it comes first.
fn distinct<T>(items: Vec<T>, of: impl Fn(&T) -> &Track) -> Vec<T> {
    let mut kept: HashMap<String, Vec<Kept>> = HashMap::new();
    let mut ids = HashSet::new();
    items
        .into_iter()
        .filter(|item| {
            let track = of(item);
            if !track.playable {
                return false;
            }
            if let Some(id) = &track.id
                && !ids.insert(id.clone())
            {
                return false;
            }
            let title = song_title(&track.name);
            let namesakes = kept.entry(without_guests(&title).to_owned()).or_default();
            let song = Kept::of(track, title);
            let repeat = namesakes.iter().any(|held| held.is(&song));
            if !repeat {
                namesakes.push(song);
            }
            !repeat
        })
        .collect()
}

/// Puts the listener's favorites by an artist among all of the artist's `songs`, so a list of these
/// narrowed down to the favorites holds every one of them. `songs` are in the order [`discography`]
/// gives and stay in it. A favorite from another release stands for the same song and goes where its
/// own release belongs. The `releases` known of the artist date the favorites, since some services
/// list those without a date.
pub fn with_favorites<'a>(
    mut songs: Vec<Track>,
    favorites: impl IntoIterator<Item = &'a Track>,
    releases: &[Album],
) -> Vec<Track> {
    let favorites: Vec<&Track> = favorites.into_iter().collect();
    let dates: HashMap<&ItemId, ReleaseDate> = releases
        .iter()
        .filter_map(|album| Some((&album.id, released(album)?)))
        .collect();
    let liked: HashSet<&TrackId> = favorites
        .iter()
        .filter_map(|track| track.id.as_ref())
        .collect();
    let mut held = HashSet::new();
    let mut titled: HashMap<String, Vec<usize>> = HashMap::new();
    for (at, song) in songs.iter().enumerate() {
        match song.id.as_ref().and_then(|id| liked.get(id)) {
            Some(id) => {
                held.insert(*id);
            }
            None => titled.entry(song_title(&song.name)).or_default().push(at),
        }
    }
    let mut replaced = HashSet::new();
    let mut moved = Vec::new();
    for favorite in favorites {
        if favorite.id.as_ref().is_some_and(|id| !held.insert(id)) {
            continue;
        }
        let mut track = favorite.clone();
        let dated = track.album_id.as_ref().and_then(|id| dates.get(id));
        track.release_date = dated.copied().or(track.release_date);
        let copies = titled.get_mut(&song_title(&favorite.name));
        let copy = copies.and_then(|copies| {
            let place = copies
                .iter()
                .position(|&at| songs[at].duration.abs_diff(favorite.duration) <= SAME_SONG)?;
            Some(copies.swap_remove(place))
        });
        let Some(at) = copy else {
            moved.push(track);
            continue;
        };
        let song = &songs[at];
        track.added_at = song.added_at;
        track.release_date = track.release_date.or(song.release_date);
        if let Some(count) = song.meta.playcount {
            track.meta.edit(|meta| meta.playcount = Some(count));
        }
        match same_release(song, &track) {
            true => {
                track.release_date = song.release_date;
                songs[at] = track;
            }
            false => {
                replaced.insert(at);
                moved.push(track);
            }
        }
    }
    let mut at = 0;
    songs.retain(|_| {
        at += 1;
        !replaced.contains(&(at - 1))
    });
    for mut track in moved {
        if let Some(song) = songs.iter().find(|song| same_release(song, &track)) {
            track.release_date = song.release_date;
        }
        songs.insert(place(&songs, &track), track);
    }
    songs
}

fn same_release(a: &Track, b: &Track) -> bool {
    a.album_id.is_some() && a.album_id == b.album_id
}

/// Where `track` belongs among `songs`: on its release as it is heard there, or else ahead of the
/// first release that is older.
fn place(songs: &[Track], track: &Track) -> usize {
    if let Some(first) = songs.iter().position(|song| same_release(song, track)) {
        let earlier = songs[first..]
            .iter()
            .take_while(|song| same_release(song, track) && heard_at(song) <= heard_at(track));
        return first + earlier.count();
    }
    (0..songs.len())
        .filter(|&at| at == 0 || !same_release(&songs[at - 1], &songs[at]))
        .find(|&at| songs[at].release_date < track.release_date)
        .unwrap_or(songs.len())
}

/// A track title reduced to what tells songs apart: lowercase, without a remaster note in
/// brackets or after a dash, and with its spacing collapsed.
fn song_title(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut rest = match lower.rsplit_once(" - ") {
        Some((head, tail)) if remaster_note(tail) => head,
        _ => lower.as_str(),
    };
    let mut title = String::with_capacity(rest.len());
    while let Some(open) = rest.find(['(', '[']) {
        let close = match rest.as_bytes()[open] {
            b'(' => ')',
            _ => ']',
        };
        let Some(length) = rest[open..].find(close) else {
            break;
        };
        let end = open + length + 1;
        title.push_str(&rest[..open]);
        if !remaster_note(&rest[open + 1..end - 1]) {
            title.push_str(&rest[open..end]);
        }
        rest = &rest[end..];
    }
    title.push_str(rest);
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A lowercase title up to where it names its guests.
fn without_guests(title: &str) -> &str {
    [" (feat", " [feat", " (ft.", " [ft.", " feat. ", " ft. "]
        .iter()
        .filter_map(|mark| title.find(mark))
        .min()
        .map_or(title, |end| &title[..end])
}

/// Recognizes remaster labels without discarding version names such as live or acoustic.
fn remaster_note(note: &str) -> bool {
    note.contains("remaster")
        && note.split_whitespace().all(|word| {
            matches!(
                word,
                "remaster" | "remastered" | "digitally" | "digital" | "version"
            ) || word.chars().all(|character| character.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, name: &str, seconds: u64, (album, number): (&str, u32)) -> Track {
        Track {
            id: Some(TrackId::from(id)),
            name: name.to_owned(),
            duration: Duration::from_secs(seconds),
            album_id: Some(ItemId::provider(album)),
            track_number: number,
            playable: true,
            ..Track::default()
        }
    }

    fn dated(date: &str, mut track: Track) -> Track {
        track.release_date = ReleaseDate::parse(date);
        track
    }

    fn release(id: &str, release_type: ReleaseType, date: &str) -> Album {
        Album {
            id: ItemId::provider(id),
            name: id.to_owned(),
            release_type,
            release_date: ReleaseDate::parse(date),
            ..Album::default()
        }
    }

    fn ids(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().filter_map(Track::provider_id).collect()
    }

    #[test]
    fn albums_are_whole_and_go_from_the_newest_on() {
        let releases = [
            release("Hits", ReleaseType::Compilation, "2023-01-01"),
            release("Holy Hell (Deluxe)", ReleaseType::Album, "2020-02-02"),
            release("Holy Hell", ReleaseType::Album, "2018-11-09"),
            release("Hereafter", ReleaseType::Single, "2018-10-01"),
            release("Undated", ReleaseType::Album, ""),
        ];
        let mut popular = song("popular", "Hereafter", 229, ("Hereafter", 0));
        popular.meta.edit(|meta| meta.playcount = Some(9));
        let mut played = song("hereafter", "Hereafter", 230, ("Holy Hell", 0));
        played.meta.edit(|meta| meta.playcount = Some(7));
        let mut second_disc = song("bonus", "Bonus", 100, ("Holy Hell", 1));
        second_disc.disc_number = 2;
        let tracks = vec![
            popular,
            played,
            song("undated", "Undated", 90, ("Undated", 1)),
            song("hit", "Hereafter", 230, ("Hits", 1)),
            song("live", "Doomsday (Live)", 250, ("Hits", 2)),
            song("deluxe", "Hereafter", 230, ("Holy Hell (Deluxe)", 2)),
            song("demo", "Doomsday (Demo)", 250, ("Holy Hell (Deluxe)", 12)),
            second_disc,
            song("hereafter", "Hereafter", 230, ("Holy Hell", 2)),
            dated("2019-05", song("guest", "Guest", 200, ("Elsewhere", 4))),
            song("death", "Death Is Not Defeat", 270, ("Holy Hell", 1)),
        ];

        let songs = discography(tracks, &releases);

        assert_eq!(
            ids(&songs),
            [
                "live",
                "demo",
                "guest",
                "death",
                "hereafter",
                "bonus",
                "undated"
            ]
        );
        assert_eq!(songs[4].track_number, 2);
        assert_eq!(songs[4].meta.playcount, Some(7));
        assert_eq!(songs[4].release_date, ReleaseDate::parse("2018-11-09"));
    }

    #[test]
    fn a_guest_named_in_the_title_of_one_copy_alone_makes_no_second_song() {
        let credit = |names: &[&str], mut track: Track| {
            let artists = names.iter().map(|name| crate::ArtistRef {
                name: (*name).to_owned(),
                ..Default::default()
            });
            track.artist_refs = artists.collect::<Vec<_>>().into();
            track
        };
        let tracks = vec![
            credit(&["Act", "Bea"], song("plain", "Judgement", 200, ("X", 1))),
            credit(
                &["Bea", "Act"],
                song("named", "Judgement (feat. Bea)", 200, ("Y", 1)),
            ),
            credit(
                &["Act"],
                song("half", "Judgement (feat. Bea)", 200, ("Z", 1)),
            ),
            credit(&["Act"], song("first", "Levitating", 203, ("X", 2))),
            credit(
                &["Act"],
                song("take", "Levitating (feat. Bea)", 203, ("Z", 1)),
            ),
            credit(
                &["Act"],
                song("more", "Judgement (feat. Bea & Cee)", 200, ("W", 1)),
            ),
            credit(
                &["Act", "Bea"],
                song("remix", "Judgement (feat. Bea) [Remix]", 200, ("W", 2)),
            ),
        ];

        assert_eq!(
            ids(&artist_songs(tracks, "")),
            ["plain", "first", "take", "more", "remix"]
        );
    }

    #[test]
    fn favorites_go_where_their_release_belongs_and_none_is_left_out() {
        let mut counted = dated("2009", song("album", "Homesick", 200, ("Homesick", 2)));
        counted.meta.edit(|meta| meta.playcount = Some(7));
        let songs = vec![
            dated("2013", song("held", "All I Want", 203, ("Courage", 1))),
            dated("2009", song("first", "Downfall", 210, ("Homesick", 1))),
            counted,
            dated("2009", song("third", "Mr. Highway", 230, ("Homesick", 3))),
        ];
        let favorites = [
            dated(
                "2019",
                song("again", "Homesick (Remastered 2019)", 202, ("Remaster", 1)),
            ),
            dated("2013", song("held", "All I Want", 203, ("Courage", 1))),
            dated("2009", song("twin", "Mr. Highway", 230, ("Homesick", 3))),
            dated("2009", song("fourth", "NJ Legion", 200, ("Homesick", 4))),
            song("between", "Between", 200, ("Between", 1)),
        ];
        let releases = [release("Between", ReleaseType::Single, "2011")];

        let listed = with_favorites(songs, &favorites, &releases);

        assert_eq!(
            ids(&listed),
            ["again", "held", "between", "first", "twin", "fourth"]
        );
        assert_eq!(listed[0].meta.playcount, Some(7));
        assert_eq!(
            ids(&with_favorites(Vec::new(), &favorites, &releases)),
            ["again", "held", "between", "twin", "fourth"]
        );
    }
}
