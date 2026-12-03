use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, DragMoveEvent, Entity, MouseButton, MouseDownEvent, Pixels, Point,
    Render, ScrollHandle, SharedString, WeakEntity, Window, div,
};
use i18n::t;
use music::Track;
use state::{Listed, Playback, RadioStations, Sonora};
use ui::{
    ActiveTheme as _, Button, Card, DraggedPin, Flight, Listing as _, Menu, MenuItem, Mode,
    Pinnable as _, Popovers, Popup, Scrollbar, Scroller, Spot, TableDelegate, TableEvent,
    TableState, snapped, table, vacant,
};

use crate::chrome::{Chrome, Searchable, Tool, Toolbar, Tooled, tools};
use crate::shared::album_grid::CardGrid;
use crate::shared::blend::Joined;
use crate::shared::cards::track_status;
use crate::shared::cells::{self, Showing};
use crate::shared::hero::{HeroMetaStrip, PageHero};
use crate::shared::page;
use crate::shared::pins::Pinned as _;
use crate::shared::station_editor::{StationEdit, StationEditor};
use crate::shared::station_menu::{export, station_menu};
use crate::shared::tracks::{STATION_COLUMNS, TrackSource, Tracks};

/// The key the page's choice of cards or list is kept under.
const VIEW: &str = "radio";

/// How faint the slot a dragged card would land in draws, so the card under the pointer reads
/// as the one moving.
const DRAGGED: f32 = 0.35;

/// The list a dragged card names as where it came from, so only a card moves along the grid.
const CARDS: &str = "radio-cards";

/// The stations the page shows, in order, as the queue a station starts.
type Dial = Rc<Vec<Track>>;

/// Every station as a track, for the list, which is the track table with a station's columns.
struct StationTracks(Entity<RadioStations>);

impl Tracks for StationTracks {
    fn tracks<'a>(&self, cx: &'a App) -> Joined<'a, Track> {
        self.0.read(cx).tracks().into()
    }

    fn is_loading(&self, cx: &App) -> bool {
        self.0.read(cx).is_loading()
    }
}

/// The Radio page: every station Sonora and the signed-in server keep, as cards or as a list.
/// Pressing a station tunes in to it, and the page's own menu adds, imports and exports them.
pub(crate) struct RadioView {
    stations: Entity<RadioStations>,
    playback: Entity<Playback>,
    /// What the cards and rows last drew of playback, so a change they do not show leaves the
    /// page be.
    showing: Showing,
    scrollbar: Entity<Scrollbar>,
    /// The list, as the track table every song list uses.
    table: Entity<TableState<TrackSource>>,
    width: Pixels,
    toolbar: Entity<Toolbar>,
    popovers: Popovers,
    query: String,
    /// The stations the filter lets through, in order, and the same as the tracks they queue.
    /// Both are sifted again when the stations or the filter change, not on every frame.
    shown: Rc<Vec<Listed>>,
    dial: Dial,
    /// The station whose menu is open and where the pointer opened it.
    menu: Option<(Listed, Point<Pixels>)>,
    /// Where the page's own menu was opened, on the space around the stations.
    background: Option<Point<Pixels>>,
    /// A card being dragged to a new place: where it was and the slot it would land in, which
    /// the grid shows it in until the drop keeps it there.
    dragging: Option<(usize, usize)>,
    me: WeakEntity<Self>,
}

