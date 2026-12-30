use std::cell::RefCell;

use gpui::prelude::*;
use gpui::{App, ElementId, Hsla, SharedString, Svg, Transformation, Window, div, size, svg};

use crate::button::ICON;
use crate::motion::{Springs, Sprung};

/// How small a wave or a cross is as it starts out of the speaker's mouth, the middle of the icon.
const MOUTH: f32 = 0.5;
/// How close the spring comes to the shown loudness before it counts as landed.
const REST: f32 = 2e-3;

/// How loud the speaker looks. The order is the one the icon moves through, so a mute draws the
/// waves back in before it crosses the speaker out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loudness {
    Muted,
    /// The speaker alone.
    Low,
    /// One wave.
    Medium,
    /// Two waves.
    High,
}

impl Loudness {
    /// Where the icon rests on its way from crossed out at -1 to a second wave at 2.
    fn place(self) -> f32 {
        match self {
            Self::Muted => -1.,
            Self::Low => 0.,
            Self::Medium => 1.,
            Self::High => 2.,
        }
    }
}

/// The speaker icon of a volume control, as large and in the same colour as the icon of the
/// button it sits in. The speaker stands still while its waves and its cross come and go around
/// it, and it is drawn from the active icon pack's own parts. It says nothing to screen readers,
/// so the button around it carries the name.
#[derive(IntoElement)]
pub struct Speaker {
    id: ElementId,
    loudness: Loudness,
}

impl Speaker {
    pub fn new(id: impl Into<ElementId>, loudness: Loudness) -> Self {
        Self {
            id: id.into(),
            loudness,
        }
    }
}

impl RenderOnce for Speaker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let target = self.loudness.place();
        let place = window.use_keyed_state(self.id, cx, |_, _| RefCell::new(Sprung::at(target)));
        let at = place
            .read(cx)
            .borrow_mut()
            .follow(target, Springs::SPEAKER, REST, window, cx);

        let color = window.text_style().color;
        let near = at.clamp(0., 1.);
        let far = (at - 1.).clamp(0., 1.);
        let crossed = (-at).clamp(0., 1.);
        // A pack whose cross runs over the speaker brings a speaker with a gap for it.
        let struck = icons::active().icon("volume-struck").is_some();

        div()
            .relative()
            .flex_none()
            .size(ICON)
            .child(part(
                "icons/volume.svg",
                color,
                match struck {
                    true => (1. - crossed) * 2.,
                    false => 1.,
                },
            ))
            .children((near > 0.).then(|| emerging("icons/volume-near.svg", color, near)))
            .children((far > 0.).then(|| emerging("icons/volume-far.svg", color, far)))
            .when(crossed > 0., |this| match struck {
                // The two speakers share most of their strokes, so each fades over its own half
                // and one of them is always whole.
                true => this
                    .child(part("icons/volume-struck.svg", color, crossed * 2.))
                    .child(drawn("icons/volume-cross.svg", color, crossed)),
                false => this.child(emerging("icons/volume-cross.svg", color, crossed)),
            })
    }
}

/// One layer of the icon, `presence` of the way to solid.
fn part(path: &'static str, color: Hsla, presence: f32) -> Svg {
    svg()
        .path(icons::path(SharedString::new_static(path)))
        .absolute()
        .top_0()
        .left_0()
        .size(ICON)
        .text_color(color.opacity(presence.clamp(0., 1.)))
}

/// A layer growing out of the speaker's mouth, `presence` of the way to its place.
fn emerging(path: &'static str, color: Hsla, presence: f32) -> Svg {
    let scale = MOUTH + (1. - MOUTH) * presence;
    part(path, color, presence).with_transformation(Transformation::scale(size(scale, scale)))
}

/// A stroke from the top right corner to the bottom left one, drawn `presence` of the way.
fn drawn(path: &'static str, color: Hsla, presence: f32) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .right_0()
        .size(ICON * presence)
        .overflow_hidden()
        .child(part(path, color, 1.).left_auto().right_0())
}
