use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, Pixels, Rems, SharedString, SpringConfig, Window, canvas, div, px,
};

use crate::ActiveTheme as _;
use crate::motion::{Springs, Sprung};

/// How close a tool's slot has to come to shown or gone to count as there.
const REST: f32 = 0.01;
/// How far a sized slot may still be from its place when it lands, so a wide one lands without
/// a visible step.
const LANDING: Pixels = px(0.5);
/// How far a slot opens before its control starts to show. The control is gone by the time a
/// closing slot comes back to this point, so it never shows over its neighbours as they close in.
const CLEAR: f32 = 0.4;

/// The places of the controls in a row that come and go, such as a toolbar's tools. A control
/// that comes grows its place from nothing while it fades in, and one that goes fades out while
/// its place folds up, so the controls beside it slide rather than jump. The owner keeps
/// drawing a control that goes, with `shown` false, until the slot lets go of it. Keep one per
/// row across frames.
pub struct Slots {
    /// The room the row leaves between two controls, which a slot takes along as it folds.
    gap: Rems,
    slots: HashMap<SharedString, Slot>,
    /// Whether the row drew a frame yet. Controls of its first frame stand in place at once.
    drawn: bool,
}

/// How far one control's place stands between gone and shown, and how wide the control was
/// last drawn.
struct Slot {
    level: Sprung,
    width: Rc<Cell<Option<Pixels>>>,
}

impl Slots {
    /// Slots for a row that leaves `gap` between its controls.
    pub fn new(gap: Rems) -> Self {
        Self {
            gap,
            slots: HashMap::new(),
            drawn: false,
        }
    }

    /// Draws `element` in the slot under `key`, which stays the same across frames. It answers
    /// `None` once a control that went has folded away, and the element itself while the
    /// control stands in place. The control keeps its full size and fades in once the slot has
    /// made room for it, or out before the slot closes. It is measured one frame behind.
    pub fn slot(
        &mut self,
        key: impl Into<SharedString>,
        shown: bool,
        element: impl IntoElement,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        self.place(key.into(), shown, element.into_any_element(), window, cx)
    }

    /// Draws an element that is `width` wide once shown and grows to it out of its right edge,
    /// such as a field that opens out of the button beside it. The element fills its slot, so it
    /// keeps its whole shape at every width, and the slot springs past its place both ways. The
    /// slot may shrink below `width` when the row runs out of room.
    pub fn sized(
        &mut self,
        key: impl Into<SharedString>,
        shown: bool,
        width: Pixels,
        element: impl IntoElement,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let gap = self.gap.to_pixels(window.rem_size());
        let rest = f32::from(LANDING) / f32::from(width + gap);
        let (level, resting, _) = self.follow(key.into(), shown, Springs::UNFOLD, rest, window, cx);
        if !shown && resting {
            return None;
        }

        Some(
            self.fit(div().flex().min_w_0(), width, level, window)
                .opacity(fade(level))
                // A closing element that faded out keeps only its room, since it would overhang
                // its narrowing slot and take clicks meant for its neighbours.
                .children((shown || level > CLEAR).then_some(element))
                .into_any_element(),
        )
    }

    /// Ends the row's frame. Call it after the last slot of every frame, so the controls of the
    /// first frame stand in place while every later newcomer grows in.
    pub fn settle(&mut self) {
        self.drawn = true;
    }

    /// Puts every control straight where it belongs on the next frame, for a row that comes
    /// back into view after it was away and changed meanwhile.
    pub fn rest(&mut self) {
        self.drawn = false;
    }

    /// How opaque something else that stands where the control under `key` opens may be. It is gone
    /// by the time that control starts to show, and comes back once it has faded out.
    pub fn clearance(&self, key: &str) -> f32 {
        let level = self.slots.get(key).map_or(0., |slot| slot.level.position());
        (1. - level / CLEAR).clamp(0., 1.)
    }

    /// Whether every control stands where it belongs, with none on its way in or out.
    pub fn resting(&self) -> bool {
        self.slots.values().all(|slot| slot.level.resting())
    }

    /// Steps the slot under `key` towards shown or gone on `spring`, landing within `rest`. It
    /// answers how far open the slot stands, which a spring that overshoots takes past 0 or 1,
    /// whether it has come to rest, and the control's last width.
    fn follow(
        &mut self,
        key: SharedString,
        shown: bool,
        spring: SpringConfig,
        rest: f32,
        window: &Window,
        cx: &App,
    ) -> (f32, bool, Rc<Cell<Option<Pixels>>>) {
        let target = match shown {
            true => 1.,
            false => 0.,
        };
        let drawn = self.drawn;
        let slot = self.slots.entry(key).or_insert_with(|| Slot {
            level: Sprung::at(0.),
            width: Rc::default(),
        });
        if !drawn {
            slot.level.jump(target);
        }
        let level = slot.level.follow(target, spring, rest, window, cx);
        (level, slot.level.resting(), slot.width.clone())
    }

    fn place(
        &mut self,
        key: SharedString,
        shown: bool,
        element: AnyElement,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let (level, resting, measured) = self.follow(key, shown, Springs::RESIZE, REST, window, cx);
        match (shown, resting) {
            (true, true) => return Some(element),
            (false, true) => return None,
            _ => {}
        }
        let inner = div().flex_none().relative().child(element).child(
            canvas(
                {
                    let measured = measured.clone();
                    move |bounds, _, _| measured.set(Some(bounds.size.width))
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        let slot = div().flex().flex_none().justify_center();
        // A control that starts to leave before it was ever measured keeps its own width for one
        // frame, so its slot learns how wide it is before folding.
        let width = match (measured.get(), shown) {
            (Some(width), _) => width,
            (None, true) => cx.theme().metrics.control_small,
            (None, false) => return Some(slot.child(inner).into_any_element()),
        };

        Some(
            self.fit(slot, width, level, window)
                // A control too faint to see is clipped to its slot, so it takes no click or hover
                // meant for a neighbour.
                .when(level <= CLEAR, |this| this.overflow_hidden())
                .opacity(fade(level))
                .child(inner)
                .into_any_element(),
        )
    }

    /// Sizes `slot` so the row gives it `level` of its control's width and of the gap before it.
    /// Past 0 or 1 the margin takes or gives the rest, so an overshooting spring carries the
    /// neighbours along.
    fn fit(&self, slot: Div, width: Pixels, level: f32, window: &Window) -> Div {
        let gap = self.gap.to_pixels(window.rem_size());
        let room = (width + gap) * level;
        let drawn = (width * level).max(Pixels::ZERO);
        slot.w(drawn).ml(room - drawn - gap)
    }
}

/// How visible a control is in a slot open by `level`. It shows only once the slot is open past
/// `CLEAR`.
fn fade(level: f32) -> f32 {
    ((level - CLEAR) / (1. - CLEAR)).clamp(0., 1.)
}
