use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, Pixels, Point, Render, ScrollHandle, SharedString,
    WeakEntity, Window, div,
};
use i18n::t;
use music::ItemId;
use router::{Destination, LibraryTab, navigate, replace};
use state::{
    AppSettings, DownloadsChanged, Folder, Library, Network, Playback, PlaylistShuffle,
    PlaylistShuffleEvent, Shelf, Sonora,
};
use ui::{
    ActiveTheme as _, Button, Card, Deck, FilterChange, Listing as _, MIN_CONTENT, Menu, MenuItem,
    Mode, Picker, PinKind, Popovers, Scrollbar, TableDelegate, TableEvent, TableState, Vacancy,
};

use crate::chrome::tools::{self, Sliders};
use crate::chrome::{Chrome, Searchable, Tool, Toolbar, Tooled};
use crate::shared::album_grid::CardGrid;
use crate::shared::card_deck::{self, DeckRow};
use crate::shared::cards;
use crate::shared::hero::{HeroMetaStrip, PageHero};
use crate::shared::menus::ItemMenu;
use crate::shared::page::Page;
use crate::shared::shelved::routed;
use crate::shared::stage::Stage;
use crate::shared::table_memory::TableMemory;
use crate::shared::tracks::{PlaybackStatus, playback_status};

use super::library::playlists::{PlaylistRow, PlaylistSource};

/// The setting key for the folder view's layout and list/grid mode.
const VIEW: &str = "folder";
/// Columns that stay in the folder table's right-click menu.
const PINNED: [&str; 3] = ["cover", "title", "name"];
/// How many folder links a trail shows before the oldest fold into its overflow menu.
const TRAIL_LEVELS: usize = 4;

/// One folder of playlists: the folders and playlists directly inside it, with the same card
/// grid and table controls as the library's playlists page, a Shuffle over everything below it,
/// and a hero that leads back up its folder path.
pub(crate) struct FolderView {
    library: Entity<Library>,
    playback: Entity<Playback>,
    shuffle: Entity<PlaylistShuffle>,
    settings: Entity<AppSettings>,
    scrollbar: Entity<Scrollbar>,
    card_scrollbar: Entity<Scrollbar>,
    id: Option<ItemId>,
    table: Entity<TableState<PlaylistSource>>,
    toolbar: Entity<Toolbar>,
    popovers: Popovers,
    sliders: Sliders,
    playback_status: PlaybackStatus,
    /// The route visit on which Shuffle was pressed, so its delayed result opens only while
    /// the listener is still on that page.
    shuffle_visit: Option<u64>,
    cards_dirty: bool,
    card_columns: usize,
    card_rows: Rc<[DeckRow]>,
    me: WeakEntity<Self>,
}