impl RadioView {
    pub(crate) fn new(
        playback: Entity<Playback>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stations = Sonora::global(cx).radio_stations.clone();
        let width = page::bleed_width(window, cx);
        let id = cx.entity_id();
        let scrollbar = cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id));
        let table = cx.new(|cx| {
            let menu = cx.new(|_| Scrollbar::inset().watching(id));
            let source = TrackSource::new(
                STATION_COLUMNS,
                StationTracks(stations.clone()),
                playback.clone(),
                menu,
                cx,
            )
            .stations()
            .table(cx.weak_entity());
            TableState::new(TableDelegate::new(source, width, cx), cx).follow(&scrollbar, cx)
        });

        cx.observe(&stations, |this, _, cx| {
            this.sift(cx);
            this.table.rebuild(cx);
            cx.notify();
        })
        .detach();
        let showing = Showing::of(&playback, [], cx);
        cx.observe(&playback, |this, playback, cx| {
            let current = Showing::of(&playback, [], cx);
            if this.showing == current {
                return;
            }
            this.showing = current;
            this.table.refresh(cx);
            cx.notify();
        })
        .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&table, |this, _, event, cx| match event {
            TableEvent::DoubleClicked(display) => {
                page::play(&this.table, &this.playback, *display, cx);
            }
            TableEvent::Activated(display) => {
                page::play_or_toggle(&this.table, &this.playback, *display, cx);
            }
            TableEvent::Moved { from, to } => {
                let (from, to) = (*from, *to);
                this.stations
                    .update(cx, |stations, cx| stations.move_station(from, to, cx));
                // the moved row stays picked, so the next keyboard move carries it on
                this.table.update(cx, |table, cx| {
                    table.delegate_mut().select(to);
                    cx.notify();
                });
            }
            _ => {}
        })
        .detach();

        let mut view = Self {
            stations,
            playback,
            showing,
            scrollbar,
            table,
            width,
            toolbar: Toolbar::searchable(&cx.entity(), cx),
            popovers: Popovers::default(),
            query: String::new(),
            shown: Rc::default(),
            dial: Rc::default(),
            menu: None,
            background: None,
            dragging: None,
            me: cx.weak_entity(),
        };
        view.sift(cx);
        view
    }

    /// Reads the stations again, for Refresh.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.stations.update(cx, |stations, cx| stations.reload(cx));
    }

    pub(crate) fn is_loading(&self, cx: &App) -> bool {
        self.stations.read(cx).is_loading()
    }

    /// Whether the stations show as cards or as a list. Cards until the listener picks.
    fn mode(&self, cx: &App) -> Mode {
        Sonora::global(cx)
            .settings
            .read(cx)
            .view_or(VIEW, Mode::Grid)
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        Sonora::global(cx)
            .settings
            .clone()
            .update(cx, |settings, cx| settings.set_view(VIEW, mode, cx));
        cx.notify();
    }

    /// Keeps the stations whose name or address holds what the toolbar's filter holds, and
    /// the tracks they queue.
    fn sift(&mut self, cx: &App) {
        let query = self.query.trim().to_lowercase();
        let shown: Vec<Listed> = self
            .stations
            .read(cx)
            .stations()
            .iter()
            .filter(|listed| {
                query.is_empty()
                    || listed.station.name.to_lowercase().contains(&query)
                    || listed.station.address.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();
        self.dial = dial_of(&shown);
        self.shown = Rc::new(shown);
    }

    /// The page's hero, with New station and, once there are stations, Export beside it.
    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.stations.read(cx).stations().len();
        let exportable = self.stations.read(cx).any();

        PageHero::new("radio-hero", t!("nav-radio"))
            .fallback("icons/radio.svg")
            .accent()
            .meta(HeroMetaStrip::new().text(t!("count-stations", count = count)))
            .actions(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("radio-create")
                            .outline()
                            .icon("icons/plus.svg")
                            .label(t!("station-create"))
                            .on_click(|_, window, cx| {
                                StationEditor::open(StationEdit::Create, window, cx)
                            }),
                    )
                    .when(exportable, |actions| {
                        actions.child(
                            Button::new("radio-export")
                                .outline()
                                .icon("icons/upload.svg")
                                .tooltip("stations-export")
                                .on_click(|_, _, cx| export(cx)),
                        )
                    }),
            )
            .into_any_element()
    }

    /// What stands in for the stations when there are none to show, or `None` while they load.
    fn note(&self, shown: usize, cx: &App) -> Option<SharedString> {
        let stations = self.stations.read(cx);
        let shown = match self.mode(cx) {
            Mode::Grid => shown,
            Mode::List => self.table.row_count(cx),
        };
        match () {
            _ if shown > 0 => None,
            _ if stations.is_loading() => None,
            _ if stations.error().is_some() => Some(t!("stations-not-loaded")),
            _ if !self.query.trim().is_empty() => Some(t!("library-no-matches")),
            _ => Some(t!("stations-empty")),
        }
    }

    /// One station as a card or a row. Pressing it tunes in with the stations shown queued around
    /// it, and its play control stops and resumes it once it is the one playing.
    fn card(&self, listed: &Listed, index: usize, dial: &Dial, cx: &App) -> Card {
        let count = dial.len();
        let theme = *cx.theme();
        let track = listed.station.track();
        let (current, playing) = track_status(&track, &self.playback, cx);
        let tint = match current {
            true => theme.primary,
            false => theme.foreground,
        };
        let caption = listed.station.caption().unwrap_or_default().to_owned();
        let (toggled, started) = (self.playback.clone(), self.playback.clone());
        let (first, again) = (dial.clone(), dial.clone());
        let me = self.me.clone();
        let (aimed, dropped) = (me.clone(), me.clone());
        let opened = listed.clone();
        // Stations move only in their own order, which a filter hides part of
        let movable = self.query.trim().is_empty();
        let held = self.dragging.is_some_and(|(_, to)| to == index);
        let pin = track.pin();

        Card::new(
            SharedString::from(format!("radio-station-{}", listed.key())),
            SharedString::from(listed.station.name.clone()),
        )
        .cover(listed.station.cover.clone())
        .fallback("icons/radio.svg")
        .tint(tint)
        .hint()
        .stops()
        .when(!caption.is_empty(), |card| {
            card.description(caption.clone())
                .meta(SharedString::from(caption))
        })
        .play(playing, move |_, _, cx| match current {
            true => toggled.update(cx, |playback, cx| playback.toggle_play(cx)),
            false => tune(&toggled, &first, index, cx),
        })
        .press(move |_, _, cx| tune(&started, &again, index, cx))
        .menu(move |event, _, cx| {
            let opened = opened.clone();
            let at = event.position;
            me.update(cx, |view, cx| {
                view.menu = Some((opened, at));
                view.background = None;
                cx.notify();
            })
            .ok();
        })
        .aria_position_in_set(index + 1)
        .aria_size_of_set(count)
        .when(held, |card| card.opacity(DRAGGED))
        .when_some(pin, |card, pin| match movable {
            true => card
                .pin_from(pin, Spot::new(CARDS, index))
                .on_drag_move(move |event: &DragMoveEvent<DraggedPin>, _, cx| {
                    let Some(spot) = event.drag(cx).spot(CARDS) else {
                        return;
                    };
                    if !event.bounds.contains(&event.event.position) {
                        return;
                    }
                    aimed
                        .update(cx, |view, cx| view.aim(spot.index, index, cx))
                        .ok();
                })
                .on_drop(move |dragged: &DraggedPin, _, cx| {
                    if dragged.spot(CARDS).is_none() {
                        return;
                    }
                    dropped.update(cx, |view, cx| view.land(cx)).ok();
                }),
            false => card.pin(pin),
        })
    }

    /// Shows the card dragged from `from` in the slot at `index`, where a drop would leave it.
    fn aim(&mut self, from: usize, index: usize, cx: &mut Context<Self>) {
        let aimed = Some((from, index));
        if self.dragging != aimed {
            self.dragging = aimed;
            cx.notify();
        }
    }

    /// Keeps the dragged card where the grid shows it.
    fn land(&mut self, cx: &mut Context<Self>) {
        let Some((from, to)) = self.dragging.take() else {
            return;
        };
        self.stations
            .update(cx, |stations, cx| stations.move_station(from, to, cx));
        cx.notify();
    }

    /// The stations as cards in rows. While `moving`, a card that a drag pushed to another slot
    /// slides there rather than jumping.
    fn cards(
        &self,
        shown: &[Listed],
        dial: &Dial,
        moving: bool,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let inset = cx.theme().metrics.inset;
        let room = cells::content_width(window, page::reserved(inset), cx);
        let layout = CardGrid::layout(room, window);
        let rows = shown
            .chunks(layout.columns)
            .enumerate()
            .map(|(row, chunk)| {
                CardGrid::new(layout)
                    .children(chunk.iter().enumerate().map(|(column, listed)| {
                        let card = self
                            .card(listed, row * layout.columns + column, dial, cx)
                            .tile(layout.card)
                            .flat();
                        // Rows carry no id, so a card keeps its flight across them
                        Flight::new(
                            SharedString::from(format!("radio-flight-{}", listed.key())),
                            card,
                        )
                        .unscaled()
                        .follows(moving)
                        .into_any_element()
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        div()
            .id("radio-stations")
            .role(Role::List)
            .aria_label(t!("nav-radio"))
            .flex()
            .flex_col()
            .px(inset)
            .gap(snapped(window.rem_size() * 1.5, window))
            .children(rows)
            .into_any_element()
    }
}

impl Render for RadioView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.table.claim(cx);
        let inset = cx.theme().metrics.inset;
        let framed = page::framed(window, cx);
        let width = page::bleed_width(window, cx);
        if (width - self.width).abs() >= gpui::px(0.5) {
            self.width = width;
            self.table.set_width(width, cx);
        }
        let viewport = match framed {
            true => page::past_border(page::viewport(&self.scrollbar, inset, window, cx)),
            false => page::viewport(&self.scrollbar, inset, window, cx),
        };
        self.table
            .update(cx, |table, _| table.set_viewport(viewport));

        // The frame a drag ends in still flies, so a card let go outside the grid slides home
        let moving = self.dragging.is_some();
        if !cx.has_active_drag() {
            self.dragging = None;
        }
        let (shown, dial) = match self.dragging {
            Some((from, to)) if from < self.shown.len() && to < self.shown.len() => {
                let mut shown = self.shown.to_vec();
                let moved = shown.remove(from);
                shown.insert(to, moved);
                let dial = dial_of(&shown);
                (Rc::new(shown), dial)
            }
            _ => (self.shown.clone(), self.dial.clone()),
        };
        let note = self.note(shown.len(), cx);
        let stations = match self.mode(cx) {
            Mode::Grid => self.cards(&shown, &dial, moving, window, cx),
            Mode::List => page::bleed(table(&self.table), framed, cx).into_any_element(),
        };
        let menu = match (&self.menu, self.background) {
            (Some((listed, at)), _) => Some((station_menu(listed, cx), *at)),
            (None, Some(at)) => Some((page_menu(cx), at)),
            (None, None) => None,
        };

        let page = Scroller::new("radio-page", &self.scrollbar)
            .bottom_inset(Chrome::track_bottom(cx))
            .top_inset(page::below_head(window, cx))
            .map(|page| crate::chrome::Chrome::sides(Pixels::ZERO, window, cx).pad(page))
            .pt(inset)
            .pb(inset)
            .child(div().px(inset).pb(inset).child(self.header(cx)))
            .child(stations)
            .when_some(note, |this, note| {
                this.child(
                    div()
                        .id("radio-empty")
                        .role(Role::Status)
                        .aria_label(note.clone())
                        .child(vacant(note, cx)),
                )
            });

        div()
            .size_full()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    this.menu = None;
                    this.background = Some(event.position);
                    cx.notify();
                }),
            )
            .child(page)
            .when_some(menu, |this, (menu, at)| {
                this.child(Popup::new(at, menu).on_close(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.background = None;
                    cx.notify();
                })))
            })
    }
}

