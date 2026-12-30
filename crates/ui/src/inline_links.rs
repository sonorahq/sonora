use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Div, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, MouseButton, MouseDownEvent, Pixels, SharedString, Size,
    Stateful, Style, StyleRefinement, Window, accesskit::Role, div,
};

use crate::clipped_text::ClippedText;
use crate::pin::{Pin, Pinnable};
use crate::runout::{Copy, Cut, Runout, Runs, Strip, covered, reads_rtl, runs_out};
use crate::soft::{Letters, pictured};
use crate::tooltip::Perch;

/// What a line puts between its links.
const SEPARATOR: &str = ", ";
/// The same between links that stand from right to left.
const SEPARATOR_RTL: &str = " ,";

#[derive(Clone, Debug)]
pub struct InlineLink {
    pub label: SharedString,
    pub value: Option<SharedString>,
}

impl InlineLink {
    pub fn new(label: impl Into<SharedString>, value: Option<SharedString>) -> Self {
        Self {
            label: label.into(),
            value,
        }
    }
}

type ClickHandler = Rc<dyn Fn(SharedString, &mut App) + 'static>;
type RestHandler = Rc<dyn Fn(SharedString, bool, &mut App) + 'static>;
type SecondaryHandler = Rc<dyn Fn(&InlineLink, &MouseDownEvent, &mut Window, &mut App) + 'static>;
type PinFor = Rc<dyn Fn(&InlineLink, &App) -> Option<Pin> + 'static>;

/// What a link does when it is clicked, right-clicked, dragged and rested on.
#[derive(Clone, Default)]
struct Handlers {
    click: Option<ClickHandler>,
    rest: Option<RestHandler>,
    secondary: Option<SecondaryHandler>,
    pin: Option<PinFor>,
    /// The pin of each link, by its place in the line, resolved from `pin` once a render.
    pins: Rc<[Option<Pin>]>,
    /// Whether a line cut short shows no tooltip while motion is reduced, for a line under an
    /// element whose own tooltip says more.
    quiet: bool,
    /// When a line cut short runs past.
    runs: Runs,
}

/// A comma-separated line of links, such as a track's artists. A truncated line fades out where
/// there is no room for its end and runs past as a [`ClippedText`] does, and a link still answers
/// while it moves.
#[derive(IntoElement)]
pub struct InlineLinks {
    base: Div,
    id: SharedString,
    items: Vec<InlineLink>,
    fallback: SharedString,
    color: Hsla,
    text_size: Option<Pixels>,
    clip: bool,
    wrap: bool,
    handlers: Handlers,
}

impl InlineLinks {
    pub fn new(
        id: impl Into<SharedString>,
        items: impl IntoIterator<Item = InlineLink>,
        fallback: impl Into<SharedString>,
        color: Hsla,
    ) -> Self {
        Self {
            base: div(),
            id: id.into(),
            items: items.into_iter().collect(),
            fallback: fallback.into(),
            color,
            text_size: None,
            clip: false,
            wrap: false,
            handlers: Handlers::default(),
        }
    }

    pub fn text_size(mut self, text_size: Pixels) -> Self {
        self.text_size = Some(text_size);
        self
    }

    /// Keeps the links on one line that fades out where it has no room for its end.
    pub fn truncate(mut self) -> Self {
        self.clip = true;
        self
    }

    /// [`truncate`](Self::truncate) for a line that stands alone, which runs past on its own as
    /// [`ClippedText::marquee`] does.
    pub fn marquee(mut self) -> Self {
        self.handlers.runs = Runs::Always;
        self.truncate()
    }

    /// Runs the links onto further lines where one is too short for them all, each link whole
    /// and the separator closing the line it ends, rather than cutting the line at its box.
    pub fn wrap(mut self) -> Self {
        self.wrap = true;
        self
    }

    /// With `quiet`, a truncated line shows no tooltip even while motion is reduced, for a line
    /// under an element whose own tooltip says more.
    pub fn quiet(mut self, quiet: bool) -> Self {
        self.handlers.quiet = quiet;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(SharedString, &mut App) + 'static) -> Self {
        self.handlers.click = Some(Rc::new(handler));
        self
    }

    /// Runs `handler` with a link's value when the pointer comes onto the link and again with
    /// `false` when it leaves, so the caller can read ahead what a click would open.
    pub fn on_rest(mut self, handler: impl Fn(SharedString, bool, &mut App) + 'static) -> Self {
        self.handlers.rest = Some(Rc::new(handler));
        self
    }

