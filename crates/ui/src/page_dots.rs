use std::rc::Rc;
use std::sync::Arc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, Bounds, ClickEvent, Div, ElementId, Hsla, Pixels, SharedString, Stateful, StyleRefinement,
    Window, canvas, div, fill, point, size,
};
use i18n::t;

use crate::metrics::snapped;
use crate::motion::{Glowing as _, mix};
use crate::theme::ActiveTheme as _;

/// The most dots a row holds. A deck of more pages slides them along under the current one.
const SHOWN: usize = 7;
/// The size of a dot and the gap after it, in pads.
const DOT: f32 = 0.75;
const GAP: f32 = 0.75;
/// How wide the dot of the current page stretches, in pads.
const PILL: f32 = 2.5;
/// How large the last two dots draw on a side where more pages wait, the outermost first.
const TAPER: [f32; 2] = [0.5, 0.75];
/// How solid the dot of a page that is not current stands, at rest and under the pointer.
const FAINT: f32 = 0.3;
const LIT: f32 = 0.6;

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A row of dots that says which page of a deck shows, the current one stretched into a pill. The
/// position runs in fractions of a page, so between two pages one dot shrinks by as much as the
/// next one stretches and the row keeps its width. More than `SHOWN` pages slide along under the
/// pill, their outer dots smaller where more wait. One page draws nothing.
#[derive(IntoElement)]
pub struct PageDots {
    id: ElementId,
    base: Stateful<Div>,
    pages: usize,
    at: f32,
    name: Option<SharedString>,
    on_pick: Option<Pick>,
}

impl PageDots {
    /// Dots for `pages` pages standing at `at`, counted from 0 and between two pages by how far
    /// the deck has moved from one to the other.
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, pages: usize, at: f32) -> Self {
        let id = id.into();
        Self {
            base: div().id(id.clone()),
            id,
            pages,
            at,
            name: None,
            on_pick: None,
        }
    }

    /// Names the row for screen readers after what it pages.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Goes to the page whose dot was clicked.
    pub fn on_pick(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }
}

impl Styled for PageDots {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

/// The dots of a row in one frame, measured in dots and gaps rather than pixels.
struct Row {
    pages: usize,
    at: f32,
    /// How many pages have slid out of the row before its first dot.
    slid: f32,
}

/// One dot as it stands in a row.
#[derive(Debug, PartialEq)]
struct Dot {
    /// How far it has stretched into the pill, from 0 to 1.
    stretch: f32,
    /// Its size as a share of a whole dot.
    scale: f32,
    /// Where its slot starts, in slots, and how much of the pill's extra width lies before it.
    slot: f32,
    pushed: f32,
}

/// One dot ready to paint inside the row's bounds.
struct PaintedDot {
    left: Pixels,
    width: Pixels,
    height: Pixels,
    color: Hsla,
}

impl Row {
    fn new(pages: usize, at: f32) -> Self {
        let hidden = pages.saturating_sub(SHOWN) as f32;
        Self {
            pages,
            at,
            slid: (at - (SHOWN / 2) as f32).clamp(0., hidden),
        }
    }

    /// How many slots the row takes, the same at every position.
    fn slots(&self) -> usize {
        self.pages.min(SHOWN)
    }

    fn dot(&self, page: usize) -> Dot {
        let slot = page as f32 - self.slid;
        let after = self.pages.saturating_sub(SHOWN) as f32 - self.slid;
        let last = (self.slots() - 1) as f32;
        Dot {
            stretch: (1. - (page as f32 - self.at).abs()).max(0.),
            scale: taper(slot, self.slid) * taper(last - slot, after),
            slot,
            pushed: (page as f32 - self.at).clamp(0., 1.),
        }
    }
}

/// The size of the dot `place` slots in from an end of the row, where `waiting` pages lie past
/// that end. The outer dots come up to size as the last of those pages slides in.
fn taper(place: f32, waiting: f32) -> f32 {
    let steps = [0., TAPER[0], TAPER[1], 1.];
    let along = (place + 1.).clamp(0., (steps.len() - 1) as f32);
    let step = (along as usize).min(steps.len() - 2);
    let size = steps[step] + (steps[step + 1] - steps[step]) * (along - step as f32);
    1. - (1. - size) * waiting.clamp(0., 1.)
}

impl RenderOnce for PageDots {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            mut base,
            pages,
            at,
            name,
            on_pick,
        } = self;
        let last = pages.saturating_sub(1) as f32;
        let at = at.clamp(0., last);
        let theme = *cx.theme();
        let pad = theme.metrics.pad;
        // Resting dimensions sit on whole device pixels so settled dots are crisp at every scale.
        let dot = snapped(pad * DOT, window);
        let gap = snapped(pad * GAP, window);
        let pill = snapped(pad * PILL, window);
        let extra = (pill - dot).max(Pixels::ZERO);
        let row = Row::new(pages, at);
        let hit_row = Row::new(pages, at.round());
        let width = (dot + gap) * row.slots() as f32 - gap + extra;
        let overrides = std::mem::take(base.style());

