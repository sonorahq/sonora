use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, Pixels, Render, StyleRefinement, Window, div,
};
use ui::{ActiveTheme as _, Fed as _, MiddleScrolling as _, Scrollbar};

use crate::chrome::Sides;

/// What a page pins over its top, its folding hero or its head. It keeps to the edges of the
/// page's content, and what passes under it goes under the page's shade first, see
/// [`Passing`](crate::shared::stage::Passing).
///
/// The page builds the content with every frame. It is drawn when the pose changed or the page
/// draws for more than a scroll, and otherwise the last drawing is replayed.
#[derive(IntoElement)]
pub(crate) struct Pinned {
    id: ElementId,
    content: AnyElement,
    pose: Pose,
    /// The scrollbar of the page the content is pinned over.
    bar: Entity<Scrollbar>,
}

/// Where pinned content stands over its page and how far it has folded.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Pose {
    pub(crate) top: Pixels,
    pub(crate) height: Pixels,
    /// How far a hero has folded, see [`Fold::progress`](crate::shared::stage::Fold). Zero for
    /// a head, which never folds.
    pub(crate) progress: f32,
    /// The room a hero keeps above its cover at rest, see `FoldHeights::resting`.
    pub(crate) above: Pixels,
    /// The page's padding on either side of its content.
    pub(crate) sides: Sides,
}

impl Pinned {
    /// Pins `content` over the page `page` whose scrollbar is `bar`.
    pub(crate) fn new(
        page: ElementId,
        content: impl IntoElement,
        pose: Pose,
        bar: &Entity<Scrollbar>,
    ) -> Self {
        Self {
            id: page,
            content: content.into_any_element(),
            pose,
            bar: bar.clone(),
        }
    }
}

impl RenderOnce for Pinned {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            content,
            pose,
            bar,
        } = self;
        let sheet = window.use_keyed_state((id, "pinned"), cx, |_, _| Sheet {
            content: None,
            pose,
            bar: bar.clone(),
        });
        let changed = sheet.update(cx, |sheet, _| {
            let changed = sheet.pose != pose || sheet.bar != bar;
            *sheet = Sheet {
                content: Some(content),
                pose,
                bar,
            };
            changed
        });
        let place = StyleRefinement::default()
            .absolute()
            .top(pose.top)
            .left_0()
            .right_0()
            .h(pose.height);
        sheet.fed(place, changed, window)
    }
}

/// The view that draws pinned content. The first render takes the content away and only the page
/// brings more, so it must never be an island, which draws without its page.
struct Sheet {
    content: Option<AnyElement>,
    pose: Pose,
    bar: Entity<Scrollbar>,
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inset = cx.theme().metrics.inset;
        div()
            .size_full()
            // The content takes the pointer from the rows and cards under it, and hands the wheel
            // and the middle button on to the page.
            .block_mouse_except_scroll()
            .middle_scroll(&self.bar)
            .pl(self.pose.sides.left + inset)
            .pr(self.pose.sides.right + inset)
            .children(self.content.take())
    }
}
