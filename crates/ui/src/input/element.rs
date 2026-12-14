use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    App, Bounds, BoxShadow, ContentMask, Context, CursorStyle, DispatchPhase, Element,
    ElementInputHandler, Entity, GlobalElementId, InspectorElementId, LayoutId, MouseButton,
    MouseMoveEvent, PaintQuad, Pixels, Point, ScrollHandle, Style, TextRun, UnderlineStyle, Window,
    div, fill, point, px, relative, size, svg,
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
use crate::theme::ActiveTheme as _;

/// How much of the foreground a field takes as its fill. At rest it is edged in the theme's
/// border, as every other control is, so the adaptive theme tints it with them. Focused, its
/// edge takes this much of the accent and its ring this much, and a turned down field's ring
/// this much of the danger colour.
const FILL: f32 = 0.045;
const FOCUS_EDGE: f32 = 0.6;
const FOCUS_RING: f32 = 0.25;
const RING: f32 = 0.4;
/// How far that ring reaches past the field.
const RING_WIDTH: Pixels = px(2.);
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
}

/// The boxes covering the selected stretch, one per wrapped row it touches.
fn selection_boxes(layout: &TextLayout, range: Range<usize>) -> Vec<Bounds<Pixels>> {
    let mut boxes = Vec::new();
    for line in &layout.lines {
        for (row, indices) in line.rows.iter().enumerate() {
            let start = line.start + indices.start;
            let end = line.start + indices.end;
            let from = range.start.max(start);
            let to = range.end.min(end);
            if from >= to {
                continue;
            }
            let x = |offset: usize| {
                line.shaped
                    .unwrapped_layout
                    .x_for_index(offset.saturating_sub(line.start))
                    - indices.left
            };
            let (from, to) = (x(from), x(to));
            boxes.push(Bounds::new(
                point(from.min(to), line.top + layout.line_height * row as f32),
                size((to - from).abs(), layout.line_height),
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
        let selected = match empty {
            true => 0..0,
            false => clamp_range(
                &text,
                &(at(input.selected_range.start)..at(input.selected_range.end)),
            ),
        };
        let cursor = match empty {
            true => 0,
            false => clamp_offset(&text, at(input.cursor())),
        };
        let marked = match empty {
            true => None,
            false => input
                .marked_range
                .as_ref()
                .map(|range| clamp_range(&text, &(at(range.start)..at(range.end)))),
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
            .shape_text(text, font_size, &runs, wrap, None)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let layout = TextLayout::new(lines, line_height);
        let caret_at = layout
            .point(cursor, input.caret_downstream)
            .unwrap_or_default();
        if input.multiline && layout.height.max(line_height) != input.content_height {
            window.request_animation_frame();
        }

        let origin = match input.multiline {
            true => {
                if moved && let Some(bar) = &self.bar {
                    let scroll = bar.read(cx).scroll().clone();
                    let offset = (-scroll.offset().y).max(Pixels::ZERO);
                    let viewport = scroll.bounds().size.height;
                    let pad = theme.metrics.pad;
                    let max = (layout.height + pad * 2. - viewport).max(Pixels::ZERO);
                    if viewport > Pixels::ZERO {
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
                input.hscroll.max.set(overflow);
                input.glide.sync(&input.hscroll);
                let mut scroll = (-input.hscroll.offset().x).clamp(Pixels::ZERO, overflow);
                if moved {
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
        self.input.update(cx, |input, cx| {
            let height = layout.height.max(line_height);
            if input.content_height != height {
                input.content_height = height;
                cx.notify();
            }
            input.caret = Some(input.cursor());
            input.last_layout = Some(layout);
            input.last_bounds = Some(Bounds::from_corners(origin, bounds.bottom_right()));
        });
    }
}

impl Render for Input {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let height = match (self.multiline, self.bare, self.compact) {
            (true, ..) => window.line_height() * MULTILINE_ROWS + theme.metrics.pad * 2.,
            (false, true, _) => theme.metrics.list_row,
            (false, false, true) => theme.metrics.control_small,
            (false, false, false) => theme.metrics.field,
        };
        let radius = match self.tucked {
            true => crate::tucked(theme.radius, window),
            false => theme.radius,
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
            false => mix(theme.border, theme.primary.opacity(FOCUS_EDGE), shown),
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
        let empty = self.selected_range.is_empty();
        let context_menu = self
            .context_menu
            .filter(|_| !self.disabled)
            .map(|position| {
                let paste = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .is_some();
                Popup::new(
                    position,
                    Menu::new("input-context-menu")
                        .item(
                            MenuItem::new("cut", t!("common-cut"))
                                .icon("icons/scissors.svg")
                                .when(empty, MenuItem::disabled)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cut(&Cut, window, cx);
                                    this.context_menu = None;
                                    cx.notify();
                                })),
                        )
                        .item(
                            MenuItem::new("copy", t!("common-copy"))
                                .icon("icons/copy.svg")
                                .when(empty, MenuItem::disabled)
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
            .flex()
            .flex_1()
            .items_center()
            .gap_2()
            .min_w_0()
            .map(|this| match self.fills {
                true => this.h_full(),
                false => this.h(height),
            })
            .px_3()
            .rounded(radius)
            .when(self.disabled, |this| this.opacity(0.4))
            // a field tucked into a frosted menu takes the menu's own translucent row fill, since
            // a flat one would sit on the frost as a solid slab
            .map(
                |this| match (self.bare, self.blurred, self.tucked, blurring(cx)) {
                    (true, ..) => this,
                    (false, true, _, true) => this.glass(cx),
                    (false, false, true, true) => this.bg(theme.secondary_hover),
                    _ => this.bg(theme.foreground.opacity(FILL)),
                },
            )
            .when(self.blurred, |this| this.shadow_sm())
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
                            false => icon.size_4(),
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
                            .px_1()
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
