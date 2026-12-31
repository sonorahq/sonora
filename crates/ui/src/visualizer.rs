use gpui::prelude::*;
use std::f32::consts::FRAC_PI_2;
use std::ops::Range;

use gpui::{
    App, Background, Bounds, Div, Hsla, IntoElement, PathBuilder, Pixels, Point, RenderOnce,
    ShaderInstance, SharedString, StyleRefinement, Window, canvas, div, point, px, relative,
};
use i18n::t;

use crate::shader::Effect;
use crate::snapped;
use crate::theme::{ActiveTheme as _, legible};

const GAP: f32 = 3.;
const OPACITY: f32 = 0.32;
const CHANNELS: [f32; 2] = [0.62, 1.];
const GLOW: f32 = 10.;
/// How many of the glow's standard deviations its blur carries past the line. The glow is cut to
/// a corner this much wider than the window's, so the blur runs out before the window's curve.
const GLOW_REACH: f32 = 3.;
const GLOW_OPACITY: f32 = 0.9;
/// A share of the band's own height, not of the box: a fixed share of the box leaves the line
/// floating over stubby bars on a quiet track.
const BEDDED: f32 = 0.55;
const RIDE: f32 = 0.4;
const FILL: f32 = 0.22;
const FILL_BASE: f32 = 0.05;
/// How many times smaller across each side the glow is drawn before it is stretched back over the
/// box. Nothing in it is sharper than its blur, so the stretch does not show, and the blur runs on
/// a quarter of the pixels.
const GLOW_SHRINK: f32 = 2.;
/// How many straight edges stand in for a quarter circle when a shape is cut to a rounded corner.
const ARC_STEPS: usize = 12;
/// How many spans of the wave one instance draws, and how many points it takes for them: both ends
/// of each span and two points beyond on either side. The points, the corner and the place of the
/// instance fill the parameters of a shader.
const SPANS: usize = 6;
const POINTS: usize = SPANS + 5;

/// A line drawn along the wave.
pub(crate) struct Stroke {
    pub(crate) effect: Effect,
    /// Half the line's width.
    half: Pixels,
    /// How far past the line its edge still shows.
    edge: Pixels,
}

/// A [`Stroke`] with a header for `wave.wgsl` made from the same figures: half the width and the
/// blur of the line in logical pixels, and whether the body under the line is drawn too.
macro_rules! stroke {
    ($label:literal, half: $half:literal, blur: $blur:literal, filled: $filled:literal) => {
        Stroke {
            effect: Effect::new(
                $label,
                concat!(
                    "const HALF_WIDTH: f32 = ",
                    $half,
                    "; const BLUR: f32 = ",
                    $blur,
                    "; const EDGE: f32 = ",
                    $blur,
                    " * 3.0 + 1.0; const FILLED: bool = ",
                    $filled,
                    ";\n",
                    include_str!("../shaders/wave.wgsl")
                ),
            ),
            half: px($half),
            edge: px($blur * 3.0 + 1.0),
        }
    };
}

/// The wave's line and the body under it. The shader works the blur of the line out itself.
pub(crate) static LINE: Stroke = stroke!("sonora-wave", half: 1.0, blur: 0.7, filled: true);
/// The line of the wave's glow, which its layer blurs.
pub(crate) static GLOW_LINE: Stroke =
    stroke!("sonora-wave-glow", half: 1.2, blur: 0.0, filled: false);

/// How the spectrum is drawn behind the fullscreen artwork.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VisualizerStyle {
    None,
    Bars,
    #[default]
    Wave,
    Both,
}

impl VisualizerStyle {
    pub const ALL: [Self; 4] = [Self::None, Self::Bars, Self::Wave, Self::Both];

