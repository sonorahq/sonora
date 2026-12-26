//! Right-to-left mirroring, built only with the `mirrored-layout` feature. It is off by default,
//! since it needs `Window::set_layout_mirrored` from a gpui that has it, so this module is the
//! one place that names that API.

use gpui::{Styled, Window};

/// Lays `window` out the way the active language asks. Every window root calls it in `render`.
pub fn mirror(window: &mut Window) {
    icons::set_mirrored(i18n::mirrored());
    #[cfg(feature = "mirrored-layout")]
    window.set_layout_mirrored(i18n::mirrored());
    #[cfg(not(feature = "mirrored-layout"))]
    let _ = window;
}

/// For what reads left to right in every language: playback controls, timelines and whatever
/// places itself or measures the pointer by window coordinates.
pub trait KeepLeftToRight: Styled + Sized {
    fn keep_left_to_right(self) -> Self {
        #[cfg(feature = "mirrored-layout")]
        return self.left_to_right();
        #[cfg(not(feature = "mirrored-layout"))]
        self
    }
}

impl<T: Styled> KeepLeftToRight for T {}
