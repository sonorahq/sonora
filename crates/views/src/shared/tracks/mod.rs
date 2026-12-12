mod columns;
mod sieve;
mod sort;

use i18n::t;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::hash::{BuildHasher as _, DefaultHasher, Hash as _, Hasher as _, RandomState};
use std::rc::Rc;
use ui::{ActiveTheme as _, Choice, ChoiceAxis, Filter, FilterChange, RangeAxis, Unit};

use crate::shared::cells::{
    ArtistsCell, ArtistsUnder, ArtworkCell, IndexCell, LinkCell, LocalBadge, TextCell, TitleCell,
};
use crate::shared::format;
use crate::shared::menus::{Item, ItemMenu, TrackColumns};
use gpui::accesskit::Role;
use gpui::prelude::FluentBuilder as _;
use gpui::prelude::StatefulInteractiveElement as _;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, HighlightStyle, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, Styled as _, WeakEntity, div,
};
use music::{Album, Arrival, ArtistRef, Track, TrackId};
use router::Destination;
use state::{
    ArtistDetail, Detail, History, Library, LibraryPart, Network, Origin, Playback, Progress,
    Reorder, Shelf, Sonora,
};
use ui::{
    ArrowRing, Button, Cell, ColumnSpec, DragOrigin, Menu, Metrics, Pending, Pin, Playing,
    ROW_GROUP, RowMoves, Scrollbar, Sort, TableSource, TableState, Text,
};

use crate::shared::blend::{Joined, Reach};
use crate::shared::pins::{Pinned as _, origin_tag};

pub(crate) use columns::{
    HISTORY_COLUMNS, LIBRARY_COLUMNS, STATION_COLUMNS, TrackField, album_columns, artist_columns,
    playlist_columns,
};
pub(crate) use sieve::TrackSieve;
pub(crate) use sort::initial;

use sieve::{BPM, DURATION, FACETS, RANGES, filter_label};
use sort::hits;

/// Choice filter keys used to initialize their submenus.
pub(crate) fn choice_filters() -> impl Iterator<Item = &'static str> {
    FACETS.iter().map(|(key, _)| *key)
}

/// How strongly an unsaved track's heart shows on its row.
const SETTLED: f32 = 0.5;

/// The current track, its `Playback::control` and its queue origin. A screen keeps the last
/// status and redraws only when it changes, including a move between collections of the same song.
#[derive(PartialEq)]
pub(crate) struct PlaybackStatus(pub Option<TrackId>, pub Option<bool>, pub Option<Origin>);

impl PlaybackStatus {
    /// Keeps the latest status and reports whether a screen needs to refresh.
    pub(crate) fn changed(&mut self, playback: &Entity<Playback>, cx: &App) -> bool {
        let current = playback_status(playback, cx);
        if *self == current {
            return false;
        }
        *self = current;
        true
    }
}

pub(crate) fn playback_status(playback: &Entity<Playback>, cx: &App) -> PlaybackStatus {
    let playback = playback.read(cx);
    let (track, playing) = track_playback(playback, cx);
    PlaybackStatus(track, playing, playback.shown_origin(cx))
}

fn track_playback(playback: &Playback, cx: &App) -> (Option<TrackId>, Option<bool>) {
    if let Some(remote) = playback.steered(cx) {
        return (
            // another device plays only the provider's songs
            remote
                .state
                .track
                .as_ref()
                .map(|track| TrackId::Provider(track.id.clone())),
            remote.state.track.as_ref().map(|_| remote.state.playing),
        );
    }
    let track = playback.track().and_then(|track| track.id.clone());
    (track, playback.control())
}
pub(crate) trait Tracks: 'static {
    fn tracks<'a>(&self, cx: &'a App) -> Joined<'a, Track>;
    fn is_loading(&self, cx: &App) -> bool;

    /// The skeleton rows the table draws before the first tracks arrive. A list that leaves
    /// the default fills the viewport with them while it loads.
    fn pending(&self, cx: &App) -> Option<Pending> {
        self.is_loading(cx).then_some(Pending::Screen)
    }

    /// The order the rows were added in, for a list with no date on each row. None for a list
    /// that has dates or comes in some other order.
    fn arrival(&self, _cx: &App) -> Option<Arrival> {
        None
    }

    /// Whether rows of this list can carry a Date added at all, asked while it has no rows yet.
    fn dates_rows(&self, _cx: &App) -> bool {
        true
    }

    /// When a row was added, as the Date added column shows and sorts it. A list may leave out
    /// a date the track carries when its neighbours from the same provider have none.
    fn added_at(&self, track: &Track, _cx: &App) -> Option<i64> {
        track.added_at
    }
}

/// What a track table answers and does about its songs. Display rows are positions in the order
/// the table shows, after sorting, filtering and searching. A search only finds songs, so the
/// queue a play starts is every song the filters keep, in the order shown.
pub(crate) trait TrackTable {
    /// The first song in the queue that can play, if any can.
    fn first_playable(&self, cx: &App) -> Option<usize>;
    /// Whether the queue a play from this table starts holds the song `id`.
    fn holds(&self, id: &TrackId, cx: &App) -> bool;
    /// Where playback started from this table says it came from.
    fn whence(&self, cx: &App) -> Option<Origin>;
    /// The songs the filters keep in display order, the queue a play from this table starts.
    fn ordered(&self, cx: &App) -> Vec<Track>;
    /// Starts the queue from the song on display row `display`. A row that cannot play while
    /// the network is gone stays inert, with its tooltip saying why.
    fn play(&self, display: usize, cx: &mut App);
    /// Pauses or resumes when `display` is the song already playing, and plays it otherwise.
    fn play_or_toggle(&self, display: usize, cx: &mut App);
    /// Drops every picked row. See `drop_picked_if`.
    fn drop_picked(&self, cx: &mut App) {
        self.drop_picked_if(|_| true, cx);
    }
    /// Drops the picked rows that `keep` holds to, and leaves the rest of the pick alone. It
    /// runs without asking, since every removal it makes is reported in a toast with an Undo.
    fn drop_picked_if(&self, keep: impl Fn(&Track) -> bool, cx: &mut App);
}

impl TrackTable for Entity<TableState<TrackSource>> {
    fn first_playable(&self, cx: &App) -> Option<usize> {
        let state = self.read(cx);
        let delegate = state.delegate();
        let source = delegate.source();

        delegate
            .kept()
            .iter()
            .position(|&row| source.peek(row, cx).is_some_and(|track| track.playable))
    }

    fn holds(&self, id: &TrackId, cx: &App) -> bool {
        let state = self.read(cx);
        let delegate = state.delegate();
        let source = delegate.source();

        delegate.kept().iter().any(|&row| {
            source
                .peek(row, cx)
                .is_some_and(|track| track.id.as_ref() == Some(id))
        })
    }

