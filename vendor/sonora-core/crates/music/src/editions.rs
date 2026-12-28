//! Which releases are one album put out more than once. Few services say so, so the names tell:
//! a deluxe edition, a remaster or a concert keeps the name of the album and adds to it, mostly in
//! brackets. One release of each album stands for all of them, the plainest studio one there is.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use crate::{Album, ItemId, ReleaseType};

/// What Apple Music adds to the name of a release to say its kind.
const KINDS: [&str; 2] = [" - Single", " - EP"];
/// The words that make an addition to a name a version of the release wherever they stand in it,
/// and how far each takes it from the plain album.
const WORDS: &[(&str, Grade)] = &[
    ("explicit", Grade::Explicit),
    ("uncensored", Grade::Explicit),
    ("remaster", Grade::Remaster),
    ("remastered", Grade::Remaster),
    ("reissue", Grade::Remaster),
    ("リマスター", Grade::Remaster),
    ("censored", Grade::Clean),
    ("anniversary", Grade::Extended),
    ("bonus", Grade::Extended),
    ("deluxe", Grade::Extended),
    ("expanded", Grade::Extended),
    ("デラックス", Grade::Extended),
    ("acapella", Grade::Recording),
    ("acoustic", Grade::Recording),
    ("commentary", Grade::Recording),
    ("instrumental", Grade::Recording),
    ("instrumentals", Grade::Recording),
    ("karaoke", Grade::Recording),
    ("orchestral", Grade::Recording),
    ("remix", Grade::Recording),
    ("remixed", Grade::Recording),
    ("remixes", Grade::Recording),
    ("slowed", Grade::Recording),
    ("sped", Grade::Recording),
    ("unplugged", Grade::Recording),
];
/// Words that titles use too, as in `Song (Live Forever)`. They make a version only where nothing
/// but version words and [`FILL`] stands beside them.
const WEAK: &[(&str, Grade)] = &[
    ("mono", Grade::Remaster),
    ("stereo", Grade::Remaster),
    ("clean", Grade::Clean),
    ("edited", Grade::Clean),
    ("collector", Grade::Extended),
    ("collectors", Grade::Extended),
    ("exclusive", Grade::Extended),
    ("extended", Grade::Extended),
    ("demo", Grade::Recording),
    ("demos", Grade::Recording),
    ("live", Grade::Recording),
    ("mix", Grade::Recording),
    ("mixes", Grade::Recording),
];
/// Words that only say a version follows. They count where none of the others tells more.
const LOOSE: &[(&str, Grade)] = &[
    ("edition", Grade::Extended),
    ("edición", Grade::Extended),
    ("édition", Grade::Extended),
    ("version", Grade::Extended),
    ("versión", Grade::Extended),
];
/// What may stand beside version words without naming anything, next to years and numbers.
const FILL: &[&str] = &[
    "and",
    "digital",
    "international",
    "limited",
    "original",
    "s",
    "special",
    "super",
    "the",
    "track",
    "tracks",
    "with",
];
/// The words after `live` that say where a concert was.
const PLACES: &[&str] = &["at", "from", "in", "on"];
/// Words that name the release itself, so only the version words around them go, as in
/// `Weezer (Red Album Deluxe Edition)`.
const NAMING: &[&str] = &["album", "ost", "score", "soundtrack"];
/// Additions some services put after a name without brackets or a dash.
const TAILS: &[&str] = &[
    "deluxe edition",
    "deluxe version",
    "deluxe",
    "expanded edition",
    "special edition",
    "anniversary edition",
];

/// The fewest letters an album name needs for a longer one to be taken as an edition of it.
const SHORTEST: usize = 6;

/// How far a release is from the plain studio album, nearest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Grade {
    Plain,
    Explicit,
    Remaster,
    Clean,
    Extended,
    Recording,
}

/// A release name read apart: what names the album, folded for comparison, and what the rest of it
/// makes of the release.
#[derive(Debug, PartialEq, Eq)]
struct Named {
    base: String,
    grade: Grade,
}

/// What kinds of release can be versions of each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Bucket {
    Single,
    Record,
    /// Spoken word, which has episodes rather than versions.
    Alone(usize),
}

/// The releases that are another version of one that stands for them in a listing.
pub fn repeats(releases: &[Album]) -> HashSet<ItemId> {
    groups(releases)
        .into_iter()
        .flat_map(|group| group.into_iter().skip(1))
        .map(|seat| releases[seat].id.clone())
        .collect()
}

