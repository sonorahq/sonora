//! The items of the title bar, the sidebar and the player bar, and arranging them.
//!
//! Every bar draws the [`Item`]s its [`Slot`]s hold. An item draws as a button in one of two
//! variants: its icon alone, or its icon with its name the way a sidebar row has it. While the
//! customize page shows, each slot draws its items as jiggling tiles that can be dragged within
//! the slot, into another slot or back onto the page, which takes them out.

use std::f32::consts::TAU;
use std::time::Instant;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, DragMoveEvent, Entity, Global, Hsla, MouseButton, Pixels, Point,
    Render, SharedString, Stateful, Window, div, px, svg,
};
use i18n::t;
use input::{
    OpenSearch, Refresh, ShowMembers, ToggleFullscreen, ToggleLyrics, TogglePowerbar, ToggleQueue,
};
use router::{Destination, LibraryTab, NavEntry, navigate, open_settings};
use state::{Item, SideTab, Slot, Sonora, Variant};
use ui::{ActiveTheme as _, Button, Text};

use crate::chrome::SidebarRight;
use crate::shared::nav::{any_stations, entry_offered, nav_icon, nav_row};

/// One jiggle, there and back, in seconds, and how far an icon tilts either way, in degrees.
const JIGGLE_PERIOD: f32 = 0.28;
const JIGGLE_DEGREES: f32 = 2.5;
/// How much the period of one tile differs from its neighbours', so they never sway in step.
const JIGGLE_SPREAD: f32 = 0.09;
/// The golden angle, which spreads the tiles' phases evenly however many there are.
const PHASE_STEP: f32 = 2.399;
/// The round badge that takes a tile out of its slot, its glyph and how far past the tile's top
/// right corner it sits.
const BADGE: Pixels = px(16.);
const BADGE_ICON: Pixels = px(10.);
const BADGE_OFFSET: Pixels = px(-4.);
/// How far past its edges a tile still aims a dragged item beside it.
const SLACK: Pixels = px(2.);
/// The width of the marker where a dragged item would land, and of the rule a separator draws.
const MARKER: Pixels = px(2.);
const RULE: Pixels = px(1.);
/// How faded a tile is while it is picked up, while its item has nothing to show right now, and
/// a slot that cannot take the item in flight.
const LIFTED: f32 = 0.3;
const RESTING: f32 = 0.55;
const BARRED: f32 = 0.3;
/// The hover group of a tile, which shows its badge.
const TILE_GROUP: &str = "panel-tile";
/// How strong the outline of a slot being arranged is, and its tint while it would take the
/// item in flight and while the item is aimed at it.
const OUTLINE: f32 = 0.45;
const GLOW: f32 = 0.1;
const AIMED_GLOW: f32 = 0.22;

/// The drag in flight while the bars are arranged, and when arranging began, which the tiles
/// jiggle from.
pub(crate) struct Arranging {
    since: Instant,
    /// The slot and the gap a dragged item would land in.
    aim: Option<(Slot, usize)>,
    /// The item being dragged and where it came from, `None` for one from the customize page.
    held: Option<(Item, Option<(Slot, usize)>)>,
}

struct Installed(Entity<Arranging>);

impl Global for Installed {}

/// An item on its way into a slot or back onto the customize page.
#[derive(Clone)]
pub(crate) struct DraggedItem {
    item: Item,
    from: Option<(Slot, usize)>,
    offset: Point<Pixels>,
}