    fn whence(&self, cx: &App) -> Option<Origin> {
        self.read(cx).delegate().source().whence(cx)
    }

    fn ordered(&self, cx: &App) -> Vec<Track> {
        queue(self, None, cx).0
    }

    fn play(&self, display: usize, cx: &mut App) {
        let row = self.read(cx).delegate().row(display);
        let (queued, start) = queue(self, Some(row), cx);
        let Some(start) = start else {
            return;
        };
        let playback = self.read(cx).delegate().source().playback.clone();
        let unreachable = queued
            .get(start)
            .and_then(|track| playback.read(cx).unreachable_reason(track, cx));
        if unreachable.is_some() {
            return;
        }
        let from = self.whence(cx);
        playback.update(cx, |playback, cx| playback.start(queued, start, from, cx));
    }

    fn play_or_toggle(&self, display: usize, cx: &mut App) {
        let (track, playback) = {
            let state = self.read(cx);
            let delegate = state.delegate();
            let source = delegate.source();
            (
                source.peek(delegate.row(display), cx).cloned(),
                source.playback.clone(),
            )
        };
        let Some(track) = track.filter(|track| track.playable) else {
            return;
        };
        let current = playback.read(cx).track();
        let same = current.and_then(|track| track.id.as_ref()) == track.id.as_ref();
        match same {
            true => playback.update(cx, |playback, cx| playback.toggle_play(cx)),
            false => self.play(display, cx),
        }
    }

    fn drop_picked_if(&self, keep: impl Fn(&Track) -> bool, cx: &mut App) {
        let rows = self.read(cx).delegate().picked();
        if rows.is_empty() {
            return;
        }
        let (tracks, playlist, history) = {
            let state = self.read(cx);
            let source = state.delegate().source();
            let tracks: Vec<Track> = rows
                .iter()
                .filter_map(|&row| source.at(row, cx))
                .filter(|track| keep(track))
                .collect();
            (tracks, source.playlist.clone(), source.history.clone())
        };
        if tracks.is_empty() {
            return;
        }
        forget(&tracks, playlist.as_ref(), history.as_ref(), cx);
        self.update(cx, |table, cx| {
            table.delegate_mut().clear_selection();
            cx.notify();
        });
    }
}

/// The songs the filters keep in display order, and where among them the song on source row
/// `picked` sits. A search that hides some of them leaves them in the queue.
fn queue(
    table: &Entity<TableState<TrackSource>>,
    picked: Option<usize>,
    cx: &App,
) -> (Vec<Track>, Option<usize>) {
    let state = table.read(cx);
    let delegate = state.delegate();
    let source = delegate.source();

    let mut start = None;
    let mut tracks = Vec::with_capacity(delegate.kept().len());
    for &row in delegate.kept() {
        let Some(track) = source.at(row, cx) else {
            continue;
        };
        if start.is_none() && picked == Some(row) {
            start = Some(tracks.len());
        }
        tracks.push(track);
    }
    (tracks, start)
}

fn forget(
    tracks: &[Track],
    playlist: Option<&Entity<Detail>>,
    history: Option<&Entity<History>>,
    cx: &mut App,
) {
    if let Some(detail) = playlist {
        let ids: Vec<TrackId> = tracks.iter().filter_map(|track| track.id.clone()).collect();
        if !ids.is_empty() {
            detail.update(cx, |detail, cx| detail.remove_tracks_from_playlist(ids, cx));
        }
        return;
    }
    if let Some(history) = history {
        history.update(cx, |history, cx| {
            for track in tracks {
                history.remove(track, cx);
            }
        });
        return;
    }
    let library = Sonora::global(cx).library.clone();
    library.update(cx, |library, cx| {
        library.save_tracks(tracks.to_vec(), false, cx)
    });
}

type Whence = Rc<dyn Fn(&App) -> Option<Origin>>;

pub(crate) struct TrackSource {
    columns: &'static [ColumnSpec<TrackField>],
    whence: Option<Whence>,
    provider: Rc<dyn Tracks>,
    playback: Entity<Playback>,
    is_liked: Option<Entity<Library>>,
    /// Whether the rows are the library's own, both shelves of it. Offline mode keeps the
    /// streaming ones to their downloads, and only a catalog shelf's rows carry hearts.
    shelved: bool,
    /// The shelf the Local only or Streaming only filter keeps the library rows to.
    reach: Reach,
    album: Option<Entity<Detail>>,
    playlist: Option<Entity<Detail>>,
    /// The artist whose page lists the tracks, whose name the rows leave out.
    artist: Option<Entity<ArtistDetail>>,
    history: Option<Entity<History>>,
    /// Whether the rows are the listener's radio stations, which they put in order by dragging.
    stations: bool,
    menu: ItemMenu,
    table: Option<WeakEntity<TableState<TrackSource>>>,
    sieve: TrackSieve,
    /// The first row the playing track sits on, kept for the rows and the track it was found for.
    playing: RefCell<Option<(Stamp, TrackId, Option<usize>)>>,
    /// Keys the Random sort, so the shuffle holds still until the page is opened again or
    /// refreshed.
    seed: RandomState,
    /// Retains active slider bounds when their source values disappear.
    active_ranges: HashMap<&'static str, RangeAxis>,
    axes: RefCell<Option<(i18n::Language, Vec<Filter>)>>,
}

/// Builds a range axis, collecting stops only for snapped sliders.
fn range_axis(
    key: &'static str,
    mut values: impl Iterator<Item = f32>,
    unit: Unit,
) -> Option<Filter> {
    let first = values.next()?;
    let mut stops = (key != DURATION && key != BPM).then(|| vec![first]);
    let bounds = values.fold((first, first), |(low, high), value| {
        if let Some(stops) = &mut stops {
            stops.push(value);
        }
        (low.min(value), high.max(value))
    });
    if let Some(stops) = &mut stops {
        stops.sort_by(f32::total_cmp);
        stops.dedup();
    }
    (bounds.1 - bounds.0 > f32::EPSILON).then(|| {
        Filter::Range(RangeAxis {
            key,
            label: filter_label(key),
            bounds,
            value: bounds,
            unit,
            values: stops.map(Into::into),
        })
    })
}

/// Ranks options by frequency, then by id.
fn choices<'a>(words: impl Iterator<Item = &'a String>) -> Vec<Choice> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for word in words {
        *counts.entry(word).or_default() += 1;
    }
    let mut ranked: Vec<_> = counts.into_iter().collect();
    ranked.sort_by(|(a, x), (b, y)| y.cmp(x).then(a.cmp(b)));
    ranked
        .into_iter()
        .map(|(id, _)| choice(id, false))
        .collect()
}

/// Builds an option, translating inferred mood labels.
fn choice(id: &str, on: bool) -> Choice {
    let id: SharedString = id.to_owned().into();
    let label = sort::mood_label(&id);
    Choice { id, label, on }
}

