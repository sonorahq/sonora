use std::cell::Cell;
use std::rc::Rc;

use gpui::accesskit::{Action, Role};
use gpui::prelude::*;
use gpui::{
    App, Bounds, Div, DragMoveEvent, ElementId, Empty, FocusHandle, MouseButton, PathBuilder,
    Pixels, Render, SharedString, Stateful, StyleRefinement, Window, actions, canvas, div, fill,
    point, px, size,
};

use crate::{ActiveTheme as _, Theme};

const HAIRLINE: Pixels = px(1.);

pub const WAVE_PLOT_CONTEXT: &str = "WavePlot";
actions!(wave_plot, [PreviousBeat, NextBeat, PreviousBar, NextBar]);

/// One lane's frequency-band peaks and downbeat lines in the visible window.
#[derive(Default)]
pub struct WaveLane {
    pub peaks: Vec<[u8; 3]>,
    /// Positions from 0 to 1 across the window.
    pub downbeats: Vec<f32>,
}

/// Pointer and keyboard edits of the incoming waveform.
#[derive(Clone, Copy)]
pub enum WaveEdit {
    DragTo(i64),
    Step { forward: bool, bar: bool },
}

/// Focus and grab state held across recomputation of the waveform.
#[derive(Clone)]
pub struct WavePlotState {
    focus: FocusHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    grabbed: Rc<Cell<Option<(Pixels, u32)>>>,
}

impl WavePlotState {
    pub fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle(),
            bounds: Rc::default(),
            grabbed: Rc::default(),
        }
    }
}

/// A two-lane editable waveform drawn on a common time axis.
#[derive(IntoElement)]
pub struct WavePlot {
    base: Stateful<Div>,
    state: WavePlotState,
    lanes: [WaveLane; 2],
    overlap: [f32; 2],
    window_ms: u32,
    start_ms: u32,
    max_ms: u32,
    label: SharedString,
    on_edit: Option<Edit>,
}

type Edit = Rc<dyn Fn(WaveEdit, &mut Window, &mut App)>;

#[derive(Clone)]
struct WaveDrag(FocusHandle);

impl Render for WaveDrag {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl WavePlot {
    pub fn new(
        id: impl Into<ElementId>,
        state: &WavePlotState,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            base: div().id(id),
            state: state.clone(),
            lanes: [WaveLane::default(), WaveLane::default()],
            overlap: [0., 0.],
            window_ms: 0,
            start_ms: 0,
            max_ms: 0,
            label: label.into(),
            on_edit: None,
        }
    }

    /// Supplies the visible sample windows and the fractional extent of the shared overlap.
    pub fn waves(mut self, lanes: [WaveLane; 2], overlap: [f32; 2], window_ms: u32) -> Self {
        self.lanes = lanes;
        self.overlap = overlap;
        self.window_ms = window_ms;
        self
    }

    /// Supplies the incoming offset and its maximum, both in milliseconds.
    pub fn at(mut self, start_ms: u32, max_ms: u32) -> Self {
        self.start_ms = start_ms;
        self.max_ms = max_ms;
        self
    }

    pub fn on_edit(mut self, handler: impl Fn(WaveEdit, &mut Window, &mut App) + 'static) -> Self {
        self.on_edit = Some(Rc::new(handler));
        self
    }
}

