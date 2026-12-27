//! The button under something folded that shows the rest of it.

use gpui::ElementId;
use gpui::prelude::*;
use i18n::t;
use ui::Button;

/// The small button under a list or a text that shows only its start: it offers all of it while
/// folded and less of it once `expanded`, which it also tells screen readers. The caller says
/// what a press does.
pub(crate) fn unfold(id: impl Into<ElementId>, expanded: bool) -> Button {
    Button::new(id)
        .label(match expanded {
            true => t!("common-show-less"),
            false => t!("common-show-all"),
        })
        .trailing(match expanded {
            true => "icons/chevron-up.svg",
            false => "icons/chevron-down.svg",
        })
        .small()
        .ghost()
        .row()
        .aria_expanded(expanded)
}
