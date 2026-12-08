use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use gpui::accesskit::{Role, Toggled};
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, FontWeight, Image, Pixels, ScrollHandle, SharedString, Task, Window,
    canvas, div, img,
};
use i18n::t;
use music::{Lyrics, Track};
use state::{Io, Outcome, Sonora, Toasts};
use ui::{
    ActiveTheme as _, Artwork, Button, Dismiss, FORM_CONTEXT, Label, Modal, ModalFocus, NextField,
    PreviousField, Scrollbar, Scroller, Text,
};

use crate::chrome::Chrome;
use crate::shared::lyric_card::LINE_LIMIT as LIMIT;
use crate::shared::{local::save_path, lyric_card as picture};

use super::PanelHeader;
use super::sheet::{VERSE_PADDING, VERSE_SIDE_PADDING, lyrics_scale};
use super::verse::{
    active_verse_size, has_right_to_left, lyrics_parts, lyrics_wrap_rows, plain_lyrics_size,
    reads_right_to_left, verse_gap, verse_sizes,
};

const MODAL: &str = "lyric-card";

type Close = Box<dyn Fn(&mut App)>;

/// A reading view of the song at the time Share was pressed, with a selection and PNG preview.
pub(super) struct LyricCard {
    track: Track,
    lines: Vec<SharedString>,
    plain: bool,
    mirrored: bool,
    titled: bool,
    bar: Entity<Scrollbar>,
    selected: BTreeSet<usize>,
    image: Option<Arc<Image>>,
    generating: Option<Task<()>>,
    panel_focus: ModalFocus,
    focus: ModalFocus,
    close: Close,
}

impl LyricCard {
    pub(super) fn new(
        track: Track,
        lyrics: &Lyrics,
        position: Duration,
        titled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        close: impl Fn(&mut App) + 'static,
    ) -> Self {
        let (lines, start) = selection_lines(lyrics, position);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_top_of_item(start.saturating_sub(1));
        let entity = cx.entity_id();
        let bar = cx.new(|_| Scrollbar::new(scroll).watching(entity));
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let mut panel_focus = ModalFocus::new(cx);
        panel_focus.enter(window, cx);
        Self {
            track,
            lines,
            plain: matches!(lyrics, Lyrics::Plain { .. }),
            mirrored: reads_right_to_left(lyrics),
            titled,
            bar,
            selected: BTreeSet::new(),
            image: None,
            generating: None,
            panel_focus,
            focus: ModalFocus::new(cx),
            close: Box::new(close),
        }
    }

    pub(super) fn scrollbar_active(&self, cx: &App) -> bool {
        self.bar.read(cx).hovered()
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel_focus.release(window, cx);
        (self.close)(cx);
    }

