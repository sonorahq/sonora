use gpui::prelude::*;
use gpui::{App, ElementId, Hsla, Pixels, div, px};

use crate::motion::Fading as _;
use crate::theme::ActiveTheme as _;
use crate::wallpaper::Backed;

/// How much of the popover colour a glass control keeps over what it blurs.
pub const GLASS_FILL: f32 = 0.2;
/// How hard a glass control blurs what is behind it.
pub const GLASS_BLUR: Pixels = px(8.);
/// Raised surfaces retain contrast even over bright artwork, while a faint backdrop remains visible.
const POPOVER_FILL: f32 = 0.82;
/// How far a frosted bar mixes what passes under it towards the popover colour, how far it
/// blurs it and how much it saturates it first. The fill and the blur are thicker than a
/// menu's, since a bar sits over the page for good and its text has to read over whatever
/// scrolls by. The saturation lets the colours under the fill come through as a glow, so the
/// bar still reads as glass.
pub const BAR_FILL: f32 = 0.7;
const BAR_BLUR: Pixels = px(18.);
const BAR_SATURATION: f32 = 1.8;

/// Whether a surface that only frosts for the look of it should frost at all. A backdrop blur
/// is the priciest thing the renderer does per frame, so the setting turns those off and each
/// one falls back to a flat fill. The settings header and the fullscreen chrome frost whatever
/// it answers: their haze is what keeps text readable over the content passing under it.
pub fn blurring(cx: &App) -> bool {
    cx.theme().blur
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
    /// Styles the element as frosted glass: a faint popover fill over a hard blur of whatever
    /// it floats on. Over a flat colour the blur shows nothing, so the fill is all that
    /// separates the control from the page there. A site the blur setting reaches asks
    /// `blurring` before calling this, since the thin fill needs the wash to read.
    fn glass(self, cx: &App) -> Self {
        let theme = cx.theme();
        self.bg(theme.popover.opacity(GLASS_FILL))
            .backdrop_blur(GLASS_BLUR)
    }

    /// Gives a raised panel the same fill, foreground and backdrop blur as a context menu.
    fn popover_surface(self, cx: &App) -> Self {
        let element = self
            .bg(popover_fill(cx))
            .text_color(cx.theme().popover_foreground);
        match blurring(cx) {
            true => element.frost(),
            false => element,
        }
    }

    /// Styles chrome that stays over scrolling content, the player bar and a table's head: a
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

    /// Styles chrome pinned over a page's scrolling content, a table's head or a page's compact
    /// header. An opaque window takes a context menu's material, and a see-through one the
    /// player bar's, since the menu's would read solid there. The caller asks `blurring` first.
    /// Chrome that fades in fades its opacity rather than the blur's width: the renderer steps
    /// between blur passes as a width grows, while the opacity mixes one blurred copy in evenly.
    fn pinned_glass(self, cx: &App) -> Self {
        match cx.theme().transparent {
            true => self.bar_surface(cx),
            false => self.popover_surface(cx),
        }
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
        self.child(
            div()
                .absolute()
                .inset_0()
                .rounded(radius)
                .frost()
                .fading(id),
        )
    }
}

impl<T: Styled> Glass for T {}
