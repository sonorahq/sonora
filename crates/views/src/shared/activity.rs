use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{App, Context, DispatchPhase, LongPressEvent, MouseDownEvent, MouseEvent};
use gpui::{MouseMoveEvent, MouseUpEvent, PinchEvent, ScrollEvent, Subscription, Task};
use gpui::{TouchDragEvent, Window, canvas};
use ui::Typed;

type Stir = Rc<dyn Fn(&mut App)>;

/// Reports one idle period in a window and the first input after it. Drop to stop listening.
pub(crate) struct Activity {
    pub(crate) delay: Duration,
    deadline: Rc<Cell<Option<Instant>>>,
    stir: Stir,
    _keys: Subscription,
    _text: Subscription,
    _wait: Task<()>,
}

impl Activity {
    /// Starts the wait. `on_idle` runs once it is over and may answer with how much longer to wait
    /// before it is asked again. `on_resume` runs on the first input after a wait that ended.
    pub(crate) fn new<V: 'static>(
        delay: Duration,
        window: &Window,
        cx: &mut Context<V>,
        on_idle: impl Fn(&mut V, &mut Window, &mut Context<V>) -> Option<Duration> + 'static,
        on_resume: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) -> Self {
        // Input moves the deadline without waking the view or spawning another timer.
        let deadline = Rc::new(Cell::new(Some(cx.background_executor().now() + delay)));
        let due = deadline.clone();
        let wait = cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            while let Some(end) = due.get() {
                let remaining = end.saturating_duration_since(executor.now());
                if remaining.is_zero() {
                    due.set(None);
                    let again = this.update_in(cx, |this, window, cx| on_idle(this, window, cx));
                    let Ok(Some(again)) = again else { return };
                    due.set(Some(executor.now() + again));
                    continue;
                }
                executor.timer(remaining).await;
            }
        });
        let due = Rc::downgrade(&deadline);
        let owner = cx.weak_entity();
        let stir: Stir = Rc::new(move |cx| {
            let Some(due) = due.upgrade() else { return };
            let next = cx.background_executor().now() + delay;
            if due.replace(Some(next)).is_none() {
                owner.update(cx, &on_resume).ok();
            }
        });
        let id = window.window_handle().window_id();
        // A bound shortcut can finish dispatch before a key-down listener hears it.
        let keys = cx.intercept_keystrokes({
            let stir = stir.clone();
            move |_, target, cx| {
                if target.window_handle().window_id() == id {
                    stir(cx);
                }
            }
        });
        // An input method enters text without a keystroke.
        let text = App::observe_global::<Typed>(cx, {
            let stir = stir.clone();
            move |cx| {
                if Typed::window(cx) == Some(id) {
                    stir(cx);
                }
            }
        });
        Self {
            delay,
            deadline,
            stir,
            _keys: keys,
            _text: text,
            _wait: wait,
        }
    }

    /// Whether the wait is over and no input came since.
    pub(crate) fn elapsed(&self) -> bool {
        self.deadline.get().is_none()
    }

    /// Regaining focus restarts a pending wait, but only input can wake an idle player.
    pub(crate) fn restart(&self, cx: &App) {
        if !self.elapsed() {
            self.deadline
                .set(Some(cx.background_executor().now() + self.delay));
        }
    }

    /// Hears the pointer from behind everything else the window draws.
    pub(crate) fn listen(&self) -> impl IntoElement + use<> {
        let stir = self.stir.clone();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                capture::<MouseDownEvent>(&stir, window);
                capture::<MouseUpEvent>(&stir, window);
                capture::<ScrollEvent>(&stir, window);
                capture::<PinchEvent>(&stir, window);
                capture::<LongPressEvent>(&stir, window);
                capture::<TouchDragEvent>(&stir, window);
                let stir = stir.clone();
                let mut at = window.mouse_position();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && std::mem::replace(&mut at, event.position) != event.position
                    {
                        stir(cx);
                    }
                });
            },
        )
        .absolute()
    }
}

