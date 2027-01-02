//! The letters of a karaoke row that rise, glow and swell one by one, painted where the row
//! places them rather than laid out as elements of their own.

use std::panic::Location;

use gpui::prelude::*;

use gpui::{
    App, Bounds, ContentMask, ElementId, GlobalElementId, Hsla, InspectorElementId, LayerFilter,
    LayoutId, Pixels, Position, SharedString, Style, TextRun, TextStyle, Window, WrappedLine,
    point, px, relative, size,
};

/// How far apart the fronts of two crossed letters may be and still share one fade. Letters of one
/// row reach the same front through different sums, which can differ in their last bits.
const FRONT_SLACK: Pixels = px(0.001);

/// One letter of a karaoke row as it stands at the current position, everything it draws from.
#[derive(Clone, PartialEq)]
pub(super) struct LetterLook {
    pub(super) text: SharedString,
    /// Where the letter starts along the row, from the edge the row is read from.
    pub(super) near: Pixels,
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

/// The letters of one word or row of a karaoke verse, placed against the edges of the box around
/// it. All glows are drawn first, then the letters, then the sweep, so that neighbouring glows
/// and letters swept up to the same front each share one layer.
pub(super) struct Lettering {
    looks: Vec<LetterLook>,
    bleed: Pixels,
    rtl: bool,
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

/// A letter shaped at the size it is drawn at.
struct Shaped {
    line: WrappedLine,
    /// The box layout would give its text.
    bounds: Bounds<Pixels>,
}

/// Paints letters in the text style of the row around them.
struct Pen {
    style: TextStyle,
    size: Pixels,
    line_height: Pixels,
}

impl LetterLook {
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

    /// The part of the letter's box in `row` that the sweep has covered once it is `reached` into
    /// the letter.
    fn reached(
        &self,
        reached: Pixels,
        row: Bounds<Pixels>,
        bleed: Pixels,
        rtl: bool,
        window: &Window,
    ) -> Bounds<Pixels> {
        let (start, end) = (self.near - bleed * self.drawn, self.near + reached);
        let (left, right) = match rtl {
            true => (row.right() - end, row.right() - start),
            false => (row.left() + start, row.left() + end),
        };
        let edge = |at: Pixels| match self.rest {
            true => window.pixel_snap(at),
            false => at,
        };
        Bounds::from_corners(
            point(left, edge(row.top() - bleed - self.lift)),
            point(right, edge(row.bottom() + bleed)),
        )
    }

    /// Paints what `paint` draws of the letter, hinted on the pixel grid while it rests.
    fn on_grid(&self, window: &mut Window, paint: impl FnOnce(&mut Window)) {
        match self.rest {
            true => window.with_pixel_snapping(true, paint),
            false => paint(window),
        }
    }
}

impl Pen {
    fn new(window: &Window) -> Self {
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let line_height = style.line_height.to_pixels(size.into(), window.rem_size());
        Self {
            style,
            size,
            line_height: window.pixel_snap(line_height),
        }
    }

    /// Shapes the letter `look` where it stands in `row`. Answers `None` for one that cannot be
    /// shaped.
    fn shape(
        &self,
        look: &LetterLook,
        row: Bounds<Pixels>,
        rtl: bool,
        window: &Window,
    ) -> Option<Shaped> {
        let line = self.line(look, self.style.color, window)?;
        let scale = window.scale_factor();
        let width = px((line.width().as_f32() * scale).ceil() / scale);
        let left = match rtl {
            true => row.right() - look.near - width,
            false => row.left() + look.near,
        };
        let top = row.top() - look.lift;
        let top = match look.rest {
            true => window.pixel_snap(top),
            false => top,
        };
        Some(Shaped {
            line,
            bounds: Bounds::new(point(left, top), size(width, self.line_height)),
        })
    }

    /// The text of the letter `look` in `color`. Answers `None` for one that cannot be shaped.
    fn line(&self, look: &LetterLook, color: Hsla, window: &Window) -> Option<WrappedLine> {
        let run = TextRun {
            color,
            ..self.style.to_run(look.text.len())
        };
        window
            .text_system()
            .shape_text(
                look.text.clone(),
                look.size.unwrap_or(self.size),
                &[run],
                None,
                None,
            )
            .inspect_err(|error| log::error!("lyrics: cannot shape a letter: {error:#}"))
            .ok()?
            .into_iter()
            .next()
    }