/// What tells one list of rows from another without reading them all: how many there are,
/// where the first and the last sit and what their ids hash to. A list that is replaced, grows,
/// shrinks or takes a new first or last row reads differently.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    rows: usize,
    first: *const Track,
    last: *const Track,
    ends: u64,
}

impl Stamp {
    fn of(tracks: Joined<'_, Track>) -> Self {
        let first = tracks.first();
        let last = tracks.get(tracks.len().saturating_sub(1));
        let mut hasher = DefaultHasher::new();
        first.map(|track| &track.id).hash(&mut hasher);
        last.map(|track| &track.id).hash(&mut hasher);
        let at = |track: Option<&Track>| track.map_or(std::ptr::null(), std::ptr::from_ref);
        Self {
            rows: tracks.len(),
            first: at(first),
            last: at(last),
            ends: hasher.finish(),
        }
    }
}

/// What the number at the head of a row counts.
#[derive(Clone, Copy, PartialEq)]
enum Numbering {
    /// The row's place in the list, for anything that is not an album in order.
    Listing,
    /// The track's own number on the album.
    Track,
    /// The track's number behind its disc, for an album that spans more than one.
    Disc,
}

/// The disc a track sits on. Providers disagree on what an absent disc tag means, so a
/// single-disc album reads as disc one either way.
fn disc(track: &Track) -> u32 {
    track.disc_number.max(1)
}

/// What sets a track's album section apart: its disc when the album spans several, and the work
/// it belongs to.
fn section_key(track: &Track, discs: bool) -> (Option<u32>, Option<&str>) {
    (discs.then(|| disc(track)), track.meta.work.as_deref())
}

impl TrackSource {
    /// Deals the Random sort a new order, which the next rebuild of the table puts on screen.
    pub(crate) fn reshuffle(&mut self) {
        self.seed = RandomState::new();
    }

    pub(crate) fn new(
        columns: &'static [ColumnSpec<TrackField>],
        provider: impl Tracks,
        playback: Entity<Playback>,
        playlist_scrollbar: Entity<Scrollbar>,
        cx: &mut App,
    ) -> Self {
        Self {
            columns,
            whence: None,
            provider: Rc::new(provider),
            playback,
            is_liked: None,
            shelved: false,
            reach: Reach::default(),
            album: None,
            playlist: None,
            artist: None,
            history: None,
            stations: false,
            menu: ItemMenu::new(playlist_scrollbar, cx),
            table: None,
            sieve: TrackSieve::default(),
            playing: RefCell::new(None),
            seed: RandomState::new(),
            active_ranges: HashMap::new(),
            axes: RefCell::new(None),
        }
    }

    pub(crate) fn set_columns(&mut self, columns: &'static [ColumnSpec<TrackField>]) -> bool {
        let changed = !std::ptr::eq(self.columns.as_ptr(), columns.as_ptr());
        self.columns = columns;
        changed
    }

    /// Caches unfiltered options until the source changes. Filtering must not hide its own controls.
    fn axes(&self, cx: &App) -> Vec<Filter> {
        let language = i18n::language();
        let mut cache = self.axes.borrow_mut();
        if cache
            .as_ref()
            .is_some_and(|(cached, _)| *cached != language)
        {
            *cache = None;
        }
        cache
            .get_or_insert_with(|| {
                let tracks = self.provider.tracks(cx);
                let mut axes: Vec<_> = RANGES
                    .iter()
                    .filter_map(|(key, read, unit)| {
                        range_axis(key, tracks.iter().filter_map(read), *unit)
                    })
                    .collect();
                axes.extend(FACETS.iter().map(|(key, words)| {
                    Filter::Choice(ChoiceAxis {
                        key,
                        label: filter_label(key),
                        options: Rc::new(choices(tracks.iter().flat_map(words))),
                    })
                }));
                (language, axes)
            })
            .1
            .clone()
    }

    // resolved when play starts
    pub(crate) fn from(mut self, whence: impl Fn(&App) -> Option<Origin> + 'static) -> Self {
        self.whence = Some(Rc::new(whence));
        self
    }

    pub(crate) fn whence(&self, cx: &App) -> Option<Origin> {
        self.whence.as_ref().and_then(|whence| whence(cx))
    }

    /// The origin tag a song dragged from this table carries, for a move. A song its playlist
    /// holds more than once stays a copy, since the provider would take out every copy and the
    /// Undo would bring back one.
    fn origin_tag(&self, track: &Track, tracks: Joined<'_, Track>, cx: &App) -> Option<DragOrigin> {
        let origin = self.whence(cx)?;
        let once = origin.whence != state::Whence::Playlist
            || tracks.iter().filter(|other| other.id == track.id).count() == 1;
        once.then(|| origin_tag(&origin)).flatten()
    }

    pub(crate) fn table(mut self, table: WeakEntity<TableState<TrackSource>>) -> Self {
        self.table = Some(table);
        self
    }

    /// Marks the rows as the listener's radio stations, which can be dragged into a new order.
    pub(crate) fn stations(mut self) -> Self {
        self.stations = true;
        self
    }

    pub(crate) fn with_liked(mut self, library: Entity<Library>) -> Self {
        self.is_liked = Some(library);
        self
    }

    /// Marks the rows as the library's own. Offline mode keeps the streaming ones to what was
    /// downloaded, a shelf listing more than its favorites gets hearts and a favorites filter,
    /// and the Local only and Streaming only filters are offered. Needs `with_liked`, which
    /// supplies the library these ask.
    pub(crate) fn shelved(mut self) -> Self {
        self.shelved = true;
        self
    }

    /// Whether the table badges its local tracks, which only a library page that mixes both
    /// shelves does, see `Reach::marks_local`.
    pub(crate) fn marks_local(&self, cx: &App) -> bool {
        self.shelved && self.reach.marks_local(self.provider.tracks(cx).mixed())
    }

    /// Whether offline mode keeps a library row of `shelf` to its downloads.
    fn downloads_only(&self, shelf: Shelf, cx: &App) -> bool {
        self.shelved && Network::downloads_only(shelf, cx)
    }

    /// Whether offline mode keeps every library row to its downloads. The local files are never
    /// kept that way, so this holds only while there are none.
    fn all_downloads_only(&self, cx: &App) -> bool {
        self.downloads_only(Shelf::Streaming, cx)
            && self
                .is_liked
                .as_ref()
                .is_some_and(|library| library.read(cx).state(Shelf::Local).tracks().is_empty())
    }

    /// Whether a library row of `shelf` sits among more than the favorites, so its heart says
    /// something.
    fn catalog(&self, shelf: Shelf, cx: &App) -> bool {
        match (self.shelved, &self.is_liked) {
            (true, Some(library)) => library.read(cx).shape(shelf).is_catalog(),
            _ => false,
        }
    }