impl FolderView {
    pub(crate) fn new(
        library: Entity<Library>,
        playback: Entity<Playback>,
        shuffle: Entity<PlaylistShuffle>,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = Sonora::global(cx).settings.clone();
        let id = cx.entity_id();
        cx.observe(&library, |this, _, cx| {
            if this.left_if_gone(cx) {
                return;
            }
            this.reload(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&playback, |this, playback, cx| {
            if !this.playback_status.changed(&playback, cx) {
                return;
            }
            this.table.update(cx, |table, cx| table.refresh(cx));
            cx.notify();
        })
        .detach();
        cx.observe(&shuffle, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&shuffle, |this, _, event, cx| match event {
            PlaylistShuffleEvent::Opened(id) => {
                let stays = this
                    .shuffle_visit
                    .take()
                    .is_some_and(|visit| visit == router::trail(cx).read(cx).visit());
                if stays {
                    navigate(Destination::Playlist(id.text().into()), cx);
                }
            }
        })
        .detach();
        cx.observe(&settings, |this, _, cx| {
            this.cards_dirty = true;
            cx.notify();
        })
        .detach();
        cx.observe(&Network::global(cx), |this, _, cx| {
            this.reload(cx);
            cx.notify();
        })
        .detach();
        let downloads = Sonora::global(cx).downloads.clone();
        cx.subscribe(&downloads, |this, _, _: &DownloadsChanged, cx| {
            if this.table.narrowed(cx) || Network::offline(cx) {
                this.reload(cx);
            }
            cx.notify();
        })
        .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();

        let scrollbar = cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id));
        let card_scrollbar = cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id));
        let table = cx.new(|cx| {
            let menu_scrollbar = cx.new(|_| Scrollbar::inset().watching(id));
            let menu = ItemMenu::new(menu_scrollbar, cx);
            let source = PlaylistSource::shelved(library.clone(), playback.clone(), menu);
            let mut delegate =
                TableDelegate::new(source, MIN_CONTENT, cx).with_column_menu(&PINNED);
            delegate.set_layout(settings.read(cx).table(VIEW), cx);
            TableState::new(delegate, cx).follow(&scrollbar, cx)
        });
        cx.subscribe(&table, |this, _, event, cx| match event {
            TableEvent::DoubleClicked(display) | TableEvent::Activated(display) => {
                this.open_row(*display, cx)
            }
            _ => {
                this.cards_dirty = true;
                this.persist(cx);
                cx.notify();
            }
        })
        .detach();

        let current_playback = playback_status(&playback, cx);
        let me = cx.entity();
        let toolbar = Toolbar::searchable(&me, cx);
        Self {
            library,
            playback,
            shuffle,
            settings,
            scrollbar,
            card_scrollbar,
            id: None,
            table,
            toolbar,
            popovers: Popovers::default(),
            sliders: Sliders::default(),
            playback_status: current_playback,
            shuffle_visit: None,
            cards_dirty: true,
            card_columns: 0,
            card_rows: Rc::from([]),
            me: me.downgrade(),
        }
    }

    /// Shows the folder `id`, the text form its route carries, from the top.
    pub(crate) fn open(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = routed(id);
        if self.id.as_ref() == Some(&id) {
            self.left_if_gone(cx);
            return;
        }
        self.id = Some(id.clone());
        self.shuffle_visit = None;
        self.scrollbar
            .read(cx)
            .scroll()
            .set_offset(Point::default());
        self.card_scrollbar
            .read(cx)
            .scroll()
            .set_offset(Point::default());
        self.table.update(cx, |table, cx| {
            table.delegate_mut().source_mut().set_folder(Some(id));
            table.delegate_mut().clear_selection();
            table.rebuild(cx);
        });
        if self.left_if_gone(cx) {
            return;
        }
        self.restore_memory(cx);
        cx.notify();
    }

    fn folder<'a>(&self, cx: &'a App) -> Option<&'a Folder> {
        let id = self.id.as_ref()?;
        self.library.read(cx).outline(Shelf::of(id)).folder(id)
    }

    /// Returns to the playlist list when the folder on show has disappeared from the library,
    /// as when removing its last playlist makes the folder empty. A folder still on its way
    /// stays on screen while the outline loads.
    fn left_if_gone(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.id.clone() else {
            return false;
        };
        if router::trail(cx).read(cx).current() != Destination::Folder(id.text().into()) {
            return false;
        }
        let (arriving, present) = {
            let library = self.library.read(cx);
            (
                library.outlining(Shelf::of(&id), cx),
                library.outline(Shelf::of(&id)).folder(&id).is_some(),
            )
        };
        if arriving || present {
            return false;
        }
        replace(Destination::Library(LibraryTab::Playlists), cx);
        true
    }

    fn memory_key(&self, cx: &App) -> String {
        let Some(id) = &self.id else {
            return VIEW.to_owned();
        };
        let owner = Sonora::global(cx)
            .session
            .read(cx)
            .slug_for(id)
            .unwrap_or_default();
        let shelf = match Shelf::of(id).local() {
            true => "local",
            false => "streaming",
        };
        format!("{VIEW}:{shelf}:{owner}:{id}")
    }

    fn restore_memory(&mut self, cx: &mut Context<Self>) {
        let key = self.memory_key(cx);
        let sorting = TableMemory::of(&key).sorting(&self.settings, cx);
        self.table.clone().set_sorting(sorting, cx);
        self.table.filter(FilterChange::Reset, cx);
        TableMemory::of(&key).restore(&self.settings, &self.table, cx);
        self.table.update(cx, |table, cx| table.rebuild(cx));
        self.cards_dirty = true;
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            let marked_rows = delegate.marked();
            let selected_row = delegate.selected();
            let anchor_row = delegate.anchor();
            let (marked, selected, anchor) = {
                let source = delegate.source_mut();
                let marked_keys: Vec<PlaylistRow> = marked_rows
                    .into_iter()
                    .filter_map(|row| source.row_key(row, cx))
                    .collect();
                let selected_key = selected_row.and_then(|row| source.row_key(row, cx));
                let anchor_key = anchor_row.and_then(|row| source.row_key(row, cx));
                source.invalidate();
                (
                    marked_keys
                        .iter()
                        .filter_map(|key| source.row_of(key, cx))
                        .collect::<Vec<_>>(),
                    selected_key.as_ref().and_then(|key| source.row_of(key, cx)),
                    anchor_key.as_ref().and_then(|key| source.row_of(key, cx)),
                )
            };
            delegate.set_selection(marked, selected, anchor);
            table.rebuild(cx);
        });
        let key = self.memory_key(cx);
        TableMemory::of(&key).restore(&self.settings, &self.table, cx);
        self.cards_dirty = true;
    }

    fn persist(&mut self, cx: &mut Context<Self>) {
        let key = self.memory_key(cx);
        let memory = TableMemory {
            layout: VIEW,
            sort: &key,
        };
        memory.store(&self.settings, &self.table, cx);
    }

    fn filter(&mut self, change: FilterChange, cx: &mut Context<Self>) {
        let reset = matches!(change, FilterChange::Reset);
        self.table.filter(change, cx);
        self.persist(cx);
        if reset {
            // Axes unavailable right now, such as Downloaded offline, are absent from the table
            // and would otherwise survive its store.
            let key = self.memory_key(cx);
            self.settings.update(cx, |settings, cx| {
                settings.set_filters(&key, Default::default(), cx)
            });
        }
        self.cards_dirty = true;
        cx.notify();
    }

    fn mode(&self, cx: &App) -> Mode {
        self.settings.read(cx).view_or(VIEW, Mode::Grid)
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.settings.update(cx, |settings, cx| {
            settings.set_view(VIEW, mode, cx);
        });
        self.cards_dirty = true;
        cx.notify();
    }

    fn set_sort(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.table.clone().cycle_sort(key, cx);
        self.persist(cx);
        self.cards_dirty = true;
        cx.notify();
    }

    fn open_row(&mut self, display: usize, cx: &mut Context<Self>) {
        let opened = {
            let state = self.table.read(cx);
            let delegate = state.delegate();
            let row = delegate.row(display);
            let source = delegate.source();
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

    fn header(&self, folder: &Folder, cx: &App) -> PageHero {
        let library = self.library.read(cx);
        let outline = library.outline(Shelf::of(&folder.id));
        let path = outline.path(&folder.id);
        let inside: Vec<ItemId> = outline
            .playlists_in(&folder.id)
            .into_iter()
            .filter(|id| library.playlist(id).is_some())
            .cloned()
            .collect();

        let mut strip = HeroMetaStrip::new();
        if let [above @ .., _] = path.as_slice()
            && !above.is_empty()
        {
            strip = strip.fitted_item(trail(above, &self.popovers, cx));
        }
        let pin = cards::folder_pin(folder, cx);

        PageHero::new("folder-hero", folder.name.clone())
            .cover(pin.cover.clone())
            .fallback(PinKind::Folder.icon())
            .glyph(PinKind::Folder.icon())
            .accent()
            .when(Stage::shown(cx), PageHero::shadowed)
            .eyebrow(t!("kind-folder"))
            .pin(Some(pin))
            .meta(strip.text(cards::holding(folder, cx)))
            .action(self.shuffle_button(inside))
    }

    /// Starts a random playlist in the folder's subtree, shuffled. The button waits while a
    /// folder with no playlists below it is shown.
    fn shuffle_button(&self, inside: Vec<ItemId>) -> AnyElement {
        let shuffle = self.shuffle.clone();
        let view = self.me.clone();
        div()
            .flex()
            .child(
                Button::new("folder-shuffle")
                    .label(t!("player-shuffle"))
                    .icon("icons/shuffle.svg")
                    .primary()
                    .disabled(inside.is_empty())
                    .on_click(move |_, _, cx| {
                        let visit = router::trail(cx).read(cx).visit();
                        view.update(cx, |view, cx| {
                            view.shuffle_visit = Some(visit);
                            cx.notify();
                        })
                        .ok();
                        let inside = inside.clone();
                        shuffle.update(cx, |shuffle, cx| shuffle.play(inside, cx));
                    }),
            )
            .into_any_element()
    }

    fn playlist_card(
        &self,
        display: usize,
        row: usize,
        tile: Pixels,
        cx: &App,
    ) -> Option<AnyElement> {
        let state = self.table.read(cx);
        let delegate = state.delegate();
        let source = delegate.source();
        let total = delegate.row_count();
        if let Some(folder) = source.folder_at(row, cx) {
            let id = SharedString::from(format!("folder-folder-{}", folder.id));
            return Some(
                cards::folder_card(id, &folder, &self.playback, cx)
                    .tile(tile)
                    .flat()
                    .aria_position_in_set(display + 1)
                    .aria_size_of_set(total)
                    .into_any_element(),
            );
        }
        let playlist = source.at(row, cx)?;
        let title = source.title(&playlist, cx);
        let local = source.marks_local(cx) && Shelf::of(&playlist.id).local();
        let id = SharedString::from(format!("folder-playlist-{}", playlist.id));
        let card = match Shelf::of(&playlist.id).local() {
            true => cards::imported_playlist_card_named(
                id,
                &playlist,
                title.as_ref(),
                &self.playback,
                cx,
            ),
            false => cards::playlist_card_named(id, &playlist, title.as_ref(), &self.playback, cx),
        };
        Some(
            card.map(|card| cards::marked_local(card, local))
                .tile(tile)
                .flat()
                .aria_position_in_set(display + 1)
                .aria_size_of_set(total)
                .into_any_element(),
        )
    }
}

impl Render for FolderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pad = cx.theme().metrics.inset;
        let folder = self.folder(cx).cloned();
        let shelf = self.id.as_ref().map(Shelf::of);
        let arriving = shelf.is_some_and(|shelf| self.library.read(cx).outlining(shelf, cx));
        let mode = self.mode(cx);

        let body = match folder.as_ref() {
            None if arriving => Page::new("folder-page", &self.scrollbar)
                .py(pad)
                .child(
                    div()
                        .px(pad)
                        .child(PageHero::new("folder-hero", "").pending(true)),
                )
                .into_any_element(),
            None => Page::new("folder-page", &self.scrollbar)
                .py(pad)
                .child(
                    div()
                        .px(pad)
                        .child(Vacancy::new(t!("folder-missing")).icon(PinKind::Folder.icon())),
                )
                .into_any_element(),
            Some(folder) if folder.entries.is_empty() => Page::new("folder-page", &self.scrollbar)
                .py(pad)
                .child(
                    div()
                        .px(pad)
                        .flex()
                        .flex_col()
                        .gap_6()
                        .child(self.header(folder, cx))
                        .child(Vacancy::new(t!("folder-empty")).icon(PinKind::Folder.icon())),
                )
                .into_any_element(),
            Some(folder) if mode == Mode::List => Page::new("folder-page", &self.scrollbar)
                .hold()
                .pt(pad)
                .pb(pad)
                .sticky_header(
                    Stage::backdrop(&self.scrollbar).accent(),
                    self.header(folder, cx),
                    window,
                    cx,
                )
                .table(&self.table)
                .into_any_element(),
            Some(folder) => {
                let row_count = self.table.read(cx).delegate().row_count();
                if row_count == 0 {
                    Page::new("folder-page", &self.scrollbar)
                        .py(pad)
                        .child(
                            div()
                                .px(pad)
                                .flex()
                                .flex_col()
                                .gap_6()
                                .child(self.header(folder, cx))
                                .child(
                                    Vacancy::new(t!("library-no-matches"))
                                        .spoken("library-no-matches"),
                                ),
                        )
                        .into_any_element()
                } else {
                    let room = Page::framed_width(window, cx);
                    let layout = CardGrid::layout(room, window, cx);
                    let columns = layout.columns.max(1);
                    if self.card_columns != columns {
                        self.card_columns = columns;
                        self.cards_dirty = true;
                    }
                    if self.cards_dirty {
                        self.card_rows = card_deck::deck(&self.table, columns, cx).into();
                        self.cards_dirty = false;
                    }
                    let gap = card_deck::deck_gap(window);
                    let tile = Card::tile_height(layout.card, window, cx);
                    let heading = card_deck::head_height(window, cx);
                    let heights = card_deck::deck_heights(&self.card_rows, tile, heading);
                    let rows = self.card_rows.clone();
                    let view = self.me.clone();
                    let deck = Deck::new("folder-deck").rows(heights).gap(gap).draw(
                        move |index, _, cx| {
                            let Some(row) = rows.get(index) else {
                                return div().into_any_element();
                            };
                            let Some(view) = view.upgrade() else {
                                return div().into_any_element();
                            };
                            match row {
                                DeckRow::Heading(display) => {
                                    let label =
                                        view.read(cx).table.read(cx).delegate().group(*display, cx);
                                    div()
                                        .px(pad)
                                        .children(
                                            label.map(|label| card_deck::head(*display, label)),
                                        )
                                        .into_any_element()
                                }
                                DeckRow::Cards(cards) => {
                                    let grid = CardGrid::new(layout).children(
                                        cards.iter().filter_map(|&(display, row)| {
                                            let view = view.read(cx);
                                            view.playlist_card(display, row, layout.card, cx)
                                        }),
                                    );
                                    div().px(pad).child(grid).into_any_element()
                                }
                            }
                        },
                    );
                    Page::new("folder-page", &self.card_scrollbar)
                        .hold()
                        .pt(pad)
                        .pb(pad)
                        .sticky_header(
                            Stage::backdrop(&self.card_scrollbar).accent(),
                            self.header(folder, cx),
                            window,
                            cx,
                        )
                        .child(deck)
                        .into_any_element()
                }
            }
        };

        div().relative().size_full().child(body).into_any_element()
    }
}