impl Arranging {
    fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let arranging = cx.new(|_| Self {
                since: Instant::now(),
                aim: None,
                held: None,
            });
            cx.set_global(Installed(arranging));
        }
        cx.global::<Installed>().0.clone()
    }

    fn read(cx: &App) -> Option<&Self> {
        cx.try_global::<Installed>()
            .map(|installed| installed.0.read(cx))
    }

    /// Where a dragged item would land right now.
    fn aim(cx: &App) -> Option<(Slot, usize)> {
        Self::read(cx)
            .and_then(|this| this.aim)
            .filter(|_| cx.has_active_drag())
    }

    fn held(cx: &App) -> Option<(Item, Option<(Slot, usize)>)> {
        Self::read(cx)
            .and_then(|this| this.held)
            .filter(|_| cx.has_active_drag())
    }

    fn set_aim(aim: Option<(Slot, usize)>, cx: &mut App) {
        Self::entity(cx).update(cx, |this, cx| {
            if this.aim != aim {
                this.aim = aim;
                cx.notify();
            }
        });
    }

    fn hold(item: Item, from: Option<(Slot, usize)>, cx: &mut App) {
        Self::entity(cx).update(cx, |this, cx| {
            this.held = Some((item, from));
            this.aim = None;
            cx.notify();
        });
    }

    /// Forgets the drag and answers where it was aimed. gpui takes the drag out of `cx` before
    /// it calls a drop listener, so this reads the aim as it stands rather than through `aim`.
    fn let_go(cx: &mut App) -> Option<(Slot, usize)> {
        Self::entity(cx).update(cx, |this, cx| {
            this.held = None;
            cx.notify();
            this.aim.take()
        })
    }

    /// Where the tile `seed` is in its sway now, from -1 to 1, `lag` of a full sway behind. Still
    /// while motion is reduced.
    fn sway(seed: usize, lag: f32, cx: &App) -> f32 {
        let Some(since) = Self::read(cx).map(|this| this.since) else {
            return 0.;
        };
        if cx.reduce_motion() {
            return 0.;
        }
        let period = JIGGLE_PERIOD * (1. + (seed % 3) as f32 * JIGGLE_SPREAD);
        let phase = seed as f32 * PHASE_STEP - lag * TAU;
        (since.elapsed().as_secs_f32() * TAU / period + phase).sin()
    }
}

impl DraggedItem {
    fn new(item: Item, from: Option<(Slot, usize)>) -> Self {
        Self {
            item,
            from,
            offset: Point::default(),
        }
    }

    fn at(mut self, offset: Point<Pixels>) -> Self {
        self.offset = offset;
        self
    }
}

impl Render for DraggedItem {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let full = Arranging::aim(cx).is_some_and(|(slot, _)| slot.variant() == Variant::Full);
        let chip = div()
            .flex()
            .items_center()
            .gap_2()
            .h(theme.metrics.control_small)
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.foreground)
            .shadow_lg()
            .child(glyph(self.item, theme.text(Text::Body), theme.foreground))
            .map(|chip| match full && self.item != Item::Separator {
                true => chip
                    .px_3()
                    .text_size(theme.text(Text::Label))
                    .child(i18n::lookup(label(self.item), None)),
                false => chip.justify_center().w(theme.metrics.control_small),
            });

        div().pl(self.offset.x).pt(self.offset.y).child(chip)
    }
}

/// Whether the bars are being arranged, which they are for as long as the customize page shows.
pub(crate) fn arranging(cx: &App) -> bool {
    router::trail(cx).read(cx).current() == Destination::Customize
}

/// Keeps a bar that is being arranged drawing: every frame while its tiles jiggle, and while a
/// drag is in flight so its drop marker follows the pointer. Called from the render of every
/// view that draws tiles.
pub(crate) fn animate(window: &Window, cx: &App) {
    if arranging(cx) && (!cx.reduce_motion() || cx.has_active_drag()) {
        window.request_animation_frame();
    }
}

/// The items `slot` holds now.
pub(crate) fn items(slot: Slot, cx: &App) -> Vec<Item> {
    Sonora::global(cx)
        .settings
        .read(cx)
        .panels()
        .slot(slot)
        .to_vec()
}

/// The Fluent key naming `item`.
pub(crate) fn label(item: Item) -> &'static str {
    match item {
        Item::Home => NavEntry::Home.key(),
        Item::Search => NavEntry::Search.key(),
        Item::Releases => NavEntry::Releases.key(),
        Item::History => NavEntry::History.key(),
        Item::Settings => NavEntry::Settings.key(),
        Item::Songs => NavEntry::Songs.key(),
        Item::Albums => NavEntry::Albums.key(),
        Item::Artists => NavEntry::Artists.key(),
        Item::Playlists => NavEntry::Playlists.key(),
        Item::Radio => NavEntry::Radio.key(),
        Item::Equalizer => "settings-equalizer",
        Item::Back => "nav-back",
        Item::Forward => "nav-forward",
        Item::Refresh => "app-refresh",
        Item::Fullscreen => "player-fullscreen",
        Item::Lyrics => "lyrics-title",
        Item::Queue => "queue-title",
        Item::Members => "members-title",
        Item::Sessions => "player-sessions",
        Item::QuickSearch => "powerbar-title",
        Item::Separator => "panels-separator",
    }
}

