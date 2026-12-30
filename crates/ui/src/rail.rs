use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Div, ElementId, Pixels, Point, ScrollEvent,
    ScrollHandle, SharedString, Stateful, StyleRefinement, Window, div, point, px, relative, svg,
};

use std::time::Duration;

use i18n::t;

use crate::glide::Glide;
use crate::motion::{Glowing as _, ease_out_cubic, paced};
use crate::theme::ActiveTheme as _;

/// How far the items fade out towards a side of the rail, and how far the rail reaches past
/// its column on either side to make room for that fade.
const FADE: Pixels = px(48.);
/// The diameter of the buttons that move the items along.
const ARROW: Pixels = px(28.);
/// How large the chevron draws inside an arrow.
const CHEVRON: Pixels = px(14.);
/// How long an arrow takes to fade in or out.
const ARROW_FADE: Duration = Duration::from_millis(160);
/// How much of the rail's width one arrow press moves it.
const STEP: f32 = 0.75;
/// How close to an end the rail has to be to count as resting there.
const EDGE: Pixels = px(0.5);
/// The height a wheel line is measured at, only to tell which way the wheel turned.
const LINE: Pixels = px(1.);

/// The scroll handle and glide of a sideways rail, kept between frames in keyed window state.
#[derive(Clone)]
pub struct RailScroll {
    scroll: ScrollHandle,
    glide: Glide,
}

/// A row of items that scrolls sideways, with a touchpad, Shift and the wheel, or the round
/// arrow over either end. It reaches past its column by the width of its fade on both sides and
/// pads its items back in by as much, so at rest the fades lie over empty room and an item dims
/// gradually as it scrolls into one. An arrow stays out until it is first needed and then fades
/// in and out as the rail reaches or leaves its end. Items keep their own width.
#[derive(IntoElement)]
pub struct Rail {
    id: ElementId,
    base: Div,
    children: Vec<AnyElement>,
    arrows_at: Option<Pixels>,
}

impl RailScroll {
    /// Fetches or creates the scroll state for `key`, watches the current view for glide frames
    /// and syncs the glide with the handle.
    pub fn open(key: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Self {
        let view = window.current_view();
        let state = window.use_keyed_state(key, cx, |_, _| {
            let mut glide = Glide::default();
            glide.watch(view);
            Self {
                scroll: ScrollHandle::new(),
                glide,
            }
        });
        let rail = state.read(cx).clone();
        rail.glide.sync(&rail.scroll);
        rail
    }

    pub fn handle(&self) -> &ScrollHandle {
        &self.scroll
    }

    /// Where the rail is heading along the horizontal axis, or where it rests when not gliding.
    pub fn goal(&self) -> Pixels {
        self.glide.goal(&self.scroll).x
    }

    /// The sub-pixel remainder a glide under way still carries past the snapped scroll offset.
    pub fn presentation(&self) -> Point<Pixels> {
        self.glide.presentation(&self.scroll)
    }

    /// How far from its leading end the rail is drawn, including any sub-pixel glide remainder.
    pub fn shown(&self) -> Pixels {
        -(self.scroll.offset().x + self.glide.presentation(&self.scroll).x)
    }

    /// Glides the rail sideways by `step`, toward the trailing end when `forward` is true.
    fn slide(&self, forward: bool, step: Pixels, window: &mut Window) {
        let at = self.glide.goal(&self.scroll);
        let next = match forward {
            true => at.x - step,
            false => at.x + step,
        };
        self.glide.aim(&self.scroll, point(next, at.y), window);
    }

    /// Glides the rail to `offset` from its leading end, or as far as it goes.
    pub fn glide_to(&self, offset: Pixels, window: &mut Window) {
        let at = self.glide.goal(&self.scroll);
        self.glide.aim(&self.scroll, point(-offset, at.y), window);
    }

    /// Configures `base` as a sideways scroller tracked by this rail, with side fades of `fade`
    /// and smooth wheel gliding that yields to touchpads and holds page-turn swipes.
    pub fn surface(&self, base: Div, id: impl Into<ElementId>, fade: Pixels) -> Stateful<Div> {
        let (scroll, glide) = (self.scroll.clone(), self.glide.clone());
        base.id(id)
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .fade_sides(fade, fade)
            .on_scroll(move |event: &ScrollEvent, window, cx| {
                crate::Swipe::hold(event, &scroll, cx);
                if event.delta.pixel_delta(LINE, window.viewport_size()).x == Pixels::ZERO {
                    return;
                }
                match event.delta.precise() {
                    true => glide.jump(&scroll, scroll.offset()),
                    false => glide.nudge(&scroll, window),
                }
            })
    }
}

impl Rail {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            base: div(),
            children: Vec::new(),
            arrows_at: None,
        }
    }

    /// Centres the arrows `y` below the rail's top edge, such as on the middle of a card's
    /// picture rather than of the card with its name. They sit in the middle of the rail unless
    /// set.
    pub fn arrows_at(mut self, y: Pixels) -> Self {
        self.arrows_at = Some(y);
        self
    }
}

