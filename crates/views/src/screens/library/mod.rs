mod albums;
mod artists;
mod playlists;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use crate::chrome::tools::{self, Sliders};
use crate::chrome::{Chrome, Searchable, Tool, Toolbar, Tooled};
use crate::shared::artist_links::ArtistLinks as _;
use crate::shared::menus::{ItemMenu, liked_menu, more_playlist_items, new_playlist_menu};
use crate::shared::page_head::PageHead;
use crate::shared::playlist_editor::{Edit, PlaylistEditor};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, MouseButton, Pixels, Point, Render,
    ScrollHandle, SharedString, WeakEntity, Window, div, point, px, relative,
};
use i18n::t;
use logic::tables::ranked;
use music::features::SongArrival;
use music::{Arrival, ItemId, Shape, Track, TrackId};
use router::{Destination, LibraryTab, navigate};
use state::{
    Addition, AppSettings, DownloadsChanged, Library, LibraryPart, LibraryState, Network, Origin,
    Playback, PlaybackStatus, Scan, Shelf, Sonora,
};
use ui::{
    ActiveTheme as _, Button, Card, Deck, Emphasis, FilterChange, LEADING, Label, Menu, Mode,
    Offer, Pin, Pinnable, Popovers, Popup, Room, Scrollbar, Sort, SortAxis, SplitButton,
    TableDelegate, TableEvent, TableSource, TableState, Text, Vacancy, runtime, scrolled, snapped,
    total,
};

use crate::shared::album_grid::{AlbumGrid, CardGrid, TileLook};
use crate::shared::blend::{self, Joined};
use crate::shared::hero::{HeroMetaStrip, HeroPlayButton, PageHero};
use crate::shared::page::Page;
use crate::shared::pins::Pinned as _;
use crate::shared::stage::Stage;
use crate::shared::table_memory::TableMemory;
use crate::shared::tracks::{SONGS_COLUMNS, TrackField, TrackSource, TrackTable as _, Tracks};
use crate::shared::{cards, local, text, trouble};
use albums::{AlbumField, AlbumSource};
use artists::{ArtistField, ArtistSource};
use playlists::{PlaylistField, PlaylistSource};

impl From<LibraryTab> for Section {
    fn from(tab: LibraryTab) -> Self {
        match tab {
            LibraryTab::Songs => Section::Songs,
            LibraryTab::LikedSongs => Section::LikedSongs,
            LibraryTab::Albums => Section::Albums,
            LibraryTab::Playlists => Section::Playlists,
            LibraryTab::Artists => Section::Artists,
        }
    }
}

/// One page of the library. Songs lists the streaming favorites on a `Shape::Saved` shelf and
/// every streaming song on a `Shape::Catalog` one, then every local file. The other three follow
/// the same rule for their kind.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Songs,
    LikedSongs,
    Albums,
    Playlists,
    Artists,
}

const PINNED: [&str; 3] = ["cover", "title", "name"];
const RECENT: Sort = Sort::Descending;

type Create = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(Clone)]
enum LibraryMenu {
    Background,
    /// The hero of the songs page while it lists only the liked songs.
    Liked,
    Track(Box<Track>),
}

#[derive(Clone)]
enum DeckRow {
    Heading(usize),
    Cards(Vec<(usize, usize)>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeckKey {
    Heading(usize),
    Card(usize),
}

impl Section {
    const ALL: [Self; 5] = [
        Self::Songs,
        Self::Albums,
        Self::Playlists,
        Self::Artists,
        Self::LikedSongs,
    ];

    /// The settings key a section's layout is stored under.
    fn key(self) -> &'static str {
        match self {
            Section::Songs => "songs",
            Section::LikedSongs => "liked-songs",
            Section::Albums => "albums",
            Section::Playlists => "playlists",
            Section::Artists => "artists",
        }
    }

    fn mode(self) -> Mode {
        match self {
            Section::Songs | Section::LikedSongs => Mode::List,
            Section::Albums | Section::Playlists | Section::Artists => Mode::Grid,
        }
    }

    fn slot(self) -> usize {
        match self {
            Section::Songs => 0,
            Section::Albums => 1,
            Section::Playlists => 2,
            Section::Artists => 3,
            Section::LikedSongs => 4,
        }
    }

    fn listing(self) -> bool {
        matches!(self, Section::Songs | Section::LikedSongs)
    }

    fn vacancy(self, shelf: Shelf, shape: Shape) -> &'static str {
        match (shelf, shape, self) {
            (_, _, Section::LikedSongs) => "library-no-songs",
            (Shelf::Local, _, Section::Songs) => "library-no-local-songs",
            (Shelf::Local, _, Section::Albums) => "library-no-local-albums",
            (Shelf::Local, _, Section::Playlists) => "library-no-local-playlists",
            (Shelf::Local, _, Section::Artists) => "library-no-local-artists",
            (Shelf::Streaming, Shape::Saved, Section::Songs) => "library-no-songs",
            (Shelf::Streaming, Shape::Saved, Section::Albums) => "library-no-albums",
            (Shelf::Streaming, Shape::Saved, Section::Artists) => "library-no-artists",
            (Shelf::Streaming, Shape::Catalog(_), Section::Songs) => "library-no-catalog-songs",
            (Shelf::Streaming, Shape::Catalog(_), Section::Albums) => "library-no-catalog-albums",
            (Shelf::Streaming, Shape::Catalog(_), Section::Artists) => "library-no-catalog-artists",
            (Shelf::Streaming, _, Section::Playlists) => "library-no-playlists",
        }
    }

    fn glyph(self, shape: Shape) -> &'static str {
        match (self, shape) {
            (Section::LikedSongs, _) | (Section::Songs, Shape::Saved) => "icons/heart.svg",
            (Section::Songs, Shape::Catalog(_)) => LibraryTab::Songs.icon(),
            (Section::Albums, _) => LibraryTab::Albums.icon(),
            (Section::Playlists, _) => LibraryTab::Playlists.icon(),
            (Section::Artists, _) => LibraryTab::Artists.icon(),
        }
    }

    fn part(self) -> LibraryPart {
        match self {
            Section::Songs | Section::LikedSongs => LibraryPart::Tracks,
            Section::Albums => LibraryPart::Albums,
            Section::Playlists => LibraryPart::Playlists,
            Section::Artists => LibraryPart::Artists,
        }
    }
}

/// When Songs presents the same list as the Liked Songs pin, they share playback controls.
fn favorites_only(shape: Shape, local: &[Track]) -> bool {
    shape == Shape::Saved && local.is_empty()
}

fn origin(section: Section, shape: Shape, streaming: &[Track], local: &[Track]) -> Origin {
    if section == Section::LikedSongs {
        return Origin::favorites();
    }
    if streaming.is_empty() {
        return Origin::local();
    }
    if favorites_only(shape, local) {
        return Origin::favorites();
    }
    Origin::saved()
}

/// The ordinary songs table blends both shelves. The pinned view reads the account's favorites.
struct ShelfTracks {
    library: Entity<Library>,
    liked: bool,
}

