//! The narrower column of a song's page: one framed panel for who made the song, what the
//! listener has to do with it and who plays it the most.

use gpui::prelude::*;
use gpui::{AnyElement, App, ElementId, SharedString, Window, div};
use ui::{ActiveTheme as _, Label, Smooth as _};

/// The side panel of a song's page. Its sections stand under small headings inside one frame,
/// a line between each two, so the column reads as one quiet thing beside the sections that
/// lead the page under their large titles.
#[derive(IntoElement)]
pub(crate) struct Rail {
    sections: Vec<AnyElement>,
}

impl Rail {
    /// The panel holding those of `sections` the song has anything for.
    pub(crate) fn new(sections: impl IntoIterator<Item = Option<AnyElement>>) -> Self {
        Self {
            sections: sections.into_iter().flatten().collect(),
        }
    }

    /// Whether the song has nothing for any section, so the panel is left out.
    pub(crate) fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }

    /// The small heading one of the panel's sections stands under, reached by screen readers
    /// as `id`.
    pub(crate) fn head(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
    ) -> impl IntoElement {
        Label::new(title).eyebrow().heading(id, 2)
    }
}

impl RenderOnce for Rail {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .smooth(theme.radius)
            .border_1()
            .border_color(theme.border)
            .children(
                self.sections
                    .into_iter()
                    .enumerate()
                    .map(|(place, section)| {
                        div()
                            .min_w_0()
                            .p_4()
                            .when(place > 0, |this| {
                                this.border_t_1().border_color(theme.border)
                            })
                            .child(section)
                    }),
            )
    }
}
