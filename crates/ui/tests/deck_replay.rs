//! A scroll moves the rows of a replayed deck as they were drawn, and its owner draws them again.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Context, TestAppContext, Window, canvas, div, point, px};
use ui::{Deck, Theme};

/// A page of ten rows that shows two and a half of them, and notes each row it draws.
struct Page {
    drawn: Rc<RefCell<Vec<usize>>>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let drawn = self.drawn.clone();
        let rows = Deck::new("rows")
            .rows([px(100.); 10])
            .replayed()
            .draw(move |row, _, _| {
                // a row laid out ahead for its covers never gets this far
                let drawn = drawn.clone();
                canvas(move |_, _, _| drawn.borrow_mut().push(row), |_, _, _, _| {})
                    .size_full()
                    .into_any_element()
            });
        div()
            .id("page")
            .size(px(250.))
            .overflow_y_scroll()
            .child(rows)
    }
}

#[gpui::test]
fn a_scroll_draws_no_row_twice_and_a_notify_draws_them_all(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::dark()));
    let drawn = Rc::new(RefCell::new(Vec::new()));
    let (page, mut cx) = cx.add_window_view(|_, _| Page {
        drawn: drawn.clone(),
    });
    cx.run_until_parked_with_frame();
    let scroll = |by: f32, cx: &mut gpui::VisualTestContext| {
        cx.simulate_scroll(point(px(20.), px(20.)), point(px(0.), px(by)));
        cx.run_until_parked_with_frame();
        drawn.take()
    };
    // the first scroll brings the pointer over the page
    scroll(-10., &mut cx);

    assert_eq!(scroll(-50., &mut cx), [3], "only the row that came in");
    assert_eq!(scroll(20., &mut cx), [0_usize; 0], "the same rows, moved");

    page.update(&mut cx, |_, cx| cx.notify());
    cx.run_until_parked_with_frame();
    assert_eq!(drawn.take(), [0, 1, 2], "the owner has something to show");
}
