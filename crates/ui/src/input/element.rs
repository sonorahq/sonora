use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    App, Bounds, BoxShadow, ContentMask, Context, CursorStyle, DispatchPhase, Div, Element,
    ElementInputHandler, Entity, GlobalElementId, Hsla, InspectorElementId, LayoutId, MouseButton,
    MouseMoveEvent, PaintQuad, Pixels, Point, ScrollHandle, SharedString, Style, TextRun,
    UnderlineStyle, Window, div, fill, point, px, relative, size, svg,
};

use i18n::t;

use crate::button::Button;
use crate::glass::{Glass as _, blurring};
use crate::glide::ScrollPosition as _;
use crate::input::{
    CARET, CARET_LINES, Copy, Cut, INPUT_CONTEXT, Input, MULTILINE_INPUT_CONTEXT, Paste, SelectAll,
    TextLayout, clamp_offset, clamp_range, masked_text, primary_paste,
};
use crate::menu::{Menu, MenuItem};
use crate::motion::mix;
use crate::popup::Popup;
use crate::scrollbar::Scrollbar;
use crate::scroller::Scroller;
use crate::smooth::Smooth as _;
use crate::theme::ActiveTheme as _;

/// How much of the accent a focused field's edge takes and how much its ring, and how much of the
/// danger colour a turned down field's ring takes. At rest a field on the page has no edge, as no control there has.
const FOCUS_EDGE: f32 = 0.6;
const FOCUS_RING: f32 = 0.25;
const RING: f32 = 0.4;
/// How far that ring reaches past the field.
const RING_WIDTH: Pixels = px(2.);
/// How much of the popover colour the glass of a raised field keeps over what it blurs, so words
/// read over a bright cover.
const RAISED_FILL: f32 = 0.6;
/// The room inside a field's edge before its icon, the side of its icon and the room between its
/// icon and its text, in rems.
const INSET: f32 = 0.75;
/// The room before the text of a field with no icon, which would otherwise start in its round end.
const TEXT_INSET: f32 = 1.;
const ICON: f32 = 1.;
const GAP: f32 = 0.5;
/// How thick a field's edge is, as `border_1` draws it.
const EDGE: Pixels = px(1.);

/// Where a compact field draws its icon and its text, from its left edge.
#[derive(Clone, Copy, Debug)]
pub struct FieldMarks {
    /// Where its icon starts.
    pub icon_start: Pixels,
    /// The side of its icon.
    pub icon: Pixels,
    /// The room between its icon and its text.
    pub gap: Pixels,
}
/// How many lines a multiline field shows before it scrolls.
const MULTILINE_ROWS: f32 = 3.;

struct Text {
    input: Entity<Input>,
    bar: Option<Entity<Scrollbar>>,
}

struct Painted {
    /// Where the line starts, which is the bounds' start unless the text keeps to the end.
    origin: Point<Pixels>,
    layout: Option<TextLayout>,
    caret: Option<PaintQuad>,
    selection: Vec<PaintQuad>,
    /// The view a caret-following correction watches: a single-line field's room and
    /// overflow, a multiline field's caret row and viewport height.
    view: Option<(Pixels, Pixels)>,
}

