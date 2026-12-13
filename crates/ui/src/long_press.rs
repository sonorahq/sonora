use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, Entity, MouseButton, MouseUpEvent, Pixels, Point, SharedString,
    Subscription, Task, Window,
};

use crate::menu::{self, HOLD_REACH, Menu, MenuSearch};
use crate::popover::{Open, Popovers};

/// How long a trigger has to stay pressed before its menu opens for a drag onto an item.
const HOLD_DELAY: Duration = Duration::from_millis(240);

/// Where a press on a popover's trigger stands.
enum Phase {
    Idle,
    /// The button is down and the timer opens the menu unless it comes up first.
    Waiting {
        _timer: Task<()>,
    },
    /// The menu is open for the press that went down at this point.
    Open(Point<Pixels>),
    /// The window lost focus during the press, so the click its release ends in is ignored.
    Cancelled,
}

/// The long press on one popover's trigger, which opens its menu without waiting for the release
/// so a drag onto an item and a release there picks it. A release where the press went down keeps
/// the menu open as a click would, and a release anywhere else closes it. The press is kept across
/// frames and cancelled when the window loses focus.
pub(crate) struct LongPress {
    phase: Phase,
    group: Popovers,
    key: &'static str,
    /// The searches of the menu this press holds open, which hand focus back when it closes it.
    searches: Rc<[MenuSearch]>,
    _activation: Subscription,
}

impl LongPress {
    /// The long press of the popover `key`, kept across frames under that key.
    pub(crate) fn keyed(
        key: &'static str,
        group: &Popovers,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let group = group.clone();
        window.use_keyed_state(
            SharedString::from(format!("{key}-long-press")),
            cx,
            |window, cx| {
                let activation =
                    cx.observe_window_activation(window, |press: &mut Self, window, cx| {
                        if !window.is_window_active()
                            && matches!(press.phase, Phase::Waiting { .. } | Phase::Open(_))
                        {
                            press.end(Phase::Cancelled, false, window, cx);
                            cx.notify();
                        }
                    });
                Self {
                    phase: Phase::Idle,
                    group,
                    key,
                    searches: Rc::from([]),
                    _activation: activation,
                }
            },
        )
    }

    /// The menu to show for the popover. While a long press holds it open that is `hold_menu`,
    /// or `menu` when there is none, set up to pick the item the press is released over.
    pub(crate) fn menu(
        this: &Entity<Self>,
        menu: Option<Menu>,
        hold_menu: Option<Menu>,
        cx: &mut App,
    ) -> Option<Menu> {
        let Phase::Open(at) = this.read(cx).phase else {
            return menu;
        };
        let press = this.downgrade();
        let shown = hold_menu.or(menu).map(|menu| {
            menu.held_at(at, move |cx| {
                press
                    .upgrade()
                    .is_some_and(|press| press.read(cx).holds(at))
            })
        });
        let searches = shown.as_ref().map_or_else(|| Rc::from([]), Menu::searches);
        this.update(cx, |press, _| press.searches = searches);
        shown
    }

    /// Whether a click on the trigger ends a long press rather than toggling the popover.
    pub(crate) fn swallows(&self, event: &ClickEvent) -> bool {
        match self.phase {
            Phase::Open(_) => true,
            Phase::Cancelled => matches!(event, ClickEvent::Mouse(_)),
            Phase::Idle | Phase::Waiting { .. } => false,
        }
    }

    /// Whether the menu opened by the press at `at` is still showing.
    fn holds(&self, at: Point<Pixels>) -> bool {
        matches!(self.phase, Phase::Open(start) if start == at) && self.group.shows(self.key)
    }

    /// Moves on to `next`, closing the menu this press opened unless `keep` is set. Closing hands
    /// focus back from the menu's searches, which a release over an item has already done.
    fn end(&mut self, next: Phase, keep: bool, window: &mut Window, cx: &mut App) {
        if !keep && matches!(self.phase, Phase::Open(_)) && self.group.shows(self.key) {
            menu::release(&self.searches, window, cx);
            self.group.close();
        }
        self.phase = next;
    }
}

/// Starts a long press when the left button goes down on `head` and ends it wherever the button
/// comes up, which leaves a release over an item of the menu to that item. `on_open` runs when the
/// press opens the menu, as it does for a click.
pub(crate) fn track(head: Div, press: Entity<LongPress>, on_open: Option<Open>) -> Div {
    let pressed = press.clone();
    let release = move |event: &MouseUpEvent, window: &mut Window, cx: &mut App| {
        if event.button != MouseButton::Left {
            return;
        }
        let keep = match press.read(cx).phase {
            Phase::Idle => return,
            Phase::Open(at) => (event.position - at).magnitude() <= HOLD_REACH,
            Phase::Waiting { .. } | Phase::Cancelled => false,
        };
        let press = press.clone();
        // The item under the pointer and the trigger's click see this release before it ends.
        window.defer(cx, move |window, cx| {
            press.update(cx, |press, cx| {
                press.end(Phase::Idle, keep, window, cx);
                cx.notify();
            });
        });
    };
    head.capture_any_mouse_down(move |event, window, cx| {
        let open = {
            let press = pressed.read(cx);
            press.group.shows(press.key)
        };
        // A press on the trigger of an open menu is a click that closes it.
        if event.button != MouseButton::Left || open {
            return;
        }
        let at = event.position;
        let waiting = pressed.downgrade();
        let on_open = on_open.clone();
        let timer = window.spawn(cx, async move |cx| {
            cx.background_executor().timer(HOLD_DELAY).await;
            cx.update(|window, cx| {
                let opened = waiting.update(cx, |press, cx| {
                    press.phase = Phase::Open(at);
                    press.group.open(press.key);
                    cx.notify();
                });
                if let Some(on_open) = on_open.filter(|_| opened.is_ok()) {
                    on_open(&(), window, cx);
                }
                cx.refresh_windows();
            })
            .ok();
        });
        pressed.update(cx, |press, _| {
            press.phase = Phase::Waiting { _timer: timer }
        });
    })
    .capture_any_mouse_up(release.clone())
    .on_mouse_up_out(MouseButton::Left, release)
}
