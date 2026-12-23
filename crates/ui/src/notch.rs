use gpui::{Pixels, ScrollDelta, ScrollEvent, Window};

/// How many lines one wheel notch scrolls, so a notch is one step on every platform.
#[cfg(target_os = "macos")]
const LINES_PER_NOTCH: f32 = 1.;
#[cfg(not(target_os = "macos"))]
const LINES_PER_NOTCH: f32 = 3.;

/// Reads a wheel or touchpad scroll as notches, for a control that steps rather than scrolls,
/// such as a slider.
pub trait Notches {
    /// How many notches the scroll turns up, in fractions of one for a touchpad, which turns one
    /// for every `travel` it moves. Up is the wheel rolled away or the fingers moved up, whichever
    /// way the platform scrolls pages, so under natural scrolling the control still moves with
    /// the fingers.
    fn notches(&self, travel: Pixels) -> f32;
}

impl Notches for ScrollEvent {
    fn notches(&self, travel: Pixels) -> f32 {
        let notches = match self.delta {
            ScrollDelta::Lines(delta) => delta.y / LINES_PER_NOTCH,
            ScrollDelta::Pixels(delta) => delta.y / travel,
            // Windows set to scroll a screen at a time turns one page for every notch.
            ScrollDelta::Pages(delta) => delta.y,
        };
        match self.inverted {
            true => -notches,
            false => notches,
        }
    }
}

/// How far one wheel notch scrolls a page in `window`, for a control that a touchpad should
/// turn at the pace it scrolls pages.
pub fn notch_travel(window: &Window) -> Pixels {
    window.line_height() * LINES_PER_NOTCH
}

#[cfg(test)]
mod tests {
    use gpui::{point, px};

    use super::*;

    fn scroll(delta: ScrollDelta, inverted: bool) -> ScrollEvent {
        ScrollEvent {
            delta,
            inverted,
            ..ScrollEvent::default()
        }
    }

    #[test]
    fn a_wheel_notch_turns_one_and_a_touchpad_turns_by_its_travel() {
        let notch = scroll(ScrollDelta::Lines(point(0., LINES_PER_NOTCH)), false);
        assert_eq!(notch.notches(px(60.)), 1.);
        let fingers = scroll(ScrollDelta::Pixels(point(px(0.), px(15.))), false);
        assert_eq!(fingers.notches(px(60.)), 0.25);
    }

    #[test]
    fn natural_scrolling_still_turns_up_with_the_fingers() {
        // Fingers moving up under natural scrolling scroll the page toward its end, a negative
        // delta, yet the control turns up just as it does for the wheel rolled away.
        let fingers = scroll(ScrollDelta::Pixels(point(px(0.), px(-30.))), true);
        assert_eq!(fingers.notches(px(60.)), 0.5);
        let wheel = scroll(ScrollDelta::Lines(point(0., -LINES_PER_NOTCH)), true);
        assert_eq!(wheel.notches(px(60.)), 1.);
    }
}
