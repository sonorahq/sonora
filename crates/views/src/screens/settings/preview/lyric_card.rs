use std::rc::Rc;
use std::sync::Arc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{Context, Hsla, Render, RenderImage, SharedString, Task, Window, div, img};
use i18n::t;
use music::Lyrics;
use state::{Io, LyricCardFormat, SessionEvent, Sonora};
use ui::{ActiveTheme as _, Artwork, Label, Text};

use super::{PreviewFrame, Sample, Stage};
use crate::shared::lyric_card as picture;

/// Caps the stacked preview where the settings column is too narrow for a side-by-side layout.
const MAX_COVERS_WIDE: f32 = 2.5;
/// Keeps preview excerpts readable even when a provider returns a paragraph as one line.
const MAX_LINE_CHARS: usize = 160;

/// Follows the current or last played song and redraws only when the preview inputs change.
pub(in crate::screens::settings) struct LyricCardPreview {
    stage: Rc<Stage>,
    subject: Option<Subject>,
    cover: Option<picture::Cover>,
    excerpt: Option<SharedString>,
    loading_cover: Option<Task<()>>,
    reading: Option<Task<()>>,
    drawing: Option<Task<()>>,
    requested: Option<Look>,
    shown: Option<Shown>,
}

/// The song and lyrics settings that decide what the preview loads.
#[derive(PartialEq)]
struct Subject {
    sample: Sample,
    url: Option<String>,
    lyrics_enabled: bool,
    providers: Vec<String>,
    /// Only a local file's lyrics depend on whether its metadata may go online.
    local_online: bool,
}

/// The exact render inputs that can change while the song stays on screen.
#[derive(Clone, PartialEq)]
struct Look {
    format: LyricCardFormat,
    background: Hsla,
    excerpt: SharedString,
    signature: SharedString,
    example: bool,
}

/// The current thumbnail and its spoken description arrive together.
struct Shown {
    image: Arc<RenderImage>,
    label: SharedString,
    example: bool,
}

impl LyricCardPreview {
    pub(in crate::screens::settings) fn new(stage: Rc<Stage>, cx: &mut Context<Self>) -> Self {
        let sonora = Sonora::global(cx);
        let (settings, history, session) = (
            sonora.settings.clone(),
            sonora.history.clone(),
            sonora.session.clone(),
        );
        let playback = sonora.playback.clone();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        cx.observe(&history, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&session, |this, _, event, cx| {
            if matches!(event, SessionEvent::SignedOut) {
                this.clear();
                cx.notify();
            }
        })
        .detach();
        Self {
            stage,
            subject: None,
            cover: None,
            excerpt: None,
            loading_cover: None,
            reading: None,
            drawing: None,
            requested: None,
            shown: None,
        }
    }

    /// Stops work for a previous song when Settings closes or the account changes.
    pub(super) fn clear(&mut self) {
        self.subject = None;
        self.cover = None;
        self.excerpt = None;
        self.loading_cover = None;
        self.reading = None;
        self.drawing = None;
        self.requested = None;
        self.shown = None;
    }

    /// Loads the art and lyrics once for this song, independently of format and colour changes.
    fn follow(&mut self, subject: Subject, cx: &mut Context<Self>) {
        if self.subject.as_ref() == Some(&subject) {
            return;
        }
        self.clear();
        self.loading_cover = subject.url.as_ref().map(|url| {
            let load = Artwork::export_frame(
                SharedString::from(url.clone()),
                picture::cover_edge(LyricCardFormat::Cover),
                cx,
            );
            let cover = Io::global(cx).spawn(load);
            cx.spawn(async move |this, cx| {
                let Ok(Ok(cover)) = cover.await else { return };
                this.update(cx, |this, cx| {
                    this.cover = Some(cover);
                    this.requested = None;
                    cx.notify();
                })
                .ok();
            })
        });
        self.reading = self.stage.track(cx).and_then(|track| {
            let id = track
                .id
                .as_ref()
                .filter(|id| subject.lyrics_enabled && !id.is_station())?;
            let lookup = Sonora::global(cx).lyrics.read(cx).for_song(id, track, cx);
            Some(cx.spawn(async move |this, cx| {
                let Some(excerpt) = lookup.await.ok().as_ref().and_then(preview_excerpt) else {
                    return;
                };
                this.update(cx, |this, cx| {
                    this.excerpt = Some(excerpt);
                    this.requested = None;
                    cx.notify();
                })
                .ok();
            }))
        });
        self.subject = Some(subject);
    }