    /// What a right click on a link with a value does, in place of the menu of whatever holds the
    /// line.
    pub fn on_secondary(
        mut self,
        handler: impl Fn(&InlineLink, &MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.handlers.secondary = Some(Rc::new(handler));
        self
    }

    /// The pin a link with a value hauls when it is dragged, in place of whatever holds the line.
    pub fn pin_with(mut self, pin: impl Fn(&InlineLink, &App) -> Option<Pin> + 'static) -> Self {
        self.handlers.pin = Some(Rc::new(pin));
        self
    }

    /// Leaves a drag from a link to whatever holds the line, for a row that is itself dragged.
    pub fn without_pin(mut self) -> Self {
        self.handlers.pin = None;
        self
    }
}

impl Styled for InlineLinks {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for InlineLinks {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            mut base,
            id,
            items,
            fallback,
            color,
            text_size,
            clip,
            wrap,
            handlers,
        } = self;
        let handlers = Handlers {
            pins: items
                .iter()
                .map(|item| handlers.pin.as_ref().and_then(|pin| pin(item, cx)))
                .collect(),
            ..handlers
        };
        let overrides = std::mem::take(base.style());

        // A clipped line cuts its own text rather than hiding overflow, so a text shadow set on
        // it is not cut off at the line box.
        let mut links = base
            .flex()
            .min_w_0()
            .when(!clip && !wrap, |this| this.overflow_hidden())
            .when(wrap && !clip, |this| this.flex_wrap())
            .text_color(color)
            .when_some(text_size, |this, text_size| this.text_size(text_size))
            .when(clip, |this| this.whitespace_nowrap());
        let count = items.len();
        links = match (count, clip) {
            (0, _) => {
                // the fallback is static text, so it is spoken as a label named by its value
                let spoken = div()
                    .id((ElementId::Name(id), "fallback"))
                    .role(Role::Label)
                    .aria_value(fallback.clone());
                match clip {
                    true => links.child(spoken.min_w_0().child(handlers.clipped(fallback))),
                    false => links.child(spoken.child(fallback)),
                }
            }
            (1, _) => links.children(items.into_iter().map(|item| {
                let shown = match clip {
                    true => handlers.clipped(item.label.clone()).into_any_element(),
                    false => item.label.clone().into_any_element(),
                };
                link(&id, 0, 1, item, &handlers, true, shown)
                    .flex_shrink(1.)
                    .into_any_element()
            })),
            (_, true) => links.child(Fitted::new(id, items, handlers)),
            (_, false) if wrap => {
                links.children(items.into_iter().enumerate().map(|(index, item)| {
                    div()
                        .flex()
                        .flex_none()
                        .max_w_full()
                        .min_w_0()
                        .child(plain(&id, index, count, item, &handlers))
                        .when(index + 1 < count, |this| {
                            this.child(div().flex_none().child(SEPARATOR))
                        })
                }))
            }
            (_, false) => links.children(
                items
                    .into_iter()
                    .enumerate()
                    .map(|(index, item)| joined(index, plain(&id, index, count, item, &handlers))),
            ),
        };
        links.style().refine(&overrides);
        links
    }
}

/// The links of a truncated line of several. It asks for the width of every link in a row and the
/// height of one line, and shows as much of the row as it is given room for.
struct Fitted {
    row: Rc<Row>,
}

/// What a [`Fitted`] line draws, and draws again behind itself while it runs past.
struct Row {
    id: SharedString,
    items: Vec<InlineLink>,
    handlers: Handlers,
    /// Whether the names read from right to left, and stand that way too.
    rtl: bool,
}

/// The text of a [`Fitted`] line, measured in the text style the line inherits.
struct Measured {
    width: Pixels,
    /// How far from the beginning each link starts.
    starts: Vec<Pixels>,
    /// Whether an emoji is in it.
    layered: bool,
}

/// A [`Fitted`] line between prepaint and paint.
enum Placed {
    Whole(AnyElement),
    Cut(Cut),
}

impl Handlers {
    /// The one text of a line that has no more than one.
    fn clipped(&self, text: SharedString) -> ClippedText {
        let line = ClippedText::new("label", text).quiet(self.quiet);
        match self.runs {
            Runs::Always => line.marquee(),
            Runs::Pointed => line,
        }
    }
}

impl Fitted {
    fn new(id: SharedString, items: Vec<InlineLink>, handlers: Handlers) -> Self {
        let rtl = items.first().is_some_and(|item| reads_rtl(&item.label));
        Self {
            row: Rc::new(Row {
                id,
                items,
                handlers,
                rtl,
            }),
        }
    }
}

impl Row {
    /// The names from the one at `from` on.
    fn names(&self, from: usize) -> String {
        self.items[from..]
            .iter()
            .map(|item| item.label.as_ref())
            .collect::<Vec<_>>()
            .join(SEPARATOR)
    }

    fn separator(&self) -> SharedString {
        SharedString::new_static(match self.rtl {
            true => SEPARATOR_RTL,
            false => SEPARATOR,
        })
    }