    pub fn shown(self) -> bool {
        self != Self::None
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Bars => "bars",
            Self::Wave => "wave",
            Self::Both => "both",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "none" => Self::None,
            "bars" => Self::Bars,
            "both" => Self::Both,
            _ => Self::default(),
        }
    }

    /// The localized name. Resolved at render, never stored.
    pub fn label(self) -> SharedString {
        match self {
            Self::None => t!("settings-visualizer-style-none"),
            Self::Bars => t!("settings-visualizer-style-bars"),
            Self::Wave => t!("settings-visualizer-style-wave"),
            Self::Both => t!("settings-visualizer-style-both"),
        }
    }

    fn bars(self) -> bool {
        matches!(self, Self::Bars | Self::Both)
    }

    fn wave(self) -> bool {
        matches!(self, Self::Wave | Self::Both)
    }
}

/// A frame of the spectrum as the visualizer draws it: one band set per channel.
#[derive(Clone, Debug, Default)]
pub struct Levels {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl Levels {
    /// Both channels folded together, the louder of the two per band. What the bars draw.
    pub fn mixed(&self) -> Vec<f32> {
        let mut bands = self.left.clone();
        bands.resize(bands.len().max(self.right.len()), 0.);
        for (band, right) in bands.iter_mut().zip(&self.right) {
            *band = band.max(*right);
        }
        bands
    }
}

#[derive(IntoElement)]
pub struct Visualizer {
    base: Div,
    levels: Levels,
    max: Pixels,
    style: VisualizerStyle,
    tint: Option<Hsla>,
    behind: Option<Hsla>,
    corner: Option<Pixels>,
    edge: bool,
}

impl Visualizer {
    #[track_caller]
    pub fn new(levels: Levels, max: Pixels) -> Self {
        Self {
            base: div(),
            levels,
            max,
            style: VisualizerStyle::default(),
            tint: None,
            behind: None,
            corner: None,
            edge: false,
        }
    }

    /// Rounds the box's bottom corners, for a visualizer that sits flush with the bottom of a
    /// rounded window. GPUI clips only to rectangles, so every bar and the wave are cut to the
    /// curve before they are painted.
    pub fn corner_radius(mut self, radius: Pixels) -> Self {
        self.corner = Some(radius);
        self
    }

    /// Runs the bars on below the box, for a visualizer standing on the window's bottom edge.
    /// A blur over that edge reads past it, and GPUI carries a quad on past the edge only when it
    /// is taller than the margin it draws there, so short bars would leave the blur dark spots.
    pub fn on_window_edge(mut self) -> Self {
        self.edge = true;
        self
    }

    pub fn style_kind(mut self, style: VisualizerStyle) -> Self {
        self.style = style;
        self
    }

    /// Defaults to the theme's primary; a caller that knows what is actually behind the
    /// visualizer — a cover-derived backdrop, say — passes its own.
    pub fn tint(mut self, tint: Hsla) -> Self {
        self.tint = Some(tint);
        self
    }

    pub fn behind(mut self, behind: Hsla) -> Self {
        self.behind = Some(behind);
        self
    }
}

impl Styled for Visualizer {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Visualizer {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            mut base,
            levels,
            max,
            style,
            tint,
            behind,
            corner,
            edge,
        } = self;
        let corner = corner.filter(|radius| *radius > Pixels::ZERO);
        let theme = *cx.theme();
        let overrides = std::mem::take(base.style());
        let color = legible(
            tint.unwrap_or(theme.primary),
            behind.unwrap_or(theme.background),
        );

        let ride = match style {
            VisualizerStyle::Both => RIDE,
            _ => 0.,
        };
        let bar_color = match style {
            VisualizerStyle::Both => color.opacity(OPACITY * BEDDED),
            _ => color.opacity(OPACITY),
        };

        let mut visualizer = base
            .h(max)
            .relative()
            .when(style.bars(), |this| {
                this.child(bars(levels.clone(), max, bar_color, ride, corner, edge))
            })
            .when(style.wave(), |this| {
                this.child(glow(levels.clone(), color, corner))
                    .child(line(levels, color, corner))
            });

