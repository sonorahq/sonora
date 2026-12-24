use crate::metrics::Text;
use crate::theme::{ActiveTheme as _, SliderStyle};
use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Bounds, Div, DragMoveEvent, ElementId, Empty, Hsla, MouseButton, MouseDownEvent,
    MouseUpEvent, PathBuilder, Pixels, Point, Render, SharedString, Stateful, StyleRefinement,
    Window, canvas, div, fill, point, px, relative,
};

const TRACK: f32 = 0.5;
const THUMB: f32 = 1.5;
const HIT: f32 = 3.;
const BUBBLE: f32 = 7.;
/// How far the bubble stands off the track unless `lift` says otherwise.
const LIFT: Pixels = px(12.);
/// How far one screen reader step moves the slider, as a share of its length.
const STEP: f32 = 0.05;

type Slide = Box<dyn Fn(&f32, &mut Window, &mut App) + 'static>;
type Release = Box<dyn Fn(&MouseUpEvent, &mut Window, &mut App) + 'static>;

fn track(pad: Pixels) -> Pixels {
    px((pad / px(1.) * TRACK).round())
}

fn thumb(pad: Pixels) -> Pixels {
    px((pad / px(1.) * THUMB).round())
}

fn inset(pad: Pixels, open: f32) -> Pixels {
    thumb(pad) * open.clamp(0., 1.) / 2.
}

fn hit(pad: Pixels) -> Pixels {
    px((pad / px(1.) * HIT).round())
}

/// Track and handle sizes along and across the direction of travel.
struct Geometry {
    inset: Pixels,
    line: Pixels,
    along: Pixels,
    across: Pixels,
    gap: Pixels,
    amplitude: Pixels,
}

impl Geometry {
    fn new(style: SliderStyle, pad: Pixels, thickness: f32, scale: f32, lift: Pixels) -> Self {
        let base = track(pad) * thickness;
        // The island's thumb is flush with its track at rest. Only the part that grows
        // beyond the track should contribute to the wave or the handle decoration.
        let flush = thickness * TRACK / THUMB;
        let open = match scale <= flush {
            true => 0.,
            false => ((scale - flush) / (1. - flush)).clamp(0., 1.),
        };
        let line = match style {
            SliderStyle::Classic | SliderStyle::Fader => base,
            _ => base * (1. - 0.25 * open),
        };
        let dot = thumb(pad) * scale;
        let (along, height) = match style {
            SliderStyle::Classic | SliderStyle::Halo => (dot, dot),
            SliderStyle::Minimal | SliderStyle::Pulse => (dot / 3., dot * 1.6),
            SliderStyle::Fader => (dot, dot * 1.8),
        };
        // Fit the compact row rather than pushing its time bubble through the top.
        let room = (lift.abs() * 2. - line).max(line);
        let across = (line + (height - line) * open).min(room);
        // Grow the inset continuously with the island, including at zero and full progress.
        let inset = inset(pad, open);
        let (gap, amplitude) = match style {
            SliderStyle::Halo => (inset * 1.5, Pixels::ZERO),
            SliderStyle::Pulse => (inset, inset),
            _ => (Pixels::ZERO, Pixels::ZERO),
        };
        Self {
            inset,
            line,
            along,
            across,
            gap,
            amplitude,
        }
    }
}

/// Distances along a rail run from the left or, for volume, from the bottom.
struct Rail {
    bounds: Bounds<Pixels>,
    vertical: bool,
    line: Pixels,
    step: Pixels,
}

impl Rail {
    fn at(&self, distance: Pixels, offset: Pixels) -> Point<Pixels> {
        match self.vertical {
            true => point(
                self.bounds.center().x + offset,
                self.bounds.bottom() - distance,
            ),
            false => point(
                self.bounds.left() + distance,
                self.bounds.center().y + offset,
            ),
        }
    }

