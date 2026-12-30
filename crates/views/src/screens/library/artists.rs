use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::hash::{BuildHasher as _, RandomState};
use ui::{ActiveTheme as _, Filter, FilterChange, FlagAxis, Offer};

use gpui::prelude::*;
use gpui::{AnyElement, App, Entity, SharedString};
use i18n::t;
use logic::tables::initial;
use music::ItemId;
use music::SavedArtist;
use state::{Library, LibraryPart, LibraryState, Network, Origin, Playback, Shelf, Sonora};
use ui::rank::{ESSENTIAL, HANDY};
use ui::{Cell, ColumnSpec, Menu, Pin, Sort, SubmenuState, TableSource, Width};

use crate::shared::blend::{self, Joined, Reach};
use crate::shared::cells::{ArtworkCell, DATE, IndexCell, NUMBER, TextCell};
use crate::shared::format;
use crate::shared::menus::artist_menu;
use crate::shared::pins::Pinned as _;
use crate::shared::text::{folded, holds};

use super::sort_folded;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ArtistField {
    Index,
    Cover,
    Name,
    AddedAt,
    LikedAt,
    Random,
}

const COLUMN: ColumnSpec<ArtistField> = ColumnSpec::filling(ArtistField::Index);

const INDEX: ColumnSpec<ArtistField> = ColumnSpec::numbering(ArtistField::Index, NUMBER);

const COVER: ColumnSpec<ArtistField> = ColumnSpec::artwork(ArtistField::Cover);

const NAME: ColumnSpec<ArtistField> = ColumnSpec {
    field: ArtistField::Name,
    key: "name",
    header: "column-name",
    rank: ESSENTIAL,
    ..COLUMN
};

const ADDED_AT: ColumnSpec<ArtistField> = ColumnSpec {
    field: ArtistField::AddedAt,
    key: "added-at",
    header: "column-date-added",
    width: Width::Fixed(DATE),
    rank: HANDY,
    first: Sort::Descending,
    ..COLUMN
};

/// The day a favorite was made, for a shelf that lists its whole catalog and so dates each row by
/// when it joined. It stays off until the listener turns it on, and sorts from the sort menu.
const LIKED_AT: ColumnSpec<ArtistField> = ColumnSpec {
    field: ArtistField::LikedAt,
    key: "liked-at",
    header: "column-date-liked",
    optional: true,
    ..ADDED_AT
};

/// A shuffled order. It has no cells to draw, so it stays out of the column menu and is offered
/// in the Sort menu alone, see `ArtistSource::sorts_by`.
const RANDOM: ColumnSpec<ArtistField> = ColumnSpec {
    field: ArtistField::Random,
    key: "random",
    header: "column-random",
    optional: true,
    ..COLUMN
};

pub(super) const COLUMNS: &[ColumnSpec<ArtistField>] =
    &[INDEX, COVER, NAME, ADDED_AT, LIKED_AT, RANDOM];

pub(super) struct ArtistSource {
    library: Entity<Library>,
    playback: Entity<Playback>,
    starred: bool,
    /// The shelf the Local only or Streaming only filter keeps the artists to.
    reach: Reach,
    heard: RefCell<Option<Heard>>,
    /// Keys the Random sort, so the shuffle holds still until the page is opened again or
    /// refreshed.
    seed: RandomState,
    /// The Copy link submenu of an artist's menu.
    links: SubmenuState,
}

/// The artists there is downloaded music of, worked out again only when the library's songs or the
/// downloads change in number.
struct Heard {
    stamp: (usize, usize),
    artists: HashSet<ItemId>,
}

impl ArtistSource {
    pub(super) fn shelved(library: Entity<Library>, playback: Entity<Playback>) -> Self {
        Self {
            library,
            playback,
            starred: false,
            reach: Reach::default(),
            heard: RefCell::new(None),
            seed: RandomState::new(),
            links: SubmenuState::default(),
        }
    }

    /// Deals the Random sort a new order, which the next rebuild of the table puts on screen.
    pub(super) fn reshuffle(&mut self) {
        self.seed = RandomState::new();
    }

    /// Whether the page badges its local artists, see `Reach::marks_local`.
    pub(super) fn marks_local(&self, cx: &App) -> bool {
        self.reach.marks_local(self.artists(cx).mixed())
    }

    pub(super) fn at(&self, row: usize, cx: &App) -> Option<SavedArtist> {
        self.artists(cx).get(row).cloned()
    }