    /// The first `shown` links in a row. The copy behind a running line answers the pointer as the
    /// line does, but has no part in the accessibility tree.
    fn draw(&self, copy: Copy, shown: usize) -> AnyElement {
        let count = self.items.len();
        // a screen reader hears the links left out here
        let left_out = SharedString::from(self.names(shown));
        div()
            .flex()
            .w_full()
            .when(self.rtl, |this| this.flex_row_reverse())
            .children(self.items[..shown].iter().enumerate().map(|(index, item)| {
                let label = Letters::new(item.label.clone()).into_any_element();
                let spoken = copy == Copy::Line;
                let last = index + 1 == shown && !left_out.is_empty();
                div()
                    .flex()
                    .flex_none()
                    .when(self.rtl, |this| this.flex_row_reverse())
                    .when(index > 0, |this| {
                        this.child(div().flex_none().child(Letters::new(self.separator())))
                    })
                    .child(
                        link(
                            &self.id,
                            index,
                            count,
                            item.clone(),
                            &self.handlers,
                            spoken,
                            label,
                        )
                        .when(last, |this| this.aria_description(left_out.clone())),
                    )
            }))
            .into_any_element()
    }
}

impl Element for Fitted {
    type RequestLayoutState = Measured;
    type PrepaintState = Placed;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let text = window.text_style();
        let rem = window.rem_size();
        let font_size = text.font_size.to_pixels(rem);
        let mut layered = false;
        let mut measure = |value: SharedString| {
            let run = text.to_run(value.len());
            let line = window
                .text_system()
                .shape_line(value, font_size, &[run], None);
            layered |= pictured(&line);
            line.width()
        };
        let separator = measure(self.row.separator());
        let mut end = Pixels::ZERO;
        let starts = self
            .row
            .items
            .iter()
            .map(|item| {
                let start = end;
                end += measure(item.label.clone()) + separator;
                start
            })
            .collect();
        let width = covered(end - separator, window);
        let mut style = Style::default();
        style.size.width = width.into();
        style.size.height = text.line_height_in_pixels(rem).into();
        style.min_size.width = Pixels::ZERO.into();
        style.flex_shrink = 1.;
        let measured = Measured {
            width,
            starts,
            layered,
        };
        (window.request_layout(style, None, cx), measured)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        measured: &mut Measured,
        window: &mut Window,
        cx: &mut App,
    ) -> Placed {
        let count = self.row.items.len();
        if !runs_out(measured.width, bounds.size.width) {
            let mut row = self.row.draw(Copy::Line, count);
            row.layout_as_root(Size::<AvailableSpace>::from(bounds.size), window, cx);
            row.prepaint_at(bounds.origin, window, cx);
            return Placed::Whole(row);
        }
        let shown = measured
            .starts
            .partition_point(|start| *start < bounds.size.width);
        let (row, rest) = (self.row.clone(), self.row.clone());
        let cut = Runout {
            id: ElementId::Name(row.id.clone()),
            text: row.names(0).into(),
            runs: row.handlers.runs,
            perch: (!row.handlers.quiet).then_some(Perch::Below),
            strip: Strip {
                rtl: row.rtl,
                content: Rc::new(move |copy, _, _| row.draw(copy, count)),
                width: measured.width,
                layered: measured.layered,
            },
        };
        // A line at rest has no use for the links past its end, and a table has many such lines.
        Placed::Cut(cut.prepaint_with(bounds, window, cx, |_, _| rest.draw(Copy::Line, shown)))
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _measured: &mut Self::RequestLayoutState,
        placed: &mut Placed,
        window: &mut Window,
        cx: &mut App,
    ) {
        match placed {
            Placed::Whole(row) => row.paint(window, cx),
            Placed::Cut(cut) => cut.paint(window, cx, |_, _| {}),
        }
    }
}

/// A link that shows its label as it is.
fn plain(
    id: &SharedString,
    index: usize,
    count: usize,
    item: InlineLink,
    handlers: &Handlers,
) -> Stateful<Div> {
    let shown = item.label.clone().into_any_element();
    link(id, index, count, item, handlers, true, shown)
}