/// The icon standing for `item`.
pub(crate) fn icon(item: Item) -> &'static str {
    match item {
        Item::Home => "icons/house.svg",
        Item::Search => "icons/search.svg",
        Item::Releases => "icons/bell.svg",
        Item::History => "icons/rotate-ccw-clock.svg",
        Item::Settings => "icons/settings.svg",
        Item::Songs => LibraryTab::Songs.icon(),
        Item::Albums => LibraryTab::Albums.icon(),
        Item::Artists => LibraryTab::Artists.icon(),
        Item::Playlists => LibraryTab::Playlists.icon(),
        Item::Radio => "icons/radio.svg",
        Item::Equalizer => "icons/sliders-horizontal.svg",
        Item::Back => "icons/chevron-left.svg",
        Item::Forward => "icons/chevron-right.svg",
        Item::Refresh => "icons/refresh-cw.svg",
        Item::Fullscreen => "icons/maximize.svg",
        Item::Lyrics => "icons/mic-vocal.svg",
        Item::Queue => "icons/list-music.svg",
        Item::Members => "icons/users-round-collaboration.svg",
        Item::Sessions => "icons/monitor-speaker.svg",
        Item::QuickSearch => "icons/rectangle-ellipsis.svg",
        Item::Separator => "icons/minus.svg",
    }
}

/// The page a navigation item opens. Settings opens on the page last visited rather than on the
/// one named here.
pub(crate) fn route(item: Item) -> Option<Destination> {
    Some(match item {
        Item::Home => Destination::Home,
        Item::Search => Destination::Search,
        Item::Releases => Destination::Releases,
        Item::History => Destination::History,
        Item::Settings => Destination::Settings(router::SettingsPage::Providers),
        Item::Songs => Destination::Library(LibraryTab::Songs),
        Item::Albums => Destination::Library(LibraryTab::Albums),
        Item::Artists => Destination::Library(LibraryTab::Artists),
        Item::Playlists => Destination::Library(LibraryTab::Playlists),
        Item::Radio => Destination::Radio,
        Item::Equalizer => Destination::Equalizer,
        _ => return None,
    })
}

/// Whether `item` has anything to show now. New Releases needs a provider that lists them, Radio
/// a station, the right panel's buttons the room for the panel, Lyrics lyrics turned on, and
/// Sessions something to connect to.
pub(crate) fn present(item: Item, window: &Window, cx: &App) -> bool {
    let settings = Sonora::global(cx).settings.read(cx);
    match item {
        Item::Releases => entry_offered(NavEntry::Releases, cx),
        Item::Radio => any_stations(cx),
        Item::Lyrics => SidebarRight::available(window) && settings.lyrics_enabled(),
        Item::Queue | Item::Members => SidebarRight::available(window),
        Item::Sessions => {
            Sonora::global(cx).devices.read(cx).available()
                || Sonora::global(cx).listening.read(cx).available(cx)
        }
        _ => true,
    }
}

