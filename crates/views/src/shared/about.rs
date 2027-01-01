use std::ops::Range;
use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, Entity, FontStyle, HighlightStyle, Pixels, SharedString, StyledText,
    Window, div, px,
};
use i18n::t;
use router::{Destination, navigate};
use ui::{
    ActiveTheme as _, Artwork, Button, Emphasis, Emphasized as _, Label, Modal, Scrollbar,
    Scroller, Text,
};

const PORTRAIT: Pixels = px(112.);
/// How many lines of the biography show before the dialog has to be opened for the rest.
const LINES: usize = 5;
/// The widest a line of the biography runs, in sizes of its text, which is about 80 characters.
const MEASURE: f32 = 40.;
const DIALOG: f32 = 4.5;
const BIO_HEIGHT: Pixels = px(360.);
/// How tall the bands are where the biography fades at an end with more to scroll to.
const FADE: Pixels = px(40.);

type Open = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// An artist's portrait beside their name and the first lines of their biography. Pressing it runs
/// `on_open`, which is where the whole biography is shown.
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
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let pressable = self.on_open.is_some();
        let name = self.name.clone();
        let about = blurb(self.biography);

        div()
            .id(self.id)
            // It opens the biography only when it has somewhere to open, so it reads as a
            // button only then and as a named group otherwise.
            .role(match pressable {
                true => Role::Button,
                false => Role::Group,
            })
            .aria_label(name)
            .aria_description(about.clone())
            .flex()
            .items_start()
            .min_w_0()
            .gap_5()
            .when_some(self.on_open, |this, open| {
                this.cursor_pointer()
                    .on_click(move |event, window, cx| open(event, window, cx))
            })
            .child(Artwork::new(self.cover).size(PORTRAIT).circle())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .max_w(theme.text(Text::Body) * MEASURE)
                    .gap_1()
                    .child(
                        Label::new(self.name)
                            .text_size(theme.text(Text::Large))
                            .emphasis(Emphasis::Title)
                            .min_w_0()
                            .truncate(),
                    )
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
            Some(biography) => modal.child(
                div()
                    .relative()
                    .max_h(BIO_HEIGHT)
                    .min_h_0()
                    .text_color(theme.muted_foreground)
                    .child(div().invisible().child(prose(&biography)))
                    .child(
                        div()
                            .id("artist-about-bio-text")
                            .role(Role::Paragraph)
                            .aria_label(rich(&biography).0)
                            .absolute()
                            .inset_0()
                            .child(
                                Scroller::new("artist-about-bio", bar)
                                    .fade_scrolled(FADE)
                                    .fade_remaining(FADE)
                                    .child(prose(&biography)),
                            ),
                    ),
            ),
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
                    .secondary()
                    .on_click(move |_, _, cx| {
                        navigate(Destination::Artist(artist.clone()), cx);
                    }),
            )
        })
}

/// The biography as one running text, so its line breaks take none of the few lines that show,
/// or a stand-in for an artist without one.
fn blurb(biography: Option<String>) -> SharedString {
    let text = biography.map(|biography| {
        let (plain, _) = rich(&biography);
        plain.split_whitespace().collect::<Vec<_>>().join(" ")
    });
    match text {
        Some(text) if !text.is_empty() => text.into(),
        _ => t!("artist-about-fallback"),
    }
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
            plain.push_str(after);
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

/// A biography laid out as its paragraphs, with room between them.
fn prose(biography: &str) -> Div {
    div().flex().flex_col().gap_3().children(
        paragraphs(biography)
            .iter()
            .map(|paragraph| div().child(bio_text(paragraph))),
    )
}

/// The paragraphs of a biography. Blank lines divide it where it has any, and the single line
/// breaks between them stay inside a paragraph. Without blank lines every line is a paragraph.
fn paragraphs(biography: &str) -> Vec<String> {
    let lines: Vec<&str> = biography.trim().lines().map(str::trim).collect();
    if !lines.contains(&"") {
        return lines.into_iter().map(str::to_owned).collect();
    }
    lines
        .split(|line| line.is_empty())
        .filter(|block| !block.is_empty())
        .map(|block| block.join("\n"))
        .collect()
}

/// One paragraph of a biography with its `<i>` titles drawn slanted, in the style around it.
fn bio_text(paragraph: &str) -> StyledText {
    let (plain, italics) = rich(paragraph);
    StyledText::new(plain).with_highlights(italics.into_iter().map(|range| {
        (
            range,
            HighlightStyle {
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            },
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::paragraphs;

    #[test]
    fn every_line_is_a_paragraph_without_blank_lines() {
        assert_eq!(paragraphs("One.\r\nTwo.\n"), ["One.", "Two."]);
    }

    #[test]
    fn blank_lines_divide_paragraphs_and_keep_the_breaks_inside() {
        assert_eq!(
            paragraphs("One.\n \n\nBooking:\nme@example.com"),
            ["One.", "Booking:\nme@example.com"]
        );
    }
}