impl Tracks for ShelfTracks {
    fn tracks<'a>(&self, cx: &'a App) -> Joined<'a, Track> {
        let library = self.library.read(cx);
        if self.liked {
            library.liked_tracks(Shelf::Streaming).into()
        } else {
            blend::joined(library, LibraryState::tracks)
        }
    }

    fn is_loading(&self, cx: &App) -> bool {
        let section = if self.liked {
            Section::LikedSongs
        } else {
            Section::Songs
        };
        loading(&self.library, section, cx)
    }

    /// The streaming shelf's order, only while no local file shares the page, since a mixed page
    /// has no one order to follow.
    fn arrival(&self, cx: &App) -> Option<Arrival> {
        let library = self.library.read(cx);
        if !self.liked && !library.state(Shelf::Local).tracks().is_empty() {
            return None;
        }
        Sonora::global(cx)
            .session
            .read(cx)
            .features_of(Shelf::Streaming)
            .get::<SongArrival>()
            .map(|arrival| arrival.0)
    }

    /// A streaming song shows no date when its provider dates none of its songs, even once a
    /// like made here stamped it with today's. Only the local files beside it then show one.
    fn added_at(&self, track: &Track, cx: &App) -> Option<i64> {
        let streaming = track
            .id
            .as_ref()
            .is_some_and(|id| Shelf::of_track(id) == Shelf::Streaming);
        let undated = streaming
            && Sonora::global(cx)
                .session
                .read(cx)
                .features_of(Shelf::Streaming)
                .has::<SongArrival>();
        match undated {
            true => None,
            false => track.added_at,
        }
    }
}

/// Whether a section is still waiting for rows from either shelf.
fn loading(library: &Entity<Library>, section: Section, cx: &App) -> bool {
    if section == Section::LikedSongs {
        library
            .read(cx)
            .waiting_for_liked_tracks(Shelf::Streaming, cx)
    } else {
        blend::waiting(library.read(cx), section.part(), cx)
    }
}

/// The library pages, including the account favorites opened from a pin.
pub struct LibraryView {
    library: Entity<Library>,
    settings: Entity<AppSettings>,
    playback: Entity<Playback>,
    playback_status: PlaybackStatus,
    /// The listed duration is reused until the song table rebuilds its rows.
    duration: Cell<Option<(u64, Duration)>>,
    section: Section,
    views: [Mode; Section::ALL.len()],
    /// The mode the view toggle last offered to leave. A section without a grid keeps it, so
    /// the toggle folds away with the icon it showed rather than swapping it on the way out.
    toggled: Cell<Mode>,
    card_columns: usize,
    card_tile: Pixels,
    card_heading: Pixels,
    card_rows: Rc<[DeckRow]>,
    cards_dirty: bool,
    /// The tables, by section slot, whose rows changed since they were last read. Only the
    /// shown section reads its rows again, and the others wait until they are shown.
    stale: [bool; Section::ALL.len()],
    /// What the filter field holds, and the tables, by section slot, that have not been
    /// filtered by it yet. Only the shown section filters as the listener types, and the others
    /// catch up when they are shown.
    query: String,
    unqueried: [bool; Section::ALL.len()],
    /// The album cards drawn as views of their own, shared with the deck that draws them.
    card_scrollbar: Entity<Scrollbar>,
    scrollbar: Entity<Scrollbar>,
    songs: Entity<TableState<TrackSource>>,
    liked_songs: Entity<TableState<TrackSource>>,
    albums: Entity<TableState<AlbumSource>>,
    playlists: Entity<TableState<PlaylistSource>>,
    artists: Entity<TableState<ArtistSource>>,
    context_menu: Option<(LibraryMenu, Point<Pixels>)>,
    toolbar: Entity<Toolbar>,
    popovers: Popovers,
    sliders: [Sliders; Section::ALL.len()],
    me: WeakEntity<Self>,
}

