//! What kind of song a song is, as the chips its page shows.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, SharedString, Window, div};
use ui::{ActiveTheme as _, Text};

/// A song's genres, moods and tags as a row of chips that wraps. A kind named twice, whatever
/// its case, shows once.
#[derive(IntoElement, Default)]
pub(crate) struct Chips {
    chips: Vec<SharedString>,
}

impl Chips {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Adds a chip for each of `chips` not shown already.
    pub(crate) fn with(mut self, chips: &[String]) -> Self {
        for chip in chips {
            let chip = chip.trim();
            let known = self
                .chips
                .iter()
                .any(|shown| shown.to_lowercase() == chip.to_lowercase());
            if !chip.is_empty() && !known {
                self.chips.push(SharedString::from(chip.to_owned()));
            }
        }
        self
    }

    /// Whether there is no chip to show.
    pub(crate) fn is_empty(&self) -> bool {
        self.chips.is_empty()
    }
}

impl RenderOnce for Chips {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let pad = theme.metrics.pad;
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(self.chips.into_iter().enumerate().map(|(index, chip)| {
                div()
                    .id(("song-chip", index))
                    .role(Role::Label)
                    .aria_value(chip.clone())
                    .flex_none()
                    .px(pad)
                    .py(pad / 4.)
                    .rounded_full()
                    .bg(theme.secondary)
                    .text_size(theme.text(Text::Small))
                    .child(chip)
            }))
    }
}
