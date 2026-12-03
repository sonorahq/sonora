use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Pixels, Rems, SharedString, Window, canvas, div, rems};

use crate::ActiveTheme as _;
use crate::motion::{Springs, Sprung};

/// How close a slot has to come to shown or gone to count as there.
const REST: f32 = 0.01;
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
        self.place(
            key.into(),
            shown,
            None,
            element.into_any_element(),
            window,
            cx,
        )
    }

    /// Draws an element that is `width` wide once shown and widens out of its right edge, such as
    /// a field that opens out of the button beside it. The slot clips it while it opens.
    pub fn sized(
        &mut self,
        key: impl Into<SharedString>,
        shown: bool,
        width: Pixels,
        element: impl IntoElement,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        self.place(
            key.into(),
            shown,
            Some(width),
            element.into_any_element(),
            window,
            cx,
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

    fn place(
        &mut self,
        key: SharedString,
        shown: bool,
        natural: Option<Pixels>,
        element: AnyElement,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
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
        let level = slot
            .level
            .follow(target, Springs::RESIZE, REST, window, cx)
            .clamp(0., 1.);
        if !shown && level <= 0. {
            return None;
        }
        // A control that starts to leave is drawn at full width for one more frame, so its slot
        // knows how wide it is before folding.
        if shown && level >= 1. {
            return Some(element);
        }

        let width = natural
            .or_else(|| slot.width.get())
            .unwrap_or_else(|| cx.theme().metrics.control_small);
        let measured = slot.width.clone();
        let inner = div()
            .flex_none()
            .relative()
            .child(element)
            .when(natural.is_none(), |this| {
                this.child(
                    canvas(
                        move |bounds, _, _| measured.set(Some(bounds.size.width)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            });

        Some(
            div()
                .flex()
                .map(|this| match natural {
                    Some(_) => this.min_w_0().justify_end().overflow_hidden(),
                    None => this.flex_none().justify_center(),
                })
                // A control too faint to see is clipped to its slot, so it takes no click or hover
                // meant for a neighbour.
                .when(level <= CLEAR, |this| this.overflow_hidden())
                .when(level < 1., |this| this.w(width * level))
                .ml(rems(-self.gap.0 * (1. - level)))
                .opacity(((level - CLEAR) / (1. - CLEAR)).clamp(0., 1.))
                .child(inner)
                .into_any_element(),
        )
    }
}