    /// The artists of both shelves, the streaming ones first.
    fn artists<'a>(&self, cx: &'a App) -> Joined<'a, SavedArtist> {
        blend::joined(self.library.read(cx), LibraryState::artists)
    }

    /// Whether there is downloaded music of an artist, on a downloaded album or playlist or in
    /// a downloaded song of the streaming shelf. This is what offline mode keeps its artists to.
    fn downloaded(&self, id: &ItemId, cx: &App) -> bool {
        let tracks = self.library.read(cx).state(Shelf::Streaming).tracks();
        let downloads = Sonora::global(cx).downloads.read(cx);
        let stamp = (tracks.len(), downloads.len());
        let mut heard = self.heard.borrow_mut();
        if heard.as_ref().is_none_or(|heard| heard.stamp != stamp) {
            let kept = tracks
                .iter()
                .filter(|track| track.provider_id().is_some_and(|id| downloads.has(id)))
                .flat_map(|track| track.artist_refs.iter())
                .filter_map(|artist| artist.id.as_ref());
            let artists = downloads.credited().chain(kept).cloned().collect();
            *heard = Some(Heard { stamp, artists });
        }
        heard
            .as_ref()
            .is_some_and(|heard| heard.artists.contains(id))
    }

    /// Whether a shelf with artists listed lists more than the favorites, so a favorites filter
    /// has something to do.
    fn catalog(&self, cx: &App) -> bool {
        let library = self.library.read(cx);
        [Shelf::Streaming, Shelf::Local].into_iter().any(|shelf| {
            library.shape(shelf).is_catalog() && !library.state(shelf).artists().is_empty()
        })
    }

    /// Whether every filter but Favorites only keeps the artist.
    fn kept(&self, artist: &SavedArtist, cx: &App) -> bool {
        self.reach.keeps(&artist.id)
            && (!Network::downloads_only(Shelf::of(&artist.id), cx)
                || self.downloaded(&artist.id, cx))
    }

    /// How the menu lists Favorites only, which drops the artists that are no favorites.
    fn favorites_offer(&self, cx: &App) -> Offer {
        if self.starred {
            return Offer::Active;
        }
        let library = self.library.read(cx);
        let artists = self.artists(cx);
        let unstarred = artists
            .iter()
            .filter(|artist| !library.saved_artist(&artist.id));
        Offer::over(unstarred, |artist| self.kept(artist, cx))
    }

    /// The day the listener favorited an artist, when a catalog shelf knows it.
    fn liked_at(&self, artist: &SavedArtist, cx: &App) -> Option<i64> {
        self.library
            .read(cx)
            .liked_at(LibraryPart::Artists, &artist.id)
    }
}

impl TableSource for ArtistSource {
    type Field = ArtistField;