    /// Paint one part of the rail. A marker follows the same curve as the fill underneath.
    fn segment(
        &self,
        start: Pixels,
        end: Pixels,
        color: Hsla,
        amplitude: Pixels,
        window: &mut Window,
    ) {
        if end <= start {
            return;
        }
        let radius = self.line / 2.;
        let extent = radius + amplitude;
        let bounds = match self.vertical {
            true => Bounds::from_corners(self.at(end, -extent), self.at(start, extent)),
            false => Bounds::from_corners(self.at(start, -extent), self.at(end, extent)),
        };
        if amplitude == Pixels::ZERO {
            window.paint_quad(fill(bounds, color).corner_radii(radius));
            return;
        }

        let mut path = PathBuilder::stroke(self.line);
        let steps = half_waves(start, end, self.step);
        path.move_to(self.at(self.step * steps.start as f32, Pixels::ZERO));
        for i in steps {
            let x = self.step * i as f32;
            let height = match i % 2 {
                0 => amplitude,
                _ => -amplitude,
            };
            path.cubic_bezier_to(
                self.at(x + self.step, Pixels::ZERO),
                self.at(x + self.step / 3., height),
                self.at(x + self.step * (2. / 3.), height),
            );
        }
        if let Ok(path) = path.build() {
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                window.paint_path(path, color);
            });
        }
    }
}

#[derive(Clone)]
struct Grab(SharedString);

impl Render for Grab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The same endpoints map fractions to paint positions and pointer positions back to fractions.
#[derive(Clone, Copy, Default)]
struct Span {
    inset: Pixels,
    travel: Pixels,
}

impl Span {
    fn new(length: Pixels, inset: Pixels) -> Self {
        Self {
            inset: inset.min(length),
            travel: (length - inset * 2.).max(Pixels::ZERO),
        }
    }

    fn position(self, fraction: f32) -> Pixels {
        self.inset + self.travel * fraction
    }

    fn fraction(self, distance: Pixels) -> f32 {
        if self.travel == Pixels::ZERO {
            return 0.;
        }
        ((distance - self.inset) / self.travel).clamp(0., 1.)
    }
}

#[derive(Clone, Copy, Default)]
struct Measurement {
    bounds: Bounds<Pixels>,
    span: Span,
    vertical: bool,
}

impl Measurement {
    fn new(bounds: Bounds<Pixels>, inset: Pixels, vertical: bool) -> Self {
        let length = match vertical {
            true => bounds.size.height,
            false => bounds.size.width,
        };
        Self {
            bounds,
            span: Span::new(length, inset),
            vertical,
        }
    }

    fn fraction_at(self, position: Point<Pixels>) -> f32 {
        self.span.fraction(match self.vertical {
            true => self.bounds.bottom() - position.y,
            false => position.x - self.bounds.left(),
        })
    }
}

pub struct ScrubberState {
    id: SharedString,
    measurement: Rc<Cell<Measurement>>,
}

impl ScrubberState {
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            measurement: Rc::default(),
        }
    }

    pub fn hovered(&self, position: Point<Pixels>) -> Option<f32> {
        let measured = self.measurement.get();
        measured
            .bounds
            .contains(&position)
            .then(|| measured.fraction_at(position))
    }

    /// The horizontal preview for the frame being drawn, before its inset is measured.
    pub fn preview(&self, x: Pixels, open: f32, pad: Pixels) -> f32 {
        let bounds = self.measurement.get().bounds;
        Span::new(bounds.size.width, inset(pad, open)).fraction(x - bounds.left())
    }

    /// How far the thumb travels as last drawn. Zero before the first paint.
    pub fn travel(&self) -> Pixels {
        self.measurement.get().span.travel
    }
}

#[derive(IntoElement)]
pub struct Scrubber {
    base: Stateful<Div>,
    id: SharedString,
    measurement: Rc<Cell<Measurement>>,
    fraction: f32,
    filled: Hsla,
    empty: Hsla,
    thumb: Hsla,
    enabled: bool,
    vertical: bool,
    /// What a screen reader calls the slider.
    name: Option<SharedString>,
    /// What a screen reader reads as the position in place of the bare fraction.
    value: Option<SharedString>,
    bubble: Option<(f32, SharedString)>,
    ranges: Vec<(f32, f32, Hsla)>,
    lift: Pixels,
    /// How thick the track draws, as a multiple of its usual thickness.
    thickness: f32,
    /// How big the thumb draws, as a multiple of its usual size.
    thumb_scale: f32,
    /// How far the hit area of a horizontal scrubber reaches over the middle of its line, when
    /// not half its height.
    above: Option<Pixels>,
    on_move: Option<Slide>,
    on_release: Option<Release>,
}

