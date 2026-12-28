//! An artist's releases: which of them each list of the page shows, and their order while the
//! provider still hands them out a page at a time.

use std::collections::{HashMap, HashSet};

use music::{Album, ItemId, ReleaseDate, ReleaseType, Track, editions};

use crate::matching::{fold, markers};

/// How many months before an album a song of it may come out and still count as its advance single.
const LEAD: i64 = 18;

/// How far down an artist's releases the pages read so far have come.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reach(Option<ReleaseDate>);

impl Reach {
    /// Puts the next page of releases among the ones held, newest first, leaving out any held
    /// already.
    pub fn admit(&mut self, held: &mut Vec<Album>, page: Vec<Album>) {
        let last = page.iter().rev().find_map(|album| album.release_date);
        // a page that ends on a later date than the one before it takes nothing back
        self.0 = match (self.0, last) {
            (Some(reached), Some(last)) => Some(reached.min(last)),
            (reached, last) => reached.or(last),
        };
        let mut known: HashSet<_> = held.iter().map(|album| album.id.clone()).collect();
        held.extend(
            page.into_iter()
                .filter(|album| known.insert(album.id.clone())),
        );
        *held = music::newest_first(std::mem::take(held));
    }

    /// How many of `releases`, newest first, the pages still to come leave in place. A list that
    /// mixes the kinds shows only these until the last page is in, so nothing slides in above
    /// what the listener has scrolled to. That holds for a listing that runs newest first, and a
    /// release out of its turn still goes where its date puts it. All of them while no page is in
    /// yet.
    pub fn settled(self, releases: &[Album]) -> usize {
        match self.0 {
            Some(_) => releases.partition_point(|album| album.release_date >= self.0),
            None => releases.len(),
        }
    }
}

/// The lists an artist's page offers its releases in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReleaseFilter {
    All,
    Singles,
    Albums,
    Eps,
}

impl ReleaseFilter {
    /// Every list, in the order the page offers them.
    pub const EVERY: [Self; 4] = [Self::All, Self::Singles, Self::Albums, Self::Eps];

    /// Whether releases of `kind` belong in the list. Whatever is neither a single nor an EP, such
    /// as a compilation, is among the albums.
    pub fn matches(self, kind: ReleaseType) -> bool {
        match self {
            Self::All => true,
            Self::Singles => kind == ReleaseType::Single,
            Self::Eps => kind == ReleaseType::Ep,
            Self::Albums => !matches!(kind, ReleaseType::Single | ReleaseType::Ep),
        }
    }
}

/// What one list of an artist's page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listed {
    /// Where its releases stand in [`Discography::albums`]. Nothing read later takes one of them
    /// away or puts another between them.
    pub seats: Vec<usize>,
    /// Whether that is all of the list. What is left out may still change.
    pub whole: bool,
}

/// An artist's releases as far as they are read, and what each list of the page shows of them. An
/// album is listed once, as its plainest version, since its page leads to the others. The list of
/// everything leaves out singles that only gave out songs of a later album. The list of singles
/// shows every one of them, since not every service names a remix on the page of its song.
#[derive(Clone, Debug, Default)]
pub struct Discography {
    albums: Vec<Album>,
    reach: Reach,
    more: bool,
    repeats: HashSet<ItemId>,
    advances: Advances,
    /// The releases the list of everything showed before a later page came, which stay in it.
    stood: HashSet<ItemId>,
    /// The releases that list had left out by then, which would now push the others down.
    passed: HashSet<ItemId>,
    /// Whether no more track lists are read, so whatever is still open counts as no advance single.
    given_up: bool,
}

impl Discography {
    /// Starts from `albums`, newest first. `more` says that pages of singles follow.
    pub fn new(albums: Vec<Album>, more: bool) -> Self {
        Self {
            repeats: editions::repeats(&albums),
            albums,
            more,
            ..Self::default()
        }
    }

    /// Every release read so far, newest first.
    pub fn albums(&self) -> &[Album] {
        &self.albums
    }

    /// Whether pages of singles are still to come.
    pub fn has_more(&self) -> bool {
        self.more
    }

    /// How many releases from the top no later page moves.
    pub fn settled(&self) -> usize {
        match self.more {
            true if self.reach.0.is_none() => 0,
            true => self.reach.settled(&self.albums),
            false => self.albums.len(),
        }
    }