    /// Draws a letter in the colour it was shaped in.
    fn draw(&self, letter: &Shaped, window: &mut Window, cx: &mut App) {
        let Shaped { line, bounds } = letter;
        let align = self.style.text_align;
        line.paint(
            bounds.origin,
            self.line_height,
            align,
            Some(*bounds),
            window,
            cx,
        )
        .inspect_err(|error| log::error!("lyrics: cannot paint a letter: {error:#}"))
        .ok();
    }

    /// Draws the sung self of the letter `look` in its lit colour. A tint would leave out an emoji,
    /// so a letter with one is shaped again in that colour.
    fn sing(&self, look: &LetterLook, letter: &Shaped, window: &mut Window, cx: &mut App) {
        let mut runs = letter.line.unwrapped_layout.runs.iter();
        if !runs.any(|run| run.glyphs.iter().any(|glyph| glyph.is_emoji)) {
            return self.tint(letter, look.lit, window, cx);
        }
        if let Some(line) = self.line(look, look.lit, window) {
            let bounds = letter.bounds;
            self.draw(&Shaped { line, bounds }, window, cx);
        }
    }

    /// Draws a letter in `tint`, which leaves an emoji out.
    fn tint(&self, letter: &Shaped, tint: Hsla, window: &mut Window, cx: &mut App) {
        let Shaped { line, bounds } = letter;
        let align = self.style.text_align;
        line.paint_tinted(
            bounds.origin,
            self.line_height,
            align,
            Some(*bounds),
            tint,
            window,
            cx,
        )
        .inspect_err(|error| log::error!("lyrics: cannot paint a letter: {error:#}"))
        .ok();
    }
}

impl Lettering {
    /// The letters `looks`, placed from the right edge of the row when `rtl`.
    pub(super) fn new(looks: Vec<LetterLook>, bleed: Pixels, rtl: bool) -> Self {
        Self {
            looks,
            bleed,
            rtl,
            part: Part::Whole,
        }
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

    /// Paints the sung selves of the letters `group` up to the front they share, `front` along
    /// `row`, in one layer that fades out over `soft`.
    fn paint_shared_sweep(
        &self,
        (front, soft): (Pixels, Pixels),
        group: &[(&LetterLook, &Shaped)],
        row: Bounds<Pixels>,
        pen: &Pen,
        window: &mut Window,
        cx: &mut App,
    ) {
        // The layer reaches past the row on every side as far as any letter in it does.
        let around = group
            .iter()
            .map(|(look, _)| (self.bleed + look.lift).max(self.bleed * look.drawn - look.near))
            .fold(self.bleed, Pixels::max);
        let layer = Bounds::from_corners(
            row.origin - point(around, around),
            point(row.left() + front, row.bottom() + around),
        );
        window.with_filter(layer, faded(px(0.), soft), px(0.), |window| {
            for (look, letter) in group {
                self.paint_swept(look, letter, row, pen, window, cx);
            }
        });
    }

    /// Paints the sung self of the letter `look`, cut off where the sweep has reached.
    fn paint_swept(
        &self,
        look: &LetterLook,
        letter: &Shaped,
        row: Bounds<Pixels>,
        pen: &Pen,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some((reached, _)) = look.sweep else {
            return;
        };
        let bounds = look.reached(reached, row, self.bleed, self.rtl, window);
        look.on_grid(window, |window| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                pen.sing(look, letter, window, cx);
            });
        });
    }
}

impl Element for Lettering {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        style.inset.left = px(0.).into();
        style.inset.top = px(0.).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        row: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let (bleed, rtl) = (self.bleed, self.rtl);
        // A right-to-left row draws from its right edge, where the sweeps of its letters do not
        // end at a common front, so its letters keep a fade each.
        let shared = !rtl;
        let pen = Pen::new(window);
        let letters: Vec<(&LetterLook, Shaped)> = self
            .looks
            .iter()
            .filter_map(|look| Some((look, pen.shape(look, row, rtl, window)?)))
            .collect();