impl Scrubber {
    pub fn new(state: &ScrubberState, fraction: f32) -> Self {
        Self {
            base: div().id(ElementId::Name(state.id.clone())),
            id: state.id.clone(),
            measurement: state.measurement.clone(),
            fraction: fraction.clamp(0., 1.),
            filled: gpui::white(),
            empty: gpui::black(),
            thumb: gpui::white(),
            enabled: true,
            vertical: false,
            name: None,
            value: None,
            bubble: None,
            ranges: Vec::new(),
            lift: LIFT,
            thickness: 1.,
            thumb_scale: 1.,
            above: None,
            on_move: None,
            on_release: None,
        }
    }

    /// Draws the track `scale` times as thick as usual. The hit area stays as tall as it was, so
    /// a track that swells under the pointer never moves the pointer off itself.
    pub fn thickness(mut self, scale: f32) -> Self {
        self.thickness = scale;
        self
    }

    /// Scales the thumb and its inset as the island opens.
    pub fn thumb_scale(mut self, scale: f32) -> Self {
        self.thumb_scale = scale.max(0.);
        self
    }

    /// Lets the hit area of a horizontal scrubber reach only `above` over the middle of its line,
    /// for a line that stands close under something else the pointer aims at. It reaches as far
    /// below as before.
    pub fn reach_above(mut self, above: Pixels) -> Self {
        self.above = Some(above);
        self
    }

    pub fn bubble(mut self, fraction: f32, text: impl Into<SharedString>) -> Self {
        self.bubble = Some((fraction.clamp(0., 1.), text.into()));
        self
    }

    pub fn lift(mut self, lift: Pixels) -> Self {
        self.lift = lift;
        self
    }

    /// How far a bubble standing `lift` off the track can reach past it, for an owner that
    /// composites the scrubber inside a layer of its own and has to leave the bubble room in it.
    pub fn bubble_reach(lift: Pixels, cx: &App) -> Pixels {
        lift + px((cx.theme().metrics.pad / px(1.) * BUBBLE).round())
    }

    pub fn colors(mut self, filled: Hsla, empty: Hsla, thumb: Hsla) -> Self {
        self.filled = filled;
        self.empty = empty;
        self.thumb = thumb;
        self
    }