impl Styled for WavePlot {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for WavePlot {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            mut base,
            state,
            lanes,
            overlap,
            window_ms,
            start_ms,
            max_ms,
            label,
            on_edit,
        } = self;
        let overrides = std::mem::take(base.style());
        let theme = *cx.theme();
        let bounds = state.bounds.clone();
        let mut plot = base
            .role(Role::Slider)
            .aria_label(label)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(f64::from(max_ms))
            .aria_numeric_value(f64::from(start_ms))
            .aria_orientation(gpui::accesskit::Orientation::Horizontal)
            .track_focus(&state.focus)
            .tab_stop(on_edit.is_some())
            .relative()
            .w_full()
            .h(theme.metrics.row * 4.)
            .rounded_sm()
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border)
            .focus(|style| style.border_color(theme.primary))
            .overflow_hidden()
            .child(
                canvas(
                    move |area, _, _| bounds.set(area),
                    move |area, _, window, _| paint(area, &lanes, overlap, &theme, window),
                )
                .absolute()
                .size_full(),
            )
            .when_some(on_edit, |plot, edit| {
                let pressed = state.clone();
                let dragged = state.clone();
                let released = state.grabbed.clone();
                let beat_back = edit.clone();
                let beat_forward = edit.clone();
                let bar_back = edit.clone();
                let bar_forward = edit.clone();
                let increment = edit.clone();
                let decrement = edit.clone();
                plot.cursor_ew_resize()
                    .key_context(WAVE_PLOT_CONTEXT)
                    .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        let bounds = pressed.bounds.get();
                        if event.position.y >= bounds.center().y {
                            pressed.grabbed.set(Some((event.position.x, start_ms)));
                            window.focus(&pressed.focus, cx);
                            cx.stop_propagation();
                        }
                    })
                    .on_drag(WaveDrag(state.focus.clone()), |drag, _, _, cx| {
                        cx.new(|_| drag.clone())
                    })
                    .on_drag_move(move |event: &DragMoveEvent<WaveDrag>, window, cx| {
                        let width = dragged.bounds.get().size.width;
                        if event.drag(cx).0 == dragged.focus
                            && let Some((x, start)) = dragged.grabbed.get()
                            && width > Pixels::ZERO
                        {
                            let delta = (event.event.position.x - x) / width * window_ms as f32;
                            edit(
                                WaveEdit::DragTo(i64::from(start) - delta.round() as i64),
                                window,
                                cx,
                            );
                        }
                    })
                    .on_mouse_up(MouseButton::Left, move |_, _, _| released.set(None))
                    .on_mouse_up_out(MouseButton::Left, move |_, _, _| state.grabbed.set(None))
                    .on_action(move |_: &PreviousBeat, window, cx| {
                        beat_back(
                            WaveEdit::Step {
                                forward: false,
                                bar: false,
                            },
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    })
                    .on_action(move |_: &NextBeat, window, cx| {
                        beat_forward(
                            WaveEdit::Step {
                                forward: true,
                                bar: false,
                            },
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    })
                    .on_action(move |_: &PreviousBar, window, cx| {
                        bar_back(
                            WaveEdit::Step {
                                forward: false,
                                bar: true,
                            },
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    })
                    .on_action(move |_: &NextBar, window, cx| {
                        bar_forward(
                            WaveEdit::Step {
                                forward: true,
                                bar: true,
                            },
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    })
                    .on_a11y_action(Action::Increment, move |_, window, cx| {
                        increment(
                            WaveEdit::Step {
                                forward: true,
                                bar: false,
                            },
                            window,
                            cx,
                        );
                    })
                    .on_a11y_action(Action::Decrement, move |_, window, cx| {
                        decrement(
                            WaveEdit::Step {
                                forward: false,
                                bar: false,
                            },
                            window,
                            cx,
                        );
                    })
            });
        plot.style().refine(&overrides);
        plot
    }
}

fn paint(
    bounds: Bounds<Pixels>,
    lanes: &[WaveLane; 2],
    overlap: [f32; 2],
    theme: &Theme,
    window: &mut Window,
) {
    let width = bounds.size.width;
    let height = bounds.size.height / 2.;
    let left = bounds.left();
    let top = bounds.top();
    let start = left + width * overlap[0];
    let span = width * (overlap[1] - overlap[0]);
    window.paint_quad(fill(
        Bounds::new(point(start, top), size(span, height * 2.)),
        theme.primary.opacity(0.18),
    ));
    window.paint_quad(fill(
        Bounds::new(point(left, top + height), size(width, HAIRLINE)),
        theme.border,
    ));
    for (index, lane) in lanes.iter().enumerate() {
        let lane_top = top + height * index as f32;
        for &beat in &lane.downbeats {
            let x = left + width * beat;
            window.paint_quad(fill(
                Bounds::new(point(x, lane_top), size(HAIRLINE, height)),
                theme.muted_foreground.opacity(0.32),
            ));
        }
        let center = lane_top + height / 2.;
        let half = height / 2. - theme.metrics.pad / 2.;
        let accent = if index == 0 {
            theme.primary
        } else {
            theme.status_success
        };
        let colors = [accent.opacity(0.72), accent, theme.foreground.opacity(0.78)];
        for (band, color) in colors.into_iter().enumerate() {
            let step = width / lane.peaks.len().saturating_sub(1).max(1) as f32;
            let samples = lane.peaks.iter().enumerate().map(|(i, amplitudes)| {
                (
                    left + step * i as f32,
                    half * (f32::from(amplitudes[band]) / 255.),
                )
            });
            let mut path = PathBuilder::fill();
            path.move_to(point(left, center));
            for (x, y) in samples.clone() {
                path.line_to(point(x, center - y));
            }
            for (x, y) in samples.rev() {
                path.line_to(point(x, center + y));
            }
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
    }
}
