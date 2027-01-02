use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Axis, Div, ElementId, Entity, Interactivity, MouseButton, MouseMoveEvent,
    Pixels, ScrollEvent, StyleRefinement, Window, div, px,
};

use crate::button::Button;
use crate::glass::Glass as _;
use crate::glide::mark_scrolling;
use crate::hold::{Hold, held};
use crate::scrollbar::{MiddleScroll, Scrollbar};
use crate::theme::ActiveTheme as _;
use crate::veil::effects;

/// How far a region has to be scrolled before the trip back is worth a button, in rows.
const REACH: f32 = 3.;
/// How far a perched control floats off the bottom of its region.
const PERCH: Pixels = px(12.);

#[derive(IntoElement)]
pub struct Scroller {
    base: Div,
    id: ElementId,
    bar: Entity<Scrollbar>,
    children: Vec<AnyElement>,
    present_surface: bool,
    owns_scroll: bool,
    bottom_inset: Pixels,
    /// How far below the region's top its scrollbar starts, when the caller sets it.
    top_inset: Option<Pixels>,
    /// How far above the region's bottom its scrollbar ends, apart from any `bottom_inset`.
    bar_bottom: Pixels,
    /// How tall the band along the top is where content fades out as it scrolls away.
    fade_top: Pixels,
    /// How tall the bands are where content fades at whichever end still has more to scroll to.
    fade_ends: Pixels,
    /// How tall the band along the top grows, as the content scrolls up, where it fades out.
    fade_scrolled: Pixels,
    /// How tall the band along the bottom is, while more lies below, where content fades out.
    fade_remaining: Pixels,
    /// How tall the band along the bottom is where content always fades out.
    fade_bottom: Pixels,
    /// Whether the region holds what is at its top when it changes width, and whether that hold
    /// is active right now.
    hold: Option<bool>,
    /// Whether the held content reflowed this frame without the region changing width.
    reflowed: bool,
    /// The child held where it stands on screen in place of what is at the top.
    keep: Option<usize>,
    /// Where along the region the kept child stands when the region resizes or moves.
    pin: Option<f32>,
    /// The key each direct child anchors its hold by, when it is not the child's position.
    keys: Option<Vec<usize>>,
    /// Chrome laid over the region where it stands rather than scrolled with the content.
    overlay: Option<AnyElement>,
    /// The offsets the reader's scroll glides through rather than lands in.
    snap_past: Option<Range<Pixels>>,
}

