//! The cached views that draw a karaoke row a word at a time, so a frame of the sweep builds only
//! the words whose letters moved.

use std::collections::HashMap;
use std::time::Duration;

use gpui::prelude::*;

use gpui::{AnyElement, App, Entity, Pixels, StyleRefinement, Window};

use super::lettering::{LetterLook, Lettering};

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

/// Which word a [`KaraokeWord`] draws: the line by its place in the sheet and its start, the row
/// of the line and the word along the row. Two lines of a duet can start at the same moment.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct WordKey {
    verse: usize,
    line: Duration,
    row: usize,
    word: usize,
}

/// The sweep across the words of one karaoke row drawn as a view of its own, so its letters are
/// laid out on their own rather than in the sheet.
pub(super) struct KaraokeSweep {
    look: WordLook,
}

/// Which row a [`KaraokeSweep`] crosses: the line by its place in the sheet and its start, and the
/// row of the line.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct SweepKey {
    verse: usize,
    line: Duration,
    row: usize,
}

/// The word and sweep views of the karaoke rows a sheet draws, kept from one frame to the next
/// while their words stay on screen.
#[derive(Default)]
pub(super) struct WordViews {
    views: HashMap<WordKey, (Entity<KaraokeWord>, u64)>,
    sweeps: HashMap<SweepKey, (Entity<KaraokeSweep>, u64)>,
    turn: u64,
}

/// The word views a karaoke row places its words through, with the app that makes them.
pub(super) struct Words<'a> {
    pub(super) views: &'a mut WordViews,
    /// The place in the sheet of the line the row belongs to.
    pub(super) verse: usize,
    pub(super) cx: &'a mut App,
}

impl WordViews {
    /// Places the word `word` of row `row` of the line starting at `line` with `letters`, as the
    /// view that drew it last frame. The view replays that drawing when nothing about its
    /// letters changed since, and is built again otherwise.
    pub(super) fn place(
        &mut self,
        (verse, line, row, word): (usize, Duration, usize, usize),
        letters: Vec<LetterLook>,
        bleed: Pixels,
        rtl: bool,
        cx: &mut App,
    ) -> AnyElement {
        let key = WordKey {
            verse,
            line,
            row,
            word,
        };
        // A word read left to right leaves the sweep across its letters to the row, so how far
        // the sweep has reached into them changes nothing it draws.
        let mut letters = letters;
        if !rtl {
            for letter in &mut letters {
                letter.sweep = None;
            }
        }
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
        // The word covers the whole row, as its letters are placed against the row's edges. It
        // is laid out on its own, so a word built again leaves the sheet's layout be.
        view.cached(StyleRefinement::default().absolute().inset_0())
            .movable()
            .stale(changed)
            .into_any_element()
    }

    /// Places the sweep across row `row` of the line starting at `line`, over the letters
    /// `swept` it is crossing, as the view that drew it last frame. Like a word, it replays
    /// when nothing about it changed and is built again otherwise.
    pub(super) fn sweep(
        &mut self,
        (verse, line, row): (usize, Duration, usize),
        swept: Vec<LetterLook>,
        bleed: Pixels,
        rtl: bool,
        cx: &mut App,
    ) -> AnyElement {
        let key = SweepKey { verse, line, row };
        let look = WordLook {
            letters: swept,
            bleed,
            rtl,
        };
        let turn = self.turn;
        let (view, changed) = match self.sweeps.get_mut(&key) {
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
                let view = cx.new(|_| KaraokeSweep { look });
                self.sweeps.insert(key, (view.clone(), turn));
                (view, true)
            }
        };
        view.cached(StyleRefinement::default().absolute().inset_0())
            .movable()
            .stale(changed)
            .into_any_element()
    }

    /// Starts a turn of drawing, dropping the views of words and sweeps that neither of the last
    /// two drew. A frame takes two turns when the sheet itself draws after its sung rows moved on.
    pub(super) fn turn(&mut self) {
        let turn = self.turn;
        self.views.retain(|_, (_, drawn)| *drawn + 1 >= turn);
        self.sweeps.retain(|_, (_, drawn)| *drawn + 1 >= turn);
        self.turn += 1;
    }
}

impl Render for KaraokeSweep {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let WordLook {
            letters,
            bleed,
            rtl,
        } = &self.look;
        Lettering::new(letters.clone(), *bleed, *rtl).sweep_only()
    }
}

impl Render for KaraokeWord {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let WordLook {
            letters,
            bleed,
            rtl,
        } = &self.look;
        Lettering::new(letters.clone(), *bleed, *rtl).letters_only()
    }
}