/// `releases` with every album shown once, in the order they came in.
pub fn distinct(mut releases: Vec<Album>) -> Vec<Album> {
    let repeats = repeats(&releases);
    releases.retain(|album| !repeats.contains(&album.id));
    releases
}

/// The other versions of the release `id` among `releases`, plainest first. Empty when the
/// listing does not hold it.
pub fn versions(releases: &[Album], id: &ItemId) -> Vec<Album> {
    groups(releases)
        .into_iter()
        .find(|group| group.iter().any(|&seat| releases[seat].id == *id))
        .into_iter()
        .flatten()
        .map(|seat| &releases[seat])
        .filter(|album| album.id != *id)
        .cloned()
        .collect()
}

/// The versions a service names itself of the album called `name`, together with the ones the names
/// tell, each once and plainest first. One the service knows under a longer name, such as
/// `emails i can't send fwd:`, counts as an extended edition.
pub fn merged(name: &str, own: Vec<Album>, named: Vec<Album>) -> Vec<Album> {
    let mut seen = HashSet::new();
    let mut albums: Vec<_> = own
        .into_iter()
        .chain(named)
        .filter(|album| seen.insert(album.id.clone()))
        .collect();
    let bases: Vec<_> = std::iter::once(name)
        .chain(albums.iter().map(|album| album.name.as_str()))
        .map(|name| read(name).base)
        .filter(|base| !base.is_empty())
        .collect();
    albums.sort_by_key(|album| {
        let named = read(&album.name);
        let longer = bases.iter().any(|base| extends(&named.base, base));
        let grade = match longer {
            true => named.grade.max(Grade::Extended),
            false => named.grade,
        };
        closeness(album, grade)
    });
    albums
}

/// The other versions of the release `id`, plainest first, where some of `releases` come with the
/// MusicBrainz release group they belong to. Releases of one group are one album whatever they are
/// called, and names tell the rest. Both are followed from every version found, so each version
/// lists the same others.
pub fn grouped_versions(releases: &[(Option<String>, Album)], id: &ItemId) -> Vec<Album> {
    let Some(shown) = releases.iter().find(|(_, album)| album.id == *id) else {
        return Vec::new();
    };
    let albums: Vec<_> = releases.iter().map(|(_, album)| album.clone()).collect();
    let mut found = vec![shown.clone()];
    let mut next = 0;
    while let Some((group, album)) = found.get(next).cloned() {
        next += 1;
        let named = versions(&albums, &album.id);
        for release in releases {
            let grouped = group.is_some() && release.0 == group;
            let known = found.iter().any(|(_, held)| held.id == release.1.id);
            if !known && (grouped || named.iter().any(|held| held.id == release.1.id)) {
                found.push(release.clone());
            }
        }
    }
    let others = found.into_iter().skip(1).map(|(_, album)| album).collect();
    merged(&shown.1.name, others, Vec::new())
}

/// A release name without what Apple Music adds to say the kind of the release.
pub fn without_kind(name: &str) -> &str {
    KINDS
        .iter()
        .find_map(|kind| name.strip_suffix(kind))
        .unwrap_or(name)
}

/// The seats of `releases`, grouped by album, with the release that stands for each album first
/// and the rest from the plainest on.
fn groups(releases: &[Album]) -> Vec<Vec<usize>> {
    let mut names: Vec<_> = releases.iter().map(|album| read(&album.name)).collect();
    let buckets: Vec<_> = releases
        .iter()
        .enumerate()
        .map(|(seat, album)| bucket(album, seat))
        .collect();
    join_editions(releases, &buckets, &mut names);
    // The plainest come first and the oldest among them, so what a version belongs to is there
    // before it whatever order the listing has.
    let mut seats: Vec<_> = (0..releases.len()).collect();
    seats.sort_by_key(|&seat| {
        let dated = Some(year(&releases[seat])).filter(|year| *year > 0);
        (names[seat].grade, dated.unwrap_or(u32::MAX), seat)
    });

    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut named: HashMap<(Bucket, &str), Vec<usize>> = HashMap::new();
    for seat in seats {
        let held = named
            .entry((buckets[seat], names[seat].base.as_str()))
            .or_default();
        let home = home(
            releases,
            &names,
            seat,
            held.iter().map(|&at| (at, groups[at][0])),
        );
        match home {
            Some(group) => groups[group].push(seat),
            None => {
                held.push(groups.len());
                groups.push(vec![seat]);
            }
        }
    }
    for group in &mut groups {
        group.sort_by_key(|&seat| (closeness(&releases[seat], names[seat].grade), seat));
    }
    groups
}

