use std::cell::RefCell;
use std::rc::Rc;
use ui::{ActiveTheme as _, Filter, FilterChange, FlagAxis, RangeAxis, Unit};

use gpui::prelude::*;
use gpui::{AnyElement, App, Entity, SharedString, TextAlign};
use i18n::t;
use music::ItemId;
use music::Playlist;
use state::{
    Collection, Filed, Folder, Library, LibraryPart, LibraryState, Network, Origin, Playback,
    Shelf, Sonora,
};
use ui::rank::{ESSENTIAL, HANDY, NICE, SPARE};
use ui::{Cell, ColumnSpec, Menu, Pin, PinKind, Sort, TableSource, Width};

use crate::shared::blend::{self, Joined, Reach};
use crate::shared::cards::folder_pin;
use crate::shared::cells::{
    self, ArtworkCell, DATE, IndexCell, LinkCell, NUMBER, TRAILING, TextCell,
};
use crate::shared::format;
use crate::shared::menus::{Item, ItemMenu};
use crate::shared::pins::Pinned as _;
use crate::shared::text::holds;

use super::albums::stops;
use super::sort_folded_by;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaylistField {
    Index,
    Cover,
    Name,
    Owner,
    TrackCount,
    Modified,
}

const COLUMN: ColumnSpec<PlaylistField> = ColumnSpec::filling(PlaylistField::Index);

const INDEX: ColumnSpec<PlaylistField> = ColumnSpec::numbering(PlaylistField::Index, NUMBER);

const COVER: ColumnSpec<PlaylistField> = ColumnSpec::artwork(PlaylistField::Cover);

const NAME: ColumnSpec<PlaylistField> = ColumnSpec {
    field: PlaylistField::Name,
    key: "name",
    header: "column-name",
    width: Width::Fill(0.55),
    rank: ESSENTIAL,
    ..COLUMN
};

const OWNER: ColumnSpec<PlaylistField> = ColumnSpec {
    field: PlaylistField::Owner,
    key: "owner",
    header: "column-owner",
    width: Width::Fill(0.45),
    rank: NICE,
    ..COLUMN
};

const TRACK_COUNT: ColumnSpec<PlaylistField> = ColumnSpec {
    field: PlaylistField::TrackCount,
    key: "tracks",
    header: "column-tracks",
    align: TextAlign::Right,
    width: Width::Fixed(TRAILING),
    rank: SPARE,
    ..COLUMN
};

const MODIFIED: ColumnSpec<PlaylistField> = ColumnSpec {
    field: PlaylistField::Modified,
    key: "modified",
    header: "column-modified",
    width: Width::Fixed(DATE),
    rank: HANDY,
    ..COLUMN
};

pub(crate) const COLUMNS: &[ColumnSpec<PlaylistField>] =
    &[INDEX, COVER, NAME, OWNER, MODIFIED, TRACK_COUNT];

pub(crate) struct PlaylistSource {
    library: Entity<Library>,
    playback: Entity<Playback>,
    /// The folder whose direct contents this source lists, or `None` for the whole library.
    folder: Option<ItemId>,
    owned: bool,
    /// The span of track counts the Tracks filter keeps, or every playlist while it is unset.
    tracks_span: Option<(f32, f32)>,
    /// Keep only playlists that were downloaded whole.
    downloaded: bool,
    /// The shelf the Local only or Streaming only filter keeps the playlists to.
    reach: Reach,
    /// The state of the row menu's Move to folder submenu.
    menu: ItemMenu,
    /// The direct playlists and child folders of the scoped folder in source row order, kept
    /// until the scope or the library changes so resolving a row is one lookup.
    index: RefCell<Option<Rc<ScopedIndex>>>,
}

/// The rows a scoped folder lists: direct playlists first, then direct child folders.
enum ScopedRow {
    Playlist(ItemId),
    Folder(ItemId),
}

struct ScopedIndex {
    rows: Vec<ScopedRow>,
}

impl PlaylistSource {
    pub(crate) fn shelved(
        library: Entity<Library>,
        playback: Entity<Playback>,
        menu: ItemMenu,
    ) -> Self {
        Self::new(library, playback, menu, None)
    }

