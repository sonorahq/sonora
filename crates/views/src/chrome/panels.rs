//! The items of the title bar, the sidebar and the player bar, and arranging them.
//!
//! Every bar draws the [`Item`]s its [`Slot`]s hold. An item draws as a button in one of two
//! variants: its icon alone, or its icon with its name the way a sidebar row has it. While the
//! customize page shows, each slot draws its items as tiles that can be dragged within the slot,
//! into another slot or back onto the page, which takes them out. The held item follows the
//! pointer as a small card with its icon, and the items of the slot under it step aside to
//! leave a hole where it would land.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, DragMoveEvent, ElementId, Entity, Global, MouseButton, Pixels,
    Point, Render, SharedString, Size, SpringConfig, Stateful, Window, canvas, div, point, px,
    size, svg,
};
use i18n::t;
use input::{
    OpenSearch, Refresh, ShowMembers, ToggleFullscreen, ToggleLyrics, TogglePowerbar, ToggleQueue,
};
use router::{Destination, LibraryTab, NavEntry, navigate, open_settings};
use state::{Item, SideTab, Slot, Sonora, Variant};
use ui::{ActiveTheme as _, Button, Flight, Springs, Sprung, Text};

use crate::chrome::SidebarRight;
use crate::shared::nav::{any_stations, entry_offered, nav_icon, nav_row};

/// How quickly a grabbed item shrinks into the card it is held as.
const SHRINK: SpringConfig = ui::spring(0.3, 0.);
/// How close a held item's shape and size come to where they are heading before they count as
/// there.
const MORPH_REST: f32 = 0.01;
/// A button's icon, the room before it in a row and the room between it and its name, the
/// same as `ui::Button` and `nav_row` draw them.
const ICON: Pixels = px(16.);
const ROW_INSET: Pixels = px(12.);
const ROW_GAP: Pixels = px(10.);
/// A tile on the customize page as shares of a control's height, its corner as a share of the
/// theme's radius, and where its icon's centre and its caption's top stand as shares of its
/// height.
const TILE_WIDTH: f32 = 3.75;
const TILE_HEIGHT: f32 = 2.75;
const TILE_RADIUS: f32 = 2.;
const TILE_ICON: f32 = 0.38;
const TILE_CAPTION: f32 = 0.62;
/// The round badge that takes a tile out of its slot, its glyph and how far past the tile's top
/// right corner it sits.
const BADGE: Pixels = px(16.);
const BADGE_ICON: Pixels = px(10.);
const BADGE_OFFSET: Pixels = px(-4.);
/// The width of the rule a separator draws.
const RULE: Pixels = px(1.);
/// How faded a tile is while its item has nothing to show right now.
const RESTING: f32 = 0.55;
/// The hover group of a tile, which shows its badge.
const TILE_GROUP: &str = "panel-tile";
/// The hover group of the badge, which brightens its cross.
const BADGE_GROUP: &str = "panel-badge";
/// How strong the outline of a slot that can take an item is.
const OUTLINE: f32 = 0.45;
/// The card a held item shrinks into, as a share of a control's height.
const CHIP: f32 = 1.5;
/// Where the pointer holds that card, as shares of its width and height: just below its middle,
/// so the icon stays above the pointer rather than under it.
const CHIP_HOLD: (f32, f32) = (0.5, 1.1);
/// How close to closed a gap comes before it is gone.
const GAP_REST: f32 = 1e-3;

/// The drag in flight while the bars are arranged.
pub(crate) struct Arranging {
    /// The slot and the gap the held item would land in, counted among the slot's items without
    /// it.
    aim: Option<(Slot, usize)>,
    /// The item being dragged and where it came from, `None` for one from the customize page.
    held: Option<(Item, Option<(Slot, usize)>)>,
    /// The room each slot keeps for the held item, by slot.
    gaps: Gaps,
}

/// The room every slot keeps for a held item, shared with the holes that measure it.
type Gaps = Rc<RefCell<[Option<Gap>; Slot::ALL.len()]>>;

/// The room a slot keeps for the held item, which opens and closes rather than jumping.
#[derive(Clone, Copy)]
struct Gap {
    /// How far open it is, from 0 to 1.
    open: Sprung,
    /// How large it is when open, as the hole last measured it.
    size: Size<Pixels>,
    /// Where it stands among the slot's items.
    at: usize,
    /// Whether it closes once the drag is over, as it does after its item left the slot. Any
    /// other gap goes with the drag, since the item it held room for is back in its place.
    closing: bool,
}

