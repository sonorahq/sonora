use std::ops::Range;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Entity, Pixels, StyleRefinement, Window, div, point, px};
use music::features::BannerShape;
use state::Sonora;
use ui::{
    ActiveTheme as _, MiddleScrolling as _, SHADE_TAIL, Scrollbar, Shade, Smooth as _, smoothstep,
    snapped,
};

use crate::chrome::{Chrome, Sides};
use crate::shared::banner::Banner;
use crate::shared::hero::PageHero;

/// The shortest way the last row passes under a table's head over which the head fades out.
const HEAD_FADE: Pixels = px(8.);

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
    /// Whether the page pins the hero over the stage, which then only keeps its room.
    pinned: bool,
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

    /// A stage for a hero the page pins over it, see `Page::sticky_header`.
    pub(crate) fn backdrop(bar: &Entity<Scrollbar>) -> Self {
        Self {
            base: div(),
            hero: None,
            bar: bar.clone(),
            behind: None,
            pinned: false,
        }
    }

    /// Keeps `height` of room where the hero the page pins over the stage stands at rest, from
    /// its cover's top down. The room never changes as the hero folds, so nothing below it moves
    /// but by the scroll.
    pub(super) fn room(mut self, height: Pixels) -> Self {
        self.hero = Some(div().h(height).into_any_element());
        self.pinned = true;
        self
    }

    /// How far below the page's top padding the hero stands, to leave the banner room.
    pub(super) fn rise(&self, window: &Window, cx: &App) -> Pixels {
        self.banner_rise(window, cx).unwrap_or_default()
    }

    fn banner_rise(&self, window: &Window, cx: &App) -> Option<Pixels> {
        self.banner_shown(cx)
            .then(|| snapped(Banner::rise(PageHero::cover_side(window, cx)), window))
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
        let inset = cx.theme().metrics.inset;
        let cover = PageHero::cover_side(window, cx);
        let mut stage = div().relative().px(inset);
        stage.style().refine(&overrides);
        let (Some(rise), Some(behind)) = (self.banner_rise(window, cx), self.behind) else {
            return stage.children(self.hero);
        };
        let span = Chrome::content(window, cx);
        let (height, hero) = (inset + rise + cover, inset + rise);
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
                .washed(cover)
                .preview(preview),
            Behind::Picture { url, shape } => {
                Banner::new(url, span, height, hero).when_some(shape, Banner::shape)
            }
            Behind::Accent => Banner::accent(span, height, hero),
        };
        let visible_scroll = scrolled - bar.presentation().y;
        let corners = Chrome::sheet_corners(cx);
        // The banner scrolls under a clip anchored to the sheet's rounded top edge.
        let clip = self.pinned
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
                    .smooth_tl(corners.top_left)
                    .smooth_tr(corners.top_right)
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

/// Where a hero pinned over a page stands with the page scrolled to one place, in the page's
/// viewport. It scrolls with the page until it reaches the top, then folds by as much as the
/// page scrolls on, so its foot stays on the content below it, until it stands compact. It
/// follows the scroll alone, the same on the way down as on the way back up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fold {
    /// How far the hero has folded, from 0 at rest to 1 compact.
    pub(crate) progress: f32,
    /// How tall the hero stands.
    pub(crate) height: Pixels,
    /// How far below the viewport's top the hero's top stands. It goes negative only with
    /// reduced motion, where the hero scrolls up past the top before it snaps compact.
    pub(crate) top: Pixels,
    /// How far down the viewport the hero reaches, which is where the page's content shows
    /// from while the hero folds and what the compact hero covers of it after.
    pub(crate) covered: Pixels,
    /// How far the page's content has passed under the compact hero, zero until it stands compact.
    pub(crate) passed: Pixels,
}