    /// Marks fractional ranges without changing pointer or drag behavior. Passed sections use
    /// a blend toward the theme background so they stay visible over the filled track.
    pub fn ranges(mut self, ranges: impl IntoIterator<Item = (f32, f32)>, color: Hsla) -> Self {
        self.ranges = ranges
            .into_iter()
            .filter_map(|(start, end)| {
                if !start.is_finite() || !end.is_finite() {
                    return None;
                }
                let (start, end) = (start.clamp(0., 1.), end.clamp(0., 1.));
                (end > start).then_some((start, end, color))
            })
            .collect();
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// Names the slider for screen readers after what it sets, such as the volume.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The position as a screen reader should read it, such as the elapsed time or a percentage,
    /// in place of the bare fraction between 0 and 1.
    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn on_move(mut self, handler: impl Fn(&f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_move = Some(Box::new(handler));
        self
    }

    pub fn on_release(
        mut self,
        handler: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_release = Some(Box::new(handler));
        self
    }
}

impl Styled for Scrubber {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Scrubber {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pad = cx.theme().metrics.pad;
        let pin = thumb(pad);
        let reach = hit(pad);
        let bubble_width = px((pad / px(1.) * BUBBLE).round());
        let popover = cx.theme().popover;
        let popover_border = cx.theme().border;
        let popover_text = cx.theme().popover_foreground;
        let text_size = cx.theme().text(Text::Tiny);

        let Self {
            mut base,
            id,
            measurement,
            fraction,
            filled,
            empty,
            thumb,
            enabled,
            vertical,
            name,
            value,
            bubble,
            ranges,
            lift,
            thickness,
            thumb_scale,
            above,
            on_move,
            on_release,
        } = self;
        let style = match enabled {
            true => cx.theme().slider_style,
            false => SliderStyle::Classic,
        };
        let Geometry {
            inset,
            line,
            along,
            across,
            gap,
            amplitude,
        } = Geometry::new(style, pad, thickness, thumb_scale, lift);
        let inset = match enabled {
            true => inset,
            false => Pixels::ZERO,
        };
        let background = cx.theme().background;
        let knob = move || {
            let dot = along.min(across);
            let node = div().absolute();
            let node = match vertical {
                true => node
                    .bottom(relative(fraction))
                    .w(across)
                    .h(along)
                    .left((line - across) / 2.)
                    .mb(-along / 2.),
                false => node
                    .left(relative(fraction))
                    .w(along)
                    .h(across)
                    .top((line - across) / 2.)
                    .ml(-along / 2.),
            };
            match style {
                SliderStyle::Halo => node
                    .rounded_full()
                    .border(dot / 6.)
                    .border_color(thumb)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(dot / 3.).rounded_full().bg(thumb)),
                SliderStyle::Fader => node
                    .rounded(dot / 4.)
                    .bg(thumb)
                    .flex()
                    .when(vertical, |this| this.flex_col())
                    .items_center()
                    .justify_center()
                    .gap(dot / 7.)
                    .children((0..3).map(|_| {
                        div()
                            .bg(background.opacity(0.65))
                            .map(|grip| match vertical {
                                true => grip.w(across * 0.6).h(dot / 12.),
                                false => grip.h(across * 0.6).w(dot / 12.),
                            })
                    })),
                _ => node.rounded_full().bg(thumb),
            }
        };
        let overrides = std::mem::take(base.style());

        let on_move = on_move.map(Rc::new);
        let on_release = on_release.map(Rc::new);

        let down = {
            let measurement = measurement.clone();
            let on_move = on_move.clone();
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                if let Some(handler) = on_move.as_ref() {
                    handler(&measurement.get().fraction_at(event.position), window, cx);
                }
            }
        };

        let dragged = {
            let measurement = measurement.clone();
            let on_move = on_move.clone();
            let mine = id.clone();
            move |event: &DragMoveEvent<Grab>, window: &mut Window, cx: &mut App| {
                if event.drag(cx).0 != mine {
                    return;
                }
                if let Some(handler) = on_move.as_ref() {
                    let fraction = measurement.get().fraction_at(event.event.position);
                    handler(&fraction, window, cx);
                }
            }
        };

        // A screen reader steps the slider the way a short drag would, moving it and letting go,
        // so an owner that only commits on release still hears the step.
        let steps = on_move.is_some();
        let stepped = {
            let on_move = on_move.clone();
            let on_release = on_release.clone();
            move |by: f32, window: &mut Window, cx: &mut App| {
                let Some(handler) = on_move.as_ref() else {
                    return;
                };
                handler(&(fraction + by).clamp(0., 1.), window, cx);
                if let Some(release) = on_release.as_ref() {
                    release(&MouseUpEvent::default(), window, cx);
                }
            }
        };

        let released = move |event: &MouseUpEvent, window: &mut Window, cx: &mut App| {
            if let Some(handler) = on_release.as_ref() {
                handler(event, window, cx);
            }
        };

        let rail = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let length = match vertical {
                    true => bounds.size.height,
                    false => bounds.size.width,
                };
                let rail = Rail {
                    bounds,
                    vertical,
                    line,
                    step: pin,
                };
                let span = Span::new(length, inset);
                let center = span.position(fraction);
                let edge = match style {
                    SliderStyle::Minimal => inset,
                    _ => Pixels::ZERO,
                };
                let played = center - gap;
                let rest = center + gap;
                let unfilled = match gap > Pixels::ZERO {
                    true => rest,
                    false => edge,
                };
                rail.segment(unfilled, length - edge, empty, Pixels::ZERO, window);
                rail.segment(edge, played, filled, amplitude, window);
                if ranges.is_empty() {
                    return;
                }
                let marked = filled.blend(background.opacity(0.45));
                for (start, end, color) in ranges {
                    let start = span.position(start);
                    let end = span.position(end);
                    rail.segment(start, end.min(played), marked, amplitude, window);
                    rail.segment(start.max(rest), end, color, Pixels::ZERO, window);
                }
            },
        );

        let bar = div()
            .relative()
            .map(|this| match vertical {
                true => this.h_full().w(line),
                false => this
                    .w_full()
                    .h(line)
                    .when_some(above, |this, above| this.mt(above - line / 2.)),
            })
            .child(rail.absolute().size_full())
            .child(
                div()
                    .absolute()
                    .map(|this| match vertical {
                        true => this.left_0().right_0().top(inset).bottom(inset),
                        false => this.top_0().bottom_0().left(inset).right(inset),
                    })
                    .when(enabled && across > line, |this| this.child(knob()))
                    .when_some(bubble, |this, (at, text)| {
                        let label = div()
                            .px_1p5()
                            .rounded_md()
                            .bg(popover)
                            .border_1()
                            .border_color(popover_border)
                            .text_color(popover_text)
                            .text_size(text_size)
                            .whitespace_nowrap()
                            .child(text);
                        let anchor = div().absolute();
                        let anchor = match vertical {
                            true => anchor
                                .bottom(relative(at))
                                .mb(-pin / 2.)
                                .h(pin)
                                .flex()
                                .items_center()
                                .map(|this| match lift >= Pixels::ZERO {
                                    true => this.right(line + lift),
                                    false => this.left(line - lift),
                                }),
                            false => anchor
                                .left(relative(at))
                                .ml(-bubble_width / 2.)
                                .w(bubble_width)
                                .flex()
                                .justify_center()
                                .map(|this| match lift >= Pixels::ZERO {
                                    true => this.bottom(lift),
                                    false => this.top(-lift),
                                }),
                        };
                        this.child(anchor.child(label))
                    }),
            );

        let mut scrubber = base
            .role(gpui::accesskit::Role::Slider)
            .aria_numeric_value(f64::from(fraction))
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(1.)
            .aria_orientation(match vertical {
                true => gpui::accesskit::Orientation::Vertical,
                false => gpui::accesskit::Orientation::Horizontal,
            })
            .when_some(name, |this, name| this.aria_label(name))
            .when_some(value, |this, value| this.aria_value(value))
            .when(enabled && steps, |this| {
                let up = stepped.clone();
                this.aria_numeric_value_step(f64::from(STEP))
                    .on_a11y_action(gpui::accesskit::Action::Increment, move |_, window, cx| {
                        up(STEP, window, cx)
                    })
                    .on_a11y_action(gpui::accesskit::Action::Decrement, move |_, window, cx| {
                        stepped(-STEP, window, cx)
                    })
            })
            .relative()
            .flex()
            .when_else(
                vertical,
                |this| this.justify_center().h_full().w(reach),
                |this| match above {
                    Some(above) => this.items_start().w_full().h(above + reach / 2.),
                    None => this.items_center().w_full().h(reach),
                },
            )
            .child(
                canvas(
                    move |b, _, _| measurement.set(Measurement::new(b, inset, vertical)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when(enabled, |this| {
                this.cursor_pointer()
                    .on_mouse_down(MouseButton::Left, down)
                    .on_drag(Grab(id.clone()), |grab, _, _, cx| cx.new(|_| grab.clone()))
                    .on_drag_move(dragged)
                    .on_mouse_up(MouseButton::Left, released.clone())
                    .on_mouse_up_out(MouseButton::Left, released)
            })
            .child(bar);
        scrubber.style().refine(&overrides);
        scrubber
    }
}

/// Only build the half waves touched by a marker, keeping their phase anchored to the rail.
fn half_waves(start: Pixels, end: Pixels, step: Pixels) -> std::ops::Range<usize> {
    (start / step).floor() as usize..(end / step).ceil() as usize
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, point, px, size};

    use super::{
        Geometry, Measurement, ScrubberState, SliderStyle, Span, half_waves, hit, thumb, track,
    };

    const PAD: gpui::Pixels = px(8.);
    const ORIGIN: f32 = 20.;
    const WIDTH: f32 = 300.;

    #[test]
    fn compact_bubbles_clear_the_handle() {
        for style in SliderStyle::ALL {
            let g = Geometry::new(style, PAD, 1., 1., PAD);
            assert!((g.across + g.line) / 2. <= PAD, "{style:?}");
        }
    }

    #[test]
    fn the_closed_island_is_a_bare_line() {
        for style in SliderStyle::ALL {
            let g = Geometry::new(style, PAD, 0.6, 0.2, PAD);
            assert!(g.across <= g.line, "{style:?}");
            assert_eq!(g.amplitude, px(0.), "{style:?}");
            assert_eq!(g.gap, px(0.), "{style:?}");
            assert_eq!(g.inset, px(0.), "{style:?}");
        }
    }

    #[test]
    fn opening_the_island_keeps_the_ends_covered() {
        for style in SliderStyle::ALL {
            for step in 1..=10 {
                let open = step as f32 / 10.;
                let thickness = 0.6 + 0.9 * open;
                let flush = thickness / 3.;
                let scale = flush + (1. - flush) * open;
                let g = Geometry::new(style, PAD, thickness, scale, PAD);
                let reach = match style {
                    SliderStyle::Minimal => continue,
                    SliderStyle::Halo | SliderStyle::Pulse => g.gap,
                    _ => g.along / 2.,
                };
                assert!(g.inset <= reach, "{style:?} at {open}");
            }
        }
    }

    #[test]
    fn a_short_marker_only_repaints_intersecting_half_waves() {
        assert_eq!(half_waves(px(247.), px(253.), px(12.)), 20..22);
        assert_eq!(half_waves(px(240.), px(252.), px(12.)), 20..21);
    }

    fn measured(inset: gpui::Pixels) -> ScrubberState {
        let state = ScrubberState::new("test");
        let bounds = Bounds {
            origin: point(px(ORIGIN), px(0.)),
            size: size(px(WIDTH), hit(PAD)),
        };
        state
            .measurement
            .set(Measurement::new(bounds, inset, false));
        state
    }

    #[test]
    fn a_closed_seek_line_uses_its_whole_width() {
        let state = measured(px(0.));
        assert_eq!(state.travel(), px(WIDTH));
        assert_eq!(state.hovered(point(px(ORIGIN + 6.), px(1.))), Some(0.02));
    }

    #[test]
    fn a_stationary_preview_tracks_the_opening_line() {
        let state = measured(px(0.));
        for open in [0., 0.5, 1., 1.1] {
            let thickness = 0.6 + 0.9 * open;
            let flush = thickness / 3.;
            let scale = flush + (1. - flush) * open;
            let g = Geometry::new(SliderStyle::Pulse, PAD, thickness, scale, PAD);
            let painted = measured(g.inset);
            for x in [6., 18., 150., 282., 294.] {
                let x = px(ORIGIN + x);
                let click = painted.hovered(point(x, PAD)).unwrap();
                assert!((state.preview(x, open, PAD) - click).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn the_fill_stays_inside_a_short_rail() {
        for length in [0., 1., 5., 6., 11., 12.] {
            let span = Span::new(px(length), px(6.));
            assert_eq!(span.travel, px(0.));
            assert_eq!(span.position(0.5), px(length.min(6.)));
            assert_eq!(span.fraction(px(5.)), 0.);
        }
    }

    #[test]
    fn the_thumb_lands_under_the_pointer() {
        for inset in [px(0.), px(3.), thumb(PAD) / 2.] {
            let state = measured(inset);
            let horizontal = state.measurement.get();
            let vertical = Measurement::new(
                Bounds::new(point(px(0.), px(ORIGIN)), size(hit(PAD), px(WIDTH))),
                inset,
                true,
            );
            for step in 0..=100 {
                let fraction = step as f32 / 100.;
                let distance = inset + (px(WIDTH) - inset * 2.) * fraction;
                let x = px(ORIGIN) + distance;
                let y = px(ORIGIN + WIDTH) - distance;
                let across = horizontal.fraction_at(point(x, px(0.)));
                let up = vertical.fraction_at(point(px(0.), y));
                assert!((across - fraction).abs() < 1e-4);
                assert!((up - fraction).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn the_ends_clamp() {
        let measured = measured(thumb(PAD) / 2.).measurement.get();
        let at = |x| measured.fraction_at(point(px(x), px(0.)));
        assert_eq!(at(0.), 0.);
        assert_eq!(at(ORIGIN), 0.);
        assert_eq!(at(ORIGIN + WIDTH), 1.);
        assert_eq!(at(9999.), 1.);
    }

    #[test]
    fn an_unmeasured_track_reads_zero() {
        let state = ScrubberState::new("test");
        assert_eq!(state.travel(), px(0.));
        assert_eq!(state.measurement.get().fraction_at(point(PAD, PAD)), 0.);
    }

    #[test]
    fn the_bubble_shows_exactly_where_the_grab_lands() {
        let state = measured(thumb(PAD) / 2.);
        let reach = hit(PAD);
        let x = px(ORIGIN + WIDTH / 2.);

        assert!(reach > track(PAD) * 4.);
        assert!(state.hovered(point(x, px(0.))).is_some());
        assert!(state.hovered(point(x, reach - px(1.))).is_some());
        assert!(state.hovered(point(x, px(-1.))).is_none());
        assert!(state.hovered(point(x, reach)).is_none());
    }
}
