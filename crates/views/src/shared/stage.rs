use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Entity, Pixels, StyleRefinement, Window, div, point};

use state::Sonora;
use ui::{ActiveTheme as _, Scrollbar, snapped};

use crate::chrome::Chrome;
use crate::shared::banner::Banner;

/// A page's hero with a banner behind it, bled to the edges of the content area and up over the
/// page's top padding, which has to be `metrics.inset`. The hero stands lower to leave the banner
/// room. Without a banner, with blurs off or with `backdrops` off in settings.toml, the hero
/// keeps its place and nothing lies behind it.
///
/// The banner is laid out where it stands with the page at its top and only drawn moved by the
/// scroll, so the page's clip never cuts into its blurs. A blur cut by a clip stops at the cut,
/// and a banner scrolled under the page's top edge would change shape as it went.
#[derive(IntoElement)]
pub(crate) struct Stage {
    base: Div,
    hero: AnyElement,
    /// The scrollbar of the page the stage scrolls in.
    bar: Entity<Scrollbar>,
    behind: Option<Behind>,
}

/// What a stage lays behind its hero.
enum Behind {
    /// The cover washed down to its colours, or only its room while the cover is still unknown.
    Cover {
        url: Option<String>,
        preview: Option<String>,
    },
    Accent,
}

impl Stage {
    pub(crate) fn new(hero: impl IntoElement, bar: &Entity<Scrollbar>) -> Self {
        Self {
            base: div(),
            hero: hero.into_any_element(),
            bar: bar.clone(),
            behind: None,
        }
    }

    /// Lays the cover at `url` behind the hero, washed down to its colours, drawing `preview`
    /// until it has been decoded. With no `url` yet the stage keeps the banner's room, so a
    /// skeleton stands where the hero will.
    pub(crate) fn cover(mut self, url: Option<String>, preview: Option<String>) -> Self {
        self.behind = Some(Behind::Cover { url, preview });
        self
    }

    /// Lays the theme's accent, darkened toward the page colour, behind the hero, for a page with
    /// no picture of its own.
    pub(crate) fn accent(mut self) -> Self {
        self.behind = Some(Behind::Accent);
        self
    }

    /// Whether a stage given something to lay behind its hero draws it, which is when the hero
    /// should take `PageHero::shadowed`.
    pub(crate) fn shown(cx: &App) -> bool {
        Sonora::global(cx).settings.read(cx).backdrops() && ui::effects()
    }
}

impl Styled for Stage {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Stage {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let overrides = std::mem::take(self.base.style());
        let metrics = cx.theme().metrics;
        let inset = metrics.inset;
        let mut stage = div().relative().px(inset);
        stage.style().refine(&overrides);
        let Some(behind) = self.behind.filter(|_| Self::shown(cx)) else {
            return stage.child(self.hero);
        };
        let span = Chrome::content(window, cx);
        let rise = snapped(Banner::rise(span, inset, metrics.cover, true), window);
        let (height, hero) = (inset + rise + metrics.cover, inset + rise);
        let sides = Chrome::sides(Pixels::ZERO, window, cx);
        let scrolled = self.bar.read(cx).offset();
        if scrolled >= height {
            return stage.pt(rise).child(self.hero);
        }
        let banner = match behind {
            Behind::Cover { url: None, .. } => None,
            Behind::Cover {
                url: Some(url),
                preview,
            } => Some(
                div()
                    .absolute()
                    .top(scrolled - inset)
                    .left(-sides.left)
                    .right(-sides.right)
                    .layer_translate(point(Pixels::ZERO, -scrolled))
                    .child(
                        Banner::new(url, span, height, hero)
                            .washed(metrics.cover)
                            .preview(preview),
                    ),
            ),
            // The accent has no blur for a clip to cut, and a layer of its own would band its
            // gradient, so it scrolls with the page as it is.
            Behind::Accent => Some(
                div()
                    .absolute()
                    .top(-inset)
                    .left(-sides.left)
                    .right(-sides.right)
                    .child(Banner::accent(span, height, hero)),
            ),
        };
        stage.pt(rise).children(banner).child(self.hero)
    }
}
