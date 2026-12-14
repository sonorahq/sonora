//! The letters of a karaoke row that rise, glow and swell one by one, and the cached views that
//! draw them a word at a time, so a frame of the sweep builds only the words whose letters moved.

use std::collections::HashMap;
use std::time::Duration;

use gpui::prelude::*;

use gpui::{
    AnyElement, App, Div, Entity, Hsla, Pixels, SharedString, StyleRefinement, Window, div, px,
};

/// How far apart the fronts of two crossed letters may be and still share one fade. Letters of one
/// row reach the same front through different sums, which can differ in their last bits.
const FRONT_SLACK: Pixels = px(0.001);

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

/// Shared appearance settings for a word or sweep view on a karaoke row.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct WordStyle {
    /// How far each letter's box reaches past the letter on every side.
    pub(super) bleed: Pixels,
    /// Whether the row reads right to left, placing letters from its right edge.
    pub(super) rtl: bool,
    /// Unsung base colour drawn inside one shared `layer_opacity` layer when connecting glyphs
    /// would double-blend at per-glyph alpha (`None` inherits the row colour).
    pub(super) base: Option<Hsla>,
    /// Whether the word's script connects neighbouring glyphs across boundaries.
    pub(super) joined: bool,
}

/// Everything a word of a karaoke row draws, compared by the sheet each frame to tell a word that
/// stands still from one that has to be built again.
#[derive(Clone, PartialEq)]
struct WordLook {
    letters: Vec<LetterLook>,
    style: WordStyle,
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

impl LetterLook {
    /// The letter's box, `bleed` larger than the letter on every side, placed along the row from
    /// its left edge or, when `rtl`, from its right edge, with nothing in it yet.
    fn frame(&self, bleed: Pixels, rtl: bool) -> Div {
        let letter = self
            .grid(self.place(div().absolute().top(-bleed).bottom(-bleed), self.near, rtl))
            .w(self.span)
            .when_some(self.size, |this, size| this.text_size(size));
        match self.lift > px(0.) {
            true => letter.top(-bleed - self.lift),
            false => letter,
        }
    }

    /// The letter's glyph, placed inside its box.
    fn glyph(&self, bleed: Pixels, rtl: bool) -> Div {
        self.grid(self.place(div().absolute().top(bleed), bleed * self.drawn, rtl))
            .whitespace_nowrap()
            .child(self.text.clone())
    }

    /// The tinted glow glyph for a glowing letter, collected into a single shared blur layer
    /// per word or row rather than using per-letter `TextShadow` (whose transparent foreground
    /// glyphs break sibling layer merging in GPUI).
    fn halo_glyph(&self, bleed: Pixels, rtl: bool) -> Option<(Pixels, Div)> {
        let (color, blur) = self.halo?;
        Some((
            blur,
            self.frame(bleed, rtl)
                .child(self.glyph(bleed, rtl).text_color(color)),
        ))
    }

    /// The letter itself, with its sung self laid over it once the sweep has crossed it all. The
    /// part of its sung self the sweep has reached while it crosses comes with it when `swept`,
    /// faded by a layer of its own, and is left to [`Self::swept`] otherwise.
    fn body(&self, bleed: Pixels, rtl: bool, swept: bool) -> Div {
        let sweep = self.sweep.filter(|_| swept).map(|(reached, soft)| {
            self.reached(reached, bleed, self.lit, rtl)
                .map(|this| match rtl {
                    true => this.fade_sides(soft, px(0.)),
                    false => this.fade_sides(px(0.), soft),
                })
        });
        self.frame(bleed, rtl)
            .child(self.glyph(bleed, rtl))
            // A sung letter lies over its unsung self, as the sweep does while it crosses it, so
            // it keeps its colour when the sweep moves on.
            .when(self.full, |this| {
                this.child(self.glyph(bleed, rtl).text_color(self.lit))
            })
            .children(sweep)
    }