    fn dismiss_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.image = None;
        self.focus.release(window, cx);
        cx.notify();
    }

    /// Toggles a line without exceeding the selection limit. The set keeps song order.
    fn toggle(&mut self, line: usize, cx: &mut Context<Self>) {
        if self.generating.is_none() && toggle(&mut self.selected, line) {
            cx.notify();
        }
    }

    fn excerpt(&self) -> String {
        self.selected
            .iter()
            .map(|&line| self.lines[line].as_ref())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Renders the exact PNG that both export actions will use.
    fn preview(&mut self, signature: SharedString, window: &Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() || self.generating.is_some() {
            return;
        }
        let track = self.track.clone();
        let excerpt = self.excerpt();
        let settings = Sonora::global(cx).settings.read(cx);
        let format = settings.lyric_card_format();
        let lyric_background = settings.lyric_card_background();
        let cover = track.cover.as_ref().map(|url| {
            let load = Artwork::export_frame(url.clone().into(), picture::cover_edge(format), cx);
            Io::global(cx).spawn(load)
        });
        let background = cx.background_executor().clone();
        self.generating = Some(cx.spawn_in(window, async move |this, cx| {
            let cover = match cover {
                Some(cover) => match cover.await {
                    Ok(Ok(cover)) => Some(cover),
                    Ok(Err(error)) => {
                        log::debug!("lyrics: cannot load card artwork: {error:#}");
                        None
                    }
                    Err(error) => {
                        log::debug!("lyrics: card artwork task stopped: {error:#}");
                        None
                    }
                },
                None => None,
            };
            let result = background
                .spawn(async move {
                    picture::render(
                        &track.name,
                        &track.artists,
                        &excerpt,
                        &signature,
                        cover,
                        format,
                        lyric_background,
                    )
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.generating = None;
                match result {
                    Ok(image) => {
                        Modal::rewind(MODAL, cx);
                        this.image = Some(Arc::new(image));
                        this.focus.take_own(window, cx);
                    }
                    Err(picture::Error::TooLong) => {
                        Toasts::show(Outcome::Failed, "toast-lyrics-card-too-long", cx);
                    }
                    Err(picture::Error::Encode(error)) => {
                        log::warn!("lyrics: cannot encode a card: {error:#}");
                        Toasts::show(Outcome::Failed, "toast-lyrics-card-failed", cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn copy(image: Arc<Image>, cx: &mut App) {
        let copying = cx.background_spawn(async move { picture::copy(&image) });
        cx.spawn(async move |cx| {
            let result = copying.await;
            cx.update(|cx| match result {
                Ok(()) => Toasts::show(Outcome::Done, "toast-lyrics-card-copied", cx),
                Err(error) => {
                    log::warn!("lyrics: cannot copy the card: {error:#}");
                    Toasts::show(Outcome::Failed, "toast-lyrics-card-copy-failed", cx);
                }
            });
        })
        .detach();
    }

    fn save(image: Arc<Image>, cx: &mut App) {
        save_path(
            "Sonora.png",
            "lyrics",
            move |path, cx| {
                let saving = cx.background_spawn(async move { picture::save(&image, &path) });
                cx.spawn(async move |cx| {
                    let result = saving.await;
                    cx.update(|cx| match result {
                        Ok(()) => Toasts::show(Outcome::Done, "toast-lyrics-card-saved", cx),
                        Err(error) => {
                            log::warn!("lyrics: cannot save the card: {error:#}");
                            Toasts::show(Outcome::Failed, "toast-lyrics-card-failed", cx);
                        }
                    });
                })
                .detach();
            },
            cx,
        );
    }
    /// Shows the exported image while the selection and its scroll position stay in the panel.
    fn preview_modal(&self, image: Arc<Image>, cx: &mut Context<Self>) -> Modal {
        let theme = *cx.theme();
        let excerpt = self.excerpt();
        let label = t!(
            "lyrics-card-image",
            title = self.track.name.as_str(),
            artist = self.track.artists.as_ref(),
            lyrics = excerpt.as_str()
        );
        Modal::new(MODAL, t!("lyrics-card-share"))
            .focus(self.focus.handle())
            .close_button()
            .on_dismiss(cx.listener(|this, _, window, cx| this.dismiss_preview(window, cx)))
            .child(
                img(image.clone())
                    .id("lyric-card-image")
                    .role(Role::Image)
                    .aria_label(label)
                    .w_full()
                    .aspect_ratio(1.)
                    .rounded(theme.radius),
            )
            .action(
                Button::new("lyric-card-back")
                    .label(t!("nav-back"))
                    .tab_index(0)
                    .on_click(cx.listener(|this, _, window, cx| this.dismiss_preview(window, cx))),
            )
            .action(
                Button::new("lyric-card-copy")
                    .label(t!("lyrics-card-copy"))
                    .tab_index(0)
                    .on_click({
                        let image = image.clone();
                        move |_, _, cx| Self::copy(image.clone(), cx)
                    }),
            )
            .action(
                Button::new("lyric-card-save")
                    .primary()
                    .label(t!("lyrics-card-save"))
                    .tab_index(0)
                    .on_click(move |_, _, cx| Self::save(image.clone(), cx)),
            )
    }
}

impl Render for LyricCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let settings = Sonora::global(cx).settings.read(cx);
        let scale = lyrics_scale(settings, self.titled, window);
        let (verse, lane) = verse_sizes(self.titled, scale, &theme);
        let size = match self.plain {
            true => plain_lyrics_size(lane),
            false => verse,
        };
        let line_height = match self.plain {
            true => size * ui::LEADING,
            false => active_verse_size(verse) * ui::LEADING,
        };
        let sheet_pad = theme.metrics.pad * 0.75;
        let verse_pad = verse * VERSE_SIDE_PADDING;
        let width = self.bar.read(cx).scroll().bounds().size.width;
        let wrap_width = width - (sheet_pad + verse_pad) * 2.;
        let bottom = match self.titled {
            true => Chrome::bottom(cx),
            false => Pixels::ZERO,
        };
        let generating = self.generating.is_some();
        let signature = t!("lyrics-card-signature");
        let count = t!(
            "lyrics-card-limit",
            limit = LIMIT,
            count = self.selected.len()
        );
        let selectable = self.lines.iter().filter(|line| !line.is_empty()).count();
        let mut place = 0;
        let rows: Vec<_> = self
            .lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                if line.is_empty() {
                    return div().w_full().h(verse_gap(verse)).into_any_element();
                }
                place += 1;
                let selected = self.selected.contains(&index);
                let enabled = !generating && (selected || self.selected.len() < LIMIT);
                // GPUI's normal wrapper assumes glyphs progress to the right.
                let wrapped = (wrap_width > Pixels::ZERO && has_right_to_left(line))
                    .then(|| lyrics_wrap_rows(&lyrics_parts(line, None), size, wrap_width, window))
                    .flatten();
                div()
                    .id(("lyric-card-line", index))
                    .role(Role::Button)
                    .aria_label(t!("lyrics-card-line", line = line.as_ref()))
                    .aria_toggled(Toggled::from(selected))
                    .aria_position_in_set(place)
                    .aria_size_of_set(selectable)
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w_full()
                    .min_w_0()
                    .px(verse_pad)
                    .py(verse * VERSE_PADDING)
                    .rounded(theme.radius)
                    .whitespace_normal()
                    .when(self.mirrored, |row| row.text_right())
                    .when(!enabled, |row| row.text_color(theme.muted_foreground))
                    .when(enabled, |row| {
                        row.tab_index(0)
                            .cursor_pointer()
                            .when(!selected, |row| {
                                row.hover(|style| style.bg(theme.table_hover))
                            })
                            .focus_visible(|style| style.underline())
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)))
                    })
                    .when(selected, |row| {
                        row.bg(theme.primary).text_color(theme.primary_foreground)
                    })
                    .map(|row| match wrapped {
                        Some(wrapped) => row.children(
                            wrapped
                                .text
                                .into_iter()
                                .map(|text| div().whitespace_nowrap().child(text)),
                        ),
                        None => row.child(line.clone()),
                    })
                    .into_any_element()
            })
            .collect();
        let preview = self
            .image
            .clone()
            .map(|image| self.preview_modal(image, cx));

        div()
            .id("lyric-card-panel")
            .key_context(FORM_CONTEXT)
            .track_focus(self.panel_focus.handle())
            .on_action(|_: &NextField, window, cx| {
                window.focus_next(cx);
                cx.stop_propagation();
            })
            .on_action(|_: &PreviousField, window, cx| {
                window.focus_prev(cx);
                cx.stop_propagation();
            })
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                cx.stop_propagation();
                this.close(window, cx);
            }))
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .when(self.titled, |panel| {
                panel.child(PanelHeader::new("lyrics-card-share"))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Scroller::new("lyric-card-verses", &self.bar)
                            .flex()
                            .flex_col()
                            .gap(if self.plain {
                                theme.metrics.pad
                            } else {
                                verse_gap(verse)
                            })
                            .p(sheet_pad)
                            .text_size(size)
                            .line_height(line_height)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .children(rows),
                    )
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                if bounds.size.width != width && !bounds.is_empty() {
                                    window.request_animation_frame();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .gap(theme.metrics.pad)
                    .border_t_1()
                    .border_color(theme.border)
                    .px(theme.metrics.inset)
                    .pt(theme.metrics.pad)
                    .pb(theme.metrics.pad + bottom)
                    .child(
                        Label::new(count)
                            .spoken("lyric-card-count")
                            .text_size(theme.text(Text::Small)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(theme.metrics.pad)
                            .child(
                                Button::new("lyric-card-cancel")
                                    .label(t!("common-cancel"))
                                    .tab_index(0)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.close(window, cx)),
                                    ),
                            )
                            .child(
                                Button::new("lyric-card-preview")
                                    .primary()
                                    .label(match generating {
                                        true => t!("lyrics-card-making"),
                                        false => t!("lyrics-card-preview"),
                                    })
                                    .disabled(self.selected.is_empty() || generating)
                                    .tab_index(0)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.preview(signature.clone(), window, cx);
                                    })),
                            ),
                    ),
            )
            .children(preview)
    }
}

