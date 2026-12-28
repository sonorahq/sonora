//! What one shelf of the library holds: the rows of each part, how they land page by page and what
//! a part that failed leaves behind.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet, hash_map};
use std::hash::{BuildHasherDefault, DefaultHasher, Hash, Hasher};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use music::{Album, Arrival, ItemId, PinTargetKind, Playlist, SavedArtist, Track, TrackId};

const FATAL: [LibraryPart; 3] = [
    LibraryPart::Tracks,
    LibraryPart::Playlists,
    LibraryPart::Albums,
];

const FATAL_LOCAL: [LibraryPart; 2] = [LibraryPart::Tracks, LibraryPart::Albums];

/// Which provider a library page, an id or a playlist belongs to. The streaming shelf follows
/// the signed-in provider; the local shelf follows the imported folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shelf {
    Streaming,
    Local,
}

impl Shelf {
    /// The shelf an album, artist, playlist or genre belongs to.
    pub fn of(id: &ItemId) -> Self {
        match id.is_local() {
            true => Self::Local,
            false => Self::Streaming,
        }
    }

    /// The shelf a track belongs to. A station counts as streaming, though no shelf keeps one.
    pub fn of_track(id: &TrackId) -> Self {
        match id.is_local() {
            true => Self::Local,
            false => Self::Streaming,
        }
    }

    pub fn local(self) -> bool {
        self == Self::Local
    }

    /// Wraps an id the provider on this shelf just handed back, such as a new playlist's.
    pub fn id(self, id: impl AsRef<str>) -> ItemId {
        match self {
            Self::Streaming => ItemId::provider(id),
            Self::Local => ItemId::local(id),
        }
    }

    /// What a log line calls the shelf.
    pub fn name(self) -> &'static str {
        match self {
            Self::Streaming => "streaming",
            Self::Local => "local",
        }
    }

    /// The place of the shelf in an array with one entry for each.
    pub fn slot(self) -> usize {
        match self {
            Self::Streaming => 0,
            Self::Local => 1,
        }
    }

    /// The parts whose joint failure marks the whole shelf failed, rather than one problem.
    pub fn fatal(self) -> &'static [LibraryPart] {
        match self {
            Self::Streaming => &FATAL,
            Self::Local => &FATAL_LOCAL,
        }
    }
}

#[derive(Default)]
pub struct Starred {
    pub tracks: Rows<Track>,
    pub albums: Rows<Album>,
    pub artists: Rows<SavedArtist>,
    /// When each favorite above was made, read from the rows on first use. Whatever changes the
    /// rows empties it.
    pub dates: OnceCell<Dates>,
}

impl Starred {
    /// When each favorite was made, read once and kept until the rows change.
    pub fn dates(&self) -> &Dates {
        self.dates.get_or_init(|| Dates {
            tracks: dated(
                self.tracks
                    .iter()
                    .map(|track| (track.id.as_ref(), track.added_at)),
            ),
            albums: dated(
                self.albums
                    .iter()
                    .map(|album| (Some(&album.id), album.added_at)),
            ),
            artists: dated(
                self.artists
                    .iter()
                    .map(|artist| (Some(&artist.id), artist.added_at)),
            ),
        })
    }
}

/// The day each favorite of a catalog shelf was made, by id and kind, since ids of two kinds
/// may collide on a provider that numbers them.
pub struct Dates {
    pub tracks: HashMap<TrackId, i64>,
    pub albums: HashMap<ItemId, i64>,
    pub artists: HashMap<ItemId, i64>,
}

impl Dates {
    /// The days of the albums or artists. Tracks are kept by their own id in `tracks`.
    pub fn of(&self, part: LibraryPart) -> Option<&HashMap<ItemId, i64>> {
        match part {
            LibraryPart::Albums => Some(&self.albums),
            LibraryPart::Artists => Some(&self.artists),
            LibraryPart::Tracks | LibraryPart::Playlists => None,
        }
    }

    /// Whether any favorite of `part` is dated.
    pub fn any(&self, part: LibraryPart) -> bool {
        match part {
            LibraryPart::Tracks => !self.tracks.is_empty(),
            part => self.of(part).is_some_and(|by_id| !by_id.is_empty()),
        }
    }
}

/// The rows of one part as the provider answered, or why it did not.
pub enum Landed {
    Tracks(anyhow::Result<Vec<Track>>),
    Playlists(anyhow::Result<Vec<Playlist>>),
    Albums(anyhow::Result<Vec<Album>>),
    Artists(anyhow::Result<Vec<SavedArtist>>),
}

