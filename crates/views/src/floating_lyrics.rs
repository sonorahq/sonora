use gpui::prelude::*;
use gpui::{
    Context, Entity, FocusHandle, MouseButton, Pixels, Size, Window, WindowControlArea, div, size,
};
use i18n::t;
use input::{CloseWindow, MinimizeWindow, ZoomWindow};
use state::{Playback, SideTab, Sonora};
use ui::{ActiveTheme as _, Button};

use crate::chrome::Aside;

/// A compact lyrics window sharing the main player's selected sheet and clock.
pub struct FloatingLyrics {
    focus: FocusHandle,
    aside: Entity<Aside>,
    playback: Entity<Playback>,
    grabbed: bool,
    single_line: bool,
}

impl FloatingLyrics {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let sonora = Sonora::global(cx);
        let playback = sonora.playback.clone();
        let queue = sonora.queue.clone();
        let settings = sonora.settings.clone();
        let lyrics = sonora.lyrics.clone();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        cx.observe(&queue, |_, _, cx| cx.notify()).detach();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        cx.observe(&lyrics, |_, _, cx| {
            cx.notify();
        })
        .detach();
        let aside = cx.new(|cx| {
            let mut aside = Aside::new(queue.clone(), playback.clone(), SideTab::Lyrics, cx);
            aside.compact(3);
            aside
        });
        Self {
            focus,
            aside,
            playback,
            grabbed: false,
            single_line: false,
        }
    }

    /// A locked footprint: one header plus one or three lyric rows, scaled with the theme.
    pub fn window_size(theme: &ui::Theme, single_line: bool) -> Size<Pixels> {
        size(
            theme.metrics.control * 12.,
            theme.metrics.control_small
                * match single_line {
                    true => 2.,
                    false => 4.,
                },
        )
    }
}

impl Render for FloatingLyrics {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        window.set_rem_size(theme.font_size);
        let footprint = Self::window_size(&theme, self.single_line);
        if window.viewport_size() != footprint {
            window.resize(footprint);
        }
        let title = self
            .playback
            .read(cx)
            .track()
            .map(|track| match track.artists.is_empty() {
                true => track.name.clone(),
                false => format!("{} - {}", track.artists, track.name),
            })
            .unwrap_or_else(|| t!("floating-lyrics-title").to_string());
        window.set_window_title(&title);

        let root = div()
            .id("floating-lyrics")
            .role(gpui::accesskit::Role::Window)
            .aria_label(t!("floating-lyrics-title"))
            .track_focus(&self.focus)
            .key_context("FloatingLyrics")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font(crate::root::ui_font(
                Sonora::global(cx).settings.read(cx).font(),
                i18n::language() == i18n::Language::Persian,
            ))
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, _, _| {})
            .on_action(cx.listener(|this, _: &ui::SelectNext, _, cx| {
                this.aside
                    .update(cx, |aside, cx| aside.scroll_compact(true, cx));
            }))
            .on_action(cx.listener(|this, _: &ui::SelectPrevious, _, cx| {
                this.aside
                    .update(cx, |aside, cx| aside.scroll_compact(false, cx));
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .px_3()
                    .h(theme.metrics.control_small)
                    .bg(theme.sidebar)
                    .text_color(theme.muted_foreground)
                    .text_size(theme.text(ui::Text::Small))
                    .child(
                        ui::spoken("floating-lyrics-track", title)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .window_control_area(WindowControlArea::Drag)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, _| this.grabbed = true),
                            )
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, _| this.grabbed = false),
                            )
                            .on_mouse_down_out(cx.listener(|this, _, _, _| this.grabbed = false))
                            .on_mouse_move(cx.listener(|this, _, window, _| {
                                if std::mem::take(&mut this.grabbed) {
                                    window.start_window_move();
                                }
                            })),
                    )
                    .child(
                        Button::new("floating-lyrics-lines")
                            .ghost()
                            .small()
                            .icon(match self.single_line {
                                true => "icons/list.svg",
                                false => "icons/minus.svg",
                            })
                            .tooltip("floating-lyrics-lines")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.single_line = !this.single_line;
                                let rows = match this.single_line {
                                    true => 1,
                                    false => 3,
                                };
                                this.aside.update(cx, |aside, cx| {
                                    aside.compact(rows);
                                    cx.notify();
                                });
                                window.resize(Self::window_size(cx.theme(), this.single_line));
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("close-floating-lyrics")
                            .ghost()
                            .small()
                            .icon("icons/x.svg")
                            .tooltip("floating-lyrics-close")
                            .on_click(|_, window, _| window.remove_window()),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .px_1()
                    .child(self.aside.clone()),
            );
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let root = root.child(ui::WindowFrame::new());
        root
    }
}
