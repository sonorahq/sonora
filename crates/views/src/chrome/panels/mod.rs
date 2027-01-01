//! The items of the title bar, the sidebar and the player bar, and arranging them.
//!
//! Every bar draws the [`Item`]s its [`Slot`]s hold. An item draws as a button in one of two
//! variants: its icon alone, or its icon with its name the way a sidebar row has it. While the
//! customize page shows, each slot draws its items as tiles that can be dragged within the slot,
//! into another slot or back onto the page, which takes them out. The held item follows the
//! pointer as a small card with its icon, and the items of the slot under it step aside to
//! leave a hole where it would land.

mod tools;
mod trial;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, DispatchPhase, Div, DragMoveEvent, Element,
    ElementId, Entity, Global, GlobalElementId, Hsla, InspectorElementId, LayoutId, MouseButton,
    MouseUpEvent, Pixels, Point, Position, Render, Rgba, SharedString, Size, SpringConfig,
    Stateful, Style, Window, canvas, deferred, div, point, px, size, svg,
};
use i18n::t;
use router::Destination;
use state::{Item, Slot, Sonora, Variant};
use ui::{ActiveTheme as _, Button, Flight, Smooth as _, Springs, Sprung, Text};

pub(crate) use self::tools::Look;
use self::tools::tool;
pub(crate) use self::trial::{Rests, Trial};
use crate::shared::nav::{nav_icon, nav_row};

/// How quickly a grabbed item shrinks into the card it is held as.
const SHRINK: SpringConfig = ui::spring(0.38, 0.);
/// How quickly a held item's name, card and shadow come and go, and where they start among a
/// pose's parts.
const CARD: SpringConfig = ui::spring(0.22, 0.);
const CARD_PARTS: usize = 6;
/// Where a pose keeps how far its words are its field's hint, among its parts.
const HINT_PART: usize = 12;
/// How a field turns into a button or a card and back, and how a slot opens for it or closes
/// behind it. It travels much further than a button does, so it takes longer, and every part of
/// it moves on this one spring so its shape, ink and words change together.
const FIELD_MOTION: SpringConfig = Springs::FLIGHT;
/// The smallest a layer may scale an icon, which a layer needs above zero.
const MIN_SCALE: f32 = 0.01;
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
/// How strong the outline of the slot the held item would land in is.
const OUTLINE: f32 = 0.35;
/// How strongly the ground under a slot that can take an item tints its background.
const GROUND: f32 = 0.05;
/// How strong the dotted edge of a slot that can take an item is.
const EDGE: f32 = 0.35;
/// How far a slot's edge lies outside its ground, so a held row as wide as the slot leaves it
/// in sight.
const EDGE_REACH: Pixels = px(1.);
/// The card a held item shrinks into, as a share of a control's height.
const CHIP: f32 = 1.5;
/// Where the pointer holds that card, as shares of its width and height.
const CHIP_HOLD: (f32, f32) = (0.5, 0.5);
/// How wide a field in a bar is, in field heights.
const FIELD_SPAN: f32 = 12.;
/// The room every bar sets between its items, in rems.
const SPACING: f32 = 0.25;
/// How long a held item keeps a stacking slot's row shape after leaving it, so passing across the
/// library heading never flickers through the card.
const LINGER: Duration = Duration::from_millis(120);
/// How far past its edge a stacking slot keeps the held item, as a share of the pad metric.
const SAFE: f32 = 0.75;
/// How far past its edge a bar slot accepts the held item and keeps it, in pads. The entry band
/// stays narrower than the gap between the title bar and the sidebar so neither steals from the
/// other.
const BAR_INSIDE: f32 = 0.5;
const BAR_NEAR: f32 = 1.;
/// How close to closed a gap comes before it is gone.
const GAP_REST: f32 = 1e-3;
/// How close a surface colour channel has to come to its target before it counts as settled.
const TINT_REST: f32 = 1e-3;
/// Minimum extra card width past the icon and row insets, and the ramp above it, in control
/// heights, so a row's name fades in only once the card is wide enough to hold it cleanly.
const BESIDE_OFFSET: f32 = 0.75;
const BESIDE_RAMP: f32 = 1.5;
/// Tile-width share where the caption finishes fading out as a tile shrinks into a chip, and the
/// ramp above it, keeping caption glyphs well inside the card's rounded corners.
const BELOW_OFFSET: f32 = 0.55;
const BELOW_RAMP: f32 = 0.35;
/// Fixed width given to a morphing row label so its text never reflows while the card resizes.
const LABEL_SPAN: Pixels = px(400.);
/// Smallest deviation from unity that still wraps an icon in a scaled layer.
const SCALE_NEAR: f32 = 1e-3;

/// A held item as it is let go: the item, where it came from and where it was aimed.
type LetGo = (Item, Option<(Slot, usize)>, Option<(Slot, usize)>);
/// Where the held item drew last: its pose, window origin, surface colour and velocity.
type Drawn = (Pose, Point<Pixels>, Tint, [f32; 2]);
/// A landing item's measured target box, shape and optional ink level.
type Target = (Bounds<Pixels>, Shape, Option<f32>);

/// The drag in flight while the bars are arranged.
pub(crate) struct Arranging {
    /// The slot and the gap the held item would land in, counted among the slot's items without
    /// it.
    aim: Option<(Slot, usize)>,
    /// The item being dragged and where it came from, `None` for one from the customize page.
    held: Option<(Item, Option<(Slot, usize)>)>,
    /// The room each slot keeps for the held item, by slot.
    gaps: Gaps,
    /// A just-dropped tile whose gap was still opening on release, kept growing smoothly to 1 so
    /// a quick drop never snaps its slot open in one frame.
    opening: RefCell<[Option<Opening>; Slot::ALL.len()]>,
    /// Where the held item drew last, in the window, with its pose, surface tint and velocity.
    drawn: Cell<Option<Drawn>>,
    /// How the held item's shape was moving as it drew last, so a flight carries the motion on
    /// rather than starting it again from rest.
    momentum: Cell<Option<Morph>>,
    /// The item flying into its place after it was let go or taken out of its slot.
    landing: Rc<RefCell<Option<Landing>>>,
    /// The item held at the pointer.
    lift: RefCell<Option<Lift>>,
    /// How strongly each slot's ground shows, by slot: fully while the slot can take the held
    /// item, and not at all while it cannot.
    outlines: RefCell<[Sprung; Slot::ALL.len()]>,
    /// How strongly each slot's outline shows, by slot: fully while the held item would land in
    /// it, and not at all otherwise.
    aimed: RefCell<[Sprung; Slot::ALL.len()]>,
    /// How far each slot keeps a ring around a field it holds, by slot.
    rings: RefCell<[Sprung; Slot::ALL.len()]>,
    /// The order each slot drew its items and hole in last frame, a hole or landing tile as `None`.
    orders: RefCell<[Vec<Option<Item>>; Slot::ALL.len()]>,
    /// Whether each slot's order changed this frame. Its items fly only then, since a hole
    /// that opens or closes already moves them smoothly, and a flight would trail behind it.
    reordered: Cell<[bool; Slot::ALL.len()]>,
}

/// A newly placed tile finishing its gap's expansion after release.
#[derive(Clone, Copy)]
struct Opening {
    at: usize,
    open: Sprung,
    size: Size<Pixels>,
}

/// An opaque RGB surface colour that springs smoothly between slots, chips and page tiles.
#[derive(Clone, Copy)]
struct Tint([Sprung; 3]);

/// An item flying from where it was let go to where it now stands, turning from the shape it
/// was held as into the one it takes there. Its own tile hides until it lands, so the item never
/// jumps from one size to another.
struct Landing {
    item: Item,
    morph: Morph,
    tint: Tint,
    /// Where it stands in the window.
    at: [Sprung; 2],
    /// Where its tile stands in the window, as what and in what ink when its slot says, once the
    /// tile has drawn.
    to: Option<Target>,
    /// How much of it still shows, for a separator, which fades into the rule it becomes
    /// rather than turning into it.
    fade: Option<Sprung>,
    /// The slot at one end of its flight and how that slot draws it. Off its card it shows as
    /// the very button its tile draws there, so tile and flight hand over without a step.
    face: Option<(Slot, Variant)>,
    /// The slot and index a separator lands at. A slot can hold several separators, so this
    /// names the one tile that hides until the flight lands on it.
    place: Option<(Slot, usize)>,
    /// Whether its tile has taken over. Set during prepaint so every bar swaps on the same frame.
    landed: bool,
}

/// The room every slot keeps for a held item, shared with the holes that measure it.
type Gaps = Rc<RefCell<[Option<Gap>; Slot::ALL.len()]>>;

/// The room a slot keeps for the held item, which opens and closes rather than jumping.
#[derive(Clone, Copy)]
struct Gap {
    /// How far open it is, from 0 to 1.
    open: Sprung,
    /// Where the full-size hole stands in the window, centred on the opening gap, and how large
    /// it is when open.
    bounds: Bounds<Pixels>,
    /// Whether the hole has measured its window origin at least once.
    measured: bool,
    /// Where it stands among the slot's items.
    at: usize,
    /// Whether it closes once the drag is over, as it does after its item left the slot. Any
    /// other gap goes with the drag, since the item it held room for is back in its place.
    closing: bool,
    /// The shape the held item takes over the slot.
    shape: Shape,
    /// How the slot draws the item.
    variant: Variant,
    /// The slot it opens in.
    slot: Slot,
}

struct Installed(Entity<Arranging>);

/// How far the bars show their arranging look, which every bar steps as it draws.
struct Reveal(RefCell<Sprung>);

impl Global for Reveal {}

/// The width the title bar's centre slot lays out its items in, as its frame found it last.
#[derive(Default)]
struct CentreRoom(Cell<Option<Pixels>>);

