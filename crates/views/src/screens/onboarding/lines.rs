//! Short lines of a page, each after its number or its icon.

use gpui::prelude::*;
use gpui::{App, Pixels, SharedString, Window, div, px, svg};
use ui::ActiveTheme as _;

use super::words::{Voice, Words};

/// How strong the ink of the numbers and icons is.
const FAINT: f32 = 0.6;
/// The boxes of a number and of an icon, and how far the words stand from them.
const NUMBER: Pixels = px(12.);
const ICON: Pixels = px(18.);
const HANG: Pixels = px(12.);

/// What stands before a line.
enum Mark {
    Number(usize),
    Icon(&'static str),
}

/// A list of lines that fill no more than `width`.
#[derive(IntoElement)]
pub(super) struct Lines {
    width: Pixels,
    lines: Vec<(Mark, &'static str)>,
}

impl Lines {
    /// Steps to follow in this order, from their Fluent keys.
    pub(super) fn numbered<const N: usize>(width: Pixels, keys: [&'static str; N]) -> Self {
        let lines = keys.into_iter().enumerate();
        Self {
            width,
            lines: lines
                .map(|(index, key)| (Mark::Number(index + 1), key))
                .collect(),
        }
    }

    /// Lines after an icon, from the icons and their Fluent keys.
    pub(super) fn marked<const N: usize>(
        width: Pixels,
        lines: [(&'static str, &'static str); N],
    ) -> Self {
        let lines = lines.into_iter();
        Self {
            width,
            lines: lines.map(|(icon, key)| (Mark::Icon(icon), key)).collect(),
        }
    }
}

impl RenderOnce for Lines {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ink = cx.theme().foreground;
        let voice = Voice::Line;
        let tall = voice.size(cx) * voice.leading();
        let lines = self.lines.into_iter().map(|(mark, key)| {
            let (side, mark) = match mark {
                Mark::Icon(icon) => (
                    ICON,
                    svg()
                        .path(icons::path(icon))
                        .size(ICON)
                        .text_color(ink)
                        .into_any_element(),
                ),
                Mark::Number(number) => (
                    NUMBER,
                    Words::new(SharedString::from(number.to_string()), voice, NUMBER)
                        .into_any_element(),
                ),
            };
            div()
                .flex()
                .items_start()
                .gap(HANG)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .w(side)
                        .h(tall)
                        .text_color(ink.opacity(FAINT))
                        .child(mark),
                )
                .child(Words::new(
                    i18n::translate(key),
                    voice,
                    self.width - side - HANG,
                ))
        });
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(lines)
    }
}