/// The group the release at `seat` belongs to, out of the ones that share its name, each given
/// with the seat of the release that opened it. One of its own kind comes before an EP the album
/// shares its name with. An artist can use a name for several albums, and a release that is not
/// one of them by its year then stays on its own.
fn home(
    releases: &[Album],
    names: &[Named],
    seat: usize,
    held: impl Iterator<Item = (usize, usize)>,
) -> Option<usize> {
    let album = &releases[seat];
    let grade = names[seat].grade;
    let mut open: Vec<_> = held
        .map(|(group, first)| (group, &releases[first], names[first].grade))
        .filter(|(_, first, opened)| {
            same_artist(album, first)
                && match (grade, opened) {
                    (Grade::Plain, _) => same_album(album, first),
                    (_, Grade::Plain) => may_follow(album, first),
                    // two concerts are two albums while neither has a studio one to belong to
                    (Grade::Recording, Grade::Recording) => fold(&album.name) == fold(&first.name),
                    _ => true,
                }
        })
        .map(|(group, first, _)| {
            let kinds_differ = album.release_type != first.release_type;
            (kinds_differ, year(album).abs_diff(year(first)), group)
        })
        .collect();
    open.sort();
    match open[..] {
        [(kind, apart, _), (next, ..), ..] if apart > 1 && kind == next => None,
        [(.., group), ..] => Some(group),
        [] => None,
    }
}

fn bucket(album: &Album, seat: usize) -> Bucket {
    match album.release_type {
        ReleaseType::Single => Bucket::Single,
        ReleaseType::Album | ReleaseType::Ep | ReleaseType::Compilation => Bucket::Record,
        ReleaseType::Audiobook | ReleaseType::Podcast => Bucket::Alone(seat),
    }
}

/// How close a release is to the plain studio album, least for the closest. Of two alike the
/// explicit one wins, then the one with fewer tracks.
fn closeness(album: &Album, grade: Grade) -> (Grade, Reverse<bool>, u32) {
    let tracks = match album.track_count {
        0 => u32::MAX,
        count => count,
    };
    (grade, Reverse(album.explicit), tracks)
}

/// Puts a name such as `For All The Dogs Scary Hours Edition` with the album its name starts
/// with, since nothing but that album tells where the name ends and the addition begins.
fn join_editions(releases: &[Album], buckets: &[Bucket], names: &mut [Named]) {
    let joined: Vec<_> = (0..names.len())
        .map(|seat| {
            let base = &names[seat].base;
            if !base.ends_with(" edition") {
                return None;
            }
            (0..names.len())
                .filter(|&other| {
                    let album = &names[other];
                    album.grade == Grade::Plain
                        && album.base.chars().count() >= SHORTEST
                        && buckets[other] == buckets[seat]
                        && same_artist(&releases[other], &releases[seat])
                        && extends(base, &album.base)
                })
                .map(|other| names[other].base.clone())
                .max_by_key(String::len)
        })
        .collect();
    for (named, album) in names.iter_mut().zip(joined) {
        if let Some(album) = album {
            named.base = album;
            named.grade = named.grade.max(Grade::Extended);
        }
    }
}

/// Whether two releases of one plain name are one album. An artist can use a name for years, as
/// Weezer does, so they have to come out within a year of each other. Services date the clean
/// edition of an explicit album by its reissue, so that one may be any number of years younger.
fn same_album(left: &Album, right: &Album) -> bool {
    let (first, second) = (year(left), year(right));
    let tracks_agree =
        left.track_count == right.track_count || left.track_count == 0 || right.track_count == 0;
    left.release_type == right.release_type
        && match first == 0 || second == 0 {
            true => tracks_agree,
            false => {
                let (elder, younger) = match first <= second {
                    true => (left, right),
                    false => (right, left),
                };
                let cleaned = elder.explicit && !younger.explicit;
                first.abs_diff(second) <= 1 || (cleaned && tracks_agree)
            }
        }
}