    fn new(
        library: Entity<Library>,
        playback: Entity<Playback>,
        menu: ItemMenu,
        folder: Option<ItemId>,
    ) -> Self {
        Self {
            library,
            playback,
            menu,
            folder,
            owned: false,
            tracks_span: None,
            downloaded: false,
            reach: Reach::default(),
            index: RefCell::new(None),
        }
    }

    /// Changes which folder the source lists, or `None` for the whole library.
    pub(crate) fn set_folder(&mut self, folder: Option<ItemId>) {
        self.folder = folder;
        self.invalidate();
    }

    /// Drops the scoped folder's row index when the library's rows or folders change.
    pub(crate) fn invalidate(&mut self) {
        self.index.replace(None);
    }

    /// Whether the page badges its local playlists, see `Reach::marks_local`.
    pub(crate) fn marks_local(&self, cx: &App) -> bool {
        self.reach.marks_local(self.playlists(cx).mixed())
    }

    pub(crate) fn at(&self, row: usize, cx: &App) -> Option<Playlist> {
        self.playlist(row, cx).cloned()
    }

    /// The folder at `row`, when the row is one.
    pub(crate) fn folder_at(&self, row: usize, cx: &App) -> Option<Folder> {
        self.folder(row, cx).cloned()
    }

    /// The name a playlist shows in this list: its part below the folder path when built from
    /// playlist names, and its own name otherwise.
    pub(crate) fn title(&self, playlist: &Playlist, cx: &App) -> SharedString {
        match &self.folder {
            Some(folder) => SharedString::from(
                self.library
                    .read(cx)
                    .outline(Shelf::of(folder))
                    .playlist_title(playlist)
                    .to_owned(),
            ),
            None => SharedString::from(playlist.name.clone()),
        }
    }

    /// The direct playlists and child folders of the scoped folder in row order.
    fn scoped_index(&self, cx: &App) -> Option<Rc<ScopedIndex>> {
        let folder = self.folder.as_ref()?;
        if let Some(index) = self.index.borrow().as_ref() {
            return Some(index.clone());
        }
        let library = self.library.read(cx);
        let entries = library
            .outline(Shelf::of(folder))
            .folder(folder)
            .map(|folder| &folder.entries[..])
            .unwrap_or(&[]);
        let mut rows = Vec::with_capacity(entries.len());
        for entry in entries {
            if let Filed::Playlist(id) = entry {
                rows.push(ScopedRow::Playlist(id.clone()));
            }
        }
        for entry in entries {
            if let Filed::Folder(id) = entry {
                rows.push(ScopedRow::Folder(id.clone()));
            }
        }
        let index = Rc::new(ScopedIndex { rows });
        *self.index.borrow_mut() = Some(index.clone());
        Some(index)
    }