impl Scroller {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, bar: &Entity<Scrollbar>) -> Self {
        Self {
            base: div(),
            id: id.into(),
            bar: bar.clone(),
            children: Vec::new(),
            present_surface: true,
            owns_scroll: true,
            bottom_inset: Pixels::ZERO,
            top_inset: None,
            bar_bottom: Pixels::ZERO,
            fade_top: Pixels::ZERO,
            fade_ends: Pixels::ZERO,
            fade_scrolled: Pixels::ZERO,
            fade_remaining: Pixels::ZERO,
            fade_bottom: Pixels::ZERO,
            hold: None,
            reflowed: false,
            keep: None,
            pin: None,
            keys: None,
            overlay: None,
            snap_past: None,
        }
    }

    /// Keeps what is at the top of the region in place when the region changes width and its
    /// content reflows. The direct children are anchors by their position, and so are any
    /// `held` items or holding `Deck`s inside them.
    pub fn hold(self) -> Self {
        self.hold_while(true)
    }

    /// Like `hold`, but leaves the scroll alone while `active` is false. It still keeps track
    /// of the top then, so it holds the right place again once active.
    pub fn hold_while(mut self, active: bool) -> Self {
        self.hold = Some(active);
        self
    }

    /// Tells a held region its content reflowed this frame even though its width stayed, as
    /// text wrapped to the width measured a frame earlier does.
    pub fn reflowed(mut self, reflowed: bool) -> Self {
        self.reflowed = reflowed;
        self
    }

    /// Holds the direct child at `place` where it stands on screen, rather than what is at the
    /// top, when a held region reflows. Lyrics keep the line being sung in view this way.
    pub fn keep(mut self, place: Option<usize>) -> Self {
        self.keep = place;
        self
    }

    /// Holds the kept child at `share` of the region's height when the region resizes or moves,
    /// as the lyrics sheet keeps the verse being sung on its pin while the panel changes.
    pub fn pin(mut self, share: f32) -> Self {
        self.pin = Some(share);
        self
    }

    /// Anchors each direct child of a held region by the key at its position rather than by the
    /// position itself, for content that stands one child for several items, such as a spacer
    /// for a run of rows off screen. `keep` then names a key. Keys stay the same across frames
    /// and differ between children.
    pub fn keys(mut self, keys: Vec<usize>) -> Self {
        self.keys = Some(keys);
        self
    }

    /// A region whose child scrolls itself, a `uniform_list` above all. The surface still
    /// carries the wheel, the middle button and the bar, and leaves the offset to the handle
    /// the child tracks.
    #[track_caller]
    pub fn listing(id: impl Into<ElementId>, bar: &Entity<Scrollbar>) -> Self {
        Self {
            owns_scroll: false,
            ..Self::new(id, bar)
        }
    }

    /// Lets a caller merge the scroll presentation into child transforms, avoiding nested
    /// compositor sampling when those children already have their own spring motion.
    pub fn manual_presentation(mut self) -> Self {
        self.present_surface = false;
        self
    }

    /// Adds room after the scrollable content so its final item can rise above an overlaid
    /// control. This is added to caller padding, rather than replacing it. A self-scrolling
    /// listing keeps only its scrollbar clear; its list must provide its own trailing space.
    pub fn bottom_inset(mut self, inset: Pixels) -> Self {
        self.bottom_inset = inset.max(Pixels::ZERO);
        self
    }

    /// Starts the scrollbar `inset` below the region's top, clear of a header pinned there.
    /// Only the bar moves and the content still scrolls up to the top.
    pub fn top_inset(mut self, inset: Pixels) -> Self {
        self.top_inset = Some(inset.max(Pixels::ZERO));
        self
    }

    /// Ends the scrollbar `inset` above the region's bottom, clear of a control floating over
    /// its foot. Only the bar moves and the content still scrolls down to the bottom.
    pub fn bar_bottom(mut self, inset: Pixels) -> Self {
        self.bar_bottom = inset.max(Pixels::ZERO);
        self
    }

    /// Fades content out across a band of `height` along the top, so what scrolls up under a
    /// control above the region melts away instead of being cut off at a hard line. The content
    /// starts below the band, so nothing is faded while the region is at rest.
    pub fn fade_top(mut self, height: Pixels) -> Self {
        self.fade_top = height.max(Pixels::ZERO);
        self
    }

    /// Fades content out across a band of `height` at each end that has more to scroll to, so a
    /// region too short for what it holds says so. An end with nothing past it stays crisp.
    pub fn fade_ends(mut self, height: Pixels) -> Self {
        self.fade_ends = height.max(Pixels::ZERO);
        self
    }

    /// Fades content out along the top once it scrolls, across a band that grows with the
    /// distance scrolled up to `height`. Unlike [`Self::fade_top`] it adds no room above the
    /// content, so the first item still starts at the very top and nothing fades at rest.
    pub fn fade_scrolled(mut self, height: Pixels) -> Self {
        self.fade_scrolled = height.max(Pixels::ZERO);
        self
    }

    /// The bottom's counterpart of [`Self::fade_scrolled`]: fades content out along the bottom
    /// while more lies below, across a band that shrinks from `height` to nothing as the end
    /// comes into view, so nothing fades once the content is scrolled all the way down.
    pub fn fade_remaining(mut self, height: Pixels) -> Self {
        self.fade_remaining = height.max(Pixels::ZERO);
        self
    }

    /// Fades content out across a band of `height` along the bottom whether or not there is more
    /// to scroll to, for a region whose foot lies under chrome floating over the window's edge.
    pub fn fade_bottom(mut self, height: Pixels) -> Self {
        self.fade_bottom = height.max(Pixels::ZERO);
        self
    }

    /// Lays `overlay` over the content and under the scrollbar, in the region's own place rather
    /// than the content's, for chrome pinned over what scrolls by. It stays out of the content,
    /// so it neither counts toward the scroll range nor takes a child's place in a hold. It
    /// positions itself absolutely and is clipped to the region.
    pub fn overlay(mut self, overlay: impl IntoElement) -> Self {
        self.overlay = Some(overlay.into_any_element());
        self
    }

    /// Keeps the region from standing inside the offsets of `band`, in the positive pixels
    /// `Scrollbar::offset` reports. A scroll that would land inside it, by whatever input, glides
    /// on through to the end it was heading for, in the same motion.
    pub fn snap_past(mut self, band: Range<Pixels>) -> Self {
        self.snap_past = Some(band);
        self
    }
}

