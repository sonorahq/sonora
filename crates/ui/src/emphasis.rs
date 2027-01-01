use gpui::{FontWeight, Styled};

/// What a piece of text is, which decides how heavy it is set. The size comes from
/// [`Text`](crate::Text) on its own, so a small text is not heavier only for being small.
///
/// Most text is [`Plain`](Self::Plain) and says nothing. The heavier kinds work only while the text
/// around them is plain, so of a row that repeats down a list at most the name is heavier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emphasis {
    /// Text to read: sentences, a song and its artists in a list, the line under a name and the time
    /// at the end of a row.
    Plain,
    /// The name of one thing that stands on its own, as under a cover or beside a face.
    Name,
    /// A short label that stands alone: the line of facts under a page's title, the count beside a
    /// heading, a key, the clocks of the seek bar.
    Tag,
    /// The title of a page, a section or a dialog, a group's name, and the sign inside a badge.
    Title,
    /// Lyrics, in the panel and in full screen.
    Lyric,
    /// Digits or a code to read from afar.
    Figures,
}

impl Emphasis {
    /// The weight for code that measures or shapes text itself. Elements take [`Emphasized`].
    pub fn weight(self) -> FontWeight {
        match self {
            Self::Plain => FontWeight::NORMAL,
            Self::Name | Self::Tag => FontWeight::MEDIUM,
            Self::Title | Self::Lyric => FontWeight::SEMIBOLD,
            Self::Figures => FontWeight::BOLD,
        }
    }
}

/// Sets text as what it is. Clippy refuses `font_weight` in favour of this.
pub trait Emphasized: Styled + Sized {
    fn emphasis(mut self, emphasis: Emphasis) -> Self {
        self.text_style().font_weight = Some(emphasis.weight());
        self
    }
}

impl<T: Styled> Emphasized for T {}