    /// The part of the letter's sung self the sweep has reached while it crosses, in the letter's
    /// box, left for the fade the sweeps ending at the same front share.
    fn swept(&self, bleed: Pixels, color: Hsla, rtl: bool) -> Option<Div> {
        let (reached, _) = self.sweep?;
        Some(
            self.frame(bleed, rtl)
                .child(self.reached(reached, bleed, color, rtl)),
        )
    }

    /// The letter's sung self cut off `reached` into its box.
    fn reached(&self, reached: Pixels, bleed: Pixels, color: Hsla, rtl: bool) -> Div {
        self.grid(self.place(div().absolute().top_0().bottom_0(), px(0.), rtl))
            .w(reached)
            .overflow_hidden()
            .text_color(color)
            .child(self.glyph(bleed, rtl))
    }

    /// Whether the sweep is crossing the letter.
    pub(super) fn swept_now(&self) -> bool {
        self.sweep.is_some()
    }

    /// Where the sweep crossing the letter ends along the row, from the edge the row is read
    /// from, and how soft its edge is.
    fn front(&self) -> Option<(Pixels, Pixels)> {
        self.sweep
            .map(|(reached, soft)| (self.near + reached, soft))
    }

    /// Places `this` `near` along the row from its left edge or, when `rtl`, from its right edge.
    fn place(&self, this: Div, near: Pixels, rtl: bool) -> Div {
        match rtl {
            true => this.right(near),
            false => this.left(near),
        }
    }

    /// Keeps every box inside a resting letter at its fraction across, since a rounded one would
    /// shift the letter.
    fn grid(&self, this: Div) -> Div {
        match self.rest {
            true => this.pixel_snap(true).pixel_snap_x(false),
            false => this,
        }
    }
}

/// The letters of one word or row of a karaoke verse. Every glow is drawn before every letter,
/// so the glows of neighbouring letters, which are all the same tint, share one blurred layer
/// rather than each taking a layer of its own between the letters. The sweep is drawn over all of
/// them, and the letters it crosses that end at the same front share one faded layer, across the
/// words of the row too.
#[derive(IntoElement)]
pub(super) struct Lettering {
    looks: Vec<LetterLook>,
    bleed: Pixels,
    rtl: bool,
    base: Option<Hsla>,
    joined: bool,
    part: Part,
}

/// Which part of its letters a [`Lettering`] draws.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    /// The glows, the letters and the sweep across them.
    Whole,
    /// The glows and the letters, leaving the shared sweep to a lettering of the whole row.
    Letters,
    /// Only the shared sweep, over the letters the words of a row drew.
    Sweep,
}

impl Lettering {
    /// The letters `looks`, each box `bleed` larger than its letter, placed from the right edge
    /// of the row when `rtl`.
    pub(super) fn new(looks: Vec<LetterLook>, bleed: Pixels, rtl: bool) -> Self {
        Self {
            looks,
            bleed,
            rtl,
            base: None,
            joined: false,
            part: Part::Whole,
        }
    }

    /// Draws the unsung base glyphs inside one `layer_opacity` layer with `base` so connected
    /// glyphs draw opaque internally without overlap seams.
    pub(super) fn base(mut self, base: Option<Hsla>) -> Self {
        self.base = base;
        self
    }

    /// Marks the row as using a connected script where translucent lit glyphs also composite via
    /// `layer_opacity`.
    pub(super) fn joined(mut self, joined: bool) -> Self {
        self.joined = joined;
        self
    }

    /// Draws the glows and the letters only, for a word whose row draws the sweep across all of
    /// its words at once.
    pub(super) fn letters_only(mut self) -> Self {
        self.part = Part::Letters;
        self
    }

    /// Draws only the sweep, across the letters every word of the row drew.
    pub(super) fn sweep_only(mut self) -> Self {
        self.part = Part::Sweep;
        self
    }
}

