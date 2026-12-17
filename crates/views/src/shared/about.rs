use std::ops::Range;
use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, ClickEvent, ElementId, Entity, FontStyle, HighlightStyle, Pixels, SharedString,
    StyledText, Window, div, px,
};
use i18n::t;
use router::{Destination, navigate};
use ui::{ActiveTheme as _, Artwork, Button, Glowing as _, Label, Modal, Scrollbar, Scroller};

use crate::shared::effects;
use crate::shared::page::Page;

const PORTRAIT: Pixels = px(88.);
const LINES: usize = 3;
const DIALOG: f32 = 4.5;
const BIO_HEIGHT: Pixels = px(360.);
const FADE: Pixels = px(64.);

type Open = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(crate) struct AboutArtist {
    id: &'static str,
    name: SharedString,
    cover: Option<String>,
    biography: Option<String>,
    on_open: Option<Open>,
}

impl AboutArtist {
    pub(crate) fn new(id: &'static str, name: impl Into<SharedString>) -> Self {
        Self {
            id,
            name: name.into(),
            cover: None,
            biography: None,
            on_open: None,
        }
    }

    pub(crate) fn cover(mut self, cover: Option<String>) -> Self {
        self.cover = cover;
        self
    }

    pub(crate) fn biography(mut self, biography: Option<String>) -> Self {
        self.biography = biography;
        self
    }

    pub(crate) fn on_open(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for AboutArtist {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let pressable = self.on_open.is_some();
        let name = self.name.clone();
        let about = blurb(self.biography);

        div()
            .id(self.id)
            // The card opens the artist only when it has somewhere to open, so it
            // reads as a button only then and as a named group otherwise.
            .role(match pressable {
                true => Role::Button,
                false => Role::Group,
            })
            .aria_label(name)
            .aria_description(about.clone())
            .flex()
            .items_center()
            .gap_5()
            .p_5()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .when_some(self.on_open, |this, open| {
                this.cursor_pointer()
                    .glow(theme.secondary, window, cx)
                    .on_click(move |event, window, cx| open(event, window, cx))
            })
            .child(Artwork::new(self.cover).size(PORTRAIT).circle())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(Label::new(t!("artist-about")).eyebrow())
                    .child(Label::new(self.name).title().min_w_0().truncate())
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .line_clamp(LINES)
                            .text_ellipsis()
                            .text_color(theme.muted_foreground)
                            .child(about),
                    ),
            )
    }
}

pub(crate) fn about_modal(
    name: SharedString,
    biography: Option<String>,
    artist: Option<SharedString>,
    bar: &Entity<Scrollbar>,
    cx: &App,
) -> Modal {
    let theme = *cx.theme();
    let biography = biography.filter(|biography| !biography.is_empty());

    Modal::new("artist-about-dialog", t!("artist-about"))
        .w(theme.metrics.cover * DIALOG)
        .detail(name)
        .map(|modal| match biography {
            Some(biography) => {
                let overflows = bar.read(cx).scroll().max_offset().y > Pixels::ZERO;
                let tail = FADE * 0.75;

                modal.child(
                    div()
                        .relative()
                        .max_h(BIO_HEIGHT)
                        .min_h_0()
                        .text_color(theme.muted_foreground)
                        .child(
                            div()
                                .invisible()
                                .when(overflows, |this| this.pb(tail))
                                .child(bio_text(&biography)),
                        )
                        .child(
                            div()
                                .id("artist-about-bio-text")
                                .role(Role::Paragraph)
                                .aria_label(rich(&biography).0)
                                .absolute()
                                .inset_0()
                                .child(
                                    Scroller::new("artist-about-bio", bar)
                                        .when(overflows, |this| this.pb(tail))
                                        .when(overflows && effects(), |this| {
                                            this.fade_edges(px(0.), FADE)
                                        })
                                        .child(bio_text(&biography)),
                                ),
                        ),
                )
            }
            None => modal.child(
                div()
                    .id("artist-about-bio-text")
                    .role(Role::Paragraph)
                    .aria_label(t!("artist-about-fallback"))
                    .text_color(theme.muted_foreground)
                    .child(t!("artist-about-fallback")),
            ),
        })
        .when_some(artist, |modal, artist| {
            modal.action(
                Button::new("artist-about-open")
                    .label(t!("artist-about-open"))
                    .outline()
                    .on_click(move |_, _, cx| {
                        navigate(Destination::Artist(artist.clone()), cx);
                    }),
            )
        })
}

fn blurb(biography: Option<String>) -> SharedString {
    biography
        .filter(|biography| !biography.is_empty())
        .map(|biography| rich(&biography).0)
        .unwrap_or_else(|| t!("artist-about-fallback"))
}