impl Styled for Scroller {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Scroller {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl ParentElement for Scroller {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Scroller {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            mut base,
            id,
            bar,
            children,
            present_surface,
            owns_scroll,
            bottom_inset,
            top_inset,
            bar_bottom,
            fade_top,
            fade_ends,
            fade_scrolled,
            fade_remaining,
            fade_bottom,
            hold,
            reflowed,
            keep,
            pin,
            keys,
            overlay,
            snap_past,
        } = self;
        let hold = hold.filter(|_| owns_scroll);
        let key = |place: usize| match &keys {
            Some(keys) => keys.get(place).copied().unwrap_or(place),
            None => place,
        };
        let children: Vec<AnyElement> = match hold {
            Some(_) => children
                .into_iter()
                .enumerate()
                .map(|(place, child)| held(child_key(key(place)), child).into_any_element())
                .collect(),
            None => children,
        };
        let held_id = id.clone();

        bar.update(cx, |bar, cx| {
            bar.set_track_bottom(bottom_inset.max(bar_bottom), cx);
            if let Some(top) = top_inset {
                bar.set_track_top(top, cx);
            }
            bar.snap_past(snap_past);
        });
        let scroll = bar.read(cx).scroll().clone();
        let glide = bar.read(cx).glide();
        // Read from the bar, which follows a self-scrolling `list` as well as a scrolled area.
        // Half a pixel of slack keeps a rounded offset from fading an end.
        let (above, below, scrolled, remaining) = {
            let (at, end) = (bar.read(cx).offset(), bar.read(cx).hidden());
            (
                at > px(0.5),
                end - at > px(0.5),
                at.max(Pixels::ZERO),
                (end - at).max(Pixels::ZERO),
            )
        };
        let end = |more: bool| match more {
            true => fade_ends,
            false => Pixels::ZERO,
        };
        let (fade_top_end, fade_bottom_end) = (
            end(above).max(scrolled.min(fade_scrolled)),
            end(below)
                .max(remaining.min(fade_remaining))
                .max(fade_bottom),
        );
        let overrides = std::mem::take(base.style());
        bar.read(cx).sync();
        bar.read(cx).revive(window);
        let presentation = bar.read(cx).presentation();
        let gliding = bar.clone();

        let mut surface = base
            .middle_scroll(&bar)
            .id(id)
            .size_full()
            .when(owns_scroll, |surface| {
                surface
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&scroll)
            })
            .on_scroll(move |event: &ScrollEvent, window, cx| {
                mark_scrolling(cx);
                gliding.update(cx, |bar, _| bar.heard(event, window));
            })
            .children(children);

        surface.style().refine(&overrides);
        if owns_scroll && bottom_inset > Pixels::ZERO {
            let padding = surface
                .style()
                .padding
                .bottom
                .unwrap_or_default()
                .to_pixels(Pixels::ZERO.into(), window.rem_size());
            surface = surface.pb(padding + bottom_inset);
        }
        if fade_top > Pixels::ZERO {
            let padding = surface
                .style()
                .padding
                .top
                .unwrap_or_default()
                .to_pixels(Pixels::ZERO.into(), window.rem_size());
            surface = surface.pt(padding + fade_top);
        }
        if present_surface {
            surface = surface.layer_translate(presentation);
        }
        let surface = match hold {
            Some(active) => {
                let hold = Hold::new(held_id, Axis::Vertical, &scroll, surface)
                    .active(active)
                    .reflowed(reflowed)
                    .keep(keep.map(child_key))
                    .glide(glide);
                match pin {
                    Some(share) => hold.pin(share),
                    None => hold,
                }
                .into_any_element()
            }
            None => surface.into_any_element(),
        };

        div()
            .relative()
            .size_full()
            .min_h_0()
            .child(
                // The surface is drawn the last fraction of a pixel along by a glide, its own clip
                // included, so what holds it still cuts it at the edge.
                div()
                    .size_full()
                    .overflow_y_hidden()
                    .when(fade_top > Pixels::ZERO && effects(), |this| {
                        this.fade_edges(fade_top, Pixels::ZERO)
                    })
                    .when(
                        (fade_top_end > Pixels::ZERO || fade_bottom_end > Pixels::ZERO)
                            && effects(),
                        |this| this.fade_edges(fade_top_end, fade_bottom_end),
                    )
                    .child(surface),
            )
            .children(
                overlay.map(|overlay| div().absolute().inset_0().overflow_hidden().child(overlay)),
            )
            .child(bar)
    }
}

