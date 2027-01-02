use std::collections::HashSet;
use std::rc::Rc;

use ui::{
    ActiveTheme as _, Card, Deck, DraggedPin, Edge, Emphasis, Emphasized as _, Label, MenuItem,
    Panel, Picker, Pin, PinKind, Pinnable as _, Popup, SNUG, Scroller, Shield, Side, Smooth as _,
    Spot, Text, Vacancy, drop_gap, drop_into, drop_marker,
};

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, DragMoveEvent, Entity, MouseButton, MouseDownEvent, Pixels,
    Point, Render, ScrollHandle, SharedString, Stateful, svg,
};
use gpui::{Window, div, px};
use music::{ItemId, Shape, Track};
use router::{Destination, Navigation, NavigationEvent, navigate};
use state::{
    Addition, AppSettings, Item, Leaving, Library, PinOrigin as _, PinSort, Pins, Playback,
    PlaybackStatus, Shelf, Slot, Sonora, Variant,
};

use crate::chrome::SessionsButton;
use crate::chrome::panels::{self, Rests as _};
use crate::shared::cards::track_status;
use crate::shared::menus::{ItemMenu, item_menu};
use crate::shared::nav::nav_icon;
use crate::shared::pins::leaving;
use crate::shared::playlist_editor::{Edit, PlaylistEditor};
use crate::shared::station_menu::tune_all;

/// The one drag list the pinned section keeps, so a pin dropped anywhere in it lands in order.
const PINS: &str = "sidebar-pins";

const MIN_WIDTH: Pixels = px(160.);
const MAX_WIDTH: Pixels = px(400.);
const HINT_HEIGHT: Pixels = px(42.);
const VACANCY_HEIGHT: Pixels = px(88.);
/// How far the pin mark on a library row falls back from the accent.
const PIN_MARK: f32 = 0.7;
/// The space between two pinned entries, the same as the `gap_1` between the rows above them.
const ROW_GAP: Pixels = px(4.);
/// The rail's side padding in rem.
const RAIL_INSET: f32 = 0.5;
const BORDER: Pixels = px(1.);
/// How far the scrollbar's thumb stands in from the sidebar's edge, which sets it about midway
/// between the rows and the sheet's edge.
const BAR_INSET: Pixels = px(2.);
/// The side padding of a navigation row, which the library heading lines up with. It matches
/// the regular `ui::Button`.
const ROW_INSET: Pixels = px(12.);

pub(crate) struct SidebarLeft {
    settings: Entity<AppSettings>,
    trail: Entity<Navigation>,
    width: Pixels,
    open: bool,
    /// Whether the listener folded the sidebar down to the rail.
    rail: bool,
    /// Whether the bars are being arranged, which opens the sidebar so items can go into it.
    arranging: bool,
    rail_width: Pixels,
    /// Whether the window leaves too little room for the full width, so only the rail fits.
    narrow: bool,
    cramped: bool,
    forced: Option<bool>,
    resize: super::SidebarResize,
    pinned_open: bool,
    unroll: ui::Unroll,
    dropping: bool,
    drop_gap: Option<usize>,
    /// The playlist a dragged song is held over, which takes the song instead of a new pin.
    drop_into: Option<Pin>,
    playback: Entity<Playback>,
    pins: Entity<Pins>,
    library: Entity<Library>,
    /// The Sessions picker, drawn while one of the sidebar's slots holds it.
    sessions: Entity<SessionsButton>,
    track_menu: ItemMenu,
    context_menu: Option<(Pin, Point<Pixels>)>,
    scrollbar: Entity<ui::Scrollbar>,
    popovers: ui::Popovers,
}