/// Apple's biographies mark titles with `<i>` italics, in either case. Strips the tags and
/// returns the plain text with the byte ranges to draw slanted, for `bio_text`. A tag without
/// its partner, or one this does not know, is dropped rather than shown.
fn rich(biography: &str) -> (SharedString, Vec<Range<usize>>) {
    let mut plain = String::with_capacity(biography.len());
    let mut italics = Vec::new();
    let mut rest = biography;
    let mut open: Option<usize> = None;
    while let Some(at) = rest.find('<') {
        plain.push_str(&rest[..at]);
        let after = &rest[at..];
        let Some(end) = after.find('>') else {
            rest = after;
            break;
        };
        match &after[..=end] {
            "<i>" | "<I>" => open = Some(plain.len()),
            "</i>" | "</I>" => {
                if let Some(start) = open.take()
                    && start < plain.len()
                {
                    italics.push(start..plain.len());
                }
            }
            _ => {}
        }
        rest = &after[end + 1..];
    }
    plain.push_str(rest);
    (SharedString::from(plain), italics)
}

/// A biography with its `<i>` titles drawn slanted, in the style around it.
fn bio_text(biography: &str) -> StyledText {
    let (plain, italics) = rich(biography);
    StyledText::new(plain).with_highlights(italics.into_iter().map(highlight))
}

/// The highlight that draws the byte `range` of an editorial text slanted.
fn highlight(range: Range<usize>) -> (Range<usize>, HighlightStyle) {
    (
        range,
        HighlightStyle {
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        },
    )
}

/// What a podcast's page tells above its episodes: its rating, its topics and the publisher's
/// description, cut to a few lines until the listener opens it.
#[derive(IntoElement)]
pub(crate) struct AboutShow {
    id: &'static str,
    about: music::ShowAbout,
}

impl AboutShow {
    pub(crate) fn new(id: &'static str, about: music::ShowAbout) -> Self {
        Self { id, about }
    }
}

impl RenderOnce for AboutShow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let open = window.use_keyed_state((ElementId::from(self.id), "open"), cx, |_, _| false);
        let opened = *open.read(cx);
        let music::ShowAbout {
            description,
            italics,
            rating,
            ratings,
            topics,
        } = self.about;
        let description = SharedString::from(description);
        let styled = StyledText::new(description.clone())
            .with_highlights(italics.into_iter().map(highlight));
        let long = !description.is_empty() && wrapped_lines(&description, window, cx) > LINES;
        // the locale's message writes the decimal mark, so the average goes in as its digits
        let rating = rating.map(|average| {
            let tenths = (average * 10.).round() as u32;
            t!(
                "show-rating",
                whole = tenths / 10,
                tenth = tenths % 10,
                count = ratings
            )
        });

        div()
            .id(self.id)
            .role(Role::Group)
            .aria_label(t!("show-about"))
            .flex()
            .flex_col()
            .gap_3()
            .when(rating.is_some() || !topics.is_empty(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .when_some(rating, |this, rating| {
                            this.child(Label::new(rating).text_color(theme.foreground))
                        })
                        .children(topics.into_iter().enumerate().map(|(index, topic)| {
                            div()
                                .id(("show-topic", index))
                                .role(Role::Label)
                                .aria_label(SharedString::from(topic.clone()))
                                .px_3()
                                .py_1()
                                .rounded_full()
                                .bg(theme.secondary)
                                .text_size(theme.text(ui::Text::Small))
                                .child(topic)
                        })),
                )
            })
            .when(!description.is_empty(), |this| {
                this.child(
                    div()
                        .id("show-description")
                        .role(Role::Paragraph)
                        .aria_label(description.clone())
                        .min_w_0()
                        .text_color(theme.muted_foreground)
                        .when(!opened, |this| {
                            this.overflow_hidden().line_clamp(LINES).text_ellipsis()
                        })
                        .child(styled),
                )
                .when(long, |this| {
                    this.child(
                        div().flex().child(
                            Button::new("show-description-toggle")
                                .label(match opened {
                                    true => t!("common-show-less"),
                                    false => t!("common-show-all"),
                                })
                                .ghost()
                                .small()
                                .on_click(move |_, _, cx| {
                                    open.update(cx, |open, cx| {
                                        *open = !*open;
                                        cx.notify();
                                    })
                                }),
                        ),
                    )
                })
            })
    }
}

/// How many lines `text` wraps to across the width a podcast page gives its description, so the
/// toggle shows exactly when the clamp hides some of it.
fn wrapped_lines(text: &str, window: &Window, cx: &App) -> usize {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let width = Page::content_width(window, cx.theme().metrics.inset * 2., cx);
    let run = style.to_run(text.len());
    window
        .text_system()
        .shape_text(
            SharedString::from(text.to_owned()),
            font_size,
            &[run],
            Some(width),
            None,
        )
        .map_or(0, |lines| {
            lines
                .iter()
                .map(|line| line.wrap_boundaries().len() + 1)
                .sum()
        })
}
