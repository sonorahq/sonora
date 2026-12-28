use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    App, Global, Hsla, Pixels, Rgba, SharedString, Task, WindowAppearance,
    WindowBackgroundAppearance, px, rgb, rgba,
};
use i18n::t;
use serde::{Deserialize, Serialize};

use crate::metrics::{Metrics, Rounding, RowSize, Text};
use crate::motion::mix;
use crate::palette::CoverPalette;

pub const MIN_FONT: f32 = 10.;
pub const MAX_FONT: f32 = 24.;
pub const MAX_TRANSPARENCY: f32 = 1.;
pub const BACKDROP_TRANSPARENCY: f32 = 0.15;
pub const MIN_LYRICS_SCALE: f32 = 0.6;
pub const MAX_LYRICS_SCALE: f32 = 2.;

const FADE: Duration = Duration::from_millis(320);
/// How often a theme fade steps, at most 60 times a second. Every step redraws each window
/// without its view caches, since views read the theme in render, so stepping faster than a
/// common display only costs frames on a fast one.
const FRAME: Duration = Duration::from_micros(16_667);

const SURFACE_TINT: f32 = 0.5;
/// How light the colour a tint gives the grey controls is on a dark theme and on a light one. It is
/// thinned to their own alpha, so they stand a little apart from the page in its own hue.
const CONTROL_DARK: f32 = 0.72;
const CONTROL_LIGHT: f32 = 0.3;
const MAX_CONTROL_SATURATION: f32 = 0.7;
const BORDER_TINT: f32 = 0.4;
const TEXT_TINT: f32 = 0.12;
const MAX_WASH_SATURATION: f32 = 0.7;
const MIN_ACCENT_SATURATION: f32 = 0.6;
const MAX_ACCENT_SATURATION: f32 = 0.85;
/// The contrast secondary text keeps against every fill it sits on, the WCAG minimum for text.
const READABLE: f32 = 4.5;
/// The contrast a primary button's label keeps against its fill, the WCAG minimum for controls.
const LEGIBLE: f32 = 3.;
/// The lightness of a label dark enough for any primary fill.
const DARK_LABEL: f32 = 0.08;
/// How far `readable_muted` moves secondary text's lightness per try.
const LIFT_STEP: f32 = 0.005;
/// Art lighter than this wears a dark control and art darker than it a light
/// one, which is the whole of what tells a white sleeve from a black one.
const NEUTRAL_PIVOT: f32 = 0.5;
/// The least lightness gap `legible` leaves between a tint and the surface under it.
const LEGIBLE_DISTANCE: f32 = 0.34;
/// How round a cover is at the most, as the phone app draws it: `COVER_THUMB` of the side up to
/// a thumb of `THUMB`, `COVER_CARD` of it from a card of `CARD` on, and evenly between the two.
const COVER_THUMB: f32 = 0.23;
const COVER_CARD: f32 = 0.11;
const THUMB: Pixels = px(52.);
const CARD: Pixels = px(156.);
/// How much of that roundness the Rounded corners give a cover. Tighter corners give less in step
/// with their radius, and Round ones all of it.
const COVER_ROUNDED: f32 = 0.73;
/// How strong the outline of a cover is, on a dark theme and on a light one.
const COVER_OUTLINE: (f32, f32) = (0.08, 0.1);
/// How many times the theme radius a menu's corners take.
const PANEL_ROUNDING: f32 = 1.4;
const SYSTEM_FILLS: bool = cfg!(target_os = "windows");
/// Whether the compositor can make the window see-through on its own, such as a Hyprland or
/// KWin rule that dims an unfocused window. Window blur then stays available at full opacity.
pub const COMPOSITOR_OPACITY: bool = cfg!(any(target_os = "linux", target_os = "freebsd"));

/// What a fill keeps of itself once the window is fully see-through. The page
/// background has no floor — a clear window is the point — but everything drawn
/// on top of it does, or a hover and a field vanish at the end of the slider. A
/// surface sits over the background and so reads denser than its own alpha; the
/// table head replaces the background rather than stacking on it, which is why
/// it holds the least and still lands in the same place.
const SURFACE_FLOOR: f32 = 0.2;
const HEADER_FLOOR: f32 = 0.15;
/// What the chrome's edges keep once the window is fully see-through. The fills they part
/// are gone by then, so a faint line is all that still shows where the sheet lies.
const EDGE_FLOOR: f32 = 0.2;

/// How much of a fill's alpha survives on a see-through window before the
/// slider takes its share. A surface reads denser than its own alpha because the
/// page is still painted underneath it, which leaves the floor almost inert in
/// the middle of the slider; a cut is the one lever that thins a fill across the
/// whole of it. The head is cut harder: it replaces the page rather than sitting
/// on it, and takes the page back only while it is pinned, so at rest it can be
/// nearly glass.
const SURFACE_WEIGHT: f32 = 0.68;
const HEADER_WEIGHT: f32 = 0.5;
/// How much of the desktop a window lets through before the cuts above land in
/// full. A fill is mixed against the page under it, so a cut taken whole at the top
/// of the slider would shift every control the moment the window stops being
/// opaque; they ease in across this stretch instead.
const CLEAR_RAMP: f32 = 0.1;

/// Whether the platform blurs the desktop behind a see-through window. A Linux or FreeBSD
/// compositor may or may not, and may change its mind while Sonora runs, so the root keeps this
/// current from the window and the blur setting is offered only while it holds.
#[derive(Clone, Copy)]
pub struct WindowBlur(bool);

impl Global for WindowBlur {}

impl WindowBlur {
    pub fn supported(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|blur| blur.0)
    }

    /// Records what the window reports, touching the global only when the answer changed so its
    /// observers run once per change.
    pub fn update(window: &gpui::Window, cx: &mut App) {
        let supported = window.is_background_blur_supported();
        if !cx.has_global::<Self>() || Self::supported(cx) != supported {
            cx.set_global(Self(supported));
        }
    }
}

