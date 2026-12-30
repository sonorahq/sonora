use std::cell::Cell;
use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ContentMask, DecorationRun, ElementId, FontId, GlobalElementId,
    HighlightStyle, Hsla, InspectorElementId, LayerFilter, LayoutId, LineLayout, Pixels,
    ShapedGlyph, ShapedGlyphs, ShapedRun, SharedString, StyledText, TextAlign, TextStyleRefinement,
    WhiteSpace, Window, point, px,
};

/// How long the fade of a line is where at least as much of it is hidden.
const SOFT: Pixels = px(20.);
/// How far above and below its line a letter may reach before it is cut.
const OVERHANG: Pixels = px(8.);
/// How far a letter's ink may reach past the room it takes along the line, in font sizes.
const BEARING: f32 = 0.25;
/// How wide a letter may be where the one after it does not tell, in font sizes.
const LONGEST: f32 = 2.;
/// Keeps an edge on its side of a device pixel once it is logical, since a mask covers every pixel
/// it touches.
const NUDGE: f32 = 0.01;

/// Where the letters painted now are cut, and how much of the line is hidden past each side. A side
/// fades over as much as it hides, up to [`Lane::reach`], so a fade slides out past the end of the
/// line as the line gets room for it. A side that hides nothing is not cut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lane {
    pub bounds: Bounds<Pixels>,
    pub left: Pixels,
    pub right: Pixels,
}

thread_local! {
    /// The lane around the element painting now. Only [`Letters`] know how to fade into its edges.
    static LANE: Cell<Option<Lane>> = const { Cell::new(None) };
}

/// One line of text that never wraps and fades out towards the edges of the lane it is painted in.
/// Outside a lane it costs what plain text costs.
///
/// The fade is painted a pixel column at a time from the letters under it, so it takes no layer of
/// its own and a table of titles cut short still draws in one pass.
pub(crate) struct Letters {
    text: SharedString,
    highlights: Rc<[(Range<usize>, HighlightStyle)]>,
    styled: StyledText,
}

/// Answers how much of a line is hidden past the left and the right side of a room this wide.
type Hidden = Box<dyn Fn(Pixels) -> (Pixels, Pixels)>;

/// Paints its child inside a lane as wide as itself.
pub(crate) struct Laned {
    child: AnyElement,
    hidden: Hidden,
    layered: bool,
    painted: Option<Rc<Cell<bool>>>,
}

impl Lane {
    /// What shows of the lane. Letters are cut at the sides that fade only, since some of them
    /// reach out of their line.
    pub fn mask(&self) -> ContentMask<Pixels> {
        let past = |hidden: Pixels| match hidden > Pixels::ZERO {
            true => Pixels::ZERO,
            false => OVERHANG,
        };
        let (left, right) = (past(self.left), past(self.right));
        ContentMask {
            bounds: Bounds::from_corners(
                point(self.bounds.left() - left, self.bounds.top() - OVERHANG),
                point(self.bounds.right() + right, self.bounds.bottom() + OVERHANG),
            ),
        }
    }

    /// Paints what `f` paints cut at the lane's sides and faded towards them. `layered` fades it
    /// as one picture, for letters that have no colour of their own to fade, such as emoji. So
    /// does a text shadow, which is a picture already.
    pub fn paint<R>(
        self,
        layered: bool,
        window: &mut Window,
        f: impl FnOnce(&mut Window) -> R,
    ) -> R {
        let layered = layered || !window.text_style().shadows.is_empty();
        let mask = self.mask();
        let around = LANE.replace((!layered).then_some(self));
        let result = window.with_content_mask(Some(mask), |window| match layered {
            true => {
                let fade = |hidden: Pixels| {
                    let fade = self.fade(hidden);
                    (fade > Pixels::ZERO).then_some(fade)
                };
                let filter = LayerFilter {
                    fade_left: fade(self.left),
                    fade_right: fade(self.right),
                    ..LayerFilter::default()
                };
                window.with_filter(mask.bounds, filter, Pixels::ZERO, f)
            }
            false => f(window),
        });
        LANE.set(around);
        result
    }