struct Installed(Entity<Arranging>);

/// How far the bars show their arranging look, which every bar steps as it draws.
struct Reveal(RefCell<Sprung>);

impl Global for Reveal {}

impl Global for Installed {}

/// An item on its way into a slot or back onto the customize page.
#[derive(Clone)]
pub(crate) struct DraggedItem {
    item: Item,
    from: Option<(Slot, usize)>,
}

/// How an item draws while it is arranged: its icon alone, its icon with its name beside it, a
/// tile on the customize page with its name below, or the card it is held as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Icon,
    Row,
    Tile,
    Chip,
}

/// Where everything of a [`figure`] stands: its size and corner, its icon's size and centre, and
/// how visible its name is beside the icon and below it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    size: Size<Pixels>,
    radius: Pixels,
    icon: Pixels,
    centre: Point<Pixels>,
    beside: f32,
    below: f32,
    /// How solid the card behind it is.
    fill: f32,
}

/// A pose that springs from one shape to the next.
struct Morph([Sprung; 9]);

/// The held item as it follows the pointer: grabbed at `grab` within its `grabbed` size, it
/// shrinks into a card with its icon alone, so it never hides the slot it is over, and slides
/// above the pointer, so the pointer never hides it.
pub(crate) struct Lifted {
    item: Item,
    grab: Point<Pixels>,
    morph: Morph,
    /// Where the pointer holds the card, as shares of its width and height.
    hold: [Sprung; 2],
}

/// What a slot draws while the bars are arranged.
enum Spot {
    /// An item at `index` in the slot, `rest` among the items left once the held one is out.
    Item {
        item: Item,
        index: usize,
        rest: usize,
    },
    /// The room kept for the held item, which is the hole it would fill while the item is
    /// held, and a gap closing behind it once it left.
    Gap(Option<Item>),
}

impl Arranging {
    fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let arranging = cx.new(|_| Self {
                aim: None,
                held: None,
                gaps: Rc::default(),
            });
            cx.set_global(Installed(arranging));
        }
        cx.global::<Installed>().0.clone()
    }

    fn read(cx: &App) -> Option<&Self> {
        cx.try_global::<Installed>()
            .map(|installed| installed.0.read(cx))
    }

    /// Where the slots show the held item landing.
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

    /// Moves where the held item would land, which the slots show at once.
    fn set_aim(aim: Option<(Slot, usize)>, cx: &mut App) {
        Self::entity(cx).update(cx, |this, cx| {
            if this.aim != aim {
                this.aim = aim;
                cx.notify();
            }
        });
    }

    fn gaps(cx: &App) -> Option<Gaps> {
        Self::read(cx).map(|this| this.gaps.clone())
    }

    /// Picks up `item` from `from`, whose place stays open at `size` so its slot does not move.
    fn hold(item: Item, from: Option<(Slot, usize)>, size: Size<Pixels>, cx: &mut App) {
        Self::entity(cx).update(cx, |this, cx| {
            this.held = Some((item, from));
            this.aim = None;
            let mut gaps = this.gaps.borrow_mut();
            *gaps = Default::default();
            if let Some((slot, at)) = from {
                gaps[slot as usize] = Some(Gap {
                    open: Sprung::at(1.),
                    size,
                    at,
                    closing: false,
                });
            }
            cx.notify();
        });
    }

    /// Lets every gap still open close slowly once the drag is over, but the one in `landed`,
    /// which the item it held room for now fills.
    fn settle(landed: Option<Slot>, cx: &mut App) {
        let Some(gaps) = Self::gaps(cx) else {
            return;
        };
        for (slot, gap) in Slot::ALL.into_iter().zip(gaps.borrow_mut().iter_mut()) {
            match Some(slot) == landed {
                true => *gap = None,
                false => {
                    if let Some(gap) = gap {
                        gap.closing = true;
                    }
                }
            }
        }
    }

    /// Opens a closing gap of `size` at `at` in `slot`, for an item about to leave it.
    fn vacate(slot: Slot, at: usize, size: Size<Pixels>, cx: &mut App) {
        let Some(gaps) = Self::gaps(cx) else {
            return;
        };
        gaps.borrow_mut()[slot as usize] = Some(Gap {
            open: Sprung::at(1.),
            size,
            at,
            closing: true,
        });
    }

    /// Forgets the drag and answers where it was aimed. gpui takes the drag out of `cx` before it
    /// calls a drop listener, so this reads the aim as it stands rather than through `aim`.
    fn let_go(cx: &mut App) -> Option<(Slot, usize)> {
        Self::entity(cx).update(cx, |this, cx| {
            this.held = None;
            cx.notify();
            this.aim.take()
        })
    }
}