/// The window background a look asks the platform for. Blur needs something to show through,
/// so it goes to a see-through window, or to any window where the compositor can make it
/// see-through. Only an opaque window can take the platform's own fill. A platform that cannot
/// blur draws a blurred background as a plain see-through one.
pub fn backdrop(blur_window: bool, transparent: bool) -> WindowBackgroundAppearance {
    match blur_window && (transparent || COMPOSITOR_OPACITY) {
        true => WindowBackgroundAppearance::Blurred,
        false => match SYSTEM_FILLS && !transparent {
            true => WindowBackgroundAppearance::Opaque,
            false => WindowBackgroundAppearance::Transparent,
        },
    }
}

/// Keeps `tint` readable on `behind` by pushing its lightness away from the surface's. A tint
/// that already stands far enough apart comes back unchanged.
pub fn legible(tint: Hsla, behind: Hsla) -> Hsla {
    let distance = (tint.l - behind.l).abs();
    if distance >= LEGIBLE_DISTANCE {
        return tint;
    }
    let lighter = behind.l + LEGIBLE_DISTANCE;
    let darker = behind.l - LEGIBLE_DISTANCE;
    let l = match lighter <= 1. {
        true => lighter,
        false => darker.max(0.),
    };
    Hsla { l, ..tint }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub kind: ThemeKind,
    pub rounding: Rounding,
    pub font: f32,
    /// How tall table rows stand.
    pub rows: RowSize,
    pub transparent: bool,
    pub transparency: f32,
    /// Whether the frosted treatments are painted. See `ui::blurring`.
    pub blur: bool,
    /// Whether a see-through window asks the platform to blur the desktop behind it.
    pub blur_window: bool,
    pub tint: Option<Hsla>,
    pub tint_secondary: Option<Hsla>,
    /// The system's accent colour, worn over the theme's own unless a cover tints it.
    pub accent: Option<Hsla>,
}

/// The built-in neutral palettes. Every other theme is a theme file laid over `Dark`, and the
/// adaptive theme tints only these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeKind {
    System,
    Dark,
    Light,
}

impl ThemeKind {
    pub const ALL: [Self; 3] = [Self::System, Self::Dark, Self::Light];

    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn label(self) -> SharedString {
        match self {
            Self::System => t!("theme-system"),
            Self::Dark => t!("theme-dark"),
            Self::Light => t!("theme-light"),
        }
    }

    /// The kind an id names. Any other id, such as a theme file's, names `Dark`, the palette
    /// a theme file is laid over.
    pub fn from_id(id: &str) -> Self {
        match id {
            "system" => Self::System,
            "light" => Self::Light,
            _ => Self::Dark,
        }
    }

    pub fn resolved(self, cx: &App) -> Self {
        match self {
            Self::System => assumed().unwrap_or_else(|| Self::reported(cx)),
            kind => kind,
        }
    }

    pub fn reported(cx: &App) -> Self {
        match cx.window_appearance() {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::Light,
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::Dark,
        }
    }

    // what system means meanwhile
    pub fn assume(kind: Self) {
        ASSUMED.store(
            match kind {
                Self::Light => 1,
                _ => 2,
            },
            Ordering::Relaxed,
        );
    }

    pub fn assumed() -> Option<Self> {
        assumed()
    }
}

static ASSUMED: AtomicU8 = AtomicU8::new(0);