impl RenderOnce for Lettering {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            looks,
            bleed,
            rtl,
            base,
            joined,
            part,
        } = self;
        // A right-to-left row places its letters from its right edge, which a box ending at the
        // front cannot share without moving them, so its letters keep a fade each.
        let shared = !rtl;
        let letters = part != Part::Sweep;
        let mut sweeps: Vec<(Pixels, Pixels, f32, Vec<&LetterLook>)> = Vec::new();
        for look in looks.iter().filter(|_| shared && part != Part::Letters) {
            let Some((front, soft)) = look.front() else {
                continue;
            };
            let alpha = match joined && look.lit.a < 1. {
                true => look.lit.a,
                false => 1.,
            };
            match sweeps.last_mut() {
                Some((at, edge, group_alpha, group))
                    if (*at - front).abs() < FRONT_SLACK
                        && *edge == soft
                        && (*group_alpha - alpha).abs() < 0.005 =>
                {
                    group.push(look)
                }
                _ => sweeps.push((front, soft, alpha, vec![look])),
            }
        }
        let sweeps = sweeps.into_iter().map(|(front, soft, alpha, group)| {
            // The fade reaches past the row on every side by a power of two, so the box inside
            // it, which takes the reach back, starts exactly where the row does and every
            // letter lands where it would without the fade.
            let needed = group
                .iter()
                .map(|look| (bleed + look.lift).max(-look.near))
                .fold(bleed, Pixels::max);
            let reach = px(2f32.powi(needed.as_f32().max(1.).log2().ceil() as i32));
            let color = |look: &LetterLook| match alpha < 1. {
                true => opaque(look.lit),
                false => look.lit,
            };
            div()
                .absolute()
                .left(-reach)
                .top(-reach)
                .bottom(-reach)
                .w(front + reach)
                .fade_sides(px(0.), soft)
                .when(alpha < 1., |this| this.layer_opacity(alpha))
                .child(
                    div()
                        .absolute()
                        .left(reach)
                        .top(reach)
                        .bottom(reach)
                        .right_0()
                        .children(
                            group
                                .iter()
                                .filter_map(|look| look.swept(bleed, color(look), rtl)),
                        ),
                )
        });
        let mut halos: Vec<(Pixels, Vec<&LetterLook>, Vec<Div>)> = Vec::new();
        if letters {
            for look in &looks {
                let Some((blur, glyph)) = look.halo_glyph(bleed, rtl) else {
                    continue;
                };
                match halos.last_mut() {
                    Some((group_blur, group_looks, group)) if *group_blur == blur => {
                        group_looks.push(look);
                        group.push(glyph);
                    }
                    _ => halos.push((blur, vec![look], vec![glyph])),
                }
            }
        }
        let halos = halos.into_iter().map(|(blur, group_looks, group)| {
            padded_layer(&group_looks, bleed, div().blur(blur), div().children(group))
        });

        let isolated = letters && (joined || base.is_some());
        let base_layer = isolated.then(|| {
            let glyphs = looks
                .iter()
                .map(|look| look.frame(bleed, rtl).child(look.glyph(bleed, rtl)));
            match base.filter(|color| color.a < 1.) {
                Some(color) => {
                    let all: Vec<&LetterLook> = looks.iter().collect();
                    padded_layer(
                        &all,
                        bleed,
                        div().layer_opacity(color.a),
                        div().text_color(opaque(color)).children(glyphs),
                    )
                    .into_any_element()
                }
                None => div().children(glyphs).into_any_element(),
            }
        });
        let lit_layers: Vec<AnyElement> = match isolated {
            true => {
                let mut groups: Vec<(f32, Vec<&LetterLook>, Vec<Div>)> = Vec::new();
                for look in looks.iter().filter(|look| look.full) {
                    let alpha = match joined && look.lit.a < 1. {
                        true => look.lit.a,
                        false => 1.,
                    };
                    let glyph = look
                        .frame(bleed, rtl)
                        .child(look.glyph(bleed, rtl).text_color(match alpha < 1. {
                            true => opaque(look.lit),
                            false => look.lit,
                        }));
                    match groups.last_mut() {
                        Some((group_alpha, group_looks, glyphs))
                            if (*group_alpha - alpha).abs() < 0.005 =>
                        {
                            group_looks.push(look);
                            glyphs.push(glyph);
                        }
                        _ => groups.push((alpha, vec![look], vec![glyph])),
                    }
                }
                groups
                    .into_iter()
                    .map(|(alpha, group_looks, glyphs)| match alpha < 1. {
                        true => padded_layer(
                            &group_looks,
                            bleed,
                            div().layer_opacity(alpha),
                            div().children(glyphs),
                        )
                        .into_any_element(),
                        false => div().children(glyphs).into_any_element(),
                    })
                    .collect()
            }
            false => Vec::new(),
        };
        let unshared_sweeps: Vec<Div> = match isolated && !shared {
            true => looks
                .iter()
                .filter_map(|look| {
                    let (reached, soft) = look.sweep?;
                    let alpha = match joined && look.lit.a < 1. {
                        true => look.lit.a,
                        false => 1.,
                    };
                    let color = match alpha < 1. {
                        true => opaque(look.lit),
                        false => look.lit,
                    };
                    Some(
                        look.frame(bleed, rtl).child(
                            look.reached(reached, bleed, color, rtl)
                                .fade_sides(soft, px(0.))
                                .when(alpha < 1., |this| this.layer_opacity(alpha)),
                        ),
                    )
                })
                .collect(),
            false => Vec::new(),
        };

        div()
            .absolute()
            .inset_0()
            .children(halos)
            .children(base_layer)
            .children(lit_layers)
            .children(unshared_sweeps)
            .when(letters && !isolated, |this| {
                this.children(looks.iter().map(|look| look.body(bleed, rtl, !shared)))
            })
            .children(sweeps)
    }
}

