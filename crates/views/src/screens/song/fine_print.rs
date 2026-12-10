//! The small print at the foot of a song's page: what kind of song it is and the facts only a
//! few listeners look for.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, SharedString, Window, div};
use ui::{ActiveTheme as _, Label, Separator, Text};

use super::chips::Chips;

/// The foot of a song's page. Its chips stand first, where the page shows them nowhere above,
/// and under a rule the facts follow as one quiet line that wraps, each a name and its value,
/// with the copyright notice last. A page with none of it draws nothing.
#[derive(IntoElement, Default)]
pub(crate) struct FinePrint {
    chips: Chips,
    facts: Vec<(&'static str, SharedString, SharedString)>,
    notice: Option<SharedString>,
}

impl FinePrint {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Opens the foot with `chips`, for a page that shows them nowhere above.
    pub(crate) fn chips(mut self, chips: Chips) -> Self {
        self.chips = chips;
        self
    }

    /// Adds the fact `name` with its `value`, which screen readers reach under `id`. A fact the
    /// provider did not give is left out rather than shown as missing.
    pub(crate) fn fact(
        mut self,
        id: &'static str,
        name: SharedString,
        value: Option<SharedString>,
    ) -> Self {
        if let Some(value) = value {
            self.facts.push((id, name, value));
        }
        self
    }

    /// Ends the facts with the copyright `notice`.
    pub(crate) fn notice(mut self, notice: Option<SharedString>) -> Self {
        self.notice = notice;
        self
    }

    /// Whether there is nothing to print.
    pub(crate) fn is_empty(&self) -> bool {
        self.chips.is_empty() && self.facts.is_empty() && self.notice.is_none()
    }
}

impl RenderOnce for FinePrint {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let small = theme.text(Text::Small);
        let ruled = !self.facts.is_empty() || self.notice.is_some();

        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_5()
            .when(!self.chips.is_empty(), |this| this.child(self.chips))
            .when(ruled, |this| {
                this.child(Separator::horizontal()).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap_x_5()
                        .gap_y_1()
                        .text_size(small)
                        .text_color(theme.muted_foreground)
                        .children(self.facts.into_iter().map(|(id, name, value)| {
                            div()
                                .id(id)
                                .role(Role::Label)
                                .aria_value(SharedString::from(format!("{name}: {value}")))
                                .flex()
                                .flex_none()
                                .items_baseline()
                                .gap_1p5()
                                .child(name)
                                .child(div().text_color(theme.foreground).child(value))
                        }))
                        .children(
                            self.notice
                                .map(|notice| Label::new(notice).spoken("song-copyright")),
                        ),
                )
            })
    }
}