    /// How long a fade gets at the most, which on a short lane is half of it. A large title fades
    /// over as much as it is tall, since `SOFT` is no wider than one of its letters.
    fn reach(&self) -> Pixels {
        SOFT.max(self.bounds.size.height)
            .min(self.bounds.size.width / 2.)
    }

    /// How long the fade of a side that hides this much is.
    fn fade(&self, hidden: Pixels) -> Pixels {
        hidden.min(self.reach()).max(Pixels::ZERO)
    }

    /// How much of a letter shows at the device pixel `x`.
    fn shown(&self, x: f32, scale: f32) -> f32 {
        let from = |edge: Pixels, hidden: Pixels| match f32::from(self.fade(hidden)) * scale {
            fade if fade > 0. => ((x - f32::from(edge) * scale).abs() / fade).min(1.),
            _ => 1.,
        };
        from(self.bounds.left(), self.left) * from(self.bounds.right(), self.right)
    }
}

impl Letters {
    pub fn new(text: SharedString) -> Self {
        Self {
            styled: StyledText::new(text.clone()),
            highlights: Rc::default(),
            text,
        }
    }

    /// Styles byte ranges of the text, as `StyledText::with_highlights` does.
    pub fn highlights(mut self, highlights: Rc<[(Range<usize>, HighlightStyle)]>) -> Self {
        if !highlights.is_empty() {
            self.styled = self.styled.with_highlights(highlights.iter().cloned());
            self.highlights = highlights;
        }
        self
    }

    /// How wide the whole text is, however little room it got. Zero before it is measured.
    pub fn width(&self) -> Pixels {
        self.styled
            .layout()
            .line_layouts()
            .iter()
            .map(|line| line.width())
            .fold(Pixels::ZERO, Pixels::max)
    }

    /// Whether the text holds an emoji, which has no colour that could fade.
    pub fn pictured(&self) -> bool {
        self.styled
            .layout()
            .line_layouts()
            .iter()
            .any(|line| pictured(&line.unwrapped_layout))
    }

    /// The runs of the text in the colours it is painted in, `shown` of the way opaque.
    fn decorations(&self, window: &Window) -> Vec<DecorationRun> {
        let style = window.text_style();
        let run = |len: usize, highlight: Option<HighlightStyle>| {
            let run = match highlight {
                Some(highlight) => style.clone().highlight(highlight).to_run(len),
                None => style.to_run(len),
            };
            DecorationRun {
                len: len as u32,
                color: run.color,
                background_color: run.background_color,
                underline: run.underline,
                strikethrough: run.strikethrough,
            }
        };
        let mut runs = Vec::with_capacity(self.highlights.len() * 2 + 1);
        let mut at = 0;
        for (range, highlight) in self.highlights.iter() {
            if at < range.start {
                runs.push(run(range.start - at, None));
            }
            runs.push(run(range.len(), Some(*highlight)));
            at = range.end;
        }
        if at < self.text.len() {
            runs.push(run(self.text.len() - at, None));
        }
        runs
    }

