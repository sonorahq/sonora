use gpui::prelude::*;
use gpui::{AnyElement, App, Context, div};
use i18n::t;
use state::LyricCardFormat;
use ui::{ActiveTheme as _, TabBar};

use super::{Group, Row, SettingsView, Slot};

impl SettingsView {
    /// Settings alongside the card preview. The cover layout also shows its background colour.
    pub(super) fn lyric_card_groups(&self, cx: &App) -> Vec<Group> {
        let cover = self.settings.read(cx).lyric_card_format() == LyricCardFormat::Cover;
        vec![
            Group::untitled().rows(
                [Slot::LyricCardFormat]
                    .into_iter()
                    .chain(cover.then_some(Slot::LyricCardBackground)),
            ),
        ]
    }

    pub(super) fn lyric_card_format_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let choices = TabBar::segmented(
            "lyric-card-format",
            [
                (LyricCardFormat::Classic, t!("settings-lyric-card-format-1")),
                (LyricCardFormat::Cover, t!("settings-lyric-card-format-2")),
            ],
            self.settings.read(cx).lyric_card_format(),
            cx.listener(|this, format: &LyricCardFormat, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_lyric_card_format(*format, cx)
                });
            }),
        );
        Row::tabs(t!("settings-lyric-card-format"), choices)
            .detail(t!("settings-lyric-card-format-detail"))
            .into_any_element()
    }

    pub(super) fn lyric_card_background_row(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let color = self.settings.read(cx).lyric_card_background();
        let controls = div()
            .flex()
            .items_center()
            .gap(theme.metrics.pad)
            .child(
                div()
                    .flex_none()
                    .size(theme.metrics.control_small)
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(color),
            )
            .child(
                div()
                    .w(theme.metrics.cover)
                    .child(self.lyric_card_background.clone()),
            );
        Row::new(t!("settings-lyric-card-color"), controls)
            .detail(t!("settings-lyric-card-color-detail"))
            .into_any_element()
    }
}