fn assumed() -> Option<ThemeKind> {
    match ASSUMED.load(Ordering::Relaxed) {
        1 => Some(ThemeKind::Light),
        2 => Some(ThemeKind::Dark),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThemeOverrides {
    pub background: Option<String>,
    pub foreground: Option<String>,
    pub border: Option<String>,
    pub muted: Option<String>,
    pub overlay: Option<String>,
    pub overlay_foreground: Option<String>,
    pub muted_foreground: Option<String>,
    pub secondary: Option<String>,
    pub secondary_hover: Option<String>,
    pub secondary_active: Option<String>,
    pub control: Option<String>,
    pub control_hover: Option<String>,
    pub control_active: Option<String>,
    pub control_wide: Option<String>,
    pub primary: Option<String>,
    pub primary_foreground: Option<String>,
    pub primary_hover: Option<String>,
    pub danger: Option<String>,
    pub danger_foreground: Option<String>,
    pub danger_hover: Option<String>,
    pub popover: Option<String>,
    pub popover_foreground: Option<String>,
    pub progress_bar: Option<String>,
    pub selection: Option<String>,
    pub sidebar: Option<String>,
    pub sidebar_accent: Option<String>,
    pub sidebar_border: Option<String>,
    pub title_bar_border: Option<String>,
    pub table_head: Option<String>,
    pub table_head_foreground: Option<String>,
    pub table_row_border: Option<String>,
    pub table_hover: Option<String>,
    pub table_active: Option<String>,
    pub table_active_border: Option<String>,
    pub status_error: Option<String>,
    pub status_success: Option<String>,
    pub status_warning: Option<String>,
    pub status_info: Option<String>,
    pub radius: Option<f32>,
    pub font_size: Option<f32>,
}

impl ThemeOverrides {
    /// Reports whether a field is one of the color tokens a theme file may set. Radius and font
    /// size are left out because the Appearance pickers own them.
    pub fn is_color(field: &str) -> bool {
        matches!(
            field,
            "background"
                | "foreground"
                | "border"
                | "muted"
                | "overlay"
                | "overlay_foreground"
                | "muted_foreground"
                | "secondary"
                | "secondary_hover"
                | "secondary_active"
                | "control"
                | "control_hover"
                | "control_active"
                | "control_wide"
                | "primary"
                | "primary_foreground"
                | "primary_hover"
                | "danger"
                | "danger_foreground"
                | "danger_hover"
                | "popover"
                | "popover_foreground"
                | "progress_bar"
                | "selection"
                | "sidebar"
                | "sidebar_accent"
                | "sidebar_border"
                | "title_bar_border"
                | "table_head"
                | "table_head_foreground"
                | "table_row_border"
                | "table_hover"
                | "table_active"
                | "table_active_border"
                | "status_error"
                | "status_success"
                | "status_warning"
                | "status_info"
        )
    }

    /// Returns the first color field whose value is not hexadecimal RGB or RGBA.
    pub fn invalid_color(&self) -> Option<&'static str> {
        macro_rules! check {
            ($($field:ident),+ $(,)?) => {
                $(
                    if self.$field.as_deref().is_some_and(|value| parse_color(value).is_none()) {
                        return Some(stringify!($field));
                    }
                )+
            };
        }

        check!(
            background,
            foreground,
            border,
            muted,
            overlay,
            overlay_foreground,
            muted_foreground,
            secondary,
            secondary_hover,
            secondary_active,
            control,
            control_hover,
            control_active,
            control_wide,
            primary,
            primary_foreground,
            primary_hover,
            danger,
            danger_foreground,
            danger_hover,
            popover,
            popover_foreground,
            progress_bar,
            selection,
            sidebar,
            sidebar_accent,
            sidebar_border,
            title_bar_border,
            table_head,
            table_head_foreground,
            table_row_border,
            table_hover,
            table_active,
            table_active_border,
            status_error,
            status_success,
            status_warning,
            status_info,
        );
        None
    }
}

/// What a control wears when it takes its colours from a cover rather than
/// from the theme: the fill, the fill it lifts to on hover, and the glyph on
/// top of both.
#[derive(Clone, Copy)]
pub struct CoverFill {
    pub background: Hsla,
    pub hover: Hsla,
    pub foreground: Hsla,
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub background: Hsla,
    pub foreground: Hsla,
    pub border: Hsla,
    pub muted: Hsla,
    pub overlay: Hsla,
    pub overlay_foreground: Hsla,
    pub muted_foreground: Hsla,
    pub secondary: Hsla,
    /// The hover and press fills. A hover shades the surface under it rather than replacing
    /// it, so a frosted menu or a table over artwork still reads through the row the pointer
    /// is on. Each colour is lifted to land where the old near-solid one did over the page it
    /// usually covers, so only what shows through a hover moved, not its contrast.
    pub secondary_hover: Hsla,
    pub secondary_active: Hsla,
    /// The translucent grey of a secondary button at rest, hovered and pressed. It tints whatever
    /// it stands on, so it reads over a coloured banner as well as over the page. A tint
    /// gives it its hue, and a theme file that sets a foreground but none of these gets them mixed
    /// from that.
    pub control: Hsla,
    pub control_hover: Hsla,
    pub control_active: Hsla,
    /// The quieter half of `control`, for a ground that lies flat on the page and is wide or always
    /// there: a text field, a segmented control, a switch that is off or a chip that is not
    /// chosen. Laid on itself it marks the chosen segment. What floats over content is glass
    /// instead.
    pub control_wide: Hsla,
    pub primary: Hsla,
    pub primary_foreground: Hsla,
    pub primary_hover: Hsla,
    pub danger: Hsla,
    pub danger_foreground: Hsla,
    pub danger_hover: Hsla,
    pub popover: Hsla,
    pub popover_foreground: Hsla,
    pub progress_bar: Hsla,
    pub selection: Hsla,
    pub sidebar: Hsla,
    /// The fill under the sidebar entry of the page that is open, thinned the way
    /// `secondary_hover` is and for the same reason.
    pub sidebar_accent: Hsla,
    pub sidebar_border: Hsla,
    pub title_bar_border: Hsla,
    pub table_head: Hsla,
    pub table_head_foreground: Hsla,
    pub table_row_border: Hsla,
    /// The one hover fill every row shares: table rows, cards, and sidebar entries alike. The
    /// built-in themes set it to half of `sidebar_accent`, so a hovered row reads lighter than
    /// the open page's entry.
    pub table_hover: Hsla,
    pub table_active: Hsla,
    pub table_active_border: Hsla,
    /// The hues of a status mark drawn on a popover, such as the icon of a toast that failed,
    /// succeeded, warns or informs. They are bright enough to read as an icon, unlike `danger`,
    /// which fills a button.
    pub status_error: Hsla,
    pub status_success: Hsla,
    pub status_warning: Hsla,
    pub status_info: Hsla,
    pub radius: Pixels,
    pub font_size: Pixels,
    pub metrics: Metrics,
    pub transparent: bool,
    /// What the window keeps of its own fill: 1 on an opaque window, less on a see-through one.
    pub opacity: f32,
    /// Whether the frosted treatments are painted. Read it through `ui::blurring` rather
    /// than reaching for the field, so every site asks the same question.
    pub blur: bool,
    /// Whether a see-through window asks the platform to blur the desktop behind it. Only
    /// `ui::backdrop` reads it.
    pub blur_window: bool,
    pub tint: Option<Hsla>,
    /// The cover's runner-up hue, carried beside the lead tint for two-colour
    /// surfaces like the fullscreen ambient background. The selection itself stays single.
    pub tint_secondary: Option<Hsla>,
}

impl Global for Theme {}

#[derive(Default)]
struct Transition {
    task: Option<Task<()>>,
}

impl Global for Transition {}

impl Theme {
    pub fn dark() -> Self {
        Self {
            background: rgb(0x0b0b0b).into(),
            foreground: rgb(0xfafafa).into(),
            border: rgba(0x50505066).into(),
            muted: rgb(0x262626).into(),
            overlay: rgba(0x0000008c).into(),
            overlay_foreground: rgb(0xfafafa).into(),
            muted_foreground: rgb(0x919191).into(),
            secondary: rgb(0x171717).into(),
            secondary_hover: rgba(0x36363666).into(),
            secondary_active: rgba(0x4d4d4d66).into(),
            control: rgba(0xfafafa18).into(),
            control_hover: rgba(0xfafafa26).into(),
            control_active: rgba(0xfafafa36).into(),
            control_wide: rgba(0xfafafa0d).into(),
            primary: rgb(0xfafafa).into(),
            primary_foreground: rgb(0x171717).into(),
            primary_hover: rgba(0xe5e5e5b3).into(),
            danger: rgb(0x7f1d1d).into(),
            danger_foreground: rgb(0xfef2f2).into(),
            danger_hover: rgba(0x8b2020b3).into(),
            popover: rgb(0x141414).into(),
            popover_foreground: rgb(0xfafafa).into(),
            progress_bar: rgb(0xf5f5f5).into(),
            selection: rgb(0x1d4ed8).into(),
            sidebar: rgb(0x070707).into(),
            sidebar_accent: rgba(0x50505066).into(),
            sidebar_border: rgb(0x181818).into(),
            title_bar_border: rgb(0x262626).into(),
            table_head: rgba(0x171717cc).into(),
            table_head_foreground: rgb(0x8a8a8a).into(),
            table_row_border: rgba(0x262626b3).into(),
            table_hover: rgba(0x50505033).into(),
            table_active: rgba(0x1e40af33).into(),
            table_active_border: rgb(0x1d4ed8).into(),
            status_error: rgb(0xff6369).into(),
            status_success: rgb(0x4ade80).into(),
            status_warning: rgb(0xfbbf24).into(),
            status_info: rgb(0x60a5fa).into(),
            radius: px(6.),
            font_size: px(14.),
            metrics: Metrics::default(),
            transparent: false,
            opacity: 1.,
            blur: false,
            blur_window: false,
            tint: None,
            tint_secondary: None,
        }
    }

    pub fn light() -> Self {
        Self {
            background: rgb(0xfafafa).into(),
            foreground: rgb(0x171717).into(),
            border: rgba(0x9b9b9b66).into(),
            muted: rgb(0xe5e5e5).into(),
            overlay: rgba(0x0000008c).into(),
            overlay_foreground: rgb(0xfafafa).into(),
            muted_foreground: rgb(0x5e5e5e).into(),
            secondary: rgb(0xf5f5f5).into(),
            secondary_hover: rgba(0xd5d5d566).into(),
            secondary_active: rgba(0xb7b7b766).into(),
            control: rgba(0x17171714).into(),
            control_hover: rgba(0x17171721).into(),
            control_active: rgba(0x17171730).into(),
            control_wide: rgba(0x1717170c).into(),
            primary: rgb(0x171717).into(),
            primary_foreground: rgb(0xfafafa).into(),
            primary_hover: rgba(0x262626b3).into(),
            danger: rgb(0xb91c1c).into(),
            danger_foreground: rgb(0xfef2f2).into(),
            danger_hover: rgba(0x991b1bc1).into(),
            popover: rgb(0xffffff).into(),
            popover_foreground: rgb(0x171717).into(),
            progress_bar: rgb(0x262626).into(),
            selection: rgb(0x2563eb).into(),
            sidebar: rgb(0xededed).into(),
            sidebar_accent: rgba(0xcdcdcd66).into(),
            sidebar_border: rgb(0xe4e4e4).into(),
            title_bar_border: rgb(0xd4d4d4).into(),
            table_head: rgba(0xf5f5f5e6).into(),
            table_head_foreground: rgb(0x666666).into(),
            table_row_border: rgba(0xd4d4d4b3).into(),
            table_hover: rgba(0xcdcdcd33).into(),
            table_active: rgba(0x2563eb1f).into(),
            table_active_border: rgb(0x2563eb).into(),
            status_error: rgb(0xdc2626).into(),
            status_success: rgb(0x16a34a).into(),
            status_warning: rgb(0xd97706).into(),
            status_info: rgb(0x2563eb).into(),
            radius: px(6.),
            font_size: px(14.),
            metrics: Metrics::default(),
            transparent: false,
            opacity: 1.,
            blur: false,
            blur_window: false,
            tint: None,
            tint_secondary: None,
        }
    }

    pub fn for_kind(kind: ThemeKind) -> Self {
        match kind {
            ThemeKind::System | ThemeKind::Dark => Self::dark(),
            ThemeKind::Light => Self::light(),
        }
    }

    pub fn tinted(mut self, tint: Hsla) -> Self {
        let dark = self.background.l < 0.5;

        macro_rules! wash {
            ($strength:expr, $($field:ident),+ $(,)?) => {
                $(self.$field = wash(self.$field, tint, $strength);)+
            };
        }

        wash!(
            SURFACE_TINT,
            background,
            secondary,
            secondary_hover,
            secondary_active,
            muted,
            popover,
            sidebar,
            sidebar_accent,
            table_head,
            table_hover,
        );
        for control in [
            &mut self.control,
            &mut self.control_hover,
            &mut self.control_active,
            &mut self.control_wide,
        ] {
            // A wash keeps the lightness, and one this near to white or black shows no hue.
            *control = Hsla {
                h: tint.h,
                s: tint.s.min(MAX_CONTROL_SATURATION),
                l: match dark {
                    true => CONTROL_DARK,
                    false => CONTROL_LIGHT,
                },
                a: control.a,
            };
        }
        wash!(
            BORDER_TINT,
            border,
            sidebar_border,
            title_bar_border,
            table_row_border,
        );
        wash!(
            TEXT_TINT,
            foreground,
            popover_foreground,
            muted_foreground,
            table_head_foreground,
        );

        self.accented(
            tint,
            tint.s.clamp(MIN_ACCENT_SATURATION, MAX_ACCENT_SATURATION),
        )
    }

    /// The theme with its controls, selection and progress in `hue` at `saturation`, its surfaces
    /// left as they are.
    fn accented(mut self, hue: Hsla, saturation: f32) -> Self {
        let dark = self.background.l < 0.5;
        let accent = |lightness| Hsla {
            h: hue.h,
            s: saturation,
            l: lightness,
            a: 1.,
        };

        self.primary = accent(if dark { 0.72 } else { 0.42 });
        self.primary_hover = Hsla {
            a: 0.7,
            ..accent(if dark { 0.82 } else { 0.34 })
        };
        self.primary_foreground = Hsla {
            s: hue.s.min(0.25),
            l: if dark { DARK_LABEL } else { 0.98 },
            ..self.primary
        };
        self.progress_bar = self.primary;
        self.selection = accent(if dark { 0.44 } else { 0.5 });
        self.table_active = Hsla {
            a: 0.22,
            ..self.selection
        };
        self.table_active_border = self.primary;
        self.muted_foreground = self.readable_muted(dark);
        self
    }

    /// `muted_foreground` moved away from the background just far enough to read at `READABLE`
    /// on every surface and fill secondary text sits on. A tint keeps each colour's lightness but
    /// not its luminance, so a saturated cover would otherwise sink secondary text into a selected
    /// row.
    fn readable_muted(&self, dark: bool) -> Hsla {
        let grounds = [self.background, self.popover, self.sidebar];
        let fills = [
            self.table_active,
            self.table_hover,
            self.secondary_active,
            self.secondary_hover,
            self.secondary,
            self.control,
            self.muted,
            self.sidebar_accent,
        ];
        let reads = |text: Hsla| {
            grounds.iter().all(|&ground| {
                contrast(text, ground) >= READABLE
                    && fills
                        .iter()
                        .all(|&fill| contrast(text, ground.blend(fill)) >= READABLE)
            })
        };
        let step = match dark {
            true => LIFT_STEP,
            false => -LIFT_STEP,
        };
        let mut text = self.muted_foreground;
        while !reads(text) && (0. ..=1.).contains(&(text.l + step)) {
            text.l += step;
        }
        text
    }

    /// The primary fill for a hue the theme is not wearing, so an element can
    /// carry a colour of its own while the theme stays put. Saturation and
    /// lightness are pinned the way `tinted` pins them, so every cover reads at
    /// the same weight and `primary_foreground` still sits on it.
    pub fn primary_of(&self, tint: Hsla) -> Hsla {
        Hsla {
            h: tint.h,
            s: tint.s.clamp(MIN_ACCENT_SATURATION, MAX_ACCENT_SATURATION),
            l: match self.background.l < 0.5 {
                true => 0.72,
                false => 0.42,
            },
            a: 1.,
        }
    }

    /// The colours a control wears over `cover`, or the theme's own primary when
    /// the art has not been sampled yet. Art that names a hue keeps the accent
    /// weights, so every cover reads at the same strength; art that names none
    /// goes neutral against its own lightness, since a black sleeve and a white
    /// one both want a control the theme's colour would only hide.
    pub fn cover_fill(&self, cover: Option<CoverPalette>) -> CoverFill {
        let Some(cover) = cover else {
            return CoverFill {
                background: self.primary,
                hover: self.primary_hover,
                foreground: self.primary_foreground,
            };
        };
        let dark = self.background.l < 0.5;

        let Some(tint) = cover.primary else {
            let (background, hover, foreground) = match cover.lightness < NEUTRAL_PIVOT {
                true => (0.88, 0.97, 0.1),
                false => (0.16, 0.06, 0.94),
            };
            let grey = |l, a| Hsla { h: 0., s: 0., l, a };

            return CoverFill {
                background: grey(background, 1.),
                hover: grey(hover, 0.7),
                foreground: grey(foreground, 1.),
            };
        };

        CoverFill {
            background: self.primary_of(tint),
            hover: self.primary_hover_of(tint),
            foreground: Hsla {
                s: tint.s.min(0.25),
                l: match dark {
                    true => 0.08,
                    false => 0.98,
                },
                ..self.primary_of(tint)
            },
        }
    }

    /// The fill `primary_of` lifts to on hover, for the same hue. Follows the
    /// theme's own polarity: lighter than the base on a dark theme, darker on a
    /// light one, and less transparent either way.
    pub fn primary_hover_of(&self, tint: Hsla) -> Hsla {
        Hsla {
            a: 0.7,
            l: match self.background.l < 0.5 {
                true => 0.82,
                false => 0.34,
            },
            ..self.primary_of(tint)
        }
    }

    /// The accent this theme carries once `tint` has washed through it, which
    /// is what `tinted` stores in `selection`. Exposed so a caller can resolve
    /// a cover hue the theme's own fade has not arrived at yet.
    pub fn accent(&self, tint: Hsla) -> Hsla {
        Hsla {
            h: tint.h,
            s: tint.s.clamp(MIN_ACCENT_SATURATION, MAX_ACCENT_SATURATION),
            l: match self.background.l < 0.5 {
                true => 0.44,
                false => 0.5,
            },
            a: 1.,
        }
    }

    pub fn mixed(&self, other: &Self, delta: f32) -> Self {
        let mut theme = *other;
        macro_rules! mix_color {
            ($($field:ident),+ $(,)?) => {
                $(theme.$field = mix(self.$field, other.$field, delta);)+
            };
        }

        mix_color!(
            background,
            foreground,
            border,
            muted,
            overlay,
            overlay_foreground,
            muted_foreground,
            secondary,
            secondary_hover,
            secondary_active,
            control,
            control_hover,
            control_active,
            control_wide,
            primary,
            primary_foreground,
            primary_hover,
            danger,
            danger_foreground,
            danger_hover,
            popover,
            popover_foreground,
            progress_bar,
            selection,
            sidebar,
            sidebar_accent,
            sidebar_border,
            title_bar_border,
            table_head,
            table_head_foreground,
            table_row_border,
            table_hover,
            table_active,
            table_active_border,
            status_error,
            status_success,
            status_warning,
            status_info,
        );
        theme
    }

    pub fn with_overrides(mut self, overrides: &ThemeOverrides) -> Self {
        macro_rules! apply_color {
            ($field:ident) => {
                if let Some(value) = overrides.$field.as_deref().and_then(parse_color) {
                    self.$field = value;
                }
            };
        }

        apply_color!(background);
        apply_color!(foreground);
        if overrides.foreground.is_some() {
            for control in [
                &mut self.control,
                &mut self.control_hover,
                &mut self.control_active,
                &mut self.control_wide,
            ] {
                *control = self.foreground.alpha(control.a);
            }
        }
        apply_color!(border);
        apply_color!(muted);
        apply_color!(overlay);
        apply_color!(overlay_foreground);
        apply_color!(muted_foreground);
        apply_color!(secondary);
        apply_color!(secondary_hover);
        apply_color!(secondary_active);
        apply_color!(control);
        apply_color!(control_hover);
        apply_color!(control_active);
        apply_color!(control_wide);
        apply_color!(primary);
        apply_color!(primary_foreground);
        apply_color!(primary_hover);
        apply_color!(danger);
        apply_color!(danger_foreground);
        apply_color!(danger_hover);
        apply_color!(popover);
        apply_color!(popover_foreground);
        apply_color!(progress_bar);
        apply_color!(selection);
        apply_color!(sidebar);
        apply_color!(sidebar_accent);
        apply_color!(sidebar_border);
        apply_color!(title_bar_border);
        apply_color!(table_head);
        apply_color!(table_head_foreground);
        apply_color!(table_row_border);
        apply_color!(table_hover);
        apply_color!(table_active);
        apply_color!(table_active_border);
        apply_color!(status_error);
        apply_color!(status_success);
        apply_color!(status_warning);
        apply_color!(status_info);

        if let Some(radius) = overrides.radius {
            self.radius = px(radius.clamp(0., 24.));
        }
        if let Some(font_size) = overrides.font_size {
            self.font_size = px(font_size.clamp(10., 24.));
        }
        self
    }

    /// Thins every fill the window draws, so a see-through window stays one
    /// surface instead of a sheet of glass with opaque slabs floating on it.
    ///
    /// `opacity` is what the window itself keeps. The page background and the
    /// chrome's follow it all the way down, so each still paints its own part of
    /// the window once. The edges between them fade with them down to a faint
    /// line. Anything painted over them, such as a field, a card or a hover, keeps
    /// a floor, because it reads as a layer above the glass and has to stay
    /// legible once the glass is gone. The table head is flattened first, since it
    /// is a tint meant to sit on an opaque page and veiling the two layers
    /// separately makes it read solid.
    ///
    /// `popover` is left out. A menu, a modal or a toast covers content rather
    /// than wallpaper, so thinning it only lets the page bleed through the thing
    /// that was raised to be read.
    fn see_through(&mut self, opacity: f32) {
        let clearing = clearing(opacity);
        let weight = |full: f32| 1. - (1. - full) * clearing;

        self.table_head = veil(
            self.background.blend(self.table_head),
            opacity,
            HEADER_FLOOR,
        )
        .opacity(weight(HEADER_WEIGHT));

        self.background = veil(self.background, opacity, 0.);
        self.sidebar = veil(self.sidebar, opacity, 0.);
        self.sidebar_border = veil(self.sidebar_border, opacity, EDGE_FLOOR);
        self.title_bar_border = veil(self.title_bar_border, opacity, EDGE_FLOOR);

        for surface in [
            &mut self.sidebar_accent,
            &mut self.secondary,
            &mut self.secondary_hover,
            &mut self.secondary_active,
            &mut self.control,
            &mut self.control_hover,
            &mut self.control_active,
            &mut self.control_wide,
            &mut self.muted,
            &mut self.table_hover,
            &mut self.table_active,
        ] {
            *surface = veil(*surface, opacity, SURFACE_FLOOR).opacity(weight(SURFACE_WEIGHT));
        }
    }

    pub fn for_look(look: Look, overrides: &ThemeOverrides) -> Self {
        let base = px(overrides
            .font_size
            .unwrap_or(look.font)
            .clamp(MIN_FONT, MAX_FONT));
        let mut theme = Self::for_kind(look.kind);

        if let Some(tint) = look.tint {
            theme = theme.tinted(tint);
        }
        theme.radius = look.rounding.radius();
        theme = theme.with_overrides(overrides);
        // a system may name a grey, whose hue means nothing once it is saturated
        if let Some(accent) = look.accent.filter(|_| look.tint.is_none()) {
            theme = theme.accented(accent, accent.s.min(MAX_ACCENT_SATURATION));
            // a yellow or a green is far brighter than its lightness says
            if contrast(theme.primary_foreground, theme.primary) < LEGIBLE {
                theme.primary_foreground.l = DARK_LABEL;
            }
        }
        theme.opacity = match look.transparent {
            true => 1. - look.transparency.clamp(0., MAX_TRANSPARENCY),
            false => 1.,
        };
        if look.transparent {
            theme.see_through(theme.opacity);
        }
        theme.font_size = base;
        theme.metrics = Metrics::new(base, look.rows);
        theme.transparent = look.transparent;
        theme.blur = look.blur;
        theme.blur_window = look.blur_window;
        theme.tint = look.tint;
        theme.tint_secondary = look.tint_secondary;
        theme
    }

    /// The corner radius of a control `height` tall. Round enough corners turn it into a capsule,
    /// and an icon as wide as tall into a circle, while Square and Subtle ones keep the radius.
    pub fn capsule(&self, height: Pixels) -> Pixels {
        match self.radius >= Rounding::Rounded.radius() {
            true => height / 2.,
            false => self.radius.min(height / 2.),
        }
    }

    /// The corner radius of a cover `side` across. It follows the side rather than the theme's
    /// radius alone, so no cover comes near a circle, which would read as an artist.
    pub fn cover_radius(&self, side: Pixels) -> Pixels {
        let (thumb, card) = (THUMB * COVER_THUMB, CARD * COVER_CARD);
        let most = match side {
            side if side <= THUMB => side * COVER_THUMB,
            side if side >= CARD => side * COVER_CARD,
            side => thumb + (card - thumb) * ((side - THUMB) / (CARD - THUMB)),
        };
        let (rounded, round) = (Rounding::Rounded.radius(), Rounding::Round.radius());
        let share = match self.radius <= rounded {
            true => self.radius / rounded * COVER_ROUNDED,
            false => {
                let past = ((self.radius - rounded) / (round - rounded)).min(1.);
                COVER_ROUNDED + (1. - COVER_ROUNDED) * past
            }
        };
        most * share
    }

    /// The colour of the outline along the edge of a cover, which sets one in the colour of the
    /// page off from it.
    pub fn cover_outline(&self) -> Hsla {
        self.foreground.opacity(match self.background.l < 0.5 {
            true => COVER_OUTLINE.0,
            false => COVER_OUTLINE.1,
        })
    }

    /// The corner radius of a ground that keeps `room` around a cover `side` across, so that the two
    /// curves run alongside each other. A square cover stands on a square ground.
    pub fn cover_ground(&self, side: Pixels, room: Pixels) -> Pixels {
        match self.cover_radius(side) {
            cover if cover > Pixels::ZERO => cover + room,
            _ => Pixels::ZERO,
        }
    }

    /// The corner radius of a raised panel that holds rows, such as a menu. It is a little
    /// rounder than the rows themselves, which `tucked` keeps concentric inside it.
    pub fn panel_radius(&self) -> Pixels {
        (self.radius * PANEL_ROUNDING).min(Rounding::Round.radius())
    }

    pub fn text(&self, step: Text) -> Pixels {
        px((self.font_size / px(1.) * step.ratio()).round())
    }

    pub fn init(look: Look, overrides: &ThemeOverrides, cx: &mut App) {
        cx.set_global(Self::for_look(resolve(look, cx), overrides));
    }

    pub fn set(look: Look, overrides: &ThemeOverrides, cx: &mut App) {
        cx.default_global::<Transition>().task = None;
        cx.set_global(Self::for_look(resolve(look, cx), overrides));
        cx.refresh_windows();
    }

    pub fn fade(look: Look, overrides: &ThemeOverrides, cx: &mut App) {
        let from = *cx.theme();
        let to = Self::for_look(resolve(look, cx), overrides);

        cx.default_global::<Transition>().task = None;
        cx.set_global(from.mixed(&to, 0.));
        cx.refresh_windows();

        let task = cx.spawn(async move |cx| {
            let start = Instant::now();
            loop {
                cx.background_executor().timer(FRAME).await;

                let delta = start.elapsed().as_secs_f32() / FADE.as_secs_f32();
                let step = match delta >= 1. {
                    true => to,
                    false => from.mixed(&to, ease_out(delta)),
                };
                cx.update(|cx| {
                    cx.set_global(step);
                    cx.refresh_windows();
                });

                if delta >= 1. {
                    break;
                }
            }
        });
        cx.default_global::<Transition>().task = Some(task);
    }
}

fn resolve(look: Look, cx: &App) -> Look {
    Look {
        kind: look.kind.resolved(cx),
        ..look
    }
}

/// How far the cuts have set in on a window that keeps `opacity` of itself, from 0 on an
/// opaque window to 1 once it lets through `CLEAR_RAMP` of the desktop or more.
fn clearing(opacity: f32) -> f32 {
    ((1. - opacity) / CLEAR_RAMP).clamp(0., 1.)
}

/// Thins one fill for a window that keeps `opacity` of itself, leaving `floor`
/// of the fill behind when the window keeps nothing. The fill's own alpha is a
/// factor, not a target, so a tint stays a tint.
fn veil(color: Hsla, opacity: f32, floor: f32) -> Hsla {
    Hsla {
        a: color.a * (opacity + (1. - opacity) * floor),
        ..color
    }
}

fn ease_out(delta: f32) -> f32 {
    1. - (1. - delta.clamp(0., 1.)).powi(3)
}

fn wash(base: Hsla, tint: Hsla, strength: f32) -> Hsla {
    Hsla {
        h: tint.h,
        s: (base.s + tint.s * strength).min(MAX_WASH_SATURATION),
        l: base.l,
        a: base.a,
    }
}

/// The WCAG contrast ratio between two opaque colours, from 1 to 21.
pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The WCAG relative luminance of a colour, ignoring its alpha.
fn luminance(color: Hsla) -> f32 {
    let Rgba { r, g, b, .. } = color.to_rgb();
    let linear = |c: f32| match c <= 0.04045 {
        true => c / 12.92,
        false => ((c + 0.055) / 1.055).powf(2.4),
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn parse_color(value: &str) -> Option<Hsla> {
    let value = value
        .trim()
        .strip_prefix('#')
        .unwrap_or_else(|| value.trim());
    let parsed = u32::from_str_radix(value, 16).ok()?;
    match value.len() {
        6 => Some(rgb(parsed).into()),
        8 => Some(rgba(parsed).into()),
        _ => None,
    }
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TINT: Hsla = Hsla {
        h: 0.55,
        s: 0.7,
        l: 0.5,
        a: 1.,
    };

    #[test]
    fn tinting_keeps_surface_contrast() {
        let base = Theme::dark();
        let tinted = base.tinted(TINT);

        assert_eq!(tinted.background.l, base.background.l);
        assert_eq!(tinted.secondary.l, base.secondary.l);
        assert_eq!(tinted.background.h, TINT.h);
        assert!(tinted.background.s > base.background.s);
    }

    #[test]
    fn tinting_recolours_accents_per_polarity() {
        let dark = Theme::dark().tinted(TINT);
        let light = Theme::light().tinted(TINT);

        assert_eq!(dark.primary.h, TINT.h);
        assert_eq!(dark.progress_bar, dark.primary);
        assert!(dark.primary.l > dark.background.l);
        assert!(light.primary.l < light.background.l);
    }

    #[test]
    fn mixing_runs_from_one_palette_to_the_other() {
        let from = Theme::dark();
        let to = Theme::light();

        let start = from.mixed(&to, 0.);
        let middle = from.mixed(&to, 0.5);
        let end = from.mixed(&to, 1.);

        assert!((start.background.l - from.background.l).abs() < 0.01);
        assert!((end.background.l - to.background.l).abs() < 0.01);
        assert!(middle.background.l > from.background.l);
        assert!(middle.background.l < to.background.l);
    }

    #[test]
    fn mixing_adopts_the_target_metrics_immediately() {
        let from = Theme::dark();
        let to = Theme::light().tinted(TINT);

        let start = from.mixed(&to, 0.);

        assert_eq!(start.radius, to.radius);
        assert_eq!(start.font_size, to.font_size);
        assert_eq!(start.tint, to.tint);
    }

    #[test]
    fn a_theme_file_mixes_its_controls_from_its_own_foreground() {
        let foreground: Hsla = rgb(0x405055).into();
        let paper = ThemeOverrides {
            foreground: Some("#405055".to_owned()),
            control_active: Some("#ff000080".to_owned()),
            ..ThemeOverrides::default()
        };
        let theme = Theme::dark().with_overrides(&paper);

        assert_eq!(theme.control, foreground.alpha(Theme::dark().control.a));
        assert_eq!(theme.control_active, rgba(0xff000080).into());
    }

    #[test]
    fn a_tint_colours_the_controls_without_making_them_heavier() {
        let tint = gpui::hsla(0.6, 0.6, 0.5, 1.);
        for plain in [Theme::dark(), Theme::light()] {
            let (rest, tinted) = (plain.control, plain.tinted(tint).control);
            assert_eq!(tinted.a, rest.a);
            let rgb = plain.background.blend(tinted).to_rgb();
            assert!(rgb.b - rgb.r > 0.02, "{rgb:?}");
        }
    }

    #[test]
    fn a_ground_follows_the_cover_on_it_and_stays_square_with_it() {
        for rounding in Rounding::ALL {
            let theme = Theme {
                radius: rounding.radius(),
                ..Theme::dark()
            };
            let ground = theme.cover_ground(px(76.), px(10.));
            match rounding {
                Rounding::Square => assert_eq!(ground, px(0.)),
                _ => assert_eq!(ground, theme.cover_radius(px(76.)) + px(10.)),
            }
        }
    }

    #[test]
    fn only_round_corners_turn_a_control_into_a_capsule() {
        let radius = |rounding: Rounding| {
            let theme = Theme {
                radius: rounding.radius(),
                ..Theme::dark()
            };
            theme.capsule(px(32.))
        };
        assert_eq!(
            Rounding::ALL.map(radius),
            [px(0.), px(6.), px(16.), px(16.)]
        );
    }

    #[test]
    fn no_cover_rounds_past_the_phone() {
        let radius = |rounding: Rounding, side: f32| {
            let theme = Theme {
                radius: rounding.radius(),
                ..Theme::dark()
            };
            theme.cover_radius(px(side)) / px(side)
        };
        for side in [20., 36., 52., 100., 156., 192., 600.] {
            let shares = Rounding::ALL.map(|rounding| radius(rounding, side));
            assert_eq!(shares[0], 0.);
            assert!(shares.is_sorted(), "{side}");
            assert!(shares[3] < 0.231, "{side}");
        }
        assert!((radius(Rounding::Rounded, 192.) - 0.08).abs() < 0.001);
        assert!((radius(Rounding::Round, 192.) - 0.11).abs() < 0.001);
    }

    #[test]
    fn a_grey_accent_stays_grey_and_leaves_the_surfaces() {
        let grey = Hsla { s: 0., ..TINT };
        let look = Look {
            kind: ThemeKind::Dark,
            rounding: Rounding::Subtle,
            font: 14.,
            rows: RowSize::default(),
            transparent: false,
            transparency: 0.,
            blur: false,
            blur_window: false,
            tint: None,
            tint_secondary: None,
            accent: Some(grey),
        };
        let overrides = ThemeOverrides {
            background: Some("#101010".to_owned()),
            primary: Some("#ff0000".to_owned()),
            ..ThemeOverrides::default()
        };

        let theme = Theme::for_look(look, &overrides);

        assert_eq!(theme.primary.s, 0.);
        assert_eq!(theme.background, rgb(0x101010).into());

        let covered = Theme::for_look(
            Look {
                tint: Some(TINT),
                ..look
            },
            &ThemeOverrides::default(),
        );
        assert_eq!(covered.primary, Theme::dark().tinted(TINT).primary);
    }

    #[test]
    fn a_label_reads_on_every_accent() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            for hue in 0..36 {
                let look = Look {
                    kind,
                    rounding: Rounding::Subtle,
                    font: 14.,
                    rows: RowSize::default(),
                    transparent: false,
                    transparency: 0.,
                    blur: false,
                    blur_window: false,
                    tint: None,
                    tint_secondary: None,
                    accent: Some(gpui::hsla(hue as f32 / 36., 1., 0.5, 1.)),
                };
                let theme = Theme::for_look(look, &ThemeOverrides::default());
                let ratio = contrast(theme.primary_foreground, theme.primary);
                assert!(ratio >= LEGIBLE, "{hue} reads at {ratio}");
            }
        }
    }

    #[test]
    fn overrides_win_over_the_tint() {
        let look = Look {
            kind: ThemeKind::Dark,
            rounding: Rounding::Subtle,
            font: 14.,
            rows: RowSize::default(),
            transparent: false,
            transparency: 0.,
            blur: false,
            blur_window: false,
            tint: Some(TINT),
            tint_secondary: None,
            accent: None,
        };
        let overrides = ThemeOverrides {
            background: Some("#101010".to_owned()),
            ..ThemeOverrides::default()
        };

        let theme = Theme::for_look(look, &overrides);

        assert_eq!(theme.background, rgb(0x101010).into());
        assert_eq!(theme.tint, Some(TINT));
    }
}
