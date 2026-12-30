use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt as _, App, Div, Interactivity, Pixels, SharedString, StyleRefinement,
    Window, div, ease_in_out, svg,
};

use crate::motion;
use crate::smooth::Smooth as _;
use crate::theme::ActiveTheme as _;

const PULSE: Duration = Duration::from_millis(1400);
/// How many times a second the pulse redraws. Its opacity moves too little per frame to tell
/// 30 Hz from the display's rate, and every redraw renders the page that waits for data.
const PULSE_RATE: f32 = 30.;
/// How large an icon stands inside its circle, as a share of the circle's side.
const GLYPH: f32 = 0.42;

#[derive(IntoElement)]
pub struct Skeleton {
    base: Div,
    circle: bool,
}

impl Default for Skeleton {
    fn default() -> Self {
        Self::new()
    }
}

impl Skeleton {
    #[track_caller]
    pub fn new() -> Self {
        Self {
            base: div(),
            circle: false,
        }
    }

    pub fn circle(mut self) -> Self {
        self.circle = true;
        self
    }
}

impl Styled for Skeleton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Skeleton {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl RenderOnce for Skeleton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { mut base, circle } = self;
        let theme = cx.theme();
        let overrides = std::mem::take(base.style());

        let mut skeleton = base.bg(theme.muted).when_else(
            circle,
            |this| this.rounded_full(),
            |this| this.smooth(theme.radius),
        );
        skeleton.style().refine(&overrides);

        // With motion reduced the skeleton stands still where the pulse starts, and asks for no
        // frames at all.
        match motion::animates(cx) {
            true => skeleton
                .with_animation(
                    "skeleton",
                    // Synced steps keep every skeleton on one clock, so a page full of them wakes
                    // once per step rather than once for each.
                    Animation::new(PULSE)
                        .repeat_synced()
                        .with_steps((PULSE.as_secs_f32() * PULSE_RATE).round() as usize)
                        .with_easing(ease_in_out),
                    |this, delta| this.opacity(pulse(delta)),
                )
                .into_any_element(),
            false => skeleton.opacity(pulse(0.)).into_any_element(),
        }
    }
}

#[derive(IntoElement)]
pub struct Initials {
    base: Div,
    name: SharedString,
    icon: Option<SharedString>,
    size: Pixels,
}

impl Initials {
    #[track_caller]
    pub fn new(name: impl Into<SharedString>, size: Pixels) -> Self {
        Self {
            base: div(),
            name: name.into(),
            icon: None,
            size,
        }
    }

    /// Draws `icon`, spelled `"icons/<name>.svg"`, in place of the letters, for a profile that
    /// stands for something other than a person.
    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }
}

impl Styled for Initials {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Initials {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl RenderOnce for Initials {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            mut base,
            name,
            icon,
            size,
        } = self;
        let letters = name
            .split_whitespace()
            .filter_map(|word| word.chars().next())
            .take(2)
            .collect::<String>()
            .to_uppercase();

        let theme = cx.theme();
        let overrides = std::mem::take(base.style());

        let mut initials = base
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size)
            .rounded_full()
            .bg(theme.secondary)
            .text_size(size * 0.34)
            .text_color(theme.muted_foreground)
            .map(|this| match icon {
                Some(icon) => this.child(
                    svg()
                        .path(icons::path(&icon))
                        .size(size * GLYPH)
                        .text_color(theme.muted_foreground),
                ),
                None => this.child(letters),
            });
        initials.style().refine(&overrides);
        initials
    }
}

/// How opaque a skeleton stands `delta` of the way through its pulse.
fn pulse(delta: f32) -> f32 {
    let fade = 1. - (delta * std::f32::consts::TAU).cos().abs() * 0.5;
    0.4 + fade * 0.3
}
