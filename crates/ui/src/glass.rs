use gpui::prelude::*;
use gpui::{App, ElementId, Hsla, Pixels, div, px};

use crate::motion::Fading as _;
use crate::smooth::Smooth as _;
use crate::theme::ActiveTheme as _;
use crate::wallpaper::Backed;

/// How much of the popover colour a glass control keeps over what it blurs.
pub const GLASS_FILL: f32 = 0.16;
/// How hard a glass control blurs what is behind it.
pub const GLASS_BLUR: Pixels = px(14.);
/// Raised surfaces retain contrast even over bright artwork, while a faint backdrop remains visible.
const POPOVER_FILL: f32 = 0.58;
/// How far a frosted bar mixes what passes under it towards the popover colour, how far it
/// blurs it and how much it saturates it first. The fill and the blur are thicker than a
/// menu's, since a bar sits over the page for good and its text has to read over whatever
/// scrolls by. The saturation lets the colours under the fill come through as a glow, so the
/// bar still reads as glass.
pub const BAR_FILL: f32 = 0.52;
const BAR_BLUR: Pixels = px(26.);
const BAR_SATURATION: f32 = 2.;
/// How hard a chrome pane blurs the wallpaper or page behind it.
const PANE_BLUR: Pixels = px(24.);
/// How much a frosted pane saturates what passes under it, so the wallpaper glows through it.
const PANE_SATURATION: f32 = 1.7;
/// How far a chrome pane mixes the blurred backdrop towards the popover colour.
const PANE_TINT: f32 = 0.2;
/// How much of its own colour a floating tile keeps over what it blurs.
const TILE_FILL: f32 = 0.26;
/// How hard a floating tile blurs the wallpaper or page behind it.
const TILE_BLUR: Pixels = px(18.);
/// How much a floating tile saturates the wallpaper under it.
const TILE_SATURATION: f32 = 1.45;

/// Whether a surface that only frosts for the look of it should frost at all. A backdrop blur
/// is the priciest thing the renderer does per frame, so the setting turns those off and each
/// one falls back to a flat fill. The settings header and the fullscreen chrome frost whatever
/// it answers: their haze is what keeps text readable over the content passing under it.
pub fn blurring(cx: &App) -> bool {
    cx.theme().blur
}

/// Whether the window is see-through and frosted treatments are painted: the full glass look.
pub fn glassy(cx: &App) -> bool {
    blurring(cx) && cx.theme().transparent
}

/// The fill shared by context menus and raised translucent panels. With blur disabled it
/// becomes opaque, since there is no wash behind the text to preserve its contrast.
pub fn popover_fill(cx: &App) -> Hsla {
    let theme = cx.theme();
    match blurring(cx) {
        true => theme.popover.opacity(POPOVER_FILL),
        false => theme.popover,
    }
}

/// The frosted looks of a surface over what it floats on.
pub trait Glass: Styled + Sized {
    /// Styles a control that floats over content as frosted glass: a faint popover fill over a
    /// hard blur of what it floats on, inside a hairline. It is dark, and what scrolls under it
    /// is all that lightens it. With the blur setting off the fill is solid, so the content never
    /// runs into the control's text.
    fn glass(self, cx: &App) -> Self {
        let theme = cx.theme();
        let element = self.border_1().border_color(theme.border);
        match blurring(cx) {
            true => element
                .bg(theme.popover.opacity(GLASS_FILL))
                .backdrop_blur(GLASS_BLUR)
                .backdrop_saturate(PANE_SATURATION)
                .backdrop_tint(theme.popover, GLASS_FILL),
            false => element.bg(theme.popover),
        }
    }

    /// Gives a raised panel the same fill, foreground and saturated backdrop blur as a context
    /// menu, with a bright hairline edge so it reads as a pane of glass over the app.
    fn popover_surface(self, cx: &App) -> Self {
        let theme = cx.theme();
        let element = self
            .bg(popover_fill(cx))
            .text_color(theme.popover_foreground);
        match blurring(cx) {
            true => element
                .backdrop_blur(PANE_BLUR)
                .backdrop_saturate(PANE_SATURATION)
                .backdrop_tint(theme.popover, PANE_TINT)
                .border_1()
                .border_color(theme.foreground.opacity(GLASS_FILL * 2.)),
            false => element,
        }
    }