impl Searchable for FolderView {
    fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_query(query, cx);
            table.refresh(cx);
        });
        self.cards_dirty = true;
        cx.notify();
    }

    fn hint() -> SharedString {
        "filter-folder".into()
    }
}

impl Tooled for FolderView {
    fn toolbar(&self) -> Entity<Toolbar> {
        self.toolbar.clone()
    }

    fn tools(&self, cx: &App) -> Vec<Tool> {
        let filtered = self.me.clone();
        let sorted = self.me.clone();
        let viewed = self.me.clone();
        let mode = self.mode(cx);
        let views = tools::views(&self.popovers, mode, move |mode, cx| {
            viewed.update(cx, |view, cx| view.set_mode(mode, cx)).ok();
        });
        let filters = self.table.filters(cx);
        let narrowable = !filters.is_empty() || self.table.narrowed(cx);
        let filters = tools::filters(
            &self.popovers,
            &self.sliders,
            filters,
            move |change, cx| {
                filtered.update(cx, |view, cx| view.filter(change, cx)).ok();
            },
            cx,
        )
        .shown(narrowable);
        let sorts = tools::sorts(
            &self.popovers,
            self.table.sortables(cx),
            move |key, cx| {
                sorted.update(cx, |view, cx| view.set_sort(key, cx)).ok();
            },
            cx,
        );
        vec![views, filters, sorts]
    }
}