impl Global for CentreRoom {}

impl Global for Installed {}

/// An item on its way into a slot or back onto the customize page.
#[derive(Clone)]
pub(crate) struct DraggedItem {
    item: Item,
    from: Option<(Slot, usize)>,
}

/// How an item draws while it is arranged: its icon alone, its icon with its name beside it, a
/// tile on the customize page with its name below, the card it is held as, or a field with its
/// icon at the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Icon,
    Row,
    Tile,
    Chip,
    Field,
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
    /// How far the words beside its icon are its field's hint rather than its name.
    hint: f32,
}

/// A pose that springs from one shape to the next.
#[derive(Clone, Copy)]
struct Morph([Sprung; 13]);

/// The view gpui draws at the pointer while an item is dragged. It draws nothing: the customize
/// page draws the held item over the whole window instead, since gpui composites the bars'
/// layers over what the drag view draws.
pub(crate) struct Lifted;

/// The held item as it follows the pointer: grabbed at `grab` inside its tile, it turns into what
/// it would be in the slot under the pointer, and anywhere else into a card centred on the
/// pointer. Its window position runs on continuous springs so moving between free space, bars and
/// the sidebar never teleports or lags behind the hand.
struct Lift {
    item: Item,
    from_stack: bool,
    grab: Point<Pixels>,
    /// Measured window origin at pickup, when non-empty.
    origin: Option<Point<Pixels>>,
    morph: Morph,
    tint: Tint,
    /// Where the pointer holds the card, as shares of its width and height.
    hold: [Sprung; 2],
    /// Where the pointer grabbed it, kept while dragging a sidebar row along the sidebar.
    grabbed: (f32, f32),
    /// Current window origin of the held card, initialised on the first draw.
    at: Option<[Sprung; 2]>,
    /// Whether each axis tracked the pointer last frame rather than a slot's hole.
    prev_follow: [bool; 2],
    /// Target origin last frame, so pointer-following axes move with zero trailing lag.
    prev_target: [f32; 2],
    /// Card size last frame, so a card shrinking inside a bar stays centred on its hole.
    prev_size: [f32; 2],
    last_mouse: Option<Point<Pixels>>,
    /// The slot last aimed at, kept briefly for stacking slots while crossing the library heading.
    last_slot: Option<Gap>,
    /// The slot whose hole anchored `at` last frame.
    anchored_slot: Option<Slot>,
    /// When the pointer left the last slot it was over.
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
            let arranging = cx.new(|cx| {
                // A drag the page closed under never lets go through it, so leaving the page
                // drops whatever is held.
                cx.observe(&router::trail(cx), |this: &mut Self, _, cx| {
                    if !arranging(cx) {
                        this.held = None;
                        this.aim = None;
                        this.lift.borrow_mut().take();
                    }
                })
                .detach();
                Self {
                    aim: None,
                    held: None,
                    gaps: Rc::default(),
                    opening: RefCell::default(),
                    drawn: Cell::new(None),
                    momentum: Cell::new(None),
                    landing: Rc::default(),
                    lift: RefCell::new(None),
                    outlines: RefCell::new([Sprung::at(1.); Slot::ALL.len()]),
                    aimed: RefCell::new([Sprung::at(0.); Slot::ALL.len()]),
                    rings: RefCell::new([Sprung::at(0.); Slot::ALL.len()]),
                    orders: RefCell::default(),
                    reordered: Cell::new([true; Slot::ALL.len()]),
                }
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
        (bounds, shape, variant): (Bounds<Pixels>, Shape, Variant),
        cx: &mut App,
    ) {
        Self::entity(cx).update(cx, |this, cx| {
            this.held = Some((item, from));
            this.aim = from;
            this.drawn.set(None);
            this.momentum.set(None);
            *this.landing.borrow_mut() = None;
            *this.opening.borrow_mut() = Default::default();
            let mut gaps = this.gaps.borrow_mut();
            *gaps = Default::default();
            if let Some((slot, at)) = from {
                gaps[slot as usize] = Some(Gap {
                    open: Sprung::at(1.),
                    bounds,
                    measured: bounds.size.width > Pixels::ZERO,
                    at,
                    closing: false,
                    shape,
                    variant,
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

    /// Sends `item` flying from `drawn` to wherever its tile draws next, starting immediately
    /// toward `initial_to` when the destination hole is already known. A separator can stand in
    /// many places, so it lands on `initial_to` or fades where it is when dropped off the bars.
    fn fly(
        item: Item,
        (pose, origin, tint, velocity): Drawn,
        momentum: Option<&Morph>,
        initial_to: Option<Target>,
        cx: &App,
    ) {
        let Some(this) = Self::read(cx) else {
            return;
        };
        let (to, fade) = match (item.repeats(), initial_to) {
            (false, target) => (target, None),
            (true, Some(target)) => (Some(target), None),
            (true, None) => (
                Some((Bounds::new(origin, pose.size), Shape::Chip, None)),
                Some(Sprung::at(1.)),
            ),
        };
        let mut x = Sprung::at(f32::from(origin.x));
        let mut y = Sprung::at(f32::from(origin.y));
        x.set_velocity(velocity[0]);
        y.set_velocity(velocity[1]);
        *this.landing.borrow_mut() = Some(Landing {
            item,
            morph: momentum.copied().unwrap_or_else(|| Morph::at(pose)),
            tint,
            at: [x, y],
            to,
            fade,
            face: None,
            place: None,
            landed: false,
        });
    }

    /// Notes that the flying separator becomes the one at `index` in `slot`.
    fn place(slot: Slot, index: usize, cx: &App) {
        if let Some(this) = Self::read(cx)
            && let Some(landing) = this.landing.borrow_mut().as_mut()
        {
            landing.place = Some((slot, index));
        }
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
    fn vacate(
        (slot, variant, shape): (Slot, Variant, Shape),
        at: usize,
        bounds: Bounds<Pixels>,
        cx: &mut App,
    ) {
        let Some(gaps) = Self::gaps(cx) else {
            return;
        };
        gaps.borrow_mut()[slot as usize] = Some(Gap {
            open: Sprung::at(1.),
            bounds,
            measured: true,
            at,
            closing: true,
            shape,
            variant,
            slot,
        });
    }

    /// Forgets the drag and answers the item held, where it came from and where it was aimed,
    /// or `None` when nothing was held.
    fn let_go(cx: &mut App) -> Option<LetGo> {
        Self::entity(cx).update(cx, |this, cx| {
            let (item, from) = this.held.take()?;
            this.lift.borrow_mut().take();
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
        (gap.measured && gap.bounds.size.width > Pixels::ZERO).then_some(gap)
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
                hint: 0.,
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
                hint: 0.,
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
                hint: 0.,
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
                hint: 0.,
            },
            Self::Field => {
                let marks = ui::Input::marks(cx);
                Pose {
                    size,
                    radius: cx.theme().radius,
                    icon: marks.icon,
                    centre: point(marks.icon_start + marks.icon / 2., middle),
                    beside: 1.,
                    below: 0.,
                    fill: 1.,
                    lift: 0.,
                    solid: 1.,
                    bright: 0.,
                    hint: 1.,
                }
            }
        }
    }
}

impl Pose {
    fn parts(self) -> [f32; 13] {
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
            self.hint,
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
            hint,
        ]: [f32; 13],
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
            hint,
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

    /// Steps every part towards `pose` on `config` and answers the pose drawn now. A field, or
    /// anything turning into one or out of one, moves every part on [`FIELD_MOTION`] instead.
    fn follow(&mut self, pose: Pose, config: SpringConfig, window: &Window, cx: &App) -> Pose {
        let fielding = self.fielding(pose);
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
            let config = match (fielding, part >= CARD_PARTS) {
                (true, _) => FIELD_MOTION,
                (false, true) => CARD,
                (false, false) => config,
            };
            *now = spring.follow(target, config, MORPH_REST, window, cx);
        }
        Pose::from_parts(now)
    }

    /// Whether the pose is a field or on its way to or from one, heading for `pose`.
    fn fielding(&self, pose: Pose) -> bool {
        pose.hint > 0. || self.0[HINT_PART].position() > MORPH_REST
    }

    /// Keeps `pose`, as `follow` drew it, at least as long as `size` along `slot`, carrying the
    /// spring with it, and answers the pose with how much longer it grew. An item standing in a
    /// hole that is still opening then grows exactly as fast as the hole rather than trailing it.
    fn at_least(&mut self, pose: Pose, slot: Slot, size: Size<Pixels>) -> (Pose, f32) {
        let part = usize::from(slot.stacks());
        let floor = f32::from(axis_size(slot, size));
        let grown = (floor - self.0[part].position()).max(0.);
        self.0[part].shift(grown);
        let mut pose = pose;
        match slot.stacks() {
            true => pose.size.height += px(grown),
            false => pose.size.width += px(grown),
        }
        (pose, grown)
    }
}

impl Tint {
    fn at(colour: Hsla) -> Self {
        let rgba = Rgba::from(colour);
        Self([Sprung::at(rgba.r), Sprung::at(rgba.g), Sprung::at(rgba.b)])
    }

    /// Steps the colour towards `target` on `config` and answers the colour drawn now.
    fn follow(&mut self, target: Hsla, config: SpringConfig, window: &Window, cx: &App) -> Hsla {
        let target = Rgba::from(target);
        let r = self.0[0].follow(target.r, config, TINT_REST, window, cx);
        let g = self.0[1].follow(target.g, config, TINT_REST, window, cx);
        let b = self.0[2].follow(target.b, config, TINT_REST, window, cx);
        Rgba { r, g, b, a: 1. }.into()
    }

    fn current(&self) -> Hsla {
        Rgba {
            r: self.0[0].position(),
            g: self.0[1].position(),
            b: self.0[2].position(),
            a: 1.,
        }
        .into()
    }

    fn resting(&self) -> bool {
        self.0.iter().all(Sprung::resting)
    }
}

impl Lift {
    fn new(
        dragged: &DraggedItem,
        grab: Point<Pixels>,
        bounds: Bounds<Pixels>,
        shape: Shape,
        window: &Window,
        cx: &App,
    ) -> Self {
        let grabbed = bounds.size;
        let share = |grab: Pixels, whole: Pixels| match whole > Pixels::ZERO {
            true => grab / whole,
            false => 0.5,
        };
        let initial_tint = match dragged.from {
            Some((slot, _)) => slot_tint(dragged.item, slot, true, window, cx),
            None => tile_hover_card(cx),
        };
        let origin = (bounds.size.width > Pixels::ZERO && bounds.size.height > Pixels::ZERO)
            .then_some(bounds.origin);
        Self {
            item: dragged.item,
            from_stack: dragged.from.is_some_and(|(slot, _)| slot.stacks()),
            grab,
            origin,
            // An item grabbed under the pointer shows its active press tint, so it lifts looking
            // just as it did on mouse-down.
            morph: Morph::at(snap_icon_centre(
                Pose {
                    fill: match dragged.item {
                        Item::Separator => 0.,
                        _ => 1.,
                    },
                    ..match dragged.from {
                        Some((slot, _)) => {
                            shape.pose(grabbed, cx).inked(ink(dragged.item, slot, cx))
                        }
                        None => shape.pose(grabbed, cx),
                    }
                },
                dragged.from.map(|(slot, _)| slot),
                window,
                cx,
            )),
            tint: Tint::at(initial_tint),
            hold: [
                Sprung::at(share(grab.x, grabbed.width)),
                Sprung::at(share(grab.y, grabbed.height)),
            ],
            grabbed: (share(grab.x, grabbed.width), share(grab.y, grabbed.height)),
            at: None,
            prev_follow: [false, false],
            prev_target: [0., 0.],
            prev_size: [f32::from(grabbed.width), f32::from(grabbed.height)],
            last_mouse: None,
            last_slot: None,
            anchored_slot: dragged.from.map(|(slot, _)| slot),
            away: None,
        }
    }
}

impl Render for Lifted {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Lift {
    /// Steps the held item towards the pose, surface tint and place the pointer asks for and draws
    /// it over the whole window.
    fn draw(&mut self, window: &Window, cx: &App) -> AnyElement {
        let theme = *cx.theme();
        let over = Arranging::target(cx);
        match over {
            Some(gap) => {
                self.away = None;
                self.last_slot = Some(gap);
            }
            None => {
                self.away.get_or_insert_with(Instant::now);
            }
        }
        // Only stacking slots linger their row shape across the gap between Sidebar and Library.
        // Leaving a bar turns immediately into the held card so it pulls away cleanly.
        let lingers = self.away.is_some_and(|away| away.elapsed() < LINGER);
        let shape_gap = over.or_else(|| self.last_slot.filter(|gap| gap.slot.stacks() && lingers));
        let (target, hold, target_tint) = match shape_gap {
            Some(gap) => {
                let pose = snap_icon_centre(
                    Pose {
                        fill: match self.item {
                            Item::Separator => 0.,
                            _ => 1.,
                        },
                        ..gap
                            .shape
                            .pose(held_size(gap, window, cx), cx)
                            .inked(ink(self.item, gap.slot, cx))
                    },
                    Some(gap.slot),
                    window,
                    cx,
                );
                let hold = match self.from_stack && gap.slot.stacks() {
                    true => self.grabbed,
                    false => CHIP_HOLD,
                };
                (
                    pose,
                    hold,
                    slot_tint(self.item, gap.slot, false, window, cx),
                )
            }
            None => {
                let side = theme.metrics.control * CHIP;
                (Shape::Chip.pose(size(side, side), cx), CHIP_HOLD, card(cx))
            }
        };
        let tinting = match self.morph.fielding(target) {
            true => FIELD_MOTION,
            false => CARD,
        };
        let pose = self.morph.follow(target, SHRINK, window, cx);
        let pose = match over {
            Some(gap) => {
                self.morph
                    .at_least(pose, gap.slot, held_size(gap, window, cx))
                    .0
            }
            None => pose,
        };
        let fill_colour = self.tint.follow(target_tint, tinting, window, cx);
        let hx = self.hold[0].follow(hold.0, SHRINK, MORPH_REST, window, cx);
        let hy = self.hold[1].follow(hold.1, SHRINK, MORPH_REST, window, cx);

        let mouse = window.mouse_position();
        let free_x = f32::from(mouse.x - pose.size.width * hx);
        let free_y = f32::from((mouse.y - pose.size.height * hy).max(Pixels::ZERO));
        let now_size = [f32::from(pose.size.width), f32::from(pose.size.height)];
        let in_bar = over.is_some_and(|gap| !gap.slot.stacks());
        let same_bar = in_bar && over.is_some_and(|gap| self.anchored_slot == Some(gap.slot));
        let (targets, follow, springs) = match over {
            Some(gap) if !gap.slot.stacks() => {
                let centre = gap.bounds.center();
                let spring = match same_bar {
                    true => Springs::REORDER,
                    false => SHRINK,
                };
                (
                    [
                        f32::from(centre.x - pose.size.width / 2.),
                        f32::from((centre.y - pose.size.height / 2.).max(Pixels::ZERO)),
                    ],
                    [false, false],
                    [spring, spring],
                )
            }
            Some(gap) => (
                [f32::from(gap.bounds.origin.x), free_y],
                [false, true],
                [SHRINK, SHRINK],
            ),
            None => ([free_x, free_y], [true, true], [SHRINK, SHRINK]),
        };

        let at = match self.at.as_mut() {
            Some(springs_at) => {
                let last = self.last_mouse.unwrap_or(mouse);
                let dm = [f32::from(mouse.x - last.x), f32::from(mouse.y - last.y)];
                let mut pos = [0.; 2];
                for axis in 0..2 {
                    if follow[axis] && self.prev_follow[axis] {
                        springs_at[axis].shift(targets[axis] - self.prev_target[axis]);
                    } else if follow[axis] {
                        springs_at[axis].shift(dm[axis]);
                    } else if in_bar {
                        // It grows and shrinks about its own middle, so only a move of the hole
                        // moves it.
                        springs_at[axis].shift(-(now_size[axis] - self.prev_size[axis]) * 0.5);
                    }
                    pos[axis] = springs_at[axis].follow(
                        targets[axis],
                        springs[axis],
                        MORPH_REST,
                        window,
                        cx,
                    );
                }
                pos
            }
            None => {
                let start = self.origin.unwrap_or_else(|| mouse - self.grab);
                let pos = [f32::from(start.x), f32::from(start.y)];
                self.at = Some([Sprung::at(pos[0]), Sprung::at(pos[1])]);
                pos
            }
        };
        self.prev_follow = follow;
        self.prev_target = targets;
        self.prev_size = now_size;
        self.last_mouse = Some(mouse);
        self.anchored_slot = over.map(|gap| gap.slot);

        let velocity = self
            .at
            .map_or([0., 0.], |at| [at[0].velocity(), at[1].velocity()]);
        let origin = point(px(at[0]), px(at[1]));
        if let Some(arranging) = Arranging::read(cx) {
            arranging
                .drawn
                .set(Some((pose, origin, self.tint, velocity)));
            arranging.momentum.set(Some(self.morph));
        }
        let dim = resting_dim(self.item, pose.solid, window, cx);
        Overlay {
            item: self.item,
            pose,
            fill: fill_colour,
            origin,
            opacity: dim,
            content: 1.,
            button: None,
            priority: 2,
        }
        .draw(window, cx)
    }
}

/// The held item at the pointer, drawn over the whole window, or `None` while nothing is held.
/// The customize page draws it.
pub(crate) fn held(window: &Window, cx: &App) -> Option<AnyElement> {
    let this = Arranging::read(cx).filter(|this| this.held.is_some() && cx.has_active_drag())?;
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
        *this.opening.borrow_mut() = Default::default();
    }
    let moving = Arranging::read(cx).is_some_and(|this| {
        this.landing.borrow().is_some()
            || this.opening.borrow().iter().any(Option::is_some)
            || this
                .gaps
                .borrow()
                .iter()
                .any(|gap| gap.is_some_and(|gap| !gap.open.resting() || gap.closing))
    });
    if arranging(cx) && (cx.has_active_drag() || moving) {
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
    tool(item).label()
}

/// The icon standing for `item`.
fn icon(item: Item) -> &'static str {
    tool(item).icon()
}

/// How `item` draws in `slot`.
pub(crate) fn look(item: Item, slot: Slot) -> Look {
    tool(item).look(slot)
}

/// How wide a bar draws a field, at most. A narrow bar gives it less.
pub(crate) fn field_width(cx: &App) -> Pixels {
    cx.theme().metrics.field * FIELD_SPAN
}

/// The room a slot leaves around a field it holds while the bars are arranged: as much as there
/// is between the field and the slot's edge above and below it.
fn field_ring(slot: Slot, window: &Window, cx: &App) -> Pixels {
    ((item_size(slot, window, cx).height - cx.theme().metrics.control_small) / 2.).max(Pixels::ZERO)
}

/// Notes `room`, the width the title bar's centre slot lays out its items in, so a field drawn
/// there while the bars are arranged takes no more than the working field does, less the ring the
/// slot keeps around it. A change asks for another frame while they are arranged, since the field
/// already drew with the old width.
pub(crate) fn centre_room(room: Pixels, window: &mut Window, cx: &mut App) {
    let room = room - field_ring(Slot::TitleCenter, window, cx) * 2.;
    let changed = cx.default_global::<CentreRoom>().0.replace(Some(room)) != Some(room);
    if changed && tiled(cx) {
        window.refresh();
    }
}

/// How far the ground of the title bar's centre slot reaches past it on either side right now,
/// as the ring it keeps around a field eases in and out. The title bar keeps that much room
/// beside the slot, so the ring never runs over its neighbours.
pub(crate) fn centre_inset(window: &Window, cx: &App) -> Pixels {
    let ringed = Arranging::read(cx).map_or(0., |this| {
        this.rings.borrow()[Slot::TitleCenter as usize].position()
    });
    field_ring(Slot::TitleCenter, window, cx) * ringed * revealed(cx)
}

/// How wide a field draws in `slot` while the bars are arranged: as wide as a bar draws one, or
/// as the title bar's centre slot has room for.
fn field_width_in(slot: Slot, cx: &App) -> Pixels {
    let room = match slot {
        Slot::TitleCenter => cx.try_global::<CentreRoom>().and_then(|room| room.0.get()),
        _ => None,
    };
    room.map_or_else(|| field_width(cx), |room| field_width(cx).min(room))
}

/// The hint `item` shows where it draws as a field, or `None` when it is a button everywhere.
fn hint_of(item: Item) -> Option<SharedString> {
    Slot::ALL
        .into_iter()
        .find_map(|slot| match look(item, slot) {
            Look::Field { hint } => Some(i18n::lookup(hint, None)),
            Look::Button => None,
        })
}

/// The shape `item` takes while it is arranged in `slot` drawn as `variant`.
fn shape_in(item: Item, slot: Slot, variant: Variant) -> Shape {
    match look(item, slot) {
        Look::Button => Shape::of(variant),
        Look::Field { .. } => Shape::Field,
    }
}

/// The still field `item` draws in `slot` while the bars are arranged, or `None` when it is a
/// button there.
fn still(item: Item, slot: Slot, cx: &App) -> Option<AnyElement> {
    let Look::Field { hint } = look(item, slot) else {
        return None;
    };
    Some(
        ui::Input::still(icon(item), i18n::lookup(hint, None), cx)
            .w(field_width_in(slot, cx))
            .into_any_element(),
    )
}

/// Whether `item` stays beside the leave button while the fullscreen player covers the bar.
pub(crate) fn follows_fullscreen(item: Item) -> bool {
    tool(item).follows_fullscreen()
}

/// Whether `item` has anything to show now.
pub(crate) fn present(item: Item, window: &Window, cx: &App) -> bool {
    tool(item).present(window, cx)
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
            .label(i18n::lookup(key, None)),
        (false, Variant::Compact) => Button::new(id).ghost().small().barred(),
    };
    let button = match tool(item).picture(ICON, cx) {
        Some(picture) => button.leading(picture),
        None => button.icon(glyph),
    };
    let button = match (slot.in_player_bar(), variant) {
        (_, Variant::Full) => button,
        (true, Variant::Compact) => button.tooltip_above(key),
        (false, Variant::Compact) => button.tooltip(key),
    };
    match (slot.in_player_bar(), variant) {
        (false, Variant::Full) => button
            .hover(move |style| style.bg(accent))
            .active(move |style| style.bg(accent)),
        _ => button,
    }
}

/// The working button of `item` in `slot`, or `None` while it has nothing to show or its tool
/// is not pressed through it: a separator, which `rule` draws, or an item its bar draws itself.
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
    let tool = tool(item);
    if !tool.pressable() {
        return None;
    }
    let id = SharedString::from(format!("{}-{}", slot.id(), item.id()));
    let button = lit(item, slot, face(item, slot, variant, id, cx), cx)
        .disabled(!tool.enabled(cx))
        .when(tool.awaited(cx), |button| button.status(cx.theme().primary))
        .on_click(move |_, window, cx| tool.press(window, cx));
    Some(button.into_any_element())
}

/// Whether what `item` opens is on show, or `None` for an item that opens nothing to light it by.
fn on(item: Item, cx: &App) -> Option<bool> {
    tool(item).on(cx)
}

/// Whether `item` wears the selected fill now. A tool that only takes full ink never does.
fn chosen(item: Item, cx: &App) -> bool {
    tool(item).selects() && on(item, cx) == Some(true)
}

/// How far `item` draws in full ink in `slot` rather than muted, just as its button there does:
/// in full when it is on show, in a bright slot or along a bar that does not mute what has
/// nothing to show, and muted otherwise. A field keeps the muted ink of its hint.
fn ink(item: Item, slot: Slot, cx: &App) -> f32 {
    if let Look::Field { .. } = look(item, slot) {
        return 0.;
    }
    if slot.bright() {
        return 1.;
    }
    match (on(item, cx), slot.stacks() || slot.muted()) {
        (Some(true), _) | (None, false) => 1.,
        _ => 0.,
    }
}

/// Lights `button`, the face of `item` in `slot`, when its page or panel is on show: a row down
/// the sidebar takes the accent and a button along a bar the selected look, unless its tool only
/// takes full ink. A bright slot keeps its icon in full ink either way. Its tiles light the same,
/// so the bars do not change as they ease out of arranging.
pub(crate) fn lit(item: Item, slot: Slot, button: Button, cx: &App) -> Button {
    let theme = *cx.theme();
    let tool = tool(item);
    let Some(on) = tool.on(cx) else {
        return button.when(slot.muted(), |button| button.tint(theme.muted_foreground));
    };
    let button = match (slot.stacks(), tool.selects()) {
        (_, false) => button,
        (true, true) => button.lit(on, theme.sidebar_accent),
        (false, true) => button.selected(on),
    };
    button
        .tint(match on || slot.bright() {
            true => theme.foreground,
            false => theme.muted_foreground,
        })
        .when(on && tool.selects(), |button| button.aria_selected(true))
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
/// to show, and every separator where it stands, even at an end or beside another. `drawn`
/// holds each item with its control, `None` for one that draws nothing now.
pub(crate) fn lay_out(
    slot: Slot,
    drawn: Vec<(Item, Option<AnyElement>)>,
    cx: &App,
) -> Vec<AnyElement> {
    drawn
        .into_iter()
        .filter_map(|(item, element)| match item {
            Item::Separator => Some(rule(slot, cx).into_any_element()),
            _ => element,
        })
        .collect()
}

/// Wraps a slot while the bars are arranged: a faint ground right under its items that takes a
/// dragged item, named for screen readers as the list it is. While an item is held, only the
/// slots that can take it keep their ground, and the one it would land in is outlined.
pub(crate) fn frame(slot: Slot, base: Stateful<Div>, window: &Window, cx: &App) -> Stateful<Div> {
    let theme = *cx.theme();
    let open = Arranging::held(cx).is_none_or(|(item, _)| item.fits(slot));
    let spots = spots(slot, cx);
    let end = spots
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
    let aimed = Arranging::read(cx).map_or(0., |this| {
        let target = match Arranging::aim(cx).is_some_and(|(aimed, _)| aimed == slot) {
            true => 1.,
            false => 0.,
        };
        this.aimed.borrow_mut()[slot as usize].follow(target, CARD, MORPH_REST, window, cx)
    });
    let safe = theme.metrics.pad * SAFE;
    let bar_inside = theme.metrics.pad * BAR_INSIDE;
    let bar_near = theme.metrics.pad * BAR_NEAR;
    let item = item_size(slot, window, cx);
    // A field is shorter than the slot's buttons, so a slot holding one reaches its ground as
    // far beside it as above and below, and rounds it about the field's own corners. The ring
    // eases in and out as the field comes and goes. It lies outside the slot rather than
    // padding it, so the field keeps its place in layout while the ring grows.
    let fielded = !slot.stacks()
        && spots.iter().any(|spot| match *spot {
            Spot::Item { item, .. } | Spot::Gap(Some(item)) => {
                matches!(look(item, slot), Look::Field { .. })
            }
            Spot::Gap(None) => false,
        });
    let ringed = Arranging::read(cx).map_or(0., |this| {
        let target = match fielded {
            true => 1.,
            false => 0.,
        };
        let mut rings = this.rings.borrow_mut();
        let spring = &mut rings[slot as usize];
        if shown <= 0. {
            spring.jump(target);
        }
        spring.follow(target, FIELD_MOTION, MORPH_REST, window, cx)
    });
    let ring = field_ring(slot, window, cx) * ringed;
    let radius = theme.radius + ring;
    let beside = ring * shown;
    // The ground and its outline lie over the slot rather than around it, so they never move
    // what they hold. The outline is a solid line, since dashes laid out afresh as the slot
    // grows shimmer along it.
    let outline = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(-beside)
        .right(-beside)
        .smooth(radius)
        .bg(theme.foreground.opacity(GROUND * shown * outlined));
    // Its edge is dotted while the slot can take the held item and turns solid in the accent
    // while the item would land in it.
    let edge = |colour: Hsla| {
        div()
            .absolute()
            .top(-EDGE_REACH)
            .bottom(-EDGE_REACH)
            .left(-EDGE_REACH)
            .right(-EDGE_REACH)
            .smooth(radius + EDGE_REACH)
            .border_1()
            .border_color(colour)
    };
    let outline = outline
        .child(
            edge(
                theme
                    .muted_foreground
                    .opacity(EDGE * shown * outlined * (1. - aimed)),
            )
            .border_dashed(),
        )
        .child(edge(
            theme.primary.opacity(OUTLINE * shown * outlined * aimed),
        ));
    // An empty slot is already as large as one item, so the first one dropped in fills it
    // without the slot growing.
    let one = |side: Pixels| side * shown;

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
        .child(outline)
        .on_drag_move(move |event: &DragMoveEvent<DraggedItem>, _, cx| {
            let position = event.event.position;
            // A bar's slot is barely taller than its buttons, so it takes the item a little
            // before the pointer reaches it, stopping short of the sidebar directly beneath it.
            let stacks = slot.stacks();
            let inside = match stacks {
                true => event.bounds.contains(&position),
                false => event.bounds.dilate(bar_inside).contains(&position),
            };
            // A slot keeps the item a little past where it takes it, so a pointer on the edge
            // does not flip it in and out.
            let near = match stacks {
                true => event.bounds.dilate(safe),
                false => event.bounds.dilate(bar_near),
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
/// of it, and the hole where the held item would land. Once the pointer leaves a slot, its hole
/// closes right away so the bar reflects what letting go would do.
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
        _ => None,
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
    let count = spots.len();
    if let Some(this) = Arranging::read(cx) {
        // Treat a tile still landing in place like the gap it replaced so release never trips a
        // one-pixel flight on neighbouring items riding an opening slot.
        let order: Vec<Option<Item>> = spots
            .iter()
            .map(|spot| match spot {
                Spot::Item { item, .. } if landing(*item, cx).is_some() => None,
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
    let alone = count == 1;

    // Step whichever single animated hole or post-drop opening `slot` currently holds so we know
    // its span before drawing the tiles beside it.
    let gap_place = spots.iter().position(|spot| matches!(spot, Spot::Gap(_)));
    let opening = match (gap_place, Arranging::read(cx)) {
        (None, Some(this)) => {
            let mut all = this.opening.borrow_mut();
            let entry = &mut all[slot as usize];
            if let Some(op) = entry.as_mut() {
                if let Some(Spot::Item { item, .. }) = spots.get(op.at) {
                    let config = match shape_in(*item, slot, variant) {
                        Shape::Field => FIELD_MOTION,
                        _ => Springs::REORDER,
                    };
                    let open = op.open.follow(1., config, GAP_REST, window, cx).max(0.);
                    let size = op.size;
                    let at = op.at;
                    let resting = op.open.resting();
                    if resting {
                        *entry = None;
                        None
                    } else {
                        Some((at, open, size))
                    }
                } else {
                    *entry = None;
                    None
                }
            } else {
                None
            }
        }
        _ => None,
    };
    let gap_step = gap_place.and_then(|place| {
        let Spot::Gap(held) = spots[place] else {
            return None;
        };
        Some((
            place,
            step_gap(slot, variant, held, place, alone, window, cx),
        ))
    });
    // A slot alone with its gap or opening grows from an empty slot's size, so an item of another
    // size fills it or leaves it without a step.
    let empty = axis_size(slot, item_size(slot, window, cx));
    let span = |open: f32, full: Size<Pixels>| {
        let unit = axis_size(slot, full);
        match alone {
            true => empty + (unit - empty) * open,
            false => (unit + room) * open,
        }
    };
    let active_span = match (gap_step, opening) {
        (Some((place, (open, full, _))), _) | (None, Some((place, open, full))) => {
            Some((place, span(open, full), full))
        }
        (None, None) => None,
    };

    // The slot spaces its items with margins rather than a gap, splitting `whole` once across the
    // hole and the margin beside it.
    let mut lead = room;
    let mut drawn = Vec::with_capacity(count);
    for (place, spot) in spots.into_iter().enumerate() {
        // A field gives up width to its neighbours in a narrow bar, as the working field does.
        let shrinks = matches!(spot, Spot::Item { item, .. } if shape_in(item, slot, variant) == Shape::Field);
        let (element, margin) = match spot {
            Spot::Gap(held) => {
                let (_, whole, full) = active_span.expect("gap step exists");
                let (size_along, margin) = match (alone, place) {
                    (true, _) => (whole, Pixels::ZERO),
                    (false, 0) => {
                        let after = whole.min(room);
                        lead = after;
                        (whole - after, Pixels::ZERO)
                    }
                    (false, _) => {
                        let before = whole.min(room);
                        (whole - before, before)
                    }
                };
                let element = gap_element(slot, variant, held, full, size_along, cx);
                (element, margin)
            }
            Spot::Item { item, index, rest } => {
                let is_opening = opening.is_some_and(|(at, _, _)| at == place);
                let element = tile(
                    item,
                    (slot, variant),
                    (index, rest),
                    (place, count),
                    window,
                    cx,
                );
                if is_opening {
                    let (_, whole, full) = active_span.expect("opening step exists");
                    let (size_along, margin) = match (alone, place) {
                        (true, _) => (whole, Pixels::ZERO),
                        (false, 0) => {
                            let after = whole.min(room);
                            lead = after;
                            (whole - after, Pixels::ZERO)
                        }
                        (false, _) => {
                            let before = whole.min(room);
                            (whole - before, before)
                        }
                    };
                    let wrapped = opening_element(
                        item,
                        (slot, variant),
                        full,
                        size_along,
                        element,
                        window,
                        cx,
                    );
                    (wrapped, margin)
                } else {
                    let margin = match place {
                        0 => Pixels::ZERO,
                        1 => lead,
                        _ => room,
                    };
                    (element, margin)
                }
            }
        };
        drawn.push(
            div()
                .flex()
                .map(|this| match (slot.stacks(), shrinks) {
                    (true, _) => this.w_full().mt(margin),
                    (false, true) => this.min_w_0().ml(margin),
                    (false, false) => this.flex_none().ml(margin),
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
    (slot, variant): (Slot, Variant),
    (index, rest): (usize, usize),
    (place, count): (usize, usize),
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = *cx.theme();
    let key = format!("{}-{}-{index}", slot.id(), item.id());
    let resting = !present(item, window, cx);
    let name = i18n::lookup(label(item), None);
    let shape = shape_in(item, slot, variant);
    let measured = Rc::new(Cell::new(Bounds::default()));
    let reach = spacing(window);
    // An item flying into its place hides its tile until it lands, without taking it out of
    // reach, so it can be picked up again mid-flight.
    let lands = landing_at(item, slot, index, cx);
    // Once the customize page has closed, the tiles only ease back into buttons, so they can be
    // neither picked up nor taken out of their slot.
    let arranged = arranging(cx);

    let look = match (item, still(item, slot, cx)) {
        (Item::Separator, _) => rule(slot, cx).into_any_element(),
        (_, Some(field)) => field,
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
        .when(shape == Shape::Field, |this| this.min_w_0())
        // A rail's icon stands in the middle of its row, as it does outside arranging.
        .when(slot.stacks() && variant == Variant::Compact, |this| {
            this.justify_center()
        })
        .child(look)
        .child(measure(measured.clone()))
        .children(landing_spot(item, shape, Some((slot, variant, index)), cx))
        .when(arranged, |this| {
            let measured = measured.clone();
            this.cursor_grab().on_drag(
                DraggedItem {
                    item,
                    from: Some((slot, index)),
                },
                move |dragged, grab, window, cx| {
                    let bounds = measured.get();
                    Arranging::hold(dragged.item, dragged.from, (bounds, shape, variant), cx);
                    Arranging::lift(Lift::new(dragged, grab, bounds, shape, window, cx), cx);
                    cx.new(|_| Lifted)
                },
            )
        })
        .on_drag_move(move |event: &DragMoveEvent<DraggedItem>, _, cx| {
            let (bounds, position) = (event.bounds, event.event.position);
            // A tile also answers for the room between it and the next, so a pointer resting
            // there still places the hole beside it rather than leaving it at the slot's end.
            if !bounds.dilate(reach).contains(&position) || !event.drag(cx).item.fits(slot) {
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
            Arranging::vacate((slot, variant, shape), rest, bounds, cx);
            if !item.repeats() {
                let pose = snap_icon_centre(
                    Pose {
                        fill: match item {
                            Item::Separator => 0.,
                            _ => 1.,
                        },
                        ..shape.pose(bounds.size, cx).inked(ink(item, slot, cx))
                    },
                    Some(slot),
                    window,
                    cx,
                );
                let tint = Tint::at(slot_tint(item, slot, false, window, cx));
                Arranging::fly(item, (pose, bounds.origin, tint, [0., 0.]), None, None, cx);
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
        .map(|this| match (slot.stacks(), shape) {
            (true, _) => this.w_full(),
            (false, Shape::Field) => this.min_w_0(),
            (false, _) => this.flex_none(),
        })
        // The bar behind a tile moves the window or opens its own menus on a press.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(resting, |this| this.opacity(RESTING))
        .child(body)
        .when(arranged && item.removable(), |this| this.child(corner));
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

/// Steps `slot`'s gap spring toward open or closed and answers `(open, full_size, resting)`. An
/// empty slot (`alone`) opens immediately to `1` since the frame already reserves one item's room.
fn step_gap(
    slot: Slot,
    variant: Variant,
    held: Option<Item>,
    at: usize,
    alone: bool,
    window: &Window,
    cx: &App,
) -> (f32, Size<Pixels>, bool) {
    let Some(gaps) = Arranging::gaps(cx) else {
        return (0., Size::default(), true);
    };
    let guess = held.map_or_else(
        || item_size(slot, window, cx),
        |item| expected_size(item, slot, window, cx),
    );
    let shape = held.map_or_else(|| Shape::of(variant), |item| shape_in(item, slot, variant));
    let mut all = gaps.borrow_mut();
    let entry = &mut all[slot as usize];
    // An empty slot is as large as one button already, so a button fills it at once, while an item
    // of another size opens it from there.
    let fills = alone && held.is_some() && guess == item_size(slot, window, cx);
    let kept = entry.get_or_insert(Gap {
        open: Sprung::at(match fills {
            true => 1.,
            false => 0.,
        }),
        bounds: Bounds::new(Point::default(), guess),
        measured: false,
        at,
        closing: false,
        shape,
        variant,
        slot,
    });
    kept.at = at;
    kept.shape = shape;
    kept.variant = variant;
    if fills {
        kept.open.jump(1.);
    }
    let target = match held {
        Some(_) => 1.,
        None => 0.,
    };
    let config = match kept.shape {
        Shape::Field => FIELD_MOTION,
        _ => Springs::REORDER,
    };
    let open = kept
        .open
        .follow(target, config, GAP_REST, window, cx)
        .max(0.);
    let full = kept.bounds.size;
    let resting = kept.open.resting();
    if held.is_none() && resting {
        *entry = None;
    }
    (open, full, resting)
}

/// Builds the empty hole element for `slot` at extent `size_along`, keeping the recorded hole
/// bounds centred on the painted animated gap so an entering bar icon never drifts off-centre.
fn gap_element(
    slot: Slot,
    variant: Variant,
    held: Option<Item>,
    full: Size<Pixels>,
    size_along: Pixels,
    cx: &App,
) -> AnyElement {
    let Some(gaps) = Arranging::gaps(cx) else {
        return div().into_any_element();
    };
    let look = held.map(|item| {
        let look = match (item, still(item, slot, cx)) {
            (Item::Separator, _) => rule(slot, cx).into_any_element(),
            (_, Some(field)) => field,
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
                            kept.bounds.size = bounds.size;
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
    });
    let track = held.map(|_| {
        let gaps = gaps.clone();
        canvas(
            move |bounds, _, _| {
                if let Some(kept) = gaps.borrow_mut()[slot as usize].as_mut() {
                    let full = kept.bounds.size;
                    let origin = centered_hole_origin(bounds, full, slot);
                    kept.bounds = Bounds::new(origin, full);
                    kept.measured = true;
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    });
    div()
        .id("panel-gap")
        .relative()
        .flex_none()
        .overflow_hidden()
        .map(|this| match slot.stacks() {
            true => this.w_full().h(size_along),
            false => this.h(full.height).w(size_along),
        })
        .children(look)
        .children(track)
        .into_any_element()
}

/// Wraps a newly placed tile while its gap finishes expanding to `1`, reporting the centred target
/// bounds to the flying item so it tracks the widening space without jumping.
fn opening_element(
    item: Item,
    (slot, variant): (Slot, Variant),
    full: Size<Pixels>,
    size_along: Pixels,
    tile: AnyElement,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let landing = Arranging::read(cx).map(|this| this.landing.clone());
    let shape = shape_in(item, slot, variant);
    let bright = ink(item, slot, cx);
    let button = item_size(slot, window, cx);
    let drawn = opened(slot, full, size_along, button);
    let track = landing.map(|landing| {
        canvas(
            move |bounds, _, _| {
                if let Some(landing) = landing.borrow_mut().as_mut()
                    && landing.item == item
                {
                    let full = match slot.stacks() {
                        true => size(bounds.size.width, full.height),
                        false => opened(slot, full, bounds.size.width, button),
                    };
                    let origin = centered_hole_origin(bounds, full, slot);
                    landing.to = Some((Bounds::new(origin, full), shape, Some(bright)));
                    landing.face = Some((slot, variant));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    });
    div()
        .relative()
        .flex_none()
        .overflow_hidden()
        .map(|this| match slot.stacks() {
            true => this.w_full().h(size_along),
            false => this.h(full.height).w(size_along),
        })
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .map(|this| match slot.stacks() {
                    true => this.w_full(),
                    false => this.flex().w(drawn.width),
                })
                .when(item.repeats(), |this| this.invisible())
                .child(tile),
        )
        .children(track)
        .into_any_element()
}

/// The window origin of a full-size item centred on an animated gap box `bounds`.
fn centered_hole_origin(bounds: Bounds<Pixels>, full: Size<Pixels>, slot: Slot) -> Point<Pixels> {
    match slot.stacks() {
        true => point(bounds.origin.x, bounds.center().y - full.height / 2.),
        false => point(
            bounds.center().x - full.width / 2.,
            bounds.center().y - full.height / 2.,
        ),
    }
}

fn axis_size(slot: Slot, value: Size<Pixels>) -> Pixels {
    match slot.stacks() {
        true => value.height,
        false => value.width,
    }
}

/// How large an item stands in a hole of `slot` that is `full` once open while it spans `along`,
/// given the size of the slot's buttons. A button keeps its whole size, while a larger item such
/// as a field grows with its hole from a button's size, so it never stands wider than the room
/// the bar has made for it.
fn opened(slot: Slot, full: Size<Pixels>, along: Pixels, button: Size<Pixels>) -> Size<Pixels> {
    let unit = axis_size(slot, full);
    let along = along.max(axis_size(slot, button)).min(unit);
    match slot.stacks() {
        true => size(full.width, along),
        false => size(along, full.height),
    }
}

/// How large the held item draws over `gap`: as large as the hole has opened, as a slot alone
/// with its hole spans it.
fn held_size(gap: Gap, window: &Window, cx: &App) -> Size<Pixels> {
    let button = item_size(gap.slot, window, cx);
    let unit = axis_size(gap.slot, gap.bounds.size);
    let empty = axis_size(gap.slot, button);
    let along = empty + (unit - empty) * gap.open.position().clamp(0., 1.);
    opened(gap.slot, gap.bounds.size, along, button)
}

fn expected_size(item: Item, slot: Slot, window: &Window, cx: &App) -> Size<Pixels> {
    let theme = cx.theme();
    match (item, slot.stacks()) {
        (Item::Separator, true) => size(item_size(slot, window, cx).width, theme.metrics.pad),
        (Item::Separator, false) => {
            size(window.rem_size() * 0.5 + RULE, theme.metrics.control_small)
        }
        _ if matches!(look(item, slot), Look::Field { .. }) => {
            size(field_width_in(slot, cx), theme.metrics.control_small)
        }
        _ => item_size(slot, window, cx),
    }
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

/// A held or flying item drawn as a deferred overlay over the whole window.
struct Overlay {
    item: Item,
    pose: Pose,
    fill: Hsla,
    origin: Point<Pixels>,
    opacity: f32,
    content: f32,
    button: Option<Div>,
    priority: usize,
}

impl Overlay {
    fn draw(self, window: &Window, cx: &App) -> AnyElement {
        let pose = self.pose;
        let shadow = (pose.lift > SCALE_NEAR).then(|| {
            let mut drop = div().absolute().inset_0().smooth(pose.radius).shadow_lg();
            if let Some(shadows) = drop.style().box_shadow.as_mut() {
                for shadow in shadows.iter_mut() {
                    shadow.color = shadow.color.opacity(pose.lift);
                }
            }
            drop
        });
        let body = div()
            .absolute()
            .left(self.origin.x)
            .top(self.origin.y)
            .w(pose.size.width)
            .h(pose.size.height)
            .smooth(pose.radius)
            .when(self.opacity < 1., |this| {
                this.opacity(self.opacity.clamp(0., 1.))
            })
            .children(shadow)
            .child(
                blank(pose, self.fill, cx)
                    .child(contents(self.item, pose, self.content, window, cx).clip_corners()),
            )
            .children(self.button);
        deferred(WindowPin {
            child: div()
                .w(window.viewport_size().width)
                .h(window.viewport_size().height)
                .child(body)
                .into_any_element(),
        })
        .with_priority(self.priority)
        .into_any_element()
    }
}

/// Lays out and prepaints `child` as its own root at the window's origin, so what it places
/// inside it lands where it says in the window whatever its parent's alignment.
struct WindowPin {
    child: AnyElement,
}

impl Element for WindowPin {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.child
            .prepaint_as_root(Point::default(), AvailableSpace::min_size(), window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// `item` drawn at `pose`: a card with its icon, and its name beside the icon or below it as
/// far as the pose shows them, all at `content` of their strength. Static tiles on the customize
/// page call this directly.
pub(crate) fn figure(item: Item, pose: Pose, content: f32, window: &Window, cx: &App) -> Div {
    let tint = ui::mix(
        composite(cx.theme().sidebar, cx.theme().table_hover),
        card(cx),
        pose.solid,
    );
    blank(pose, tint, cx).child(contents(item, pose, content, window, cx))
}

/// The empty card of a figure at `pose`, filled with `tint`. It draws its own round corners, so
/// a clip along the same curve goes on what it holds and never on the card, whose edge it would
/// antialias twice.
fn blank(pose: Pose, tint: Hsla, cx: &App) -> Div {
    let Pose {
        size,
        radius,
        fill,
        solid,
        ..
    } = pose;
    div()
        .relative()
        .flex_none()
        .w(size.width)
        .h(size.height)
        .overflow_hidden()
        .smooth(radius)
        .bg(tint.opacity(fill))
        // Its edge lies over it rather than around it, so the card's edge never moves what it
        // holds off the place its tile draws it.
        .child(
            div()
                .absolute()
                .inset_0()
                .smooth(radius)
                .border_1()
                .border_color(cx.theme().border.opacity(fill * solid)),
        )
}

/// The icon and labels of `item` at `pose`, over the whole of its card.
fn contents(item: Item, pose: Pose, content: f32, window: &Window, cx: &App) -> Div {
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
        bright,
        hint,
        ..
    } = pose;
    let ink = ui::mix(theme.muted_foreground, theme.foreground, bright);
    // Keep the beside and below labels strictly mutually exclusive so both never show together.
    let (beside, below) = match beside >= below {
        true => ((beside - below).clamp(0., 1.), 0.),
        false => (0., (below - beside).clamp(0., 1.)),
    };
    let after = centre.x + side / 2.;
    let extra = f32::from(size.width - after - ROW_INSET);
    let room_fit = ((extra - f32::from(theme.metrics.control * BESIDE_OFFSET))
        / f32::from(theme.metrics.control * BESIDE_RAMP))
    .clamp(0., 1.);
    // A field's hint takes over from the name beside it rather than showing through it: the name
    // goes in the first half of the change and the hint comes in the second. A chip turning into
    // a field gains its words and its hint together, so it never shows its name on the way.
    let named = (beside - hint).min(1. - 2. * hint).clamp(0., 1.);
    let hinted = beside.min(2. * hint - 1.).clamp(0., 1.);
    let beside = beside * room_fit * room_fit;
    let tile_w = f32::from(tile_size(cx).width);
    let below_fit =
        ((f32::from(size.width) - tile_w * BELOW_OFFSET) / (tile_w * BELOW_RAMP)).clamp(0., 1.);
    let below = below * below * below_fit;
    let tile_icon = theme.text(Text::Title).round();
    // A field draws its own icon size, which follows the text size, so at rest it is the very
    // icon the field draws rather than a scaled one.
    let marks = ui::Input::marks(cx);
    let row_gap = theme.font_size * ROW_GAP;
    let base = match (side < (ICON + tile_icon) / 2., hint > 0.5) {
        (true, true) => marks.icon,
        (true, false) => ICON,
        (false, _) => tile_icon,
    };
    let icon_scale = (side / base).max(MIN_SCALE);
    let icon_scaled = (icon_scale - 1.).abs() > SCALE_NEAR;
    let icon_at = centre - point(base / 2., base / 2.);

    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .smooth(radius)
        .text_color(ink)
        .child(
            div()
                .absolute()
                .left(icon_at.x)
                .top(icon_at.y)
                .size(base)
                .flex()
                .items_center()
                .justify_center()
                // A scaled layer is cut at its own bounds, so it goes on what holds a picture whole
                // rather than on the icon's box, which a picture can be larger than.
                .child(
                    div()
                        .flex_none()
                        .when(icon_scaled, |this| this.layer_scale(icon_scale))
                        .opacity(match item {
                            Item::Separator => (fill * 2. - 1.).clamp(0., 1.) * content,
                            _ => content,
                        })
                        .child(tool(item).picture(base, cx).unwrap_or_else(|| {
                            svg()
                                .path(icons::path(icon(item)))
                                .size(base)
                                .text_color(ink)
                                .into_any_element()
                        })),
                ),
        )
        // A separator off its card is the rule it draws in a slot: level across a wide one,
        // upright in a narrow one. Its icon and its rule take turns, so it never shows as two.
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
                    .bg(theme
                        .border
                        .opacity((1. - fill * 2.).clamp(0., 1.) * content)),
            )
        })
        // A separator is never named beside its icon, since off its card it is a bare rule.
        // The label holds a fixed width clipped by the trailing inset so resizing never reflows
        // or re-centres the glyphs.
        .when(beside > 0. && item != Item::Separator, |this| {
            let line = theme.metrics.control;
            let words = (hint > 0.).then(|| hint_of(item)).flatten();
            this.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right(ROW_INSET)
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left(after)
                            .top(centre.y - line / 2.)
                            .w(LABEL_SPAN)
                            .h(line)
                            .pl(row_gap + (marks.gap - row_gap) * hint)
                            .flex()
                            .items_center()
                            .opacity(room_fit * room_fit * content)
                            .child(
                                div()
                                    .relative()
                                    .whitespace_nowrap()
                                    .child(div().opacity(named).child(name.clone()))
                                    .children(words.map(|words| {
                                        div()
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .opacity(hinted)
                                            .child(words)
                                    })),
                            ),
                    ),
            )
        })
        .when(below > 0., |this| {
            let tile = tile_size(cx);
            // On the device pixel its tile rounds it to, or it would step there on landing.
            let caption_top = window.pixel_snap((tile.height * TILE_CAPTION).round());
            this.child(
                div()
                    .absolute()
                    .left((size.width - tile.width) / 2.)
                    .top(caption_top * (size.height / tile.height))
                    .w(tile.width)
                    .px(theme.metrics.pad)
                    .text_center()
                    .text_size(theme.text(Text::Label))
                    .text_color(theme.muted_foreground)
                    .opacity(below * content)
                    .child(ui::ClippedText::new("caption", name)),
            )
        })
}

/// Aligns `pose.centre` so its icon top-left lands on the device pixel layout picks for the
/// matching static button or tile, so the handover between them never steps a pixel at
/// fractional scales. A title bar button sits inside an odd-parity bordered bar, so its icon
/// follows the bar's unrounded centre rather than the button's rounded top edge.
fn snap_icon_centre(mut pose: Pose, slot: Option<Slot>, window: &Window, cx: &App) -> Pose {
    let half = pose.icon / 2.;
    let icon_x = window.pixel_snap(pose.centre.x - half);
    let icon_y = match slot {
        Some(Slot::TitleStart | Slot::TitleCenter | Slot::TitleEnd) => {
            let scale = window.scale_factor();
            let bar = (f32::from(cx.theme().metrics.title_bar) * scale).round() as i32;
            let border = (f32::from(window.pixel_snap(RULE)) * scale).round().max(1.) as i32;
            let interior = bar - border;
            let button_h = (f32::from(pose.size.height) * scale).round() as i32;
            let icon_h = (f32::from(pose.icon) * scale).round() as i32;
            let button_y = (interior - button_h) / 2;
            let screen_y = (interior - icon_h) / 2;
            px((screen_y - button_y) as f32 / scale)
        }
        _ => window.pixel_snap(pose.centre.y - half),
    };
    pose.centre = point(icon_x + half, icon_y + half);
    pose
}

/// The size of the icon button `slot` draws, which an empty slot keeps so that the first item
/// dropped in fills it without the slot changing size.
fn item_size(slot: Slot, window: &Window, cx: &App) -> Size<Pixels> {
    let theme = cx.theme();
    match slot {
        _ if slot.in_player_bar() => size(ui::SMALL_INSET * 2. + ICON, theme.metrics.control_small),
        _ if slot.stacks() => size(theme.metrics.control, theme.metrics.control),
        _ => {
            let side = window.rem_size() * 2.;
            size(side, side)
        }
    }
}

/// Composites a possibly translucent `tint` over an opaque `ground` colour.
fn composite(ground: Hsla, tint: Hsla) -> Hsla {
    let solid = |colour: Hsla| Hsla { a: 1., ..colour };
    ui::mix(solid(ground), solid(tint), tint.a)
}

/// The colour of an item's card: the theme's secondary fill laid over its background, so a
/// held card hides what it passes over even where the theme lets the window show through.
fn card(cx: &App) -> Hsla {
    let theme = cx.theme();
    composite(theme.background, theme.secondary)
}

/// The colour of a hovered tile on the customize page.
fn tile_hover_card(cx: &App) -> Hsla {
    let theme = cx.theme();
    composite(theme.background, theme.secondary_hover)
}

/// The opaque ground painted behind buttons in `slot`.
fn slot_ground(slot: Slot, window: &Window, cx: &App) -> Hsla {
    let theme = cx.theme();
    if !slot.in_player_bar() {
        return theme.sidebar;
    }
    let translucent = Sonora::global(cx)
        .settings
        .read(cx)
        .player_bar_translucent();
    match (translucent, super::PlayerBar::floating(window, cx)) {
        (true, _) => {
            let solid = |colour: Hsla| Hsla { a: 1., ..colour };
            ui::mix(solid(theme.background), solid(theme.popover), ui::BAR_FILL)
        }
        (false, true) => theme.popover,
        (false, false) => theme.sidebar,
    }
}

/// The opaque ground under `slot` while the bars are arranged: the bar's own, with the slot's
/// faint ground over it as far as that shows now.
fn well_ground(slot: Slot, window: &Window, cx: &App) -> Hsla {
    let outlined = Arranging::read(cx).map_or(0., |this| {
        this.outlines.borrow()[slot as usize]
            .position()
            .clamp(0., 1.)
    });
    let shown = revealed(cx) * outlined;
    composite(
        slot_ground(slot, window, cx),
        cx.theme().foreground.opacity(GROUND * shown),
    )
}

/// The opaque button fill of `item` in `slot` under hover or active press, matching `Button`'s
/// own composite over the bar so pickup and landing never flash a different shade.
/// A field takes its own fill instead, pressed or not.
fn slot_tint(item: Item, slot: Slot, pressed: bool, window: &Window, cx: &App) -> Hsla {
    let theme = cx.theme();
    if let Look::Field { .. } = look(item, slot) {
        return composite(well_ground(slot, window, cx), ui::Input::fill(cx));
    }
    let active = chosen(item, cx);
    let tint = match (slot, active || pressed) {
        (slot, true) if slot.in_player_bar() => theme.secondary_active,
        (slot, false) if slot.in_player_bar() => theme.secondary_hover,
        (Slot::TitleStart | Slot::TitleCenter | Slot::TitleEnd, _) => theme.sidebar_accent,
        (_, true) => theme.sidebar_accent,
        (_, false) => theme.table_hover,
    };
    composite(slot_ground(slot, window, cx), tint)
}

/// Opacity factor for an item that currently has nothing to show, fading smoothly between
/// `RESTING` inside a slot (`solid = 0`) and full strength on its card (`solid = 1`).
fn resting_dim(item: Item, solid: f32, window: &Window, cx: &App) -> f32 {
    match !present(item, window, cx) {
        true => RESTING + (1. - RESTING) * solid.clamp(0., 1.),
        false => 1.,
    }
}

/// Whether the item from the customize page is the one being dragged now.
pub(crate) fn lifted(item: Item, cx: &App) -> bool {
    Arranging::held(cx) == Some((item, None))
}

/// Makes `base`, a tile of `size` on the customize page, draggable as `item`.
pub(crate) fn offered(item: Item, size: Size<Pixels>, base: Stateful<Div>) -> Stateful<Div> {
    let measured = Rc::new(Cell::new(Bounds::new(Point::default(), size)));
    base.child(measure(measured.clone())).on_drag(
        DraggedItem { item, from: None },
        move |dragged, grab, window, cx| {
            let bounds = measured.get();
            Arranging::hold(dragged.item, None, (bounds, Shape::Tile, Variant::Full), cx);
            Arranging::lift(
                Lift::new(dragged, grab, bounds, Shape::Tile, window, cx),
                cx,
            );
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
    (!landing.landed).then_some(0.)
}

/// `landing` for the tile of `item` at `index` in `slot`, which for a separator is only the one
/// the flying separator lands at.
fn landing_at(item: Item, slot: Slot, index: usize, cx: &App) -> Option<f32> {
    if !item.repeats() {
        return landing(item, cx);
    }
    let this = Arranging::read(cx)?;
    let landing = this.landing.borrow();
    let landing = landing
        .as_ref()
        .filter(|landing| landing.item == item && landing.place == Some((slot, index)))?;
    (!landing.landed).then_some(0.)
}

/// An empty element over the tile of `item`, drawn as `shape` at `index` in a slot drawn as a
/// variant, or on the page when `at` is `None`, that tells the item flying there where it lands,
/// or `None` while it is not flying.
pub(crate) fn landing_spot(
    item: Item,
    shape: Shape,
    at: Option<(Slot, Variant, usize)>,
    cx: &App,
) -> Option<AnyElement> {
    let landing = Arranging::read(cx)?.landing.clone();
    match at {
        Some((slot, _, index)) => landing_at(item, slot, index, cx)?,
        None => self::landing(item, cx)?,
    };
    let face = at.map(|(slot, variant, _)| (slot, variant));
    let place = at.map(|(slot, _, index)| (slot, index));
    let bright = face.map(|(slot, _)| ink(item, slot, cx));
    let spot = canvas(
        move |bounds, _, _| {
            if let Some(landing) = landing.borrow_mut().as_mut()
                && landing.item == item
                && (!item.repeats() || landing.place == place)
            {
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
    let landing_rc = this.landing.clone();
    let mut slot = this.landing.borrow_mut();
    let landing = slot.as_mut()?;
    if landing.landed {
        *slot = None;
        return None;
    }
    let item = landing.item;
    let face = landing.face;
    let slot_opening = face.is_some_and(|(s, _)| this.opening.borrow()[s as usize].is_some());
    let (pose, fill_colour, at) = match landing.to {
        Some((bounds, shape, bright)) => {
            let hovered = bounds.contains(&window.mouse_position());
            let (target_pose, target_tint) = match (shape, face) {
                (Shape::Tile, _) => (
                    snap_icon_centre(shape.pose(bounds.size, cx), None, window, cx),
                    match hovered {
                        true => tile_hover_card(cx),
                        false => card(cx),
                    },
                ),
                (Shape::Chip, _) => (shape.pose(bounds.size, cx), card(cx)),
                (_, Some((target_slot, _))) => {
                    let active = chosen(item, cx);
                    // A field keeps its fill and edge at rest, where a button sheds them.
                    let keep_fill =
                        item != Item::Separator && (active || hovered || shape == Shape::Field);
                    let base = shape.pose(bounds.size, cx);
                    let base = bright.map_or(base, |bright| base.inked(bright));
                    (
                        snap_icon_centre(
                            Pose {
                                fill: f32::from(u8::from(keep_fill)),
                                ..base
                            },
                            Some(target_slot),
                            window,
                            cx,
                        ),
                        slot_tint(item, target_slot, false, window, cx),
                    )
                }
                (_, None) => {
                    let base = shape.pose(bounds.size, cx);
                    (
                        snap_icon_centre(
                            bright.map_or(base, |bright| base.inked(bright)),
                            None,
                            window,
                            cx,
                        ),
                        card(cx),
                    )
                }
            };
            let tinting = match landing.morph.fielding(target_pose) {
                true => FIELD_MOTION,
                false => CARD,
            };
            let pose = landing.morph.follow(target_pose, LAND, window, cx);
            // Into a slot still opening for it, it grows as fast as the slot does and stays
            // centred in it.
            let (pose, grown) = match face {
                Some((target_slot, _)) if slot_opening => {
                    landing.morph.at_least(pose, target_slot, bounds.size)
                }
                _ => (pose, 0.),
            };
            let fill_colour = landing.tint.follow(target_tint, tinting, window, cx);
            let to = bounds.origin;
            let [x, y] = &mut landing.at;
            match face.is_some_and(|(target_slot, _)| target_slot.stacks()) {
                true => y.shift(-grown / 2.),
                false => x.shift(-grown / 2.),
            }
            let x = x.follow(f32::from(to.x), LAND, MORPH_REST, window, cx);
            let y = y.follow(f32::from(to.y), LAND, MORPH_REST, window, cx);
            (pose, fill_colour, point(px(x), px(y)))
        }
        // Its tile has not drawn yet, so it waits where it was for a frame.
        None => {
            window.request_animation_frame();
            let [x, y] = &landing.at;
            (
                Pose::from_parts(landing.morph.0.map(|part| part.position())),
                landing.tint.current(),
                point(px(x.position()), px(y.position())),
            )
        }
    };
    let fade = landing
        .fade
        .as_mut()
        .map(|fade| fade.follow(0., LAND, MORPH_REST, window, cx));
    let morph_settled = landing.morph.0.iter().all(Sprung::resting) && landing.tint.resting();
    let landed = landing.to.is_some()
        && !slot_opening
        && morph_settled
        && landing.at.iter().all(Sprung::resting)
        && landing.fade.is_none_or(|fade| fade.resting());
    let mark_landed = landed;
    if mark_landed {
        window.request_animation_frame();
    }
    let dim = resting_dim(item, pose.solid, window, cx);
    // Off its card and unhovered, draw the tile's own button once every morph part has settled so
    // the handover is identical pixel-for-pixel.
    let bare = pose.fill <= BARE && morph_settled;
    let mut button = face.filter(|_| bare).map(|(slot, variant)| {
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
            .when(slot.stacks() && variant == Variant::Compact, |this| {
                this.justify_center()
            })
            .child(match item {
                Item::Separator => rule(slot, cx).into_any_element(),
                _ => button.into_any_element(),
            })
    });
    if mark_landed {
        let commit = canvas(
            move |_, window, _| {
                if let Some(landing) = landing_rc.borrow_mut().as_mut() {
                    landing.landed = true;
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0();
        button = Some(match button {
            Some(existing) => existing.child(commit),
            None => div().absolute().size_0().child(commit),
        });
    }
    let content = match face.is_some() && bare {
        true => 0.,
        false => 1.,
    };
    let shown = fade.unwrap_or(1.) * dim;
    Some(
        Overlay {
            item,
            pose,
            fill: fill_colour,
            origin: at,
            opacity: shown,
            content,
            button,
            priority: 1,
        }
        .draw(window, cx),
    )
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
            window.on_mouse_event(|_: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    release(window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Lets go of the held item where the pointer last aimed it, or takes it out of its slot when
/// the pointer was aimed at no slot, so an item lands where it shows wherever it is let go. An item
/// that has to stay in the bars flies back to the place it came from instead. The aim counts the
/// slot's items without the held one, and `Panels::place` counts them with it.
fn release(window: &Window, cx: &mut App) {
    if !cx.has_active_drag() {
        return;
    }
    let Some((item, from, aim)) = Arranging::let_go(cx) else {
        return;
    };
    let aim = aim.or_else(|| from.filter(|_| !item.removable()));
    let aimed_gap = aim.and_then(|(slot, _)| {
        let gaps = Arranging::gaps(cx)?;
        gaps.borrow()[slot as usize]
    });
    if let Some(drawn) = Arranging::read(cx).and_then(|this| this.drawn.get()) {
        let initial_to = aimed_gap
            .filter(|gap| gap.measured)
            .map(|gap| (gap.bounds, gap.shape, Some(ink(item, gap.slot, cx))));
        let momentum = Arranging::read(cx).and_then(|this| this.momentum.take());
        Arranging::fly(item, drawn, momentum.as_ref(), initial_to, cx);
        if let Some(gap) = aimed_gap {
            Arranging::face(gap.slot, gap.variant, cx);
        }
    }
    let Some((slot, gap)) = aim else {
        Arranging::settle(None, cx);
        if let Some((slot, index)) = from {
            remove(slot, index, cx);
        }
        return;
    };
    let existing = items(slot, cx).len();
    let other_count = match from {
        Some((from_slot, _)) if from_slot == slot => existing.saturating_sub(1),
        _ => existing,
    };
    let placed_at = gap.min(other_count);
    if item.repeats() {
        Arranging::place(slot, placed_at, cx);
    }
    // A button dropped alone into a slot already fills it, while anything else keeps opening it
    // from the empty slot's size.
    let alone_fills = expected_size(item, slot, window, cx) == item_size(slot, window, cx);
    if (other_count > 0 || !alone_fills)
        && let Some(this) = Arranging::read(cx)
    {
        let open = aimed_gap.map_or_else(|| Sprung::at(0.), |gap| gap.open);
        if open.position() < 1. - GAP_REST {
            let size = aimed_gap.map_or_else(
                || expected_size(item, slot, window, cx),
                |gap| gap.bounds.size,
            );
            this.opening.borrow_mut()[slot as usize] = Some(Opening {
                at: placed_at,
                open,
                size,
            });
        }
    }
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