    /// Keeps the last complete frame visible while an updated layout is rasterized.
    fn draw(&mut self, sample: Sample, look: Look, cx: &mut Context<Self>) {
        if self.requested.as_ref() == Some(&look) {
            return;
        }
        self.requested = Some(look.clone());
        let label = t!(
            "lyrics-card-image",
            title = sample.title.as_ref(),
            artist = sample.artist.as_ref(),
            lyrics = look.excerpt.as_ref()
        );
        let cover = self.cover.clone();
        let work = cx.background_spawn(async move {
            picture::preview(
                &sample.title,
                &sample.artist,
                &look.excerpt,
                &look.signature,
                cover,
                look.format,
                look.background,
            )
        });
        self.drawing = Some(cx.spawn(async move |this, cx| {
            let drawn = work.await;
            this.update(cx, |this, cx| {
                match drawn {
                    Ok(image) => {
                        this.shown = Some(Shown {
                            image,
                            label,
                            example: look.example,
                        })
                    }
                    Err(_) if !look.example => {
                        this.excerpt = None;
                        this.requested = None;
                    }
                    Err(error) => {
                        log::debug!("lyrics: cannot draw the settings preview: {error:?}")
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }
}

impl Render for LyricCardPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sample = self.stage.sample(cx);
        let settings = Sonora::global(cx).settings.read(cx);
        let lyrics_enabled = settings.lyrics_enabled();
        let providers = settings.lyrics_providers().to_vec();
        let local_online =
            sample.id.as_ref().is_some_and(|id| id.is_local()) && settings.lyrics_for_local_files();
        self.follow(
            Subject {
                url: sample.large_cover(cx),
                sample: sample.clone(),
                lyrics_enabled,
                providers,
                local_online,
            },
            cx,
        );
        let settings = Sonora::global(cx).settings.read(cx);
        let look = Look {
            format: settings.lyric_card_format(),
            background: settings.lyric_card_background(),
            excerpt: self
                .excerpt
                .clone()
                .unwrap_or_else(|| t!("settings-lyric-card-preview-lyrics")),
            signature: t!("lyrics-card-signature"),
            example: self.excerpt.is_none(),
        };
        self.draw(sample, look, cx);

        let theme = cx.theme();
        let shown = self.shown.as_ref();
        div()
            .mx_auto()
            .w_full()
            .max_w(theme.metrics.cover * MAX_COVERS_WIDE)
            .flex()
            .flex_col()
            .gap(theme.metrics.pad)
            .child(PreviewFrame::new(
                div()
                    .relative()
                    .w_full()
                    .aspect_ratio(1.)
                    .bg(theme.muted)
                    .when_some(shown, |frame, shown| {
                        frame.child(
                            img(shown.image.clone())
                                .id("settings-lyric-card-preview")
                                .role(Role::Image)
                                .aria_label(shown.label.clone())
                                .absolute()
                                .inset_0()
                                .size_full(),
                        )
                    }),
            ))
            .when(shown.is_some_and(|shown| shown.example), |card| {
                card.child(
                    Label::new(t!("settings-lyric-card-preview-example"))
                        .spoken("settings-lyric-card-preview-example")
                        .text_size(theme.text(Text::Small))
                        .text_color(theme.muted_foreground),
                )
            })
    }
}

/// Takes four readable lines while skipping empty or unusually long source rows.
fn preview_excerpt(lyrics: &Lyrics) -> Option<SharedString> {
    fn collect<'a>(lines: impl Iterator<Item = &'a str>) -> String {
        lines
            .map(str::trim)
            .filter(|line| !line.is_empty() && line.chars().nth(MAX_LINE_CHARS).is_none())
            .take(picture::LINE_LIMIT)
            .collect::<Vec<_>>()
            .join("\n")
    }
    let excerpt = match lyrics {
        Lyrics::Plain { text, .. } => collect(text.lines()),
        Lyrics::Synced { lines } => collect(lines.iter().flat_map(|line| line.text.lines())),
    };
    (!excerpt.is_empty()).then(|| excerpt.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_takes_four_readable_lines_from_the_song() {
        let lyrics = Lyrics::Plain {
            text: format!("\nOne\n{}\nTwo\nThree\nFour\nFive", "a".repeat(161)),
            romanized: None,
        };
        assert_eq!(
            preview_excerpt(&lyrics).unwrap().as_ref(),
            "One\nTwo\nThree\nFour"
        );
        assert!(preview_excerpt(&Lyrics::default()).is_none());
    }
}