/// Whether `version` may be a version of `album` by its year. A remaster cannot come out before
/// the album, though services are sometimes a year off. A year nobody knows rules nothing out.
fn may_follow(version: &Album, album: &Album) -> bool {
    year(version) == 0 || year(version) + 1 >= year(album)
}

/// Whether two releases may be by one artist, which holds where either names none.
fn same_artist(left: &Album, right: &Album) -> bool {
    left.artist_refs.is_empty() || right.artist_refs.is_empty() || left.shares_artist(right)
}

fn year(album: &Album) -> u32 {
    match album.release_date {
        Some(date) => date.year(),
        None => album.year.unsigned_abs(),
    }
}

/// Reads `name` apart. An addition that is no version, as in `Weezer (Blue Album)`, stays in the
/// name, and so does a new recording an artist puts their name to, as in `1989 (Taylor's Version)`.
fn read(name: &str) -> Named {
    let name = without_kind(name.trim())
        .replace(['（', '［'], "(")
        .replace(['）', '］'], ")");
    let mut grade = Grade::Plain;
    let mut kept = String::new();
    let mut rest = name.as_str();
    while let Some(open) = rest.find(['(', '[']) {
        let Some(close) = closing(&rest[open..]) else {
            break;
        };
        let end = open + close;
        kept.push_str(&rest[..open]);
        let read: Vec<_> = clauses(&rest[open + 1..end]).map(graded).collect();
        let found = read.iter().map(|(_, found)| *found).max();
        grade = grade.max(found.unwrap_or(Grade::Plain));
        for (naming, _) in read {
            // the year in `Remastered, 2011` belongs to the version
            if found > Some(Grade::Plain) && words(naming).iter().all(|(_, word)| fills(word)) {
                continue;
            }
            kept.push(' ');
            kept.push_str(naming);
        }
        kept.push(' ');
        rest = &rest[end + 1..];
    }
    kept.push_str(rest);

    let mut base = kept.trim();
    // Past a dash a concert or a yearly mix has a name of its own, so only plain version words go.
    if let Some((front, back)) = base.rsplit_once(" - ")
        && let Some(found) = version_only(&words(back))
    {
        base = front;
        grade = grade.max(found);
    }
    if let Some(front) = TAILS.iter().find_map(|tail| without_tail(base, tail)) {
        base = front;
        grade = grade.max(Grade::Extended);
    }
    let base = fold(base);
    match base.is_empty() {
        true => Named {
            base: fold(&name),
            grade: Grade::Plain,
        },
        false => Named { base, grade },
    }
}

/// The parts of an addition, as in `Deluxe Edition / Blue Album`.
fn clauses(addition: &str) -> impl Iterator<Item = &str> {
    addition
        .split(" - ")
        .flat_map(|part| part.split(['/', ',', ':', ';']))
}

/// Where the bracket `text` opens with is closed, counting the ones inside it.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0;
    text.char_indices().find_map(|(at, letter)| {
        match letter {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ => {}
        }
        (depth == 0).then_some(at)
    })
}

/// What of `clause` belongs to the name of the album, and what the rest makes of the release. A
/// clause that is no version is all name.
fn graded(clause: &str) -> (&str, Grade) {
    let words = words(clause);
    if clause
        .to_lowercase()
        .replace('’', "'")
        .contains("'s version")
    {
        return (clause, Grade::Plain);
    }
    if words
        .iter()
        .any(|(_, word)| NAMING.contains(&word.as_str()))
    {
        let tail =
            (1..words.len()).find_map(|from| Some((words[from].0, version_only(&words[from..])?)));
        return match tail {
            Some((at, grade)) => (&clause[..at], grade),
            None => (clause, Grade::Plain),
        };
    }
    let concert = words
        .windows(2)
        .any(|pair| pair[0].1 == "live" && PLACES.contains(&pair[1].1.as_str()))
        .then_some(Grade::Recording);
    let found = version_only(&words)
        .into_iter()
        .chain(concert)
        .chain(words.iter().filter_map(|(_, word)| look(WORDS, word)))
        .max()
        .or_else(|| words.iter().filter_map(|(_, word)| look(LOOSE, word)).max());
    match found {
        Some(grade) => ("", grade),
        None => (clause, Grade::Plain),
    }
}

