use std::cmp::Ordering;
use ui::{ActiveTheme as _, Filter, FilterChange, FlagAxis, Offer, RangeAxis, Unit};

use gpui::prelude::*;
use gpui::{AnyElement, App, Entity, TextAlign};
use i18n::t;
use logic::tables::within;
use music::ItemId;
use music::Playlist;
use state::{
    Collection, Folder, Library, LibraryPart, LibraryState, Network, Origin, Playback, Shelf,
    Sonora,
};
use ui::rank::{ESSENTIAL, HANDY, NICE, SPARE};
use ui::{Cell, ColumnSpec, Menu, Pin, PinKind, Sort, TableSource, Width};

use crate::shared::account::account_page;
use crate::shared::blend::{self, Joined, Reach};
use crate::shared::cards::{folder_pin, holding};
use crate::shared::cells::{ArtworkCell, DATE, IndexCell, LinkCell, NUMBER, TRAILING, TextCell};
use crate::shared::format;
use crate::shared::menus::{Item, ItemMenu};
use crate::shared::pins::Pinned as _;
use crate::shared::text::{folded, holds};

use super::albums::stops;
use super::{sort_folded, sort_folded_by};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PlaylistField {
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

pub(super) const COLUMNS: &[ColumnSpec<PlaylistField>] =
    &[INDEX, COVER, NAME, OWNER, MODIFIED, TRACK_COUNT];

pub(super) struct PlaylistSource {
    library: Entity<Library>,
    playback: Entity<Playback>,
    owned: bool,
    /// Keep only the playlists the provider fills from rules.
    smart: bool,
    /// The span of track counts the Tracks filter keeps, or every playlist while it is unset.
    tracks_span: Option<(f32, f32)>,
    /// Keep only playlists that were downloaded whole.
    downloaded: bool,
    /// The shelf the Local only or Streaming only filter keeps the playlists to.
    reach: Reach,
    /// The state of the row menu's Move to folder submenu.
    menu: ItemMenu,
}

impl PlaylistSource {
    pub(super) fn shelved(
        library: Entity<Library>,
        playback: Entity<Playback>,
        menu: ItemMenu,
    ) -> Self {
        Self {
            library,
            playback,
            menu,
            owned: false,
            smart: false,
            tracks_span: None,
            downloaded: false,
            reach: Reach::default(),
        }
    }

    /// Whether the page badges its local playlists, see `Reach::marks_local`.
    pub(super) fn marks_local(&self, cx: &App) -> bool {
        self.reach.marks_local(self.playlists(cx).mixed())
    }

    pub(super) fn at(&self, row: usize, cx: &App) -> Option<Playlist> {
        self.playlist(row, cx).cloned()
    }

    /// The folder at `row`, when the row is one.
    pub(super) fn folder_at(&self, row: usize, cx: &App) -> Option<Folder> {
        self.folder(row, cx).cloned()
    }

    /// The playlists of both shelves, the streaming ones first.
    fn playlists<'a>(&self, cx: &'a App) -> Joined<'a, Playlist> {
        blend::joined(self.library.read(cx), LibraryState::playlists)
    }

    /// The top-level folders of both shelves, the streaming ones first. They take the rows after
    /// the playlists, so a playlist keeps its row, and a selection with it, when folders arrive.
    fn tops<'a>(&self, cx: &'a App) -> Joined<'a, ItemId> {
        let library = self.library.read(cx);
        Joined::new(
            library.outline(Shelf::Streaming).top(),
            library.outline(Shelf::Local).top(),
        )
    }

    fn folder<'a>(&self, row: usize, cx: &'a App) -> Option<&'a Folder> {
        let id = self
            .tops(cx)
            .get(row.checked_sub(self.playlists(cx).len())?)?;
        self.library.read(cx).outline(Shelf::of(id)).folder(id)
    }

    fn playlist<'a>(&self, row: usize, cx: &'a App) -> Option<&'a Playlist> {
        self.playlists(cx).get(row)
    }

    /// Whether `playlist` stays on the page under the filters and the `query`.
    fn keeps(&self, playlist: &Playlist, query: &str, cx: &App) -> bool {
        (!self.owned || playlist.owned)
            && (!self.smart || playlist.smart)
            && self.reach.keeps(&playlist.id)
            && self.tracks_span.is_none_or(|span| {
                playlist.track_count > 0 && within(playlist.track_count as f32, span)
            })
            && (!(self.downloaded || Network::downloads_only(Shelf::of(&playlist.id), cx))
                || downloaded(&playlist.id, cx))
            && (holds(&playlist.name, query) || holds(&playlist.owner, query))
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

    /// Orders two playlists, by their index among both shelves' playlists, on a column that
    /// is not text.
    fn compare_playlists(&self, field: PlaylistField, a: usize, b: usize, cx: &App) -> Ordering {
        let playlists = self.playlists(cx);
        let text = |index: usize, pick: fn(&Playlist) -> &str| {
            playlists.get(index).map(pick).unwrap_or_default()
        };

        match field {
            PlaylistField::Name => folded(
                text(a, |playlist| &playlist.name),
                text(b, |playlist| &playlist.name),
            ),
            PlaylistField::Owner => folded(
                text(a, |playlist| &playlist.owner),
                text(b, |playlist| &playlist.owner),
            ),
            PlaylistField::TrackCount => playlists
                .get(a)
                .map(|playlist| playlist.track_count)
                .cmp(&playlists.get(b).map(|playlist| playlist.track_count)),
            PlaylistField::Modified => playlists
                .get(a)
                .map(|playlist| playlist.modified_at)
                .cmp(&playlists.get(b).map(|playlist| playlist.modified_at)),
            PlaylistField::Index | PlaylistField::Cover => a.cmp(&b),
        }
    }

    /// A folder's row: its picture, its name and what it holds, and nothing in the columns
    /// only a playlist can answer.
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
            PlaylistField::Owner => TextCell::new(&cell, holding(folder))
                .text_color(theme.muted_foreground)
                .into_any_element(),
            PlaylistField::Index | PlaylistField::TrackCount | PlaylistField::Modified => {
                cell.frame().into_any_element()
            }
        }
    }

    /// Every track count the playlists have, in order and without repeats. A playlist that
    /// reports no tracks is left out, since most providers report zero when they do not know.
    fn counts(&self, cx: &App) -> Vec<f32> {
        stops(
            self.playlists(cx)
                .iter()
                .map(|playlist| playlist.track_count as f32),
        )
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
        self.tops(cx).len() + self.playlists(cx).len()
    }

    /// A playlist inside a folder is listed on that folder's page instead.
    fn listed(&self, row: usize, cx: &App) -> bool {
        self.playlist(row, cx).is_none_or(|playlist| {
            !self
                .library
                .read(cx)
                .outline(Shelf::of(&playlist.id))
                .is_filed(&playlist.id)
        })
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

    /// Only a name sort orders the folders among themselves, since they have no owner, count or
    /// date of their own. The table puts them ahead of the playlists through `leads`.
    fn sort(&self, field: PlaylistField, direction: Sort, rows: &mut [usize], cx: &App) {
        let listed = self.playlists(cx).len();
        rows.sort_by_key(|&row| row >= listed);
        let (playlists, folders) = rows.split_at_mut(rows.partition_point(|&row| row < listed));
        if field == PlaylistField::Name {
            let name = |row: &usize| self.folder(*row, cx).map(|folder| folder.name.as_str());
            sort_folded_by(folders, direction, name);
        }
        match field {
            PlaylistField::Name => {
                sort_folded(playlists, direction, self.playlists(cx), |p| &p.name)
            }
            PlaylistField::Owner => {
                sort_folded(playlists, direction, self.playlists(cx), |p| &p.owner)
            }
            _ => match direction {
                Sort::Ascending => {
                    playlists.sort_by(|&a, &b| self.compare_playlists(field, a, b, cx))
                }
                Sort::Descending => {
                    playlists.sort_by(|&a, &b| self.compare_playlists(field, b, a, cx))
                }
            },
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
            offer: Offer::Active,
        }));
        if self.smart || self.playlists(cx).iter().any(|playlist| playlist.smart) {
            axes.push(Filter::Flag(FlagAxis {
                key: "filter-smart",
                label: t!("filter-smart"),
                on: self.smart,
                offer: Offer::Active,
            }));
        }
        // Offline mode already keeps the shelf to its downloads, so the filter would do nothing.
        let offered = self.downloaded || !Sonora::global(cx).downloads.read(cx).is_empty();
        if offered && !self.downloads_only(cx) {
            axes.push(Filter::Flag(FlagAxis {
                key: "filter-downloaded",
                label: t!("filter-downloaded"),
                on: self.downloaded,
                offer: Offer::Active,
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
            FilterChange::Flag("filter-smart", value) => {
                self.smart = value;
                true
            }
            FilterChange::Flag("filter-downloaded", value) => {
                self.downloaded = value;
                true
            }
            FilterChange::Reset => {
                self.owned = false;
                self.smart = false;
                self.tracks_span = None;
                self.downloaded = false;
                self.reach = Reach::default();
                true
            }
            _ => false,
        }
    }

    fn filtered(&self, _cx: &App) -> bool {
        self.owned
            || self.smart
            || self.tracks_span.is_some()
            || self.downloaded
            || self.reach.active()
    }

    fn playing(&self, row: usize, cx: &App) -> bool {
        self.playlist(row, cx).is_some_and(|playlist| {
            let origin = Origin::playlist(playlist.id.clone());
            self.playback.read(cx).playing_from(&origin, cx).is_some()
        })
    }

    fn is_loading(&self, cx: &App) -> bool {
        blend::waiting(self.library.read(cx), LibraryPart::Playlists, cx)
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
            PlaylistField::Name => TextCell::new(&cell, playlist.name.clone())
                .text_color(theme.foreground)
                .local(self.marks_local(cx) && Shelf::of(&playlist.id).local())
                .into_any_element(),
            PlaylistField::Owner => LinkCell::new(
                &cell,
                "playlist-owner",
                playlist.owner.clone(),
                account_page(&playlist.owner_id, Shelf::of(&playlist.id), cx),
            )
            .text_color(muted)
            .into_any_element(),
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

/// Whether a playlist was downloaded whole, or is on its way.
fn downloaded(id: &ItemId, cx: &App) -> bool {
    Sonora::global(cx)
        .downloads
        .read(cx)
        .set(Collection::Playlist, id)
        .is_some()
}