    /// The playlists listed, the streaming ones first for the whole library, or the direct
    /// playlists inside the scoped folder.
    fn playlists<'a>(&self, cx: &'a App) -> ListedPlaylists<'a> {
        let library = self.library.read(cx);
        match &self.folder {
            None => ListedPlaylists::Shelves(blend::joined(library, LibraryState::playlists)),
            Some(_) => ListedPlaylists::Folder(
                self.scoped_index(cx)
                    .map(|index| {
                        index
                            .rows
                            .iter()
                            .filter_map(|row| match row {
                                ScopedRow::Playlist(id) => library.playlist(id),
                                ScopedRow::Folder(_) => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            ),
        }
    }

    fn folder<'a>(&self, row: usize, cx: &'a App) -> Option<&'a Folder> {
        let library = self.library.read(cx);
        match &self.folder {
            None => {
                let streaming = library.outline(Shelf::Streaming).top();
                let listed = library.state(Shelf::Streaming).playlists().len()
                    + library.state(Shelf::Local).playlists().len();
                let index = row.checked_sub(listed)?;
                if let Some(id) = streaming.get(index) {
                    return library.outline(Shelf::of(id)).folder(id);
                }
                let local = library.outline(Shelf::Local).top();
                let id = local.get(index.checked_sub(streaming.len())?)?;
                library.outline(Shelf::of(id)).folder(id)
            }
            Some(folder) => match self.scoped_index(cx)?.rows.get(row)? {
                ScopedRow::Folder(id) => library.outline(Shelf::of(folder)).folder(id),
                ScopedRow::Playlist(_) => None,
            },
        }
    }

    fn playlist<'a>(&self, row: usize, cx: &'a App) -> Option<&'a Playlist> {
        let library = self.library.read(cx);
        match &self.folder {
            None => blend::joined(library, LibraryState::playlists).get(row),
            Some(_) => match self.scoped_index(cx)?.rows.get(row)? {
                ScopedRow::Playlist(id) => library.playlist(id),
                ScopedRow::Folder(_) => None,
            },
        }
    }

    /// Whether offline mode leaves `playlist` reachable on its shelf.
    fn available(&self, playlist: &Playlist, cx: &App) -> bool {
        !Network::downloads_only(Shelf::of(&playlist.id), cx) || downloaded(&playlist.id, cx)
    }

    /// Whether offline mode leaves at least one playlist below `folder` reachable.
    fn folder_available(&self, folder: &Folder, cx: &App) -> bool {
        let shelf = Shelf::of(&folder.id);
        if !Network::downloads_only(shelf, cx) {
            return true;
        }
        let library = self.library.read(cx);
        library
            .outline(shelf)
            .playlists_in(&folder.id)
            .into_iter()
            .filter_map(|id| library.playlist(id))
            .any(|playlist| downloaded(&playlist.id, cx))
    }

    /// Whether `playlist` stays on the page under the filters and the `query`.
    fn keeps(&self, playlist: &Playlist, query: &str, cx: &App) -> bool {
        let title = self.title(playlist, cx);
        (!self.owned || playlist.owned)
            && self.reach.keeps(&playlist.id)
            && self.tracks_span.is_none_or(|(low, high)| {
                let count = playlist.track_count as f32;
                playlist.track_count > 0 && count >= low - 0.5 && count <= high + 0.5
            })
            && self.available(playlist, cx)
            && (holds(&title, query) || holds(&playlist.owner, query))
    }

    /// A folder stays while a playlist inside it does, however deep, or while the query names
    /// the folder and either no filter is on or the filters keep something inside. A search then
    /// never hides a match behind a folder whose name it does not mention.
    fn keeps_folder(&self, folder: &Folder, query: &str, cx: &App) -> bool {
        let library = self.library.read(cx);
        let inside: Vec<&Playlist> = library
            .outline(Shelf::of(&folder.id))
            .playlists_in(&folder.id)
            .into_iter()
            .filter_map(|id| library.playlist(id))
            .collect();
        match holds(&folder.name, query) {
            true if !self.filtered(cx) => true,
            true => inside.iter().any(|playlist| self.keeps(playlist, "", cx)),
            false => inside
                .iter()
                .any(|playlist| self.keeps(playlist, query, cx)),
        }
    }

    /// A folder's row: its picture, its name and how many tracks all its playlists hold, and
    /// nothing in the columns only a playlist can answer.
    fn folder_cell(&self, cell: Cell<PlaylistField>, folder: &Folder, cx: &App) -> AnyElement {
        let theme = *cx.theme();
        match cell.field {
            PlaylistField::Cover => {
                let cover = self.library.read(cx).folder_cover(&folder.id);
                ArtworkCell::new(&cell, cover)
                    .fallback(PinKind::Folder.icon())
                    .into_any_element()
            }
            PlaylistField::Name => TextCell::new(&cell, folder.name.clone())
                .text_color(theme.foreground)
                .into_any_element(),
            PlaylistField::TrackCount => {
                let tracks = self.library.read(cx).folder_tracks(&folder.id);
                TextCell::new(&cell, format!("{tracks}"))
                    .text_color(theme.muted_foreground)
                    .into_any_element()
            }
            PlaylistField::Index | PlaylistField::Owner | PlaylistField::Modified => {
                cell.frame().into_any_element()
            }
        }
    }

    /// Every track count the playlists in the scope have, in order and without repeats. A scoped
    /// folder counts all playlists below it, however deep. A playlist that reports no tracks is
    /// left out, since most providers report zero when they do not know.
    fn counts(&self, cx: &App) -> Vec<f32> {
        let library = self.library.read(cx);
        match &self.folder {
            Some(folder) => stops(
                library
                    .outline(Shelf::of(folder))
                    .playlists_in(folder)
                    .into_iter()
                    .filter_map(|id| library.playlist(id))
                    .map(|playlist| playlist.track_count as f32),
            ),
            None => stops(
                blend::joined(library, LibraryState::playlists)
                    .iter()
                    .map(|playlist| playlist.track_count as f32),
            ),
        }
    }

    /// Whether offline mode keeps every playlist to its downloads, which holds only while there
    /// are no local ones.
    fn downloads_only(&self, cx: &App) -> bool {
        Network::downloads_only(Shelf::Streaming, cx)
            && self
                .library
                .read(cx)
                .state(Shelf::Local)
                .playlists()
                .is_empty()
    }
}

