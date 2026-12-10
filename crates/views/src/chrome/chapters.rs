//! The Chapters panel of the right sidebar: the publisher's description of the episode playing
//! and the parts they marked in it, the current one picked out, each a click away. `state::Chapters` holds them, and
//! this only draws them.

use gpui::accesskit::Role;
use gpui::prelude::*;

use gpui::{Context, Entity, Render, SharedString, Window, div};
use i18n::t;
use state::Sonora;
use ui::{ActiveTheme as _, Glowing as _, Label, Text, snapped};

pub(crate) struct Chapters {
    chapters: Entity<state::Chapters>,
}

impl Chapters {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let sonora = Sonora::global(cx);
        let chapters = sonora.chapters.clone();
        let ticks = sonora.playback.read(cx).ticks().clone();
        cx.observe(&chapters, |_, _, cx| cx.notify()).detach();
        // the chapter playing is picked out, so the position moving redraws
        cx.observe(&ticks, |_, _, cx| cx.notify()).detach();
        Self { chapters }
    }
}

impl Render for Chapters {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(snapped(theme.metrics.header, window))
            .pl_4()
            .pr_2()
            .child(Label::new(t!("chapters-title")).eyebrow());
        let root = div()
            .id("chapters")
            .role(Role::Complementary)
            .aria_label(t!("chapters-title"))
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(header);

        let held = self.chapters.read(cx);
        let count = held.chapters().len();
        let description = held.description().map(|text| {
            div()
                .id("chapters-description")
                .role(Role::Paragraph)
                .aria_label(SharedString::from(text.to_owned()))
                .px_4()
                .pb_3()
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .child(text.to_owned())
        });
        // a long description scrolls with the chapters, or alone where there are none
        let scroll = div()
            .id("chapters-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(description);
        if count == 0 {
            return root.child(
                scroll.child(
                    Label::new(t!("chapters-empty"))
                        .vacant()
                        .spoken("chapters-empty")
                        .flex_1(),
                ),
            );
        }
        let current = held.current(cx);
        let rows = held.chapters().iter().enumerate().map(|(index, chapter)| {
            let playing = current == Some(index);
            let title = SharedString::from(chapter.title.clone());
            let start = ui::clock(chapter.start);
            let chapters = self.chapters.clone();
            div()
                .id(("chapter", index))
                .role(Role::ListItem)
                .aria_label(t!(
                    "chapters-row",
                    title = title.as_ref(),
                    start = start.as_ref()
                ))
                .aria_position_in_set(index + 1)
                .aria_size_of_set(count)
                .when(playing, |this| {
                    this.aria_description(t!("chapters-playing"))
                })
                .flex()
                .items_center()
                .gap_3()
                .min_h(theme.metrics.row)
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .cursor_pointer()
                .child(
                    div()
                        .flex_none()
                        .text_size(theme.text(Text::Small))
                        .text_color(match playing {
                            true => theme.primary,
                            false => theme.muted_foreground,
                        })
                        .child(start),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(match playing {
                            true => theme.primary,
                            false => theme.foreground,
                        })
                        .child(title),
                )
                .on_click(move |_, _, cx| {
                    chapters.update(cx, |chapters, cx| chapters.jump(index, cx));
                })
                .glowed(theme.secondary_hover)
        });

        root.child(
            scroll.child(
                div()
                    .id("chapters-list")
                    .role(Role::List)
                    .aria_label(t!("chapters-title"))
                    .flex()
                    .flex_col()
                    .p_2()
                    .children(rows),
            ),
        )
    }
}