/// The button `item` draws in `slot` as `variant`, before it is given anything to do: a row or
/// an icon down the sidebar, and an icon or an icon with its name along a bar.
pub(crate) fn face(item: Item, slot: Slot, variant: Variant, id: SharedString, cx: &App) -> Button {
    let theme = *cx.theme();
    let accent = theme.sidebar_accent;
    let key = label(item);
    let glyph = icon(item);
    let button = match (slot.stacks(), variant) {
        (true, Variant::Full) => {
            return nav_row(id, key, theme.muted_foreground, accent).icon(glyph);
        }
        (true, Variant::Compact) => {
            return nav_icon(id, key, glyph, theme.muted_foreground, accent);
        }
        (false, Variant::Full) => Button::new(id)
            .ghost()
            .small()
            .icon(glyph)
            .label(i18n::lookup(key, None)),
        (false, Variant::Compact) => match slot {
            Slot::Player => Button::new(id).ghost().small().icon(glyph),
            _ => Button::new(id).ghost().icon(glyph).size_8().px_0(),
        },
    };
    let button = match (slot, variant) {
        (_, Variant::Full) => button,
        (Slot::Player, Variant::Compact) => button.tooltip_above(key),
        (_, Variant::Compact) => button.tooltip(key),
    };
    match slot {
        Slot::Player => button,
        _ => button
            .hover(move |style| style.bg(accent))
            .active(move |style| style.bg(accent)),
    }
}

/// The working button of `item` in `slot`, or `None` while it has nothing to show. Refresh and
/// Sessions carry state of their own, so their bars draw them, and so does a separator, which
/// `rule` draws.
pub(crate) fn control(
    item: Item,
    slot: Slot,
    variant: Variant,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    if !present(item, window, cx) {
        return None;
    }
    let theme = *cx.theme();
    let accent = theme.sidebar_accent;
    let id = SharedString::from(format!("{}-{}", slot.id(), item.id()));
    let button = face(item, slot, variant, id, cx);
    // A lit control reads as the page or panel on show: a row down the sidebar takes the accent,
    // a button along a bar the selected look.
    let light = move |button: Button, on: bool| {
        let button = match slot.stacks() {
            true => button.lit(on, accent),
            false => button.selected(on),
        };
        button
            .tint(match on {
                true => theme.foreground,
                false => theme.muted_foreground,
            })
            .when(on, |button| button.aria_selected(true))
    };
    let settings = Sonora::global(cx).settings.read(cx);
    let button =
        match item {
            Item::Separator | Item::Sessions => return None,
            Item::Back | Item::Forward => {
                let navigation = router::trail(cx).read(cx);
                let back = item == Item::Back;
                let can = match back {
                    true => navigation.can_go_back(),
                    false => navigation.can_go_forward(),
                };
                button.disabled(!can).on_click(move |_, _, cx| match back {
                    true => router::back(cx),
                    false => router::forward(cx),
                })
            }
            Item::Refresh => {
                button.on_click(|_, window, cx| window.dispatch_action(Box::new(Refresh), cx))
            }
            Item::Fullscreen => button
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleFullscreen), cx)),
            Item::QuickSearch => button
                .on_click(|_, window, cx| window.dispatch_action(Box::new(TogglePowerbar), cx)),
            Item::Lyrics | Item::Queue | Item::Members => {
                let side = match item {
                    Item::Lyrics => SideTab::Lyrics,
                    Item::Queue => SideTab::Queue,
                    _ => SideTab::Members,
                };
                let showing = settings.sidebar_right_open() && settings.sidebar_right_tab() == side;
                light(button, showing).on_click(move |_, window, cx| {
                    let action: Box<dyn gpui::Action> = match side {
                        SideTab::Lyrics => Box::new(ToggleLyrics),
                        SideTab::Queue => Box::new(ToggleQueue),
                        SideTab::Members => Box::new(ShowMembers),
                    };
                    window.dispatch_action(action, cx);
                })
            }
            item => {
                let destination = route(item)?;
                let active = destination.same_section(&router::trail(cx).read(cx).current());
                light(button, active).on_click(move |_, window, cx| match item {
                    Item::Search => window.dispatch_action(Box::new(OpenSearch), cx),
                    Item::Settings => open_settings(cx),
                    _ => navigate(destination.clone(), cx),
                })
            }
        };
    Some(button.into_any_element())
}

/// The rule a separator draws: upright along a bar, level down the sidebar.
pub(crate) fn rule(slot: Slot, cx: &App) -> Div {
    let theme = *cx.theme();
    match slot.stacks() {
        true => div()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(theme.metrics.pad)
            .px_2()
            .child(div().w_full().h(RULE).bg(theme.sidebar_border)),
        false => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(theme.metrics.control_small)
            .px_1()
            .child(
                div()
                    .w(RULE)
                    .h(theme.metrics.control_small / 2.)
                    .bg(theme.border),
            ),
    }
}