impl LibraryView {
    pub fn new(
        library: Entity<Library>,
        playback: Entity<Playback>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let width = Page::table_width(window, cx);
        let settings = Sonora::global(cx).settings.clone();
        let viewed =
            |section: Section, cx: &App| settings.read(cx).view_or(section.key(), section.mode());
        let views = Section::ALL.map(|section| viewed(section, cx));

        let id = cx.entity_id();
        let scrollbar = cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id));

        let song_table = |section: Section, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let liked = section == Section::LikedSongs;
                let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(id));
                crate::shared::tracks::follow_downloads(cx);
                let source = TrackSource::new(
                    SONGS_COLUMNS,
                    ShelfTracks {
                        library: library.clone(),
                        liked,
                    },
                    playback.clone(),
                    playlist_scrollbar,
                    cx,
                )
                .from({
                    let library = library.clone();
                    move |cx| {
                        let library = library.read(cx);
                        Some(origin(
                            section,
                            library.shape(Shelf::Streaming),
                            library.state(Shelf::Streaming).tracks(),
                            library.state(Shelf::Local).tracks(),
                        ))
                    }
                })
                .with_liked(library.clone())
                .shelved()
                .table(cx.weak_entity());
                let mut delegate = TableDelegate::new(source, width, cx)
                    .with_column_menu(&["title"])
                    .with_sort(TrackField::AddedAt, RECENT, cx);
                TableMemory::of(section.key()).recall(&settings, &mut delegate, cx);
                TableState::new(delegate, cx).follow(&scrollbar, cx)
            })
        };
        let songs = song_table(Section::Songs, cx);
        let liked_songs = song_table(Section::LikedSongs, cx);
        let albums = cx.new(|cx| {
            let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(id));
            let menu = ItemMenu::new(playlist_scrollbar, cx);
            let source = AlbumSource::shelved(library.clone(), playback.clone(), menu);
            let mut delegate = TableDelegate::new(source, width, cx)
                .with_column_menu(&PINNED)
                .with_sort(AlbumField::AddedAt, RECENT, cx);
            TableMemory::of(Section::Albums.key()).recall(&settings, &mut delegate, cx);
            TableState::new(delegate, cx).follow(&scrollbar, cx)
        });
        let playlists = cx.new(|cx| {
            let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(id));
            let menu = ItemMenu::new(playlist_scrollbar, cx);
            let source = PlaylistSource::shelved(library.clone(), playback.clone(), menu);
            let mut delegate = TableDelegate::new(source, width, cx)
                .with_column_menu(&PINNED)
                .with_sort(PlaylistField::Modified, RECENT, cx);
            TableMemory::of(Section::Playlists.key()).recall(&settings, &mut delegate, cx);
            TableState::new(delegate, cx).follow(&scrollbar, cx)
        });
        let artists = cx.new(|cx| {
            let source = ArtistSource::shelved(library.clone(), playback.clone());
            let mut delegate = TableDelegate::new(source, width, cx)
                .with_column_menu(&PINNED)
                .with_sort(ArtistField::AddedAt, RECENT, cx);
            TableMemory::of(Section::Artists.key()).recall(&settings, &mut delegate, cx);
            TableState::new(delegate, cx).follow(&scrollbar, cx)
        });

        cx.observe(&library, |this, _, cx| {
            this.rebuild(cx);
            cx.notify();
        })
        .detach();
        // The Downloaded filter follows downloads as they land, and not each redraw of their
        // progress, which would drop the open menu and the selection every time.
        let downloads = Sonora::global(cx).downloads.clone();
        cx.subscribe(&downloads, |this, _, _: &DownloadsChanged, cx| {
            let kept = Network::offline(cx);
            let stale = Section::ALL.map(|section| kept || this.table(section).narrowed(cx));
            this.invalidate(stale, cx);
            cx.notify();
        })
        .detach();

        // Offline mode keeps the shelf to its downloads, so turning it on or off filters again.
        cx.observe(&Network::global(cx), |this, _, cx| {
            this.rebuild(cx);
            cx.notify();
        })
        .detach();

        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        cx.observe(&Scan::global(cx), |_, _, cx| cx.notify())
            .detach();

        let current_playback = PlaybackStatus::of(playback.read(cx), cx);
        cx.observe(&playback, |this, playback, cx| {
            if !this.playback_status.follow(playback.read(cx), cx) {
                return;
            }
            for table in this.tables() {
                table.refresh(cx);
            }
            cx.notify();
        })
        .detach();

        for (section, table) in [
            (Section::Songs, &songs),
            (Section::LikedSongs, &liked_songs),
        ] {
            cx.subscribe(table, move |this, table, event, cx| match event {
                TableEvent::DoubleClicked(display) => table.play(*display, cx),
                TableEvent::Activated(display) => table.play_or_toggle(*display, cx),
                // Removing a row from the streaming favorites unstars it.
                TableEvent::Removed => {
                    if section == Section::LikedSongs
                        || this.library.read(cx).shape(Shelf::Streaming) == Shape::Saved
                    {
                        let streaming =
                            |track: &Track| track.id.as_ref().is_some_and(|id| !id.is_local());
                        table.drop_picked_if(streaming, cx);
                    }
                }
                _ => this.persist(section, cx),
            })
            .detach();
        }

        cx.subscribe(&albums, |this, _, event, cx| match event {
            TableEvent::DoubleClicked(display) | TableEvent::Activated(display) => {
                this.open_album(*display, cx)
            }
            TableEvent::Removed => this.drop_albums(cx),
            _ => {
                this.cards_dirty = true;
                this.persist(Section::Albums, cx);
            }
        })
        .detach();

        cx.subscribe(&playlists, |this, _, event, cx| match event {
            TableEvent::DoubleClicked(display) | TableEvent::Activated(display) => {
                this.open_playlist(*display, cx)
            }
            TableEvent::Removed => this.drop_playlists(cx),
            _ => {
                this.cards_dirty = true;
                this.persist(Section::Playlists, cx);
            }
        })
        .detach();

        cx.subscribe(&artists, |this, _, event, cx| match event {
            TableEvent::DoubleClicked(display) | TableEvent::Activated(display) => {
                this.open_artist(*display, cx)
            }
            TableEvent::Removed => this.drop_artists(cx),
            _ => {
                this.cards_dirty = true;
                this.persist(Section::Artists, cx);
            }
        })
        .detach();

        let me = cx.entity();
        let toolbar = Toolbar::searchable(&me, cx);

        let card_scrollbar = cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id));

        let mut view = Self {
            library,
            settings,
            playback,
            playback_status: current_playback,
            duration: Cell::new(None),
            section: Section::Songs,
            views,
            toggled: Cell::new(Mode::Grid),
            card_columns: 0,
            card_tile: Pixels::ZERO,
            card_heading: Pixels::ZERO,
            card_rows: Rc::from([]),
            cards_dirty: true,
            stale: [false; Section::ALL.len()],
            query: String::new(),
            unqueried: [false; Section::ALL.len()],
            card_scrollbar,
            scrollbar,
            songs,
            liked_songs,
            albums,
            playlists,
            artists,
            context_menu: None,
            toolbar,
            popovers: Popovers::default(),
            sliders: Section::ALL.map(|_| Sliders::default()),
            me: me.downgrade(),
        };
        view.restore(cx);
        view
    }

    fn create_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        PlaylistEditor::open(
            Edit::Create {
                addition: Addition::Tracks(Vec::new()),
                shelf: self.lead(cx),
            },
            window,
            cx,
        );
        cx.notify();
    }

    pub fn section(&self) -> Section {
        self.section
    }

    fn table(&self, section: Section) -> &dyn ui::Listing {
        match section {
            Section::Songs => &self.songs,
            Section::LikedSongs => &self.liked_songs,
            Section::Albums => &self.albums,
            Section::Playlists => &self.playlists,
            Section::Artists => &self.artists,
        }
    }

    fn tables(&self) -> [&dyn ui::Listing; Section::ALL.len()] {
        Section::ALL.map(|section| self.table(section))
    }

    fn tracks(&self) -> &Entity<TableState<TrackSource>> {
        if self.section == Section::LikedSongs {
            &self.liked_songs
        } else {
            &self.songs
        }
    }

    /// The shelf a new playlist goes to and whose words an empty page uses: the streaming
    /// account once there is one, and the local files before that.
    fn lead(&self, cx: &App) -> Shelf {
        match self.section == Section::LikedSongs
            || Sonora::global(cx).session.read(cx).authenticated()
            || self.library.read(cx).stocked(Shelf::Streaming)
        {
            true => Shelf::Streaming,
            false => Shelf::Local,
        }
    }

    /// Whether the songs are only the streaming favorites, with no local files beside them,
    /// which is when the page calls itself Liked Songs.
    fn liked_only(&self, cx: &App) -> bool {
        let library = self.library.read(cx);
        self.section == Section::LikedSongs
            || (favorites_only(
                library.shape(Shelf::Streaming),
                library.state(Shelf::Local).tracks(),
            ) && self.lead(cx) == Shelf::Streaming)
    }

    fn persist(&mut self, section: Section, cx: &mut Context<Self>) {
        TableMemory::of(section.key()).store(&self.settings, self.table(section), cx);
    }

    /// Fills filter axes the storage names but the tables have not narrowed yet, for every
    /// section at construction. `freshen` does it again for a section whenever it reads that
    /// section's rows, so a range saved before its rows arrived still lands once the bounds are
    /// known.
    fn restore(&mut self, cx: &mut Context<Self>) {
        for section in Section::ALL {
            TableMemory::of(section.key()).restore(&self.settings, self.table(section), cx);
        }
    }

    /// The shape of the lead shelf, which picks the words and glyph of an empty page.
    fn shape(&self, cx: &App) -> Shape {
        self.library.read(cx).shape(self.lead(cx))
    }

    /// Whether there is nothing to list at all: no streaming account and no local folder. A scan
    /// in flight is not that: a folder is only recorded once its scan lands, so the setup screen
    /// would otherwise cover the whole of the first import, which is the longest one there is.
    fn unconfigured(&self, cx: &App) -> bool {
        self.lead(cx).local()
            && Sonora::global(cx).session.read(cx).local_paths().is_empty()
            && Scan::global(cx).read(cx).progress().is_none()
    }

    /// What an empty page says while a scan is filling it. The page is not empty, it is early,
    /// so it counts the files read instead of offering the vacancy's caption.
    fn scanning(&self, cx: &App) -> Option<Vacancy> {
        if self.table(self.section).row_count(cx) > 0 {
            return None;
        }
        let progress = Scan::global(cx).read(cx).progress()?;
        let caption = match progress.found {
            0 => t!("library-scanning"),
            found => t!(
                "library-scanning-progress",
                read = progress.read,
                found = found
            ),
        };
        Some(
            Vacancy::new(caption)
                .spoken("library-scanning")
                .icon(self.section.glyph(self.shape(cx))),
        )
    }

    fn note(&self, cx: &App) -> Option<Vacancy> {
        if self.section != Section::LikedSongs
            && let Some(scanning) = self.scanning(cx)
        {
            return Some(scanning);
        }
        if loading(&self.library, self.section, cx) {
            return None;
        }
        let library = self.library.read(cx);
        let table = self.table(self.section);
        if table.row_count(cx) > 0 {
            return None;
        }
        if table.filtering(cx) {
            return Some(Vacancy::new(t!("library-no-matches")).spoken("library-no-matches"));
        }
        // Offline mode lists only what was downloaded, and with nothing there it says why.
        if Network::offline(cx) {
            return Some(trouble::offline());
        }
        if self.section == Section::LikedSongs {
            return Some(match library.liked_tracks_problem(Shelf::Streaming) {
                Some(reason) => self.lost(
                    "library-part-lost",
                    t!("library-part-not-loaded"),
                    reason,
                    Shelf::Streaming,
                    cx,
                ),
                None => Vacancy::new(t!("library-no-songs"))
                    .spoken("library-vacancy")
                    .icon(self.section.glyph(self.shape(cx))),
            });
        }
        for shelf in [Shelf::Streaming, Shelf::Local] {
            match library.state(shelf) {
                LibraryState::Loading => return None,
                LibraryState::Failed(reason) => {
                    return Some(self.lost(
                        "library-lost",
                        t!("library-not-loaded"),
                        reason,
                        shelf,
                        cx,
                    ));
                }
                _ => {}
            }
        }

        let part = self.section.part();
        let problem = [Shelf::Streaming, Shelf::Local]
            .into_iter()
            .find_map(|shelf| Some((shelf, library.part_problem(shelf, part)?)));
        let lead = self.lead(cx);
        let shape = self.shape(cx);

        Some(match problem {
            Some((shelf, reason)) => self.lost(
                "library-part-lost",
                t!("library-part-not-loaded"),
                reason,
                shelf,
                cx,
            ),
            None => Vacancy::new(i18n::lookup(self.section.vacancy(lead, shape), None))
                .spoken("library-vacancy")
                .icon(self.section.glyph(shape)),
        })
    }

    /// The state a shelf that did not load shows, with a button that loads it again.
    fn lost(
        &self,
        id: &'static str,
        label: SharedString,
        reason: &str,
        shelf: Shelf,
        cx: &App,
    ) -> Vacancy {
        let library = self.library.clone();

        trouble::lost(
            id,
            label,
            Some(reason),
            move |_, _, cx| {
                library.update(cx, |library, cx| library.refresh(shelf, cx));
            },
            cx,
        )
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let liked = self.section == Section::LikedSongs;
        self.library.update(cx, |library, cx| {
            library.refresh(Shelf::Streaming, cx);
            if !liked {
                library.refresh(Shelf::Local, cx);
            }
        });
    }

    /// Deals the Random sort of songs, albums and artists a new order, so a refresh of the page
    /// reshuffles them.
    pub fn reshuffle(&mut self, cx: &mut Context<Self>) {
        for songs in [&self.songs, &self.liked_songs] {
            songs.update(cx, |table, cx| {
                table.delegate_mut().source_mut().reshuffle();
                table.rebuild(cx);
            });
        }
        self.albums.update(cx, |table, cx| {
            table.delegate_mut().source_mut().reshuffle();
            table.rebuild(cx);
        });
        self.artists.update(cx, |table, cx| {
            table.delegate_mut().source_mut().reshuffle();
            table.rebuild(cx);
        });
        self.cards_dirty = true;
        cx.notify();
    }

    pub fn select(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.section != section {
            self.duration.set(None);
            self.scrollbar
                .read(cx)
                .scroll()
                .set_offset(Point::default());
            self.cards_dirty = true;
        }
        self.section = section;
        self.freshen(cx);
        cx.notify();
    }

    /// The name of a section without a hero, how much it holds and its tools, and how
    /// tall they stand.
    fn head(&self, cx: &App) -> (Pixels, PageHead) {
        let count = self.table(self.section).row_count(cx);
        let (title, said) = match self.section {
            Section::Songs => (t!("nav-songs"), t!("count-songs", count = count)),
            Section::LikedSongs => (t!("library-liked-songs"), t!("count-songs", count = count)),
            Section::Albums => (t!("nav-albums"), t!("count-albums", count = count)),
            Section::Playlists => (t!("nav-playlists"), t!("count-playlists", count = count)),
            Section::Artists => (t!("nav-artists"), t!("count-artists", count = count)),
        };
        let head = PageHead::new("library-head", title)
            .when(!self.waiting(cx), |head| head.count(count, said))
            .tools(self.toolbar.clone());
        (PageHead::height(cx), head)
    }

    fn header(&self, cx: &Context<Self>) -> PageHero {
        let state = self.tracks().read(cx);
        let delegate = state.delegate();
        let kept = delegate.kept();
        let listed = kept.len();
        // While the songs are still arriving, the providers' own totals are the count to show,
        // so it does not climb a page at a time. A filter counts what it kept, and a search,
        // which only finds songs, changes neither the count nor the runtime.
        let count =
            match self.section == Section::LikedSongs || self.table(self.section).narrowed(cx) {
                true => listed,
                false => {
                    let library = self.library.read(cx);
                    let coming: usize = [Shelf::Streaming, Shelf::Local]
                        .into_iter()
                        .filter_map(|shelf| {
                            let expected = library.expected(shelf, Section::Songs.part())?;
                            Some(expected.saturating_sub(library.state(shelf).tracks().len()))
                        })
                        .sum();
                    listed + coming
                }
            };
        let revision = delegate.revision();
        let duration = match self.duration.get() {
            Some((cached, duration)) if cached == revision => duration,
            _ => {
                let duration = total(
                    kept.iter()
                        .filter_map(|&row| delegate.source().peek(row, cx))
                        .map(|track| track.duration),
                );
                self.duration.set(Some((revision, duration)));
                duration
            }
        };
        let mut strip = HeroMetaStrip::new().text(t!("count-songs", count = count));
        if !duration.is_zero() {
            strip = strip.text(runtime(duration));
        }
        let liked = self.liked_only(cx);
        let (title, icon, eyebrow) = match liked {
            true => (
                t!("library-liked-songs"),
                "icons/heart-filled.svg",
                t!("kind-playlist"),
            ),
            false => (t!("nav-songs"), LibraryTab::Songs.icon(), t!("nav-library")),
        };

        PageHero::new("library-hero", title)
            .fallback(icon)
            .accent()
            .when(Stage::shown(cx), PageHero::shadowed)
            .eyebrow(eyebrow)
            .meta(strip)
            .play(HeroPlayButton::listed(
                "play-library",
                self.tracks(),
                self.playback.clone(),
            ))
            .action(HeroPlayButton::shuffle_listed(
                "shuffle-library",
                self.tracks(),
                self.playback.clone(),
            ))
            .tools(self.toolbar.clone())
            .when(liked, |hero| {
                let view = cx.entity().downgrade();
                hero.pin(Some(Pin::liked()))
                    .drag_start(move |event, window, cx| {
                        window.prevent_default();
                        view.update(cx, |this, cx| {
                            this.context_menu = Some((LibraryMenu::Liked, event.position));
                            cx.notify();
                        })
                        .ok();
                    })
            })
    }

    fn open_album(&mut self, display: usize, cx: &mut Context<Self>) {
        let album = {
            let state = self.albums.read(cx);
            let row = state.delegate().row(display);
            state.delegate().source().at(row, cx)
        };
        let Some(album) = album else {
            return;
        };
        navigate(Destination::Album(album.id.text().into()), cx);
    }

    fn open_playlist(&mut self, display: usize, cx: &mut Context<Self>) {
        let opened = {
            let state = self.playlists.read(cx);
            let row = state.delegate().row(display);
            let source = state.delegate().source();
            match source.folder_at(row, cx) {
                Some(folder) => Some(Destination::Folder(folder.id.text().into())),
                None => source
                    .at(row, cx)
                    .map(|playlist| Destination::Playlist(playlist.id.text().into())),
            }
        };
        let Some(opened) = opened else {
            return;
        };
        navigate(opened, cx);
    }

    fn open_artist(&mut self, display: usize, cx: &mut Context<Self>) {
        let artist = {
            let state = self.artists.read(cx);
            let row = state.delegate().row(display);
            state.delegate().source().at(row, cx)
        };
        let Some(artist) = artist else {
            return;
        };
        navigate(Destination::Artist(artist.id.text().into()), cx);
    }

    fn drop_albums(&mut self, cx: &mut Context<Self>) {
        let rows = self.albums.read(cx).delegate().picked();
        let albums: Vec<_> = {
            let state = self.albums.read(cx);
            let source = state.delegate().source();
            rows.iter().filter_map(|&row| source.at(row, cx)).collect()
        };
        if albums.is_empty() {
            return;
        }
        self.library.update(cx, |library, cx| {
            for album in albums {
                library.toggle_album(album, cx);
            }
        });
        self.albums.update(cx, |table, cx| {
            table.delegate_mut().clear_selection();
            cx.notify();
        });
    }

    fn drop_artists(&mut self, cx: &mut Context<Self>) {
        let rows = self.artists.read(cx).delegate().picked();
        let session = Sonora::global(cx).session.read(cx);
        // Nothing to unfollow where following is not a thing the provider has.
        let artists: Vec<_> = {
            let state = self.artists.read(cx);
            let source = state.delegate().source();
            rows.iter()
                .filter_map(|&row| source.at(row, cx))
                .filter(|artist| session.client_of(Shelf::of(&artist.id)).is_some())
                .collect()
        };
        if artists.is_empty() {
            return;
        }
        self.library.update(cx, |library, cx| {
            for artist in artists {
                library.toggle_artist(artist, cx);
            }
        });
        self.artists.update(cx, |table, cx| {
            table.delegate_mut().clear_selection();
            cx.notify();
        });
    }

    fn drop_playlists(&mut self, cx: &mut Context<Self>) {
        let rows = self.playlists.read(cx).delegate().picked();
        let ids: Vec<ItemId> = {
            let state = self.playlists.read(cx);
            let source = state.delegate().source();
            rows.iter()
                .filter_map(|&row| source.at(row, cx))
                .filter(|playlist| !playlist.owned)
                .map(|playlist| playlist.id)
                .collect::<Vec<ItemId>>()
        };
        if ids.is_empty() {
            return;
        }
        self.library.update(cx, |library, cx| {
            library.remove_playlists_from_library(ids, cx)
        });
        self.playlists.update(cx, |table, cx| {
            table.delegate_mut().clear_selection();
            cx.notify();
        });
    }

    /// Marks every table's rows as out of date after the library changed. See `invalidate`.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.invalidate([true; Section::ALL.len()], cx);
    }

    /// Marks the tables `stale` picks, by section slot, as out of date. The shown section reads
    /// its rows again at once while the library page is on screen, and every other table waits
    /// for `freshen` to meet it, so a like does not sort four lists nobody is looking at.
    fn invalidate(&mut self, stale: [bool; Section::ALL.len()], cx: &mut Context<Self>) {
        self.cards_dirty = true;
        for section in Section::ALL {
            self.stale[section.slot()] |= stale[section.slot()];
        }
        if matches!(
            router::trail(cx).read(cx).current(),
            Destination::Library(_)
        ) {
            self.freshen(cx);
        }
    }

    /// Reads the shown section's rows again if they changed since it last did, then fills the
    /// filters its storage names, whose bounds may only now be known.
    fn freshen(&mut self, cx: &mut Context<Self>) {
        let section = self.section;
        if std::mem::take(&mut self.unqueried[section.slot()]) {
            self.cards_dirty = true;
            self.table(section).set_query(&self.query, cx);
        }
        if !std::mem::take(&mut self.stale[section.slot()]) {
            return;
        }
        self.cards_dirty = true;
        self.table(section).rebuild(cx);
        TableMemory::of(section.key()).restore(&self.settings, self.table(section), cx);
    }

    /// Whether the shown section is still loading its first rows, the one time the page draws
    /// skeletons in place of its cards.
    fn waiting(&self, cx: &App) -> bool {
        loading(&self.library, self.section, cx) && self.table(self.section).row_count(cx) == 0
    }

    /// Skeleton cards laid out like the deck that will replace them, enough rows to fill the
    /// window. Artists get round ones, like their cards.
    fn pending_cards(&self, tall: Pixels, head: PageHead, window: &Window, cx: &App) -> AnyElement {
        let inset = cx.theme().metrics.inset;
        let room = Page::inset_width(window, cx);
        let layout = CardGrid::layout(room, window, cx);
        let gap = deck_gap(window);
        let tile = Card::tile_height(layout.card, window, cx);
        let rows = (window.viewport_size().height / (tile + gap))
            .ceil()
            .max(1.) as usize;
        let circle = self.section == Section::Artists;

        Page::new("library-cards", &self.card_scrollbar)
            .pb(inset)
            .pinned_head(tall, head)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px(inset)
                    .gap(gap)
                    .children((0..rows).map(|row| {
                        CardGrid::new(layout).children((0..layout.columns).map(move |column| {
                            Card::skeleton(("library-pending", row * layout.columns + column))
                                .tile(layout.card)
                                .when(circle, Card::circle)
                                .into_any_element()
                        }))
                    })),
            )
            .into_any_element()
    }

    fn cards(&mut self, tall: Pixels, pinned: PageHead, window: &Window, cx: &App) -> AnyElement {
        let theme = *cx.theme();
        let inset = theme.metrics.inset;
        let room = Page::inset_width(window, cx);
        let layout = CardGrid::layout(room, window, cx);
        let columns = layout.columns;
        let card = layout.card;

        let scroll = self.card_scrollbar.read(cx).scroll().clone();
        let gap = deck_gap(window);
        let tile = Card::tile_height(card, window, cx);
        let heading = head_height(window, cx);
        let depth = scrolled(&scroll).max(Pixels::ZERO);

        // Any change in a row's height counts, since a slow resize grows every row above the
        // top by less than a pixel per frame and the deck would drift by their sum.
        let repacked =
            self.card_columns != columns || self.card_tile != tile || self.card_heading != heading;
        // A deck still at its top stays there, since only a row scrolled into needs holding.
        let anchor =
            (repacked && self.card_columns != 0 && !self.cards_dirty && depth > Pixels::ZERO)
                .then(|| {
                    let heights = deck_heights(&self.card_rows, self.card_tile, self.card_heading);
                    let (index, offset) = Deck::at(&heights, gap, depth);
                    let share = match heights.get(index) {
                        Some(height) if *height > Pixels::ZERO => offset / *height,
                        _ => 0.,
                    };
                    deck_key(&self.card_rows, index).map(|key| (key, share))
                })
                .flatten();

        if self.card_columns != columns {
            self.card_columns = columns;
            self.cards_dirty = true;
        }
        let rebuilt = self.cards_dirty;
        if rebuilt {
            self.card_rows = match self.section {
                Section::Songs | Section::LikedSongs => deck(self.tracks(), columns, cx),
                Section::Albums => deck(&self.albums, columns, cx),
                Section::Playlists => deck(&self.playlists, columns, cx),
                Section::Artists => deck(&self.artists, columns, cx),
            }
            .into();
            self.cards_dirty = false;
        }
        self.card_tile = tile;
        self.card_heading = heading;

        let heights = deck_heights(&self.card_rows, tile, heading);
        if let Some((index, share)) =
            anchor.and_then(|(key, share)| deck_row(&self.card_rows, key).map(|row| (row, share)))
        {
            let top = Deck::tops(&heights, gap)
                .get(index)
                .copied()
                .unwrap_or(Pixels::ZERO);
            let into = heights.get(index).copied().unwrap_or(Pixels::ZERO) * share;
            scroll.set_offset(point(Pixels::ZERO, -(top + into)));
        }

        let rows = self.card_rows.clone();
        let section = self.section;
        let view = self.me.clone();
        let playback = self.playback.clone();

        Page::new("library-cards", &self.card_scrollbar)
            .pb(inset)
            .pinned_head(tall, pinned)
            .child(
                Deck::new("library-deck")
                    .rows(heights)
                    .gap(gap)
                    .replayed()
                    .stale(rebuilt)
                    .draw(move |index, _, cx| {
                        let Some(row) = rows.get(index) else {
                            return div().into_any_element();
                        };
                        let Some(view) = view.upgrade() else {
                            return div().into_any_element();
                        };

                        match row {
                            DeckRow::Heading(display) => {
                                let view = view.read(cx);
                                let label = match section {
                                    Section::Songs | Section::LikedSongs => {
                                        view.tracks().read(cx).delegate().group(*display, cx)
                                    }
                                    Section::Albums => {
                                        view.albums.read(cx).delegate().group(*display, cx)
                                    }
                                    Section::Playlists => {
                                        view.playlists.read(cx).delegate().group(*display, cx)
                                    }
                                    Section::Artists => {
                                        view.artists.read(cx).delegate().group(*display, cx)
                                    }
                                };

                                div()
                                    .px(inset)
                                    .children(label.map(|label| head(*display, label)))
                                    .into_any_element()
                            }
                            DeckRow::Cards(cards) => {
                                let row = match section {
                                    Section::Songs | Section::LikedSongs => CardGrid::new(layout)
                                        .children(cards.iter().filter_map(|&(display, row)| {
                                            view.read(cx).track_card(display, row, card, cx)
                                        }))
                                        .into_any_element(),
                                    Section::Albums => {
                                        let looks = view.read(cx).album_looks(cards, card, cx);
                                        AlbumGrid::new(
                                            "library-album",
                                            layout,
                                            tile,
                                            looks,
                                            playback.clone(),
                                        )
                                        .into_any_element()
                                    }
                                    Section::Playlists => CardGrid::new(layout)
                                        .children(cards.iter().filter_map(|&(display, row)| {
                                            view.read(cx).playlist_card(display, row, card, cx)
                                        }))
                                        .into_any_element(),
                                    Section::Artists => CardGrid::new(layout)
                                        .children(cards.iter().filter_map(|&(display, row)| {
                                            view.read(cx).artist_card(display, row, card, cx)
                                        }))
                                        .into_any_element(),
                                };

                                div().px(inset).child(row).into_any_element()
                            }
                        }
                    }),
            )
            .into_any_element()
    }

    fn track_card(&self, display: usize, row: usize, card: Pixels, cx: &App) -> Option<AnyElement> {
        let theme = *cx.theme();
        let listing = self.tracks();
        let track = listing.read(cx).delegate().source().at(row, cx)?;
        let playable = track.playable;
        let pressed = (listing.clone(), self.playback.clone());
        let played = pressed.clone();
        let current = listing.read(cx).delegate().source().now_playing(row, cx);
        let playing = current == Some(true);
        let artists = ui::InlineLinks::artists(
            SharedString::from(format!("library-track-artist-{display}")),
            &track.artist_refs,
            track.artists.clone(),
            theme.muted_foreground,
        )
        .text_size(theme.text(Text::Small))
        .truncate();

        let pin = track.pin();
        let context = track.clone();
        let view = self.me.clone();
        let total = listing.read(cx).delegate().row_count();
        let local = listing.read(cx).delegate().source().marks_local(cx)
            && track.id.as_ref().is_some_and(TrackId::is_local);
        let id: ElementId = match &track.id {
            Some(id) => SharedString::from(format!("library-track-{id}")).into(),
            None => ("library-track", display).into(),
        };

        Some(
            Card::new(id, SharedString::from(track.name))
                .aria_position_in_set(display + 1)
                .aria_size_of_set(total)
                .tile(card)
                .cover(track.cover.as_deref().map(str::to_owned))
                .when_some(pin, Pinnable::pin)
                .emphasis(Emphasis::Name)
                .flat()
                .when(track.explicit, Card::explicit)
                .map(|card| cards::marked_local(card, local))
                .bare_meta(artists)
                .menu(move |event, _, cx| {
                    let Some(view) = view.upgrade() else {
                        return;
                    };
                    view.update(cx, |this, cx| {
                        this.tracks().read(cx).delegate().source().menu().reset(cx);
                        this.context_menu = Some((
                            LibraryMenu::Track(Box::new(context.clone())),
                            event.position,
                        ));
                        cx.notify();
                    });
                })
                .when(playable, move |card| {
                    card.play(playing, move |_, _, cx| match current {
                        Some(_) => played.1.update(cx, |playback, cx| playback.toggle_play(cx)),
                        None => played.0.play(display, cx),
                    })
                    .press(move |_, _, cx| pressed.0.play(display, cx))
                })
                .into_any_element(),
        )
    }

    /// What each album card in a deck row shows, `width` wide. Whether one is playing is read
    /// here, so the cards themselves never read `Playback`.
    fn album_looks(&self, cards: &[(usize, usize)], width: Pixels, cx: &App) -> Vec<TileLook> {
        let delegate = self.albums.read(cx).delegate();
        let source = delegate.source();
        let marks = source.marks_local(cx);
        let count = delegate.row_count();

        cards
            .iter()
            .filter_map(|&(display, row)| {
                let album = source.at(row, cx)?;
                Some(TileLook {
                    playing: cards::album_playing(&album, &self.playback, cx),
                    local: marks && Shelf::of(&album.id).local(),
                    width,
                    position: display,
                    count,
                    album,
                })
            })
            .collect()
    }

    fn playlist_card(
        &self,
        display: usize,
        row: usize,
        card: Pixels,
        cx: &App,
    ) -> Option<AnyElement> {
        let total = self.playlists.read(cx).delegate().row_count();
        if let Some(folder) = self
            .playlists
            .read(cx)
            .delegate()
            .source()
            .folder_at(row, cx)
        {
            let id = SharedString::from(format!("library-folder-{}", folder.id));
            return Some(
                cards::folder_card(id, &folder, &self.playback, cx)
                    .tile(card)
                    .flat()
                    .aria_position_in_set(display + 1)
                    .aria_size_of_set(total)
                    .into_any_element(),
            );
        }
        let playlist = self.playlists.read(cx).delegate().source().at(row, cx)?;
        let local = self.playlists.read(cx).delegate().source().marks_local(cx)
            && Shelf::of(&playlist.id).local();
        let build = match Shelf::of(&playlist.id).local() {
            true => cards::imported_playlist_card,
            false => cards::playlist_card,
        };
        let id = SharedString::from(format!("library-playlist-{}", playlist.id));

        Some(
            build(id, &playlist, &self.playback, cx)
                .map(|card| cards::marked_local(card, local))
                .tile(card)
                .flat()
                .aria_position_in_set(display + 1)
                .aria_size_of_set(total)
                .into_any_element(),
        )
    }

    fn artist_card(
        &self,
        display: usize,
        row: usize,
        card: Pixels,
        cx: &App,
    ) -> Option<AnyElement> {
        let artist = self.artists.read(cx).delegate().source().at(row, cx)?;
        let total = self.artists.read(cx).delegate().row_count();
        let local = self.artists.read(cx).delegate().source().marks_local(cx)
            && Shelf::of(&artist.id).local();
        let id = SharedString::from(format!("library-artist-{}", artist.id));

        Some(
            cards::artist_card(id, &artist, &self.playback, cx)
                .map(|card| cards::marked_local(card, local))
                .tile(card)
                .flat()
                .aria_position_in_set(display + 1)
                .aria_size_of_set(total)
                .into_any_element(),
        )
    }
}