fn capture<E: MouseEvent>(stir: &Stir, window: &mut Window) {
    let stir = stir.clone();
    window.on_mouse_event(move |_: &E, phase, _, cx| {
        if phase == DispatchPhase::Capture {
            stir(cx);
        }
    });
}

#[cfg(test)]
mod tests {
    use gpui::{
        EntityInputHandler as _, Modifiers, TestAppContext, VisualTestContext, div, point, px,
    };
    use ui::Input;

    use super::*;

    struct Probe {
        activity: Activity,
        events: Vec<&'static str>,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(self.activity.listen())
                .child(div().size_full().occlude())
        }
    }

    #[gpui::test]
    fn idle_and_resume_only_follow_input_in_this_window(cx: &mut TestAppContext) {
        let (probe, mut main) = cx.add_window_view(|window, cx| Probe {
            activity: Activity::new(
                Duration::from_secs(60),
                window,
                cx,
                |this: &mut Probe, _, _| {
                    this.events.push("idle");
                    None
                },
                |this, _| this.events.push("resume"),
            ),
            events: Vec::new(),
        });
        let mut other = cx.add_empty_window();
        let at = point(px(10.), px(10.));
        let advance = |seconds| {
            cx.scheduler().advance_clock(Duration::from_secs(seconds));
            cx.run_until_parked();
        };

        advance(50);
        main.simulate_mouse_move(at, None, Modifiers::default());
        advance(50);
        main.simulate_click(at, Modifiers::default());
        advance(50);
        main.simulate_scroll(at, at);
        advance(50);
        main.simulate_keystrokes("a");
        main.deactivate_window();
        advance(59);
        main.update(|_, cx| assert!(probe.read(cx).events.is_empty()));
        other.simulate_click(at, Modifiers::default());
        advance(1);
        other.simulate_keystrokes("b");
        main.simulate_mouse_move(at, None, Modifiers::default());
        main.update(|_, cx| {
            assert!(probe.read(cx).activity.elapsed());
            assert_eq!(probe.read(cx).events, ["idle"]);
        });
        main.simulate_click(at, Modifiers::default());
        main.update(|_, cx| assert_eq!(probe.read(cx).events, ["idle", "resume"]));
    }

    #[gpui::test]
    fn a_refused_wait_asks_again_and_composed_text_counts_as_input(cx: &mut TestAppContext) {
        let (probe, mut main) = cx.add_window_view(|window, cx| Probe {
            activity: Activity::new(
                Duration::from_secs(60),
                window,
                cx,
                |this: &mut Probe, _, _| {
                    this.events.push("idle");
                    (this.events.len() == 1).then_some(Duration::from_secs(1))
                },
                |this, _| this.events.push("resume"),
            ),
            events: Vec::new(),
        });
        let field = main.update(|_, cx| cx.new(|cx| Input::new("", cx)));
        let compose = |main: &mut VisualTestContext| {
            main.update(|window, cx| {
                field.update(cx, |field, cx| {
                    field.replace_and_mark_text_in_range(None, "か", None, window, cx)
                })
            });
        };
        let advance = |main: &mut VisualTestContext, seconds| {
            main.executor().advance_clock(Duration::from_secs(seconds));
            main.run_until_parked();
        };

        advance(&mut main, 50);
        compose(&mut main);
        advance(&mut main, 59);
        main.update(|_, cx| assert!(probe.read(cx).events.is_empty()));
        advance(&mut main, 1);
        main.update(|_, cx| assert!(!probe.read(cx).activity.elapsed()));
        advance(&mut main, 1);
        main.update(|_, cx| {
            assert!(probe.read(cx).activity.elapsed());
            assert_eq!(probe.read(cx).events, ["idle", "idle"]);
        });
        compose(&mut main);
        main.update(|_, cx| assert_eq!(probe.read(cx).events, ["idle", "idle", "resume"]));
    }
}
