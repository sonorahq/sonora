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
        self.close();
        let row = self.row();
        self.slots.push(RowSlot {
            child: self.children.len(),
            top: Pixels::ZERO,
            height: None,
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
