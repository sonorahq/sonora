use gpui::prelude::*;
use gpui::{
    App, Bounds, ClickEvent, Div, ElementId, Hsla, Interactivity, SharedString, Stateful,
    StyleRefinement, Window, canvas, div, fill, point, px, size,
};

use crate::metrics::snapped;
use crate::motion::{Glowing as _, Motion, Motioned as _, Movement, glow_fill};
use crate::theme::ActiveTheme as _;

const SCALE: f32 = 0.85;
const INSET: f32 = 2.;
const WIDTH: f32 = 1.75;
const BORDER: f32 = 1.;

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    base: Stateful<Div>,
    checked: bool,
    disabled: bool,
    name: Option<SharedString>,
    on_click: Option<Click>,
}

impl Switch {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        let id = id.into();

        Self {
            base: div().id(id.clone()),
            id,
            checked,
            disabled: false,
            name: None,
            on_click: None,
        }
    }

    /// Names the switch for screen readers. It draws no text of its own, so a switch without a
    /// name is announced as nothing but its state.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl Styled for Switch {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Switch {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            mut base,
            checked,
            disabled,
            name,
            on_click,
        } = self;
        let theme = *cx.theme();
        let height = snapped(theme.metrics.control_small * SCALE, window);
        let width = snapped(height * WIDTH, window);
        let inset = snapped(px(INSET), window);
        let border = snapped(px(BORDER), window);
        let thumb = (height - (inset + border) * 2.).max(px(0.));
        let travel = (width - height).max(px(0.));
        let background = match checked {
            true => theme.primary,
            false => theme.control_wide,
        };
        let overrides = std::mem::take(base.style());

        let (from, to) = match checked {
            true => (0., 1.),
            false => (1., 0.),
        };
        let (track_was, track_is) = match checked {
            true => (theme.control_wide, theme.primary),
            false => (theme.primary, theme.control_wide),
        };
        let (edge_was, edge_is) = match checked {
            true => (theme.border, theme.primary),
            false => (theme.primary, theme.border),
        };
        let (hover_was, hover_is) = match checked {
            true => (theme.secondary_hover, theme.primary_hover),
            false => (theme.primary_hover, theme.secondary_hover),
        };
        let (knob_was, knob_is) = match checked {
            true => (theme.muted_foreground, theme.primary_foreground),
            false => (theme.primary_foreground, theme.muted_foreground),
        };

        let movement =
            window.use_keyed_state((id.clone(), "movement"), cx, |_, _| Movement::new(checked));
        let (animates, progress) = movement.update(cx, |movement, _| {
            let animates = movement.turning(checked);
            (animates, movement.progress())
        });
        let (knob_at, knob_color) = match (animates && !cx.reduce_motion(), progress) {
            (true, Some(t)) => {
                window.request_animation_frame();
                (
                    travel * (from + (to - from) * t),
                    crate::motion::mix(knob_was, knob_is, t),
                )
            }
            _ => (travel * to, knob_is),
        };

        let mut switch = base
            // The role sits on the inner div because the animation wrapper
            // around it never forwards one, while the real tree still nests
            // this node during prepaint.
            .role(gpui::accesskit::Role::Switch)
            .aria_toggled(gpui::accesskit::Toggled::from(checked))
            .when_some(name, |this, name| this.aria_label(name))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .w(width)
            .h(height)
            .rounded(height / 2.)
            .bg(background)
            .border_1()
            .border_color(match checked {
                true => theme.primary,
                false => theme.border,
            })
            .when(disabled, |this| this.opacity(0.4))
            .when(!disabled, |this| this.cursor_pointer())
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let y = bounds.top() + snapped((bounds.size.height - thumb) / 2., window);
                        let x = bounds.left() + inset + knob_at;
                        let rect = Bounds::new(point(x, y), size(thumb, thumb));
                        let radius = (thumb / 2.).max(px(0.));
                        window.with_pixel_snapping(false, |window| {
                            window.paint_quad(fill(rect, knob_color).corner_radii(radius));
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );

        switch.style().refine(&overrides);
        if !disabled && let Some(handler) = on_click {
            switch = switch.on_click(handler);
        }

        let (switch, level) = match disabled {
            true => (switch, 0.),
            false => switch.glow_level(&id, false, 1., window, cx),
        };
        // The track under the pointer, on its way between its own colour and the hover.
        let lit =
            move |rest: Hsla, hover: Hsla| glow_fill(Some(rest), hover, level).unwrap_or(rest);

        match animates {
            true => switch
                .motion(
                    ("track", usize::from(checked)),
                    Motion::Control,
                    move |track, t| {
                        track
                            .bg(lit(
                                crate::motion::mix(track_was, track_is, t),
                                crate::motion::mix(hover_was, hover_is, t),
                            ))
                            .border_color(crate::motion::mix(edge_was, edge_is, t))
                    },
                )
                .into_any_element(),
            false => switch.bg(lit(background, hover_is)).into_any_element(),
        }
    }
}