impl Searchable for RadioView {
    fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_owned();
        self.sift(cx);
        self.table.set_query(query, cx);
        cx.notify();
    }

    fn hint() -> SharedString {
        "filter-stations".into()
    }
}

impl Tooled for RadioView {
    fn toolbar(&self) -> Entity<Toolbar> {
        self.toolbar.clone()
    }

    fn tools(&self, cx: &App) -> Vec<Tool> {
        let viewed = self.me.clone();

        vec![
            Tool::new(
                "new-station",
                Button::new("new-station")
                    .icon("icons/plus.svg")
                    .tooltip("station-create")
                    .small()
                    .ghost()
                    .on_click(|_, window, cx| StationEditor::open(StationEdit::Create, window, cx)),
            ),
            tools::views(&self.popovers, self.mode(cx), move |mode, cx| {
                viewed.update(cx, |view, cx| view.set_mode(mode, cx)).ok();
            }),
        ]
    }
}

/// The menu of the space around the stations, which adds one, imports a list of them, and
/// exports them once there are any.
fn page_menu(cx: &App) -> Menu {
    let exportable = Sonora::global(cx).radio_stations.read(cx).any();
    Menu::new("radio-background-menu")
        .item(
            MenuItem::new("create-station", t!("station-create"))
                .icon("icons/plus.svg")
                .on_click(|_, window, cx| StationEditor::open(StationEdit::Create, window, cx)),
        )
        .item(
            MenuItem::new("import-stations", t!("menu-import-stations"))
                .icon("icons/file-music.svg")
                .on_click(|_, _, cx| crate::shared::station_menu::import(cx)),
        )
        .items(exportable.then(|| {
            MenuItem::new("export-stations", t!("menu-export-stations"))
                .icon("icons/upload.svg")
                .on_click(|_, _, cx| export(cx))
        }))
}

/// The tracks `shown` queues, in order.
fn dial_of(shown: &[Listed]) -> Dial {
    Rc::new(shown.iter().map(|listed| listed.station.track()).collect())
}

/// Tunes in to the station at `index` with every station of `dial` queued around it, so next
/// and previous move along them.
fn tune(playback: &Entity<Playback>, dial: &Dial, index: usize, cx: &mut App) {
    let tracks = dial.to_vec();
    playback.update(cx, |playback, cx| playback.start(tracks, index, None, cx));
}