impl Render for LibraryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.freshen(cx);

        let theme = *cx.theme();
        let inset = theme.metrics.inset;
        let mode = self.mode();

        let (tall, head) = self.head(cx);
        let context_menu = self.context_menu.clone().map(|(target, position)| {
            let menu = match target {
                LibraryMenu::Track(track) => self
                    .tracks()
                    .read(cx)
                    .delegate()
                    .source()
                    .menu()
                    .for_track(&track, cx),
                LibraryMenu::Liked => liked_menu(self.playback.clone(), cx),
                LibraryMenu::Background => new_playlist_menu(
                    self.lead(cx),
                    cx.listener(|this, _, window, cx| {
                        this.create_playlist(window, cx);
                    }),
                    cx,
                ),
            };
            Popup::new(position, menu).on_close(cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                cx.notify();
            }))
        });
        let view = cx.entity().downgrade();
        let section = self.section;
        let note = self.note(cx);
        let content = match (self.section, mode) {
            _ if self.unconfigured(cx) => {
                local::unconfigured("configure-local-folder", cx).into_any_element()
            }
            (section, Mode::List) => {
                // Only the songs have a header, and a table that opens a page meets its top edge
                let header = section.listing();
                let page = Page::new("library-page", &self.scrollbar)
                    .when(header, |page| page.pt(inset))
                    .pb(inset)
                    .when(header, |page| {
                        page.sticky_header(
                            Stage::backdrop(&self.scrollbar).accent(),
                            self.header(cx),
                            window,
                            cx,
                        )
                    })
                    .when(!header, |page| page.pinned_head(tall, head));
                match section {
                    Section::Songs | Section::LikedSongs => page.table(self.tracks()),
                    Section::Albums => page.table(&self.albums),
                    Section::Playlists => page.table(&self.playlists),
                    Section::Artists => page.table(&self.artists),
                }
                .when_some(note, |this, note| this.child(note))
                .into_any_element()
            }
            (_, Mode::Grid) if note.is_none() && self.waiting(cx) => {
                self.pending_cards(tall, head, window, cx)
            }
            (_, Mode::Grid) => match note {
                Some(note) => crate::chrome::Chrome::sides(Pixels::ZERO, window, cx)
                    .pad(
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .child(div().h(tall).flex_none().px(inset).child(head))
                            .child(div().flex_1().min_h_0().child(note.size_full())),
                    )
                    .into_any_element(),
                None => self.cards(tall, head, window, cx),
            },
        };

        div()
            .relative()
            .size_full()
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                if section != Section::Playlists {
                    return;
                }
                window.prevent_default();
                let Some(view) = view.upgrade() else {
                    return;
                };
                view.update(cx, |this, cx| {
                    this.context_menu = Some((LibraryMenu::Background, event.position));
                    cx.notify();
                });
            })
            .child(content)
            .when_some(context_menu, |this, menu| this.child(menu))
    }
}