    /// Whether a favorites filter has something to drop. An album or a playlist can hold songs
    /// that are not favorites on any shelf, and a library page only when a catalog shelf has
    /// songs listed here.
    fn starrable(&self, cx: &App) -> bool {
        let Some(library) = self.is_liked.as_ref() else {
            return false;
        };
        if !self.shelved {
            return self.album.is_some() || self.playlist.is_some();
        }
        let library = library.read(cx);
        [Shelf::Streaming, Shelf::Local].into_iter().any(|shelf| {
            library.shape(shelf).is_catalog() && !library.state(shelf).tracks().is_empty()
        })
    }

    /// How the rows of this table are numbered. An album that spans more than one disc counts
    /// each track behind its disc on every shelf. A single-disc album on a catalog shelf is
    /// numbered by each track's own place, since the shelf holds only the files it was given and a
    /// missing one leaves a gap.
    fn numbering(&self, cx: &App) -> Numbering {
        let Some(id) = self.album.as_ref().and_then(|album| album.read(cx).id()) else {
            return Numbering::Listing;
        };
        if self.headed(cx) == Some(true) {
            return Numbering::Disc;
        }

        let catalog = Sonora::global(cx)
            .library
            .read(cx)
            .shape(Shelf::of(id))
            .is_catalog();
        match catalog {
            true => Numbering::Track,
            false => Numbering::Listing,
        }
    }

    /// Whether this table is an album whose tracks stand under headings, holding whether it spans
    /// more than one disc. An album on one disc is headed only when some track names the
    /// classical work it belongs to.
    fn headed(&self, cx: &App) -> Option<bool> {
        self.album.as_ref()?.read(cx).id()?;
        let tracks = self.provider.tracks(cx);
        let first = tracks.first().map(disc);
        let discs = tracks.iter().any(|track| Some(disc(track)) != first);
        let works = tracks.iter().any(|track| track.meta.work.is_some());
        (discs || works).then_some(discs)
    }

    /// The label a row rests at, or `None` to let the cell count the rows.
    fn number(&self, track: &Track, sectioned: bool, cx: &App) -> Option<SharedString> {
        if track.track_number == 0 {
            return None;
        }

        match self.numbering(cx) {
            Numbering::Listing => None,
            Numbering::Track => Some(track.track_number.to_string().into()),
            Numbering::Disc if sectioned => Some(track.track_number.to_string().into()),
            Numbering::Disc => Some(format!("{}.{}", disc(track), track.track_number).into()),
        }
    }

    /// Whether the Favorites only filter is on, so a change to the favorites changes the rows.
    pub(crate) fn favorites_only(&self) -> bool {
        self.sieve.favorites
    }

    fn starred(&self, track: &Track, cx: &App) -> bool {
        match (&self.is_liked, track.id.as_ref()) {
            (Some(library), Some(id)) => library.read(cx).saved(id),
            _ => false,
        }
    }

    /// The day the listener favorited a track, when a catalog shelf knows it.
    fn liked_at(&self, track: &Track, cx: &App) -> Option<i64> {
        let (Some(library), Some(id)) = (&self.is_liked, track.id.as_ref()) else {
            return None;
        };
        library.read(cx).track_liked_at(id)
    }

    pub(crate) fn with_playlist(mut self, detail: Entity<Detail>) -> Self {
        self.playlist = Some(detail);
        self
    }

    pub(crate) fn with_album(mut self, detail: Entity<Detail>) -> Self {
        self.album = Some(detail);
        self
    }

    pub(crate) fn with_artist(mut self, detail: Entity<ArtistDetail>) -> Self {
        self.artist = Some(detail);
        self
    }

    pub(crate) fn with_history(mut self, history: Entity<History>) -> Self {
        self.history = Some(history);
        self
    }

    fn artist_cell(&self, cell: &Cell<TrackField>, track: &Track, color: Hsla) -> AnyElement {
        ArtistsCell::new(cell, &track.artist_refs, track.artists.clone(), color).into_any_element()
    }

    /// The album's name, which opens the album and, right-clicked, the album's own menu. In a row
    /// with artists under the title it steps down a size, so the title leads the row.
    fn album_cell(
        &self,
        cell: &Cell<TrackField>,
        track: &Track,
        color: Hsla,
        cx: &App,
    ) -> AnyElement {
        let name = self.album_name(cell, track, color, cx);
        match cell.stacked {
            true => div()
                .flex_none()
                .h_full()
                .text_size(cx.theme().text(Text::Label))
                .child(name)
                .into_any_element(),
            false => name,
        }
    }

    fn album_name(
        &self,
        cell: &Cell<TrackField>,
        track: &Track,
        color: Hsla,
        cx: &App,
    ) -> AnyElement {
        let Some(id) = track.album_id.clone() else {
            return TextCell::new(cell, track.album.clone())
                .text_color(color)
                .into_any_element();
        };
        let album = Sonora::global(cx)
            .library
            .read(cx)
            .album(&id)
            .cloned()
            .unwrap_or_else(|| Album {
                id: id.clone(),
                name: track.album.to_string(),
                artists: track.album_artist.to_string(),
                cover: track.cover.as_deref().map(str::to_owned),
                ..Album::default()
            });

        LinkCell::new(
            cell,
            "album",
            track.album.clone(),
            Destination::Album(id.text().into()),
        )
        .text_color(color)
        .menu(Item::Album(album))
        .into_any_element()
    }

    /// Whether a row can start playback now, which a track that has to be streamed cannot while
    /// the network is gone.
    fn plays_now(&self, track: &Track, cx: &App) -> bool {
        track.playable
            && self
                .playback
                .read(cx)
                .unreachable_reason(track, cx)
                .is_none()
    }

    fn index_cell(&self, cell: &Cell<TrackField>, track: &Track, cx: &App) -> AnyElement {
        let playing = self.now_playing(cell.row, cx);
        let playable = self.plays_now(track, cx)
            && !self
                .playlist
                .as_ref()
                .is_some_and(|detail| detail.read(cx).previewing_playlist());
        let number = self.number(track, cell.sectioned, cx);
        let index = IndexCell::new(cell)
            .playing(playing)
            .playable(playable)
            .when_some(number, IndexCell::number);
        if !playable {
            return index.into_any_element();
        }

        let playback = self.playback.clone();
        let source = self.provider.clone();
        let at = cell.row;
        let provider = self.provider.clone();
        let table = self.table.clone();
        let whence = self.whence.clone();
        let row = cell.row;
        index
            .preload(Box::new(move |cx| {
                let Some(track) = source.tracks(cx).get(at).cloned() else {
                    return;
                };
                playback.update(cx, |playback, _| playback.preload(&track));
            }))
            .toggles(&self.playback, move |playback, cx| {
                let from = whence.as_ref().and_then(|whence| whence(cx));
                let Some(table) = table.as_ref().and_then(|table| table.upgrade()) else {
                    playback.start(provider.tracks(cx).to_vec(), row, from, cx);
                    return;
                };
                if let (queued, Some(start)) = queue(&table, Some(row), cx) {
                    playback.start(queued, start, from, cx);
                }
            })
            .into_any_element()
    }

