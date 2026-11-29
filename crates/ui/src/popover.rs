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

/// How long the button trigger has to stay pressed before the hold menu replaces its click.
const HOLD_DELAY: Duration = Duration::from_millis(240);

/// Runs when a click on the trigger opens the popover.
pub(crate) type Open = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
/// Opens or closes the popover from a click on its trigger, shared by either kind of trigger.
type Toggle = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Where a press on a trigger with a hold menu stands.
enum HoldPhase {
    Idle,
    /// The button is down and the timer opens the hold menu unless it comes up first.
    Waiting {
        _timer: Task<()>,
    },
    /// The hold menu is open for the press that went down at this point.
    Open(Point<Pixels>),
    /// The window lost focus during the press, so the click its release ends in is ignored.
    Cancelled,
}

/// The press on one popover's button trigger, kept across frames and cancelled when the window
/// loses focus.
struct Hold {
    phase: HoldPhase,
    group: Popovers,
    key: &'static str,
    _activation: Subscription,
}

impl Hold {
    fn keyed(
        key: &'static str,
        group: &Popovers,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let group = group.clone();
        window.use_keyed_state(
            SharedString::from(format!("{key}-hold")),
            cx,
            |window, cx| {
                let activation =
                    cx.observe_window_activation(window, |hold: &mut Self, window, cx| {
                        if !window.is_window_active()
                            && matches!(hold.phase, HoldPhase::Waiting { .. } | HoldPhase::Open(_))
                        {
                            hold.end(HoldPhase::Cancelled);
                            cx.notify();
                        }
                    });
                Self {
                    phase: HoldPhase::Idle,
                    group,
                    key,
                    _activation: activation,
                }
            },
        )
    }

    /// Where the press that opened the hold menu went down, while that menu is open.
    fn open_at(&self) -> Option<Point<Pixels>> {
        match self.phase {
            HoldPhase::Open(at) => Some(at),
            _ => None,
        }
    }

    /// Whether the hold menu opened by the press at `at` is still showing.
    fn holds(&self, at: Point<Pixels>) -> bool {
        self.open_at() == Some(at) && self.group.shows(self.key)
    }

    /// Whether `event` ends a hold rather than asking for the regular menu.
    fn swallows(&self, event: &ClickEvent) -> bool {
        match self.phase {
            HoldPhase::Open(_) => true,
            HoldPhase::Cancelled => matches!(event, ClickEvent::Mouse(_)),
            HoldPhase::Idle | HoldPhase::Waiting { .. } => false,
        }
    }

    /// Closes the hold menu if it is showing and moves on to `next`.
    fn end(&mut self, next: HoldPhase) {
        if matches!(self.phase, HoldPhase::Open(_)) && self.group.shows(self.key) {
            self.group.close();
        }
        self.phase = next;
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
        let hold = hold_menu
            .is_some()
            .then(|| Hold::keyed(key, &group, window, cx));
        // While a hold is open the hold menu takes the regular one's place.
        let held_at = hold
            .as_ref()
            .and_then(|hold| Some((hold.read(cx).open_at()?, hold.downgrade())));
        let menu = match (held_at, hold_menu) {
            (Some((at, hold)), Some(hold_menu)) => Some(hold_menu.held_at(at, move |cx| {
                hold.upgrade().is_some_and(|hold| hold.read(cx).holds(at))
            })),
            _ => menu,
        };
        let toggle: Toggle = {
            let group = group.clone();
            let hold = hold.clone();
            Rc::new(move |event, window, cx| {
                if hold
                    .as_ref()
                    .is_some_and(|hold| hold.read(cx).swallows(event))
                {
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
                head(trigger.clone()).when_some(hold, track_hold).child(
                    button
                        .selected(selected || open)
                        .expanded(open)
                        .on_click(move |event, window, cx| toggle(event, window, cx)),
                ),
            ),
            (None, None) => None,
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

/// Starts a hold when the left button goes down on `head` and ends it wherever the button comes
/// up, which leaves a release over a row of the hold menu to that row.
fn track_hold(head: Div, hold: Entity<Hold>) -> Div {
    let pressed = hold.clone();
    let release = move |event: &MouseUpEvent, window: &mut Window, cx: &mut App| {
        if event.button != MouseButton::Left || matches!(hold.read(cx).phase, HoldPhase::Idle) {
            return;
        }
        let hold = hold.clone();
        // The row under the pointer and the trigger's click see this release before it ends.
        window.defer(cx, move |_, cx| {
            hold.update(cx, |hold, cx| {
                hold.end(HoldPhase::Idle);
                cx.notify();
            });
        });
    };
    head.capture_any_mouse_down(move |event, _, cx| {
        if event.button != MouseButton::Left {
            return;
        }
        let at = event.position;
        let waiting = pressed.downgrade();
        let timer = cx.spawn(async move |cx| {
            cx.background_executor().timer(HOLD_DELAY).await;
            waiting
                .update(cx, |hold, cx| {
                    hold.phase = HoldPhase::Open(at);
                    hold.group.open(hold.key);
                    cx.notify();
                })
                .ok();
        });
        pressed.update(cx, |hold, _| {
            hold.phase = HoldPhase::Waiting { _timer: timer }
        });
    })
    .capture_any_mouse_up(release.clone())
    .on_mouse_up_out(MouseButton::Left, release)
}

fn head(trigger: Trigger) -> Div {
    div().on_children_prepainted(move |bounds, _, _| trigger.observe(bounds))
}
