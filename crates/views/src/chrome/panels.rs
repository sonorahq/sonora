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
use std::time::{Duration, Instant};

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Div, DragMoveEvent, ElementId, Entity, Global,
    Hsla, MouseButton, MouseUpEvent, Pixels, Point, Render, SharedString, Size, SpringConfig,
    Stateful, Window, anchored, canvas, deferred, div, point, px, size, svg,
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
const SHRINK: SpringConfig = ui::spring(0.38, 0.);
/// How quickly a held item's name, card and shadow come and go, and where they start among a
/// pose's parts.
const CARD: SpringConfig = ui::spring(0.22, 0.);
const CARD_PARTS: usize = 6;
/// The smallest a layer may scale an icon, which a layer needs above zero.
const MIN_SCALE: f32 = 0.01;
/// How far off a whole pixel a moving item may be and still draw on it.
const NEAR: f32 = 0.05;
/// How faint a flying item's card is when it shows as its tile's button instead of its own
/// figure.
const BARE: f32 = 0.02;
/// How an item let go flies into its place and turns into what it is there.
const LAND: SpringConfig = ui::spring(0.34, 0.);
/// How close a held item's shape and size come to where they are heading before they count as
/// there.
const MORPH_REST: f32 = 0.01;
/// A button's icon and the room before it in a row, the same as `ui::Button` draws them, and
/// the room between the icon and its name, in rems as `nav_row` sets it.
const ICON: Pixels = px(16.);
const ROW_INSET: Pixels = px(12.);
const ROW_GAP: f32 = 0.625;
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
/// The width of the rule a separator draws, and how far in from the sidebar's edges it stops,
/// in rems.
const RULE: Pixels = px(1.);
const RULE_INSET: f32 = 0.5;
/// How faded a tile is while its item has nothing to show right now.
const RESTING: f32 = 0.55;
/// The hover group of a tile, which shows its badge.
const TILE_GROUP: &str = "panel-tile";
/// The hover group of the badge, which brightens its cross.
const BADGE_GROUP: &str = "panel-badge";
/// How strong the outline of a slot that can take an item is.
const OUTLINE: f32 = 0.35;
/// The card a held item shrinks into, as a share of a control's height.
const CHIP: f32 = 1.5;
/// Where the pointer holds that card, as shares of its width and height: just below its middle,
/// so the icon stays above the pointer rather than under it.
const CHIP_HOLD: (f32, f32) = (0.5, 1.1);
/// The room every bar sets between its items, in rems.
const SPACING: f32 = 0.25;
/// How long a held item keeps the shape of a slot the pointer has just left.
const LINGER: Duration = Duration::from_millis(120);
/// How far past its edge a slot keeps the held item, as a share of the pad metric.
const SAFE: f32 = 0.75;
/// How close to closed a gap comes before it is gone.
const GAP_REST: f32 = 1e-3;

/// A held item as it is let go: the item, where it came from and where it was aimed.
type LetGo = (Item, Option<(Slot, usize)>, Option<(Slot, usize)>);

/// The drag in flight while the bars are arranged.
pub(crate) struct Arranging {
    /// The slot and the gap the held item would land in, counted among the slot's items without
    /// it.
    aim: Option<(Slot, usize)>,
    /// The item being dragged and where it came from, `None` for one from the customize page.
    held: Option<(Item, Option<(Slot, usize)>)>,
    /// The room each slot keeps for the held item, by slot.
    gaps: Gaps,
    /// Where the held item drew last, in the window, and in what pose.
    drawn: Cell<Option<(Pose, Point<Pixels>)>>,
    /// How the held item's shape was moving as it drew last, so a flight carries the motion on
    /// rather than starting it again from rest.
    momentum: Cell<Option<Morph>>,
    /// The item flying into its place after it was let go or taken out of its slot.
    landing: Rc<RefCell<Option<Landing>>>,
    /// The item held at the pointer.
    lift: RefCell<Option<Lift>>,
    /// How strongly each slot's outline shows, by slot: fully while the slot can take the held
    /// item, and not at all while it cannot.
    outlines: RefCell<[Sprung; Slot::ALL.len()]>,
    /// The order each slot drew its items and hole in last frame, a hole as `None`.
    orders: RefCell<[Vec<Option<Item>>; Slot::ALL.len()]>,
    /// Whether each slot's order changed this frame. Its items fly only then, since a hole
    /// that opens or closes already moves them smoothly, and a flight would trail behind it.
    reordered: Cell<[bool; Slot::ALL.len()]>,
}

/// An item flying from where it was let go to where it now stands, turning from the shape it
/// was held as into the one it takes there. Its own tile hides until it lands, so the item never
/// jumps from one size to another.
struct Landing {
    item: Item,
    morph: Morph,
    /// Where it stands in the window.
    at: [Sprung; 2],
    /// Where its tile stands in the window, as what and in what ink when its slot says, once the
    /// tile has drawn.
    to: Option<(Bounds<Pixels>, Shape, Option<f32>)>,
    /// How much of it still shows, for a separator, which fades into the rule it becomes
    /// rather than turning into it.
    fade: Option<Sprung>,
    /// The slot at one end of its flight and how that slot draws it. Off its card it shows as
    /// the very button its tile draws there, so tile and flight hand over without a step.
    face: Option<(Slot, Variant)>,
    /// How far its tile has taken over from it once it came to rest, from 0 to 1. The two
    /// cross over in a few frames, so whatever a fraction of a pixel sets them apart never
    /// shows as a step.
    handover: Option<Sprung>,
    /// Whether its tile has taken over. The flight goes in the next frame.
    landed: bool,
}

/// The room every slot keeps for a held item, shared with the holes that measure it.
type Gaps = Rc<RefCell<[Option<Gap>; Slot::ALL.len()]>>;

/// The room a slot keeps for the held item, which opens and closes rather than jumping.
#[derive(Clone, Copy)]
struct Gap {
    /// How far open it is, from 0 to 1.
    open: Sprung,
    /// Where it stands in the window and how large it is when open, as the hole last measured
    /// it.
    bounds: Bounds<Pixels>,
    /// Where it stands among the slot's items.
    at: usize,
    /// Whether it closes once the drag is over, as it does after its item left the slot. Any
    /// other gap goes with the drag, since the item it held room for is back in its place.
    closing: bool,
    /// The shape the held item takes over the slot.
    shape: Shape,
    /// The slot it opens in.
    slot: Slot,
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
    /// How strongly its shadow lifts it off what is under it.
    lift: f32,
    /// How far its fill is a solid card with an edge rather than the hover tint of a row, from
    /// 0 to 1. A row stays a hovered row while it is held over its bars.
    solid: f32,
    /// How far it is drawn in the full ink of a card or a bar's button rather than the muted ink
    /// of a sidebar row.
    bright: f32,
}