    fn columns(&self) -> &'static [ColumnSpec<ArtistField>] {
        COLUMNS
    }

    fn rows(&self, cx: &App) -> usize {
        self.artists(cx).len()
    }

    fn matches(&self, row: usize, query: &str, cx: &App) -> bool {
        self.artists(cx).get(row).is_some_and(|artist| {
            self.kept(artist, cx)
                && (!self.starred || self.library.read(cx).saved_artist(&artist.id))
                && holds(&artist.name, query)
        })
    }

    fn filter_axes(&self, cx: &App) -> Vec<Filter> {
        let mut axes = Vec::new();
        if self.catalog(cx) {
            axes.push(Filter::Flag(FlagAxis {
                key: "filter-favorites",
                label: t!("filter-favorites"),
                on: self.starred,
                offer: self.favorites_offer(cx),
            }));
        }
        axes.extend(self.reach.axes(self.artists(cx).mixed()));
        axes
    }

    fn filter(&mut self, change: FilterChange, _cx: &App) -> bool {
        if self.reach.filter(&change) {
            return true;
        }
        match change {
            FilterChange::Flag("filter-favorites", value) => {
                self.starred = value;
                true
            }
            FilterChange::Reset => {
                self.starred = false;
                self.reach = Reach::default();
                true
            }
            _ => false,
        }
    }

    fn filtered(&self, _cx: &App) -> bool {
        self.starred || self.reach.active()
    }

    fn playing(&self, row: usize, cx: &App) -> bool {
        self.artists(cx).get(row).is_some_and(|artist| {
            let origin = Origin::artist(artist.id.clone());
            self.playback.read(cx).playing_from(&origin, cx).is_some()
        })
    }

    fn is_loading(&self, cx: &App) -> bool {
        blend::waiting(self.library.read(cx), LibraryPart::Artists, cx)
    }

    fn pin(&self, row: usize, cx: &App) -> Option<Pin> {
        self.artists(cx).get(row)?.pin()
    }

    fn picking(&self) -> bool {
        true
    }

    fn context_menu(&self, rows: &[usize], _visible: &[ArtistField], cx: &App) -> Option<Menu> {
        Some(artist_menu(
            self.at(*rows.first()?, cx)?,
            self.playback.clone(),
            false,
            self.links.clone(),
            cx,
        ))
    }

    fn context_menu_will_open(&self, _rows: &[usize], _cx: &App) {
        self.links.reset();
    }

    fn populated(&self, field: ArtistField, _rows: &[usize], cx: &App) -> bool {
        match field {
            ArtistField::LikedAt => self.library.read(cx).dates_likes(LibraryPart::Artists),
            ArtistField::Random => false,
            _ => true,
        }
    }

    fn sorts_by(&self, field: ArtistField, populated: bool, _cx: &App) -> bool {
        field == ArtistField::Random || populated
    }

    fn directed(&self, field: ArtistField) -> bool {
        field != ArtistField::Random
    }

    /// Shuffles by a hash of each artist's id and the page's seed, so an artist keeps its place
    /// while the list is searched, filtered or gains artists.
    fn sort(&self, field: ArtistField, direction: Sort, rows: &mut [usize], cx: &App) {
        if field == ArtistField::Name {
            return sort_folded(rows, direction, self.artists(cx), |artist| &artist.name);
        }
        if field != ArtistField::Random {
            match direction {
                Sort::Ascending => rows.sort_by(|&a, &b| self.compare(field, a, b, cx)),
                Sort::Descending => rows.sort_by(|&a, &b| self.compare(field, b, a, cx)),
            }
            return;
        }

        let artists = self.artists(cx);
        rows.sort_by_cached_key(|&row| {
            self.seed
                .hash_one(artists.get(row).map(|artist| &artist.id))
        });
    }

    fn cell(&self, cell: Cell<ArtistField>, cx: &mut App) -> AnyElement {
        let theme = *cx.theme();
        let muted = theme.muted_foreground;

        let Some(artist) = self.artists(cx).get(cell.row) else {
            return cell.frame().into_any_element();
        };

        if cell.field == ArtistField::Index {
            return IndexCell::new(&cell)
                .origin(
                    Origin::artist(artist.id.clone()).named(artist.name.clone()),
                    &self.playback,
                    cx,
                )
                .into_any_element();
        }

        match cell.field {
            ArtistField::Cover => ArtworkCell::new(&cell, artist.cover.clone())
                .face()
                .into_any_element(),
            ArtistField::Name => TextCell::new(&cell, artist.name.clone())
                .text_color(theme.foreground)
                .local(self.marks_local(cx) && Shelf::of(&artist.id).local())
                .into_any_element(),
            ArtistField::AddedAt => TextCell::new(&cell, format::stamp(artist.added_at))
                .text_color(muted)
                .into_any_element(),
            ArtistField::LikedAt => TextCell::new(&cell, format::stamp(self.liked_at(artist, cx)))
                .text_color(muted)
                .into_any_element(),
            ArtistField::Index | ArtistField::Random => cell.frame().into_any_element(),
        }
    }

    fn compare(&self, field: ArtistField, a: usize, b: usize, cx: &App) -> Ordering {
        let artists = self.artists(cx);
        let at = |index: usize| artists.get(index);

        match field {
            ArtistField::Name => folded(
                at(a).map(|artist| artist.name.as_str()).unwrap_or_default(),
                at(b).map(|artist| artist.name.as_str()).unwrap_or_default(),
            ),
            ArtistField::AddedAt => at(a)
                .map(|artist| artist.added_at)
                .cmp(&at(b).map(|artist| artist.added_at)),
            ArtistField::LikedAt => {
                let liked = |index| at(index).and_then(|artist| self.liked_at(artist, cx));
                liked(a).cmp(&liked(b))
            }
            ArtistField::Index | ArtistField::Cover | ArtistField::Random => a.cmp(&b),
        }
    }

    fn group(&self, field: ArtistField, row: usize, cx: &App) -> Option<SharedString> {
        let artist = self.artists(cx).get(row)?;

        match field {
            ArtistField::Name => Some(initial(&artist.name).into()),
            _ => None,
        }
    }
}