impl Fold {
    /// The fold with the page scrolled `scroll` down, for a hero that stands `start` below the
    /// top of the page's content and `expanded` tall at rest, and folds down to `compact`.
    /// `snap` keeps the hero at rest, scrolling with the page, until it would stand compact,
    /// for reduced motion.
    pub(crate) fn at(
        scroll: Pixels,
        start: Pixels,
        expanded: Pixels,
        compact: Pixels,
        snap: bool,
    ) -> Self {
        let shrink = (expanded - compact).max(Pixels::ZERO);
        let progress = match snap || shrink <= Pixels::ZERO {
            true => f32::from(scroll >= start + shrink),
            false => ((scroll - start) / shrink).clamp(0., 1.),
        };
        let height = expanded - shrink * progress;
        // The room the stage keeps for the hero ends here, and the content below it starts.
        let foot = start + expanded - scroll;
        let covered = foot.max(compact);
        Self {
            progress,
            height,
            top: covered - height,
            covered,
            passed: covered - foot,
        }
    }

    /// The scroll offsets across which a hero that `at` describes folds, from at rest to compact.
    pub(crate) fn span(start: Pixels, expanded: Pixels, compact: Pixels) -> Range<Pixels> {
        start..start + (expanded - compact).max(Pixels::ZERO)
    }
}

/// Where a page's table stands under what the page pins over its top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stand {
    /// How far the table's top stands below the pinned hero's foot, or below the viewport's top on
    /// a page without one. It goes negative once the rows pass under the head.
    pub(crate) gap: Pixels,
    /// How tall the table's head is.
    pub(crate) head: Pixels,
    /// How tall the whole table is, its head included.
    pub(crate) height: Pixels,
}

/// The shade a page lays under its folded hero and its table's head, as one, and what the head
/// does as the table ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Passing {
    pub(crate) shade: Shade,
    /// How visible the table's head is. It is gone before the last row leaves it, so the names
    /// of columns never stand over what comes after the table.
    pub(crate) head: f32,
    /// Whether the table lays the shade, under its head. Otherwise the page does, over
    /// everything it holds.
    pub(crate) tabled: bool,
}

impl Passing {
    /// The shade under a hero that reaches `covered` down the viewport with `passed` of the
    /// page's content gone under it. Both are zero on a page without a pinned hero, whose content
    /// passes only under the head of its table.
    pub(crate) fn at(covered: Pixels, passed: Pixels, table: Option<Stand>) -> Self {
        let Some(Stand { gap, head, height }) = table else {
            return Self {
                shade: shade(covered, passed),
                head: 1.,
                tabled: false,
            };
        };
        let passed = match covered > Pixels::ZERO {
            true => passed,
            false => (-gap).max(Pixels::ZERO),
        };
        // The head fades over the last stretch of rows, and has gone once the end of the table
        // comes within the shade's tail.
        let rows = height - head;
        let span = (rows - SHADE_TAIL).min(head).max(HEAD_FADE);
        let end = SHADE_TAIL.min(rows - span);
        let left = gap + rows;
        let visible = match gap >= Pixels::ZERO {
            true => 1.,
            false => ((left - end) / span).clamp(0., 1.),
        };
        // The shade reaches down with the head as it docks under the hero, and back up as the
        // table's end takes its place.
        let docked = (head - gap.max(Pixels::ZERO)).max(Pixels::ZERO);
        let spent = match visible > 0. {
            true => Pixels::ZERO,
            false => (end - left).max(Pixels::ZERO),
        };
        Self {
            shade: shade(covered + (docked - spent).max(Pixels::ZERO), passed),
            head: visible,
            tabled: visible > 0.,
        }
    }
}

/// The shade down to `depth`, which comes in as the first of the content passes under it.
fn shade(depth: Pixels, passed: Pixels) -> Shade {
    Shade {
        depth,
        tail: passed.clamp(Pixels::ZERO, SHADE_TAIL),
        strength: smoothstep(passed / SHADE_TAIL),
    }
}