impl Searchable for LibraryView {
    /// Filters the shown section at once and leaves the others to `freshen`, so a keystroke
    /// filters and sorts one list rather than all four.
    fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.cards_dirty = true;
        query.clone_into(&mut self.query);
        let shown = self.section;
        for section in Section::ALL {
            self.unqueried[section.slot()] = section != shown;
        }
        self.table(shown).set_query(query, cx);
        cx.notify();
    }

    fn hint() -> SharedString {
        "filter-library".into()
    }
}

impl LibraryView {
    fn sorts(&self, cx: &App) -> Vec<SortAxis> {
        self.table(self.section).sortables(cx)
    }

    fn set_sort(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.table(self.section).cycle_sort(key, cx);
        self.cards_dirty = true;
        cx.notify();
    }

    fn mode(&self) -> Mode {
        match self.section.listing() {
            true => Mode::List,
            false => self.views[self.section.slot()],
        }
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let section = self.section;
        self.views[section.slot()] = mode;

        let settings = self.settings.clone();
        let key = section.key();
        settings.update(cx, |settings, cx| settings.set_view(key, mode, cx));
        cx.notify();
    }
}

/// The button in the title bar that creates a playlist on `shelf`, split where the shelf takes
/// more than a plain one. A window without the room for its label keeps the plus.
#[derive(IntoElement)]
struct NewPlaylistButton {
    shelf: Shelf,
    popovers: Popovers,
    on_create: Create,
}

