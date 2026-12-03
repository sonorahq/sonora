use gpui::{Font, Pixels, SharedString, TextRun, Window, px};
use i18n::t;

const HEADER: f32 = 0.75;
/// The text size the metrics below are drawn at. Another size scales each by its share of this.
const DESIGN: f32 = 14.;

pub const LEADING: f32 = 1.25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    Square,
    Subtle,
    Rounded,
    Round,
}

impl Rounding {
    pub const ALL: [Self; 4] = [Self::Square, Self::Subtle, Self::Rounded, Self::Round];

    pub fn id(self) -> &'static str {
        match self {
            Self::Square => "square",
            Self::Subtle => "subtle",
            Self::Rounded => "rounded",
            Self::Round => "round",
        }
    }

    pub fn label(self) -> SharedString {
        match self {
            Self::Square => t!("corners-square"),
            Self::Subtle => t!("corners-subtle"),
            Self::Rounded => t!("corners-rounded"),
            Self::Round => t!("corners-round"),
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "square" => Self::Square,
            "rounded" => Self::Rounded,
            "round" => Self::Round,
            _ => Self::Subtle,
        }
    }

    pub fn radius(self) -> Pixels {
        match self {
            Self::Square => px(0.),
            Self::Subtle => px(6.),
            Self::Rounded => px(10.),
            Self::Round => px(20.),
        }
    }
}

/// How tall table rows stand, as a share of the height the text alone asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowSize {
    Compact,
    #[default]
    Regular,
    Spacious,
}

