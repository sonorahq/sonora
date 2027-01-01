use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, Pixels, SharedString, SpringConfig, Window, canvas, div, point, px,
};

use crate::motion::{Sprung, ease_out_cubic, paced, spring};
use crate::veil::effects;

/// How long one row takes to surface out of its blur.
const SURFACE: Duration = Duration::from_millis(220);
/// How long after the row above it each new row starts to surface.
const STAGGER: Duration = Duration::from_millis(18);
/// How far below its place a row starts, and how hard it blurs there.
const RISE: Pixels = px(12.);
const BLUR: Pixels = px(10.);
/// Below this a blur is not worth a layer of its own.
const BLUR_LEAST: Pixels = px(0.05);
/// The box growing and shrinking to fit what it holds.
const GROW: SpringConfig = spring(0.22, 0.04);
/// How close the height has to come to its target to count as landed, in pixels.
const GROW_REST: f32 = 0.5;
/// The same for a row that unfolds or folds up, as a part of its height.
const FOLD_REST: f32 = 0.005;
/// A whole section opening and closing.
const UNROLL: SpringConfig = spring(0.4, 0.);

/// Rows that surface one after another as a list fills: each new row rises a little out of a
/// blur a beat after the one above it. A row that stays across an update keeps its place in
/// the entrance, so only the rows that are new animate. Keep one per list across frames.
#[derive(Default)]
pub struct Cascade {
    started: RefCell<HashMap<SharedString, Instant>>,
}

impl Cascade {
    /// Forgets every row, so the next list to show plays its whole entrance again.
    pub fn clear(&self) {
        self.started.borrow_mut().clear();
    }

    /// Notes the rows on show now, in reading order, by a key that stays the same for the same
    /// row. Call it on every frame before reading `level`.
    pub fn show(&self, keys: impl IntoIterator<Item = SharedString>) {
        let now = Instant::now();
        let mut started = self.started.borrow_mut();
        let mut kept = HashMap::with_capacity(started.len());
        let mut fresh = 0;
        for key in keys {
            let start = started.get(&key).copied().unwrap_or_else(|| {
                let start = now + paced(STAGGER) * fresh;
                fresh += 1;
                start
            });
            kept.insert(key, start);
        }
        *started = kept;
    }

    /// How far through surfacing the row under `key` is, from 0 still hidden to 1 in place. It
    /// asks for another frame while the row is on its way, and a row never shown counts as in
    /// place.
    pub fn level(&self, key: &str, window: &Window, cx: &App) -> f32 {
        let Some(start) = self.started.borrow().get(key).copied() else {
            return 1.;
        };
        if cx.reduce_motion() {
            return 1.;
        }
        let span = paced(SURFACE).as_secs_f32();
        let progress = match Instant::now().checked_duration_since(start) {
            Some(elapsed) if span > 0. => (elapsed.as_secs_f32() / span).min(1.),
            Some(_) => 1.,
            None => 0.,
        };
        if progress < 1. {
            window.request_animation_frame();
        }
        ease_out_cubic(progress)
    }

    /// Wraps `row` in its entrance at `level`, as `level` answered it. A row in place carries
    /// no layer at all.
    pub fn surface(row: impl IntoElement, level: f32) -> Div {
        let hidden = 1. - level;
        div()
            .flex_none()
            .when(hidden > 0., |this| {
                this.opacity(level)
                    .layer_translate(point(px(0.), RISE * hidden))
            })
            .map(|this| match BLUR * hidden {
                blur if blur > BLUR_LEAST && effects() => this.blur(blur),
                _ => this,
            })
            .child(row)
    }
}

/// A box whose height springs to the height of what it holds, so a list that gains or loses
/// rows stretches to fit instead of jumping. The content is measured as it prepaints, one frame
/// behind. Keep one per box across frames.
pub struct Unfold {
    height: Cell<Sprung>,
    natural: Rc<Cell<Pixels>>,
}

impl Default for Unfold {
    fn default() -> Self {
        Self {
            height: Cell::new(Sprung::at(0.)),
            natural: Rc::default(),
        }
    }
}

impl Unfold {
    /// Collapses the box at once, so the next content it holds grows in from nothing.
    pub fn reset(&self) {
        self.height.set(Sprung::at(0.));
        self.natural.set(Pixels::ZERO);
    }

    /// Where the height stands, as of the last `wrap`.
    pub fn height(&self) -> Pixels {
        px(self.height.get().position().max(0.))
    }

    /// Holds `content` in a box at the springing height, clipping whatever is still past it.
    /// An `empty` box springs shut whatever it measured before. The content keeps its own
    /// height and must not shrink to the box.
    pub fn wrap(&self, content: impl IntoElement, empty: bool, window: &Window, cx: &App) -> Div {
        let target = match empty {
            true => 0.,
            false => self.natural.get() / px(1.),
        };
        let mut height = self.height.get();
        height.follow(target, GROW, GROW_REST, window, cx);
        self.height.set(height);
        let measured = self.natural.clone();

        div()
            .flex_none()
            .w_full()
            .h(self.height())
            .overflow_hidden()
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                if measured.replace(bounds.size.height) != bounds.size.height {
                                    window.request_animation_frame();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(content),
            )
    }
}

/// The rows under a title that opens and closes them. They stand in their places from the start and
/// come out from the top down through a fade as long as the list itself, so no edge runs over them.
/// The section has to be the last one in its panel, since its rows reach past the height it takes
/// while it moves. Keep one per section across frames.
pub struct Unroll {
    level: Sprung,
    height: Rc<Cell<Pixels>>,
}

impl Unroll {
    pub fn new(open: bool) -> Self {
        Self {
            level: Sprung::at(if open { 1. } else { 0. }),
            height: Rc::default(),
        }
    }

