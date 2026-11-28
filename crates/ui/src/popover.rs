use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, Entity, MouseButton, MouseUpEvent, Pixels, Point,
    SharedString, StyleRefinement, Subscription, Task, Window, div,
};

use crate::button::Button;
use crate::menu::{Menu, Trigger};

/// Gives an ordinary click time to finish before the alternate menu opens.
const HOLD_DELAY: Duration = Duration::from_millis(240);

/// Runs when a click on the trigger opens the popover.
pub(crate) type Open = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
/// Opens or closes the popover from a click on its trigger, shared by either kind of trigger.
type Toggle = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The state of a single press on a trigger with an alternate menu.
enum HoldPhase {
    Idle,
    Waiting {
        _timer: Task<()>,
    },
    Open(Point<Pixels>),
    /// The window lost activation before GPUI received the mouse release.
    Cancelled,
}

/// Stores the hold between frames and cancels it when the window loses activation.
struct Hold {
    phase: HoldPhase,
    _activation: Subscription,
}

impl Hold {
    /// Dismisses the alternate menu if it is still open.
    fn close_menu(&self, group: &Popovers, key: &'static str) {
        if matches!(self.phase, HoldPhase::Open(_)) && group.shows(key) {
            group.close();
        }
    }
}

#[derive(Clone, Default)]
pub struct Popovers {
    open: Rc<Cell<Option<&'static str>>>,
    triggers: Rc<RefCell<HashMap<&'static str, Trigger>>>,
}

impl Popovers {
    pub fn close(&self) {
        self.open.set(None);
    }

    /// Whether any popover of the group is open.
    pub fn any(&self) -> bool {
        self.open.get().is_some()
    }

    pub fn shows(&self, key: &'static str) -> bool {
        self.open.get() == Some(key)
    }

    /// Opens the popover `key` names and closes any other of the group, for a trigger drawn
    /// apart from the popover itself.
    pub fn open(&self, key: &'static str) {
        self.open.set(Some(key));
    }

    fn toggle(&self, key: &'static str) {
        let next = match self.shows(key) {
            true => None,
            false => Some(key),
        };
        self.open.set(next);
    }

    fn trigger(&self, key: &'static str) -> Trigger {
        self.triggers.borrow_mut().entry(key).or_default().clone()
    }
}

#[derive(IntoElement)]
pub struct Popover {
    base: Div,
    key: &'static str,
    group: Popovers,
    button: Option<Button>,
    /// A trigger the caller draws instead of a button, which the popover makes clickable.
    face: Option<AnyElement>,
    /// What a screen reader calls the `face` trigger, which draws no text the reader can reach.
    name: Option<SharedString>,
    menu: Option<Menu>,
    hold_menu: Option<Menu>,
    selected: bool,
    commands: bool,
    on_open: Option<Open>,
}

impl Popover {
    pub fn new(key: &'static str, group: Popovers) -> Self {
        Self {
            base: div(),
            key,
            group,
            button: None,
            face: None,
            name: None,
            menu: None,
            hold_menu: None,
            selected: false,
            commands: false,
            on_open: None,
        }
    }

    pub fn button(mut self, button: Button) -> Self {
        self.button = Some(button);
        self
    }

    /// Opens the popover from `face`, drawn as given, rather than from a button. A click on it
    /// toggles the popover and goes no further.
    pub fn face(mut self, face: impl IntoElement) -> Self {
        self.face = Some(face.into_any_element());
        self
    }

    /// Names the `face` trigger for screen readers. A button trigger names itself and ignores it.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn menu(mut self, menu: Menu) -> Self {
        self.menu = Some(menu);
        self
    }

    /// Shows an alternate menu during a long press on the button trigger.
    pub(crate) fn hold_menu(mut self, menu: Menu) -> Self {
        self.hold_menu = Some(menu);
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn commands(mut self) -> Self {
        self.commands = true;
        self
    }

    /// Runs `handler` when a click on the trigger opens the popover, not when it closes it, as
    /// for reading afresh what the menu lists.
    pub fn on_open(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open = Some(Box::new(handler));
        self
    }
}