    /// Takes in the next page of singles, or `None` when there are no more.
    pub fn admit(&mut self, page: Option<Vec<Album>>) {
        let seats = self.list(ReleaseFilter::All).seats;
        let end = seats.last().map_or(0, |last| last + 1);
        for (seat, album) in self.albums[..end].iter().enumerate() {
            let side = match seats.contains(&seat) {
                true => &mut self.stood,
                false => &mut self.passed,
            };
            side.insert(album.id.clone());
        }
        let Some(page) = page else {
            self.more = false;
            return;
        };
        self.reach.admit(&mut self.albums, page);
        self.repeats = editions::repeats(&self.albums);
        self.advances.find(&self.albums);
    }

    /// The release whose track list the list of everything needs next, see [`Advances::next`].
    pub fn wanted(&self) -> Option<ItemId> {
        match self.given_up {
            true => None,
            false => self.advances.next(&self.albums),
        }
    }

    /// Asks for no more track lists, for a service that does not answer in time. The list of
    /// everything then shows the singles it was waiting to tell apart.
    pub fn give_up(&mut self) {
        self.given_up = true;
    }

    /// Takes in the track list of the release `id`, see [`Advances::read`].
    pub fn read(&mut self, id: &ItemId, tracks: &[Track]) {
        self.advances.read(&self.albums, id, tracks);
    }

    /// Whether the list has a release to show or may still get one.
    pub fn offers(&self, filter: ReleaseFilter) -> bool {
        let paged = self.more && filter.matches(ReleaseType::Single);
        paged || self.albums.iter().any(|album| self.belongs(filter, album))
    }

    /// What the list shows so far. It ends before the first release that something still to be read
    /// may move or take away.
    pub fn list(&self, filter: ReleaseFilter) -> Listed {
        let paged = self.more && filter.matches(ReleaseType::Single);
        let end = match paged {
            true => self.settled(),
            false => self.albums.len(),
        };
        let mut listed = Listed {
            seats: Vec::new(),
            whole: !paged,
        };
        for (seat, album) in self.albums[..end].iter().enumerate() {
            if !self.belongs(filter, album) {
                continue;
            }
            let waits = filter == ReleaseFilter::All && !self.given_up;
            if waits && self.advances.awaits(&self.albums, album) {
                listed.whole = false;
                break;
            }
            listed.seats.push(seat);
        }
        listed
    }

    fn belongs(&self, filter: ReleaseFilter, album: &Album) -> bool {
        let hidden = match filter {
            ReleaseFilter::Singles => false,
            _ if self.stood.contains(&album.id) => false,
            ReleaseFilter::All => {
                self.passed.contains(&album.id)
                    || self.repeats.contains(&album.id)
                    || self.advances.holds(&album.id)
            }
            ReleaseFilter::Albums | ReleaseFilter::Eps => self.repeats.contains(&album.id),
        };
        filter.matches(album.release_type) && !hidden
    }
}

/// Which of an artist's releases only gave out songs of a later one ahead of it, as when an album
/// comes out song by song. No service says so, so the track lists of the later releases tell.
/// The caller loads whatever [`Advances::next`] names and hands it to [`Advances::read`] until
/// nothing more is asked for.
#[derive(Clone, Debug, Default)]
pub struct Advances {
    /// The folded song titles of every release read, empty for one that could not be read.
    songs: HashMap<ItemId, HashSet<String>>,
    found: HashSet<ItemId>,
}

impl Advances {
    /// Whether every song of the release `id` is known to be on a later release.
    pub fn holds(&self, id: &ItemId) -> bool {
        self.found.contains(id)
    }

    /// The release whose track list is needed next, newest first, or `None` once `releases` are
    /// settled. An album is asked for only while a release it may have taken in is still open,
    /// so a deluxe edition usually saves reading the plain one.
    pub fn next(&self, releases: &[Album]) -> Option<ItemId> {
        releases.iter().find_map(|host| {
            releases
                .iter()
                .find_map(|single| self.missing(single, host))
                .cloned()
        })
    }

    /// Whether a track list still to be read may show that `single` is an advance single of one of
    /// `releases`.
    pub fn awaits(&self, releases: &[Album], single: &Album) -> bool {
        releases
            .iter()
            .any(|host| self.missing(single, host).is_some())
    }