impl ParentElement for Rail {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl Styled for Rail {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Rail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            mut base,
            children,
            arrows_at,
        } = self;

        let rail = RailScroll::open((id.clone(), "rail"), window, cx);
        let scroll = rail.handle();

        // Before the rail is first laid out its width is unknown, so neither arrow is wanted
        // yet. Its layout asks for one more frame once it has a width, which a rail in a column
        // that is collapsed or hidden never gets, so there it asks for no frames at all.
        let measured = scroll.bounds().size.width > Pixels::ZERO;
        let hidden = -scroll.offset().x;
        let wanted = [
            measured && hidden > EDGE,
            measured && scroll.max_offset().x - hidden > EDGE,
        ];
        let seen = window
            .use_keyed_state((id.clone(), "rail-seen"), cx, |_, _| [false; 2])
            .update(cx, |seen, _| {
                for (seen, wanted) in seen.iter_mut().zip(wanted) {
                    *seen |= wanted;
                }
                *seen
            });

        let overrides = std::mem::take(base.style());
        let presentation = rail.presentation();
        let mut row = rail
            .surface(base, id.clone(), Pixels::ZERO)
            .when(presentation != Point::default(), |this| {
                this.layer_translate(presentation)
            })
            .flex()
            .gap_3()
            .px(FADE)
            .children(
                children
                    .into_iter()
                    .map(|child| div().flex_none().child(child)),
            );
        row.style().refine(&overrides);

        let arrows = [false, true]
            .into_iter()
            .filter(|forward| seen[usize::from(*forward)])
            .map(|forward| Arrow {
                rail: id.clone(),
                forward,
                wanted: wanted[usize::from(forward)],
                at: arrows_at,
                scroll: rail.clone(),
            });

        div()
            .relative()
            .when(!measured, |this| {
                this.on_children_prepainted(|children, window, _| {
                    if children
                        .first()
                        .is_some_and(|row| row.size.width > Pixels::ZERO)
                    {
                        window.request_animation_frame();
                    }
                })
            })
            .child(div().mx(-FADE).fade_sides(FADE, FADE).child(row))
            .children(arrows)
    }
}

/// The round button over one end of a rail that glides it most of a view further, towards the
/// end it sits on. It is centred on the column's edge, over the inner half of the fade. While
/// not `wanted` it fades out and lets the pointer through to the items under it.
#[derive(IntoElement)]
struct Arrow {
    rail: ElementId,
    forward: bool,
    wanted: bool,
    at: Option<Pixels>,
    scroll: RailScroll,
}

impl RenderOnce for Arrow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            rail,
            forward,
            wanted,
            at,
            scroll,
        } = self;
        let theme = *cx.theme();
        // the active wash is translucent, so it is laid over the button's own fill to keep the
        // cards under the arrow hidden
        let hover = theme.secondary.blend(theme.secondary_active);
        let (side, icon) = match forward {
            true => ("forward", "icons/chevron-right.svg"),
            false => ("back", "icons/chevron-left.svg"),
        };
        let inset = -ARROW / 2.;

        let button = div()
            .id((rail.clone(), side))
            .absolute()
            .map(|this| match at {
                Some(y) => this.top(y - ARROW / 2.),
                None => this.top(relative(0.5)).mt(-ARROW / 2.),
            })
            .when(forward, |this| this.right(inset))
            .when(!forward, |this| this.left(inset))
            .size(ARROW)
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme.secondary)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .child(
                svg()
                    .path(icons::path(icon))
                    .size(CHEVRON)
                    .text_color(theme.foreground),
            )
            // a hidden arrow takes no clicks, so only one that is showing reaches screen readers
            .when(wanted, |this| {
                this.role(gpui::accesskit::Role::Button)
                    .aria_label(match forward {
                        true => t!("rail-forward"),
                        false => t!("rail-back"),
                    })
                    .cursor_pointer()
                    .occlude()
                    .glow(hover, window, cx)
                    .on_click(move |_, window, _| {
                        let step = scroll.handle().bounds().size.width * STEP;
                        scroll.slide(forward, step, window);
                    })
            });

        if cx.reduce_motion() {
            return button
                .opacity(f32::from(u8::from(wanted)))
                .into_any_element();
        }
        // a new id on each change starts the fade again
        let fade = SharedString::from(format!("{side}-{}", if wanted { "in" } else { "out" }));
        button
            .with_animation(
                (rail, fade),
                Animation::new(paced(ARROW_FADE)).with_easing(ease_out_cubic),
                move |button, delta| match wanted {
                    true => button.opacity(delta),
                    false => button.opacity(1. - delta),
                },
            )
            .into_any_element()
    }
}
