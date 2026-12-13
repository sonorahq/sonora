use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Div, ElementId, SharedString, StyleRefinement, Window, div, svg};

use crate::metrics::Text;
use crate::theme::ActiveTheme as _;
use crate::tooltip::{Perch, Tipped as _};

/// A small info mark that shows its words in a tooltip the moment the pointer reaches it, for an
/// explanation that would crowd the screen written out. Screen readers hear it as an image named
/// by its words. `id` only has to be unique among its siblings.
#[derive(IntoElement)]
pub struct Hint {
    base: Div,
    id: ElementId,
    words: SharedString,
    warning: bool,
    perch: Perch,
}

impl Hint {
    pub fn new(id: impl Into<ElementId>, words: impl Into<SharedString>) -> Self {
        Self {
            base: div(),
            id: id.into(),
            words: words.into(),
            warning: false,
            perch: Perch::Below,
        }
    }

    /// Draws a warning mark in the error colour in place of the info mark, for a note about
    /// something else taking the setting beside it out of use.
    pub fn warning(mut self) -> Self {
        self.warning = true;
        self
    }

    /// Where the tooltip sits. Below the mark unless set.
    pub fn perch(mut self, perch: Perch) -> Self {
        self.perch = perch;
        self
    }
}

impl Styled for Hint {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Hint {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            mut base,
            id,
            words,
            warning,
            perch,
        } = self;
        let theme = cx.theme();
        let overrides = std::mem::take(base.style());
        let (icon, color) = match warning {
            true => ("icons/triangle-alert.svg", theme.status_error),
            false => ("icons/info.svg", theme.muted_foreground),
        };

        let mut hint = base.flex_none().flex().items_center().child(
            svg()
                .path(icons::path(icon))
                .size(theme.text(Text::Label))
                .text_color(color),
        );
        hint.style().refine(&overrides);
        hint.id(id)
            .role(Role::Image)
            .aria_label(words.clone())
            .tip_label(words, perch)
            .tooltip_show_delay(Duration::ZERO)
    }
}