impl Landed {
    /// Whether the provider answered at all. A part that failed keeps whatever the snapshot
    /// put there, so a launch without a network still shows the library it saw last time.
    pub fn arrived(&self) -> bool {
        match self {
            Self::Tracks(result) => result.is_ok(),
            Self::Playlists(result) => result.is_ok(),
            Self::Albums(result) => result.is_ok(),
            Self::Artists(result) => result.is_ok(),
        }
    }

    pub fn part(&self) -> LibraryPart {
        match self {
            Self::Tracks(_) => LibraryPart::Tracks,
            Self::Playlists(_) => LibraryPart::Playlists,
            Self::Albums(_) => LibraryPart::Albums,
            Self::Artists(_) => LibraryPart::Artists,
        }
    }

    /// Why the part failed, flattened, when it did.
    pub fn reason(&self) -> Option<String> {
        let error = match self {
            Self::Tracks(result) => result.as_ref().err()?,
            Self::Playlists(result) => result.as_ref().err()?,
            Self::Albums(result) => result.as_ref().err()?,
            Self::Artists(result) => result.as_ref().err()?,
        };
        Some(format!("{error:#}"))
    }
}

/// Puts one part onto the shelf whole: its rows, then the word that it is complete.
pub fn place(
    state: &mut LibraryState,
    awaited: &mut Vec<LibraryPart>,
    landed: Landed,
    fatal: &[LibraryPart],
) {
    let part = landed.part();
    extend(state, landed);
    settle(state, awaited, part, fatal);
}

/// Puts one part's rows, or its failure, onto the shelf. A part arriving in pages passes here
/// once per page, so the rows already there stay and the new ones go behind them. A track the
/// provider cannot play is left out. Cached local files remain visible while their folder is
/// unavailable, with playback disabled until it can be read again.
pub fn extend(state: &mut LibraryState, landed: Landed) {
    if !matches!(state, LibraryState::Ready(_)) {
        *state = LibraryState::Ready(Ready::default());
    }
    let LibraryState::Ready(ready) = state else {
        return;
    };
    let Ready {
        tracks,
        playlists,
        albums,
        artists,
        problems,
    } = ready;
    let part = landed.part();
    match landed {
        Landed::Tracks(result) => tracks.extend(
            take(part, result, problems)
                .into_iter()
                .filter(|track| track.playable || track.id.as_ref().is_some_and(TrackId::is_local)),
        ),
        Landed::Playlists(result) => playlists.extend(take(part, result, problems)),
        Landed::Albums(result) => albums.extend(take(part, result, problems)),
        Landed::Artists(result) => artists.extend(take(part, result, problems)),
    }
}

/// Drops the rows a snapshot put on one part, the first time that part's own rows arrive. A
/// part that was never primed passes through untouched.
pub fn shed(state: &mut LibraryState, stale: &mut HashSet<LibraryPart>, part: LibraryPart) {
    if stale.remove(&part) {
        empty(state, part);
    }
}

/// Takes one part's rows off the shelf, leaving the others where they are.
pub fn empty(state: &mut LibraryState, part: LibraryPart) {
    let LibraryState::Ready(ready) = state else {
        return;
    };
    match part {
        LibraryPart::Tracks => ready.tracks.clear(),
        LibraryPart::Playlists => ready.playlists.clear(),
        LibraryPart::Albums => ready.albums.clear(),
        LibraryPart::Artists => ready.artists.clear(),
    }
}

/// Marks one part as fully arrived. Once every part has, a shelf whose fatal parts all failed
/// is failed as a whole.
pub fn settle(
    state: &mut LibraryState,
    awaited: &mut Vec<LibraryPart>,
    part: LibraryPart,
    fatal: &[LibraryPart],
) {
    awaited.retain(|waiting| *waiting != part);
    if !awaited.is_empty() {
        return;
    }
    let failure = {
        let LibraryState::Ready(ready) = state else {
            return;
        };
        let reasons: Vec<&str> = fatal
            .iter()
            .filter_map(|part| ready.problems.iter().find(|problem| problem.part == *part))
            .map(|problem| problem.reason.as_str())
            .collect();
        (reasons.len() == fatal.len()).then(|| reasons.join("\n"))
    };
    if let Some(reason) = failure {
        *state = LibraryState::Failed(reason);
    }
}