    /// Paints the text whole where the lane shows it whole, and a column of pixels at a time where
    /// it fades.
    fn paint_in(&mut self, lane: Lane, window: &mut Window, cx: &mut App) {
        let scale = window.scale_factor();
        let device = |x: Pixels| f32::from(x) * scale;
        let start = self.styled.layout().bounds().left();
        let bearing = window.text_style().font_size.to_pixels(window.rem_size()) * BEARING;
        let (from, to) = (
            device(start - bearing),
            device(start + self.width() + bearing),
        );
        let (near, far) = (device(lane.bounds.left()), device(lane.bounds.right()));
        let (cut_left, cut_right) = (lane.left > Pixels::ZERO, lane.right > Pixels::ZERO);
        if (cut_left && to <= near) || (cut_right && from >= far) {
            return;
        }
        let left = match cut_left {
            true => (near + device(lane.fade(lane.left))).round(),
            false => device(lane.mask().bounds.left()),
        };
        let right = match cut_right {
            true => (far - device(lane.fade(lane.right))).round(),
            false => device(lane.mask().bounds.right()),
        };
        let whole = (!cut_left || from >= left) && (!cut_right || to <= right);
        if whole {
            self.paint_whole(window, cx);
            return;
        }
        window.paint_layer(|window| {
            if from < right && to > left && left < right {
                let mask = columns(left, right, lane, scale);
                window.with_content_mask(Some(mask), |window| self.paint_whole(window, cx));
            }
            self.paint_soft(lane, near.max(from)..left.min(to), window, cx);
            self.paint_soft(lane, right.max(from)..far.min(to), window, cx);
        });
    }

    fn paint_whole(&mut self, window: &mut Window, cx: &mut App) {
        let bounds = self.styled.layout().bounds();
        self.styled
            .paint(None, None, bounds, &mut (), &mut (), window, cx);
    }

    /// Paints the letters under `span`, in device pixels, a column at a time, each as faint as the
    /// lane has it there. A column is a device pixel wide, or a logical one on a dense screen.
    fn paint_soft(&self, lane: Lane, span: Range<f32>, window: &mut Window, cx: &mut App) {
        if span.start >= span.end {
            return;
        }
        let scale = window.scale_factor();
        let step = scale.floor().max(1.);
        let layout = self.styled.layout();
        let (origin, line_height) = (layout.bounds().origin, layout.line_height());
        let Some(line) = layout.line_layouts().into_iter().next() else {
            return;
        };
        let line = &line.unwrapped_layout;
        let start = f32::from(origin.x) * scale;
        let letters = reaches(line, start, scale, &span);
        let whole = self.decorations(window);
        let mut runs = whole.clone();
        let mut under = LineLayout {
            font_size: line.font_size,
            width: line.width,
            ascent: line.ascent,
            descent: line.descent,
            runs: Vec::new(),
            len: line.len,
        };
        let mut painted = 0..0;
        let mut left = Pixels::ZERO;
        let mut at = span.start.round();
        while at < span.end {
            let first = letters.iter().position(|letter| letter.ends > at);
            let first = first.unwrap_or(letters.len());
            let past = letters[first..].partition_point(|letter| letter.starts < at + step);
            if painted != (first..first + past) {
                painted = first..first + past;
                let letters = &letters[painted.clone()];
                // gpui packs the letters of a right-to-left line against its left edge, so the
                // line starts where the first of these letters does.
                left = letters
                    .iter()
                    .map(|letter| letter.glyph.position.x)
                    .fold(line.width, Pixels::min);
                under.width = line.width - left;
                under.runs = shaped(letters, left);
            }
            let shown = lane.shown(at + step / 2., scale);
            for (run, whole) in runs.iter_mut().zip(&whole) {
                run.color = whole.color.opacity(shown);
                run.background_color = whole.background_color.map(|color| color.opacity(shown));
                if let Some(line) = run.underline.as_mut() {
                    line.color = Some(whole.underlined().opacity(shown));
                }
                if let Some(line) = run.strikethrough.as_mut() {
                    line.color = Some(whole.struck().opacity(shown));
                }
            }
            let mask = columns(at, at + step, lane, scale);
            let done = window.with_content_mask(Some(mask), |window| {
                let origin = origin + point(left, Pixels::ZERO);
                let align = TextAlign::Left;
                under.paint_background(origin, line_height, align, None, &runs, window, cx)?;
                under.paint(origin, line_height, align, None, &runs, window, cx)
            });
            if let Err(error) = done {
                log::error!("text: cannot paint a fading line: {error:#}");
                return;
            }
            at += step;
        }
    }
}

