use gpui::prelude::*;
use gpui::{App, ElementId, Entity, Pixels, SharedString, Window, div};
use ui::{ActiveTheme as _, Emphasis, Emphasized as _, Label, Text};

use crate::chrome::Toolbar;
use crate::shared::hero::tools_overhang;

/// The head of a page without a hero: its name, how much it holds and the page's
/// tools at the right end. `Page::pinned_head` keeps it over the page.
#[derive(IntoElement)]
pub(crate) struct PageHead {
    id: ElementId,
    title: SharedString,
    count: Option<(usize, SharedString)>,
    tools: Option<Entity<Toolbar>>,
}

impl PageHead {
    pub(crate) fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            count: None,
            tools: None,
        }
    }

    /// How tall every page's head stands. It leaves the name as much room above and below as the
    /// page's inset leaves beside it, so the content starts right under the head.
    pub(crate) fn height(cx: &App) -> Pixels {
        let metrics = cx.theme().metrics;
        metrics.control + metrics.pad * 4.
    }

    /// How much the page holds, as a bare number after the name, which already says of what.
    /// Screen readers hear `said` instead.
    pub(crate) fn count(mut self, count: usize, said: impl Into<SharedString>) -> Self {
        self.count = Some((count, said.into()));
        self
    }

    pub(crate) fn tools(mut self, tools: Entity<Toolbar>) -> Self {
        self.tools = Some(tools);
        self
    }
}

impl RenderOnce for PageHead {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        div()
            .size_full()
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_baseline()
                    .gap_3()
                    .child(
                        div()
                            .text_size(theme.text(Text::Title))
                            .emphasis(Emphasis::Title)
                            .child(Label::new(self.title).heading((self.id.clone(), "title"), 1)),
                    )
                    .children(self.count.map(|(count, said)| {
                        div()
                            .text_size(theme.text(Text::Label))
                            .emphasis(Emphasis::Tag)
                            .text_color(theme.muted_foreground)
                            .child(
                                Label::new(count.to_string())
                                    .spoken((self.id, "count"))
                                    .said(said),
                            )
                    })),
            )
            .children(self.tools.map(|tools| {
                let room = tools.read(cx).room();
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .justify_end()
                    .mr(-tools_overhang(theme.metrics.control))
                    .child(tools)
                    .child(room)
            }))
    }
}