impl SidebarLeft {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = Sonora::global(cx).settings.clone();
        let playback = Sonora::global(cx).playback.clone();
        let pins = Sonora::global(cx).pins.clone();
        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.observe(&pins, |_, _, cx| cx.notify()).detach();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        let stations = Sonora::global(cx).radio_stations.clone();
        cx.observe(&stations, |_, _, cx| cx.notify()).detach();
        let session = Sonora::global(cx).session.clone();
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        // a Comments item placed here shows while a song can carry them
        let comments = Sonora::global(cx).comments.clone();
        cx.observe(&comments, |_, _, cx| cx.notify()).detach();
        // and a Friends item says when a friend waits for an answer
        let friends = Sonora::global(cx).friends.clone();
        cx.observe(&friends, |_, _, cx| cx.notify()).detach();
        // and Sessions once there is something to connect to
        let devices = Sonora::global(cx).devices.clone();
        cx.observe(&devices, |_, _, cx| cx.notify()).detach();
        let listening = Sonora::global(cx).listening.clone();
        cx.observe(&listening, |_, _, cx| cx.notify()).detach();
        let chrome = super::Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let me = cx.entity_id();
        let playlist_scrollbar = cx.new(|_| ui::Scrollbar::inset().watching(me));
        let scrollbar = cx.new(|_| {
            ui::Scrollbar::new(ScrollHandle::new())
                .passive()
                .edge_inset(BAR_INSET)
                .watching(me)
        });
        let width = sidebar_width(settings.read(cx));
        let open = settings.read(cx).sidebar_open();
        let rail = settings.read(cx).sidebar_rail();
        let pinned_open = settings.read(cx).sidebar_pinned_open();
        let trail = router::trail(cx);

        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        cx.observe(&trail, |this, _, cx| {
            this.arranging = panels::arranging(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe(&trail, |this, _, _: &NavigationEvent, cx| {
            this.dismiss(cx);
            cx.notify();
        })
        .detach();

        Self {
            settings,
            trail,
            width,
            open,
            rail,
            arranging: panels::arranging(cx),
            rail_width: Pixels::ZERO,
            narrow: false,
            forced: None,
            cramped: false,
            resize: Default::default(),
            pinned_open,
            unroll: ui::Unroll::new(pinned_open),
            dropping: false,
            drop_gap: None,
            drop_into: None,
            playback,
            pins,
            library,
            sessions: cx.new(SessionsButton::new),
            track_menu: ItemMenu::new(playlist_scrollbar, cx),
            context_menu: None,
            scrollbar,
            popovers: ui::Popovers::default(),
        }
    }

    fn dismiss_menu(&mut self, cx: &mut Context<Self>) {
        self.track_menu.reset(cx);
        self.context_menu = None;
        cx.notify();
    }

    fn menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (pin, position) = self.context_menu.clone()?;
        let menu = item_menu(&pin, &self.track_menu, self.playback.clone(), cx);

        Some(
            Popup::new(position, menu)
                .on_close(cx.listener(|this, _, _, cx| this.dismiss_menu(cx))),
        )
    }

    pub fn is_open(&self) -> bool {
        self.forced
            .unwrap_or((self.open || self.arranging) && !self.cramped)
    }

    pub fn overlays(&self) -> bool {
        self.cramped && (self.is_open() || self.resize.shown > Pixels::ZERO)
    }

    /// Whether the window has folded a full sidebar onto the rail by itself. An overlaid one
    /// floats over the content, so it keeps the listener's own width.
    fn squeezed(&self) -> bool {
        self.narrow && !self.cramped
    }

    /// Whether the sidebar is drawn as the rail, which it is whenever its current width is
    /// below halfway between the rail and the minimum, partway through a slide or drag too.
    fn folded(&self) -> bool {
        self.breadth() < (self.rail_width + MIN_WIDTH) / 2.
    }

    /// Takes the width the workspace shows this frame, so the sidebar keeps drawing until a
    /// slide or drag is over.
    pub(crate) fn present(&mut self, shown: Pixels, target: Pixels, cx: &mut Context<Self>) {
        if self.resize.present(shown, target, self.rail_width) {
            cx.notify();
        }
    }

    pub fn slides(&self) -> usize {
        self.resize.slides
    }

    /// How wide the sidebar is when it shows, whether or not it shows now.
    pub fn breadth(&self) -> Pixels {
        self.resize.panel.unwrap_or_else(|| self.rest_width())
    }

    /// The width the sidebar settles at once no drag or slide moves it.
    fn rest_width(&self) -> Pixels {
        match self.rail || self.squeezed() {
            true => self.rail_width,
            false => self.width,
        }
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !(self.cramped && self.is_open()) {
            return;
        }
        self.resize.slides += 1;
        self.forced = Some(false);
        cx.notify();
    }

    pub fn occupied_width(&self) -> Pixels {
        match self.is_open() {
            true => self.resize.drag.unwrap_or_else(|| self.rest_width()),
            false => Pixels::ZERO,
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        // Arranging panels holds a full sidebar open, so a toggle there would only flip the saved
        // state and hide it once the user is done.
        if self.arranging && !self.cramped {
            return;
        }
        self.resize.slides += 1;
        match self.cramped {
            true => self.forced = Some(!self.is_open()),
            false => {
                self.open = !self.open;
                self.persist(cx);
            }
        }
        cx.notify();
    }

    fn ceiling(&self, window: &Window, cx: &Context<Self>) -> Pixels {
        let reserved = match self.overlays() {
            true => Pixels::ZERO,
            // Held to the room that keeps it unfolded, so a drag never widens it onto the rail.
            false => SNUG + super::Chrome::reserved_right(cx),
        };

        super::cap(MIN_WIDTH, MAX_WIDTH, reserved, window)
    }

    /// Steps the sidebar down as the window narrows, from the room left once `right` pixels
    /// are held back for the right sidebar: a full sidebar folds onto the rail once it would
    /// leave the content less than `SNUG`, and either one goes cramped when even the rail
    /// leaves less than that. This runs inside a render, where a notify schedules nothing,
    /// so a flip asks for a full window refresh too. That effect lands once the draw is over.
    pub fn adapt(&mut self, right: Pixels, window: &Window, cx: &mut Context<Self>) {
        self.width = ui::snapped(self.width, window);
        self.rail_width = rail_width(window, cx);

        let room = window.viewport_size().width - right;
        let narrow = room - self.width < SNUG;
        let cramped = room - self.rail_width < SNUG;
        if narrow == self.narrow && cramped == self.cramped {
            return;
        }
        if cramped != self.cramped {
            self.forced = None;
        }
        self.narrow = narrow;
        self.cramped = cramped;
        cx.notify();
        cx.refresh_windows();
    }

    /// Ends an edge drag. One let go of at zero closes the sidebar and keeps the saved width and
    /// fold, so the toggle reopens it as it was. Runs inside a render, so it asks for a window
    /// refresh for the title bar's toggle to follow.
    pub(crate) fn settle(&mut self, cx: &mut Context<Self>) {
        let Some(width) = self.resize.drag.take() else {
            return;
        };
        if width == Pixels::ZERO {
            match self.cramped {
                true => self.forced = Some(false),
                false => self.open = false,
            }
        } else if !self.squeezed() {
            self.rail = width == self.rail_width;
            if !self.rail {
                self.width = width;
            }
        }
        self.persist(cx);
        cx.notify();
        cx.refresh_windows();
    }

    /// The sidebar's two slots of navigation rows, on the rail and in the full sidebar alike: the
    /// rows on top, then the library's under a heading, or a rule on the rail. While the bars are
    /// arranged both slots show as tiles, empty or not.
    fn navigation(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let folded = self.folded();
        let variant = match folded {
            true => Variant::Compact,
            false => Variant::Full,
        };
        let mut rows = Vec::new();
        if panels::tiled(cx) {
            for slot in [Slot::Sidebar, Slot::Library] {
                if slot == Slot::Library {
                    rows.push(match folded {
                        true => self.divider(cx),
                        false => self.section("sidebar-library", cx),
                    });
                }
                let tiles = panels::tiles(slot, variant, window, cx);
                let base = div().id(SharedString::from(format!("sidebar-{}", slot.id())));
                rows.push(
                    panels::frame(slot, base, window, cx)
                        .children(tiles)
                        .into_any_element(),
                );
            }
            rows.push(self.gap(cx));
            return rows;
        }
        let draw = |slot: Slot, cx: &mut App| {
            let drawn = panels::items(slot, cx)
                .into_iter()
                .map(|item| {
                    let element = match item {
                        Item::Sessions => {
                            SessionsButton::in_slot(&self.sessions, slot, variant, window, cx)
                        }
                        item => panels::control(item, slot, variant, window, cx),
                    };
                    (item, element)
                })
                .collect();
            panels::lay_out(slot, drawn, cx)
        };
        let top = draw(Slot::Sidebar, cx);
        let library = draw(Slot::Library, cx);
        let (some_top, some_library) = (!top.is_empty(), !library.is_empty());
        rows.extend(top);
        match folded {
            true if some_top && some_library => rows.push(self.divider(cx)),
            true => {}
            false if some_library => rows.push(self.section("sidebar-library", cx)),
            false => {}
        }
        rows.extend(library);
        if some_library && !folded {
            rows.push(self.gap(cx));
        }
        rows
    }

    /// A heading over a group of entries, set like a settings group's heading. It starts where
    /// the glyphs of the rows below it start.
    fn section(&self, key: &'static str, cx: &App) -> AnyElement {
        let theme = cx.theme();

        div()
            .flex()
            .flex_none()
            .items_center()
            .h(theme.metrics.control_small)
            .pl(ROW_INSET)
            .mt(theme.metrics.pad)
            .child(
                Label::new(i18n::lookup(key, None))
                    .eyebrow()
                    .emphasis(Emphasis::Name),
            )
            .into_any_element()
    }

    /// The space between the library rows and the pinned section under them.
    fn gap(&self, cx: &App) -> AnyElement {
        div().h(cx.theme().metrics.pad).into_any_element()
    }

    /// A rule between two groups on the rail, where there is no room for a heading.
    fn divider(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();

        div()
            .h(BORDER)
            .mx_2()
            .my_1()
            .bg(theme.sidebar_border)
            .into_any_element()
    }

    /// The pinned section: its header, and its entries once it is expanded.
    fn pins(&mut self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let shown = self.unroll.follow(self.pinned_open, window, cx);
        let header = self.pins_header(cx);
        if !shown {
            return vec![header];
        }

        let entries = self.pin_entries(window, cx);
        let entries = entries.map(|entries| self.unroll.wrap(entries, window).into_any_element());
        std::iter::once(header).chain(entries).collect()
    }

    /// The pinned entries, as a `Deck` so only the ones on screen are ever built, or what stands
    /// in for them while there are none.
    fn pin_entries(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pins = self.pins.read(cx);
        let pinned = pins.entries(cx);
        let rest = match self.settings.read(cx).sidebar_full_library() {
            true => pins.library(cx),
            false => Rc::new(Vec::new()),
        };
        if pinned.is_empty() && rest.is_empty() {
            return (!self.folded()).then(|| match self.dropping {
                true => hint(cx),
                false => vacancy(),
            });
        }

        let held = pinned.len();
        let count = held + rest.len();
        let row = match self.folded() {
            true => ui::Card::glance_size(window, cx),
            false => ui::snapped(cx.theme().metrics.list_row, window),
        };
        Some(
            Deck::new("sidebar-pins-deck")
                .rows((0..count).map(|_| row))
                .gap(ROW_GAP)
                .draw(cx.processor(move |this, index: usize, _, cx| {
                    let pin = match index < held {
                        true => pinned.get(index),
                        false => rest.get(index - held),
                    };
                    match pin {
                        Some(pin) => this.pin_row(index, pin.clone(), held, count, cx),
                        None => div().into_any_element(),
                    }
                }))
                .into_any_element(),
        )
    }

    fn flip_pins(&mut self, cx: &mut Context<Self>) {
        self.pinned_open = !self.pinned_open;
        let open = self.pinned_open;
        if !open {
            // the sort menu goes with its button
            self.popovers.close();
        }
        self.settings.update(cx, |settings, cx| {
            settings.set_sidebar_pinned_open(open, cx)
        });
        cx.notify();
    }

    fn pins_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let open = self.pinned_open;
        // the sort button comes and goes with the entries
        let sorting = self.unroll.level();
        let folded = self.folded();
        let toggle = match folded {
            true => nav_icon(
                "sidebar-pins-toggle",
                "nav-pinned",
                "icons/pin.svg",
                match open {
                    true => theme.foreground,
                    false => theme.muted_foreground,
                },
                theme.sidebar_accent,
            )
            .aria_expanded(open)
            .on_click(cx.listener(|this, _, _, cx| this.flip_pins(cx)))
            .into_any_element(),
            false => self.pins_toggle(cx),
        };

        div()
            .id("sidebar-pins-header")
            .flex()
            .flex_none()
            .items_center()
            // On the rail the toggle stands alone, centred like the icons above it.
            .map(|header| match folded {
                true => header.justify_center(),
                false => header.justify_between(),
            })
            .w_full()
            .min_w_0()
            .when(!folded, |header| {
                header
                    .h(theme.metrics.control_small)
                    .pl_2()
                    // Narrower on the right than on the left, so the sort glyph sits where a
                    // trailing glyph of the rows above would.
                    .pr_1()
            })
            .mt(theme.metrics.pad)
            .mb(px(2.))
            .child(toggle)
            .when(sorting > 0. && !folded, |header| {
                header.child(
                    div()
                        .relative()
                        .flex_none()
                        .opacity(sorting)
                        .child(self.sort_picker(cx))
                        .when(!open, |this| {
                            this.child(div().absolute().inset_0().occlude())
                        }),
                )
            })
            // Dragging over the header aims at the top of the list, which is otherwise
            // out of reach above the first entry.
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                    // A selection only goes into playlists, so it never takes a place in the list.
                    if !event.bounds.contains(&event.event.position)
                        || event.drag(cx).is_group()
                        || this.drop_gap == Some(0)
                    {
                        return;
                    }
                    this.drop_gap = Some(0);
                    this.drop_into = None;
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    fn pins_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        section_toggle("sidebar-pins-toggle", "nav-pinned", self.pinned_open, cx)
            .on_click(cx.listener(|this, _, _, cx| this.flip_pins(cx)))
            .into_any_element()
    }

    fn sort_picker(&self, cx: &App) -> AnyElement {
        let chosen = self.pins.read(cx).sort(cx);
        let reversed = self.pins.read(cx).reversed(cx);
        let full = self.settings.read(cx).sidebar_full_library();
        let arrow = match reversed {
            true => "icons/chevron-down.svg",
            false => "icons/chevron-up.svg",
        };
        let pins = self.pins.clone();

        Picker::icon(
            "sidebar-pins-sort",
            &self.popovers,
            "icons/arrow-up-down.svg",
        )
        .tooltip("tool-sort")
        .sticky()
        .width(Picker::NARROW)
        .tint(match self.pins.read(cx).sorted(cx) {
            true => cx.theme().primary,
            false => cx.theme().muted_foreground,
        })
        .items(PinSort::ALL.into_iter().map(move |sort| {
            let pins = pins.clone();

            MenuItem::new(sort.id(), i18n::lookup(sort.key(), None))
                .selected(Some(sort) == chosen)
                .when(Some(sort) == chosen, |item| item.icon(arrow))
                .on_click(move |_, _, cx| {
                    pins.update(cx, |pins, cx| pins.choose(sort, cx));
                })
        }))
        .item(MenuItem::separator("sidebar-pins-scope"))
        .item(
            MenuItem::new(
                "sidebar-full-library",
                i18n::lookup("nav-show-full-library", None),
            )
            .checked(full)
            .on_click({
                let settings = self.settings.clone();
                move |_, _, cx| {
                    settings.update(cx, |settings, cx| {
                        settings.set_sidebar_full_library(!full, cx)
                    });
                }
            }),
        )
        .into_any_element()
    }

    /// One entry. The first `count` of them are the pins, which carry the drop slots. The rest
    /// is the library underneath, which can be dragged up into the pins but holds no slot.
    fn pin_row(
        &self,
        index: usize,
        pin: Pin,
        count: usize,
        total: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let accent = theme.sidebar_accent;
        let destination = Destination::from(&pin);
        // A station has no page of its own, so its row tunes in rather than opening one
        let station = (pin.kind == PinKind::Radio).then(|| Track {
            id: Some(state::pinned_track(&pin)),
            name: pin.title.clone(),
            cover: pin.cover.as_deref().map(Into::into),
            playable: true,
            ..Track::default()
        });
        // and a provider's station has none either, so its row plays it
        let starts = pin.kind == PinKind::Station;
        let active = station.is_none() && !starts && destination == self.trail.read(cx).current();
        let opened = pin.clone();
        let target = pin.clone();
        let aimed = self.drop_into.as_ref() == Some(&pin);
        let held = index < count;
        // Only worth marking when the library sits alongside, since otherwise every row is a pin.
        let marked = held && self.settings.read(cx).sidebar_full_library();
        let edge = match self.drop_gap {
            Some(gap) if held && gap == index => Some(Edge::Above),
            Some(gap) if gap == count && index + 1 == count => Some(Edge::Below),
            _ => None,
        };

        // a folder has no origin, so its row only opens
        let origin = pin.plays();
        let (tuned, playing) = match (&station, &origin) {
            (Some(track), _) => track_status(track, &self.playback, cx),
            (None, Some(origin)) => (
                false,
                PlaybackStatus::of(self.playback.read(cx), cx).engaged(origin),
            ),
            (None, None) => (false, false),
        };
        let plays = station.is_some() || origin.is_some();
        let warmed = origin.clone();
        let live = station.is_some();
        let (started, pressed) = (station.clone(), station);
        let played = origin.clone().filter(|_| starts);

        let folded = self.folded();
        let key = format!("{}-{}", pin.kind.key(), pin.id);
        let card = Card::new(SharedString::from(format!("pinned-{key}")), pin.label())
            .aria_description(i18n::lookup(pin.kind.key(), None))
            .cover(pin.cover.clone())
            .fallback(pin.kind.icon())
            .when(pin.kind.round(), Card::circle)
            .when(pin.kind == PinKind::Liked, Card::accent)
            .when(live, Card::stops)
            .when(folded, Card::glance)
            .when(pin.kind == PinKind::Folder && pin.cover.is_some(), |card| {
                card.glyph(pin.kind.icon())
            })
            .when(plays, |card| {
                card.play(
                    playing,
                    cx.listener(move |this, _, _, cx| match (&started, &origin) {
                        (Some(track), _) if !tuned => tune_all(track, cx),
                        (Some(_), _) => this
                            .playback
                            .update(cx, |playback, cx| playback.toggle_play(cx)),
                        (None, Some(origin)) => this
                            .playback
                            .update(cx, |playback, cx| playback.toggle_origin(origin, cx)),
                        (None, None) => {}
                    }),
                )
            })
            .when_some(warmed, |card, warmed| {
                let playback = self.playback.clone();
                card.warm(move |_, cx| {
                    playback.update(cx, |playback, cx| playback.warm_origin(&warmed, cx))
                })
            })
            .tint(match active {
                true => theme.foreground,
                false => theme.muted_foreground,
            })
            .meta(caption(pin.kind.key(), marked, cx))
            .lit(active && !aimed, accent)
            .chosen(aimed)
            // A folded row is only its cover, which opens the page, so a station there takes
            // over the play control the cover drops: a tuned one pauses or stops.
            .press(cx.listener(move |this, _, _, cx| {
                match &pressed {
                    Some(_) if folded && tuned => this
                        .playback
                        .update(cx, |playback, cx| playback.toggle_play(cx)),
                    Some(track) => tune_all(track, cx),
                    None => match &played {
                        Some(origin) => this
                            .playback
                            .update(cx, |playback, cx| playback.toggle_origin(origin, cx)),
                        None => navigate(destination.clone(), cx),
                    },
                }
            }))
            .menu(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                this.track_menu.reset(cx);
                this.context_menu = Some((opened.clone(), event.position));
                cx.notify();
            }))
            .when_else(
                held,
                |card| card.pin_from(pin.clone(), Spot::new(PINS, index)),
                |card| card.pin(pin.clone()),
            )
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                    let Some(gap) = drop_gap(event.bounds, event.event.position, index) else {
                        // A fast move can skip the edges, so the row lets go of its aim itself.
                        if this.drop_into.as_ref() == Some(&target) {
                            this.drop_into = None;
                            cx.notify();
                        }
                        return;
                    };
                    let dragged = event.drag(cx);
                    let into = (drop_into(event.bounds, event.event.position)
                        && this.accepts(dragged, &target, cx))
                    .then(|| target.clone());
                    let gap = match (&into, dragged.is_group(), held) {
                        (Some(_), _, _) | (None, true, _) => None,
                        (None, false, true) => Some(gap),
                        (None, false, false) => Some(count),
                    };
                    if this.drop_gap != gap || this.drop_into != into {
                        this.drop_gap = gap;
                        this.drop_into = into;
                        cx.notify();
                    }
                }),
            );

        div()
            .id(SharedString::from(format!("pinned-slot-{key}")))
            .role(Role::ListItem)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(total)
            .relative()
            .flex_none()
            .w_full()
            .min_w_0()
            .child(card)
            .when_some(edge, |this, edge| this.child(drop_marker(edge, cx)))
            .into_any_element()
    }

    /// Whether `target` takes every dragged song: a playlist the listener may edit, on the same
    /// shelf as the songs, since a provider adds only its own tracks.
    fn accepts(&self, dragged: &DraggedPin, target: &Pin, cx: &App) -> bool {
        let playlist = state::pinned_item(target);
        let shelf = Shelf::of(&playlist);
        target.kind == PinKind::Playlist
            && dragged.pins().iter().all(|song| {
                song.kind == PinKind::Song && Shelf::of_track(&state::pinned_track(song)) == shelf
            })
            && self.library.read(cx).is_editable(&playlist)
    }

    /// Adds a dropped selection of songs to a playlist in their order, leaving out the songs the
    /// playlist is known to hold and repeats within the selection.
    fn add_all_into(&self, target: &Pin, songs: &[Pin], cx: &mut Context<Self>) {
        let playlist = state::pinned_item(target);
        let library = self.library.read(cx);
        let mut seen = HashSet::new();
        let tracks = songs
            .iter()
            .map(state::pinned_track)
            .filter(|track| {
                library.holds(&playlist, track) != Some(true) && seen.insert(track.clone())
            })
            .collect();
        self.library.update(cx, |library, cx| {
            library.add_tracks_to_playlist(playlist, Addition::Tracks(tracks), cx)
        });
    }

    /// Adds a dropped song to a playlist, and asks first when the playlist holds the song already.
    /// Shift held on the drop moves the song instead.
    fn add_into(&self, target: &Pin, song: &Pin, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let Some(playlist) = library.playlist(&state::pinned_item(target)).cloned() else {
            return;
        };
        let track = state::pinned_track(song);
        let leaving = window
            .modifiers()
            .shift
            .then(|| self.leaves(song, &playlist.id, cx))
            .flatten();
        match library.holds(&playlist.id, &track) == Some(true) {
            true => PlaylistEditor::open(
                Edit::Again {
                    playlist,
                    track,
                    leaving,
                },
                window,
                cx,
            ),
            false => self.library.update(cx, |library, cx| match leaving {
                Some(leaving) => library.move_to_playlist(playlist.id, track, leaving, cx),
                None => library.add_to_playlist(playlist.id, track, cx),
            }),
        }
    }

    /// What a moved song leaves. The favorites count only on a `Shape::Saved` shelf, since a
    /// catalog page lists every song.
    fn leaves(&self, song: &Pin, target: &ItemId, cx: &App) -> Option<Leaving> {
        let library = self.library.read(cx);
        match leaving(song.origin.as_ref()?)? {
            Leaving::Liked => {
                (library.shape(Shelf::Streaming) == Shape::Saved).then_some(Leaving::Liked)
            }
            Leaving::Playlist(id) => {
                (id != *target && library.is_editable(&id)).then_some(Leaving::Playlist(id))
            }
        }
    }

    fn persist(&self, cx: &mut Context<Self>) {
        let width = self.width / px(1.);
        let open = self.open;
        let rail = self.rail;
        self.settings.update(cx, |settings, cx| {
            settings.set_sidebar(width, open, rail, cx)
        });
    }
}