impl Laned {
    /// `hidden` answers what each side of a room hides, see [`Lane`], and `layered` is as
    /// [`Lane::paint`] takes it.
    pub fn new(
        child: impl IntoElement,
        layered: bool,
        hidden: impl Fn(Pixels) -> (Pixels, Pixels) + 'static,
    ) -> Self {
        Self {
            child: child.into_any_element(),
            hidden: Box::new(hidden),
            layered,
            painted: None,
        }
    }

    /// Sets `painted` whenever the child is painted, which it is not inside anything invisible.
    pub fn tells(mut self, painted: Rc<Cell<bool>>) -> Self {
        self.painted = Some(painted);
        self
    }

    fn lane(&self, bounds: Bounds<Pixels>) -> Lane {
        let (left, right) = (self.hidden)(bounds.size.width);
        Lane {
            bounds,
            left,
            right,
        }
    }
}

impl Element for Letters {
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
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let line = TextStyleRefinement {
            white_space: Some(WhiteSpace::Nowrap),
            ..TextStyleRefinement::default()
        };
        window.with_text_style(Some(line), |window| {
            self.styled.request_layout(None, inspector_id, window, cx)
        })
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.styled
            .prepaint(None, inspector_id, bounds, state, window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _state: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        match LANE.get() {
            Some(lane) => self.paint_in(lane, window, cx),
            None => self.paint_whole(window, cx),
        }
    }
}

impl Element for Laned {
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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // The mask cuts the hitboxes too, so a link past the lane's end takes no click.
        let mask = self.lane(bounds).mask();
        window.with_content_mask(Some(mask), |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _state: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(painted) = &self.painted {
            painted.set(true);
        }
        let lane = self.lane(bounds);
        lane.paint(self.layered, window, |window| self.child.paint(window, cx));
    }
}

/// The colours of the lines drawn along a run, which take the letters' where they have none.
trait Lined {
    fn underlined(&self) -> Hsla;
    fn struck(&self) -> Hsla;
}

impl Lined for DecorationRun {
    fn underlined(&self) -> Hsla {
        self.underline
            .and_then(|line| line.color)
            .unwrap_or(self.color)
    }

    fn struck(&self) -> Hsla {
        self.strikethrough
            .and_then(|line| line.color)
            .unwrap_or(self.color)
    }
}

/// Whether a shaped line holds an emoji, which has no colour that could fade.
pub(crate) fn pictured(line: &LineLayout) -> bool {
    line.runs
        .iter()
        .any(|run| run.glyphs.iter().any(|glyph| glyph.is_emoji))
}

/// The columns of the lane from `left` to `right`, both whole device pixels.
fn columns(left: f32, right: f32, lane: Lane, scale: f32) -> ContentMask<Pixels> {
    let mask = lane.mask().bounds;
    ContentMask {
        bounds: Bounds::from_corners(
            point(px((left + NUDGE) / scale), mask.top()),
            point(px((right - NUDGE) / scale), mask.bottom()),
        ),
    }
}

/// A letter of a line and the device pixels its ink may reach.
struct Letter {
    starts: f32,
    ends: f32,
    font: FontId,
    glyph: ShapedGlyph,
}

/// The letters of `line`, which is painted from the device pixel `start` on, that may reach into
/// `span`, from left to right.
fn reaches(line: &LineLayout, start: f32, scale: f32, span: &Range<f32>) -> Vec<Letter> {
    let size = f32::from(line.font_size) * scale;
    let glyphs = || {
        line.runs
            .iter()
            .flat_map(|run| run.glyphs.iter().map(|glyph| (run.font_id, glyph)))
    };
    let next = glyphs().skip(1).map(|(_, glyph)| Some(glyph.position.x));
    let mut letters: Vec<_> = glyphs()
        .zip(next.chain([None]))
        .filter_map(|((font, glyph), next)| {
            let x = start + f32::from(glyph.position.x) * scale;
            // Shapers mostly hand glyphs over from left to right, so one is as wide as the way to
            // the next. Where they do not, the letter gets the most it could take.
            let width = next
                .map(|next| f32::from(next - glyph.position.x) * scale)
                .filter(|width| *width > 0.)
                .unwrap_or(size * LONGEST);
            let (starts, ends) = (x - size * BEARING, x + width + size * BEARING);
            (starts < span.end && ends > span.start).then(|| Letter {
                starts,
                ends,
                font,
                glyph: glyph.clone(),
            })
        })
        .collect();
    letters.sort_by(|a, b| a.starts.total_cmp(&b.starts));
    letters
}