/// Keeps stanza breaks and timed row indices intact while choosing where reading starts.
fn selection_lines(lyrics: &Lyrics, position: Duration) -> (Vec<SharedString>, usize) {
    let text = |line: &str| SharedString::from(line.trim());
    match lyrics {
        Lyrics::Plain { text: lyrics, .. } => (lyrics.lines().map(text).collect(), 0),
        Lyrics::Synced { lines } => (
            lines.iter().map(|line| text(&line.text)).collect(),
            lyrics::active(lines, position).unwrap_or_default(),
        ),
    }
}

fn toggle(selected: &mut BTreeSet<usize>, line: usize) -> bool {
    selected.remove(&line) || (selected.len() < LIMIT && selected.insert(line))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_limited_and_keeps_song_order() {
        let mut selected = BTreeSet::new();
        for line in [9, 2, 5, 1] {
            assert!(toggle(&mut selected, line));
        }
        assert!(!toggle(&mut selected, 3));
        assert!(toggle(&mut selected, 5));
        assert!(toggle(&mut selected, 3));
        assert_eq!(selected.into_iter().collect::<Vec<_>>(), [1, 2, 3, 9]);
    }

    #[test]
    fn selection_shows_the_whole_sheet_and_starts_near_playback() {
        let plain = Lyrics::Plain {
            text: "First verse\n\nLast verse".into(),
            romanized: None,
        };
        let (lines, start) = selection_lines(&plain, Duration::ZERO);
        assert_eq!(
            lines,
            ["First verse", "", "Last verse"].map(SharedString::from)
        );
        assert_eq!(start, 0);

        let timed = Lyrics::Synced {
            lines: [
                music::LyricsLine {
                    start: Duration::from_secs(5),
                    text: "First verse".into(),
                    ..Default::default()
                },
                music::LyricsLine {
                    start: Duration::from_secs(15),
                    text: "Last verse".into(),
                    ..Default::default()
                },
            ]
            .into(),
        };
        let (lines, start) = selection_lines(&timed, Duration::from_secs(16));
        assert_eq!(lines, ["First verse", "Last verse"].map(SharedString::from));
        assert_eq!(start, 1);
    }
}