        visualizer.style().refine(&overrides);
        visualizer
    }
}

/// Paints the bars straight from their levels rather than laying out an element each, so the
/// ones that reach a rounded corner can be cut to it. On the window's `edge` a bar runs on `max`
/// past the floor.
fn bars(
    levels: Levels,
    max: Pixels,
    color: Hsla,
    ride: f32,
    corner: Option<Pixels>,
    edge: bool,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let levels = levels.mixed();
            let count = levels.len() as f32;
            let gap = px(GAP);
            let width = (bounds.size.width - gap * (count - 1.)) / count;
            if levels.is_empty() || width <= Pixels::ZERO {
                return;
            }
            let outline = corner.map(|radius| outline(bounds, radius));
            let floor = bounds.origin.y + bounds.size.height;
            let foot = match edge {
                true => floor + max,
                false => floor,
            };

            for (index, level) in levels.into_iter().enumerate() {
                let start = bounds.origin.x + (width + gap) * index as f32;
                let left = snapped(start, window);
                let right = snapped(start + width, window);
                let top = snapped(floor - max * level.clamp(0., 1.) / (1. + ride), window);
                if top >= floor {
                    continue;
                }
                let bar = Bounds::from_corners(point(left, top), point(right, foot));
                let cornered = corner.is_some_and(|radius| {
                    left < bounds.origin.x + radius
                        || right > bounds.origin.x + bounds.size.width - radius
                });
                match (&outline, cornered) {
                    (Some(outline), true) => {
                        let shape = vec![
                            point(left, top),
                            point(right, top),
                            point(right, floor),
                            point(left, floor),
                        ];
                        polygon(&cut(shape, outline), color, window);
                        if foot > floor {
                            let past = Bounds::from_corners(point(left, floor), point(right, foot));
                            window.paint_quad(gpui::fill(past, color));
                        }
                    }
                    _ => window.paint_quad(gpui::fill(bar, color)),
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

/// The blurred half of the wave, painted in a box `GLOW_SHRINK` times smaller across each side and
/// stretched back over the visualizer, so the blur filters a fraction of the pixels.
fn glow(levels: Levels, color: Hsla, corner: Option<Pixels>) -> Div {
    div().absolute().inset_0().child(
        div()
            .absolute()
            .top_0()
            .left_0()
            .w(relative(1. / GLOW_SHRINK))
            .h(relative(1. / GLOW_SHRINK))
            .blur(px(GLOW / GLOW_SHRINK))
            .layer_scale(GLOW_SHRINK)
            .layer_scale_origin(point(0., 0.))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| glow_line(bounds, &levels, color, corner, window),
                )
                .size_full(),
            ),
    )
}

fn line(levels: Levels, color: Hsla, corner: Option<Pixels>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| wave(bounds, &levels, color, corner, window),
    )
    .absolute()
    .inset_0()
}

/// Paints the wave's line and the body under it into `bounds`.
fn wave(
    bounds: Bounds<Pixels>,
    levels: &Levels,
    color: Hsla,
    corner: Option<Pixels>,
    window: &mut Window,
) {
    let floor = bounds.bottom();
    for (bands, weight) in [&levels.left, &levels.right].into_iter().zip(CHANNELS) {
        let Some(crests) = Crests::new(bounds, bands, LINE.half) else {
            return;
        };
        // The body fades from the top of the whole wave, so every instance starts there.
        let top = crests.reach(0..bands.len() + 1).start - LINE.half - LINE.edge;
        crests.paint(
            &LINE,
            corner,
            window,
            |_| top..floor,
            |instance| {
                instance
                    .color(0, color.opacity(OPACITY * 2. * weight))
                    .color(1, color.opacity(FILL * weight))
                    .color(2, color.opacity(FILL * FILL_BASE * weight))
            },
        );
    }
}