/// The boxes covering the selected stretch, between consecutive caret stops in visual
/// order — one per grapheme, merged where they touch — so a stretch crossing runs of
/// opposite directions is covered segment by segment where its glyphs are painted. A
/// selected line break has no glyphs of its own, so it gets a caret-wide box at its
/// line's end.
fn selection_boxes(layout: &TextLayout, range: Range<usize>) -> Vec<Bounds<Pixels>> {
    let mut boxes: Vec<Bounds<Pixels>> = Vec::new();
    for pair in layout.stops().windows(2) {
        let [(from_offset, _, from), (to_offset, _, to)] = pair else {
            continue;
        };
        if from.y != to.y {
            continue;
        }
        let (lo, hi) = (
            (*from_offset).min(*to_offset),
            (*from_offset).max(*to_offset),
        );
        if hi <= range.start || lo >= range.end {
            continue;
        }
        let (x0, x1) = (from.x.min(to.x), from.x.max(to.x));
        match boxes.last_mut() {
            Some(last) if last.origin.y == from.y && last.origin.x + last.size.width == x0 => {
                last.size.width = x1 - last.origin.x;
            }
            _ => boxes.push(Bounds::new(
                point(x0, from.y),
                size(x1 - x0, layout.line_height),
            )),
        }
    }
    for line in &layout.lines {
        let ground = line.start + line.shaped.len();
        if range.start <= ground && ground < range.end {
            let placed = line.shaped.placed(
                layout.line_height,
                gpui::TextAlign::Left,
                line.shaped.width(),
            );
            let x = placed
                .position_for_index(line.shaped.len(), gpui::WrapAffinity::Upstream)
                .map_or(Pixels::ZERO, |at| at.x);
            let last = line.shaped.row_count().saturating_sub(1);
            boxes.push(Bounds::new(
                point(x, line.top + layout.line_height * last as f32),
                size(CARET, layout.line_height),
            ));
        }
    }
    boxes
}

impl Element for Text {
    type RequestLayoutState = ();
    type PrepaintState = Painted;

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let height = match input.multiline {
            true => input.content_height.max(window.line_height()),
            false => window.line_height(),
        };
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = height.into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let theme = *cx.theme();
        let style = window.text_style();
        let line_height = window.line_height();
        let input = self.input.read(cx);
        let empty = input.content.is_empty();
        let moved = input.caret != Some(input.cursor());

        let secret = input.masked && !empty;
        let mask = match secret {
            true => Some(masked_text(&input.content)),
            false => None,
        };
        let text = match secret {
            true => mask
                .as_ref()
                .map(|(text, _)| text.clone())
                .unwrap_or_default(),
            false if empty => input.placeholder(),
            false => input.content.clone(),
        };
        let color = match empty {
            true => theme.muted_foreground,
            false => style.color,
        };

