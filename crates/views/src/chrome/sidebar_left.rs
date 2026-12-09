use std::collections::HashSet;
use std::rc::Rc;

use ui::{
    ActiveTheme as _, Card, Deck, DraggedPin, Edge, Label, MenuItem, Panel, Picker, Pin, PinKind,
    Pinnable as _, Popup, SNUG, Scroller, Shield, Side, Spot, Text, Vacancy, drop_gap, drop_into,
    drop_marker,
};

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, DragMoveEvent, Entity, FontWeight, MouseButton, MouseDownEvent,
    Pixels, Point, Render, ScrollHandle, SharedString, svg,
};
use gpui::{Window, div, px};
use music::{ItemId, Shape, Track, TrackId};
use router::{Destination, Navigation, NavigationEvent, navigate};
use state::{
    Addition, AppSettings, Leaving, Library, Origin, PinSort, Pins, Playback, Shelf, Slot, Sonora,
    Variant,
};

use crate::chrome::panels;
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
    /// The width and fold an edge drag started from, which a drag that closes the sidebar
    /// puts back so it reopens the way it was.
    grabbed: Option<(Pixels, bool)>,
    /// Whether an edge drag is held below half the rail, which closes the sidebar on release.
    closing: bool,
    /// Whether the sidebar still slides away after closing, so it keeps drawing until it is gone.
    lingering: bool,
    /// How many times the listener has opened or closed the sidebar. The page springs aside only
    /// when this moves, so an edge drag or a window resize never sets the sidebar sliding.
    slides: usize,
    pinned_open: bool,
    dropping: bool,
    drop_gap: Option<usize>,
    /// The playlist a dragged song is held over, which takes the song instead of a new pin.
    drop_into: Option<Pin>,
    playback: Entity<Playback>,
    pins: Entity<Pins>,
    library: Entity<Library>,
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
            grabbed: None,
            closing: false,
            lingering: false,
            slides: 0,
            pinned_open,
            dropping: false,
            drop_gap: None,
            drop_into: None,
            playback,
            pins,
            library,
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
        self.cramped && self.is_open()
    }

    /// Whether the window has folded a full sidebar onto the rail by itself. An overlaid one
    /// floats over the content, so it keeps the listener's own width.
    fn squeezed(&self) -> bool {
        self.narrow && !self.cramped
    }

    /// Whether the sidebar is drawn as the rail, by choice or because the window is narrow.
    fn folded(&self) -> bool {
        self.rail || self.squeezed()
    }

    /// Keeps a closed sidebar drawn while it slides away beside the page.
    pub fn linger(&mut self, lingering: bool, cx: &mut Context<Self>) {
        if self.lingering != lingering {
            self.lingering = lingering;
            cx.notify();
        }
    }

    pub fn slides(&self) -> usize {
        self.slides
    }

    /// How wide the sidebar is when it shows, whether or not it shows now.
    pub fn breadth(&self) -> Pixels {
        match (self.closing, self.folded()) {
            (true, _) => Pixels::ZERO,
            (false, true) => self.rail_width,
            (false, false) => self.width,
        }
    }

    pub fn overlay_width(&self) -> Pixels {
        match self.overlays() {
            true => self.breadth(),
            false => Pixels::ZERO,
        }
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.overlays() {
            return;
        }
        self.forced = Some(false);
        cx.notify();
    }

    pub fn occupied_width(&self) -> Pixels {
        match self.is_open() && !self.overlays() {
            true => self.breadth(),
            false => Pixels::ZERO,
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.slides += 1;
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

    /// Follows a drag of the edge. Below half the rail the sidebar shrinks to nothing but keeps
    /// its edge, so the drag can still bring it back, and it closes once the drag lets go.
    /// Otherwise it folds to the rail below halfway between the rail and `MIN_WIDTH` and
    /// unfolds above it, except while the window holds the sidebar on the rail.
    fn resize(&mut self, width: Pixels, cx: &mut Context<Self>) {
        self.grabbed.get_or_insert((self.width, self.rail));
        self.closing = width < self.rail_width / 2.;
        if !self.closing && !self.squeezed() {
            let rail = width < (self.rail_width + MIN_WIDTH) / 2.;
            if !rail {
                self.width = width.max(MIN_WIDTH);
            }
            self.rail = rail;
            self.persist(cx);
        }
        cx.notify();
    }

    /// Ends an edge drag. One let go of below half the rail closes the sidebar with the width
    /// and fold the drag started from, so the toggle reopens it as it was. Runs inside a render,
    /// so it asks for a window refresh for the title bar's toggle to follow.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let grabbed = self.grabbed.take();
        if !std::mem::take(&mut self.closing) {
            return;
        }
        if let Some((width, rail)) = grabbed {
            self.width = width;
            self.rail = rail;
        }
        match self.cramped {
            true => self.forced = Some(false),
            false => self.open = false,
        }
        self.persist(cx);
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
                    let above = panels::carry(Slot::Sidebar, cx);
                    let heading = match folded {
                        true => self.divider(cx),
                        false => self.section("sidebar-library", cx),
                    };
                    rows.push(match above != Pixels::ZERO {
                        true => div()
                            .w_full()
                            .layer_translate(gpui::point(Pixels::ZERO, above))
                            .child(heading)
                            .into_any_element(),
                        false => heading,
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
        let draw = |slot: Slot, cx: &App| {
            let drawn = panels::items(slot, cx)
                .into_iter()
                .map(|item| (item, panels::control(item, slot, variant, window, cx)))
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
                    .font_weight(FontWeight::MEDIUM),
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
    fn pins(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let header = self.pins_header(cx);
        if !self.pinned_open {
            return vec![header];
        }

        std::iter::once(header)
            .chain(self.pin_entries(window, cx))
            .collect()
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
        self.settings.update(cx, |settings, cx| {
            settings.set_sidebar_pinned_open(open, cx)
        });
        cx.notify();
    }

    fn pins_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let open = self.pinned_open;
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
            .when(open && !folded, |header| header.child(self.sort_picker(cx)))
            // Dragging over the header aims at the top of the list, which is otherwise
            // out of reach above the first entry.
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                    if !event.bounds.contains(&event.event.position)
                        || !event.drag(cx).is_single()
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
        let theme = *cx.theme();
        let open = self.pinned_open;

        div()
            .id("sidebar-pins-toggle")
            .role(Role::Button)
            .aria_label(i18n::lookup("nav-pinned", None))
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
            .child(
                Label::new(i18n::lookup("nav-pinned", None))
                    .eyebrow()
                    .min_w_0()
                    .truncate(),
            )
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
        let station = (pin.kind == PinKind::Station).then(|| Track {
            id: Some(state::pinned_track(&pin)),
            name: pin.title.clone(),
            cover: pin.cover.as_deref().map(Into::into),
            playable: true,
            ..Track::default()
        });
        let active = station.is_none() && destination == self.trail.read(cx).current();
        let opened = pin.clone();
        let target = pin.clone();
        let aimed = self.drop_into.as_ref().is_some_and(|aim| aim.same(&pin));
        let dropped_on = pin.clone();
        let held = index < count;
        // Only worth marking when the library sits alongside, since otherwise every row is a pin.
        let marked = held && self.settings.read(cx).sidebar_full_library();
        let edge = match self.drop_gap {
            Some(gap) if held && gap == index => Some(Edge::Above),
            Some(gap) if gap == count && index + 1 == count => Some(Edge::Below),
            _ => None,
        };

        // a folder has no origin, so its row only opens
        let origin = Origin::of_pin(&pin);
        let (tuned, playing) = match (&station, &origin) {
            (Some(track), _) => track_status(track, &self.playback, cx),
            (None, Some(origin)) => (false, self.playback.read(cx).engaged(origin, cx)),
            (None, None) => (false, false),
        };
        let plays = station.is_some() || origin.is_some();
        let warmed = origin.clone();
        let live = station.is_some();
        let (started, pressed) = (station.clone(), station);

        let key = format!("{}-{}", pin.kind.key(), pin.id);
        let card = Card::new(SharedString::from(format!("pinned-{key}")), pin.label())
            .aria_description(i18n::lookup(pin.kind.key(), None))
            .cover(pin.cover.clone())
            .fallback(pin.kind.icon())
            .when(pin.kind.round(), Card::circle)
            .when(pin.kind == PinKind::Liked, Card::accent)
            .when(live, Card::stops)
            .when(self.folded(), Card::glance)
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
            .press(move |_, _, cx| match &pressed {
                Some(track) => tune_all(track, cx),
                None => navigate(destination.clone(), cx),
            })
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
                        if this.drop_into.as_ref().is_some_and(|aim| aim.same(&target)) {
                            this.drop_into = None;
                            cx.notify();
                        }
                        return;
                    };
                    let dragged = event.drag(cx);
                    let single = dragged.is_single();
                    let into = (drop_into(event.bounds, event.event.position)
                        && match single {
                            true => this.accepts(&dragged.pin, &target, cx),
                            false => this.group_into(dragged, &target, cx).is_some(),
                        })
                    .then(|| target.clone());
                    let gap = match (&into, single, held) {
                        (Some(_), _, _) | (_, false, _) => None,
                        (None, true, true) => Some(gap),
                        (None, true, false) => Some(count),
                    };
                    let same_aim = match (&this.drop_into, &into) {
                        (Some(aim), Some(target)) => aim.same(target),
                        (None, None) => true,
                        _ => false,
                    };
                    if this.drop_gap != gap || !same_aim {
                        this.drop_gap = gap;
                        this.drop_into = into;
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(move |this, dragged: &DraggedPin, window, cx| {
                this.finish_drop(dragged, Some(&dropped_on), window, cx);
            }));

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

    /// Whether `target` takes the dragged `song`: a playlist the listener may edit, on the same
    /// shelf as the song, since a provider adds only its own tracks.
    fn accepts(&self, song: &Pin, target: &Pin, cx: &App) -> bool {
        let playlist = state::pinned_item(target);
        song.kind == PinKind::Song
            && target.kind == PinKind::Playlist
            && Shelf::of_track(&state::pinned_track(song)) == Shelf::of(&playlist)
            && self.library.read(cx).is_editable(&playlist)
    }

    /// Aims a group at an editable local playlist. The source has already checked every song.
    fn group_into(
        &self,
        dragged: &DraggedPin,
        target: &Pin,
        cx: &App,
    ) -> Option<(ItemId, Vec<TrackId>)> {
        let group = dragged.group()?;
        let playlist = state::pinned_item(target);
        let library = self.library.read(cx);
        if target.kind != PinKind::Playlist
            || Shelf::of(&playlist) != Shelf::Local
            || !library.is_editable(&playlist)
        {
            return None;
        }
        let tracks = group.iter().map(state::pinned_track).collect();
        Some((playlist, tracks))
    }

    /// Group copies must land on the same playlist card and its center, never a pin gap.
    fn finish_drop(
        &mut self,
        dragged: &DraggedPin,
        card: Option<&Pin>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gap = self.drop_gap.take();
        let aim = self.drop_into.take();
        self.dropping = false;
        if dragged.is_single() {
            match aim {
                Some(playlist) => self.add_into(&playlist, &dragged.pin, window, cx),
                None => {
                    let pin = dragged.pin.clone().origin(None);
                    self.pins.update(cx, |pins, cx| pins.place(pin, gap, cx));
                }
            }
        } else if let (Some(aim), Some(target)) = (aim, card)
            && aim.same(target)
            && let Some((playlist, mut tracks)) = self.group_into(dragged, target, cx)
        {
            let library = self.library.read(cx);
            let mut seen = HashSet::new();
            tracks.retain(|track| {
                library.holds(&playlist, track) != Some(true) && seen.insert(track.clone())
            });
            if !tracks.is_empty() {
                self.library.update(cx, |library, cx| {
                    library.add_tracks_to_playlist(playlist, Addition::Tracks(tracks), cx);
                });
            }
        }
        cx.notify();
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

        self.adapt(super::Chrome::reserved_right(cx), window, cx);

        if !cx.has_active_drag() {
            self.dropping = false;
            self.drop_gap = None;
            self.drop_into = None;
            self.settle(cx);
        }
        let closing = self.closing;

        panels::animate(window, cx);
        let mut rows = self.navigation(window, cx);
        let pins = self.pins(window, cx);
        let pins_shift = panels::carry(Slot::Sidebar, cx) + panels::carry(Slot::Library, cx);
        match pins_shift != Pixels::ZERO {
            true => rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(panels::spacing(window))
                    .w_full()
                    .layer_translate(gpui::point(Pixels::ZERO, pins_shift))
                    .children(pins)
                    .into_any_element(),
            ),
            false => rows.extend(pins),
        }

        let overlaid = self.overlays();
        let rail = self.folded();
        // The rail is too narrow to give the bar a strip of its own, so there it only marks
        // where the rows are while they scroll.
        self.scrollbar
            .update(cx, |scrollbar, cx| scrollbar.set_passive(rail, cx));
        // The edge drags past the rail to zero, so a drag can close the sidebar.
        let panel = Panel::new("sidebar-left", Side::Left, self.breadth())
            .limits(Pixels::ZERO, MAX_WIDTH)
            .reach(self.ceiling(window, cx))
            .grip_above(super::Chrome::bottom(cx))
            .clears_scrollbar(!rail)
            .on_resize(cx.listener(|this, width: &Pixels, _, cx| this.resize(*width, cx)))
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
                this.finish_drop(dragged, None, window, cx);
            }))
            .when(!self.is_open() && !self.lingering, |this| this.hidden())
            .bg(sidebar_bg)
            // Beside the page the sheet's own edge parts them. An overlaid sidebar floats over
            // the page and keeps its own.
            .border_color(match overlaid {
                true => sidebar_border,
                false => gpui::transparent_black(),
            })
            // A sidebar dragged shut keeps only its edge until the drag lets go.
            .when(closing, |this| this.border_r_0())
            .when(overlaid, |this| {
                this.occlude().absolute().left_0().top_0().bottom_0()
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(closing, |this| this.hidden())
                    .child(
                        Scroller::new("sidebar-left-rows", &self.scrollbar)
                            .bottom_inset(super::Chrome::bottom(cx))
                            // The rows start right under the title bar, so they fade out there
                            // as they scroll away instead of being cut off at its edge.
                            .fade_scrolled(theme.metrics.inset)
                            // Above an opaque player bar they end at its edge, so they fade out
                            // there too. A translucent one lets them pass under it instead.
                            .fade_remaining(match super::Chrome::bottom(cx) > Pixels::ZERO {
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
                                        true => column.px(window.rem_size() * RAIL_INSET),
                                        false => column.px_3(),
                                    })
                                    // Leave the last row somewhere to go, clear of the
                                    // button that floats over the bottom.
                                    .pb(ui::perch_room(cx))
                                    .children(rows),
                            ),
                    )
                    .children(
                        ui::return_top("sidebar-return-top", &self.scrollbar, cx)
                            .map(|perch| super::Chrome::sidebar_perch(perch, cx)),
                    ),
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
        .child(div().min_w_0().truncate().child(i18n::lookup(kind, None)))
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
        .rounded(theme.radius)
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

fn chevron(open: bool) -> &'static str {
    match open {
        true => "icons/chevron-down.svg",
        false => "icons/chevron-right.svg",
    }
}