impl Render for SidebarLeft {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let sidebar_bg = theme.sidebar;
        let sidebar_border = theme.sidebar_border;
        let foot = super::foot_radius(window, cx);

        self.adapt(super::Chrome::reserved_right(cx), window, cx);

        if !cx.has_active_drag() {
            self.dropping = false;
            self.drop_gap = None;
            self.drop_into = None;
        }

        panels::animate(window, cx);
        let mut rows = self.navigation(window, cx);
        let pins = self.pins(window, cx);
        match panels::Trial::of(cx) {
            panels::Trial::Off => rows.extend(pins),
            _ => rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(panels::spacing(window))
                    .w_full()
                    .children(pins)
                    .rests(cx)
                    .into_any_element(),
            ),
        }

        let overlaid = self.overlays();
        let rail = self.folded();
        let bottom = super::Chrome::bottom(cx);
        let perch = ui::return_top("sidebar-return-top", &self.scrollbar, cx);
        // Fade through the layout change using the spring's actual width, so reversing
        // the grip reverses the fade too.
        let fold = ((MIN_WIDTH - self.breadth()) / (MIN_WIDTH - self.rail_width)).clamp(0., 1.);
        let opacity = 0.25 + 0.75 * (1. - 2. * fold).abs();
        // The rail is too narrow to give the bar a strip of its own, so there it only marks
        // where the rows are while they scroll.
        self.scrollbar
            .update(cx, |scrollbar, cx| scrollbar.set_passive(rail, cx));
        // The edge drags past the rail to zero, so a drag can close the sidebar.
        let breadth = window.pixel_snap(self.breadth());
        let panel = Panel::new("sidebar-left", Side::Left, breadth)
            .limits(Pixels::ZERO, MAX_WIDTH)
            .reach(self.ceiling(window, cx))
            .grip_above(bottom)
            .clears_scrollbar(!rail)
            .on_resize(cx.listener(|this, width: &Pixels, _, cx| {
                let width = match this.squeezed() {
                    true => (*width).min(this.rail_width),
                    false => *width,
                };
                // Arranging the bars holds a full sidebar open, so a drag stops at the rail.
                let width = match this.arranging && !this.cramped {
                    true => width.max(this.rail_width),
                    false => width,
                };
                this.resize
                    .drag_to(width, this.rest_width(), this.rail_width, MIN_WIDTH);
                cx.notify();
            }))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                    // The sidebar takes any pin, so a row dropped here stays where it came from.
                    event
                        .drag(cx)
                        .mark_taken(event.bounds.contains(&event.event.position));
                    if this.dropping {
                        return;
                    }
                    this.dropping = true;
                    // A drag has nowhere to land while the section is closed, so open it.
                    if !this.pinned_open {
                        this.pinned_open = true;
                        this.settings.update(cx, |settings, cx| {
                            settings.set_sidebar_pinned_open(true, cx)
                        });
                    }
                    cx.notify();
                }),
            )
            .on_drop(cx.listener(|this, dragged: &DraggedPin, window, cx| {
                let gap = this.drop_gap.take();
                this.dropping = false;
                match (this.drop_into.take(), dragged.is_group()) {
                    (Some(playlist), true) => this.add_all_into(&playlist, &dragged.pins(), cx),
                    (Some(playlist), false) => this.add_into(&playlist, &dragged.pin, window, cx),
                    (None, true) => {}
                    (None, false) => {
                        let pin = dragged.pin.clone().origin(None);
                        this.pins.update(cx, |pins, cx| pins.place(pin, gap, cx));
                    }
                }
                cx.notify();
            }))
            .when(
                !self.is_open() && self.resize.shown == Pixels::ZERO,
                |this| this.hidden(),
            )
            .bg(sidebar_bg)
            .rounded_bl(foot)
            // Beside the page the sheet's own edge parts them. An overlaid sidebar floats over
            // the page and keeps its own.
            .border_color(match overlaid {
                true => sidebar_border,
                false => gpui::transparent_black(),
            })
            .when(overlaid, |this| {
                this.occlude()
                    .absolute()
                    .left(self.resize.shown - breadth)
                    .top_0()
                    .bottom_0()
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Scroller::new("sidebar-left-rows", &self.scrollbar)
                            .bottom_inset(bottom)
                            // The rows start right under the title bar, so they fade out there
                            // as they scroll away instead of being cut off at its edge.
                            .fade_scrolled(theme.metrics.inset)
                            // Above an opaque player bar they end at its edge, so they fade out
                            // there too. A translucent one lets them pass under it instead.
                            .fade_remaining(match bottom > Pixels::ZERO {
                                true => Pixels::ZERO,
                                false => theme.metrics.inset,
                            })
                            // Under a floating island the page fades out at its foot, and the
                            // rows beside it fade there the way they do at the top.
                            .when(super::PlayerBar::floating(window, cx), |this| {
                                this.fade_bottom(theme.metrics.inset)
                            })
                            .size_full()
                            .child(
                                div()
                                    .id("sidebar-navigation")
                                    .role(Role::Navigation)
                                    .flex()
                                    .flex_col()
                                    .gap(panels::spacing(window))
                                    .w_full()
                                    // The first row keeps a little clear of the title bar.
                                    .pt(theme.metrics.pad)
                                    .pb_3()
                                    .map(|column| match rail {
                                        true => column.px(window.rem_size() * RAIL_INSET
                                            + (self.breadth() - self.rail_width) / 2.),
                                        false => column.px_3(),
                                    })
                                    // Leave the last row somewhere to go, clear of the
                                    // button that floats over the bottom.
                                    .pb(ui::perch_room(cx))
                                    .when(opacity < 1., |column| column.opacity(opacity))
                                    .children(rows),
                            ),
                    )
                    .children(perch.map(|perch| super::Chrome::sidebar_perch(perch, cx))),
            )
            .children(self.menu(cx));

        match overlaid {
            false => panel.into_any_element(),
            true => div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .child(
                    Shield::new("sidebar-shield")
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, _, cx| this.dismiss(cx)),
                        ),
                )
                .child(panel)
                .into_any_element(),
        }
    }
}

