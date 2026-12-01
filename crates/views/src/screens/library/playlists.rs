use std::cmp::Ordering;
use std::cell::{Cell as StdCell, RefCell};
use std::rc::Rc;
use ui::{ActiveTheme as _, Filter, FilterChange, FlagAxis, RangeAxis, Unit};

use gpui::{AnyElement, App, Entity, TextAlign};
use i18n::t;
use music::Playlist;
use router::Destination;
use state::{
    Collection, Library, LibraryPart, LibraryState, Network, Origin, Playback, Shelf, SessionState, Sonora,
};
use ui::rank::{ESSENTIAL, HANDY, NICE, SPARE};
use ui::{Cell, ColumnSpec, Menu, Pin, TableSource, Width};

use crate::shared::blend::{self, Reach};
use crate::shared::cells::{self, DATE, NUMBER, TRAILING};
use crate::shared::menus::playlist_menu;
use crate::shared::pins::Pinned as _;
use crate::shared::text::{folded, holds};

use super::albums::stops;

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
    /// The span of track counts the Tracks filter keeps, or every playlist while it is unset.
    tracks_span: Option<(f32, f32)>,
    /// Keep only playlists that were downloaded whole.
    downloaded: bool,
    /// The shelf the Local only or Streaming only filter keeps the playlists to.
    reach: Reach,
    cache: Rc<RefCell<Option<Rc<Vec<Playlist>>>>>,
    local_mark: Rc<StdCell<Option<bool>>>,
}

impl PlaylistSource {
    pub(super) fn shelved(library: Entity<Library>, playback: Entity<Playback>, cache: Rc<RefCell<Option<Rc<Vec<Playlist>>>>>, local_mark: Rc<StdCell<Option<bool>>>) -> Self {
        Self {
            library,
            playback,
            owned: false,
            tracks_span: None,
            downloaded: false,
            reach: Reach::default(),
            cache,
            local_mark,
        }
    }

    /// Whether the page badges its local playlists, see `Reach::marks_local`.
    pub(super) fn marks_local(&self, cx: &App) -> bool {
        if let Some(value) = self.local_mark.get() { return value; }
        let value = self.reach.marks_local(blend::joined(self.library.read(cx), LibraryState::playlists).mixed());
        self.local_mark.set(Some(value));
        value
    }

    fn index_cell(&self, cell: &Cell<PlaylistField>, playlist: &Playlist, cx: &App) -> AnyElement {
        if Self::is_mixed(playlist) {
            let id = playlist.id.clone();
            let origin = Origin::playlist(id.clone()).named(playlist.name.clone());
            let playing = self.playback.read(cx).playing_from(&origin, cx);
            let library = self.library.clone();
            let held_origin = origin.clone();
            let press = cells::toggle(&self.playback, playing, move |playback, cx| {
                let tracks = library.read(cx).mixed_playlist_entries(&id)
                    .unwrap_or_default().into_iter().map(|entry| entry.track).collect::<Vec<_>>();
                if !tracks.is_empty() {
                    playback.start_any(tracks, Some(held_origin.clone()), cx);
                }
            });
            return cells::index(cell, playing, true, None, None, press, cx);
        }
        let origin = Origin::playlist(playlist.id.clone()).named(playlist.name.clone());
        let playing = self.playback.read(cx).playing_from(&origin, cx);
        let press = cells::toggle(&self.playback, playing, move |playback, cx| {
            playback.play_origin(origin.clone(), cx)
        });
        cells::index(cell, playing, true, None, None, press, cx)
    }

    pub(super) fn at(&self, row: usize, cx: &App) -> Option<Playlist> {
        self.playlists(cx).get(row).cloned()
    }

    /// The playlists of both shelves, the streaming ones first.
    fn playlists(&self, cx: &App) -> Rc<Vec<Playlist>> {
        if let Some(cached) = self.cache.borrow().as_ref() {
            return cached.clone();
        }
        let library = self.library.read(cx);
        let mut playlists = blend::joined(library, LibraryState::playlists).to_vec();
        let counts = library.mixed_playlist_track_counts().unwrap_or_default();
        for mixed in library.mixed_playlists().unwrap_or_default() {
            playlists.push(Playlist {
                id: mixed.id.clone(),
                name: mixed.name,
                owner: match Sonora::global(cx).session.read(cx).state() { SessionState::SignedIn(profile) => profile.display_name.clone(), _ => "Mixed playlist".to_owned() },
                owner_id: match Sonora::global(cx).session.read(cx).state() { SessionState::SignedIn(profile) => profile.id.clone(), _ => String::new() },
                owned: true,
                collaborative: false,
                blend: false,
                public: false,
                cover: mixed.cover,
                track_count: counts.get(&mixed.id).copied().unwrap_or_default() as u32,
                modified_at: Some(mixed.modified_at),
                read_only: false,
                revision: None,
            });
        }
        let playlists = Rc::new(playlists);
        *self.cache.borrow_mut() = Some(playlists.clone());
        playlists
    }