/// Paints the line of the glow into `bounds`, which is the visualizer's box divided by
/// `GLOW_SHRINK` across each side.
fn glow_line(
    bounds: Bounds<Pixels>,
    levels: &Levels,
    color: Hsla,
    corner: Option<Pixels>,
    window: &mut Window,
) {
    let corner = corner.map(|radius| (radius + px(GLOW * GLOW_REACH)) / GLOW_SHRINK);
    let edge = GLOW_LINE.half + GLOW_LINE.edge;
    for (bands, weight) in [&levels.left, &levels.right].into_iter().zip(CHANNELS) {
        let Some(crests) = Crests::new(bounds, bands, GLOW_LINE.half) else {
            return;
        };
        let around = |spans: Range<usize>| {
            let Range { start, end } = crests.reach(spans);
            start - edge..(end + edge).min(bounds.bottom())
        };
        crests.paint(&GLOW_LINE, corner, window, around, |instance| {
            instance.color(0, color.opacity(OPACITY * 2. * (weight * GLOW_OPACITY)))
        });
    }
}

/// The points the wave of one channel runs through: one per band at the middle of its column, and
/// one at each side of the box level with the band beside it.
struct Crests<'a> {
    bounds: Bounds<Pixels>,
    bands: &'a [f32],
    /// How far above the floor and below the top of the box the wave stays.
    inset: Pixels,
}

impl<'a> Crests<'a> {
    /// Answers `None` where there is no wave to draw.
    fn new(bounds: Bounds<Pixels>, bands: &'a [f32], inset: Pixels) -> Option<Self> {
        (bands.len() >= 2 && bounds.size.width > Pixels::ZERO).then_some(Self {
            bounds,
            bands,
            inset,
        })
    }

    /// The height of point `index`, counted from the one at the left side. Points past an end
    /// repeat it.
    fn height(&self, index: isize) -> Pixels {
        let band = (index - 1).clamp(0, self.bands.len() as isize - 1) as usize;
        let span = (self.bounds.size.height - self.inset * 2.).max(px(0.));
        self.bounds.bottom() - self.inset - span * self.bands[band].clamp(0., 1.)
    }

    /// How high and how low the wave can stand in `spans`, bends past its points included.
    fn reach(&self, spans: Range<usize>) -> Range<Pixels> {
        let (mut high, mut low) = (Pixels::MAX, Pixels::MIN);
        for index in spans.start as isize - 1..=spans.end as isize + 1 {
            let at = self.height(index);
            let bend = (self.height(index + 1) - self.height(index - 1)).abs() / 6.;
            high = high.min(at - bend);
            low = low.max(at + bend);
        }
        high..low
    }

    /// Paints the wave with `stroke`, `SPANS` spans of it per instance. `rows` says from where to where
    /// the instance of some spans stands and `dress` gives it its colours. The shader rounds the
    /// bottom corners of the box by `corner`, which it finds from the floor, so an instance that
    /// reaches into one stands on it.
    fn paint(
        &self,
        stroke: &Stroke,
        corner: Option<Pixels>,
        window: &mut Window,
        rows: impl Fn(Range<usize>) -> Range<Pixels>,
        dress: impl Fn(ShaderInstance) -> ShaderInstance,
    ) {
        let box_left = self.bounds.left();
        let width = self.bounds.size.width;
        let step = width / self.bands.len() as f32;
        let count = self.bands.len() + 1;
        let edge = |point: usize, window: &Window| match point {
            0 => box_left,
            point if point >= count => box_left + width,
            _ => snapped(box_left + step * (point as f32 - 0.5), window),
        };
        let corner = corner
            .unwrap_or_default()
            .min(width / 2.)
            .min(self.bounds.size.height / 2.);
        for first in (0..count).step_by(SPANS) {
            let spans = first..(first + SPANS).min(count);
            let (left, right) = (edge(spans.start, window), edge(spans.end, window));
            let rows = rows(spans);
            let cornered = left < box_left + corner || right > box_left + width - corner;
            let bottom = match cornered {
                true => self.bounds.bottom(),
                false => rows.end,
            };
            let top = snapped(rows.start, window);
            if right <= left || bottom <= top {
                continue;
            }
            let start = first as isize - 2;
            let heights: [f32; POINTS] =
                std::array::from_fn(|slot| (self.height(start + slot as isize) - top).as_f32());
            let place = [
                start as f32,
                (left - box_left).as_f32(),
                step.as_f32(),
                width.as_f32(),
            ];
            stroke.effect.paint(
                Bounds::from_corners(point(left, top), point(right, bottom)),
                dress(
                    ShaderInstance::default()
                        .params(0, &heights)
                        .param(POINTS, corner.as_f32())
                        .params(POINTS + 1, &place),
                ),
                window,
            );
        }
    }
}