impl Shape {
    fn of(variant: Variant) -> Self {
        match variant {
            Variant::Compact => Self::Icon,
            Variant::Full => Self::Row,
        }
    }

    /// Where everything stands in a figure of this shape at `size`.
    pub(crate) fn pose(self, size: Size<Pixels>, cx: &App) -> Pose {
        let theme = cx.theme();
        let middle = size.height / 2.;
        match self {
            Self::Icon => Pose {
                size,
                radius: theme.radius,
                icon: ICON,
                centre: point(size.width / 2., middle),
                beside: 0.,
                below: 0.,
                fill: 0.,
            },
            Self::Row => Pose {
                size,
                radius: theme.radius,
                icon: ICON,
                centre: point(ROW_INSET + ICON / 2., middle),
                beside: 1.,
                below: 0.,
                fill: 0.,
            },
            Self::Tile => Pose {
                size,
                radius: theme.radius * TILE_RADIUS,
                icon: theme.text(Text::Title),
                centre: point(size.width / 2., size.height * TILE_ICON),
                beside: 0.,
                below: 1.,
                fill: 1.,
            },
            Self::Chip => Pose {
                size,
                radius: theme.radius * TILE_RADIUS,
                icon: theme.text(Text::Title),
                centre: point(size.width / 2., middle),
                beside: 0.,
                below: 0.,
                fill: 1.,
            },
        }
    }
}

impl Pose {
    fn parts(self) -> [f32; 9] {
        [
            self.size.width.into(),
            self.size.height.into(),
            self.radius.into(),
            self.icon.into(),
            self.centre.x.into(),
            self.centre.y.into(),
            self.beside,
            self.below,
            self.fill,
        ]
    }

    fn from_parts([width, height, radius, icon, x, y, beside, below, fill]: [f32; 9]) -> Self {
        Self {
            size: size(px(width), px(height)),
            radius: px(radius),
            icon: px(icon),
            centre: point(px(x), px(y)),
            beside,
            below,
            fill,
        }
    }
}

impl Morph {
    fn at(pose: Pose) -> Self {
        Self(pose.parts().map(Sprung::at))
    }

    /// Steps every part towards `pose` and answers the pose drawn now.
    fn follow(&mut self, pose: Pose, window: &Window, cx: &App) -> Pose {
        let target = pose.parts();
        let mut now = target;
        for ((spring, target), now) in self.0.iter_mut().zip(target).zip(now.iter_mut()) {
            *now = spring.follow(target, SHRINK, MORPH_REST, window, cx);
        }
        Pose::from_parts(now)
    }
}

impl Lifted {
    fn new(
        dragged: &DraggedItem,
        grab: Point<Pixels>,
        grabbed: Size<Pixels>,
        shape: Shape,
        cx: &App,
    ) -> Self {
        let share = |grab: Pixels, whole: Pixels| match whole > Pixels::ZERO {
            true => grab / whole,
            false => 0.5,
        };
        Self {
            item: dragged.item,
            grab,
            morph: Morph::at(shape.pose(grabbed, cx)),
            hold: [
                Sprung::at(share(grab.x, grabbed.width)),
                Sprung::at(share(grab.y, grabbed.height)),
            ],
        }
    }
}

impl Render for Lifted {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let side = theme.metrics.control * CHIP;
        let pose = self
            .morph
            .follow(Shape::Chip.pose(size(side, side), cx), window, cx);
        let [x, y] = &mut self.hold;
        let x = x.follow(CHIP_HOLD.0, SHRINK, MORPH_REST, window, cx);
        let y = y.follow(CHIP_HOLD.1, SHRINK, MORPH_REST, window, cx);
        let held = figure(self.item, pose, cx)
            .left(self.grab.x - pose.size.width * x)
            .top(self.grab.y - pose.size.height * y)
            .pixel_snap(false)
            .border_1()
            .border_color(theme.border.opacity(pose.fill))
            .shadow_lg()
            .cursor_grabbing();
        let flight = Flight::new("panels-held", held).follows(false);
        div().child(match sighting(self.item) {
            Some(name) => flight.seen_as(name),
            None => flight,
        })
    }
}