/// How wide the left sidebar stands from its saved width, which the settings rail matches.
pub(crate) fn sidebar_width(settings: &AppSettings) -> Pixels {
    px(settings.sidebar_width()).clamp(MIN_WIDTH, MAX_WIDTH)
}

/// One pinned cover's glance plus the rail's padding and border.
fn rail_width(window: &Window, cx: &App) -> Pixels {
    let glance = ui::Card::glance_size(window, cx);
    ui::snapped(
        glance + window.rem_size() * (RAIL_INSET * 2.) + BORDER,
        window,
    )
}

/// The kind of an entry, behind a dimmed pin when it is one of the pinned ones.
fn caption(kind: &'static str, marked: bool, cx: &App) -> impl IntoElement {
    let theme = *cx.theme();

    div()
        .flex()
        .items_center()
        .gap(theme.metrics.pad / 4.)
        .min_w_0()
        .when(marked, |row| {
            row.child(
                svg()
                    .path(icons::path("icons/pin.svg"))
                    .flex_none()
                    .size(theme.text(Text::Tiny))
                    .text_color(theme.primary.opacity(PIN_MARK)),
            )
        })
        .child(
            div()
                .min_w_0()
                .child(ui::ClippedText::new("kind", i18n::lookup(kind, None))),
        )
}