        let mut levels: Vec<(usize, f32)> = Vec::new();
        let hits: Vec<_> = (0..pages)
            .filter(|_| pages > 1)
            .map(|page| (page, hit_row.dot(page)))
            .filter(|(_, place)| place.scale > 0.)
            .map(|(page, place)| {
                let wide = dot + extra * place.stretch;
                let left = (dot + gap) * place.slot + extra * place.pushed;
                let cell = ElementId::NamedChild(
                    Arc::new(id.clone()),
                    SharedString::from(format!("page-{page}")),
                );
                let (hit, level) = div()
                    .id(cell.clone())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(left - gap / 2.)
                    .w(wide + gap)
                    .glow_level(&cell, false, 1., window, cx);
                levels.push((page, level));
                let pick = on_pick.clone();

                hit.role(Role::Tab)
                    .aria_label(t!("page-dots-page", page = page + 1, pages = pages))
                    .aria_selected(page == at.round() as usize)
                    .aria_position_in_set(page + 1)
                    .aria_size_of_set(pages)
                    .when_some(pick, |hit, pick| {
                        hit.cursor_pointer()
                            .on_click(move |_: &ClickEvent, window, cx| pick(page, window, cx))
                    })
            })
            .collect();

        let painted: Vec<PaintedDot> = (0..pages)
            .filter(|_| pages > 1)
            .map(|page| (page, row.dot(page)))
            .filter(|(_, place)| place.scale > 0.)
            .map(|(page, place)| {
                let wide = dot + extra * place.stretch;
                let slot_left = (dot + gap) * place.slot + extra * place.pushed;
                let w = wide * place.scale;
                let h = dot * place.scale;
                let level = levels
                    .iter()
                    .find_map(|&(index, level)| (index == page).then_some(level))
                    .unwrap_or(0.);
                let rest = theme.foreground.opacity(FAINT + (LIT - FAINT) * level);
                PaintedDot {
                    left: slot_left + (wide - w) / 2.,
                    width: w,
                    height: h,
                    color: mix(rest, theme.foreground, place.stretch),
                }
            })
            .collect();

        let mut base = base
            .role(Role::TabList)
            .when_some(name, |this, name| this.aria_label(name))
            .relative()
            .flex_none()
            .when(pages > 1, |this| {
                this.w(width).h(theme.metrics.control_small).child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let mid_y = bounds.origin.y
                                + snapped((bounds.size.height - dot) / 2., window)
                                + dot / 2.;
                            window.with_pixel_snapping(false, |window| {
                                for shape in &painted {
                                    let rect = Bounds::new(
                                        point(
                                            bounds.origin.x + shape.left,
                                            mid_y - shape.height / 2.,
                                        ),
                                        size(shape.width, shape.height),
                                    );
                                    let radius =
                                        (shape.width.min(shape.height) / 2.).max(Pixels::ZERO);
                                    window.paint_quad(fill(rect, shape.color).corner_radii(radius));
                                }
                            });
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .children(hits);
        base.style().refine(&overrides);
        base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How wide every dot and the gap after it draw together, in pads.
    fn width(row: &Row) -> f32 {
        let ends = (0..row.pages).map(|page| {
            let dot = row.dot(page);
            dot.slot * (DOT + GAP) + (PILL - DOT) * dot.pushed + DOT + (PILL - DOT) * dot.stretch
        });
        ends.fold(0., f32::max)
    }

    #[test]
    fn a_short_row_keeps_its_width_between_pages() {
        let still = width(&Row::new(4, 0.));
        for step in 0..=30 {
            let row = Row::new(4, step as f32 / 10.);
            assert!((width(&row) - still).abs() < 1e-4);
            let stretched: f32 = (0..4).map(|page| row.dot(page).stretch).sum();
            assert!((stretched - 1.).abs() < 1e-4);
        }
    }

    #[test]
    fn half_way_between_two_pages_both_are_half_stretched() {
        let row = Row::new(5, 1.5);
        assert_eq!(row.dot(1).stretch, 0.5);
        assert_eq!(row.dot(2).stretch, 0.5);
        assert_eq!(row.dot(3).stretch, 0.);
    }

    #[test]
    fn a_long_row_shows_as_many_dots_as_it_has_slots() {
        for pages in [8, 20] {
            for page in 0..pages {
                let row = Row::new(pages, page as f32);
                let shown = (0..pages).filter(|page| row.dot(*page).scale > 0.).count();
                assert_eq!(shown, SHOWN, "{page} of {pages}");
                assert_eq!(row.dot(page).scale, 1., "{page} of {pages}");
            }
        }
    }

    #[test]
    fn outer_dots_shrink_only_where_more_pages_wait() {
        let first = Row::new(12, 0.);
        assert_eq!(first.dot(0).scale, 1.);
        assert_eq!(first.dot(5).scale, TAPER[1]);
        assert_eq!(first.dot(6).scale, TAPER[0]);

        let last = Row::new(12, 11.);
        assert_eq!(last.dot(11).scale, 1.);
        assert_eq!(last.dot(5).scale, TAPER[0]);
    }
}