/// Lays out what a slot draws when it is not being arranged: the controls that have something
/// to show, and the separators that stand between two of them. A separator at either end or next
/// to another is dropped. `drawn` holds each item with its control, `None` for one that draws
/// nothing now.
pub(crate) fn tidy(
    slot: Slot,
    drawn: Vec<(Item, Option<AnyElement>)>,
    cx: &App,
) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = Vec::new();
    let mut ruled = false;
    let mut any = false;
    for (item, element) in drawn {
        match (item, element) {
            (Item::Separator, _) => ruled = any,
            (_, Some(element)) => {
                if std::mem::take(&mut ruled) {
                    out.push(rule(slot, cx).into_any_element());
                }
                any = true;
                out.push(element);
            }
            (_, None) => {}
        }
    }
    out
}

/// Wraps a slot while the bars are arranged: a dashed outline that takes a dragged item, named
/// for screen readers as the list it is. While an item is in flight, every slot that would take
/// it is tinted, the one it would land in more strongly, and the rest fade.
pub(crate) fn frame(slot: Slot, base: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let theme = *cx.theme();
    let held = Arranging::held(cx);
    let fits = held.is_none_or(|(item, _)| item.fits(slot));
    let aimed = Arranging::aim(cx).is_some_and(|(aimed, _)| aimed == slot);
    let glow = match (held.is_some() && fits, aimed) {
        (false, _) => None,
        (true, true) => Some(AIMED_GLOW),
        (true, false) => Some(GLOW),
    };
    let count = items(slot, cx).len();

    base.role(Role::List)
        .aria_label(i18n::lookup(slot.key(), None))
        .relative()
        .flex()
        .map(|this| match slot.stacks() {
            true => this
                .flex_col()
                .gap_1()
                .w_full()
                .min_h(theme.metrics.control),
            false => this
                .items_center()
                .gap_1()
                .min_w(theme.metrics.control * 2.)
                .min_h(theme.metrics.control_small),
        })
        .rounded(theme.radius)
        .border_1()
        .border_dashed()
        .border_color(theme.primary.opacity(OUTLINE))
        .when_some(glow, |this, glow| {
            this.border_color(theme.primary)
                .bg(theme.primary.opacity(glow))
        })
        .when(!fits, |this| this.opacity(BARRED))
        .on_drag_move(move |event: &DragMoveEvent<DraggedItem>, _, cx| {
            let inside = event.bounds.contains(&event.event.position);
            let aimed = Arranging::aim(cx).map(|(aimed, _)| aimed);
            match (inside, aimed == Some(slot)) {
                (true, false) if event.drag(cx).item.fits(slot) => {
                    Arranging::set_aim(Some((slot, count)), cx)
                }
                (false, true) => Arranging::set_aim(None, cx),
                _ => {}
            }
        })
        .can_drop(move |dragged, _, _| {
            dragged
                .downcast_ref::<DraggedItem>()
                .is_some_and(|dragged| dragged.item.fits(slot))
        })
        .on_drop(move |dragged: &DraggedItem, _, cx| land(slot, dragged, cx))
}

/// The tiles of `slot` while the bars are arranged, with the marker where a dragged item would
/// land.
pub(crate) fn tiles(slot: Slot, variant: Variant, window: &Window, cx: &App) -> Vec<AnyElement> {
    let held = items(slot, cx);
    let aim = Arranging::aim(cx)
        .filter(|(aimed, _)| *aimed == slot)
        .map(|(_, gap)| gap);
    let count = held.len();
    let mut tiles = Vec::new();
    for (index, item) in held.into_iter().enumerate() {
        if aim == Some(index) {
            tiles.push(marker(slot, cx));
        }
        tiles.push(tile(item, slot, variant, index, count, window, cx));
    }
    if aim.is_some_and(|gap| gap >= count) {
        tiles.push(marker(slot, cx));
    }
    tiles
}