/// The folders above the one on show, outermost first, each a way back up. A deep path keeps its
/// last four folders on the line and gathers the older ones in an overflow menu, and each name
/// ellipsizes rather than pushing the metadata after it out of the hero.
pub(crate) fn trail(path: &[&Folder], popovers: &Popovers, cx: &App) -> AnyElement {
    let theme = *cx.theme();
    let hidden = path.len().saturating_sub(TRAIL_LEVELS);
    let (above, shown) = path.split_at(hidden);
    if shown.is_empty() {
        return div().into_any_element();
    }
    let link = |step: &Folder| -> AnyElement {
        let opened = SharedString::from(step.id.text());
        let name = SharedString::from(step.name.clone());
        div()
            .id(SharedString::from(format!("folder-trail-{}", step.id)))
            .role(Role::Link)
            .aria_label(name.clone())
            .min_w_0()
            .truncate()
            .focusable()
            .tab_index(0)
            .focus_visible(move |style| style.text_color(theme.primary))
            .cursor_pointer()
            .hover(move |style| style.text_color(theme.foreground))
            .child(ui::ClippedText::new("name", name))
            .on_click(move |_, _, cx| navigate(Destination::Folder(opened.clone()), cx))
            .into_any_element()
    };
    let mut row = div().flex().items_center().gap_1().min_w_0();
    if !above.is_empty() {
        let menu =
            Menu::new("folder-trail-menu").items(above.iter().enumerate().map(|(place, step)| {
                let opened = SharedString::from(step.id.text());
                let name = SharedString::from(step.name.clone());
                MenuItem::new(("folder-trail-menu-item", place), name)
                    .on_click(move |_, _, cx| navigate(Destination::Folder(opened.clone()), cx))
            }));
        row = row
            .child(
                div().flex_none().child(
                    Picker::icon("folder-trail-overflow", popovers, "icons/ellipsis.svg")
                        .tooltip("folder-trail-more")
                        .menu(menu),
                ),
            )
            .child(div().flex_none().child("/"));
    }
    for (place, step) in shown.iter().enumerate() {
        if place > 0 {
            row = row.child(div().flex_none().child("/"));
        }
        row = row.child(link(step));
    }
    row.into_any_element()
}