/// What `words` make of a release when they say nothing but which version it is.
fn version_only(words: &[(usize, String)]) -> Option<Grade> {
    let tells = |word: &str| look(WORDS, word).or_else(|| look(WEAK, word));
    let known = |word: &str| tells(word).is_some() || look(LOOSE, word).is_some() || fills(word);
    let words = || words.iter().map(|(_, word)| word.as_str());
    words().all(known).then_some(())?;
    words()
        .filter_map(tells)
        .max()
        .or_else(|| words().filter_map(|word| look(LOOSE, word)).max())
}

/// Whether `word` names nothing beside a version word, as a year or a number does.
fn fills(word: &str) -> bool {
    FILL.contains(&word) || word.starts_with(|letter: char| letter.is_ascii_digit())
}

/// Whether the folded name `longer` is `base` with more words after it.
fn extends(longer: &str, base: &str) -> bool {
    longer
        .strip_prefix(base)
        .is_some_and(|rest| rest.starts_with(' '))
}

/// What `word` stands for in `known`. Japanese runs words together, so there it only has to be
/// part of one.
fn look(known: &[(&str, Grade)], word: &str) -> Option<Grade> {
    known
        .iter()
        .find(
            |(entry, _)| match entry.contains(|letter: char| letter >= '\u{3000}') {
                true => word.contains(entry),
                false => word == *entry,
            },
        )
        .map(|(_, grade)| *grade)
}

/// The words of `text` in lowercase, each with where it starts.
fn words(text: &str) -> Vec<(usize, String)> {
    let mut words = Vec::new();
    let mut open = None;
    for (at, letter) in text.char_indices().chain([(text.len(), ' ')]) {
        match (letter.is_alphanumeric(), open) {
            (true, None) => open = Some(at),
            (false, Some(from)) => {
                words.push((from, text[from..at].to_lowercase()));
                open = None;
            }
            _ => {}
        }
    }
    words
}

/// `name` without `tail` at its end, whatever its case, when a name is left in front of it.
fn without_tail<'a>(name: &'a str, tail: &str) -> Option<&'a str> {
    let at = name.len().checked_sub(tail.len())?;
    let (front, back) = name.split_at_checked(at)?;
    let bare = front.trim_end_matches([' ', ':', '-', ',']);
    (back.eq_ignore_ascii_case(tail) && bare.len() < front.len() && !bare.is_empty())
        .then_some(bare)
}