fn hint(cx: &App) -> AnyElement {
    let theme = *cx.theme();

    div()
        .flex()
        .flex_none()
        .min_w_0()
        .items_center()
        .justify_center()
        // A narrow sidebar wraps the line, so the box grows rather than the text spilling out.
        .min_h(HINT_HEIGHT)
        .mx_2()
        .px_2()
        .py_1()
        .smooth(theme.radius)
        .border_1()
        .border_dashed()
        .border_color(theme.sidebar_border)
        .text_size(theme.text(Text::Small))
        .text_color(theme.muted_foreground)
        .text_center()
        .child(
            Label::new(i18n::lookup("nav-pin-hint", None))
                .spoken("sidebar-pin-hint")
                .min_w_0(),
        )
        .into_any_element()
}

fn vacancy() -> AnyElement {
    Vacancy::new(i18n::lookup("nav-nothing-pinned", None))
        .spoken("sidebar-nothing-pinned")
        .icon("icons/pin.svg")
        .compact()
        .flex_none()
        .h(VACANCY_HEIGHT)
        .px_2()
        .into_any_element()
}

/// The title of a section that a click expands or collapses, named by the Fluent key `name`. The
/// caller adds the click.
pub(super) fn section_toggle(
    id: &'static str,
    name: &'static str,
    open: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let name = i18n::lookup(name, None);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name.clone())
        .aria_expanded(open)
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .child(
            svg()
                .path(icons::path(chevron(open)))
                .flex_none()
                .size(theme.text(Text::Small))
                .text_color(theme.muted_foreground),
        )
        .child(Label::new(name).eyebrow().min_w_0().truncate())
}

fn chevron(open: bool) -> &'static str {
    match open {
        true => "icons/chevron-down.svg",
        false => "icons/chevron-right.svg",
    }
}