        let at = |offset: usize| match &mask {
            Some((_, map)) => map[offset.min(input.content.len())],
            None => offset,
        };
        let mapped = |range: &Range<usize>| clamp_range(&text, &(at(range.start)..at(range.end)));
        let selected = match empty {
            true => 0..0,
            false => mapped(&input.selected_range),
        };
        let cursor = match empty {
            true => 0,
            false => clamp_offset(&text, at(input.cursor())),
        };
        let marked = match empty {
            true => None,
            false => input.marked_range.as_ref().map(mapped),
        };

        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match marked {
            Some(marked) => [
                TextRun {
                    len: marked.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked.end - marked.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: text.len() - marked.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect(),
            None => vec![run],
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let wrap = input
            .multiline
            .then(|| (bounds.size.width - CARET).max(px(1.)));
        let lines = window
            .text_system()
            .shape_text(text.clone(), font_size, &runs, wrap, None)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let layout = TextLayout::new(lines, line_height, &text);
        let caret_at = layout
            .point(cursor, input.caret_downstream)
            .unwrap_or_default();
        if input.multiline && layout.height.max(line_height) != input.content_height {
            window.request_animation_frame();
        }

        let mut view = None;
        let origin = match input.multiline {
            true => {
                if let Some(bar) = &self.bar {
                    let scroll = bar.read(cx).scroll().clone();
                    let offset = (-scroll.offset().y).max(Pixels::ZERO);
                    let viewport = scroll.bounds().size.height;
                    view = Some((caret_at.y, viewport));
                    let view_changed = input.last_view != view;
                    let pad = theme.metrics.pad;
                    let max = (layout.height + pad * 2. - viewport).max(Pixels::ZERO);
                    // A reflow that moves the caret's row, or a resized viewport, reveals
                    // the caret again; with neither changed the field keeps the scroll the
                    // listener set by hand.
                    if (moved || view_changed) && viewport > Pixels::ZERO {
                        let wanted = if caret_at.y < offset - pad {
                            caret_at.y
                        } else if caret_at.y + line_height > offset + viewport - pad {
                            caret_at.y + line_height + pad * 2. - viewport
                        } else {
                            offset
                        }
                        .clamp(Pixels::ZERO, max);
                        if wanted != offset {
                            scroll.set_offset(point(scroll.offset().x, -wanted));
                            window.request_animation_frame();
                        }
                    }
                }
                bounds.origin
            }
            false => {
                let room = (bounds.size.width - CARET).max(Pixels::ZERO);
                let line_width = layout
                    .lines
                    .first()
                    .map_or(Pixels::ZERO, |line| line.shaped.width());
                let overflow = (line_width - room).max(Pixels::ZERO);
                view = Some((room, overflow));
                let view_changed = input.last_view != view;
                input.hscroll.max.set(overflow);
                input.glide.sync(&input.hscroll);
                let mut scroll = (-input.hscroll.offset().x).clamp(Pixels::ZERO, overflow);
                if moved || view_changed {
                    let mut wanted = scroll;
                    if caret_at.x - wanted > room {
                        wanted = caret_at.x - room;
                    }
                    if caret_at.x < wanted {
                        wanted = caret_at.x;
                    }
                    let wanted = wanted.clamp(Pixels::ZERO, overflow);
                    if wanted != scroll {
                        input
                            .glide
                            .jump(&input.hscroll, point(-wanted, Pixels::ZERO));
                        scroll = wanted;
                    }
                }
                input.glide.revive(&input.hscroll, window);
                let left = match (overflow > Pixels::ZERO, input.end) {
                    (true, _) => bounds.left() - scroll,
                    (false, true) => {
                        bounds.left() + (bounds.size.width - line_width - CARET).max(Pixels::ZERO)
                    }
                    (false, false) => bounds.left(),
                };
                point(left, bounds.top())
            }
        };

        let caret = match selected.is_empty() {
            true => Some(fill(
                Bounds::new(
                    point(
                        origin.x + caret_at.x,
                        origin.y + caret_at.y + (line_height - font_size * CARET_LINES) / 2.,
                    ),
                    size(CARET, font_size * CARET_LINES),
                ),
                theme.foreground,
            )),
            false => None,
        };
        let selection = match selected.is_empty() {
            true => Vec::new(),
            false => selection_boxes(&layout, selected)
                .into_iter()
                .map(|bounds| {
                    fill(
                        Bounds::new(origin + bounds.origin, bounds.size),
                        theme.selection.opacity(0.4),
                    )
                })
                .collect(),
        };

        Painted {
            origin,
            layout: Some(layout),
            caret,
            selection,
            view,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        painted: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        let focused = focus.is_focused(window);
        let origin = painted.origin;
        let line_height = window.line_height();
        let Some(layout) = painted.layout.take() else {
            return;
        };
        // text scrolled under the field stays inside the text's own box, clear of the icon and
        // the buttons beside it
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if focused {
                for quad in std::mem::take(&mut painted.selection) {
                    window.paint_quad(quad);
                }
            }
            for line in &layout.lines {
                line.shaped
                    .paint(
                        origin + point(Pixels::ZERO, line.top),
                        line_height,
                        gpui::TextAlign::Left,
                        None,
                        window,
                        cx,
                    )
                    .ok();
            }
            if focused && let Some(caret) = painted.caret.take() {
                window.paint_quad(caret);
            }
        });

        // A drag that began in the field follows the pointer anywhere in the window until the
        // button comes up, as native text fields do, so overflowing text can be selected past
        // the field's edges.
        let input = self.input.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && event.dragging() {
                input.update(cx, |input, cx| input.drag_to(event.position, cx));
            }
        });
        let slid = self.input.update(cx, |input, cx| {
            let height = layout.height.max(line_height);
            if input.content_height != height {
                input.content_height = height;
                cx.notify();
            }
            input.caret = Some(input.cursor());
            input.last_view = painted.view;
            input.last_layout = (!input.content.is_empty()).then_some(layout);
            let painted = Bounds::from_corners(origin, bounds.bottom_right());
            let before = input.last_bounds.replace(painted);
            input.marked_range.is_some() && before != Some(painted)
        });
        // text that scrolls while it is composed carries the input method's window along
        if focused && slid {
            window.invalidate_character_coordinates();
        }
    }
}

