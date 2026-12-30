//! The children of a lyrics sheet's scroller as its rows are placed in them. Rows far off screen
//! are only spacers, and a run of them stands as one spacer, so a long sheet lays out and paints a
//! handful of children for the rows nobody sees rather than one each.

use gpui::prelude::*;

use gpui::{AnyElement, Pixels, Window, div, px};

use super::verse::RowSlot;

/// The scroller's children so far, the row key each one anchors the hold by and where every row
/// stands among them.
pub(super) struct Placed {
    children: Vec<AnyElement>,
    keys: Vec<usize>,
    slots: Vec<RowSlot>,
    /// The run of spacers still open, which becomes one child once a drawn row ends it.
    run: Option<Run>,
    /// The scroller's gap between children in device pixels, rounded the way layout rounds it.
    gap: f32,
    scale: f32,
}

/// A run of rows drawn as one spacer: the row it starts with, the child it will be, and its
/// height so far in device pixels.
struct Run {
    first: usize,
    child: usize,
    height: f32,
}

/// What a sheet's scroller is given once every row is placed.
pub(super) struct Children {
    pub(super) children: Vec<AnyElement>,
    pub(super) keys: Vec<usize>,
    pub(super) slots: Vec<RowSlot>,
}

impl Placed {
    /// Places rows in a scroller that leaves `gap` between its children.
    pub(super) fn new(gap: Pixels, window: &Window) -> Self {
        let scale = window.scale_factor();
        Self {
            children: Vec::new(),
            keys: Vec::new(),
            slots: Vec::new(),
            run: None,
            gap: device_length(gap, scale),
            scale,
        }
    }

    /// Places `element` as the one row so far, for a sheet with no synced lines.
    pub(super) fn alone(element: impl IntoElement, window: &Window) -> Self {
        let mut placed = Self::new(Pixels::ZERO, window);
        placed.push(element);
        placed
    }

    /// The index the next row takes.
    pub(super) fn row(&self) -> usize {
        self.slots.len()
    }

    /// Places a drawn row as a child of its own.
    pub(super) fn push(&mut self, element: impl IntoElement) {
        self.push_child(element, None);
    }

    /// Places a row laid out `height` tall as a child of its own. The next frame reads this height
    /// back rather than measuring the child, since a child an animation moves measures a little off
    /// and a row laid out from its own measure would grow or shrink a bit further every frame.
    pub(super) fn push_tall(&mut self, element: impl IntoElement, height: Pixels) {
        self.push_child(element, Some(height));
    }

    fn push_child(&mut self, element: impl IntoElement, height: Option<Pixels>) {
        self.close();
        let row = self.row();
        self.slots.push(RowSlot {
            child: self.children.len(),
            top: Pixels::ZERO,
            height,
        });
        self.keys.push(row);
        self.children.push(element.into_any_element());
    }

    /// Places a row off screen `height` tall, which joins the spacer of the rows right before it.
    /// The spacer grows by the row and the gap layout would have left between the two, so every
    /// row after it lands where it would among separate spacers.
    pub(super) fn spare(&mut self, height: Pixels) {
        let row = self.row();
        let tall = device_length(height, self.scale);
        let (child, top) = match &mut self.run {
            Some(run) => {
                let top = run.height + self.gap;
                run.height = top + tall;
                (run.child, top)
            }
            None => {
                let child = self.children.len();
                self.run = Some(Run {
                    first: row,
                    child,
                    height: tall,
                });
                (child, 0.)
            }
        };
        self.slots.push(RowSlot {
            child,
            top: px(top / self.scale),
            height: Some(height),
        });
    }

    /// Ends placing and hands over the children with their keys and the rows' slots.
    pub(super) fn finish(mut self) -> Children {
        self.close();
        Children {
            children: self.children,
            keys: self.keys,
            slots: self.slots,
        }
    }