impl TableSource for PlaylistSource {
    type Field = PlaylistField;

    fn columns(&self) -> &'static [ColumnSpec<PlaylistField>] {
        COLUMNS
    }

    fn rows(&self, cx: &App) -> usize {
        match &self.folder {
            None => {
                let library = self.library.read(cx);
                library.state(Shelf::Streaming).playlists().len()
                    + library.state(Shelf::Local).playlists().len()
                    + library.outline(Shelf::Streaming).top().len()
                    + library.outline(Shelf::Local).top().len()
            }
            Some(_) => self.scoped_index(cx).map_or(0, |index| index.rows.len()),
        }
    }

    /// A playlist inside a folder is listed on that folder's page instead. Offline mode also
    /// keeps a shelf to its downloads without waiting for an explicit filter or search.
    fn listed(&self, row: usize, cx: &App) -> bool {
        if let Some(folder) = self.folder(row, cx) {
            return self.folder_available(folder, cx);
        }
        let Some(playlist) = self.playlist(row, cx) else {
            return false;
        };
        if self.folder.is_none()
            && self
                .library
                .read(cx)
                .outline(Shelf::of(&playlist.id))
                .is_filed(&playlist.id)
        {
            return false;
        }
        self.available(playlist, cx)
    }

    fn leads(&self, row: usize, cx: &App) -> bool {
        self.folder(row, cx).is_some()
    }

    fn numbered(&self, row: usize, cx: &App) -> bool {
        self.folder(row, cx).is_none()
    }

    fn matches(&self, row: usize, query: &str, cx: &App) -> bool {
        if let Some(folder) = self.folder(row, cx) {
            return self.keeps_folder(folder, query, cx);
        }
        self.playlist(row, cx)
            .is_some_and(|playlist| self.keeps(playlist, query, cx))
    }

    /// Orders folders among themselves by name or by the tracks their playlists hold. The table
    /// puts folders ahead of the playlists through `leads`; other fields leave their order alone.
    fn sort(&self, field: PlaylistField, direction: Sort, rows: &mut [usize], cx: &App) {
        let listed = self.playlists(cx).len();
        rows.sort_by_key(|&row| row >= listed);
        let (playlists, folders) = rows.split_at_mut(rows.partition_point(|&row| row < listed));
        let items = self.playlists(cx);
        match field {
            PlaylistField::Name => {
                let folder_name =
                    |row: &usize| self.folder(*row, cx).map(|folder| folder.name.as_str());
                sort_folded_by(folders, direction, folder_name);
                let titles: Vec<SharedString> = items
                    .iter()
                    .map(|playlist| self.title(playlist, cx))
                    .collect();
                sort_folded_by(playlists, direction, |row| {
                    titles.get(*row).map(|title| title.as_str())
                });
            }
            PlaylistField::Owner => sort_folded_by(playlists, direction, |row| {
                items.get(*row).map(|playlist| playlist.owner.as_str())
            }),
            PlaylistField::TrackCount => {
                let tracks = |row: &usize| {
                    self.folder(*row, cx)
                        .map_or(0, |folder| self.library.read(cx).folder_tracks(&folder.id))
                };
                match direction {
                    Sort::Ascending => folders.sort_by_cached_key(tracks),
                    Sort::Descending => {
                        folders.sort_by_cached_key(|row| std::cmp::Reverse(tracks(row)))
                    }
                }
                let counts: Vec<u32> = items.iter().map(|playlist| playlist.track_count).collect();
                match direction {
                    Sort::Ascending => {
                        playlists.sort_by_key(|row| counts.get(*row).copied());
                    }
                    Sort::Descending => {
                        playlists.sort_by_key(|row| std::cmp::Reverse(counts.get(*row).copied()));
                    }
                }
            }
            PlaylistField::Modified => {
                let stamps: Vec<Option<i64>> =
                    items.iter().map(|playlist| playlist.modified_at).collect();
                match direction {
                    Sort::Ascending => {
                        playlists.sort_by_key(|row| stamps.get(*row).copied());
                    }
                    Sort::Descending => {
                        playlists.sort_by_key(|row| std::cmp::Reverse(stamps.get(*row).copied()));
                    }
                }
            }
            PlaylistField::Index | PlaylistField::Cover => {}
        }
    }

    fn filter_axes(&self, cx: &App) -> Vec<Filter> {
        let mut axes = Vec::new();
        let counts = self.counts(cx);
        if let (Some(first), Some(last)) = (counts.first(), counts.last()) {
            let bounds = (*first, *last);
            let value = self.tracks_span.unwrap_or(bounds);
            axes.push(Filter::Range(
                RangeAxis {
                    key: "filter-tracks",
                    label: t!("filter-tracks"),
                    bounds,
                    value,
                    unit: Unit::Plain,
                    values: Some(counts),
                }
                .clamped(),
            ));
        }
        axes.push(Filter::Flag(FlagAxis {
            key: "filter-owned",
            label: t!("filter-owned"),
            on: self.owned,
        }));
        // Offline mode already keeps the shelf to its downloads, so the filter would do nothing.
        let offered = self.downloaded || !Sonora::global(cx).downloads.read(cx).is_empty();
        if offered && !self.downloads_only(cx) {
            axes.push(Filter::Flag(FlagAxis {
                key: "filter-downloaded",
                label: t!("filter-downloaded"),
                on: self.downloaded,
            }));
        }
        axes.extend(self.reach.axes(self.playlists(cx).mixed()));
        axes
    }

    fn filter(&mut self, change: FilterChange, _cx: &App) -> bool {
        if self.reach.filter(&change) {
            return true;
        }
        match change {
            FilterChange::Range("filter-tracks", value) => {
                self.tracks_span = Some(value);
                true
            }
            FilterChange::Flag("filter-owned", value) => {
                self.owned = value;
                true
            }
            FilterChange::Flag("filter-downloaded", value) => {
                self.downloaded = value;
                true
            }
            FilterChange::Reset => {
                self.owned = false;
                self.tracks_span = None;
                self.downloaded = false;
                self.reach = Reach::default();
                true
            }
            _ => false,
        }
    }

    fn filtered(&self, _cx: &App) -> bool {
        self.owned || self.tracks_span.is_some() || self.downloaded || self.reach.active()
    }

    fn playing(&self, row: usize, cx: &App) -> bool {
        self.playlist(row, cx).is_some_and(|playlist| {
            let origin = Origin::playlist(playlist.id.clone());
            self.playback.read(cx).playing_from(&origin, cx).is_some()
        })
    }

    fn is_loading(&self, cx: &App) -> bool {
        match &self.folder {
            Some(folder) => self.library.read(cx).outlining(Shelf::of(folder), cx),
            None => blend::waiting(self.library.read(cx), LibraryPart::Playlists, cx),
        }
    }

    fn pin(&self, row: usize, cx: &App) -> Option<Pin> {
        match self.folder(row, cx) {
            Some(folder) => Some(folder_pin(folder, cx)),
            None => self.playlist(row, cx)?.pin(),
        }
    }

    fn picking(&self) -> bool {
        true
    }

    fn context_menu(&self, rows: &[usize], _visible: &[PlaylistField], cx: &App) -> Option<Menu> {
        let row = *rows.first()?;
        let item = match self.folder(row, cx) {
            Some(folder) => Item::Folder(folder_pin(folder, cx)),
            None => Item::Playlist(self.at(row, cx)?),
        };
        Some(item.menu(&self.menu, self.playback.clone(), false, cx))
    }

    fn context_menu_will_open(&self, _rows: &[usize], cx: &App) {
        self.menu.reset(cx);
    }

    fn cell(&self, cell: Cell<PlaylistField>, cx: &mut App) -> AnyElement {
        let theme = *cx.theme();
        let muted = theme.muted_foreground;

        if let Some(folder) = self.folder(cell.row, cx) {
            return self.folder_cell(cell, folder, cx);
        }
        let Some(playlist) = self.playlist(cell.row, cx) else {
            return cell.frame().into_any_element();
        };
        let title = self.title(playlist, cx);

        if cell.field == PlaylistField::Index {
            return IndexCell::new(&cell)
                .origin(
                    Origin::playlist(playlist.id.clone()).named(playlist.name.clone()),
                    &self.playback,
                    cx,
                )
                .into_any_element();
        }

        match cell.field {
            PlaylistField::Cover => {
                ArtworkCell::new(&cell, playlist.cover.clone()).into_any_element()
            }
            PlaylistField::Name => TextCell::new(&cell, title)
                .text_color(theme.foreground)
                .local(self.marks_local(cx) && Shelf::of(&playlist.id).local())
                .into_any_element(),
            PlaylistField::Owner => match playlist.owner_id.is_empty() {
                true => TextCell::new(&cell, playlist.owner.clone())
                    .text_color(muted)
                    .into_any_element(),
                false => LinkCell::new(
                    &cell,
                    "playlist-owner",
                    playlist.owner.clone(),
                    cells::account(playlist.owner_id.clone(), Shelf::of(&playlist.id), cx),
                )
                .text_color(muted)
                .into_any_element(),
            },
            PlaylistField::TrackCount => match playlist.track_count == 0 && !playlist.owned {
                true => cell.frame().into_any_element(),
                false => TextCell::new(&cell, format!("{}", playlist.track_count))
                    .text_color(muted)
                    .into_any_element(),
            },
            PlaylistField::Modified => TextCell::new(&cell, format::stamp(playlist.modified_at))
                .text_color(muted)
                .into_any_element(),
            PlaylistField::Index => cell.frame().into_any_element(),
        }
    }
}

/// The playlists a [`PlaylistSource`] lists, read across both shelves or directly from a folder.
enum ListedPlaylists<'a> {
    Shelves(Joined<'a, Playlist>),
    Folder(Vec<&'a Playlist>),
}

impl<'a> ListedPlaylists<'a> {
    fn len(&self) -> usize {
        match self {
            Self::Shelves(playlists) => playlists.len(),
            Self::Folder(playlists) => playlists.len(),
        }
    }

    fn get(&self, row: usize) -> Option<&'a Playlist> {
        match self {
            Self::Shelves(playlists) => playlists.get(row),
            Self::Folder(playlists) => playlists.get(row).copied(),
        }
    }

    fn mixed(&self) -> bool {
        match self {
            Self::Shelves(playlists) => playlists.mixed(),
            Self::Folder(_) => false,
        }
    }

    fn iter(&self) -> impl Iterator<Item = &'a Playlist> + '_ {
        (0..self.len()).filter_map(|row| self.get(row))
    }
}

/// Whether a playlist was downloaded whole, or is on its way.
fn downloaded(id: &ItemId, cx: &App) -> bool {
    Sonora::global(cx)
        .downloads
        .read(cx)
        .set(Collection::Playlist, id)
        .is_some()
}