impl NewPlaylistButton {
    fn new(
        shelf: Shelf,
        popovers: &Popovers,
        on_create: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            shelf,
            popovers: popovers.clone(),
            on_create: Box::new(on_create),
        }
    }
}

impl RenderOnce for NewPlaylistButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let labelled = Chrome::window_room(window).fits(Room::Wide);
        let more = more_playlist_items(self.shelf, cx);
        let create = Button::new("new-playlist")
            .secondary()
            .icon("icons/plus.svg")
            .map(|button| match labelled {
                true => button.label(t!("menu-new-playlist")),
                false => button.tooltip("menu-new-playlist"),
            })
            .on_click(self.on_create);
        SplitButton::new("new-playlist-more", &self.popovers, create).when(
            !more.is_empty(),
            |split| {
                split.menu(
                    "menu-new-playlist-more",
                    Menu::new("new-playlist-menu")
                        .name(t!("menu-new-playlist-more"))
                        .items(more),
                )
            },
        )
    }
}

impl Tooled for LibraryView {
    fn toolbar(&self) -> Entity<Toolbar> {
        self.toolbar.clone()
    }

    fn tools(&self, cx: &App) -> Vec<Tool> {
        let filtered = self.me.clone();
        let sorted = self.me.clone();
        let viewed = self.me.clone();

        let created = self.me.clone();
        let create = Tool::new(
            "new-playlist",
            NewPlaylistButton::new(self.lead(cx), &self.popovers, move |_, window, cx| {
                created
                    .update(cx, |view, cx| view.create_playlist(window, cx))
                    .ok();
            }),
        )
        .leading()
        .shown(self.section == Section::Playlists);

        let switchable = !self.section.listing();
        if switchable {
            self.toggled.set(self.mode());
        }
        let views = tools::views(
            &self.popovers,
            self.toggled.get(),
            move |mode, cx| {
                viewed.update(cx, |view, cx| view.set_mode(mode, cx)).ok();
            },
            cx,
        )
        .shown(switchable);

        // A section keeps its funnel while anything is narrowed, even once the axes have gone
        // with the rows, or an empty result would lock the filter that emptied it in place.
        let table = self.table(self.section);
        let filters = table.filters(cx);
        let offered = filters.iter().any(|axis| axis.offer() == Offer::Active);
        let narrowable = offered || table.narrowed(cx);
        let filters = tools::filters(
            &self.popovers,
            &self.sliders[self.section.slot()],
            filters,
            move |change, cx| {
                filtered.update(cx, |view, cx| view.filter(change, cx)).ok();
            },
            cx,
        )
        .shown(narrowable);

        let sorts = tools::sorts(
            &self.popovers,
            self.sorts(cx),
            move |key, cx| {
                sorted.update(cx, |view, cx| view.set_sort(key, cx)).ok();
            },
            cx,
        );
        vec![create, views, filters, sorts]
    }
}