    /// The release whose track list is needed before anyone can tell whether `single` is an advance
    /// single of `host`, or `None` when that is known.
    fn missing<'a>(&self, single: &'a Album, host: &'a Album) -> Option<&'a ItemId> {
        if self.holds(&single.id) || !may_precede(single, host) {
            return None;
        }
        match self.songs.get(&host.id) {
            None => Some(&host.id),
            Some(songs) => (single.track_count > 1
                && !self.songs.contains_key(&single.id)
                && songs.contains(&title(&single.name)))
            .then_some(&single.id),
        }
    }

    /// Takes in the track list of the release `id`. Songs that are not out yet do not count. A
    /// release that could not be loaded is handed in without tracks, so it is not asked for again.
    pub fn read(&mut self, releases: &[Album], id: &ItemId, tracks: &[Track]) {
        let songs = tracks
            .iter()
            .filter(|track| track.id.is_some())
            .map(|track| title(&track.name))
            .filter(|title| !title.is_empty())
            .collect();
        self.songs.insert(id.clone(), songs);
        self.find(releases);
    }

    /// Finds the advance singles the track lists read so far tell. `releases` that got longer need
    /// it, since a new one may belong to an album that is read already.
    pub fn find(&mut self, releases: &[Album]) {
        let found: Vec<_> = releases
            .iter()
            .filter(|single| {
                releases
                    .iter()
                    .any(|host| may_precede(single, host) && self.takes_in(host, single))
            })
            .map(|single| single.id.clone())
            .collect();
        self.found.extend(found);
    }

    /// Whether `host` has the song `single` is named after and every other song on it. One with a
    /// remix or a B-side of its own is not an advance single.
    fn takes_in(&self, host: &Album, single: &Album) -> bool {
        let Some(songs) = self.songs.get(&host.id) else {
            return false;
        };
        let whole = match self.songs.get(&single.id) {
            Some(own) => !own.is_empty() && own.is_subset(songs),
            None => single.track_count <= 1,
        };
        whole && songs.contains(&title(&single.name))
    }
}

/// Whether `single` may be an advance single of `host`, going by their kinds, sizes and dates. A
/// host whose name marks another recording, such as a concert, takes in nothing.
fn may_precede(single: &Album, host: &Album) -> bool {
    matches!(single.release_type, ReleaseType::Single | ReleaseType::Ep)
        && matches!(host.release_type, ReleaseType::Album | ReleaseType::Ep)
        && single.id != host.id
        && (host.track_count == 0 || host.track_count > single.track_count)
        && leads(single, host)
        && markers(&host.name).is_empty()
}

/// Whether `single` came out within [`LEAD`] of `host` and not after it. Where only the years are
/// known, the same year or the one before is close enough.
fn leads(single: &Album, host: &Album) -> bool {
    let month = |album: &Album| {
        let (year, month, _) = album.release_date?.parts();
        Some(i64::from(year) * 12 + i64::from(month?))
    };
    match (month(single), month(host)) {
        (Some(first), Some(last)) => {
            single.release_date <= host.release_date && last - first <= LEAD
        }
        _ => single.year > 0 && host.year > 0 && (0..=1).contains(&(host.year - single.year)),
    }
}