/// Lays the favorite changes a listener made over `tracks` a load has just read, so the list shows
/// the change rather than the provider's list from before it. Each edit names its track, with the
/// track itself for a favorite and nothing for one taken out. `undated` is the end the latest
/// addition sits at on a list without dates, where a song favorited again moves to that end even
/// when the load still lists it where it was.
pub fn lay_over(
    tracks: &mut Vec<Track>,
    edits: Vec<(TrackId, Option<Track>)>,
    undated: Option<Arrival>,
) {
    let arrival = undated.unwrap_or(Arrival::OldestFirst);
    for (id, edit) in edits {
        let held = |track: &Track| track.id.as_ref() == Some(&id);
        match (edit, tracks.iter().position(held), undated) {
            (Some(track), None, _) => arrival.admit(tracks, track),
            (Some(_), Some(at), Some(arrival)) => {
                let row = tracks.remove(at);
                arrival.admit(tracks, row);
            }
            (Some(_), Some(_), None) => {}
            (None, _, _) => tracks.retain(|track| !held(track)),
        }
    }
}

/// Maps each dated row with an id to its date.
pub fn dated<'a, K: Clone + Eq + Hash + 'a>(
    rows: impl Iterator<Item = (Option<&'a K>, Option<i64>)>,
) -> HashMap<K, i64> {
    rows.filter_map(|(id, at)| Some((id?.clone(), at?)))
        .collect()
}

/// The tracks `rows` names, each once, in the order they first come.
pub fn distinct(rows: &[TrackId]) -> Vec<TrackId> {
    let mut seen = HashSet::new();
    rows.iter()
        .filter(|track| seen.insert(*track))
        .cloned()
        .collect()
}

/// The text forms of `ids`, which is how a provider takes a list of tracks.
pub fn texts(ids: &[TrackId]) -> Vec<String> {
    ids.iter().map(TrackId::to_string).collect()
}

fn take<T>(
    part: LibraryPart,
    result: anyhow::Result<Vec<T>>,
    problems: &mut Vec<Problem>,
) -> Vec<T> {
    result.unwrap_or_else(|error| {
        log::warn!("library: cannot load {}: {error:#}", part.label());
        problems.push(Problem {
            part,
            reason: format!("{error:#}"),
        });
        Vec::new()
    })
}

/// Whether the provider lists the item of `kind` and `id` as pinned. A provider may leave
/// unpinned items out entirely, so a missing item reads as unpinned.
pub fn holds_pin(items: &[music::PinTarget], kind: PinTargetKind, id: &ItemId) -> bool {
    items
        .iter()
        .any(|item| item.kind == kind && item.id == *id && item.pinned)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryPart {
    Tracks,
    Playlists,
    Albums,
    Artists,
}

impl LibraryPart {
    pub const ALL: [Self; 4] = [Self::Tracks, Self::Playlists, Self::Albums, Self::Artists];

    /// How the part names itself in a snapshot key, which is also how a log line calls it.
    pub fn key(self) -> &'static str {
        self.label()
    }

    /// What a log line calls the part.
    pub fn label(self) -> &'static str {
        match self {
            Self::Tracks => "songs",
            Self::Playlists => "playlists",
            Self::Albums => "albums",
            Self::Artists => "artists",
        }
    }
}

/// A part that failed to load and why.
pub struct Problem {
    pub part: LibraryPart,
    pub reason: String,
}

/// What a shelf shows once loaded. A part that failed is empty and named in `problems`.
#[derive(Default)]
pub struct Ready {
    pub tracks: Rows<Track>,
    pub playlists: Rows<Playlist>,
    pub albums: Rows<Album>,
    pub artists: Rows<SavedArtist>,
    pub problems: Vec<Problem>,
}

/// Library rows that share their allocation with snapshot writers until a mutation needs its own copy.
/// The first lookup after a mutation rebuilds the ID index.
pub struct Rows<T> {
    rows: Arc<Vec<T>>,
    /// Where each id sits, until anything takes the rows for writing. Boxed, so a shelf that
    /// never looks a row up pays a pointer for it.
    index: OnceCell<Box<Index>>,
}

impl<T> Rows<T> {
    /// The rows as they stand, shared rather than copied.
    pub fn share(&self) -> Arc<Vec<T>> {
        Arc::clone(&self.rows)
    }

    /// Empties the list. Rows a snapshot write still holds are left to it rather than copied.
    pub fn clear(&mut self) {
        self.index.take();
        match Arc::get_mut(&mut self.rows) {
            Some(rows) => rows.clear(),
            None => self.rows = Arc::default(),
        }
    }
}