/// The hero a page pins over its top. It stands on the page itself, with its cover and its
/// actions on the same edges as the rest of the page's content from rest until it is compact. What
/// passes under it goes under the page's shade first, see [`Passing`].
#[derive(IntoElement)]
pub(crate) struct StickyHero {
    hero: PageHero,
    fold: Fold,
    /// The room the hero keeps above its cover at rest, see `FoldHeights::resting`.
    above: Pixels,
    /// The scrollbar of the page the hero is pinned over.
    bar: Entity<Scrollbar>,
    /// The page's padding on either side of its content.
    sides: Sides,
}

impl StickyHero {
    pub(crate) fn new(
        hero: PageHero,
        fold: Fold,
        above: Pixels,
        bar: &Entity<Scrollbar>,
        sides: Sides,
    ) -> Self {
        Self {
            hero,
            fold,
            above,
            bar: bar.clone(),
            sides,
        }
    }
}

impl RenderOnce for StickyHero {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let inset = cx.theme().metrics.inset;
        let fold = self.fold;

        div()
            .absolute()
            .top(fold.top)
            .left_0()
            .right_0()
            .h(fold.height)
            // The hero takes the pointer from the rows and cards under it, and hands the wheel
            // and the middle button on to the page.
            .block_mouse_except_scroll()
            .middle_scroll(&self.bar)
            .pl(self.sides.left + inset)
            .pr(self.sides.right + inset)
            .child(self.hero.folded(fold.progress, self.above))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;

    const START: Pixels = px(80.);
    const EXPANDED: Pixels = px(164.);
    const COMPACT: Pixels = px(56.);

    fn scrolls() -> impl Iterator<Item = Pixels> {
        (0..=800).map(|step| px(step as f32 / 2.))
    }

    fn near(a: Pixels, b: Pixels) -> bool {
        (a - b).abs() < px(0.001)
    }

    #[test]
    fn the_hero_folds_by_as_much_as_the_page_scrolls() {
        let shrink = EXPANDED - COMPACT;
        let mut last: Option<(Pixels, Fold)> = None;
        for scroll in scrolls() {
            let fold = Fold::at(scroll, START, EXPANDED, COMPACT, false);
            // the content below the stage's room starts here in the viewport
            let content = START + EXPANDED - scroll;
            assert!(near(fold.top + fold.height, fold.covered));
            if scroll <= START {
                assert_eq!((fold.progress, fold.top), (0., START - scroll));
                assert_eq!(fold.covered, content);
            } else if scroll <= START + shrink {
                // the hero's foot and the content's top move as one
                assert!(near(fold.top, px(0.)));
                assert!(near(fold.height, EXPANDED - (scroll - START)));
                assert_eq!(fold.covered, content);
            } else {
                assert_eq!(
                    (fold.progress, fold.top, fold.height),
                    (1., px(0.), COMPACT)
                );
                assert!(content < fold.covered);
            }
            if let Some((then, before)) = last {
                let moved = scroll - then;
                assert!((fold.covered - before.covered).abs() <= moved);
                assert!((fold.top - before.top).abs() <= moved + px(0.001));
                assert!(fold.progress >= before.progress);
            }
            last = Some((scroll, fold));
        }
    }

    #[test]
    fn a_hero_padded_above_its_cover_folds_without_moving_it() {
        // the hero starts the compact header's padding above a cover that rests below the
        // page's top padding and a banner's rise, and keeps that padding all through its fold
        let (top, pad) = (px(80.), px(10.));
        let (start, expanded) = (top - pad, pad + EXPANDED);
        let shrink = expanded - COMPACT;
        for scroll in scrolls() {
            let fold = Fold::at(scroll, start, expanded, COMPACT, false);
            let cover = fold.top + pad;
            if scroll == Pixels::ZERO {
                assert_eq!(cover, top);
            }
            // it never meets the top of the sheet, and stands still once the hero reaches it
            assert!(cover >= pad - px(0.001));
            if scroll >= start {
                assert!(near(cover, pad));
            }
            // the hero's foot stays where the room the stage keeps for it ends
            if scroll <= start + shrink {
                assert!(near(fold.covered, top + EXPANDED - scroll));
            }
        }
    }