impl LibraryView {
    fn filter(&mut self, change: FilterChange, cx: &mut Context<Self>) {
        self.cards_dirty = true;
        let section = self.section;
        self.table(section).filter(change, cx);
        self.persist(section, cx);
        cx.notify();
    }
}

fn deck<S: TableSource>(state: &Entity<TableState<S>>, columns: usize, cx: &App) -> Vec<DeckRow> {
    let state = state.read(cx);
    let delegate = state.delegate();
    let mut rows = Vec::new();
    let mut cards = Vec::with_capacity(columns);
    let mut group: Option<SharedString> = None;

    for display in 0..delegate.row_count() {
        let label = delegate.group(display, cx);
        match &label {
            Some(text) if group.as_ref() != Some(text) => {
                if !cards.is_empty() {
                    rows.push(DeckRow::Cards(std::mem::take(&mut cards)));
                }
                rows.push(DeckRow::Heading(display));
            }
            _ => {}
        }
        group = label;
        cards.push((display, delegate.row(display)));
        if cards.len() == columns {
            rows.push(DeckRow::Cards(std::mem::take(&mut cards)));
            cards.reserve(columns);
        }
    }
    if !cards.is_empty() {
        rows.push(DeckRow::Cards(cards));
    }

    rows
}

fn deck_key(rows: &[DeckRow], item_ix: usize) -> Option<DeckKey> {
    match rows.get(item_ix)? {
        DeckRow::Heading(display) => Some(DeckKey::Heading(*display)),
        DeckRow::Cards(cards) => cards.first().map(|(display, _)| DeckKey::Card(*display)),
    }
}