    fn title_cell(
        &self,
        cell: &Cell<TrackField>,
        track: &Track,
        color: Option<Hsla>,
        detail: Hsla,
        cx: &App,
    ) -> AnyElement {
        let (title, subtitle) = track.title_parts();
        // gpui blends a highlight's color over the title's, so a title that is already dimmed,
        // as on a row that cannot play, fades its subtitle instead
        let faint = match color {
            Some(_) => HighlightStyle {
                fade_out: Some(0.5),
                ..HighlightStyle::default()
            },
            None => HighlightStyle {
                color: Some(detail),
                ..HighlightStyle::default()
            },
        };
        let status = match self.marks_local(cx) && track.id.as_ref().is_some_and(TrackId::is_local)
        {
            true => Some(LocalBadge::new(cell.row).into_any_element()),
            false => download_mark(cell, track, cx),
        };
        TitleCell::new(cell, track.name.clone())
            .when(!subtitle.is_empty(), |this| {
                this.subtitle(title.len(), faint)
            })
            .when_some(color, TitleCell::color)
            .when(track.explicit, |this| this.explicit(t!("song-explicit")))
            .when(self.names_artists(cell, track, cx), |this| {
                this.under(ArtistsUnder::new(
                    &track.artist_refs,
                    track.artists.clone(),
                    detail,
                    cell.tipped,
                ))
            })
            .when_some(status, TitleCell::status)
            .when_some(self.liked_button(cell, track, cx), TitleCell::liked)
            .into_any_element()
    }

    /// Whether the title names the track's artists under it. An album page has no artist column
    /// and names them only on a track whose artists differ from the album's. Any other table names
    /// them once it folded its artist column, unless they are the artist whose page it is.
    fn names_artists(&self, cell: &Cell<TrackField>, track: &Track, cx: &App) -> bool {
        let shown = match self.album.is_some() {
            true => true,
            false => cell.carries == Some(TrackField::Artists),
        };
        shown && !track.artists.is_empty() && !self.credits_page_artists(track, cx)
    }

    /// Whether a track credits exactly the artists its page is about, an album's own artists or the
    /// artist whose page lists it, so naming them on its row would only repeat the page.
    fn credits_page_artists(&self, track: &Track, cx: &App) -> bool {
        let page = match (&self.album, &self.artist) {
            (Some(album), _) => album
                .read(cx)
                .header()
                .map(|header| (lowered(&header.artist_refs), header.artist.clone())),
            (None, Some(artist)) => artist.read(cx).artist().map(|artist| {
                (
                    BTreeSet::from([artist.name.to_lowercase()]),
                    Some(artist.name.clone()),
                )
            }),
            (None, None) => None,
        };
        let Some((names, joined)) = page else {
            return false;
        };
        match names.is_empty() || track.artist_refs.is_empty() {
            true => {
                joined.is_some_and(|joined| joined.to_lowercase() == track.artists.to_lowercase())
            }
            false => names == lowered(&track.artist_refs),
        }
    }

    fn liked_button(&self, cell: &Cell<TrackField>, track: &Track, cx: &App) -> Option<AnyElement> {
        let library = self.is_liked.as_ref()?;
        let id = track.id.clone()?;
        // on a saved shelf every listed track is a favorite, so the heart would say nothing
        if self.shelved && !self.catalog(Shelf::of_track(&id), cx) {
            return None;
        }
        let theme = *cx.theme();
        let state = library.read(cx);
        let saved = state.saved(&id);
        let pending = state.pending(&id);
        let library = library.clone();
        let source = self.provider.clone();
        let at = cell.row;
        // Every album opens in the same screen, so a button keyed by its row would carry the
        // last album's heart over and play a swap from it.
        let key = (ElementId::from("toggle-liked-track"), id.to_string());

        Some(
            Button::new(key)
                .ghost()
                .backgroundless()
                .small()
                .icon(match saved {
                    true => "icons/heart-filled.svg",
                    false => "icons/heart.svg",
                })
                .tooltip(match saved {
                    true => "menu-remove-from-library",
                    false => "menu-add-to-library",
                })
                .tint(match saved {
                    true => theme.primary,
                    false => theme.muted_foreground.opacity(SETTLED),
                })
                .when(!saved, |this| {
                    this.invisible()
                        .group_hover(ROW_GROUP, |style| style.visible())
                })
                .disabled(pending)
                .on_click(move |_, _, cx| {
                    let Some(track) = source.tracks(cx).get(at).cloned() else {
                        return;
                    };
                    library.update(cx, |library, cx| library.toggle(track, cx));
                })
                .into_any_element(),
        )
    }

    /// Whether the current track is playing locally or remotely, for its first row only.
    pub(crate) fn now_playing(&self, row: usize, cx: &App) -> Option<bool> {
        let (sole, playing) = self.current_row(cx)?;
        (sole == row).then_some(playing)
    }

    /// The first row the current track sits on, and whether it is playing locally or remotely.
    fn current_row(&self, cx: &App) -> Option<(usize, bool)> {
        let (current, playing) = track_playback(self.playback.read(cx), cx);
        let current = current?;
        let playing = playing?;
        let tracks = self.provider.tracks(cx);
        // where the playing track first sits is found once per list, and found again once a
        // reorder in place has put another track there
        let stamp = Stamp::of(tracks);
        let kept = self
            .playing
            .borrow()
            .as_ref()
            .filter(|(seen, id, _)| *seen == stamp && *id == current)
            .map(|(_, _, sole)| *sole)
            .filter(|sole| {
                sole.and_then(|sole| tracks.get(sole))
                    .is_none_or(|track| track.id.as_ref() == Some(&current))
            });
        let sole = match kept {
            Some(sole) => sole,
            None => {
                let sole = tracks
                    .iter()
                    .position(|track| track.id.as_ref() == Some(&current));
                *self.playing.borrow_mut() = Some((stamp, current, sole));
                sole
            }
        }?;

        Some((sole, playing))
    }

    pub(crate) fn at(&self, row: usize, cx: &App) -> Option<Track> {
        self.provider.tracks(cx).get(row).cloned()
    }

    pub(crate) fn peek<'a>(&self, row: usize, cx: &'a App) -> Option<&'a Track> {
        self.provider.tracks(cx).get(row)
    }

    pub(crate) fn menu(&self) -> &ItemMenu {
        &self.menu
    }
}

impl TableSource for TrackSource {
    type Field = TrackField;

    fn invalidate(&mut self) {
        *self.axes.get_mut() = None;
    }