impl Styled for Popover {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            mut base,
            key,
            group,
            button,
            face,
            name,
            menu,
            hold_menu,
            selected,
            commands,
            on_open,
        } = self;
        let overrides = std::mem::take(base.style());

        let open = group.shows(key);
        let trigger = group.trigger(key);
        let held = hold_menu.as_ref().map(|_| {
            let group = group.clone();
            window.use_keyed_state(
                SharedString::from(format!("{key}-hold")),
                cx,
                |window, cx| {
                    let activation =
                        cx.observe_window_activation(window, move |hold: &mut Hold, window, cx| {
                            if !window.is_window_active()
                                && matches!(
                                    hold.phase,
                                    HoldPhase::Waiting { .. } | HoldPhase::Open(_)
                                )
                            {
                                hold.close_menu(&group, key);
                                hold.phase = HoldPhase::Cancelled;
                                cx.notify();
                            }
                        });
                    Hold {
                        phase: HoldPhase::Idle,
                        _activation: activation,
                    }
                },
            )
        });
        let press = held.as_ref().and_then(|held| match held.read(cx).phase {
            HoldPhase::Open(at) => Some((at, held.downgrade())),
            _ => None,
        });
        let toggle: Toggle = {
            let group = group.clone();
            let held = held.clone();
            Rc::new(move |event, window, cx| {
                if held.as_ref().is_some_and(|held| match held.read(cx).phase {
                    HoldPhase::Open(_) => true,
                    HoldPhase::Cancelled => matches!(event, ClickEvent::Mouse(_)),
                    _ => false,
                }) {
                    return;
                }
                group.toggle(key);
                if let Some(on_open) = on_open.as_ref().filter(|_| group.shows(key)) {
                    on_open(event, window, cx);
                }
                cx.refresh_windows();
            })
        };
        let head = match (face, button) {
            (Some(face), _) => Some(
                head(trigger.clone()).max_w_full().child(
                    div()
                        .id(key)
                        .role(gpui::accesskit::Role::Button)
                        .aria_expanded(open)
                        .when_some(name, |this, name| this.aria_label(name))
                        .max_w_full()
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |event, window, cx| toggle(event, window, cx))
                        .child(face),
                ),
            ),
            (None, Some(button)) => Some(
                head(trigger.clone())
                    .when_some(held, |head, held| track_hold(head, held, key, &group))
                    .child(
                        button
                            .selected(selected || open)
                            .expanded(open)
                            .on_click(move |event, window, cx| toggle(event, window, cx)),
                    ),
            ),
            (None, None) => None,
        };
        let menu = match press {
            Some((at, held)) => hold_menu.map(|menu| {
                let group = group.clone();
                let active = Rc::new(move |cx: &App| {
                    group.shows(key)
                        && held.upgrade().is_some_and(|held| {
                            matches!(held.read(cx).phase, HoldPhase::Open(start) if start == at)
                        })
                });
                menu.pressed_at(MouseButton::Left, at, Some(active))
            }),
            None => menu,
        };
        let body = menu.filter(|_| open).map(|menu| {
            let outside = group.clone();
            let chosen = group.clone();

            menu.trigger(trigger)
                .on_dismiss(move |_, _, cx| {
                    outside.close();
                    cx.refresh_windows();
                })
                .when(commands, |menu| {
                    menu.on_action(move |_, _, cx| {
                        chosen.close();
                        cx.refresh_windows();
                    })
                })
        });

        let mut popover = base.relative().children(head).children(body);
        popover.style().refine(&overrides);
        popover
    }
}

/// Tracks the button across the entire window, leaving release over a row to the menu.
fn track_hold(head: Div, held: Entity<Hold>, key: &'static str, group: &Popovers) -> Div {
    let down = held.clone();
    let opening = group.clone();
    let closing = group.clone();
    let release = move |event: &MouseUpEvent, window: &mut Window, cx: &mut App| {
        if event.button != MouseButton::Left || matches!(held.read(cx).phase, HoldPhase::Idle) {
            return;
        }
        let held = held.clone();
        let closing = closing.clone();
        // Let the row and the trigger handle this release before resetting the press.
        window.defer(cx, move |_, cx| {
            held.update(cx, |hold, cx| {
                hold.close_menu(&closing, key);
                hold.phase = HoldPhase::Idle;
                cx.notify();
            });
        });
    };
    head.capture_any_mouse_down(move |event, window, cx| {
        if event.button != MouseButton::Left {
            return;
        }
        let at = event.position;
        let opening = opening.clone();
        let waiting = down.downgrade();
        let timer = window.spawn(cx, async move |cx| {
            cx.background_executor().timer(HOLD_DELAY).await;
            cx.update(|_, cx| {
                waiting
                    .update(cx, |hold, cx| {
                        hold.phase = HoldPhase::Open(at);
                        opening.open(key);
                        cx.notify();
                    })
                    .ok();
            })
            .ok();
        });
        down.update(cx, |hold, _| {
            hold.phase = HoldPhase::Waiting { _timer: timer }
        });
    })
    .capture_any_mouse_up(release.clone())
    .on_mouse_up_out(MouseButton::Left, release)
}

fn head(trigger: Trigger) -> Div {
    div().on_children_prepainted(move |bounds, _, _| trigger.observe(bounds))
}