/// One link of the line that draws `shown`, a link when it has a value and a click handler, a
/// label otherwise. One that is not `spoken` answers the pointer but no screen reader.
fn link(
    id: &SharedString,
    index: usize,
    count: usize,
    item: InlineLink,
    handlers: &Handlers,
    spoken: bool,
    shown: AnyElement,
) -> Stateful<Div> {
    let InlineLink { label, value } = item;
    let handlers = handlers.clone();
    let role = match value.is_some() && handlers.click.is_some() {
        true => Role::Link,
        false => Role::Label,
    };
    let item = div()
        .id(ElementId::NamedInteger(id.clone(), index as u64))
        .min_w_0()
        .when(spoken, |this| {
            this.role(role)
                .aria_position_in_set(index + 1)
                .aria_size_of_set(count)
                .map(|this| match role {
                    Role::Link => this.aria_label(label.clone()),
                    _ => this.aria_value(label.clone()),
                })
        });
    let Some(value) = value else {
        return item.child(shown);
    };
    item.hover(|style| style.underline())
        .cursor_pointer()
        .when_some(handlers.pins.get(index).cloned().flatten(), Pinnable::pin)
        .when_some(handlers.secondary, |this, handler| {
            let link = InlineLink::new(label.clone(), Some(value.clone()));
            this.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                cx.stop_propagation();
                window.prevent_default();
                handler(&link, event, window, cx);
            })
        })
        .when_some(handlers.rest, |this, handler| {
            let value = value.clone();
            this.on_hover(move |resting, _, cx| handler(value.clone(), *resting, cx))
        })
        .when_some(handlers.click, |this, handler| {
            this.on_click(move |_, _, cx| {
                cx.stop_propagation();
                handler(value.clone(), cx);
            })
        })
        .child(shown)
}

/// A link of a line of several, behind the separator unless it leads.
fn joined(index: usize, link: Stateful<Div>) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .min_w_0()
        .when(index > 0, |this| {
            this.child(div().flex_none().child(SEPARATOR))
        })
        .child(link)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pin::{DraggedPin, PinKind};
    use gpui::{Context, Modifiers, Render, TestAppContext, point, px};
    use std::cell::RefCell;
    use std::time::Duration;

    struct Line {
        clicked: Rc<RefCell<Vec<SharedString>>>,
    }

    impl Render for Line {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicked = self.clicked.clone();
            let names = ["first", "second", "third"];
            div().w(px(60.)).child(
                InlineLinks::new(
                    "line",
                    names.map(|name| InlineLink::new(name, Some(name.into()))),
                    "",
                    gpui::black(),
                )
                .marquee()
                .on_click(move |name, _| clicked.borrow_mut().push(name)),
            )
        }
    }

    #[gpui::test]
    fn a_click_on_a_running_line_goes_to_the_name_under_it(cx: &mut TestAppContext) {
        let clicked = Rc::new(RefCell::new(Vec::new()));
        let log = clicked.clone();
        let (_, ref mut cx) = cx.add_window_view(move |_, _| Line { clicked: log });
        cx.update(|_, cx| cx.set_global(crate::Theme::dark()));
        cx.run_until_parked();
        let at = point(px(10.), px(10.));
        cx.simulate_click(at, Modifiers::default());
        for _ in 0..60 * 20 {
            cx.executor().advance_clock(Duration::from_micros(16_667));
            cx.run_until_parked();
            cx.run_frame();
            cx.simulate_click(at, Modifiers::default());
        }
        clicked.borrow_mut().dedup();
        assert_eq!(
            clicked.borrow()[..4],
            ["first", "second", "third", "first"],
            "the copy behind the line answers too"
        );
    }

    /// A song row around its artist's link, with a place beside it that takes pins.
    struct Row {
        dropped: Rc<RefCell<Vec<Pin>>>,
    }

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let dropped = self.dropped.clone();
            let links = InlineLinks::new(
                "artists",
                [InlineLink::new("artist", Some("artist".into()))],
                "",
                gpui::black(),
            )
            .pin_with(|_, _| Some(Pin::new(PinKind::Artist, "artist", "artist")))
            .without_pin();
            div()
                .flex()
                .child(
                    div()
                        .id("row")
                        .w(px(100.))
                        .pin(Pin::new(PinKind::Song, "song", "song"))
                        .child(links),
                )
                .child(div().id("drop").size(px(100.)).on_drop(
                    move |dragged: &DraggedPin, _, _| {
                        dropped.borrow_mut().push(dragged.pin.clone());
                    },
                ))
        }
    }

    #[gpui::test]
    fn a_link_without_a_pin_drags_the_row_around_it(cx: &mut TestAppContext) {
        let dropped = Rc::new(RefCell::new(Vec::new()));
        let log = dropped.clone();
        let (_, ref mut cx) = cx.add_window_view(move |_, _| Row { dropped: log });
        cx.update(|_, cx| cx.set_global(crate::Theme::dark()));
        cx.run_until_parked();
        let none = Modifiers::default();
        cx.simulate_mouse_down(point(px(10.), px(10.)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(20.), px(10.)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(150.), px(10.)), MouseButton::Left, none);
        cx.simulate_mouse_up(point(px(150.), px(10.)), MouseButton::Left, none);
        let kinds: Vec<_> = dropped.borrow().iter().map(|pin| pin.kind).collect();
        assert_eq!(kinds, [PinKind::Song]);
    }
}