    /// Gives a wide glass pane — the window body, the title bar, a sidebar or the player bar — a
    /// frosted backdrop that lets the desktop glow through while keeping the content legible.
    fn pane_glass(self, cx: &App) -> Self {
        let theme = cx.theme();
        match glassy(cx) {
            true => self
                .backdrop_blur(PANE_BLUR)
                .backdrop_saturate(PANE_SATURATION)
                .backdrop_tint(theme.popover, PANE_TINT),
            false => self,
        }
    }

    /// Gives the window's main body its own pane of frosted glass, thinner than the chrome so
    /// the wallpaper reads clearly through the page while the whole surface still looks glassy.
    fn body_glass(self, cx: &App) -> Self {
        let theme = cx.theme();
        match glassy(cx) {
            true => self
                .bg(theme.background.opacity(theme.background.a * 0.72))
                .pane_glass(cx),
            false => self.bg(theme.background),
        }
    }

    /// Styles a card or tile that floats over the desktop as a frosted pane with a specular
    /// hairline edge and a shadow that lifts it off the wallpaper.
    fn tile_glass(self, cx: &App) -> Self {
        let theme = cx.theme();
        match glassy(cx) {
            true => self
                .backdrop_blur(TILE_BLUR)
                .backdrop_saturate(TILE_SATURATION)
                .backdrop_tint(theme.popover, TILE_FILL)
                .border_1()
                .border_color(theme.foreground.opacity(GLASS_FILL * 1.8))
                .shadow_md(),
            false => self,
        }
    }

    /// Draws a glass rim inside the element's own bounds, with a soft shadow, so artwork reads
    /// as a pane of glass floating over the wallpaper. The element must be relative.
    fn art_rim(self, radius: Pixels, cx: &App) -> Self
    where
        Self: ParentElement,
    {
        let theme = cx.theme();
        match glassy(cx) {
            true => self
                .shadow_md()
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .smooth(radius)
                        .border_1()
                        .border_color(theme.foreground.opacity(GLASS_FILL * 1.6)),
                ),
            false => self,
        }
    }

    /// Styles chrome that stays over scrolling content, the player bar above all: a
    /// wide, saturated blur mixed most of the way to the popover colour at the window's own
    /// opacity. On a see-through window the bar then hides most of what scrolls under it, and
    /// over the page's own ground lets the desktop through as much as the page does. Artwork
    /// under it hides the desktop itself, and the bar keeps a little of that density there, as
    /// glass would. A window with an image behind it is opaque, so there the bar lets the image
    /// under it through by the share the desktop would have had. That lets more of the page
    /// under the bar through as well, and the saturation tuned for the thick fill is eased by
    /// as much, or covers passing under the bar would glow twice as hard. The caller asks
    /// `blurring` first, since without the blur the text would sit on the bare page.
    fn bar_surface(self, cx: &App) -> Self {
        let theme = cx.theme();
        let (tint, fill, saturation) = match Backed::get(cx) {
            true => {
                let fill = BAR_FILL * theme.opacity;
                let kept = (1. - BAR_FILL) / (1. - fill);
                (theme.popover, fill, 1. + (BAR_SATURATION - 1.) * kept)
            }
            false => (
                theme.popover.opacity(theme.opacity),
                BAR_FILL,
                BAR_SATURATION,
            ),
        };
        self.backdrop_blur(BAR_BLUR)
            .backdrop_saturate(saturation)
            .backdrop_tint(tint, fill)
    }

    /// Blurs what is behind the element by the glass width and nothing more, for a hover fill
    /// that is already translucent. Only hovers that float over real content go through it. On
    /// flat paint the blur shows nothing, so those stay plain fills. The caller asks `blurring`
    /// first, since this one has no theme to read.
    fn frost(self) -> Self {
        self.backdrop_blur(GLASS_BLUR)
    }

    /// Lays a glass blur rounded by `radius` under the element's later children, fading in as
    /// `id` the way an entrance does. A surface whose entrance is a paint filter frosts this way,
    /// since the renderer drops a backdrop inside a filtered layer. The element must be relative.
    fn frost_under(self, radius: Pixels, id: impl Into<ElementId>) -> Self
    where
        Self: ParentElement,
    {
        self.child(div().absolute().inset_0().smooth(radius).frost().fading(id))
    }
}

impl<T: Styled> Glass for T {}
