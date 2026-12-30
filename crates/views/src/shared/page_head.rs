use gpui::prelude::*;
use gpui::{AnyElement, App, ElementId, FontWeight, Pixels, SharedString, Window, div};
use ui::{ActiveTheme as _, Label, Text};

use crate::shared::hero::tools_overhang;

/// The head of a page without a hero: its name, a fact about it, whatever the caller puts after
/// that and the page's tools at the right end. `Page::pinned_head` keeps it over the page.
#[derive(IntoElement)]
pub(crate) struct PageHead {
    id: ElementId,
    title: SharedString,
    fact: Option<SharedString>,
    children: Vec<AnyElement>,
    tools: Option<AnyElement>,
}

impl PageHead {
    pub(crate) fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            fact: None,
            children: Vec::new(),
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

    pub(crate) fn tools(mut self, tools: impl IntoElement) -> Self {
        self.tools = Some(tools.into_any_element());
        self
    }
}

impl ParentElement for PageHead {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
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
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .children(self.children),
            )
            .children(self.tools.map(|tools| {
                div()
                    .min_w_0()
                    .mr(-tools_overhang(theme.metrics.control))
                    .child(tools)
            }))
    }
}