/// The shaped runs that hold `letters`, placed from `left` on.
fn shaped(letters: &[Letter], left: Pixels) -> Vec<ShapedRun> {
    let placed = |letter: &Letter| {
        let mut glyph = letter.glyph.clone();
        glyph.position.x -= left;
        glyph
    };
    letters
        .chunk_by(|a, b| a.font == b.font)
        .map(|run| ShapedRun {
            font_id: run[0].font,
            glyphs: ShapedGlyphs::from_vec(run.iter().map(placed).collect()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line of letters ten pixels wide each, read from right to left as Arabic is.
    fn line(count: usize) -> LineLayout {
        let glyphs = (0..count)
            .map(|at| ShapedGlyph {
                id: gpui::GlyphId(at as u32),
                position: point(px(at as f32 * 10.), Pixels::ZERO),
                index: count - 1 - at,
                is_emoji: false,
            })
            .collect();
        LineLayout {
            font_size: px(10.),
            width: px(count as f32 * 10.),
            runs: vec![ShapedRun {
                font_id: FontId(0),
                glyphs: ShapedGlyphs::from_vec(glyphs),
            }],
            len: count,
            ..LineLayout::default()
        }
    }

    /// gpui packs a line that reads from right to left against its left edge, so the letters under
    /// a fade once moved to the beginning of the line and out of the fade.
    #[test]
    fn letters_under_a_fade_are_placed_from_the_first_of_them() {
        let letters = reaches(&line(20), 100., 1., &(150. ..165.));
        let at: Vec<_> = letters.iter().map(|letter| letter.glyph.id.0).collect();
        assert_eq!(at, [4, 5, 6]);
        let runs = shaped(&letters, letters[0].glyph.position.x);
        let placed: Vec<_> = runs[0]
            .glyphs
            .iter()
            .map(|glyph| glyph.position.x)
            .collect();
        assert_eq!(placed, [px(0.), px(10.), px(20.)]);
    }

    #[test]
    fn a_line_shows_whole_between_its_fades_and_not_at_all_at_its_end() {
        let lane = Lane {
            bounds: Bounds::new(point(px(10.), px(0.)), gpui::size(px(200.), px(20.))),
            left: px(0.),
            right: px(50.),
        };
        for scale in [1., 1.25] {
            assert_eq!(lane.shown(10. * scale, scale), 1.);
            assert_eq!(lane.shown(190. * scale, scale), 1.);
            assert!((lane.shown(200. * scale, scale) - 0.5).abs() < 0.001);
            assert_eq!(lane.shown(210. * scale, scale), 0.);
        }
    }

    /// The fade once kept its whole length until the line fit, and vanished in one frame.
    #[test]
    fn a_fade_is_no_longer_than_what_its_side_hides() {
        let lane = |hidden: f32| Lane {
            bounds: Bounds::new(point(px(0.), px(0.)), gpui::size(px(200.), px(20.))),
            left: px(0.),
            right: px(hidden),
        };
        assert_eq!(lane(4.).shown(196., 1.), 1.);
        assert_eq!(lane(4.).shown(198., 1.), 0.5);
        assert_eq!(lane(4.).shown(200., 1.), 0.);
        assert_eq!(lane(0.).shown(200., 1.), 1.);
    }
}