/// Browser-style middle-button auto-scrolling on a scrollable surface.
pub trait MiddleScrolling: Sized {
    /// Adds browser-style middle-button auto-scrolling to a scrollable surface. A middle click
    /// turns the mode on until the next press of any button. A middle press that is held and
    /// dragged scrolls only while held, and `Root` ends it on the release. A middle press that a
    /// child handles itself, such as a text field pasting on Linux, does not start it. A middle
    /// press never moves focus or shows a pressed style on the children it passes through.
    fn middle_scroll(self, bar: &Entity<Scrollbar>) -> Self;
}

impl MiddleScrolling for Div {
    fn middle_scroll(self, bar: &Entity<Scrollbar>) -> Self {
        self.capture_any_mouse_down(|event, window, cx| {
            if event.button == MouseButton::Middle {
                window.prevent_default();
            } else if MiddleScroll::cancel(cx) {
                window.refresh();
                cx.stop_propagation();
            }
        })
        .on_mouse_down(MouseButton::Middle, {
            let gliding = bar.clone();
            move |event, window, cx| {
                let started = gliding.update(cx, |bar, cx| {
                    bar.middle_scroll_start(event.position, window, cx)
                });
                if started {
                    MiddleScroll::activate(&gliding, cx);
                } else {
                    MiddleScroll::cancel(cx);
                }
                window.refresh();
                cx.stop_propagation();
            }
        })
        .on_mouse_move({
            let gliding = bar.clone();
            move |event: &MouseMoveEvent, window, cx| {
                gliding.update(cx, |bar, cx| {
                    bar.middle_scroll_move(event.position, window, cx)
                });
            }
        })
    }
}

/// The shape every control that floats over a scrolling region takes: a round frosted button,
/// centred along the bottom. It swallows clicks meant for it rather than the rows behind, and
/// still lets the wheel through. The caller places it with `bottom_*`.
pub fn perched(button: Button, cx: &App) -> Div {
    div()
        .absolute()
        .bottom(PERCH)
        .w_full()
        .flex()
        .justify_center()
        .child(
            div()
                .flex()
                .flex_none()
                .block_mouse_except_scroll()
                .child(button.ghost().small().glass(cx)),
        )
}

/// The room a scrolling region has to keep under its last row for a perched control to float in
/// without covering it.
pub fn perch_room(cx: &App) -> Pixels {
    PERCH * 2. + cx.theme().metrics.control_small
}

/// A perched button that glides a scrolling region back to its top. It stays away until the
/// region has been scrolled far enough for the trip to be worth one. The parent has to be
/// `relative`.
pub fn return_top(id: impl Into<ElementId>, bar: &Entity<Scrollbar>, cx: &App) -> Option<Div> {
    return_to(id, bar, Pixels::ZERO, "nav-return-top", cx)
}

/// A perched button that glides a scrolling region back to a resting offset, in either
/// direction. It stays away until the region has drifted far enough from that spot for the trip
/// to be worth one. `goal` is how far down the region should sit, in the positive pixels
/// `Scrollbar::offset` reports, and is turned into gpui's negative offset before it is aimed at.
/// `tooltip` is an i18n key. The parent has to be `relative`.
pub fn return_to(
    id: impl Into<ElementId>,
    bar: &Entity<Scrollbar>,
    goal: Pixels,
    tooltip: &'static str,
    cx: &App,
) -> Option<Div> {
    let viewport = bar.read(cx).viewport();
    let reach = (cx.theme().metrics.list_row * REACH).min(viewport / 2.);
    if viewport <= Pixels::ZERO || (bar.read(cx).offset() - goal).abs() < reach {
        return None;
    }
    let bar = bar.clone();

    Some(perched(
        Button::new(id)
            .icon("icons/undo-2.svg")
            .tooltip(tooltip)
            .on_click(move |_, window, cx| {
                bar.update(cx, |bar, _| bar.aim(-goal, window));
            }),
        cx,
    ))
}

/// The key a held region anchors its direct child at `place` by.
fn child_key(place: usize) -> ElementId {
    ElementId::NamedInteger("scroller-child".into(), place as u64)
}
