use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, Bounds, Div, ElementId, MouseButton, Pixels, SharedString, StyleRefinement, Window,
    canvas, div, px,
};

use crate::button::Button;
use crate::menu::{Menu, TRIGGER_GAP};
use crate::motion::{PRESS_SCALE, Pressing as _, Springs, Sprung};
use crate::panel::Side;
use crate::popover::{Popover, Popovers};
use crate::smooth::Smooth as _;
use crate::theme::ActiveTheme as _;

/// The gap between the action and the chevron, through which the page draws the line that parts
/// them, whatever the button is filled with.
const LINE: Pixels = px(1.);
/// What names the chevron while it folds away with its menu gone.
const LEAVING: &str = "common-more";
/// How close the split has to come to open or closed to count as there.
const REST: f32 = 1e-3;

/// What the chevron half opens.
struct Choices {
    menu: Menu,
    /// The Fluent key that names the chevron, which draws no text.
    name: SharedString,
}

/// What a split button remembers between frames.
struct Split {
    /// How far the chevron half has come out, from 0 to 1.
    open: Sprung,
    /// Where the capsule drew last, which its menu lines up with.
    drawn: Rc<Cell<Bounds<Pixels>>>,
}

/// A button with more ways to do what it does. Its action takes most of the capsule and a chevron
/// past a hairline opens a menu of the others. Each half answers the pointer and the reader on its
/// own while a press shrinks the capsule as one.
///
/// Without a menu it is the plain action, and it morphs between the two as the menu comes and
/// goes, so a caller whose menu depends on a state draws the split button in both.
#[derive(IntoElement)]
pub struct SplitButton {
    id: ElementId,
    base: Div,
    key: &'static str,
    group: Popovers,
    action: Button,
    choices: Option<Choices>,
}

impl SplitButton {
    /// A split button around `action`, whose variant, fill and state the chevron takes over. The
    /// menu opens as the popover `key` of `group`.
    pub fn new(key: &'static str, group: &Popovers, action: Button) -> Self {
        Self {
            id: ElementId::Name(key.into()),
            base: div(),
            key,
            group: group.clone(),
            action,
            choices: None,
        }
    }

    /// Splits the button and opens `menu` from the chevron, which the Fluent key `name` names in
    /// its tooltip and for screen readers.
    pub fn menu(mut self, name: impl Into<SharedString>, menu: Menu) -> Self {
        self.choices = Some(Choices {
            menu,
            name: name.into(),
        });
        self
    }
}

impl Styled for SplitButton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for SplitButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            mut base,
            key,
            group,
            action,
            choices,
        } = self;
        let theme = *cx.theme();
        let height = action.tall(&theme);
        let overrides = std::mem::take(base.style());
        let target = f32::from(u8::from(choices.is_some()));
        let state = window.use_keyed_state(
            ElementId::NamedChild(Arc::new(id.clone()), "split".into()),
            cx,
            |_, _| Split {
                open: Sprung::at(target),
                drawn: Rc::default(),
            },
        );
        let drawn = state.read(cx).drawn.clone();
        let split = state.update(cx, |split, cx| {
            let open = &mut split.open;
            open.follow(target, Springs::RESIZE, REST, window, cx)
        });
        // A menu whose chevron went must not come back open with it.
        if choices.is_none() && group.shows(key) {
            group.close();
        }

        let moving = split != target;
        let label = action.shown_label();
        let live = !action.is_disabled();
        let tail = (split > 0.).then(|| {
            let content = action.content_color(&theme);
            let chevron = action
                .beside_it(ElementId::NamedChild(
                    Arc::new(id.clone()),
                    "choices".into(),
                ))
                .icon("icons/chevron-down.svg")
                .tint(content.opacity(split))
                .part(Some(Side::Left))
                .when(moving, |this| this.smooth_r(Pixels::ZERO));
            let chevron = match choices {
                Some(Choices { menu, name }) => {
                    // The menu opens towards the middle of the window, so it has the room.
                    let capsule = drawn.get();
                    let trailing = capsule.center().x > window.viewport_size().width / 2.;
                    let menu = menu.along(capsule).top(height + TRIGGER_GAP);
                    Popover::new(key, group)
                        .commands()
                        .button(chevron.tooltip(name))
                        .menu(match trailing {
                            true => menu.right_0(),
                            false => menu.left_0(),
                        })
                        .into_any_element()
                }
                None => chevron.tooltip(LEAVING).into_any_element(),
            };
            let (gap, half) = (window.pixel_snap(LINE), window.pixel_snap(height));
            let breadth = gap + half;
            div()
                .flex()
                .flex_none()
                .w(breadth * split)
                .when(moving, |this| this.overflow_hidden())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .w(breadth)
                        .justify_end()
                        .child(chevron),
                )
        });

        let clipped = moving && tail.is_some();
        let mut capsule = base
            .id(ElementId::NamedChild(
                Arc::new(id.clone()),
                "capsule".into(),
            ))
            .when(target > 0., |this| {
                this.role(Role::Group)
                    .when_some(label, |this, label| this.aria_label(label))
            })
            .relative()
            .flex()
            .flex_none()
            // The halves are square where they meet, so while the seam moves through the round
            // end the capsule clips that end alone while the chevron squares its own outer edge.
            .when(clipped, |this| {
                this.smooth_r(theme.capsule(height))
                    .overflow_hidden()
                    .clip_corners()
            })
            .child(action.part(tail.as_ref().map(|_| Side::Right)))
            .children(tail)
            .child(
                canvas(move |bounds, _, _| drawn.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            );
        if live {
            capsule = capsule
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .pressing(&id, PRESS_SCALE, window, cx);
        }
        capsule.style().refine(&overrides);
        capsule
    }
}
