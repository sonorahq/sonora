//! The customize page as the setup offers it to try. The bars can be arranged as usual, and
//! everything else in them rests, so nothing leads out of the setup by accident.

use gpui::prelude::*;
use gpui::{App, Global, div};

/// How strongly the resting parts of the bars show.
const RESTING: f32 = 0.35;

/// Where a listener stands who tries the customize page from the setup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Trial {
    /// Nobody tries it. The page, if it shows, was opened from the app.
    #[default]
    Off,
    /// The bars are being arranged.
    On,
    /// The listener is done, and the page stays until the setup covers it.
    Over,
}

impl Global for Trial {}

impl Trial {
    pub(crate) fn of(cx: &App) -> Self {
        cx.try_global().copied().unwrap_or_default()
    }

    /// Moves everybody to this stage. Those who observe the global hear of it.
    pub(crate) fn begin(self, cx: &mut App) {
        if Self::of(cx) != self {
            cx.set_global(self);
        }
    }
}

/// A part of a bar that no slot holds.
pub(crate) trait Rests: Styled + ParentElement + Sized {
    /// Dims the part and keeps the pointer off it while a [`Trial`] lasts. It has to come after
    /// the last child.
    fn rests(self, cx: &App) -> Self {
        if Trial::of(cx) == Trial::Off {
            return self;
        }
        let shown = super::revealed(cx).min(1.);
        self.relative()
            .opacity(1. - (1. - RESTING) * shown)
            .child(div().absolute().inset_0().occlude())
    }
}

impl<E: Styled + ParentElement> Rests for E {}
