//! The text of the setup, set in one scale and broken into lines of about the same length.

use gpui::prelude::*;
use gpui::{App, Hsla, Pixels, SharedString, Window, div, px, relative};
use ui::{ActiveTheme as _, Emphasis, Emphasized as _, Text};

/// The longest word that never ends a line, which covers prepositions and articles.
const SHORT: usize = 2;
/// How close the search for the narrowest measure gets.
const CLOSE: Pixels = px(1.);
/// How strong the ink of text is that stands behind the title.
const QUIET: f32 = 0.74;

/// The voices of the setup, from the title of a page down to a note.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Voice {
    Title,
    /// The sentence under a title.
    Lead,
    /// A line of a list, or a name in it.
    Line,
    /// The name of something a [`Voice::Note`] under it explains.
    Name,
    /// What explains a name.
    Note,
}

impl Voice {
    pub(super) fn size(self, cx: &App) -> Pixels {
        let theme = cx.theme();
        match self {
            Self::Title => theme.text(Text::Display) * 0.9,
            Self::Lead => theme.text(Text::Heading),
            Self::Line | Self::Name => theme.text(Text::Body),
            Self::Note => theme.text(Text::Label),
        }
    }

    /// How tall a line stands, in its own size.
    pub(super) fn leading(self) -> f32 {
        match self {
            Self::Title => 1.18,
            Self::Lead => 1.4,
            Self::Line | Self::Name => 1.4,
            Self::Note => 1.45,
        }
    }

    /// The space between letters in ems, which large text needs less of.
    fn tracking(self) -> f32 {
        match self {
            Self::Title => -0.02,
            Self::Lead => -0.008,
            Self::Line | Self::Name | Self::Note => 0.,
        }
    }

    pub(super) fn emphasis(self) -> Emphasis {
        match self {
            Self::Title | Self::Name => Emphasis::Title,
            Self::Line | Self::Note => Emphasis::Tag,
            Self::Lead => Emphasis::Plain,
        }
    }
}

/// Text in one [`Voice`] that fills no more than `width`. When it needs several lines they come out
/// about equally long, so no word is left alone on the last one.
#[derive(IntoElement)]
pub(super) struct Words {
    text: SharedString,
    voice: Voice,
    width: Pixels,
}

impl Words {
    pub(super) fn new(text: impl Into<SharedString>, voice: Voice, width: Pixels) -> Self {
        Self {
            text: bound(&text.into()),
            voice,
            width,
        }
    }

    /// The narrowest measure that takes no more lines than the full width does.
    fn measure(&self, window: &Window, cx: &App) -> Pixels {
        let mut style = window.text_style();
        style.font_weight = self.voice.emphasis().weight();
        style.letter_spacing = gpui::LetterSpacing(self.voice.tracking());
        let run = style.to_run(self.text.len());
        let size = self.voice.size(cx);
        let lines = |width: Pixels| {
            window
                .text_system()
                .shape_text(
                    self.text.clone(),
                    size,
                    std::slice::from_ref(&run),
                    Some(width),
                    None,
                )
                .map_or(1, |lines| {
                    lines
                        .iter()
                        .map(|line| line.wrap_boundaries().len() + 1)
                        .sum()
                })
        };
        let least: usize = lines(self.width);
        if least < 2 {
            return self.width;
        }
        let (mut narrow, mut wide) = (self.width / 2., self.width);
        while wide - narrow > CLOSE {
            let middle = (narrow + wide) / 2.;
            match lines(middle) > least {
                true => narrow = middle,
                false => wide = middle,
            }
        }
        wide.ceil()
    }
}

impl RenderOnce for Words {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let measure = self.measure(window, cx);
        div()
            .w(measure)
            .text_size(self.voice.size(cx))
            .line_height(relative(self.voice.leading()))
            .letter_spacing(self.voice.tracking())
            .emphasis(self.voice.emphasis())
            .child(self.text)
    }
}

/// The ink of text that stands behind the title.
pub(super) fn quiet(cx: &App) -> Hsla {
    cx.theme().foreground.opacity(QUIET)
}

/// Ties a short word to the one after it and a sign such as `>` to the one before it, so that no line
/// ends with a preposition or starts with a sign.
fn bound(text: &str) -> SharedString {
    let words: Vec<&str> = text.split(' ').collect();
    let mut bound = String::with_capacity(text.len());
    for (index, word) in words.iter().enumerate() {
        bound.push_str(word);
        let Some(next) = words.get(index + 1) else {
            break;
        };
        let short = word.chars().count() <= SHORT;
        let sign = !next.chars().any(char::is_alphanumeric);
        bound.push(match short || sign {
            true => '\u{a0}',
            false => ' ',
        });
    }
    bound.into()
}

#[cfg(test)]
mod tests {
    use super::bound;

    #[test]
    fn a_preposition_stays_with_its_word() {
        assert_eq!(
            bound("Слушайте вместе в сессии").as_ref(),
            "Слушайте вместе в\u{a0}сессии"
        );
        assert_eq!(
            bound("Open Settings > Appearance").as_ref(),
            "Open Settings\u{a0}>\u{a0}Appearance"
        );
    }
}