impl<T> Rows<T> {
    /// The first row whose id is `key`, found without walking the rows.
    pub fn find(&self, key: &T::Key) -> Option<&T>
    where
        T: Keyed,
    {
        self.index
            .get_or_init(|| Box::new(Index::of(&self.rows)))
            .find(&self.rows, key)
    }

    /// Whether a row's id is `key`.
    pub fn holds(&self, key: &T::Key) -> bool
    where
        T: Keyed,
    {
        self.find(key).is_some()
    }
}

impl<T> Default for Rows<T> {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl<T> From<Vec<T>> for Rows<T> {
    fn from(rows: Vec<T>) -> Self {
        Self {
            rows: Arc::new(rows),
            index: OnceCell::new(),
        }
    }
}

impl<T> Deref for Rows<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Vec<T> {
        &self.rows
    }
}

impl<T: Clone> DerefMut for Rows<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        self.index.take();
        Arc::make_mut(&mut self.rows)
    }
}

/// A row that a shelf can find by its id.
pub trait Keyed {
    type Key: ?Sized + Eq + Hash;

    fn key(&self) -> Option<&Self::Key>;
}

impl Keyed for Track {
    type Key = TrackId;

    fn key(&self) -> Option<&TrackId> {
        self.id.as_ref()
    }
}

impl Keyed for Album {
    type Key = ItemId;

    fn key(&self) -> Option<&ItemId> {
        Some(&self.id)
    }
}

impl Keyed for SavedArtist {
    type Key = ItemId;

    fn key(&self) -> Option<&ItemId> {
        Some(&self.id)
    }
}

impl Keyed for Playlist {
    type Key = ItemId;

    fn key(&self) -> Option<&ItemId> {
        Some(&self.id)
    }
}

/// Maps ID hashes to row positions using one `u64` and one `u32` per occupied entry.
/// Different IDs with the same hash use `spill`.
#[derive(Default)]
struct Index {
    slots: HashMap<u64, u32, BuildHasherDefault<Hashed>>,
    spill: Vec<u32>,
}

/// Files a key that is a hash already as it is, rather than hashing it a second time.
#[derive(Default)]
struct Hashed(u64);

impl Hasher for Hashed {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(byte);
        }
    }

    fn write_u64(&mut self, hash: u64) {
        self.0 = hash;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

impl Index {
    /// Builds the index, keeping the first row for each ID.
    pub fn of<T: Keyed>(rows: &[T]) -> Self {
        let mut index = Index {
            slots: HashMap::with_capacity_and_hasher(rows.len(), BuildHasherDefault::default()),
            spill: Vec::new(),
        };
        for (at, row) in rows.iter().enumerate() {
            let Some(key) = row.key() else {
                continue;
            };
            match index.slots.entry(hashed(key)) {
                hash_map::Entry::Vacant(slot) => {
                    slot.insert(at as u32);
                }
                // the first row with an id stays the one found, as a walk would find it
                hash_map::Entry::Occupied(slot) => {
                    if rows[*slot.get() as usize].key() != Some(key) {
                        index.spill.push(at as u32);
                    }
                }
            }
        }
        index
    }

    /// Checks the ID on the indexed row and looks through collisions if it differs.
    pub fn find<'a, T: Keyed>(&self, rows: &'a [T], key: &T::Key) -> Option<&'a T> {
        let held = |at: &u32| rows.get(*at as usize).filter(|row| row.key() == Some(key));
        self.slots
            .get(&hashed(key))
            .and_then(held)
            .or_else(|| self.spill.iter().find_map(held))
    }
}

/// The hash an [`Index`] files an id under.
fn hashed<K: ?Sized + Hash>(key: &K) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

/// How far a shelf has loaded.
pub enum LibraryState {
    Empty,
    Loading,
    Ready(Ready),
    Failed(String),
}

impl LibraryState {
    pub fn ready(&self) -> Option<&Ready> {
        match self {
            Self::Ready(ready) => Some(ready),
            _ => None,
        }
    }

    pub fn tracks(&self) -> &[Track] {
        self.ready().map_or(&[], |ready| ready.tracks.as_slice())
    }

    pub fn playlists(&self) -> &[Playlist] {
        self.ready().map_or(&[], |ready| ready.playlists.as_slice())
    }

    pub fn albums(&self) -> &[Album] {
        self.ready().map_or(&[], |ready| ready.albums.as_slice())
    }

    pub fn artists(&self) -> &[SavedArtist] {
        self.ready().map_or(&[], |ready| ready.artists.as_slice())
    }
}