    fn columns(&self) -> &'static [ColumnSpec<TrackField>] {
        self.columns
    }

    fn rows(&self, cx: &App) -> usize {
        self.provider.tracks(cx).len()
    }

    /// A list that comes in the order it was added shows no Date added column, even once a
    /// song added here has been stamped with today's date.
    fn populated(&self, field: TrackField, rows: &[usize], cx: &App) -> bool {
        if field == TrackField::AddedAt && self.provider.arrival(cx).is_some() {
            return false;
        }
        if field == TrackField::Random {
            return false;
        }
        if field == TrackField::LikedAt {
            return self.shelved
                && self
                    .is_liked
                    .as_ref()
                    .is_some_and(|library| library.read(cx).dates_likes(LibraryPart::Tracks));
        }
        if rows.is_empty() {
            return field != TrackField::AddedAt || self.provider.dates_rows(cx);
        }
        let tracks = self.provider.tracks(cx);
        let mut shown = rows.iter().filter_map(|&row| tracks.get(row));
        match field {
            TrackField::Artists => shown.any(|track| !track.artists.is_empty()),
            TrackField::Album => shown.any(|track| !track.album.is_empty()),
            TrackField::Genre | TrackField::Mood | TrackField::Tags => {
                shown.any(|track| !sort::words(track, field).is_empty())
            }
            TrackField::Bpm => shown.any(|track| track.meta.bpm.is_some()),
            TrackField::Year => shown.any(|track| track.release_date.is_some()),
            TrackField::Popularity => shown.any(|track| track.popularity > 0),
            TrackField::AddedAt => shown.any(|track| self.provider.added_at(track, cx).is_some()),
            TrackField::PlayedAt => shown.any(|track| track.added_at.is_some()),
            TrackField::AddedBy => shown.any(|track| track.meta.added_by.is_some()),
            TrackField::Plays => shown.any(|track| track.meta.playcount.is_some()),
            _ => true,
        }
    }

    fn directed(&self, field: TrackField) -> bool {
        field != TrackField::Random
    }

    /// A list that comes in the order it was added sorts by Date added through that order.
    fn sorts_by(&self, field: TrackField, populated: bool, cx: &App) -> bool {
        match field {
            TrackField::Random => true,
            TrackField::AddedAt if self.provider.arrival(cx).is_some() => true,
            _ => populated,
        }
    }

    fn matches(&self, row: usize, query: &str, cx: &App) -> bool {
        self.peek(row, cx).is_some_and(|track| {
            if !self.sieve.keeps(track) {
                return false;
            }
            if self.sieve.favorites && !self.starred(track, cx) {
                return false;
            }
            let shelf = track.id.as_ref().map_or(Shelf::Streaming, Shelf::of_track);
            if (self.sieve.downloaded || self.downloads_only(shelf, cx))
                && !track
                    .provider_id()
                    .is_some_and(|id| state::downloaded(id, cx))
            {
                return false;
            }
            if self.reach.active() && (track.id.is_none() || !self.reach.keeps_shelf(shelf)) {
                return false;
            }
            hits(track, query)
        })
    }

    fn filter_axes(&self, cx: &App) -> Vec<Filter> {
        if self.provider.tracks(cx).len() <= 1 && !self.sieve.active() {
            return Vec::new();
        }
        let mut axes = self.axes(cx);
        for saved in self.active_ranges.values() {
            let mut kept = saved.clone();
            kept.label = filter_label(saved.key);
            if let Some(Filter::Range(current)) = axes
                .iter_mut()
                .find(|axis| matches!(axis, Filter::Range(axis) if axis.key == saved.key))
            {
                // Widen for new data without losing the selected range's original ends.
                kept.bounds = (
                    kept.bounds.0.min(current.bounds.0),
                    kept.bounds.1.max(current.bounds.1),
                );
                if let (Some(values), Some(fresh)) = (&kept.values, &current.values)
                    && values != fresh
                {
                    let mut merged = values.to_vec();
                    merged.extend(fresh.iter().copied());
                    merged.sort_by(f32::total_cmp);
                    merged.dedup();
                    kept.values = Some(merged.into());
                }
                *current = kept;
            } else {
                axes.push(Filter::Range(kept));
            }
        }
        axes.sort_by_key(|axis| match axis {
            Filter::Range(axis) => RANGES.iter().position(|(key, _, _)| *key == axis.key),
            _ => Some(RANGES.len()),
        });
        for axis in &mut axes {
            match axis {
                Filter::Range(axis) => {
                    let (low, high) = self
                        .sieve
                        .ranges
                        .get(axis.key)
                        .copied()
                        .unwrap_or(axis.bounds);
                    axis.value = (
                        low.clamp(axis.bounds.0, axis.bounds.1),
                        high.clamp(axis.bounds.0, axis.bounds.1),
                    );
                }
                Filter::Choice(axis) => {
                    // The cached options start with nothing picked and are shared, so an axis
                    // nobody picked from stays untouched instead of being copied every frame.
                    if let Some(picked) = self.sieve.picks.get(axis.key) {
                        let options = Rc::make_mut(&mut axis.options);
                        for option in options.iter_mut() {
                            option.on = picked.contains(option.id.as_ref());
                        }
                        // Keep stale picks visible so they can still be cleared.
                        for id in picked {
                            if !options.iter().any(|option| option.id == id.as_str()) {
                                options.push(choice(id, true));
                            }
                        }
                    }
                }
                Filter::Flag(_) => {}
            }
        }
        axes.retain(|axis| !matches!(axis, Filter::Choice(axis) if axis.options.is_empty()));
        // Offline mode already keeps a shelf to its downloads, so that filter would do nothing.
        let offered = self.sieve.downloaded || !Sonora::global(cx).downloads.read(cx).is_empty();
        axes.extend(
            self.sieve
                .flags(self.starrable(cx), offered && !self.all_downloads_only(cx)),
        );
        if self.shelved {
            axes.extend(self.reach.axes(self.provider.tracks(cx).mixed()));
        }
        axes
    }

    fn filter(&mut self, change: FilterChange, cx: &App) -> bool {
        if self.reach.filter(&change) {
            return true;
        }
        match change {
            FilterChange::Range(key, value) => {
                if !RANGES.iter().any(|(known, ..)| *known == key)
                    || self.sieve.ranges.get(key).copied() == value
                {
                    return false;
                }
                match value {
                    Some(value) => {
                        // The axis as it first narrowed keeps its bounds if the values behind
                        // them disappear. Later steps of the same drag leave it alone.
                        if !self.active_ranges.contains_key(key) {
                            let saved =
                                self.filter_axes(cx)
                                    .into_iter()
                                    .find_map(|axis| match axis {
                                        Filter::Range(axis) if axis.key == key => Some(axis),
                                        _ => None,
                                    });
                            self.active_ranges.extend(saved.map(|axis| (key, axis)));
                        }
                        self.sieve.ranges.insert(key, value);
                    }
                    None => {
                        self.active_ranges.remove(key);
                        self.sieve.ranges.remove(key);
                    }
                }
            }
            FilterChange::Choice(key, id, on) => {
                self.sieve.pick(key, &id, on);
            }
            FilterChange::Flag(key, value) => match key {
                "filter-hide-explicit" => self.sieve.hide_explicit = value,
                "filter-collaborations" => self.sieve.collaborations = value,
                "filter-favorites" => self.sieve.favorites = value,
                "filter-downloaded" => self.sieve.downloaded = value,
                _ => return false,
            },
            FilterChange::Reset => {
                self.sieve = Default::default();
                self.active_ranges.clear();
                self.reach = Reach::default();
            }
        }
        true
    }

    fn filtered(&self, _cx: &App) -> bool {
        self.sieve.active() || self.reach.active()
    }

    fn playing(&self, row: usize, cx: &App) -> bool {
        self.now_playing(row, cx).is_some()
    }

    fn playing_rows(&self, cx: &App) -> Playing {
        Playing::One(self.current_row(cx).map(|(sole, _)| sole))
    }

    fn is_loading(&self, cx: &App) -> bool {
        self.provider.is_loading(cx)
    }

    /// Why a track that has to be streamed cannot play while the network is gone, in the words
    /// of the toast picking it would raise.
    fn tip(&self, row: usize, cx: &App) -> Option<SharedString> {
        let track = self.provider.tracks(cx).get(row)?;
        let reason = self.playback.read(cx).unreachable_reason(track, cx)?;
        let mut args = i18n::FluentArgs::new();
        if let Some(provider) = reason.provider() {
            args.set("name", i18n::Value::value(provider.as_ref()));
        }
        Some(i18n::lookup(reason.key(), Some(&args)))
    }

    fn pending(&self, cx: &App) -> Option<Pending> {
        self.provider.pending(cx)
    }

    /// The track's title and artists, which is what a screen reader announces for its row.
    fn name(&self, row: usize, cx: &App) -> Option<SharedString> {
        let track = self.provider.tracks(cx).get(row)?;
        let name = match track.artists.is_empty() {
            true => SharedString::from(track.name.clone()),
            false => t!(
                "track-row-name",
                title = track.name.as_str(),
                artists = &*track.artists
            ),
        };
        Some(match track.playable {
            true => name,
            false => t!("common-unavailable", name = &name),
        })
    }

    fn row_key(&self, row: usize, cx: &App) -> Option<SharedString> {
        let id = self.provider.tracks(cx).get(row)?.id.as_ref()?.to_string();
        Some(id.into())
    }

    fn pin(&self, row: usize, cx: &App) -> Option<Pin> {
        let tracks = self.provider.tracks(cx);
        let track = tracks.get(row)?;
        Some(track.pin()?.origin(self.origin_tag(track, tracks, cx)))
    }

    fn cell(&self, cell: Cell<TrackField>, cx: &mut App) -> AnyElement {
        let muted = cx.theme().muted_foreground;

        let Some(track) = self.provider.tracks(cx).get(cell.row) else {
            return cell.frame().into_any_element();
        };

        if cell.field == TrackField::Index {
            return self.index_cell(&cell, track, cx);
        }
        let faded = muted.opacity(0.5);
        let (title, detail) = match self.plays_now(track, cx) {
            true => (None, muted),
            false => (Some(faded), faded),
        };

        match cell.field {
            TrackField::Cover => ArtworkCell::new(&cell, track.cover.as_deref().map(str::to_owned))
                .into_any_element(),
            TrackField::Title => self.title_cell(&cell, track, title, detail, cx),
            TrackField::Artists => self.artist_cell(&cell, track, detail),
            TrackField::Album => self.album_cell(&cell, track, detail, cx),
            TrackField::Genre | TrackField::Tags => {
                TextCell::new(&cell, sort::words(track, cell.field).join(", "))
                    .text_color(detail)
                    .into_any_element()
            }
            TrackField::Mood => TextCell::new(
                &cell,
                track
                    .meta
                    .moods
                    .iter()
                    .map(|mood| sort::mood_label(mood).to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
            .text_color(detail)
            .into_any_element(),
            TrackField::Bpm => TextCell::new(
                &cell,
                track
                    .meta
                    .bpm
                    .map(|bpm| format!("{bpm:.1}"))
                    .unwrap_or_default(),
            )
            .text_color(detail)
            .into_any_element(),
            TrackField::Year => TextCell::new(
                &cell,
                track
                    .release_date
                    .map(|date| date.year().to_string())
                    .unwrap_or_default(),
            )
            .text_color(detail)
            .into_any_element(),
            TrackField::Popularity => TextCell::new(
                &cell,
                match track.popularity {
                    0 => String::new(),
                    popularity => popularity.to_string(),
                },
            )
            .text_color(detail)
            .into_any_element(),
            TrackField::AddedAt => {
                TextCell::new(&cell, format::stamp(self.provider.added_at(track, cx)))
                    .text_color(detail)
                    .when_some(track.meta.added_by.clone(), TextCell::credit)
                    .into_any_element()
            }
            TrackField::LikedAt => TextCell::new(&cell, format::stamp(self.liked_at(track, cx)))
                .text_color(detail)
                .into_any_element(),
            TrackField::AddedBy => match track.meta.added_by.clone() {
                Some(added) => LinkCell::new(
                    &cell,
                    "added-name",
                    added.name.clone(),
                    Destination::User(added.id.clone().into()),
                )
                .text_color(detail)
                .credit(added)
                .into_any_element(),
                None => cell.frame().into_any_element(),
            },
            TrackField::PlayedAt => TextCell::new(&cell, format::relative_stamp(track.added_at))
                .text_color(detail)
                .into_any_element(),
            TrackField::Plays => TextCell::new(
                &cell,
                track.meta.playcount.map(format::count).unwrap_or_default(),
            )
            .text_color(detail)
            .into_any_element(),
            TrackField::Duration => TextCell::length(&cell, track.duration)
                .text_color(detail)
                .into_any_element(),
            TrackField::Index | TrackField::Random => cell.frame().into_any_element(),
        }
    }

    fn picking(&self) -> bool {
        true
    }

    /// A track list keeps one row height whether or not its artists sit under the titles, so
    /// turning the artist column on or narrowing the window never resizes the rows. Compact rows
    /// keep the artists in their column and stand one line tall, except on an album page, which
    /// has no artist column and names a guest artist under the title.
    fn tall(&self, metrics: &Metrics) -> bool {
        metrics.stacks || self.album.is_some()
    }

    fn context_menu(&self, rows: &[usize], visible: &[TrackField], cx: &App) -> Option<Menu> {
        let tracks: Vec<Track> = rows.iter().filter_map(|&row| self.at(row, cx)).collect();
        if tracks.is_empty() {
            return None;
        }
        let columns = match Sonora::global(cx).settings.read(cx).adaptive_menu() {
            true => TrackColumns {
                album: visible.contains(&TrackField::Album),
                artists: visible.contains(&TrackField::Artists),
            },
            false => TrackColumns::default(),
        };
        if let Some(history) = &self.history {
            return Some(
                self.menu
                    .for_history_tracks(&tracks, history.clone(), columns, cx),
            );
        }
        Some(match (&self.album, &self.playlist) {
            (Some(detail), _) => {
                let id = detail.read(cx).id()?;
                self.menu.for_album_tracks(&tracks, id, columns, cx)
            }
            (_, Some(detail)) => {
                self.menu
                    .for_playlist_tracks(&tracks, detail.clone(), columns, cx)
            }
            (None, None) => self.menu.for_table_tracks(&tracks, columns, cx),
        })
    }

    /// A playlist's rows move when its provider keeps the order, and are refused with a
    /// message when the playlist is the listener's but the provider keeps none.
    fn row_moves(&self, cx: &App) -> RowMoves {
        if self.stations {
            return RowMoves::On;
        }
        let Some(detail) = &self.playlist else {
            return RowMoves::Off;
        };
        match detail.read(cx).reorder(cx) {
            Reorder::On => RowMoves::On,
            Reorder::Unsupported | Reorder::Ruled => RowMoves::Refused,
            Reorder::Off => RowMoves::Off,
        }
    }

    fn context_menu_will_open(&self, _rows: &[usize], cx: &App) {
        self.menu.reset(cx);
    }

    /// Reads the track list and its order of arrival once, and each row's key once, rather
    /// than through the library on every comparison.
    fn sort(&self, field: TrackField, direction: Sort, rows: &mut [usize], cx: &App) {
        let tracks = self.provider.tracks(cx);
        match (field, self.provider.arrival(cx)) {
            (TrackField::AddedAt, Some(arrival)) => sort::by_arrival(arrival, direction, rows),
            (TrackField::AddedAt, None) => sort::ranked(rows, direction, |row| {
                tracks
                    .get(row)
                    .and_then(|track| self.provider.added_at(track, cx))
            }),
            (TrackField::Random, _) => {
                // a track with no id has nothing steady to hash, so its row stands in for one
                rows.sort_by_cached_key(|&row| {
                    let id = tracks.get(row).map(|track| &track.id);
                    self.seed
                        .hash_one((id, id.is_some_and(Option::is_none).then_some(row)))
                })
            }
            (TrackField::LikedAt, _) => sort::ranked(rows, direction, |row| {
                tracks.get(row).and_then(|track| self.liked_at(track, cx))
            }),
            _ => sort::by_field(tracks, field, direction, rows),
        }
    }

    fn group(&self, field: TrackField, row: usize, cx: &App) -> Option<SharedString> {
        sort::group(self.provider.tracks(cx), field, row)
    }

    /// An album sections its tracks by disc when it spans more than one, and by work within a
    /// disc. A section is keyed by the row of its first track, which the heading reads its text
    /// from. Tracks of a single-disc album that belong to no work stand under a heading of their
    /// own, so they never read as part of the work above them.
    fn section(&self, row: usize, cx: &App) -> Option<u32> {
        let discs = self.headed(cx)?;
        let tracks = self.provider.tracks(cx);
        let own = section_key(tracks.get(row)?, discs);
        let start = (0..row)
            .rev()
            .find(|&at| {
                tracks
                    .get(at)
                    .is_none_or(|track| section_key(track, discs) != own)
            })
            .map_or(0, |at| at + 1);
        u32::try_from(start).ok()
    }

    fn heading(&self, section: u32, cx: &App) -> SharedString {
        let track = self.provider.tracks(cx).get(section as usize);
        let discs = self.headed(cx) == Some(true);
        match (track, discs) {
            (Some(track), true) => match track.meta.work.as_deref() {
                Some(work) => t!("album-disc-work", number = disc(track), work = work),
                None => t!("album-disc", number = disc(track)),
            },
            (Some(track), false) => match track.meta.work.as_deref() {
                Some(work) => work.to_owned().into(),
                None => t!("album-other-tracks"),
            },
            (None, _) => SharedString::default(),
        }
    }

    /// A heading that names only a disc shows the disc icon, and one over a work or the other
    /// tracks beside the works shows a list.
    fn heading_icon(&self, section: u32, cx: &App) -> Option<&'static str> {
        let work = self
            .provider
            .tracks(cx)
            .get(section as usize)
            .is_some_and(|track| track.meta.work.is_some());
        match work || self.headed(cx) == Some(false) {
            true => Some("icons/list-music.svg"),
            false => Some("icons/disc-3.svg"),
        }
    }
}