    fn is_mixed(playlist: &Playlist) -> bool {
        playlist.id.starts_with("sonora-mixed-")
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
        self.playlists(cx).len()
    }

    fn matches(&self, row: usize, query: &str, cx: &App) -> bool {
        self.playlists(cx).get(row).is_some_and(|playlist| {
            (!self.owned || playlist.owned)
                && (Self::is_mixed(playlist) || self.reach.keeps(&playlist.id))
                && self.tracks_span.is_none_or(|(low, high)| {
                    let count = playlist.track_count as f32;
                    playlist.track_count > 0 && count >= low - 0.5 && count <= high + 0.5
                })
                && (Self::is_mixed(playlist) || (!(self.downloaded || Network::downloads_only(Shelf::of(&playlist.id), cx))
                    || downloaded(&playlist.id, cx)))
                && (holds(&playlist.name, query) || holds(&playlist.owner, query))
        })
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
        axes.extend(self.reach.axes(blend::joined(self.library.read(cx), LibraryState::playlists).mixed()));
        axes
    }

    fn filter(&mut self, change: FilterChange, _cx: &App) -> bool {
        if self.reach.filter(&change) {
            self.local_mark.set(None);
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
                self.local_mark.set(None);
                true
            }
            _ => false,
        }
    }

    fn filtered(&self, _cx: &App) -> bool {
        self.owned || self.tracks_span.is_some() || self.downloaded || self.reach.active()
    }

    fn playing(&self, row: usize, cx: &App) -> bool {
        self.playlists(cx).get(row).is_some_and(|playlist| {
            let origin = Origin::playlist(playlist.id.clone());
            self.playback.read(cx).playing_from(&origin, cx).is_some()
        })
    }

    fn is_loading(&self, cx: &App) -> bool {
        blend::waiting(self.library.read(cx), LibraryPart::Playlists, cx)
    }

    fn pin(&self, row: usize, cx: &App) -> Option<Pin> {
        self.playlists(cx).get(row)?.pin()
    }

    fn picking(&self) -> bool {
        true
    }

    fn context_menu(&self, rows: &[usize], _visible: &[PlaylistField], cx: &App) -> Option<Menu> {
        let playlist = self.at(*rows.first()?, cx)?;
        Some(playlist_menu(playlist, self.playback.clone(), cx))
    }

    fn cell(&self, cell: Cell<PlaylistField>, cx: &mut App) -> AnyElement {
        let theme = *cx.theme();
        let muted = theme.muted_foreground;

        let playlists = self.playlists(cx);
        let Some(playlist) = playlists.get(cell.row) else {
            return cells::blank(&cell);
        };

        if cell.field == PlaylistField::Index {
            return self.index_cell(&cell, playlist, cx);
        }

        match cell.field {
            PlaylistField::Cover => cells::artwork(&cell, playlist.cover.clone()),
            PlaylistField::Name => cells::name(
                &cell,
                playlist.name.clone(),
                theme.foreground,
                self.marks_local(cx) && Shelf::of(&playlist.id).local(),
            ),
            PlaylistField::Owner => match playlist.owner_id.is_empty() {
                true => cells::dim(&cell, playlist.owner.clone(), muted),
                false => cells::link(
                    &cell,
                    "playlist-owner",
                    playlist.owner.clone(),
                    muted,
                    Destination::User(playlist.owner_id.clone().into()),
                    None,
                ),
            },
            PlaylistField::TrackCount => match playlist.track_count == 0 && !playlist.owned {
                true => cells::blank(&cell),
                false => cells::dim(&cell, format!("{}", playlist.track_count), muted),
            },
            PlaylistField::Modified => cells::dim(&cell, cells::stamp(playlist.modified_at), muted),
            PlaylistField::Index => cells::blank(&cell),
        }
    }

    fn compare(&self, field: PlaylistField, a: usize, b: usize, cx: &App) -> Ordering {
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
}

/// Whether a playlist was downloaded whole, or is on its way.
fn downloaded(id: &str, cx: &App) -> bool {
    Sonora::global(cx)
        .downloads
        .read(cx)
        .set(Collection::Playlist, id)
        .is_some()
}
