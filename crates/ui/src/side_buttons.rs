use gpui::prelude::*;
use gpui::{
    App, DispatchPhase, HitboxBehavior, MouseButton, MouseDownEvent, NavigationDirection, Window,
    canvas,
};

/// Hears the back and forward buttons on the side of a mouse for everything inside an element.
pub trait SideButtons: ParentElement + Sized {
    /// Calls `turn` when a side button goes down over the element. Content that hands the wheel on
    /// to the page hands these on too, while anything that occludes the element, such as a dialog,
    /// keeps them. Call it before adding children, so they get the press first, and only on an
    /// element that is positioned.
    fn on_side_button(
        self,
        turn: impl Fn(NavigationDirection, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.child(
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_, hitbox, window, _| {
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if let MouseButton::Navigate(direction) = event.button
                            && phase == DispatchPhase::Bubble
                            && hitbox.should_handle_scroll(window)
                        {
                            turn(direction, window, cx);
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

impl<E: ParentElement> SideButtons for E {}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Context, Modifiers, Render, TestAppContext, div, point, px};

    use super::*;

    /// A page with a pinned head on top, rows in the middle and a dialog at the bottom, each 100
    /// pixels tall.
    struct Page {
        turns: Rc<RefCell<Vec<NavigationDirection>>>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let turns = self.turns.clone();
            let band = || div().w_full().h(px(100.));
            div()
                .relative()
                .size_full()
                .on_side_button(move |direction, _, _| turns.borrow_mut().push(direction))
                .child(band().block_mouse_except_scroll())
                .child(band())
                .child(band().occlude())
        }
    }

    #[gpui::test]
    fn pinned_content_hands_side_buttons_on_and_a_dialog_keeps_them(cx: &mut TestAppContext) {
        let turns = Rc::new(RefCell::new(Vec::new()));
        let (_, ref mut cx) = cx.add_window_view(|_, _| Page {
            turns: turns.clone(),
        });
        let mut press = |y: f32, button| {
            cx.simulate_mouse_down(point(px(50.), px(y)), button, Modifiers::default());
            turns.take()
        };
        let (back, forward) = (NavigationDirection::Back, NavigationDirection::Forward);

        assert_eq!(press(50., MouseButton::Navigate(back)), [back]);
        assert_eq!(press(50., MouseButton::Navigate(forward)), [forward]);
        assert_eq!(press(150., MouseButton::Navigate(back)), [back]);
        assert_eq!(press(250., MouseButton::Navigate(back)), []);
        assert_eq!(press(150., MouseButton::Left), []);
    }
}
