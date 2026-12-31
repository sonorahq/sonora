use gpui::prelude::*;
use gpui::{App, Div, Hsla, MouseButton, Pixels, StyleRefinement, Window, div, px, rgb, svg};

use crate::controls::Control;

const DOT: Pixels = px(12.);
const GAP: Pixels = px(8.);
const GLYPH: Pixels = px(7.);
const GROUP: &str = "traffic-light-controls";

/// Window controls drawn as three colored dots that show their glyph on hover. The colors stay
/// unthemed because the look is the familiar convention. On the left they read red, yellow,
/// green and on the right the row is mirrored, so close always stands at the outer edge.
#[derive(IntoElement)]
pub struct TrafficLightControls {
    base: Div,
    leading: bool,
    reversed: bool,
}

impl TrafficLightControls {
    pub fn new(leading: bool) -> Self {
        Self {
            base: div(),
            leading,
            reversed: false,
        }
    }

    /// Swaps minimize and maximize, so the dots follow the order of [`crate::WindowControls`].
    pub fn reversed(mut self, reversed: bool) -> Self {
        self.reversed = reversed;
        self
    }
}

impl Styled for TrafficLightControls {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for TrafficLightControls {
    fn render(mut self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let supported = window.window_controls();
        let maximized = window.is_maximized();
        let overrides = std::mem::take(self.base.style());
        let glyph_tint = Hsla {
            h: 0.,
            s: 0.,
            l: 0.,
            a: 0.45,
        };
        let glyph_hidden = Hsla {
            h: 0.,
            s: 0.,
            l: 0.,
            a: 0.,
        };

        let mut wanted: Vec<Control> = [
            Some(Control::Close),
            supported.minimize.then_some(Control::Minimize),
            supported.maximize.then_some(match maximized {
                true => Control::Restore,
                false => Control::Maximize,
            }),
        ]
        .into_iter()
        .flatten()
        .collect();

        if self.reversed {
            wanted[1..].reverse();
        }
        if !self.leading {
            wanted.reverse();
        }

        let mut controls = self
            .base
            .group(GROUP)
            .flex()
            .flex_none()
            .items_center()
            .gap(GAP)
            // On Windows the maximize dot is the system's to press: stopping the press here
            // would tell GPUI the app handled it and skip the toggle it alone performs.
            .when(!cfg!(target_os = "windows"), |this| {
                this.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            })
            .children(wanted.into_iter().map(move |control| {
                control.wire(
                    div()
                        .id(id(control))
                        .role(gpui::accesskit::Role::Button)
                        .aria_label(control.name())
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(DOT)
                        .rounded_full()
                        .bg(dot(control))
                        .cursor_pointer()
                        .occlude()
                        .window_control_area(control.area())
                        .child(
                            svg()
                                .path(icons::path(control.icon()))
                                .id("glyph")
                                .size(GLYPH)
                                .flex_none()
                                .text_color(glyph_hidden)
                                .group_hover(GROUP, move |style| style.text_color(glyph_tint)),
                        ),
                )
            }));
        controls.style().refine(&overrides);
        controls
    }
}

fn id(control: Control) -> &'static str {
    match control {
        Control::Minimize => "traffic-light-minimize",
        Control::Maximize | Control::Restore => "traffic-light-maximize",
        Control::Close => "traffic-light-close",
    }
}

fn dot(control: Control) -> Hsla {
    match control {
        Control::Close => rgb(0xff5f57).into(),
        Control::Minimize => rgb(0xfebc2e).into(),
        Control::Maximize | Control::Restore => rgb(0x28c840).into(),
    }
}