/// `text` in lowercase letters and digits with one space between its words. An apostrophe parts
/// no word and a point between digits stays, so `2.0` is not `20`. A name made of neither letters
/// nor digits, such as `÷`, stays as it is.
fn fold(text: &str) -> String {
    let mut folded = String::new();
    let mut letters = text.chars().peekable();
    let mut last = ' ';
    while let Some(letter) = letters.next() {
        let next = letters.peek().copied().unwrap_or(' ');
        match letter {
            _ if letter.is_alphanumeric() => folded.extend(letter.to_lowercase()),
            '.' if last.is_ascii_digit() && next.is_ascii_digit() => folded.push('.'),
            '\'' | '’' | '‘' | '.' => {}
            _ if !folded.is_empty() && !folded.ends_with(' ') => folded.push(' '),
            _ => {}
        }
        last = letter;
    }
    match folded.trim() {
        "" => text.trim().to_owned(),
        folded => folded.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(name: &str, year: i32, tracks: u32) -> Album {
        Album {
            id: ItemId::provider(format!("{name}/{year}/{tracks}")),
            name: name.into(),
            year,
            track_count: tracks,
            ..Album::default()
        }
    }

    fn shown(releases: Vec<Album>) -> Vec<String> {
        distinct(releases)
            .into_iter()
            .map(|album| album.name)
            .collect()
    }

    #[test]
    fn names_part_from_what_makes_them_a_version() {
        let cases = [
            ("Short n' Sweet", "short n sweet", Grade::Plain),
            ("Short n’ Sweet (Deluxe)", "short n sweet", Grade::Extended),
            ("Nevermind [2011 Remaster]", "nevermind", Grade::Remaster),
            (
                "Nevermind (Super Deluxe) [Explicit]",
                "nevermind",
                Grade::Extended,
            ),
            ("Abbey Road (2019 Mix)", "abbey road", Grade::Recording),
            ("Revolver [Mono]", "revolver", Grade::Remaster),
            ("Nevermind (Remastered, 2011)", "nevermind", Grade::Remaster),
            ("Issues (Live at Wembley, 1986)", "issues", Grade::Recording),
            ("Venom (2018)", "venom 2018", Grade::Plain),
            ("Scorpion - Clean Version", "scorpion", Grade::Clean),
            ("Fearless: Deluxe Edition", "fearless", Grade::Extended),
            ("Issues (Live at Home)", "issues", Grade::Recording),
            ("Midnights (3am Edition)", "midnights", Grade::Extended),
            (
                "1989 (Taylor’s Version) [Deluxe]",
                "1989 taylors version",
                Grade::Extended,
            ),
            ("Weezer (Blue Album)", "weezer blue album", Grade::Plain),
            (
                "Weezer (Deluxe Edition / Blue Album)",
                "weezer blue album",
                Grade::Extended,
            ),
            (
                "Weezer (Red Album Deluxe Edition)",
                "weezer red album",
                Grade::Extended,
            ),
            (
                "Weezer (Red Album International Version)",
                "weezer red album",
                Grade::Extended,
            ),
            (
                "X (Original Soundtrack - Expanded Edition)",
                "x original soundtrack",
                Grade::Extended,
            ),
            (
                "Barbie (Soundtrack) [Bonus Track Version]",
                "barbie soundtrack",
                Grade::Extended,
            ),
            ("Song (Live Forever)", "song live forever", Grade::Plain),
            ("Title (Music Box)", "title music box", Grade::Plain),
            (
                "The Doors - Live at the Bowl '68",
                "the doors live at the bowl 68",
                Grade::Plain,
            ),
            (
                "A State of Trance - Year Mix 2024",
                "a state of trance year mix 2024",
                Grade::Plain,
            ),
            ("アルバム (2024リマスター)", "アルバム", Grade::Remaster),
            ("アルバム（デラックス盤）", "アルバム", Grade::Extended),
            ("2.0 (Deluxe)", "2.0", Grade::Extended),
            ("Rotoscope - Single", "rotoscope", Grade::Plain),
            ("÷ (Deluxe)", "÷", Grade::Extended),
            ("Deluxe", "deluxe", Grade::Plain),
            ("(Live)", "live", Grade::Plain),
            ("Live Through This", "live through this", Grade::Plain),
            ("Unclosed (Deluxe", "unclosed deluxe", Grade::Plain),
        ];
        for (name, base, grade) in cases {
            assert_eq!(
                read(name),
                Named {
                    base: base.into(),
                    grade
                },
                "{name}"
            );
        }
    }

    #[test]
    fn the_plainest_studio_version_stands_for_the_album() {
        let clean = album("Sweet", 2024, 12);
        let explicit = Album {
            id: ItemId::provider("explicit"),
            explicit: true,
            ..clean.clone()
        };
        let releases = vec![
            album("Sweet (Deluxe)", 2025, 17),
            clean,
            explicit.clone(),
            album("Sweet (Live)", 2025, 9),
            album("Other", 2020, 10),
        ];
        let kept = distinct(releases.clone());
        assert_eq!(kept, [explicit.clone(), releases[4].clone()]);

        let versions = versions(&releases, &releases[0].id);
        let names: Vec<_> = versions.iter().map(|album| album.name.as_str()).collect();
        assert_eq!(names, ["Sweet", "Sweet", "Sweet (Live)"]);
        assert_eq!(versions[0], explicit);
    }

    #[test]
    fn without_a_plain_one_the_closest_to_it_stands_for_the_album() {
        let releases = vec![
            album("Hits (Live)", 2003, 12),
            album("Hits (Deluxe Edition)", 2002, 20),
            album("Hits (Remastered)", 2010, 12),
        ];
        assert_eq!(shown(releases.clone()), ["Hits (Remastered)"]);
        assert_eq!(shown(releases[..2].to_vec()), ["Hits (Deluxe Edition)"]);
        let newest: Vec<_> = [2, 0, 1].map(|seat| releases[seat].clone()).into();
        assert_eq!(shown(newest), ["Hits (Remastered)"]);

        let concerts = vec![
            album("Home (Live at Red Rocks)", 2023, 12),
            album("Home (Live in Chicago)", 2023, 14),
        ];
        assert_eq!(distinct(concerts.clone()), concerts);
    }

    #[test]
    fn albums_that_only_share_a_name_stay_apart() {
        let single = Album {
            release_type: ReleaseType::Single,
            ..album("Weezer", 1994, 1)
        };
        let releases = vec![
            album("Weezer", 2001, 10),
            album("Weezer", 1994, 10),
            album("Weezer (Deluxe Edition)", 1995, 24),
            single,
        ];
        assert_eq!(shown(releases.clone()), ["Weezer", "Weezer", "Weezer"]);
        assert_eq!(versions(&releases, &releases[0].id), []);
        assert_eq!(versions(&releases, &releases[1].id), [releases[2].clone()]);

        let uncounted = vec![album("Weezer", 2001, 0), album("Weezer", 1994, 0)];
        assert_eq!(distinct(uncounted.clone()), uncounted);
        let explicit = Album {
            explicit: true,
            ..album("Weezer", 2016, 0)
        };
        let with_explicit = [&uncounted[..], &[explicit]].concat();
        assert_eq!(distinct(with_explicit.clone()), with_explicit);
        // an undated twin from the page of one of them does not tie the others together
        let undated = [&uncounted[..], &[album("Weezer", 0, 0)]].concat();
        assert_eq!(versions(&undated, &undated[0].id), []);

        let encore = Album {
            explicit: true,
            ..album("Encore", 2006, 0)
        };
        let clean = album("Encore", 2016, 0);
        assert_eq!(distinct(vec![clean, encore.clone()]), [encore]);

        let later = vec![
            album("Weezer (2024 Remaster)", 2024, 10),
            album("Weezer", 2026, 10),
        ];
        assert_eq!(distinct(later.clone()), later);
    }

    #[test]
    fn a_deluxe_album_goes_to_the_album_before_an_ep_of_that_name() {
        let ep = Album {
            release_type: ReleaseType::Ep,
            ..album("Midnight", 1998, 4)
        };
        let full = album("Midnight", 1999, 10);
        let deluxe = album("Midnight (Deluxe)", 2014, 14);
        for releases in [[&ep, &full, &deluxe], [&deluxe, &full, &ep]] {
            let releases = releases.map(Clone::clone);
            assert_eq!(versions(&releases, &full.id), std::slice::from_ref(&deluxe));
            assert_eq!(versions(&releases, &ep.id), []);
        }
    }

    #[test]
    fn an_edition_without_brackets_goes_to_the_album_its_name_starts_with() {
        let single = Album {
            release_type: ReleaseType::Single,
            ..album("Special", 2020, 1)
        };
        let releases = vec![
            album("For All The Dogs Scary Hours Edition", 2023, 29),
            album("For All The Dogs Scary Hours Edition (Explicit)", 2023, 29),
            album("For All The Dogs", 2023, 23),
            album("First Edition", 1967, 10),
            album("Wonder", 2020, 14),
            album("Wonderland Edition", 2020, 9),
            single,
            album("Special Edition", 2021, 8),
        ];
        let kept = [
            "For All The Dogs",
            "First Edition",
            "Wonder",
            "Wonderland Edition",
            "Special",
            "Special Edition",
        ];
        assert_eq!(shown(releases), kept);
    }

    #[test]
    fn what_a_service_names_itself_joins_the_named_ones_in_order() {
        let live = album("Sweet (Live)", 2025, 9);
        let plain = album("Sweet", 2024, 12);
        let forward = album("sweet fwd:", 2025, 11);
        let own = vec![forward.clone(), live.clone()];
        let merged = merged("Sweet (Deluxe)", own, vec![plain.clone(), live.clone()]);
        assert_eq!(merged, [plain.clone(), forward, live.clone()]);

        // the page of the longer name still lists the plain album before an explicit deluxe one
        let deluxe = Album {
            explicit: true,
            ..album("Sweet (Deluxe)", 2025, 15)
        };
        let merged = super::merged(
            "sweet fwd:",
            vec![deluxe.clone(), plain.clone()],
            vec![live],
        );
        assert_eq!(merged[..2], [plain, deluxe]);

        // a shorter spelling of the name in the set does not push the plain album back
        let full = album("The Dark Side", 1973, 10);
        let short = Album {
            explicit: true,
            ..album("Dark Side (Deluxe)", 2011, 15)
        };
        let merged = super::merged("The Dark Side", vec![short.clone(), full.clone()], vec![]);
        assert_eq!(merged, [full, short]);
    }
}