/// The name of a song or a release, folded for comparison. Whatever stands in brackets stays, so
/// a remix or a version with a guest is not taken for the song itself.
fn title(name: &str) -> String {
    fold(editions::without_kind(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use music::TrackId;

    fn dated(id: &str, date: &str) -> Album {
        Album {
            id: ItemId::provider(id),
            release_date: ReleaseDate::parse(date),
            ..Album::default()
        }
    }

    fn ids(releases: &[Album]) -> Vec<&str> {
        releases.iter().map(|album| album.id.as_str()).collect()
    }

    #[test]
    fn pages_mix_with_the_albums_and_hold_back_what_later_ones_may_precede() {
        let mut held = vec![
            dated("new album", "2025-03-01"),
            dated("old album", "2012"),
            dated("undated album", ""),
        ];
        let mut reach = Reach::default();
        assert_eq!(reach.settled(&held), 3);

        let page = vec![
            dated("single", "2026-01-09"),
            dated("new album", "2025-03-01"),
            dated("older single", "2022-05-20"),
        ];
        reach.admit(&mut held, page);
        assert_eq!(
            ids(&held),
            [
                "single",
                "new album",
                "older single",
                "old album",
                "undated album"
            ]
        );
        assert_eq!(reach.settled(&held), 3);

        reach.admit(&mut held, vec![dated("first single", "2010-02-01")]);
        assert_eq!(
            ids(&held)[3..],
            ["old album", "first single", "undated album"]
        );
        assert_eq!(reach.settled(&held), 5);
    }

    fn release(name: &str, kind: ReleaseType, tracks: u32, date: &str) -> Album {
        let release_date = ReleaseDate::parse(date);
        Album {
            name: name.into(),
            release_type: kind,
            track_count: tracks,
            year: release_date.map_or(0, |date| date.year() as i32),
            ..dated(&format!("{name} {date}"), date)
        }
    }

    /// Settles `releases` from the track lists by release name, and answers with the names of the
    /// advance singles and of what had to be read.
    fn settle<'a>(
        releases: &'a [Album],
        lists: &[(&str, &[&str])],
    ) -> (Vec<&'a str>, Vec<&'a str>) {
        let mut advances = Advances::default();
        let mut read = Vec::new();
        while let Some(id) = advances.next(releases) {
            let album = releases.iter().find(|album| album.id == id).unwrap();
            let songs = lists.iter().find(|(name, _)| *name == album.name);
            let tracks: Vec<_> = songs
                .into_iter()
                .flat_map(|(_, songs)| songs.iter())
                .map(|song| Track {
                    id: Some(TrackId::from(*song)),
                    name: (*song).into(),
                    ..Track::default()
                })
                .collect();
            advances.read(releases, &id, &tracks);
            read.push(album.name.as_str());
            assert!(read.len() <= releases.len());
        }
        let found = releases
            .iter()
            .filter(|album| advances.holds(&album.id))
            .map(|album| album.name.as_str())
            .collect();
        (found, read)
    }

    #[test]
    fn songs_given_out_ahead_of_an_album_are_its_advance_singles() {
        use ReleaseType::{Album, Ep, Single};
        let releases = [
            release("Mourning", Single, 1, "2026-09-08"),
            release("Tsunami Sea", Album, 11, "2025-03-07"),
            release("Crystal Roses - Single", Single, 1, "2025-03-04"),
            release("Perfect Soul", Single, 2, "2024-11-17"),
            release("Soft Spine", Single, 2, "2024-09-06"),
            release("The Fear of Fear", Ep, 6, "2023-11-03"),
            release("The Void", Single, 1, "2023-04-19"),
            release("Soft Spine", Single, 1, "2019-01-01"),
        ];
        let lists: [(&str, &[&str]); 4] = [
            (
                "Tsunami Sea",
                &["Crystal Roses", "Perfect Soul", "Soft Spine"],
            ),
            ("Perfect Soul", &["Perfect Soul", "Soft Spine"]),
            ("Soft Spine", &["Soft Spine", "Soft Spine (Remix)"]),
            ("The Fear of Fear", &["The Void", "Jaded"]),
        ];
        let (found, read) = settle(&releases, &lists);
        assert_eq!(
            found,
            ["Crystal Roses - Single", "Perfect Soul", "The Void"]
        );
        assert_eq!(
            read,
            [
                "Tsunami Sea",
                "Perfect Soul",
                "Soft Spine",
                "The Fear of Fear"
            ]
        );
    }

    #[test]
    fn a_deluxe_edition_spares_the_plain_one_and_a_failed_read_settles() {
        use ReleaseType::{Album, Single};
        let releases = [
            release("Sweet (Deluxe)", Album, 17, "2025-02-14"),
            release("Sweet", Album, 12, "2024-08-23"),
            release("Espresso", Single, 1, "2024-04-12"),
        ];
        let songs: &[&str] = &["Espresso"];
        let (found, read) = settle(&releases, &[("Sweet (Deluxe)", songs)]);
        assert_eq!((found, read), (vec!["Espresso"], vec!["Sweet (Deluxe)"]));

        let (found, read) = settle(&releases, &[]);
        assert_eq!((found, read), (vec![], vec!["Sweet (Deluxe)", "Sweet"]));
    }

    #[test]
    fn other_recordings_and_bare_years_are_told_apart() {
        use ReleaseType::{Album, Single};
        let songs: &[&str] = &["Song"];
        let live = [
            release("Live at Home", Album, 9, "2025-05-01"),
            release("Song", Single, 1, "2025-01-01"),
        ];
        assert!(settle(&live, &[("Live at Home", songs)]).1.is_empty());

        let years = [
            release("Record", Album, 9, "2025"),
            release("Song", Single, 0, "2024"),
            release("Song (Remix)", Single, 0, "2025"),
            release("Song", Single, 0, "2023"),
        ];
        let (found, _) = settle(&years, &[("Record", songs)]);
        assert_eq!(found, ["Song"]);
    }

    fn songs(names: &[&str]) -> Vec<Track> {
        let song = |name: &&str| Track {
            id: Some(TrackId::from(*name)),
            name: (*name).into(),
            ..Track::default()
        };
        names.iter().map(song).collect()
    }

    fn names(discography: &Discography, filter: ReleaseFilter) -> (Vec<&str>, bool) {
        let listed = discography.list(filter);
        let albums = discography.albums();
        let seats = listed.seats.iter();
        (
            seats.map(|&seat| albums[seat].name.as_str()).collect(),
            listed.whole,
        )
    }

    #[test]
    fn a_list_ends_before_the_first_release_that_may_still_leave_it() {
        use ReleaseType::{Album, Compilation, Single};
        let mut discography = Discography::new(
            vec![
                release("Later", Single, 1, "2026-06-01"),
                release("Sweet (Deluxe)", Album, 17, "2025-02-14"),
                release("Sweet", Album, 12, "2024-08-23"),
                release("Espresso", Single, 1, "2024-04-12"),
                release("Hits", Compilation, 20, "2020-01-01"),
            ],
            false,
        );
        assert_eq!(
            names(&discography, ReleaseFilter::All),
            (vec!["Later", "Sweet"], false)
        );
        assert_eq!(
            names(&discography, ReleaseFilter::Albums),
            (vec!["Sweet", "Hits"], true)
        );
        assert!(!discography.offers(ReleaseFilter::Eps));

        let mut slow = discography.clone();
        slow.give_up();
        assert_eq!(slow.wanted(), None);
        let every = vec!["Later", "Sweet", "Espresso", "Hits"];
        assert_eq!(names(&slow, ReleaseFilter::All), (every, true));

        let deluxe = discography.wanted().unwrap();
        discography.read(&deluxe, &songs(&["Espresso"]));
        assert_eq!(discography.wanted(), None);
        assert_eq!(
            names(&discography, ReleaseFilter::All),
            (vec!["Later", "Sweet", "Hits"], true)
        );
        assert_eq!(
            names(&discography, ReleaseFilter::Singles),
            (vec!["Later", "Espresso"], true)
        );
    }

    #[test]
    fn a_page_of_singles_takes_nothing_back_that_was_listed() {
        use ReleaseType::{Album, Single};
        let record = release("Record", Album, 9, "2015-01-01");
        let mut discography = Discography::new(vec![record], true);
        assert_eq!(
            names(&discography, ReleaseFilter::All),
            (Vec::new(), false),
            "newer singles may still come above it"
        );
        assert_eq!(
            names(&discography, ReleaseFilter::Albums),
            (vec!["Record"], true)
        );

        discography.admit(Some(vec![
            release("Song (Acoustic)", Single, 1, "2025-05-01"),
            release("Other", Single, 1, "2025-04-01"),
        ]));
        let shown = vec!["Song (Acoustic)", "Other"];
        assert_eq!(names(&discography, ReleaseFilter::All), (shown, false));

        discography.admit(Some(vec![release("Song", Single, 1, "2025-03-01")]));
        discography.admit(None);
        let shown = vec!["Song (Acoustic)", "Other", "Song", "Record"];
        assert_eq!(names(&discography, ReleaseFilter::All), (shown, true));
    }

    #[test]
    fn a_page_puts_nothing_between_the_releases_that_were_listed() {
        use ReleaseType::Single;
        let mut discography = Discography::new(Vec::new(), true);
        discography.admit(Some(vec![
            release("Song", Single, 1, "2025-01-01"),
            release("Song", Single, 1, "2024-06-01"),
            release("Other", Single, 1, "2024-05-01"),
        ]));
        let ids = |discography: &Discography| -> Vec<_> {
            let seats = discography.list(ReleaseFilter::All).seats.into_iter();
            seats
                .map(|seat| discography.albums()[seat].id.as_str().to_owned())
                .collect()
        };
        let shown = ids(&discography);
        assert_eq!(shown.len(), 2);
        // an older one of the name splits the two that were taken for one
        discography.admit(Some(vec![release("Song", Single, 1, "2023-01-01")]));
        assert!(ids(&discography).starts_with(&shown));
    }
}