/// How far a download the listener asked for has got, shown before the heart. The arrow sits on
/// a filled disc like the explicit badge, the accent ring fades once the download lands, and a
/// track still waiting its turn or only cached because it played shows nothing.
fn download_mark(cell: &Cell<TrackField>, track: &Track, cx: &App) -> Option<AnyElement> {
    let id = track.provider_id()?;
    let downloads = Sonora::global(cx).downloads.read(cx);
    let theme = cx.theme();
    let mark = ("download-mark", cell.row);
    let ring = |done| {
        ArrowRing::new(mark, done)
            .color(theme.primary)
            .arrow(theme.muted_foreground)
            .backdrop(theme.muted)
    };
    let (ring, landed) = match downloads.track(id)? {
        Progress::Done => (ring(Some(1.)), true),
        Progress::Running => (ring(downloads.fraction(id)), false),
        Progress::Waiting => return None,
        Progress::Failed => (ring(Some(0.)).arrow(theme.danger), false),
    };
    // The id stays the same in every state, since the ring keeps its animation under it and a
    // new id on landing would skip the fade. Only a landed download keeps a name, since no
    // catalogued string says what a running or failed one is doing here.
    let ring = div()
        .id(("downloaded-mark", cell.row))
        .flex_none()
        .child(ring);
    Some(match landed {
        true => ring
            .role(Role::Image)
            .aria_label(t!("filter-downloaded"))
            .into_any_element(),
        false => ring.into_any_element(),
    })
}

/// Redraws a track table whenever downloads move, so the marks on its rows keep up.
pub(crate) fn follow_downloads<T: 'static>(cx: &mut Context<T>) {
    let downloads = Sonora::global(cx).downloads.clone();
    cx.observe(&downloads, |_, _, cx| cx.notify()).detach();
}

/// The lowercased names of a credit, to compare credits regardless of capitalisation and order.
fn lowered(artists: &[ArtistRef]) -> BTreeSet<String> {
    artists
        .iter()
        .map(|artist| artist.name.to_lowercase())
        .collect()
}

#[cfg(test)]
mod fixture {
    use std::time::Duration;

    use music::{Track, TrackId};

    pub(super) fn track(seconds: u64, explicit: bool, playable: bool) -> Track {
        Track {
            id: Some(TrackId::from("id")),
            playable,
            duration: Duration::from_secs(seconds),
            explicit,
            ..Default::default()
        }
    }
}