        if self.part != Part::Sweep {
            for (look, letter) in &letters {
                let Some((color, blur)) = look.halo else {
                    continue;
                };
                let filter = LayerFilter {
                    blur: (blur > px(0.)).then_some(blur),
                    ..LayerFilter::default()
                };
                look.on_grid(window, |window| {
                    window.with_filter(letter.bounds, filter, px(0.), |window| {
                        pen.tint(letter, color, window, cx);
                    });
                });
            }
            for (look, letter) in &letters {
                look.on_grid(window, |window| pen.draw(letter, window, cx));
                // A sung letter lies over its unsung self, as the sweep does while it crosses
                // it, so it keeps its colour when the sweep moves on.
                if look.full {
                    look.on_grid(window, |window| pen.sing(look, letter, window, cx));
                }
                if let Some((reached, soft)) = look.sweep.filter(|_| !shared) {
                    let layer = look.reached(reached, row, bleed, rtl, window);
                    window.with_filter(layer, faded(soft, px(0.)), px(0.), |window| {
                        self.paint_swept(look, letter, row, &pen, window, cx);
                    });
                }
            }
        }

        if shared && self.part != Part::Letters {
            let swept: Vec<(&LetterLook, &Shaped)> = letters
                .iter()
                .filter(|(look, _)| look.swept_now())
                .map(|(look, letter)| (*look, letter))
                .collect();
            let together = |left: &(&LetterLook, _), right: &(&LetterLook, _)| {
                let ends = left.0.front().zip(right.0.front());
                ends.is_some_and(|((left, soft), (right, edge))| {
                    (left - right).abs() < FRONT_SLACK && soft == edge
                })
            };
            for group in swept.chunk_by(together) {
                if let Some(front) = group[0].0.front() {
                    self.paint_shared_sweep(front, group, row, &pen, window, cx);
                }
            }
        }
    }
}

/// A layer that fades out over `left` and `right` towards its sides.
fn faded(left: Pixels, right: Pixels) -> LayerFilter {
    LayerFilter {
        fade_left: Some(left),
        fade_right: Some(right),
        ..LayerFilter::default()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{
        Context, StyledText, TestAppContext, TextLayout, VisualTestContext, canvas, div,
        transparent_black,
    };

    use super::*;

    /// A letter laid out as an element, with where a [`Pen`] puts the same letter.
    struct Pair {
        look: LetterLook,
        laid: TextLayout,
        shaped: Rc<Cell<Bounds<Pixels>>>,
    }

    impl Render for Pair {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let text = StyledText::new(self.look.text.clone());
            self.laid = text.layout().clone();
            let (look, shaped) = (self.look.clone(), self.shaped.clone());
            let letter = div()
                .absolute()
                .left(look.near)
                .top(-look.lift)
                .when_some(look.size, |this, size| this.text_size(size))
                .child(text);
            let pen = canvas(
                |_, _, _| {},
                move |row, _, window, _| {
                    let letter = Pen::new(window).shape(&look, row, false, window);
                    shaped.set(letter.expect("the letter can be shaped").bounds);
                },
            );
            div().size_full().p(px(7.3)).text_size(px(23.)).child(
                div()
                    .relative()
                    .size_full()
                    .pixel_snap(false)
                    .line_height(px(31.7))
                    .child(letter)
                    .child(pen.absolute().inset_0()),
            )
        }
    }

    /// A row draws a letter through layout until it moves and through a pen from then on, so it
    /// would jump if the two disagreed.
    #[gpui::test]
    fn a_letter_is_painted_where_layout_would_put_it(cx: &mut TestAppContext) {
        for (scale, size) in [(1., None), (1.25, None), (1.5, Some(px(24.4))), (2., None)] {
            let look = LetterLook {
                text: "sung".into(),
                near: px(11.37),
                drawn: 1.,
                size,
                lift: px(1.6),
                rest: false,
                halo: None,
                lit: transparent_black(),
                full: false,
                sweep: None,
            };
            let window = cx.open_window(gpui::size(px(300.), px(100.)), |_, _| Pair {
                look,
                laid: TextLayout::default(),
                shaped: Rc::default(),
            });
            VisualTestContext::from_window(window.into(), cx).simulate_scale_factor_change(scale);
            cx.run_until_parked();
            let pair = window.root(cx).expect("the window has a root");
            let (laid, shaped) =
                pair.read_with(cx, |pair, _| (pair.laid.bounds(), pair.shaped.get()));
            // the two add up in another order, so their last bits may differ
            let apart = [
                laid.left() - shaped.left(),
                laid.top() - shaped.top(),
                laid.right() - shaped.right(),
                laid.bottom() - shaped.bottom(),
            ];
            assert!(
                apart.iter().all(|gap| gap.abs() < px(0.001)),
                "{laid:?} against {shaped:?} at a scale of {scale}, drawn at {size:?}"
            );
        }
    }
}
