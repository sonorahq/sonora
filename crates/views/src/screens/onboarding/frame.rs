//! The lines every page of the setup stands on. They are the same for all pages, and every length is
//! worked out from the window of the frame, so the setup follows a resize at once.

use gpui::{Bounds, Pixels, Window, point, px, size};
use ui::Room;

use super::Step;

/// The proportions of every picture.
const WIDE: f32 = 16. / 10.;
/// How wide a still stands. A film takes all the room there is, since its text is small.
const STILL: Pixels = px(700.);

/// Where everything stands in a window of one size.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    width: Pixels,
    height: Pixels,
    /// Whether the window has the room of a full-size one.
    pub(super) grand: bool,
    /// Whether the window has the room for a picture beside the words.
    pub(super) paired: bool,
    /// How far the plateau and the picture stand in from the window's edges, on every side.
    margin: Pixels,
    /// How far everything on the plateau stands in from its edges, on every side.
    pad: Pixels,
    /// How wide the words run beside a picture.
    words: Pixels,
    /// How wide the services stand on the first page.
    grid: Pixels,
    /// How far the picture stands from the plateau.
    pub(super) gap: Pixels,
}

impl Frame {
    pub(super) fn of(window: &Window) -> Self {
        let view = window.viewport_size();
        let grand = Room::of(view.width).fits(Room::Vast);
        let (margin, pad, words, grid, gap) = match grand {
            true => (px(48.), px(44.), px(330.), px(640.), px(32.)),
            false => (px(32.), px(32.), px(312.), px(560.), px(24.)),
        };
        let frame = Self {
            width: view.width,
            height: view.height,
            grand,
            paired: false,
            margin,
            pad,
            words,
            grid,
            gap,
        };
        if view.width < grid + frame.inset() * 2. {
            let margin = margin / 2.;
            let whole = view.width - (margin + pad) * 2.;
            return Self {
                margin,
                words: whole,
                grid: whole,
                ..frame
            };
        }
        let (_, room) = frame.aside();
        Self {
            paired: Room::of(room).fits(Room::Snug),
            ..frame
        }
    }

    /// How far everything on the plateau stands in from the window's edges, on every side.
    pub(super) fn inset(&self) -> Pixels {
        self.margin + self.pad
    }

    /// How wide the words and the buttons of `step` run.
    pub(super) fn inner(&self, step: Step) -> Pixels {
        match step {
            Step::Service => self.grid,
            _ => self.words,
        }
    }

    /// The plateau once the pictures have come in as far as `seen`, stretched over the window as far
    /// as `stretch`.
    pub(super) fn plateau(&self, seen: f32, stretch: f32) -> Bounds<Pixels> {
        let wide = self.grid + (self.words - self.grid) * seen + self.pad * 2.;
        let tall = self.height - self.margin * 2.;
        let margin = self.margin * (1. - stretch);
        Bounds::new(
            point(margin, margin),
            size(
                wide + (self.width - wide) * stretch,
                tall + (self.height - tall) * stretch,
            ),
        )
    }

    /// The left edge and the width of the room beside the words, from the plateau to the margin.
    fn aside(&self) -> (Pixels, Pixels) {
        let left = self.inset() + self.words + self.pad + self.gap;
        (left, self.width - self.margin - left)
    }

    /// The place of a picture in the middle of the room beside the words, once it has grown from a
    /// still to a film as far as `film`.
    pub(super) fn picture(&self, film: f32) -> Bounds<Pixels> {
        let (left, room) = self.aside();
        let most = room.min((self.height - self.margin * 2.) * WIDE);
        let still = most.min(STILL);
        let width = still + (most - still) * film;
        let height = width / WIDE;
        Bounds::new(
            point(left + (room - width) / 2., (self.height - height) / 2.),
            size(width, height),
        )
    }
}