    #[test]
    fn content_passes_under_the_hero_only_once_it_stands_compact() {
        let end = START + EXPANDED - COMPACT;
        for scroll in scrolls() {
            let fold = Fold::at(scroll, START, EXPANDED, COMPACT, false);
            assert!(near(fold.passed, (scroll - end).max(px(0.))));
        }
    }

    const HEAD: Pixels = px(32.);

    /// A page scrolled so that `gap` is left between a compact hero's foot and a table `rows`
    /// tall under its head.
    fn passing(gap: Pixels, rows: Pixels) -> Passing {
        let stand = Stand {
            gap,
            head: HEAD,
            height: HEAD + rows,
        };
        Passing::at(COMPACT, px(400.) - gap, Some(stand))
    }

    #[test]
    fn the_shade_reaches_down_with_a_docking_head_and_back_up_as_the_table_ends() {
        let rows = px(260.);
        assert_eq!(passing(px(200.), rows).shade.depth, COMPACT);
        assert_eq!(passing(px(0.), rows).shade.depth, COMPACT + HEAD);
        assert_eq!(passing(-rows / 2., rows).shade.depth, COMPACT + HEAD);
        assert_eq!(passing(-rows - HEAD, rows).shade.depth, COMPACT);

        let mut last = passing(px(200.), rows);
        for step in 1..=1200 {
            let next = passing(px(200. - step as f32 / 2.), rows);
            assert!((next.shade.depth - last.shade.depth).abs() <= px(0.501));
            assert!(next.head <= last.head);
            last = next;
        }
    }

    #[test]
    fn the_head_is_gone_before_what_follows_the_table_reaches_the_shade() {
        for rows in [px(52.), px(104.), px(2600.)] {
            // whole while the table has not passed under it yet
            assert_eq!(passing(px(0.), rows).head, 1.);
            for step in 0..=6000 {
                let gap = px(-(step as f32) / 2.);
                let at = passing(gap, rows);
                assert_eq!(at.tabled, at.head > 0.);
                if at.tabled {
                    assert!(gap + rows > at.shade.tail - px(0.001), "{rows:?} {gap:?}");
                }
            }
        }
    }

    #[test]
    fn nothing_is_shaded_until_content_passes_under_the_head() {
        let stand = |gap| Stand {
            gap,
            head: HEAD,
            height: px(5200.),
        };
        let rest = Passing::at(px(0.), px(0.), Some(stand(px(90.))));
        assert_eq!((rest.shade.strength, rest.head), (0., 1.));
        let docked = Passing::at(px(0.), px(0.), Some(stand(px(0.))));
        assert_eq!((docked.shade.strength, docked.shade.tail), (0., px(0.)));
        let scrolled = Passing::at(px(0.), px(0.), Some(stand(px(-300.))));
        assert_eq!((scrolled.shade.strength, scrolled.shade.depth), (1., HEAD));
    }

    #[test]
    fn reduced_motion_scrolls_the_hero_away_and_then_stands_compact() {
        let shrink = EXPANDED - COMPACT;
        for scroll in scrolls() {
            let fold = Fold::at(scroll, START, EXPANDED, COMPACT, true);
            match scroll < START + shrink {
                true => {
                    assert_eq!((fold.progress, fold.height), (0., EXPANDED));
                    assert_eq!(fold.top, START - scroll);
                }
                false => assert_eq!(
                    (fold.progress, fold.top, fold.height),
                    (1., px(0.), COMPACT)
                ),
            }
            // the foot never jumps, only what stands above it
            assert_eq!(fold.covered, (START + EXPANDED - scroll).max(COMPACT));
        }
    }
}