fn deck_row(rows: &[DeckRow], key: DeckKey) -> Option<usize> {
    rows.iter().position(|row| match (row, key) {
        (DeckRow::Heading(display), DeckKey::Heading(anchor)) => *display == anchor,
        (DeckRow::Cards(cards), DeckKey::Card(anchor)) => {
            cards.iter().any(|(display, _)| *display == anchor)
        }
        _ => false,
    })
}

fn head(display: usize, label: SharedString) -> AnyElement {
    Label::new(label)
        .title()
        .heading(("library-group", display), 2)
        .w_full()
        .pt_2()
        .line_height(relative(LEADING))
        .into_any_element()
}

fn head_height(window: &Window, cx: &App) -> Pixels {
    let title = px((cx.theme().text(Text::Title) / px(1.) * LEADING).round());

    snapped(head_lead(window) + title, window)
}

/// The room a letter heading keeps above its title, which `head` pads with `pt_2`.
fn head_lead(window: &Window) -> Pixels {
    snapped(window.rem_size() * 0.5, window)
}

fn deck_gap(window: &Window) -> Pixels {
    snapped(window.rem_size() * 1.5, window)
}

/// Sorts `rows` by the text `pick` reads off each item, without case, in `direction`. Each text
/// is folded once rather than in every comparison, and rows of equal text keep their order, as
/// a comparison sort by `folded` does.
fn sort_folded<T>(rows: &mut [usize], direction: Sort, items: Joined<'_, T>, pick: fn(&T) -> &str) {
    sort_folded_by(rows, direction, |row| items.get(*row).map(pick));
}

/// Sorts `rows` by the folded text `name` gives each, a row without one reading as empty.
fn sort_folded_by<'a>(
    rows: &mut [usize],
    direction: Sort,
    name: impl Fn(&usize) -> Option<&'a str>,
) {
    let descending = matches!(direction, Sort::Descending);
    ranked(rows, descending, |row| {
        text::fold(name(&row).unwrap_or_default())
    });
}

fn deck_heights(rows: &[DeckRow], tile: Pixels, heading: Pixels) -> Vec<Pixels> {
    rows.iter()
        .map(|row| match row {
            DeckRow::Heading(_) => heading,
            DeckRow::Cards(_) => tile,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songs_and_the_pin_share_controls_only_for_a_favorites_only_list() {
        use state::PinOrigin as _;
        let pin = Pin::liked().plays().unwrap();
        let streaming = [Track::default()];
        let local = [Track::default()];
        let catalog = Shape::Catalog(music::Catalog::Fixed);
        for (shape, count, shared) in [
            (Shape::Saved, 0, true),
            (Shape::Saved, 1, false),
            (catalog, 0, false),
            (catalog, 1, false),
        ] {
            let local = &local[..count];
            let songs = origin(Section::Songs, shape, &streaming, local);
            assert_eq!(origin(Section::LikedSongs, shape, &streaming, local), pin);
            assert_eq!(
                songs,
                if shared {
                    Origin::favorites()
                } else {
                    Origin::saved()
                }
            );
            for (playing, button) in [(&songs, &pin), (&pin, &songs)] {
                for active in [true, false] {
                    let status = PlaybackStatus {
                        track: None,
                        control: Some(active),
                        origin: Some(playing.clone()),
                        awaited: None,
                    };
                    assert_eq!(status.playing_from(button), shared.then_some(active));
                }
            }
        }
    }

    #[test]
    fn favorites_start_instead_of_toggling_a_mixed_songs_queue() {
        use logic::queue::Order;
        use state::{PinOrigin as _, PlaybackStatus};

        let favorite = Track {
            id: Some(TrackId::Provider("favorite".into())),
            playable: true,
            ..Track::default()
        };
        let local = [Track {
            id: Some(TrackId::Local("/music/local.flac".into())),
            playable: true,
            ..Track::default()
        }];
        let streaming = [favorite];
        let songs = origin(Section::Songs, Shape::Saved, &streaming, &local);
        let liked = origin(Section::LikedSongs, Shape::Saved, &streaming, &local);
        let mut queue = Order::new(false);
        queue.start(
            Joined::new(&streaming, &local).to_vec(),
            0,
            Some(songs.clone()),
        );
        assert_eq!(queue.upcoming().len(), 1);
        let status = |queue: &Order<Origin>| PlaybackStatus {
            track: queue.current().and_then(|track| track.id.clone()),
            control: Some(true),
            origin: queue.origin().cloned(),
            awaited: None,
        };
        assert_eq!(status(&queue).playing_from(&songs), Some(true));
        assert_eq!(status(&queue).playing_from(&liked), None);
        queue.start(streaming.to_vec(), 0, Some(liked));
        assert_eq!(queue.upcoming().len(), 0);
        assert_eq!(status(&queue).playing_from(&songs), None);
        assert_eq!(
            status(&queue).playing_from(&Pin::liked().plays().unwrap()),
            Some(true)
        );
        let mut paused = status(&queue);
        paused.control = Some(false);
        assert_eq!(
            paused.playing_from(&state::Origin::favorites()),
            Some(false)
        );
        assert_eq!(paused.playing_from(&songs), None);
        assert_eq!(
            origin(Section::Songs, Shape::Saved, &[], &local),
            Origin::local()
        );
    }

    #[test]
    fn card_anchor_follows_a_repacked_row() {
        let before = vec![
            DeckRow::Cards(vec![(0, 10), (1, 11)]),
            DeckRow::Cards(vec![(2, 12), (3, 13)]),
        ];
        let after = vec![
            DeckRow::Cards(vec![(0, 10)]),
            DeckRow::Cards(vec![(1, 11)]),
            DeckRow::Cards(vec![(2, 12)]),
            DeckRow::Cards(vec![(3, 13)]),
        ];

        let anchor = deck_key(&before, 1).unwrap();

        assert_eq!(anchor, DeckKey::Card(2));
        assert_eq!(deck_row(&after, anchor), Some(2));
    }

    #[test]
    fn heading_anchor_survives_a_repack() {
        let rows = vec![DeckRow::Heading(0), DeckRow::Cards(vec![(0, 10), (1, 11)])];

        let anchor = deck_key(&rows, 0).unwrap();

        assert_eq!(anchor, DeckKey::Heading(0));
        assert_eq!(deck_row(&rows, anchor), Some(0));
    }
}