/// One item drawn as a tile: jiggling unless motion is reduced, draggable, and with the badge
/// that takes it out of its slot under the pointer.
fn tile(
    item: Item,
    slot: Slot,
    variant: Variant,
    index: usize,
    count: usize,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = *cx.theme();
    let key = format!("{}-{}-{index}", slot.id(), item.id());
    let turn = jiggle(seed(item) + index, cx);
    let lifted = Arranging::held(cx).is_some_and(|(_, from)| from == Some((slot, index)));
    let resting = !present(item, window, cx);
    let name = i18n::lookup(label(item), None);

    let look = match item {
        Item::Separator => rule(slot, cx).into_any_element(),
        _ => face(
            item,
            slot,
            variant,
            SharedString::from(format!("panel-face-{key}")),
            cx,
        )
        .turned(turn)
        .when(slot.stacks() && variant == Variant::Full, |button| {
            button.w_full()
        })
        .into_any_element(),
    };
    let body = div()
        .id(SharedString::from(format!("panel-body-{key}")))
        .flex()
        .items_center()
        .when(slot.stacks(), |this| this.w_full())
        .cursor_grab()
        .child(look)
        .on_drag(
            DraggedItem::new(item, Some((slot, index))),
            |dragged, offset, _, cx| {
                Arranging::hold(dragged.item, dragged.from, cx);
                cx.new(|_| dragged.clone().at(offset))
            },
        )
        .on_drag_move(move |event: &DragMoveEvent<DraggedItem>, _, cx| {
            let (bounds, position) = (event.bounds, event.event.position);
            // A tile answers for the gap on either side too, so a drop between two tiles lands
            // between them rather than at the end of the slot.
            if !bounds.dilate(SLACK).contains(&position) || !event.drag(cx).item.fits(slot) {
                return;
            }
            let after = match slot.stacks() {
                true => position.y > bounds.center().y,
                false => position.x > bounds.center().x,
            };
            Arranging::set_aim(Some((slot, index + usize::from(after))), cx);
        });

    // The badge waits for the pointer, so the bars rest clean while they jiggle.
    let badge = div()
        .id(SharedString::from(format!("panel-remove-{key}")))
        .role(Role::Button)
        .aria_label(t!("panels-remove", name = name.as_ref()))
        .size(BADGE)
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme.foreground)
        .cursor_pointer()
        .child(
            svg()
                .path(icons::path("icons/x.svg"))
                .size(BADGE_ICON)
                .text_color(theme.background),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| remove(slot, index, cx));
    // A sidebar row takes it at its end, where closing a row is expected, and an icon at its top
    // right corner, where a tab or a notice closes.
    let row = slot.stacks() && variant == Variant::Full;
    let corner = div()
        .absolute()
        .invisible()
        .when(!cx.has_active_drag(), |this| {
            this.group_hover(TILE_GROUP, |style| style.visible())
        })
        .map(|this| match row {
            true => this.top_0().bottom_0().right_2().flex().items_center(),
            false => this.top(BADGE_OFFSET).right(BADGE_OFFSET),
        })
        .child(badge);

    div()
        .id(SharedString::from(format!("panel-tile-{key}")))
        .group(TILE_GROUP)
        .role(Role::ListItem)
        .aria_label(name)
        .aria_position_in_set(index + 1)
        .aria_size_of_set(count)
        .relative()
        .flex()
        .items_center()
        .map(|this| match slot.stacks() {
            true => this.w_full(),
            false => this.flex_none(),
        })
        // The bar behind a tile moves the window or opens its own menus on a press.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(lifted, |this| this.opacity(LIFTED))
        .when(resting && !lifted, |this| this.opacity(RESTING))
        .child(body)
        .child(corner)
        .into_any_element()
}

/// The mark where a dragged item would land: a bar across the sidebar, an upright one in a row.
fn marker(slot: Slot, cx: &App) -> AnyElement {
    let theme = *cx.theme();
    match slot.stacks() {
        true => div()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(theme.metrics.pad)
            .px_2()
            .child(div().w_full().h(MARKER).rounded_full().bg(theme.primary))
            .into_any_element(),
        false => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(theme.metrics.pad)
            .h(theme.metrics.control_small)
            .child(
                div()
                    .w(MARKER)
                    .h(theme.metrics.control_small)
                    .rounded_full()
                    .bg(theme.primary),
            )
            .into_any_element(),
    }
}