/// `bounds` with its bottom corners rounded by `radius`, as a convex polygon wound clockwise on
/// screen, which is the side `cut` keeps.
fn outline(bounds: Bounds<Pixels>, radius: Pixels) -> Vec<Point<Pixels>> {
    let radius = radius
        .min(bounds.size.width / 2.)
        .min(bounds.size.height / 2.);
    let (left, top) = (bounds.origin.x, bounds.origin.y);
    let (right, bottom) = (left + bounds.size.width, top + bounds.size.height);
    let arc = |center: Point<Pixels>, from: f32| {
        (0..=ARC_STEPS).map(move |step| {
            let angle = from + FRAC_PI_2 * step as f32 / ARC_STEPS as f32;
            point(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            )
        })
    };

    let mut points = vec![point(left, top), point(right, top)];
    points.extend(arc(point(right - radius, bottom - radius), 0.));
    points.extend(arc(point(left + radius, bottom - radius), FRAC_PI_2));
    points
}

/// Keeps the part of the closed `shape` inside the convex `outline`, by Sutherland-Hodgman.
/// The shape itself may be concave.
fn cut(shape: Vec<Point<Pixels>>, outline: &[Point<Pixels>]) -> Vec<Point<Pixels>> {
    let mut kept = shape;
    for (index, &from) in outline.iter().enumerate() {
        let to = outline[(index + 1) % outline.len()];
        let input = std::mem::take(&mut kept);
        for (at, &current) in input.iter().enumerate() {
            let previous = input[(at + input.len() - 1) % input.len()];
            let (now, before) = (side(from, to, current), side(from, to, previous));
            if (now >= 0.) != (before >= 0.) {
                kept.push(between(previous, current, before / (before - now)));
            }
            if now >= 0. {
                kept.push(current);
            }
        }
        if kept.is_empty() {
            break;
        }
    }
    kept
}

/// Which side of the edge from `from` to `to` a point is on. Positive or zero is inside an
/// outline wound clockwise on screen.
fn side(from: Point<Pixels>, to: Point<Pixels>, at: Point<Pixels>) -> f32 {
    (to.x - from.x).as_f32() * (at.y - from.y).as_f32()
        - (to.y - from.y).as_f32() * (at.x - from.x).as_f32()
}

fn between(from: Point<Pixels>, to: Point<Pixels>, t: f32) -> Point<Pixels> {
    point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t)
}

fn polygon(points: &[Point<Pixels>], color: impl Into<Background>, window: &mut Window) {
    if points.len() < 3 {
        return;
    }
    let mut builder = PathBuilder::fill();
    builder.add_polygon(points, true);
    match builder.build() {
        Ok(path) => window.paint_path(path, color),
        Err(error) => log::warn!("visualizer: cannot build a bar: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shader that does not validate paints nothing at all, so the wave would just be missing.
    #[test]
    fn the_wave_shaders_validate() {
        for stroke in [&LINE, &GLOW_LINE] {
            assert!(stroke.effect.valid());
        }
    }
}