    /// Moves towards `open` and answers whether any of the section shows. Call it once a frame,
    /// before `wrap`.
    pub fn follow(&mut self, open: bool, window: &Window, cx: &App) -> bool {
        let target = if open { 1. } else { 0. };
        let level = self.level.follow(target, UNROLL, FOLD_REST, window, cx);
        level > 0. || !self.level.resting()
    }

    /// How far open the section is, from 0 to 1, for what fades along with it.
    pub fn level(&self) -> f32 {
        self.level.position().clamp(0., 1.)
    }

    /// Draws `content`, the rows of the section, as far open as it is now.
    pub fn wrap(&self, content: impl IntoElement, window: &Window) -> Div {
        let level = self.level();
        let measured = self.height.clone();
        let content = div().relative().flex_none().w_full().child(content).child(
            canvas(
                move |bounds, _, _| measured.set(bounds.size.height),
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );
        if self.level.resting() {
            return content;
        }
        // what lies below the window has no part in the motion
        let height = self.height.get().min(window.viewport_size().height);
        let sheet = div().absolute().top_0().left_0().w_full().child(content);
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(height * level)
            .child(match effects() {
                true => sheet
                    .h(height * 2. * level)
                    .overflow_hidden()
                    .fade_edges(Pixels::ZERO, height),
                false => sheet.opacity(level),
            })
    }
}

/// The rows of a list that come and go one by one. A row that comes unfolds its place and surfaces
/// in it, and one that goes sinks back while its place folds up, so the rows below slide rather
/// than jump. The rows of the first `show` stand in place at once. Keep one per list across frames,
/// and call `show`, `rows` and `fold` in this order on each.
pub struct Folds<T> {
    folds: Vec<Fold<T>>,
    /// Whether `show` ran before, even for a list without rows.
    shown: bool,
}

struct Fold<T> {
    key: SharedString,
    item: T,
    /// Whether the list still holds the row, which otherwise is on its way out.
    held: bool,
    level: Sprung,
    height: Rc<Cell<Pixels>>,
}

impl<T> Default for Folds<T> {
    fn default() -> Self {
        Self {
            folds: Vec::new(),
            shown: false,
        }
    }
}

impl<T: Clone> Folds<T> {
    /// Takes in what the list holds now, by a key that stays the same for the same row. A row that
    /// is gone keeps its last item and stays below the row it stood under.
    pub fn show(&mut self, items: impl IntoIterator<Item = (SharedString, T)>) {
        let mut old = std::mem::take(&mut self.folds);
        for (key, item) in items {
            let known = old.iter().position(|fold| fold.key == key);
            self.folds.push(match known {
                Some(at) => Fold {
                    item,
                    held: true,
                    level: old[at].level,
                    height: old[at].height.clone(),
                    key,
                },
                None => Fold {
                    key,
                    item,
                    held: true,
                    level: Sprung::at(if self.shown { 0. } else { 1. }),
                    height: Rc::default(),
                },
            });
        }
        let mut above: Option<SharedString> = None;
        for fold in old.drain(..) {
            let key = fold.key.clone();
            let place = |key: &SharedString| self.folds.iter().position(|fold| fold.key == *key);
            if place(&key).is_none() {
                let at = above.as_ref().and_then(place).map_or(0, |at| at + 1);
                self.folds.insert(
                    at,
                    Fold {
                        held: false,
                        ..fold
                    },
                );
            }
            above = Some(key);
        }
        self.shown = true;
    }

    /// The rows to draw from the top down, and whether the list still holds each.
    pub fn rows(&self) -> Vec<(T, bool)> {
        let rows = self.folds.iter();
        rows.map(|fold| (fold.item.clone(), fold.held)).collect()
    }

    /// Puts the elements drawn for `rows` in their places and lets go of those that folded up. A row
    /// on its way out takes no clicks.
    pub fn fold(
        &mut self,
        elements: impl IntoIterator<Item = AnyElement>,
        window: &Window,
        cx: &App,
    ) -> Vec<AnyElement> {
        let mut drawn = Vec::with_capacity(self.folds.len());
        let mut elements = elements.into_iter();
        self.folds.retain_mut(|fold| {
            let Some(element) = elements.next() else {
                return true;
            };
            let target = if fold.held { 1. } else { 0. };
            let level = (fold.level).follow(target, GROW, FOLD_REST, window, cx);
            let resting = fold.level.resting();
            if resting && !fold.held {
                return false;
            }
            let measured = fold.height.clone();
            let row = div()
                .relative()
                .flex_none()
                .w_full()
                .child(element)
                .child(
                    canvas(
                        move |bounds, _, _| measured.set(bounds.size.height),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .when(!fold.held, |this| {
                    this.child(div().absolute().inset_0().occlude())
                });
            drawn.push(match resting {
                true => row.into_any_element(),
                false => div()
                    .flex_none()
                    .w_full()
                    .h((fold.height.get() * level).max(Pixels::ZERO))
                    .overflow_hidden()
                    .child(Cascade::surface(row, level.clamp(0., 1.)))
                    .into_any_element(),
            });
            true
        });
        drawn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_that_goes_stays_under_the_one_it_stood_under() {
        let mut folds = Folds::default();
        let mut show = |keys: &[&'static str]| {
            folds.show(keys.iter().map(|key| ((*key).into(), *key)));
            folds.rows()
        };
        show(&["ada", "bo", "cy", "dee"]);
        assert_eq!(
            show(&["dee", "ada", "eve"]),
            [
                ("dee", true),
                ("ada", true),
                ("bo", false),
                ("cy", false),
                ("eve", true)
            ]
        );
        assert_eq!(show(&["bo"])[0], ("dee", false));
        assert_eq!(folds.rows().iter().filter(|(_, held)| *held).count(), 1);
    }
}