impl RowSize {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Regular, Self::Spacious];

    pub fn id(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Regular => "regular",
            Self::Spacious => "spacious",
        }
    }

    pub fn label(self) -> SharedString {
        match self {
            Self::Compact => t!("row-size-compact"),
            Self::Regular => t!("row-size-regular"),
            Self::Spacious => t!("row-size-spacious"),
        }
    }

    /// Reads a saved id, keeping the regular height for a missing or unknown one.
    pub fn from_id(id: &str) -> Self {
        match id {
            "compact" => Self::Compact,
            "spacious" => Self::Spacious,
            _ => Self::Regular,
        }
    }

    fn scale(self) -> f32 {
        match self {
            Self::Compact => 1.,
            Self::Regular => 1.1,
            Self::Spacious => 1.2,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Metrics {
    pub row: Pixels,
    /// A table row, as tall as the chosen `RowSize` makes it.
    pub table_row: Pixels,
    /// A table row that stacks a second line under its title, a little taller than `table_row`.
    pub table_stack: Pixels,
    /// The cover in a table row, which follows the text size the way the rows do.
    pub table_thumb: Pixels,
    pub header: Pixels,
    pub pad: Pixels,
    pub inset: Pixels,
    pub control: Pixels,
    pub control_small: Pixels,
    pub field: Pixels,
    pub title_bar: Pixels,
    pub player_bar: Pixels,
    pub list_row: Pixels,
    pub thumb: Pixels,
    pub cover: Pixels,
    /// The widest a page grows, its side insets included. A wider content area centres the
    /// page and gives what is left to its side margins.
    pub page: Pixels,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new(px(14.), RowSize::default())
    }
}

impl Metrics {
    /// Table rows and their covers follow the text size both ways, so a smaller text packs a
    /// table tighter. Everything else keeps its size and only grows once the text would no
    /// longer fit it.
    pub fn new(base: Pixels, rows: RowSize) -> Self {
        let text = base / px(1.);
        let zoom = |design: f32| px((design * text / DESIGN).round());
        let roomy = |step: f32, lines: f32| px(step.max((text * lines).round()));
        let row = roomy(42., 2.4);

        Self {
            row,
            table_row: zoom(42. * rows.scale()),
            table_stack: zoom(47. * rows.scale()),
            table_thumb: zoom(36.),
            header: px((row / px(1.) * HEADER).round()),
            pad: px(8.),
            inset: px(24.),
            control: roomy(32., 2.),
            control_small: roomy(26., 1.7),
            field: roomy(36., 2.6),
            title_bar: roomy(36., 2.4),
            player_bar: roomy(76., 5.),
            list_row: roomy(52., 3.2),
            thumb: px(34.),
            cover: px(140.),
            page: px(1280.),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Text {
    Tiny,
    Small,
    Label,
    Body,
    /// A dialog's title.
    Heading,
    Large,
    Title,
    Display,
}

impl Text {
    pub(crate) fn ratio(self) -> f32 {
        match self {
            Self::Tiny => 0.77,
            Self::Small => 0.85,
            Self::Label => 0.92,
            Self::Body => 1.,
            Self::Heading => 1.15,
            Self::Large => 1.38,
            Self::Title => 1.69,
            Self::Display => 2.15,
        }
    }
}

/// The widest of a few texts as an element measured it on an earlier frame, kept with the texts
/// and the font and size they were set in. An element redrawn every frame with the same text reads
/// the width back instead of shaping its text again. Keep one in the element's state for each
/// set of texts it measures.
#[derive(Default)]
pub(crate) struct TextWidths {
    texts: Vec<SharedString>,
    font: Option<Font>,
    size: Pixels,
    width: Pixels,
}

impl TextWidths {
    /// How wide the widest of `texts` sets in the window's current text style, on one line, as
    /// [`text_width`] measures it. Texts are shaped again only when they or the style's font or
    /// size differ from the last call's.
    pub(crate) fn widest(&mut self, texts: &[SharedString], window: &Window) -> Pixels {
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let font = style.font();
        if self.holds(texts, &font, size) {
            return self.width;
        }
        self.width = texts
            .iter()
            .map(|text| text_width(text.clone(), window))
            .max()
            .unwrap_or_default();
        self.texts = texts.to_vec();
        self.font = Some(font);
        self.size = size;
        self.width
    }

    /// Whether the width kept was measured for `texts` in `font` at `size`.
    fn holds(&self, texts: &[SharedString], font: &Font, size: Pixels) -> bool {
        self.font.as_ref() == Some(font) && self.size == size && self.texts == texts
    }
}

const INSET: f32 = 0.25;
const BORDER: Pixels = px(1.);

pub fn snapped(value: Pixels, window: &Window) -> Pixels {
    let scale = window.scale_factor();
    px((value / px(1.) * scale).round() / scale)
}

/// How wide `text` sets in the window's current text style, on one line.
pub fn text_width(text: impl Into<SharedString>, window: &Window) -> Pixels {
    let text = text.into();
    if text.is_empty() {
        return Pixels::ZERO;
    }

    let style = window.text_style();
    let run = TextRun {
        len: text.len(),
        font: style.font(),
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let size = style.font_size.to_pixels(window.rem_size());

    window
        .text_system()
        .shape_line(text, size, &[run], None)
        .width
}

/// The corner radius for something set `p_1` inside a hairline-bordered container rounded at
/// `radius`, so the two corners stay concentric. The padding and border are snapped to device
/// pixels the way the layout snaps them, or a quarter rem that falls on a half pixel leaves the
/// inner corner half a pixel too sharp.
pub fn tucked(radius: Pixels, window: &Window) -> Pixels {
    let inset = window.pixel_snap(window.rem_size() * INSET) + window.pixel_snap(BORDER);
    (radius - inset).max(Pixels::ZERO)
}

#[cfg(test)]
mod tests {
    use gpui::{FontWeight, SharedString, font, px};

    use super::TextWidths;

    fn texts(texts: &[&'static str]) -> Vec<SharedString> {
        texts
            .iter()
            .map(|text| SharedString::new_static(text))
            .collect()
    }

    fn kept(labels: &[&'static str]) -> TextWidths {
        TextWidths {
            texts: texts(labels),
            font: Some(font("Inter")),
            size: px(14.),
            width: px(40.),
        }
    }

    #[test]
    fn a_width_is_kept_while_its_texts_font_and_size_hold() {
        let widths = kept(&["Follow", "Following"]);

        assert!(widths.holds(&texts(&["Follow", "Following"]), &font("Inter"), px(14.)));
    }

    #[test]
    fn a_changed_text_font_or_size_is_measured_again() {
        let widths = kept(&["Follow", "Following"]);
        let bold = gpui::Font {
            weight: FontWeight::BOLD,
            ..font("Inter")
        };

        assert!(!widths.holds(&texts(&["Follow", "Unfollow"]), &font("Inter"), px(14.)));
        assert!(!widths.holds(&texts(&["Follow"]), &font("Inter"), px(14.)));
        assert!(!widths.holds(&texts(&["Follow", "Following"]), &bold, px(14.)));
        assert!(!widths.holds(&texts(&["Follow", "Following"]), &font("Geist"), px(14.)));
        assert!(!widths.holds(&texts(&["Follow", "Following"]), &font("Inter"), px(12.)));
    }

    #[test]
    fn nothing_is_kept_before_the_first_measure() {
        assert!(!TextWidths::default().holds(&[], &font("Inter"), px(0.)));
    }
}
