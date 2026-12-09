//! The letters of a karaoke row that rise, glow and swell one by one, and the cached views that
//! draw them a word at a time, so a frame of the sweep builds only the words whose letters moved.

use std::collections::HashMap;
use std::time::Duration;

use gpui::prelude::*;

use gpui::{
    AnyElement, App, Div, Entity, Hsla, Pixels, Point, SharedString, StyleRefinement, TextShadow,
    Window, div, px,
};

/// One letter of a karaoke row as it stands at the current position, everything it draws from.
#[derive(Clone, PartialEq)]
pub(super) struct LetterLook {
    pub(super) text: SharedString,
    /// Where the letter's box starts along the row, from the edge the row is read from.
    pub(super) near: Pixels,
    /// How wide the letter's box is.
    pub(super) span: Pixels,
    /// How large the letter is drawn against the row's own size.
    pub(super) drawn: f32,
    /// The text size of a letter drawn larger than the row, `None` at the row's own size.
    pub(super) size: Option<Pixels>,
    /// How far the letter stands above its line.
    pub(super) lift: Pixels,
    /// Whether the letter never moves in a verse kept on the grid, which keeps it hinted on a
    /// whole-pixel baseline the way the whole row draws it.
    pub(super) rest: bool,
    /// The colour and softness of the glow around a glowing letter.
    pub(super) halo: Option<(Hsla, Pixels)>,
    /// The colour of the sung letter laid over the unsung one.
    pub(super) lit: Hsla,
    /// Whether the sweep has crossed the whole letter.
    pub(super) full: bool,
    /// How far into the letter the sweep has reached and how soft its edge is, while it crosses.
    pub(super) sweep: Option<(Pixels, Pixels)>,
}

/// One word of a karaoke row drawn as a view of its own, so a word whose letters stand still
/// replays last frame's drawing while the word being sung is built again.
pub(super) struct KaraokeWord {
    look: WordLook,
}

/// Everything a word of a karaoke row draws, compared by the sheet each frame to tell a word that
/// stands still from one that has to be built again.
#[derive(Clone, PartialEq)]
struct WordLook {
    letters: Vec<LetterLook>,
    /// How far each letter's box reaches past the letter on every side.
    bleed: Pixels,
    /// Whether the row reads right to left, which places the letters from its right edge.
    rtl: bool,
}

/// Which word a [`KaraokeWord`] draws: the line by its start, the row of the line and the word
/// along the row.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct WordKey {
    line: Duration,
    row: usize,
    word: usize,
}

/// The word views of the karaoke rows a sheet draws, kept from one frame to the next while their
/// words stay on screen.
#[derive(Default)]
pub(super) struct WordViews {
    views: HashMap<WordKey, (Entity<KaraokeWord>, u64)>,
    turn: u64,
}

/// The word views a karaoke row places its words through, with the app that makes them.
pub(super) struct Words<'a> {
    pub(super) views: &'a mut WordViews,
    pub(super) cx: &'a mut App,
}

impl LetterLook {
    /// The letter's box, `bleed` larger than the letter on every side, placed along the row from
    /// its left edge or, when `rtl`, from its right edge.
    pub(super) fn draw(&self, bleed: Pixels, rtl: bool) -> Div {
        let place = move |this: Div, near: Pixels| match rtl {
            true => this.right(near),
            false => this.left(near),
        };
        // Every box inside a resting letter keeps its fraction across, since a rounded one would
        // shift the letter.
        let rest = self.rest;
        let grid = move |this: Div| match rest {
            true => this.pixel_snap(true).pixel_snap_x(false),
            false => this,
        };
        let drawn = self.drawn;
        let text = &self.text;
        let glyph = || {
            grid(place(div().absolute().top(bleed), bleed * drawn))
                .whitespace_nowrap()
                .child(text.clone())
        };
        let halo = self.halo.map(|(color, blur)| {
            glyph()
                .text_color(gpui::transparent_black())
                .text_shadow([TextShadow {
                    color,
                    offset: Point::default(),
                    blur,
                }])
        });
        let sweep = self.sweep.map(|(reached, soft)| {
            grid(place(div().absolute().top_0().bottom_0(), px(0.)))
                .w(reached)
                .overflow_hidden()
                .text_color(self.lit)
                .map(|this| match rtl {
                    true => this.fade_sides(soft, px(0.)),
                    false => this.fade_sides(px(0.), soft),
                })
                .child(glyph())
        });
        let letter = grid(place(
            div().absolute().top(-bleed).bottom(-bleed),
            self.near,
        ))
        .w(self.span)
        .when_some(self.size, |this, size| this.text_size(size))
        .children(halo)
        .child(glyph())
        // A sung letter lies over its unsung self, as the sweep does while it crosses it, so
        // it keeps its colour when the sweep moves on.
        .when(self.full, |this| this.child(glyph().text_color(self.lit)))
        .children(sweep);
        match self.lift > px(0.) {
            true => letter.top(-bleed - self.lift),
            false => letter,
        }
    }
}

impl WordViews {
    /// Places the word `word` of row `row` of the line starting at `line` with `letters`, as the
    /// view that drew it last frame. The view replays that drawing when nothing about its
    /// letters changed since, and is built again otherwise.
    pub(super) fn place(
        &mut self,
        (line, row, word): (Duration, usize, usize),
        letters: Vec<LetterLook>,
        bleed: Pixels,
        rtl: bool,
        cx: &mut App,
    ) -> AnyElement {
        let key = WordKey { line, row, word };
        let look = WordLook {
            letters,
            bleed,
            rtl,
        };
        let turn = self.turn;
        let (view, changed) = match self.views.get_mut(&key) {
            Some((view, drawn)) if *drawn != turn => {
                *drawn = turn;
                let changed = view.update(cx, |view, _| {
                    let changed = view.look != look;
                    view.look = look;
                    changed
                });
                (view.clone(), changed)
            }
            _ => {
                let view = cx.new(|_| KaraokeWord { look });
                self.views.insert(key, (view.clone(), turn));
                (view, true)
            }
        };
        // The word covers the whole row, as its letters are placed against the row's edges.
        match changed {
            true => div().absolute().inset_0().child(view).into_any_element(),
            false => view
                .cached(StyleRefinement::default().absolute().inset_0())
                .movable()
                .into_any_element(),
        }
    }

    /// Ends a frame of the sheet, dropping the views of words it no longer drew.
    pub(super) fn finish(&mut self) {
        let turn = self.turn;
        self.views.retain(|_, (_, drawn)| *drawn == turn);
        self.turn += 1;
    }
}

impl Render for KaraokeWord {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let WordLook {
            letters,
            bleed,
            rtl,
        } = &self.look;
        div()
            .size_full()
            .children(letters.iter().map(|letter| letter.draw(*bleed, *rtl)))
    }
}