/// A pose that springs from one shape to the next.
#[derive(Clone, Copy)]
struct Morph([Sprung; 12]);

/// The view gpui draws at the pointer while an item is dragged. It draws nothing: the customize
/// page draws the held item over the whole window instead, since gpui composites the bars'
/// layers over what the drag view draws.
pub(crate) struct Lifted;

/// The held item as it follows the pointer: grabbed at `grab` within its `grabbed` size, it
/// turns into what it would be in the slot under the pointer, and anywhere else into a card
/// held above the pointer, so the pointer never hides it.
struct Lift {
    item: Item,
    grab: Point<Pixels>,
    morph: Morph,
    /// Where the pointer holds the card, as shares of its width and height.
    hold: [Sprung; 2],
    /// Where the pointer grabbed it, as shares of its width and height, which it keeps over a
    /// slot so it never slides under the pointer.
    grabbed: (f32, f32),
    /// How far it has lined up with the hole it is over, from 0 to 1, across the slot's run.
    align: Sprung,
    /// The hole it lines up with, kept as it drifts free of a slot it left.
    lined: Option<Gap>,
    /// Where it stands along a bar's run, following the hole it would fill there, so over a bar
    /// it sits in its hole and slides from one hole to the next as the items step aside.
    slide: Option<Sprung>,
    /// When the pointer left the last slot it was over. The item keeps that slot's shape for a
    /// moment, so passing between two slots never flickers through the card.
    away: Option<Instant>,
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
                drawn: Cell::new(None),
                momentum: Cell::new(None),
                landing: Rc::default(),
                lift: RefCell::new(None),
                outlines: RefCell::new([Sprung::at(1.); Slot::ALL.len()]),
                orders: RefCell::default(),
                reordered: Cell::new([true; Slot::ALL.len()]),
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