    /// Ends the open run of spacers as one child.
    fn close(&mut self) {
        let Some(run) = self.run.take() else {
            return;
        };
        self.keys.push(run.first);
        self.children.push(
            div()
                .flex_none()
                .w_full()
                .h(px(run.height / self.scale))
                .into_any_element(),
        );
    }
}

/// A logical length in whole device pixels, rounding a half toward zero as layout snaps it.
fn device_length(length: Pixels, scale: f32) -> f32 {
    let device = f32::from(length) * scale;
    match device.fract() == 0.5 {
        true => device.trunc(),
        false => device.round(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Context, Render, ScrollHandle, TestAppContext, VisualTestContext, point, size};

    use super::super::verse::LaidRows;
    use super::*;

    const TALL: Pixels = px(30.);
    const GAP: Pixels = px(17.5);
    const ROOM: f32 = 44.;

    /// A sheet whose rows take the height the last frame had them at, under a room that opens.
    struct Sheet {
        scroll: ScrollHandle,
        slots: Vec<RowSlot>,
        room: f32,
    }

    impl Render for Sheet {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            window.request_animation_frame();
            let mut placed = Placed::new(GAP, window);
            for row in 0..6 {
                if row == 2 {
                    let shut = GAP * (1. - self.room / ROOM);
                    let room = div().flex_none().h(px(self.room)).mb(-shut);
                    placed.push(room);
                    continue;
                }
                let height = self.height(row).unwrap_or(TALL);
                placed.push_tall(div().flex_none().w_full().h(height), height);
            }
            let placed = placed.finish();
            self.slots = placed.slots;
            div()
                .id("sheet")
                .size_full()
                .flex()
                .flex_col()
                .gap(GAP)
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .children(placed.children)
        }
    }

    impl Sheet {
        fn height(&self, row: usize) -> Option<Pixels> {
            let laid = LaidRows::new(&self.scroll, false, &self.slots).row(row)?;
            Some(laid.size.height).filter(|height| *height > Pixels::ZERO)
        }
    }

    #[gpui::test]
    fn rows_keep_their_height_while_a_room_above_them_opens_and_shuts(cx: &mut TestAppContext) {
        for seed in 1..=20 {
            slide_rows(seed, cx);
        }
    }

    /// Scrolls a sheet while its room opens and shuts, in frames that come at uneven times picked
    /// by `seed`, and checks every row in each of them. In even frames a measured height is right.
    fn slide_rows(seed: u64, cx: &mut TestAppContext) {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f32 / (1u64 << 53) as f32
        };
        let window = cx.open_window(size(px(200.), px(200.)), |_, _| Sheet {
            scroll: ScrollHandle::new(),
            slots: Vec::new(),
            room: 0.,
        });
        VisualTestContext::from_window(window.into(), cx).simulate_scale_factor_change(2.);
        let sheet = window.root(cx).expect("the window has a root");
        let (mut room, mut offset, mut scrolled) = (0f32, 0f32, false);
        let ease = 0.02 + random() * 0.2;
        for frame in 0..300 {
            let open = if frame % 150 < 75 { ROOM } else { 0. };
            room += (open - room) * ease;
            let aim = if frame % 120 < 60 { -40. } else { 0. };
            offset += ((aim - offset) * 0.2f32).round() / 2.;
            sheet.update(cx, |sheet, cx| {
                sheet.room = room;
                sheet.scroll.set_offset(point(px(0.), px(offset)));
                cx.notify();
            });
            let wait = 16_667. * (0.6 + random() * 1.2);
            cx.executor()
                .advance_clock(Duration::from_micros(wait as u64));
            cx.run_frame();
            scrolled |= sheet.read_with(cx, |sheet, _| sheet.scroll.offset().y < px(-30.));
            for row in [0, 1, 3, 4, 5] {
                let height = sheet.read_with(cx, |sheet, _| sheet.height(row));
                assert_eq!(height, Some(TALL), "row {row}, frame {frame}, seed {seed}");
            }
        }
        assert!(scrolled, "the sheet is too short to scroll");
    }
}
