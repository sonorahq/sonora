use gpui::prelude::*;
use gpui::{App, SharedString};
use ui::{ActiveTheme as _, Button};

/// How strongly a chip that is on fills with the accent, at rest and under the pointer.
const CHIP_FILL: f32 = 0.24;
const CHIP_HOVER: f32 = 0.32;

/// The looks a button takes as a row of settings or of a list drawn like them, or as a chip
/// at the end of such a row.
pub(crate) trait RowButton: Sized {
    /// Makes the button a row that opens a page of its own, ending in a chevron. The whole row
    /// is the button, and a `detail` stands in muted text before the chevron.
    fn drill(self, cx: &App) -> Self;

    /// Makes the button a row that opens something outside Sonora, a page in the browser or a
    /// file, marked so.
    fn outward(self, cx: &App) -> Self;

    /// Makes the button a chip for one setting that turns on and off: its icon and short
    /// `label` in a grey button, washed with the accent while `on` and muted while off. A few stand side by side at the end of one row, so related switches share it.
    /// Screen readers hear a toggle button called `name`, the setting's full name, since the
    /// short label leans on the row's. A chip whose label is its full name passes `None`.
    fn chip(self, label: SharedString, name: Option<SharedString>, on: bool, cx: &App) -> Self;
}

impl RowButton for Button {
    fn drill(self, cx: &App) -> Self {
        whole(self, "icons/chevron-right.svg", cx)
    }

    fn outward(self, cx: &App) -> Self {
        whole(self, "icons/external-link.svg", cx)
    }

    fn chip(self, label: SharedString, name: Option<SharedString>, on: bool, cx: &App) -> Self {
        let theme = cx.theme();
        // a chip whose label already says it all is named by its label alone, so it is read once
        let name = name.filter(|name| *name != label);

        self.secondary()
            .small()
            .label(label)
            .when_some(name, |chip, name| chip.name(name))
            .toggled(on)
            .map(|chip| match on {
                true => chip.fill(
                    theme.primary.opacity(CHIP_FILL),
                    theme.primary.opacity(CHIP_HOVER),
                ),
                false => chip.quiet().tint(theme.muted_foreground),
            })
    }
}

/// A row that is one button from edge to edge, ending in `trailing`. Its hover reaches a little
/// past the column on both sides, so the label still lines up with the rows around it.
fn whole(button: Button, trailing: &'static str, cx: &App) -> Button {
    button
        .ghost()
        .row()
        .trailing(trailing)
        .h(cx.theme().metrics.list_row)
        .mx_neg_3()
        .px_3()
        .gap_3()
}
