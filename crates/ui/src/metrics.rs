use gpui::{Pixels, SharedString, TextRun, Window, px};
use i18n::t;

const HEADER: f32 = 0.75;
/// The text size the metrics below are drawn at. Another size scales each by its share of this.
const DESIGN: f32 = 14.;

pub const LEADING: f32 = 1.25;

/// The least and the most the interface scale draws the window at, as a share of the display's
/// own scale, and the step its stepper moves by.
pub const MIN_SCALE: f32 = 0.5;
pub const MAX_SCALE: f32 = 2.;
pub const SCALE_STEP: f32 = 0.1;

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
    /// Whether table rows leave room for a second line under the title. Compact rows do not, so
    /// a table keeps a folding column as an ordinary one instead.
    pub stacks: bool,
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
    /// The cover beside a page's title, and what it shrinks to on a page too narrow to spare the
    /// room.
    pub hero: Pixels,
    pub hero_small: Pixels,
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
            stacks: rows != RowSize::Compact,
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
            hero: px(192.),
            hero_small: px(140.),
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

/// The corner radius of a hairline-bordered container that keeps `p_1` around something rounded at
/// `radius`, the other way round than [`tucked`]. It is square around something square.
pub fn wrapped(radius: Pixels, window: &Window) -> Pixels {
    match radius > Pixels::ZERO {
        true => radius + edge(window),
        false => Pixels::ZERO,
    }
}

/// The corner radius for something set `p_1` inside a hairline-bordered container rounded at
/// `radius`, so the two corners stay concentric. The padding and border are snapped to device
/// pixels the way the layout snaps them, or a quarter rem that falls on a half pixel leaves the
/// inner corner half a pixel too sharp.
pub fn tucked(radius: Pixels, window: &Window) -> Pixels {
    (radius - edge(window)).max(Pixels::ZERO)
}

/// How far something set `p_1` inside a hairline-bordered container stands from its outer edge.
fn edge(window: &Window) -> Pixels {
    window.pixel_snap(window.rem_size() * INSET) + window.pixel_snap(BORDER)
}