impl WordViews {
    /// Places the word `word` of row `row` of the line starting at `line` with `letters`, as the
    /// view that drew it last frame. The view replays that drawing when nothing about its
    /// letters changed since, and is built again otherwise.
    pub(super) fn place(
        &mut self,
        (verse, line, row, word): (usize, Duration, usize, usize),
        letters: Vec<LetterLook>,
        style: WordStyle,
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
        if !style.rtl {
            for letter in &mut letters {
                letter.sweep = None;
            }
        }
        let look = WordLook { letters, style };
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
        style: WordStyle,
        cx: &mut App,
    ) -> AnyElement {
        let key = SweepKey { verse, line, row };
        let look = WordLook {
            letters: swept,
            style: WordStyle {
                base: None,
                ..style
            },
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

    /// Ends a frame of the sheet, dropping the views of words and sweeps it no longer drew.
    pub(super) fn finish(&mut self) {
        let turn = self.turn;
        self.views.retain(|_, (_, drawn)| *drawn == turn);
        self.sweeps.retain(|_, (_, drawn)| *drawn == turn);
        self.turn += 1;
    }
}

impl Render for KaraokeSweep {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let WordLook { letters, style } = &self.look;
        div().size_full().child(
            Lettering::new(letters.clone(), style.bleed, style.rtl)
                .base(style.base)
                .joined(style.joined)
                .sweep_only(),
        )
    }
}

impl Render for KaraokeWord {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let WordLook { letters, style } = &self.look;
        div().size_full().child(
            Lettering::new(letters.clone(), style.bleed, style.rtl)
                .base(style.base)
                .joined(style.joined)
                .letters_only(),
        )
    }
}

fn opaque(color: Hsla) -> Hsla {
    Hsla { a: 1., ..color }
}

fn padded_layer(looks: &[&LetterLook], bleed: Pixels, wrapper: Div, inner: Div) -> Div {
    let side = looks
        .iter()
        .map(|look| (-look.near).max(bleed))
        .fold(bleed, Pixels::max);
    let top = bleed
        + looks
            .iter()
            .map(|look| look.lift.max(px(0.)))
            .fold(px(0.), Pixels::max);
    wrapper
        .absolute()
        .left(-side)
        .right(-side)
        .top(-top)
        .bottom(-bleed)
        .child(
            inner
                .absolute()
                .left(side)
                .right(side)
                .top(top)
                .bottom(bleed),
        )
}