/// Whether the bars are being arranged, which they are for as long as the customize page shows.
pub(crate) fn arranging(cx: &App) -> bool {
    router::trail(cx).read(cx).current() == Destination::Customize
}

/// Sets up how far the bars show their arranging look.
pub(crate) fn install(cx: &mut App) {
    if cx.try_global::<Reveal>().is_none() {
        cx.set_global(Reveal(RefCell::new(Sprung::at(0.))));
    }
}

/// How far the bars show their arranging look, from 0 to 1: their slots' outlines and the room
/// inside them grow in as the customize page opens and shrink away as it closes.
fn revealed(cx: &App) -> f32 {
    cx.try_global::<Reveal>()
        .map_or(0., |reveal| reveal.0.borrow().position())
}

/// Whether the bars draw their items as tiles: while they are arranged, and until their
/// arranging look has gone once the customize page closes.
pub(crate) fn tiled(cx: &App) -> bool {
    arranging(cx) || revealed(cx) > 0.
}

/// Steps the bars' arranging look, and keeps a bar that is being arranged drawing every frame
/// while a drag is in flight, so its items step aside as the pointer moves. Called from the render of every view that draws
/// tiles.
pub(crate) fn animate(window: &Window, cx: &App) {
    if let Some(reveal) = cx.try_global::<Reveal>() {
        let target = match arranging(cx) {
            true => 1.,
            false => 0.,
        };
        reveal
            .0
            .borrow_mut()
            .follow(target, Springs::REORDER, GAP_REST, window, cx);
    }
    if arranging(cx) && cx.has_active_drag() {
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
/// for screen readers as the list it is. While an item is in flight, only the slots that can
/// take it keep their outline.
pub(crate) fn frame(slot: Slot, base: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let theme = *cx.theme();
    let open = Arranging::held(cx).is_none_or(|(item, _)| item.fits(slot));
    let end = spots(slot, cx)
        .iter()
        .filter(|spot| matches!(spot, Spot::Item { .. }))
        .count();

    // The outline and the room inside it grow in with the customize page, so the bars ease
    // into their arranging look rather than jump.
    let shown = revealed(cx);
    let room = theme.metrics.pad / 2. * shown;
    // The outline lies over the slot rather than around it, so it never moves what it frames.
    let outline = div()
        .absolute()
        .inset_0()
        .rounded(theme.radius)
        .border_1()
        .border_dashed()
        .border_color(match open {
            true => theme.primary.opacity(OUTLINE * shown),
            false => gpui::transparent_black(),
        });

    base.role(Role::List)
        .aria_label(i18n::lookup(slot.key(), None))
        .relative()
        .flex()
        .pixel_snap(shown >= 1.)
        .map(|this| match slot.stacks() {
            true => this
                .flex_col()
                .gap_1()
                .w_full()
                .p(room)
                .min_h(theme.metrics.control * shown),
            false => this
                .items_center()
                .gap_1()
                .px(room)
                .min_w(theme.metrics.control * 2. * shown)
                .min_h(theme.metrics.control_small * shown),
        })
        .child(outline)
        .on_drag_move(move |event: &DragMoveEvent<DraggedItem>, _, cx| {
            let inside = event.bounds.contains(&event.event.position);
            let dragged = event.drag(cx).clone();
            // Until the pointer reaches another slot, the hole stays in the one the item came
            // from, so the pointer is home there already.
            let toward = Arranging::read(cx)
                .and_then(|this| this.aim)
                .or(dragged.from)
                .map(|(aimed, _)| aimed);
            match (inside, toward == Some(slot)) {
                (true, false) if dragged.item.fits(slot) => {
                    Arranging::set_aim(Some((slot, end)), cx)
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

/// What `slot` draws while the bars are arranged: its items, without the one being dragged out
/// of it, and the hole where the held item would land. An item dragged out of the slot leaves
/// its hole behind until the pointer rests on another slot.
fn spots(slot: Slot, cx: &App) -> Vec<Spot> {
    let held = Arranging::held(cx);
    let origin = held
        .and_then(|(_, from)| from)
        .filter(|(from, _)| *from == slot)
        .map(|(_, index)| index);
    let mut spots: Vec<Spot> = items(slot, cx)
        .into_iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != origin)
        .enumerate()
        .map(|(rest, (index, item))| Spot::Item { item, index, rest })
        .collect();
    let gap = match Arranging::aim(cx) {
        Some((aimed, gap)) if aimed == slot => Some(gap),
        Some(_) => None,
        None => origin,
    };
    let kept = Arranging::gaps(cx).and_then(|gaps| gaps.borrow()[slot as usize]);
    match (gap, held) {
        (Some(gap), Some((item, _))) => {
            spots.insert(gap.min(spots.len()), Spot::Gap(Some(item)));
        }
        _ => {
            if let Some(kept) = kept.filter(|kept| cx.has_active_drag() || kept.closing) {
                spots.insert(kept.at.min(spots.len()), Spot::Gap(None));
            }
        }
    }
    spots
}

/// How many tiles and holes `slot` draws while the bars are arranged.
pub(crate) fn shown(slot: Slot, cx: &App) -> usize {
    spots(slot, cx).len()
}

/// The tiles of `slot` while the bars are arranged, with the hole the held item would fill.
pub(crate) fn tiles(slot: Slot, variant: Variant, window: &Window, cx: &App) -> Vec<AnyElement> {
    let spots = spots(slot, cx);
    let count = spots.len();
    spots
        .into_iter()
        .enumerate()
        .map(|(place, spot)| match spot {
            Spot::Gap(held) => gap(slot, variant, held, place, window, cx),
            Spot::Item { item, index, rest } => tile(
                item,
                slot,
                variant,
                (index, rest),
                (place, count),
                window,
                cx,
            ),
        })
        .collect()
}

/// One item drawn as a tile: draggable, sliding to its new place as the items around it move,
/// and with the badge that takes it out of its slot under the pointer. `at` is its index in the
/// slot and among the items left once the held one is out, `place` its place among what the
/// slot draws and how many that is.
fn tile(
    item: Item,
    slot: Slot,
    variant: Variant,
    (index, rest): (usize, usize),
    (place, count): (usize, usize),
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = *cx.theme();
    let key = format!("{}-{}-{index}", slot.id(), item.id());
    let resting = !present(item, window, cx);
    let name = i18n::lookup(label(item), None);
    let shape = Shape::of(variant);
    let measured = Rc::new(Cell::new(Size::default()));

    let look = match item {
        Item::Separator => rule(slot, cx).into_any_element(),
        _ => face(
            item,
            slot,
            variant,
            SharedString::from(format!("panel-face-{key}")),
            cx,
        )
        .when(slot.stacks() && variant == Variant::Full, |button| {
            button.w_full()
        })
        .into_any_element(),
    };
    let body = div()
        .id(SharedString::from(format!("panel-body-{key}")))
        .relative()
        .flex()
        .items_center()
        .when(slot.stacks(), |this| this.w_full())
        .cursor_grab()
        .child(look)
        .child(measure(measured.clone()))
        .on_drag(
            DraggedItem {
                item,
                from: Some((slot, index)),
            },
            {
                let measured = measured.clone();
                move |dragged, grab, _, cx| {
                    let size = measured.get();
                    Arranging::hold(dragged.item, dragged.from, size, cx);
                    cx.new(|cx| Lifted::new(dragged, grab, size, shape, cx))
                }
            },
        )
        .on_drag_move(move |event: &DragMoveEvent<DraggedItem>, _, cx| {
            let (bounds, position) = (event.bounds, event.event.position);
            if !bounds.contains(&position) || !event.drag(cx).item.fits(slot) {
                return;
            }
            // The pointer past a tile's middle puts the hole after it. The tile then takes the
            // hole's old place, so the pointer stays over the hole and the two never trade back
            // and forth.
            let after = match slot.stacks() {
                true => position.y > bounds.center().y,
                false => position.x > bounds.center().x,
            };
            Arranging::set_aim(Some((slot, rest + usize::from(after))), cx);
        });

    // The badge waits for the pointer, so the bars rest clean. A sidebar row takes it at its end
    // as a plain cross, where closing a row is expected, and an icon as a small round badge at
    // its top right corner, where a tab or a notice closes.
    let row = slot.stacks() && variant == Variant::Full;
    let badge = div()
        .id(SharedString::from(format!("panel-remove-{key}")))
        .role(Role::Button)
        .aria_label(t!("panels-remove", name = name.as_ref()))
        .size(BADGE)
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .group(BADGE_GROUP)
        .when(!row, |this| {
            this.bg(theme.secondary)
                .border_1()
                .border_color(theme.border)
                .shadow_sm()
        })
        .child(
            svg()
                .path(icons::path("icons/x.svg"))
                .size(BADGE_ICON)
                .text_color(theme.muted_foreground)
                .group_hover(BADGE_GROUP, |style| style.text_color(theme.foreground)),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            Arranging::vacate(slot, rest, measured.get(), cx);
            remove(slot, index, cx);
        });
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

    let tile = div()
        .id(SharedString::from(format!("panel-tile-{key}")))
        .group(TILE_GROUP)
        .role(Role::ListItem)
        .aria_label(name)
        .aria_position_in_set(place + 1)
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
        .when(resting, |this| this.opacity(RESTING))
        .child(body)
        .child(corner);
    // A tile keeps its flight by item, so it slides wherever the hole pushes it. A separator
    // can stand in a slot more than once, so it goes by its place.
    let id = match item.repeats() {
        true => key,
        false => item.id().to_owned(),
    };
    let flight = Flight::new(ElementId::Name(format!("panel-flight-{id}").into()), tile)
        .scales_landing()
        .spring(Springs::REORDER)
        .above()
        .reach(BADGE);
    match sighting(item) {
        Some(name) => flight
            .seen_as(name.clone())
            .lands_from(name)
            .recent()
            .into_any_element(),
        None => flight.into_any_element(),
    }
}

/// The room `slot` keeps at `at` for the held item: the hole it would fill, as large as the item
/// would draw there and empty, which opens as it appears and closes once the item leaves. It
/// measures the item's look while it holds room for one, to keep its size as it closes.
fn gap(
    slot: Slot,
    variant: Variant,
    held: Option<Item>,
    at: usize,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let Some(gaps) = Arranging::gaps(cx) else {
        return div().into_any_element();
    };
    let (open, room) = {
        let mut all = gaps.borrow_mut();
        let entry = &mut all[slot as usize];
        let kept = entry.get_or_insert(Gap {
            open: Sprung::at(0.),
            size: Size::default(),
            at,
            closing: false,
        });
        kept.at = at;
        let target = match held {
            Some(_) => 1.,
            None => 0.,
        };
        let open = kept
            .open
            .follow(target, Springs::REORDER, GAP_REST, window, cx);
        let room = kept.size;
        if held.is_none() && open <= GAP_REST {
            *entry = None;
        }
        (open, room)
    };
    let look = held.map(|item| {
        let look = match item {
            Item::Separator => rule(slot, cx).into_any_element(),
            _ => face(item, slot, variant, "panel-hole-face".into(), cx)
                .when(slot.stacks() && variant == Variant::Full, |button| {
                    button.w_full()
                })
                .into_any_element(),
        };
        let gaps = gaps.clone();
        div()
            .absolute()
            .top_0()
            .left_0()
            .flex()
            .items_center()
            .when(slot.stacks(), |this| this.w_full())
            .child(
                div()
                    .invisible()
                    .when(slot.stacks(), |this| this.w_full())
                    .child(look),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        if let Some(kept) = gaps.borrow_mut()[slot as usize].as_mut() {
                            kept.size = bounds.size;
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
    });
    div()
        .id("panel-gap")
        .relative()
        .flex_none()
        .overflow_hidden()
        .pixel_snap(false)
        .map(|this| match slot.stacks() {
            true => this.w_full().h(room.height * open),
            false => this.h(room.height).w(room.width * open),
        })
        .children(look)
        .into_any_element()
}

/// The size of a tile on the customize page.
pub(crate) fn tile_size(cx: &App) -> Size<Pixels> {
    let control = cx.theme().metrics.control;
    size(control * TILE_WIDTH, control * TILE_HEIGHT)
}

/// `item` drawn at `pose`: a card with its icon, and its name beside the icon or below it as
/// far as the pose shows them. The tiles on the customize page and the held item both draw
/// as one.
pub(crate) fn figure(item: Item, pose: Pose, cx: &App) -> Div {
    let theme = *cx.theme();
    let name = i18n::lookup(label(item), None);
    let Pose {
        size,
        radius,
        icon: side,
        centre,
        beside,
        below,
        fill,
    } = pose;
    let after = centre.x + side / 2. + ROW_GAP;
    let room = px(f32::from(size.width - after - ROW_INSET).max(0.));
    div()
        .relative()
        .flex_none()
        .w(size.width)
        .h(size.height)
        .overflow_hidden()
        .rounded(radius)
        .bg(theme.secondary.opacity(fill))
        .text_color(theme.foreground)
        .child(
            svg()
                .path(icons::path(icon(item)))
                .absolute()
                .left(centre.x - side / 2.)
                .top(centre.y - side / 2.)
                .size(side)
                .text_color(theme.foreground),
        )
        .when(beside > 0., |this| {
            this.child(
                div()
                    .absolute()
                    .left(after)
                    .top_0()
                    .w(room)
                    .h(size.height)
                    .flex()
                    .items_center()
                    .opacity(beside)
                    .child(div().truncate().child(name.clone())),
            )
        })
        .when(below > 0., |this| {
            this.child(
                div()
                    .absolute()
                    .left_0()
                    .top(size.height * TILE_CAPTION)
                    .w(size.width)
                    .px(theme.metrics.pad)
                    .text_center()
                    .text_size(theme.text(Text::Label))
                    .text_color(theme.muted_foreground)
                    .opacity(below)
                    .truncate()
                    .child(name),
            )
        })
}

/// Whether the item from the customize page is the one being dragged now.
pub(crate) fn lifted(item: Item, cx: &App) -> bool {
    Arranging::held(cx) == Some((item, None))
}

/// Makes `base`, a tile of `size` on the customize page, draggable as `item`.
pub(crate) fn offered(item: Item, size: Size<Pixels>, base: Stateful<Div>) -> Stateful<Div> {
    base.on_drag(
        DraggedItem { item, from: None },
        move |dragged, grab, _, cx| {
            Arranging::hold(dragged.item, None, size, cx);
            cx.new(|cx| Lifted::new(dragged, grab, size, Shape::Tile, cx))
        },
    )
}

/// The name an item is seen as wherever it draws while the bars are arranged, so it flies from
/// one place to the next: from the page into a slot, out of a slot onto the page, and from
/// the pointer to where it is let go. A separator can stand in many places, so it has none.
pub(crate) fn sighting(item: Item) -> Option<SharedString> {
    (!item.repeats()).then(|| SharedString::from(format!("panel-{}", item.id())))
}

/// An empty element over its parent that notes the parent's size every frame it draws.
fn measure(into: Rc<Cell<Size<Pixels>>>) -> impl IntoElement {
    canvas(move |bounds, _, _| into.set(bounds.size), |_, _, _, _| {})
        .absolute()
        .size_full()
}

/// Makes `base` take an item dragged off its slot back onto the customize page.
pub(crate) fn discards(base: Stateful<Div>) -> Stateful<Div> {
    base.on_drop(|dragged: &DraggedItem, _, cx| {
        Arranging::let_go(cx);
        Arranging::settle(None, cx);
        if let Some((slot, index)) = dragged.from {
            remove(slot, index, cx);
        }
    })
}

/// Puts the dragged item where it was aimed in `slot`. The aim counts the slot's items without
/// the held one, and `Panels::place` counts them with it.
fn land(slot: Slot, dragged: &DraggedItem, cx: &mut App) {
    let Some((_, gap)) = Arranging::let_go(cx).filter(|(aimed, _)| *aimed == slot) else {
        return;
    };
    Arranging::settle(Some(slot), cx);
    let gap = match dragged.from {
        Some((from, index)) if from == slot && gap >= index => gap + 1,
        _ => gap,
    };
    edit(cx, |panels| {
        panels.place(dragged.item, dragged.from, slot, gap)
    });
}

fn remove(slot: Slot, index: usize, cx: &mut App) {
    edit(cx, |panels| panels.remove(slot, index));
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