/// The icon of `item` at `size` in `color`, or the rule a separator draws.
pub(crate) fn glyph(item: Item, size: Pixels, color: Hsla) -> AnyElement {
    glyph_turned(item, size, color, 0.)
}

/// `glyph` tilted by `turn` of a full turn.
pub(crate) fn glyph_turned(item: Item, size: Pixels, color: Hsla, turn: f32) -> AnyElement {
    match item {
        Item::Separator => div()
            .w(RULE * 2.)
            .h(size)
            .rounded_full()
            .bg(color)
            .into_any_element(),
        item => svg()
            .path(icons::path(icon(item)))
            .flex_none()
            .size(size)
            .text_color(color)
            .with_transformation(gpui::Transformation::rotate(gpui::radians(turn * TAU)))
            .into_any_element(),
    }
}

/// A seed that sets one item's jiggle apart from its neighbours'.
pub(crate) fn seed(item: Item) -> usize {
    Item::ALL
        .iter()
        .position(|known| *known == item)
        .unwrap_or_default()
        * 7
}

/// How far the tile `seed` is tilted now, as a part of a full turn.
pub(crate) fn jiggle(seed: usize, cx: &App) -> f32 {
    Arranging::sway(seed, 0., cx) * JIGGLE_DEGREES / 360.
}

/// Where the tile `seed` is in its sway now, from -1 to 1, `lag` of a full sway behind its tilt.
pub(crate) fn sway(seed: usize, lag: f32, cx: &App) -> f32 {
    Arranging::sway(seed, lag, cx)
}

/// Whether the item `from` names is the one being dragged now.
pub(crate) fn lifted(item: Item, from: Option<(Slot, usize)>, cx: &App) -> bool {
    Arranging::held(cx) == Some((item, from))
}

/// Makes `base` draggable as `item` from the customize page.
pub(crate) fn offered(item: Item, base: Stateful<Div>) -> Stateful<Div> {
    base.on_drag(DraggedItem::new(item, None), |dragged, offset, _, cx| {
        Arranging::hold(dragged.item, None, cx);
        cx.new(|_| dragged.clone().at(offset))
    })
}

/// Makes `base` take an item dragged off its slot back onto the customize page.
pub(crate) fn discards(base: Stateful<Div>) -> Stateful<Div> {
    base.on_drop(|dragged: &DraggedItem, _, cx| {
        Arranging::let_go(cx);
        if let Some((slot, index)) = dragged.from {
            remove(slot, index, cx);
        }
    })
}

/// Puts the dragged item where it was aimed in `slot`.
fn land(slot: Slot, dragged: &DraggedItem, cx: &mut App) {
    let Some((_, gap)) = Arranging::let_go(cx).filter(|(aimed, _)| *aimed == slot) else {
        return;
    };
    edit(cx, |panels| {
        panels.place(dragged.item, dragged.from, slot, gap)
    });
}

fn remove(slot: Slot, index: usize, cx: &mut App) {
    edit(cx, |panels| panels.remove(slot, index));
}

/// Adds `item` from the customize page to where it usually stands.
pub(crate) fn add(item: Item, cx: &mut App) {
    edit(cx, |panels| panels.show(item).is_some());
}

/// Puts the bars back the way a first run has them.
pub(crate) fn restore(cx: &mut App) {
    let settings = Sonora::global(cx).settings.clone();
    settings.update(cx, |settings, cx| settings.reset_panels(cx));
}

/// Changes the arrangement with `change`, and keeps it when `change` answers that it moved
/// anything.
fn edit(cx: &mut App, change: impl FnOnce(&mut state::Panels) -> bool) {
    let settings = Sonora::global(cx).settings.clone();
    settings.update(cx, |settings, cx| {
        let mut panels = settings.panels();
        if change(&mut panels) {
            settings.set_panels(panels, cx);
        }
    });
}
