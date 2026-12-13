use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Entity, Pixels, StyleRefinement, Window, div, point};
use music::features::BannerShape;
use state::Sonora;
use ui::{ActiveTheme as _, Scrollbar, Springs, Sprung, snapped};

use crate::chrome::Chrome;
use crate::shared::banner::Banner;
use crate::shared::hero::PageHero;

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
    hero: Option<AnyElement>,
    /// The scrollbar of the page the stage scrolls in.
    bar: Entity<Scrollbar>,
    behind: Option<Behind>,
    sticky: bool,
}

/// What a stage lays behind its hero.
enum Behind {
    /// The cover washed down to its colours, or only its room while the cover is still unknown.
    Cover {
        url: Option<String>,
        preview: Option<String>,
    },
    Picture {
        url: String,
        shape: Option<BannerShape>,
    },
    Accent,
}

impl Stage {
    pub(crate) fn new(hero: impl IntoElement, bar: &Entity<Scrollbar>) -> Self {
        let mut stage = Self::backdrop(bar);
        stage.hero = Some(hero.into_any_element());
        stage
    }

    /// A backdrop to which the page attaches its sticky hero.
    pub(crate) fn backdrop(bar: &Entity<Scrollbar>) -> Self {
        Self {
            base: div(),
            hero: None,
            bar: bar.clone(),
            behind: None,
            sticky: false,
        }
    }

    fn banner_rise(&self, window: &Window, cx: &App) -> Option<Pixels> {
        self.banner_shown(cx)
            .then(|| snapped(Banner::rise(cx.theme().metrics.cover), window))
    }

    /// Positions the real hero in the stage's expanded-height slot and reports how much of the
    /// viewport it covers. Keep enough scroll range to avoid expanding again on short pages.
    pub(super) fn pin(
        mut self,
        hero: PageHero,
        lead: Pixels,
        framed: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> (Self, Pixels) {
        let bar = self.bar.read(cx);
        let scroll = bar.offset() - bar.presentation().y;
        let hidden = bar.hidden();
        let start = lead + self.banner_rise(window, cx).unwrap_or_default();
        let expanded = PageHero::expanded_height(window, cx);
        let shrink = (expanded - PageHero::compact_height(cx)).max(Pixels::ZERO);
        let key = ("collapse", self.bar.entity_id());
        let motion = window.use_keyed_state(key, cx, |_, _| {
            let compact = scroll >= start && scroll > Pixels::ZERO;
            Collapse {
                compact,
                spring: Sprung::at(f32::from(compact)),
                removed: Pixels::ZERO,
            }
        });
        let gap = cx.theme().metrics.pad;
        let (progress, removed) = motion.update(cx, |motion, cx| {
            motion.compact = should_compact(motion.compact, scroll, start, gap);
            let progress = motion.spring.follow(
                f32::from(motion.compact),
                Springs::ARTWORK_FLIGHT,
                0.001,
                window,
                cx,
            );
            // Changing the stage height also changes the next frame's scroll range.
            let spare = (hidden + motion.removed - start).max(Pixels::ZERO);
            motion.removed = (shrink * progress).min(spare);
            (progress, motion.removed)
        });
        let height = expanded - shrink * progress;
        let bottom_aligned = shrink * progress - removed;
        let offset = (scroll - start).max(bottom_aligned);
        let pinned = scroll - start >= bottom_aligned;
        let outdent = match framed {
            true => Pixels::ZERO,
            false => cx.theme().metrics.inset * progress,
        };
        self.sticky = true;
        self.hero = Some(
            div()
                .h(expanded - removed)
                .child(
                    div()
                        .relative()
                        .top(offset)
                        .mx(-outdent)
                        .block_mouse_except_scroll()
                        .child(hero.collapsing(progress, height)),
                )
                .into_any_element(),
        );
        let covered = match pinned {
            true => height,
            false => Pixels::ZERO,
        };
        (self, covered)
    }

    /// Lays the cover at `url` behind the hero, washed down to its colours, drawing `preview`
    /// until it has been decoded. With no `url` yet the stage keeps the banner's room, so a
    /// skeleton stands where the hero will.
    pub(crate) fn cover(mut self, url: Option<String>, preview: Option<String>) -> Self {
        self.behind = Some(Behind::Cover { url, preview });
        self
    }

    /// Uses a provider's banner at its own crop, as on an artist page.
    pub(crate) fn picture(mut self, url: String, shape: Option<BannerShape>) -> Self {
        self.behind = Some(Behind::Picture { url, shape });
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

    fn banner_shown(&self, cx: &App) -> bool {
        match self.behind {
            Some(Behind::Picture { .. }) => Sonora::global(cx).settings.read(cx).backdrops(),
            Some(_) => Self::shown(cx),
            None => false,
        }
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
        let (Some(rise), Some(behind)) = (self.banner_rise(window, cx), self.behind) else {
            return stage.children(self.hero);
        };
        let span = Chrome::content(window, cx);
        let (height, hero) = (inset + rise + metrics.cover, inset + rise);
        let sides = Chrome::sides(Pixels::ZERO, window, cx);
        let bar = self.bar.read(cx);
        let scrolled = bar.offset();
        if scrolled >= height {
            return stage.pt(rise).children(self.hero);
        }
        let picture = !matches!(behind, Behind::Accent);
        let banner = match behind {
            Behind::Cover { url: None, .. } => return stage.pt(rise).children(self.hero),
            Behind::Cover {
                url: Some(url),
                preview,
            } => Banner::new(url, span, height, hero)
                .washed(metrics.cover)
                .preview(preview),
            Behind::Picture { url, shape } => {
                Banner::new(url, span, height, hero).when_some(shape, Banner::shape)
            }
            Behind::Accent => Banner::accent(span, height, hero),
        };
        let visible_scroll = scrolled - bar.presentation().y;
        let corners = Chrome::sheet_corners(cx);
        // The banner scrolls under a clip anchored to the sheet's rounded top edge.
        let clip = self.sticky
            && visible_scroll > Pixels::ZERO
            && (corners.top_left > Pixels::ZERO || corners.top_right > Pixels::ZERO);
        let offset = match (clip, picture) {
            (true, _) => visible_scroll,
            (false, true) => scrolled,
            _ => Pixels::ZERO,
        };
        let banner = div()
            .absolute()
            .top(offset - inset)
            .left(-sides.left)
            .right(-sides.right)
            .when(clip, |this| {
                this.h(height)
                    .rounded_tl(corners.top_left)
                    .rounded_tr(corners.top_right)
                    .overflow_hidden()
                    .clip_corners()
            })
            .child(
                div()
                    .when(offset != Pixels::ZERO, |this| {
                        this.layer_translate(point(Pixels::ZERO, -offset))
                    })
                    .child(banner),
            );
        stage.pt(rise).child(banner).children(self.hero)
    }
}

/// The spring finishes independently of scrolling, even when a gesture stops at the trigger.
struct Collapse {
    compact: bool,
    spring: Sprung,
    removed: Pixels,
}

/// Leave a little room for trackpad drift before reversing the transition.
fn should_compact(compact: bool, scroll: Pixels, start: Pixels, gap: Pixels) -> bool {
    scroll > Pixels::ZERO && (scroll >= start || (compact && scroll > start - gap))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;

    #[test]
    fn reversing_requires_scrolling_back_past_the_trigger() {
        let mut compact = false;
        let states = [79., 80., 79., 75., 72., 79., 80., 0.].map(|scroll| {
            compact = should_compact(compact, px(scroll), px(80.), px(8.));
            compact
        });
        assert_eq!(states, [false, true, true, true, false, false, true, false]);
    }
}
