use gpui::prelude::*;
use gpui::{App, ElementId, Entity, FontWeight, Pixels, SharedString, Window, div};
use ui::{ActiveTheme as _, Label, Text};

use crate::chrome::Toolbar;
use crate::shared::hero::tools_overhang;

/// The head of a page without a hero: its name, a fact about it and the page's
/// tools at the right end. `Page::pinned_head` keeps it over the page.
#[derive(IntoElement)]
pub(crate) struct PageHead {
    id: ElementId,
    title: SharedString,
    fact: Option<SharedString>,
    tools: Option<Entity<Toolbar>>,
}

impl PageHead {
    pub(crate) fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            fact: None,
            tools: None,
        }
    }

    /// How tall every page's head stands. It leaves the name as much room above and below as the
    /// page's inset leaves beside it, so the content starts right under the head.
    pub(crate) fn height(cx: &App) -> Pixels {
        let metrics = cx.theme().metrics;
        metrics.control + metrics.pad * 4.
    }

    /// A short muted fact after the name, such as how much the page holds.
    pub(crate) fn fact(mut self, fact: impl Into<SharedString>) -> Self {
        self.fact = Some(fact.into());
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Label::new(self.title).heading((self.id.clone(), "title"), 1)),
                    )
                    .children(self.fact.map(|fact| {
                        div()
                            .text_size(theme.text(Text::Label))
                            .text_color(theme.muted_foreground)
                            .child(Label::new(fact).spoken((self.id, "fact")))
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