impl Render for Input {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let single = match (self.bare, self.compact) {
            (true, _) => theme.metrics.list_row,
            (false, true) if self.beside_buttons => theme.metrics.control,
            (false, true) => theme.metrics.control_small,
            (false, false) => theme.metrics.field,
        };
        let height = match self.multiline {
            true => window.line_height() * MULTILINE_ROWS + theme.metrics.pad * 2.,
            false => single,
        };
        // A multiline field wears the single-line capsule radius, not half its own height.
        let radius = match self.tucked {
            true => crate::tucked(theme.panel_radius(), window),
            false => theme.capsule(single),
        };
        let bar = self.multiline.then(|| {
            let owner = cx.entity_id();
            let pad = theme.metrics.pad;
            let right = pad - window.rem_size() * 0.75;
            window.use_keyed_state(("input-scroll", owner), cx, move |_, _| {
                Scrollbar::new(ScrollHandle::new())
                    .watching(owner)
                    .track_inset(pad)
                    .edge_inset(right)
            })
        });

        let focused = !self.disabled && self.focus_handle.is_focused(window);
        // a bordered field wears a soft ring outside its edge while it has the focus, and a
        // danger tinted one while it holds something turned down
        // The focus ring grows out of the edge as the field takes the focus and sinks back into
        // it as the field lets go, drawn frame by frame here rather than through an animation
        // wrapper, which would hide the field's role from screen readers. A turned down field
        // keeps its danger ring still.
        let turned = self.ring.turning(focused);
        let shown = match (self.invalid, self.ring.progress().filter(|_| turned)) {
            (true, _) => 1.,
            (false, Some(t)) => {
                window.request_animation_frame();
                match focused {
                    true => t,
                    false => 1. - t,
                }
            }
            (false, None) => f32::from(u8::from(focused)),
        };
        let edge = match self.invalid {
            true => theme.danger,
            // what floats keeps the glass's hairline, and a field on the page has none at rest
            false => mix(
                match (self.blurred, self.raised > 0.) {
                    (true, _) => theme.border,
                    (false, true) => theme.border.opacity(self.raised),
                    (false, false) => theme.primary.opacity(0.),
                },
                theme.primary.opacity(FOCUS_EDGE),
                shown,
            ),
        };
        let ring = (shown > 0.).then(|| BoxShadow {
            color: match self.invalid {
                true => theme.danger.opacity(RING),
                false => theme.primary.opacity(FOCUS_RING * shown),
            },
            offset: point(Pixels::ZERO, Pixels::ZERO),
            blur_radius: Pixels::ZERO,
            spread_radius: RING_WIDTH * shown,
            inset: false,
        });
        // a masked field never gives its text away
        let kept = self.masked || self.selected_range.is_empty();
        let context_menu = self
            .context_menu
            .filter(|_| !self.disabled)
            .map(|position| {
                let paste = cx
                    .read_clipboard(gpui::ClipboardKind::Standard)
                    .and_then(|item| item.text())
                    .is_some();
                Popup::new(
                    position,
                    Menu::new("input-context-menu")
                        .item(
                            MenuItem::new("cut", t!("common-cut"))
                                .icon("icons/scissors.svg")
                                .when(kept, MenuItem::disabled)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cut(&Cut, window, cx);
                                    this.context_menu = None;
                                    cx.notify();
                                })),
                        )
                        .item(
                            MenuItem::new("copy", t!("common-copy"))
                                .icon("icons/copy.svg")
                                .when(kept, MenuItem::disabled)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.copy(&Copy, window, cx);
                                    this.context_menu = None;
                                    cx.notify();
                                })),
                        )
                        .item(
                            MenuItem::new("paste", t!("common-paste"))
                                .icon("icons/clipboard-paste.svg")
                                .when(!paste, MenuItem::disabled)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.paste(&Paste, window, cx);
                                    this.context_menu = None;
                                    cx.notify();
                                })),
                        )
                        .item(
                            MenuItem::new("select-all", t!("menu-select-all"))
                                .icon("icons/text-select.svg")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.select_all(&SelectAll, window, cx);
                                    this.context_menu = None;
                                    cx.notify();
                                })),
                        ),
                )
                .on_close(cx.listener(|this, _, window, cx| this.context_menu_closed(window, cx)))
            });

        div()
            // The focus handle doubles as the element id, since every field
            // owns one and it stays stable for the life of the field.
            .id(&self.focus_handle)
            .role(match (self.masked, self.multiline) {
                (true, _) => gpui::accesskit::Role::PasswordInput,
                (false, true) => gpui::accesskit::Role::MultilineTextInput,
                (false, false) => gpui::accesskit::Role::TextInput,
            })
            .map(|this| match self.name.as_ref() {
                Some(key) => this
                    .aria_label(i18n::lookup(key, None))
                    .when(!self.hint.is_empty(), |this| {
                        this.aria_placeholder(self.placeholder())
                    }),
                None => this.when(!self.hint.is_empty(), |this| {
                    this.aria_label(self.placeholder())
                }),
            })
            .when_some(
                (!self.masked && !self.content.is_empty()).then(|| self.content.clone()),
                |this, value| this.aria_value(value),
            )
            .map(|this| frame(this, height, radius))
            .when(self.icon.is_none() && !self.tucked, |this| {
                this.pl(gpui::rems(TEXT_INSET))
            })
            .when(self.fills, |this| this.h_full())
            .when(self.disabled, |this| this.opacity(0.4))
            // a field tucked into a frosted menu takes the menu's own translucent row fill, since
            // a flat one would sit on the frost as a solid slab
            .map(
                |this| match (self.bare, self.blurred, self.tucked, blurring(cx)) {
                    (true, ..) => this,
                    (false, true, ..) => this.glass(cx),
                    (false, false, true, true) => this.bg(theme.secondary_hover),
                    _ => this.bg(Input::fill(cx)),
                },
            )
            .when(self.blurred, |this| this.shadow_sm())
            // the glass comes up under the text and over the field's own fill
            .when(self.raised > 0., |this| {
                let glass = div()
                    .absolute()
                    .inset_0()
                    .smooth(radius)
                    .opacity(self.raised);
                this.relative().child(match blurring(cx) {
                    true => glass.bg(theme.popover.opacity(RAISED_FILL)).frost(),
                    false => glass.bg(theme.popover),
                })
            })
            .when_else(
                self.tucked || self.bare,
                |this| this.w_full(),
                |this| {
                    this.border_1()
                        .border_color(edge)
                        .when_some(ring, |this, ring| this.shadow(vec![ring]))
                },
            )
            .overflow_hidden()
            .key_context(match self.multiline {
                true => MULTILINE_INPUT_CONTEXT,
                false => INPUT_CONTEXT,
            })
            .when(!self.disabled, |this| {
                this.track_focus(&self.focus_handle)
                    .cursor(CursorStyle::IBeam)
                    .on_action(cx.listener(Self::backspace))
                    .on_action(cx.listener(Self::backspace_word))
                    .on_action(cx.listener(Self::delete))
                    .on_action(cx.listener(Self::delete_word))
                    .on_action(cx.listener(Self::backspace_to_start))
                    .on_action(cx.listener(Self::delete_to_end))
                    .on_action(cx.listener(Self::left))
                    .on_action(cx.listener(Self::right))
                    .on_action(cx.listener(Self::word_left))
                    .on_action(cx.listener(Self::word_right))
                    .on_action(cx.listener(Self::select_left))
                    .on_action(cx.listener(Self::select_right))
                    .on_action(cx.listener(Self::select_word_left))
                    .on_action(cx.listener(Self::select_word_right))
                    .on_action(cx.listener(Self::select_all))
                    .on_action(cx.listener(Self::home))
                    .on_action(cx.listener(Self::end))
                    .on_action(cx.listener(Self::select_home))
                    .on_action(cx.listener(Self::select_end))
                    .on_action(cx.listener(Self::space))
                    .on_action(cx.listener(Self::newline))
                    .on_action(cx.listener(Self::up))
                    .on_action(cx.listener(Self::down))
                    .on_action(cx.listener(Self::select_up))
                    .on_action(cx.listener(Self::select_down))
                    .on_action(cx.listener(Self::copy))
                    .on_action(cx.listener(Self::cut))
                    .on_action(cx.listener(Self::paste))
                    .on_action(cx.listener(Self::show_character_palette))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
                    .when(primary_paste(), |this| {
                        this.on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
                    })
                    .on_mouse_down_out(cx.listener(Self::on_mouse_down_out))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_scroll(cx.listener(Self::on_scroll))
            })
            .when(self.disabled, |this| this.cursor(CursorStyle::Arrow))
            .when_some(self.icon.clone(), |this, path| {
                this.child(
                    svg()
                        .path(icons::path(path))
                        .map(|icon| match self.bare {
                            true => icon.size_5(),
                            false => icon.size(gpui::rems(ICON)),
                        })
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
            })
            .child({
                let text = Text {
                    input: cx.entity(),
                    bar: bar.clone(),
                };
                match bar {
                    Some(bar) => div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(
                            Scroller::new(("input-text", cx.entity_id()), &bar)
                                .child(div().py(theme.metrics.pad).child(text)),
                        )
                        .into_any_element(),
                    None => text.into_any_element(),
                }
            })
            .when_some(self.suffix.clone(), |this, key| {
                this.child(
                    div()
                        .flex_none()
                        .text_size(theme.text(crate::Text::Label))
                        .text_color(theme.muted_foreground)
                        .child(i18n::lookup(&key, None)),
                )
            })
            .when_some(self.trailing.clone(), |this, text| {
                this.child(
                    div()
                        .flex_none()
                        .text_size(theme.text(crate::Text::Label))
                        .text_color(theme.muted_foreground)
                        .font_features(crate::tabular())
                        .child(text),
                )
            })
            .when(
                self.clearable && !self.content.is_empty() && !self.disabled,
                |this| {
                    this.child(
                        Button::new("input-clear")
                            .icon("icons/x.svg")
                            .tooltip("common-clear")
                            .aria_label(t!("common-clear"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
                    )
                },
            )
            .when_some(
                self.shortcut.clone().filter(|_| self.content.is_empty()),
                |this, keystroke| this.child(crate::Kbd::new(keystroke)),
            )
            .when_some(context_menu, |this, menu| this.child(menu))
    }
}

/// Lays out `this` as a field's frame of `height`: its icon, text and extras in one row, inset
/// from rounded ends. A still field shares it, so the two never drift apart.
fn frame<E: Styled>(this: E, height: Pixels, radius: Pixels) -> E {
    this.flex()
        .flex_1()
        .items_center()
        .gap(gpui::rems(GAP))
        .min_w_0()
        .h(height)
        .px(gpui::rems(INSET))
        .smooth(radius)
}

impl Input {
    /// Where a compact field with an edge draws its icon and its text, so a drawing of the field
    /// somewhere else lines up with it to the pixel.
    pub fn marks(cx: &App) -> FieldMarks {
        let rem = cx.theme().font_size;
        FieldMarks {
            icon_start: EDGE + rem * INSET,
            icon: rem * ICON,
            gap: rem * GAP,
        }
    }

    /// The fill of a field that stands on its own, rather than tucked into a menu or blurred.
    pub fn fill(cx: &App) -> Hsla {
        cx.theme().control_wide
    }

    /// Draws a compact field with `icon` and the hint `hint` as a working one looks while it is
    /// empty and unfocused. It takes no input, so a bar being arranged can show its field where
    /// it stands without the field taking the presses that drag it. It keeps the width it is given
    /// unless its row is narrower.
    pub fn still(icon: &str, hint: SharedString, cx: &App) -> Div {
        let theme = cx.theme();
        let height = theme.metrics.control_small;
        frame(div(), height, theme.capsule(height))
            .flex_initial()
            .bg(Input::fill(cx))
            .border_1()
            .border_color(gpui::transparent_black())
            .overflow_hidden()
            .child(
                svg()
                    .path(icons::path(icon))
                    .size(gpui::rems(ICON))
                    .flex_none()
                    .text_color(theme.muted_foreground),
            )
            .child(
                div()
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_color(theme.muted_foreground)
                    .child(hint),
            )
    }
}