    /// Picks up `item` from `from`, a slot where it drew as `shape` within `bounds`. Its place
    /// stays open, so the slot does not move, and the pointer starts out aimed at it.
    fn hold(
        item: Item,
        from: Option<(Slot, usize)>,
        (bounds, shape): (Bounds<Pixels>, Shape),
        cx: &mut App,
    ) {
        Self::entity(cx).update(cx, |this, cx| {
            this.held = Some((item, from));
            this.aim = from;
            this.drawn.set(None);
            this.momentum.set(None);
            *this.landing.borrow_mut() = None;
            let mut gaps = this.gaps.borrow_mut();
            *gaps = Default::default();
            if let Some((slot, at)) = from {
                gaps[slot as usize] = Some(Gap {
                    open: Sprung::at(1.),
                    bounds,
                    at,
                    closing: false,
                    shape,
                    slot,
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

    /// Sends `item` flying from `pose` at `origin` in the window to wherever its tile draws next.
    /// A separator can stand in many places, so no tile of its own waits for it: it lands on
    /// `rule`, the hole it was let go over, or fades where it is when it was let go off the bars.
    fn fly(
        item: Item,
        (pose, origin): (Pose, Point<Pixels>),
        momentum: Option<&Morph>,
        rule: Option<(Bounds<Pixels>, Shape)>,
        cx: &App,
    ) {
        let Some(this) = Self::read(cx) else {
            return;
        };
        let (to, fade) = match (item.repeats(), rule) {
            (false, _) => (None, None),
            (true, Some((bounds, shape))) => (Some((bounds, shape, None)), None),
            (true, None) => (
                Some((Bounds::new(origin, pose.size), Shape::Chip, None)),
                Some(Sprung::at(1.)),
            ),
        };
        *this.landing.borrow_mut() = Some(Landing {
            item,
            morph: momentum.copied().unwrap_or_else(|| Morph::at(pose)),
            at: [
                Sprung::at(f32::from(origin.x)),
                Sprung::at(f32::from(origin.y)),
            ],
            to,
            fade,
            face: None,
            handover: None,
            landed: false,
        });
    }

    /// Notes that the flying item shows as `item`'s button in `slot` drawn as `variant` at the
    /// slot's end of its flight.
    fn face(slot: Slot, variant: Variant, cx: &App) {
        if let Some(this) = Self::read(cx)
            && let Some(landing) = this.landing.borrow_mut().as_mut()
        {
            landing.face = Some((slot, variant));
        }
    }

    /// Starts drawing `lift` at the pointer.
    fn lift(lift: Lift, cx: &App) {
        if let Some(this) = Self::read(cx) {
            *this.lift.borrow_mut() = Some(lift);
        }
    }

    /// Opens a closing gap within `bounds` at `at` in `slot`, for an item about to leave it.
    fn vacate(slot: Slot, at: usize, bounds: Bounds<Pixels>, cx: &mut App) {
        let Some(gaps) = Self::gaps(cx) else {
            return;
        };
        gaps.borrow_mut()[slot as usize] = Some(Gap {
            open: Sprung::at(1.),
            bounds,
            at,
            closing: true,
            shape: Shape::Icon,
            slot,
        });
    }

    /// Forgets the drag and answers the item held, where it came from and where it was aimed,
    /// or `None` when nothing was held.
    fn let_go(cx: &mut App) -> Option<LetGo> {
        Self::entity(cx).update(cx, |this, cx| {
            let (item, from) = this.held.take()?;
            cx.notify();
            Some((item, from, this.aim.take()))
        })
    }

    /// The hole in the slot the held item is aimed at, which it turns into, or `None` while it
    /// is aimed at none.
    fn target(cx: &App) -> Option<Gap> {
        // gpui takes the drag out of `cx` while it draws the held item, so this reads the aim
        // as it stands rather than through `aim`.
        let this = Self::read(cx)?;
        let (slot, _) = this.aim?;
        let gap = this.gaps.borrow()[slot as usize]?;
        (gap.bounds.size.width > Pixels::ZERO).then_some(gap)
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
                lift: 0.,
                solid: 0.,
                bright: 0.,
            },
            Self::Row => Pose {
                size,
                radius: theme.radius,
                icon: ICON,
                centre: point(ROW_INSET + ICON / 2., middle),
                beside: 1.,
                below: 0.,
                fill: 0.,
                lift: 0.,
                solid: 0.,
                bright: 0.,
            },
            Self::Tile => Pose {
                size,
                radius: theme.radius * TILE_RADIUS,
                icon: theme.text(Text::Title).round(),
                centre: point(size.width / 2., (size.height * TILE_ICON).round()),
                beside: 0.,
                below: 1.,
                fill: 1.,
                lift: 0.,
                solid: 1.,
                bright: 1.,
            },
            Self::Chip => Pose {
                size,
                radius: theme.radius * TILE_RADIUS,
                icon: theme.text(Text::Title).round(),
                centre: point(size.width / 2., middle),
                beside: 0.,
                below: 0.,
                fill: 1.,
                lift: 1.,
                solid: 1.,
                bright: 1.,
            },
        }
    }
}

impl Pose {
    fn parts(self) -> [f32; 12] {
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
            self.lift,
            self.solid,
            self.bright,
        ]
    }

    fn from_parts(
        [
            width,
            height,
            radius,
            icon,
            x,
            y,
            beside,
            below,
            fill,
            lift,
            solid,
            bright,
        ]: [f32; 12],
    ) -> Self {
        Self {
            size: size(px(width), px(height)),
            radius: px(radius),
            icon: px(icon),
            centre: point(px(x), px(y)),
            beside,
            below,
            fill,
            lift,
            solid,
            bright,
        }
    }

    fn inked(self, bright: f32) -> Self {
        Self { bright, ..self }
    }
}

impl Morph {
    fn at(pose: Pose) -> Self {
        Self(pose.parts().map(Sprung::at))
    }

    /// Steps every part towards `pose` on `config` and answers the pose drawn now.
    fn follow(&mut self, pose: Pose, config: SpringConfig, window: &Window, cx: &App) -> Pose {
        let target = pose.parts();
        let mut now = target;
        // Its name, card and shadow come and go quicker than the shape changes, so a held item
        // hides what it passes over almost at once and never shows a name squeezed by its card.
        for (part, ((spring, target), now)) in self
            .0
            .iter_mut()
            .zip(target)
            .zip(now.iter_mut())
            .enumerate()
        {
            let config = match part >= CARD_PARTS {
                true => CARD,
                false => config,
            };
            *now = spring.follow(target, config, MORPH_REST, window, cx);
        }
        Pose::from_parts(now)
    }
}

impl Lift {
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
            // A row grabbed under the pointer shows its hover tint, so it lifts looking just as
            // it did under the pointer.
            morph: Morph::at(Pose {
                fill: match dragged.item {
                    Item::Separator => 0.,
                    _ => 1.,
                },
                ..match dragged.from {
                    Some((slot, _)) => shape.pose(grabbed, cx).inked(ink(dragged.item, slot, cx)),
                    None => shape.pose(grabbed, cx),
                }
            }),
            hold: [
                Sprung::at(share(grab.x, grabbed.width)),
                Sprung::at(share(grab.y, grabbed.height)),
            ],
            grabbed: (share(grab.x, grabbed.width), share(grab.y, grabbed.height)),
            align: Sprung::at(1.),
            lined: None,
            away: None,
            slide: None,
        }
    }
}

impl Render for Lifted {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Lift {
    /// Steps the held item towards the pose and place the pointer asks for and draws it there,
    /// over the whole window.
    fn draw(&mut self, window: &Window, cx: &App) -> AnyElement {
        let theme = *cx.theme();
        // Over a slot the item turns into what it would be there, held by its icon. Anywhere
        // else it is a card held above the pointer.
        let over = Arranging::target(cx);
        match over {
            Some(_) => self.away = None,
            None => {
                self.away.get_or_insert_with(Instant::now);
            }
        }
        let lingers = self.away.is_some_and(|away| away.elapsed() < LINGER);
        let gap = over.or_else(|| self.lined.filter(|_| lingers));
        let (target, hold) = match gap {
            Some(gap) => {
                let room = gap.bounds.size;
                // Over a slot a held item looks just as it did under the pointer when it was
                // picked up: its row with the hover tint behind it. A separator is the bare rule
                // it will be.
                // Along a bar it sits in its own hole, so it shows as the bare button it will be.
                let pose = Pose {
                    fill: match (self.item, gap.slot.stacks()) {
                        (Item::Separator, _) | (_, false) => 0.,
                        _ => 1.,
                    },
                    ..gap.shape.pose(room, cx).inked(ink(self.item, gap.slot, cx))
                };
                (pose, self.grabbed)
            }
            None => {
                let side = theme.metrics.control * CHIP;
                (Shape::Chip.pose(size(side, side), cx), CHIP_HOLD)
            }
        };
        let pose = self.morph.follow(target, SHRINK, window, cx);
        let [x, y] = &mut self.hold;
        let x = x.follow(hold.0, SHRINK, MORPH_REST, window, cx);
        let y = y.follow(hold.1, SHRINK, MORPH_REST, window, cx);
        // The held item stands where the pointer holds it. Over a slot it also lines up with the
        // hole across the slot's run, so it slides along the slot rather than hanging off it.
        let origin = window.mouse_position() - self.grab;
        let mut left = self.grab.x - pose.size.width * x;
        let mut top = self.grab.y - pose.size.height * y;
        let lined = self.align.follow(
            f32::from(u8::from(gap.is_some())),
            SHRINK,
            MORPH_REST,
            window,
            cx,
        );
        if let Some(gap) = gap {
            self.lined = Some(gap);
        }
        if let Some(gap) = self.lined {
            match gap.slot.stacks() {
                // It lines up with the pixel its hole draws at, so it lands without moving
                // across the slot's run at all.
                true => {
                    let hole = window.pixel_snap(gap.bounds.origin.x);
                    left = left + (hole - origin.x - left) * lined;
                }
                false => {
                    let hole = point(
                        window.pixel_snap(gap.bounds.origin.x),
                        window.pixel_snap(gap.bounds.origin.y),
                    );
                    let free = f32::from(origin.x + left);
                    let x = self.slide.get_or_insert_with(|| Sprung::at(free)).follow(
                        f32::from(hole.x),
                        Springs::REORDER,
                        MORPH_REST,
                        window,
                        cx,
                    );
                    left = left + (px(x) - origin.x - left) * lined;
                    top = top + (hole.y - origin.y - top) * lined;
                }
            }
        }
        // It never leaves the top of the window, where a card held above the pointer would.
        top = top.max(-origin.y);
        // It follows the pointer, which stands on whole pixels, so it draws on them too and
        // stays sharp however it is held.
        let at = origin + point(left, top);
        let at = point(window.pixel_snap(at.x), window.pixel_snap(at.y));
        if let Some(arranging) = Arranging::read(cx) {
            arranging.drawn.set(Some((pose, at)));
            arranging.momentum.set(Some(self.morph));
        }
        let figure = lifted_figure(self.item, crisp(pose, window), 1., cx);
        deferred(anchored().position(at).child(figure))
            .with_priority(2)
            .into_any_element()
    }
}

/// The held item at the pointer, drawn over the whole window, or `None` while nothing is held.
/// The customize page draws it.
pub(crate) fn held(window: &Window, cx: &App) -> Option<AnyElement> {
    let this = Arranging::read(cx).filter(|_| cx.has_active_drag())?;
    let mut lift = this.lift.borrow_mut();
    Some(lift.as_mut()?.draw(window, cx))
}

/// Whether the bars are being arranged, which they are for as long as the customize page shows.
pub(crate) fn arranging(cx: &App) -> bool {
    router::trail(cx).read(cx).current() == Destination::Customize
}

/// Sets up how far the bars show their arranging look and the state arranging them keeps.
pub(crate) fn install(cx: &mut App) {
    if cx.try_global::<Reveal>().is_none() {
        cx.set_global(Reveal(RefCell::new(Sprung::at(0.))));
    }
    // A removal before any drag still closes its gap and flies its item, which both live here.
    Arranging::entity(cx);
}

/// How far the bars show their arranging look, from 0 to 1: their slots' outlines and the room
/// inside them grow in as the customize page opens and shrink away as it closes.
fn revealed(cx: &App) -> f32 {
    cx.try_global::<Reveal>()
        .map_or(0., |reveal| reveal.0.borrow().position().max(0.))
}

/// Whether the bars draw their items as tiles: while they are arranged, and until their
/// arranging look has gone once the customize page closes.
pub(crate) fn tiled(cx: &App) -> bool {
    arranging(cx) || revealed(cx) > 0.
}

/// Steps the bars' arranging look, and keeps a bar that is being arranged drawing every frame
/// while a drag is in flight, so its items step aside as the pointer moves, and while an item
/// flies into it, so its tile shows the moment the item lands. Called from the render of every
/// view that draws tiles.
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
    // An item still flying as the customize page closes lands at once, since the page that
    // draws its flight is gone.
    if !arranging(cx)
        && let Some(this) = Arranging::read(cx)
    {
        this.landing.borrow_mut().take();
    }
    let flying = Arranging::read(cx).is_some_and(|this| this.landing.borrow().is_some());
    if arranging(cx) && (cx.has_active_drag() || flying) {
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
    let id = SharedString::from(format!("{}-{}", slot.id(), item.id()));
    let button = face(item, slot, variant, id, cx);
    let light = |button: Button| lit(item, slot, button, cx);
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
                light(button).on_click(move |_, window, cx| {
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
                light(button).on_click(move |_, window, cx| match item {
                    Item::Search => window.dispatch_action(Box::new(OpenSearch), cx),
                    Item::Settings => open_settings(cx),
                    _ => navigate(destination.clone(), cx),
                })
            }
        };
    Some(button.into_any_element())
}

/// Whether the page or panel `item` opens is on show, or `None` for an item that opens neither.
fn on(item: Item, cx: &App) -> Option<bool> {
    let settings = Sonora::global(cx).settings.read(cx);
    let side = match item {
        Item::Lyrics => Some(SideTab::Lyrics),
        Item::Queue => Some(SideTab::Queue),
        Item::Members => Some(SideTab::Members),
        _ => None,
    };
    match (side, route(item)) {
        (Some(side), _) => {
            Some(settings.sidebar_right_open() && settings.sidebar_right_tab() == side)
        }
        (None, Some(destination)) => {
            Some(destination.same_section(&router::trail(cx).read(cx).current()))
        }
        (None, None) => None,
    }
}

/// How far `item` draws in full ink in `slot` rather than muted, just as its button there does:
/// in full when it is on show or along a bar with nothing to show, and muted otherwise.
fn ink(item: Item, slot: Slot, cx: &App) -> f32 {
    match (on(item, cx), slot.stacks()) {
        (Some(true), _) | (None, false) => 1.,
        _ => 0.,
    }
}

/// Lights `button`, the face of `item` in `slot`, when its page or panel is on show: a row down
/// the sidebar takes the accent and a button along a bar the selected look. Its tiles light the
/// same, so the bars do not change as they ease out of arranging.
fn lit(item: Item, slot: Slot, button: Button, cx: &App) -> Button {
    let theme = *cx.theme();
    let Some(on) = on(item, cx) else {
        return button;
    };
    let button = match slot.stacks() {
        true => button.lit(on, theme.sidebar_accent),
        false => button.selected(on),
    };
    button
        .tint(match on {
            true => theme.foreground,
            false => theme.muted_foreground,
        })
        .when(on, |button| button.aria_selected(true))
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
            .px(gpui::rems(RULE_INSET))
            .child(div().w_full().h(RULE).bg(theme.border)),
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
pub(crate) fn frame(slot: Slot, base: Stateful<Div>, window: &Window, cx: &App) -> Stateful<Div> {
    let theme = *cx.theme();
    let open = Arranging::held(cx).is_none_or(|(item, _)| item.fits(slot));
    let end = spots(slot, cx)
        .iter()
        .filter(|spot| matches!(spot, Spot::Item { .. }))
        .count();

    // The outline and the room inside it grow in with the customize page, so the bars ease
    // into their arranging look rather than jump.
    let shown = revealed(cx);
    let outlined = Arranging::read(cx).map_or(1., |this| {
        let target = match open {
            true => 1.,
            false => 0.,
        };
        this.outlines.borrow_mut()[slot as usize].follow(target, CARD, MORPH_REST, window, cx)
    });
    let safe = theme.metrics.pad * SAFE;
    // The room it keeps around its items reaches out past where they stand rather than pushing
    // them in, so they never move as the outline fades in and out around them.
    let snap = |value: Pixels| window.pixel_snap(value);
    let room = snap(theme.metrics.pad / 2.);
    // Its corner follows the corners of the items inside it at the room it keeps around them.
    let radius = theme.radius + room;
    // The outline lies over the slot rather than around it, so it never moves what it frames.
    // It is a solid line, since dashes laid out afresh as the slot grows shimmer along it.
    let outline = div()
        .absolute()
        .inset_0()
        .rounded(radius)
        .border_1()
        .border_color(theme.primary.opacity(OUTLINE * shown * outlined));
    // An empty slot is already as large as one item, so the first one dropped in fills it
    // without the slot growing.
    let one = |side: Pixels| snap(side * shown) + room * 2.;
    let item = item_size(slot, window, cx);

    base.role(Role::List)
        .aria_label(i18n::lookup(slot.key(), None))
        .relative()
        .flex()
        .map(|this| match slot.stacks() {
            true => this.flex_col().min_h(one(item.height)),
            // A bar's slot can be wider than what it holds, so its items sit in its middle
            // rather than against one end.
            false => this
                .items_center()
                .justify_center()
                .min_w(one(item.width))
                .min_h(one(item.height)),
        })
        .gap_0()
        .p(room)
        .m(-room)
        .child(outline)
        .on_drag_move(move |event: &DragMoveEvent<DraggedItem>, _, cx| {
            let position = event.event.position;
            // A bar's slot is barely taller than its buttons, so it takes the item a little
            // before the pointer reaches it, as soon as the held card is over it.
            let stacks = slot.stacks();
            let inside = match stacks {
                true => event.bounds.contains(&position),
                false => event.bounds.dilate(safe).contains(&position),
            };
            // A slot keeps the item a little past where it takes it, so a pointer on the edge
            // does not flip it in and out.
            let near = match stacks {
                true => event.bounds.dilate(safe),
                false => event.bounds.dilate(safe * 2.),
            }
            .contains(&position);
            let item = event.drag(cx).item;
            let toward = Arranging::read(cx)
                .and_then(|this| this.aim)
                .map(|(aimed, _)| aimed);
            match (inside, near, toward == Some(slot)) {
                (true, _, false) if item.fits(slot) => Arranging::set_aim(Some((slot, end)), cx),
                (_, false, true) => Arranging::set_aim(None, cx),
                _ => {}
            }
        })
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

/// `spots` without the separators `tidy` would leave out: one before the first item, after the
/// last, or right after another.
fn tidy_spots(spots: Vec<Spot>) -> Vec<Spot> {
    let rule = |spot: &Spot| {
        matches!(
            spot,
            Spot::Item {
                item: Item::Separator,
                ..
            }
        )
    };
    let mut kept: Vec<Spot> = Vec::new();
    let mut ruled: Option<Spot> = None;
    let mut any = false;
    for spot in spots {
        match rule(&spot) {
            true => {
                if any && ruled.is_none() {
                    ruled = Some(spot);
                }
            }
            false => {
                if let Some(rule) = ruled.take() {
                    kept.push(rule);
                }
                any = any || matches!(spot, Spot::Item { .. });
                kept.push(spot);
            }
        }
    }
    kept
}

/// The tiles of `slot` while the bars are arranged, with the hole the held item would fill.
pub(crate) fn tiles(slot: Slot, variant: Variant, window: &Window, cx: &App) -> Vec<AnyElement> {
    // As the bars ease out of arranging, the items with nothing to show leave first, so the
    // bars end as they will draw.
    let leaving = !arranging(cx);
    let spots: Vec<Spot> = spots(slot, cx)
        .into_iter()
        .filter(|spot| match spot {
            Spot::Item { item, .. } => !leaving || present(*item, window, cx),
            Spot::Gap(_) => true,
        })
        .collect();
    // The bar keeps a separator only between two items, so one at an end or beside another
    // goes as it eases out too.
    let spots = match leaving {
        true => tidy_spots(spots),
        false => spots,
    };
    let count = spots.len();
    if let Some(this) = Arranging::read(cx) {
        let order: Vec<Option<Item>> = spots
            .iter()
            .map(|spot| match spot {
                Spot::Item { item, .. } => Some(*item),
                Spot::Gap(_) => None,
            })
            .collect();
        let mut reordered = this.reordered.get();
        let mut orders = this.orders.borrow_mut();
        reordered[slot as usize] = orders[slot as usize] != order;
        orders[slot as usize] = order;
        this.reordered.set(reordered);
    }
    let room = spacing(window);
    // The slot spaces its items with margins rather than a gap, so a gap closing to nothing
    // takes the room beside it along: before it, or after it when it comes first.
    let mut lead = 1.;
    let mut drawn = Vec::with_capacity(count);
    for (place, spot) in spots.into_iter().enumerate() {
        let (element, before) = match spot {
            Spot::Gap(held) => {
                let (element, open) = gap(slot, variant, held, place, window, cx);
                let before = match place {
                    0 => {
                        lead = open;
                        0.
                    }
                    _ => open,
                };
                (element, before)
            }
            Spot::Item { item, index, rest } => {
                let element = tile(
                    item,
                    slot,
                    variant,
                    (index, rest),
                    (place, count),
                    window,
                    cx,
                );
                let before = match place {
                    0 => 0.,
                    1 => lead,
                    _ => 1.,
                };
                (element, before)
            }
        };
        let margin = window.pixel_snap(room * before);
        drawn.push(
            div()
                .flex()
                .map(|this| match slot.stacks() {
                    true => this.w_full().mt(margin),
                    false => this.flex_none().ml(margin),
                })
                .child(element)
                .into_any_element(),
        );
    }
    drawn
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
    let measured = Rc::new(Cell::new(Bounds::default()));
    // An item flying into its place hides its tile until it lands, without taking it out of
    // reach, so it can be picked up again mid-flight.
    let lands = landing(item, cx);

    let look = match item {
        Item::Separator => rule(slot, cx).into_any_element(),
        _ => lit(
            item,
            slot,
            face(
                item,
                slot,
                variant,
                SharedString::from(format!("panel-face-{key}")),
                cx,
            ),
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
        .children(landing_spot(item, shape, Some((slot, variant)), cx))
        .on_drag(
            DraggedItem {
                item,
                from: Some((slot, index)),
            },
            {
                let measured = measured.clone();
                move |dragged, grab, _, cx| {
                    let bounds = measured.get();
                    Arranging::hold(dragged.item, dragged.from, (bounds, shape), cx);
                    Arranging::lift(Lift::new(dragged, grab, bounds.size, shape, cx), cx);
                    cx.new(|_| Lifted)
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
        .on_click(move |_, window, cx| {
            let bounds = measured.get();
            Arranging::vacate(slot, rest, bounds, cx);
            if !item.repeats() {
                let pose = shape.pose(bounds.size, cx).inked(ink(item, slot, cx));
                let from = point(
                    window.pixel_snap(bounds.origin.x),
                    window.pixel_snap(bounds.origin.y),
                );
                Arranging::fly(item, (pose, from), None, None, cx);
                Arranging::face(slot, variant, cx);
            }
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
        .when_some(lands, |this, shown| this.opacity(shown))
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
    // While it lands its flight holds still, so it shows exactly where the item lands. It flies
    // only when the slot's order changes, and rides a hole opening or closing beside it as is.
    let reordered = Arranging::read(cx).is_none_or(|this| this.reordered.get()[slot as usize]);
    Flight::new(ElementId::Name(format!("panel-flight-{id}").into()), tile)
        .unscaled()
        .follows(lands.is_none() && reordered)
        .spring(Springs::REORDER)
        .reach(BADGE)
        .into_any_element()
}

/// The room `slot` keeps at `at` for the held item: the hole it would fill, as large as the item
/// would draw there and empty, which opens as it appears and closes once the item leaves. It
/// measures the item's look while it holds room for one, to keep its size as it closes, and
/// answers how far open it is, for the room beside it to follow.
fn gap(
    slot: Slot,
    variant: Variant,
    held: Option<Item>,
    at: usize,
    window: &Window,
    cx: &App,
) -> (AnyElement, f32) {
    let Some(gaps) = Arranging::gaps(cx) else {
        return (div().into_any_element(), 0.);
    };
    let (open, room) = {
        let mut all = gaps.borrow_mut();
        let entry = &mut all[slot as usize];
        let kept = entry.get_or_insert(Gap {
            open: Sprung::at(0.),
            bounds: Bounds::default(),
            at,
            closing: false,
            shape: Shape::of(variant),
            slot,
        });
        kept.at = at;
        kept.shape = Shape::of(variant);
        let target = match held {
            Some(_) => 1.,
            None => 0.,
        };
        // The spring swings a little past closed, but a gap never shrinks the slot below its
        // size without it, so it stays shut through the swing and goes once it rests.
        let open = kept
            .open
            .follow(target, Springs::REORDER, GAP_REST, window, cx)
            .max(0.);
        let room = kept.bounds.size;
        if held.is_none() && kept.open.resting() {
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
                            kept.bounds = bounds;
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
    });
    // The slot's spacing beside it shrinks with it, so a gap closing to nothing leaves the slot
    // the size it ends at.
    let element = div()
        .id("panel-gap")
        .relative()
        .flex_none()
        .overflow_hidden()
        .map(|this| match slot.stacks() {
            true => this.w_full().h(window.pixel_snap(room.height * open)),
            false => this.h(room.height).w(window.pixel_snap(room.width * open)),
        })
        .children(look)
        .into_any_element();
    (element, open)
}

/// The room every bar sets between its items, a whole number of device pixels, so a slot that
/// spaces its items with margins while the bars are arranged puts them exactly where the bar
/// does once it eases out.
pub(crate) fn spacing(window: &Window) -> Pixels {
    window.pixel_snap(window.rem_size() * SPACING)
}

/// The size of a tile on the customize page.
pub(crate) fn tile_size(cx: &App) -> Size<Pixels> {
    let control = cx.theme().metrics.control;
    size(control * TILE_WIDTH, control * TILE_HEIGHT)
}

/// `item` drawn at `pose`: a card with its icon, and its name beside the icon or below it as
/// far as the pose shows them, all at `content` of their strength. The tiles on the customize
/// page and the held item both draw as one.
pub(crate) fn figure(item: Item, pose: Pose, content: f32, cx: &App) -> Div {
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
        solid,
        bright,
        ..
    } = pose;
    // On its card it reads in full, and as a row in the muted ink of a resting row, so it
    // settles into its slot without changing colour at once.
    let ink = ui::mix(theme.muted_foreground, theme.foreground, bright);
    let tint = ui::mix(hover(cx), card(cx), solid);
    // A name beside the icon and one below it take turns rather than show at once: each shows
    // only once the other has half gone.
    let turn = |shown: f32, other: f32| shown * (1. - other * 2.).clamp(0., 1.);
    let (beside, below) = (turn(beside, below), turn(below, beside));
    let after = centre.x + side / 2.;
    let room = px(f32::from(size.width - after - ROW_INSET).max(0.));
    div()
        .relative()
        .flex_none()
        .w(size.width)
        .h(size.height)
        .overflow_hidden()
        .rounded(radius)
        .bg(tint.opacity(fill))
        .text_color(ink)
        // Its edge lies over it rather than around it, so the card's edge never moves what it
        // holds off the place its tile draws it.
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(radius)
                .border_1()
                .border_color(theme.border.opacity(fill * solid)),
        )
        .child(
            // The icon draws at a whole size on a whole pixel and grows and slides to its exact
            // size and place as one composited layer, so it changes smoothly rather than a pixel
            // at a time. At rest both are whole and it draws as any icon does.
            {
                let base = px(f32::from(side).round().max(1.));
                let corner = centre - point(base / 2., base / 2.);
                let whole = point(corner.x.floor(), corner.y.floor());
                div()
                    .absolute()
                    .left(whole.x)
                    .top(whole.y)
                    .size(base)
                    .layer_translate(corner - whole)
                    .layer_scale((side / base).max(MIN_SCALE))
                    .child(
                        svg()
                            .path(icons::path(icon(item)))
                            .size(base)
                            .text_color(ink)
                            .opacity(match item {
                                Item::Separator => fill * content,
                                _ => content,
                            }),
                    )
            },
        )
        // A separator off its card is the rule it draws in a slot: level across a wide one,
        // upright in a narrow one.
        .when(item == Item::Separator && fill < 1., |this| {
            let level = size.width >= size.height;
            this.child(
                div()
                    .absolute()
                    .map(|this| match level {
                        true => this
                            .left(gpui::rems(RULE_INSET))
                            .right(gpui::rems(RULE_INSET))
                            .top((size.height - RULE) / 2.)
                            .h(RULE),
                        false => this
                            .top(size.height / 4.)
                            .bottom(size.height / 4.)
                            .left((size.width - RULE) / 2.)
                            .w(RULE),
                    })
                    .bg(theme.border.opacity((1. - fill) * content)),
            )
        })
        // A separator is never named beside its icon, since off its card it is a bare rule.
        // A name sits in a box of a fixed size that only moves as the card changes, on a whole
        // pixel with the rest of the way made up by its layer, so its text never re-centres
        // itself a pixel at a time as the card grows or shrinks.
        .when(beside > 0. && item != Item::Separator, |this| {
            let line = theme.metrics.control;
            let (whole, part) = glide(point(after, centre.y - line / 2.));
            this.child(
                div()
                    .absolute()
                    .left(whole.x)
                    .top(whole.y)
                    .w(room)
                    .h(line)
                    .layer_translate(part)
                    .pl(gpui::rems(ROW_GAP))
                    .flex()
                    .items_center()
                    .opacity(beside * content)
                    .overflow_hidden()
                    .child(div().whitespace_nowrap().child(name.clone())),
            )
        })
        .when(below > 0., |this| {
            let width = tile_size(cx).width;
            let (whole, part) = glide(point((size.width - width) / 2., size.height * TILE_CAPTION));
            this.child(
                div()
                    .absolute()
                    .left(whole.x)
                    .top(whole.y)
                    .w(width)
                    .layer_translate(part)
                    .px(theme.metrics.pad)
                    .text_center()
                    .text_size(theme.text(Text::Label))
                    .text_color(theme.muted_foreground)
                    .opacity(below * content)
                    .truncate()
                    .child(name),
            )
        })
}

/// The size of the icon button `slot` draws, which an empty slot keeps so that the first item
/// dropped in fills it without the slot changing size.
fn item_size(slot: Slot, window: &Window, cx: &App) -> Size<Pixels> {
    let theme = cx.theme();
    let side = match slot {
        Slot::Player => theme.metrics.control_small,
        _ if slot.stacks() => theme.metrics.control,
        _ => window.rem_size() * 2.,
    };
    size(side, side)
}

/// `at` split into the whole pixel below it and the fraction past it, for an element laid out
/// on the pixel and slid the rest of the way by its layer.
fn glide(at: Point<Pixels>) -> (Point<Pixels>, Point<Pixels>) {
    let whole = point(at.x.floor(), at.y.floor());
    (whole, at - whole)
}

/// The colour of an item's card: the theme's secondary fill laid over its background, so a
/// held card hides what it passes over even where the theme lets the window show through.
fn card(cx: &App) -> Hsla {
    let theme = cx.theme();
    let solid = |colour: Hsla| Hsla { a: 1., ..colour };
    ui::mix(
        solid(theme.background),
        solid(theme.secondary),
        theme.secondary.a,
    )
}

/// The hover tint of a row laid over the theme's background, so a held row hides the rows it
/// passes over while it looks just as it did under the pointer.
fn hover(cx: &App) -> Hsla {
    let theme = cx.theme();
    let solid = |colour: Hsla| Hsla { a: 1., ..colour };
    ui::mix(
        solid(theme.background),
        solid(theme.table_hover),
        theme.table_hover.a,
    )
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
            let bounds = Bounds::new(Point::default(), size);
            Arranging::hold(dragged.item, None, (bounds, Shape::Tile), cx);
            Arranging::lift(Lift::new(dragged, grab, size, Shape::Tile, cx), cx);
            cx.new(|_| Lifted)
        },
    )
}

/// How much of `item`'s tile shows while the item flies into its place: nothing until it lands,
/// and `None` once it has landed or while it is not flying. A tile shows whole as soon as the
/// flight has come to rest, so nothing under the flight ever thins as the two cross over.
pub(crate) fn landing(item: Item, cx: &App) -> Option<f32> {
    if item.repeats() {
        return None;
    }
    let this = Arranging::read(cx)?;
    let landing = this.landing.borrow();
    let landing = landing.as_ref().filter(|landing| landing.item == item)?;
    (!landing.landed && landing.handover.is_none()).then_some(0.)
}

/// An empty element over the tile of `item`, drawn as `shape`, that tells the item flying there
/// where it lands, or `None` while it is not flying.
pub(crate) fn landing_spot(
    item: Item,
    shape: Shape,
    face: Option<(Slot, Variant)>,
    cx: &App,
) -> Option<AnyElement> {
    let landing = Arranging::read(cx)?.landing.clone();
    self::landing(item, cx)?;
    let bright = face.map(|(slot, _)| ink(item, slot, cx));
    let spot = canvas(
        move |bounds, _, _| {
            if let Some(landing) = landing.borrow_mut().as_mut() {
                landing.to = Some((bounds, shape, bright));
                if face.is_some() {
                    landing.face = face;
                }
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full();
    Some(spot.into_any_element())
}

/// The item flying into its place, drawn over the whole window, or `None` once it has landed.
/// The customize page draws it, so it flies over the page and the bars alike.
pub(crate) fn flying(window: &Window, cx: &App) -> Option<AnyElement> {
    let this = Arranging::read(cx)?;
    let mut slot = this.landing.borrow_mut();
    let landing = slot.as_mut()?;
    let (pose, at) = match landing.to {
        Some((bounds, shape, bright)) => {
            let pose = landing.morph.follow(
                {
                    let pose = shape.pose(bounds.size, cx);
                    bright.map_or(pose, |bright| pose.inked(bright))
                },
                LAND,
                window,
                cx,
            );
            // A tile draws on whole device pixels, so the item lands on the pixel the tile draws
            // at rather than where layout puts it, and hands over without a step.
            let to = point(
                window.pixel_snap(bounds.origin.x),
                window.pixel_snap(bounds.origin.y),
            );
            let [x, y] = &mut landing.at;
            let x = x.follow(f32::from(to.x), LAND, MORPH_REST, window, cx);
            let y = y.follow(f32::from(to.y), LAND, MORPH_REST, window, cx);
            (pose, point(px(x), px(y)))
        }
        // Its tile has not drawn yet, so it waits where it was for a frame.
        None => {
            window.request_animation_frame();
            let [x, y] = &landing.at;
            (
                Pose::from_parts(landing.morph.0.map(|part| part.position())),
                point(px(x.position()), px(y.position())),
            )
        }
    };
    let fade = landing
        .fade
        .as_mut()
        .map(|fade| fade.follow(0., LAND, MORPH_REST, window, cx));
    let landed = landing.to.is_some()
        && landing.morph.0.iter().all(Sprung::resting)
        && landing.at.iter().all(Sprung::resting)
        && landing.fade.is_none_or(|fade| fade.resting());
    let item = landing.item;
    if landing.landed {
        *slot = None;
        return None;
    }
    // A flight that shows as its tile's own button hands over in one frame, since the two draw
    // alike. One that shows as its own figure fades out over its tile, now whole under it.
    let face = landing.face;
    let handover = match (landed, face) {
        (true, Some(_)) => {
            landing.landed = true;
            window.request_animation_frame();
            0.
        }
        (true, None) => {
            let handover = landing.handover.get_or_insert_with(|| Sprung::at(0.));
            let shown = handover.follow(1., CARD, MORPH_REST, window, cx);
            if handover.resting() {
                landing.landed = true;
            }
            window.request_animation_frame();
            shown
        }
        (false, _) => 0.,
    };
    // A tile with nothing to show now rests faded in its slot, so the flight fades with it as
    // it sheds its card.
    let resting = !present(item, window, cx);
    let dim = match resting {
        true => 1. - (1. - RESTING) * (1. - pose.fill).clamp(0., 1.),
        false => 1.,
    };
    let (whole, part) = split(at, window);
    let pose = crisp(pose, window);
    // Off its card it is its tile's own button, so it lands exactly as its tile draws. A button
    // paints its name past any fade it sits in, so the two take turns rather than cross over,
    // at a moment the card is all but gone and its icon has reached the button's size and place,
    // when they look alike.
    let settled = landing.morph.0[..CARD_PARTS].iter().all(Sprung::resting);
    let bare = pose.fill <= BARE && settled;
    let button = face.filter(|_| bare).map(|(slot, variant)| {
        let button = lit(
            item,
            slot,
            self::face(item, slot, variant, "panel-landing-face".into(), cx),
            cx,
        )
        .hoverless()
        .when(slot.stacks() && variant == Variant::Full, |button| {
            button.w_full()
        });
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .child(match item {
                Item::Separator => rule(slot, cx).into_any_element(),
                _ => button.into_any_element(),
            })
    });
    let content = match face.is_some() && bare {
        true => 0.,
        false => 1.,
    };
    let figure = lifted_figure(item, pose, content, cx)
        .children(button)
        .layer_translate(part)
        .map(|this| {
            let shown = fade.unwrap_or(1.) * (1. - handover) * dim;
            match shown < 1. {
                true => this.opacity(shown),
                false => this,
            }
        });
    Some(
        deferred(anchored().position(whole).child(figure))
            .with_priority(1)
            .into_any_element(),
    )
}

/// `at` split into the device pixel nearest to it and the fraction off it. An element laid out
/// on the whole pixel and moved by the fraction as one composited layer glides between pixels,
/// and one all but on its pixel draws there directly, exactly as a laid out element would.
fn split(at: Point<Pixels>, window: &Window) -> (Point<Pixels>, Point<Pixels>) {
    let whole = point(window.pixel_snap(at.x), window.pixel_snap(at.y));
    let part = at - whole;
    let near = |part: Pixels| f32::from(part).abs() < NEAR;
    match near(part.x) && near(part.y) {
        true => (whole, Point::default()),
        false => (whole, part),
    }
}

/// `pose` with its card on whole device pixels, so the card keeps crisp edges. Its icon moves
/// and grows smoothly on its own layer instead.
fn crisp(pose: Pose, window: &Window) -> Pose {
    let snap = |value: Pixels| window.pixel_snap(value);
    Pose {
        size: size(snap(pose.size.width), snap(pose.size.height)),
        ..pose
    }
}

/// `item` drawn at `pose` the way it shows while it is held or flying, lifted off what is under
/// it by a shadow as strong as the pose asks. It draws on a layer of its own, since gpui
/// composites layers over everything drawn without one, and the items it passes over slide
/// aside on layers.
fn lifted_figure(item: Item, pose: Pose, content: f32, cx: &App) -> Div {
    let mut lifted = div()
        .flex_none()
        .rounded(pose.radius)
        .child(figure(item, pose, content, cx).clip_corners());
    if pose.lift <= 0. {
        return lifted;
    }
    lifted = lifted.shadow_lg();
    if let Some(shadows) = lifted.style().box_shadow.as_mut() {
        for shadow in shadows.iter_mut() {
            shadow.color = shadow.color.opacity(pose.lift);
        }
    }
    lifted
}

/// An empty element over its parent that notes the parent's bounds every frame it draws.
fn measure(into: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    canvas(move |bounds, _, _| into.set(bounds), |_, _, _, _| {})
        .absolute()
        .size_full()
}

/// An empty element that hears every release of a button in the window, before anything under
/// the pointer does, and lets go of the held item there. A listener on an element would miss a
/// release over the bars, which keep the pointer to themselves.
pub(crate) fn catcher() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    release(cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Lets go of the held item where the pointer last aimed it, or takes it out of its slot when
/// the pointer was aimed at no slot, so an item lands where it shows wherever it is let go. The
/// aim counts the slot's items without the held one, and `Panels::place` counts them with it.
fn release(cx: &mut App) {
    if !cx.has_active_drag() {
        return;
    }
    let Some((item, from, aim)) = Arranging::let_go(cx) else {
        return;
    };
    if let Some(drawn) = Arranging::read(cx).and_then(|this| this.drawn.get()) {
        let rule = aim.and_then(|(slot, _)| {
            let gaps = Arranging::gaps(cx)?;
            let gap = gaps.borrow()[slot as usize]?;
            Some((gap.bounds, gap.shape))
        });
        let momentum = Arranging::read(cx).and_then(|this| this.momentum.take());
        Arranging::fly(item, drawn, momentum.as_ref(), rule, cx);
    }
    let Some((slot, gap)) = aim else {
        Arranging::settle(None, cx);
        if let Some((slot, index)) = from {
            remove(slot, index, cx);
        }
        return;
    };
    Arranging::settle(Some(slot), cx);
    let gap = match from {
        Some((from, index)) if from == slot && gap >= index => gap + 1,
        _ => gap,
    };
    edit(cx, |panels| panels.place(item, from, slot, gap));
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
