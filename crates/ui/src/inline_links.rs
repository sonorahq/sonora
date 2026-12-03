use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Div, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, MouseButton, MouseDownEvent, Pixels, SharedString, Size,
    Stateful, Style, StyleRefinement, TextStyle, Window, div, px,
};

use crate::pin::{Pin, Pinnable};

/// What a truncated line puts between its links.
const SEPARATOR: &str = ", ";
/// What a truncated line ends with when some of its links are left out.
const MORE: &str = ", …";
/// How far a line may measure past its box and still count as fitting, since the box is rounded
/// to device pixels while the measured text is not.
const SLACK: Pixels = px(1.);
/// How many characters of a link have to show before it is worth ellipsizing rather than
/// leaving out.
const STUB: usize = 3;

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
type SecondaryHandler = Rc<dyn Fn(&InlineLink, &MouseDownEvent, &mut Window, &mut App) + 'static>;
type PinFor = Rc<dyn Fn(&InlineLink, &App) -> Option<Pin> + 'static>;

/// What a link does when it is clicked, right-clicked and dragged.
#[derive(Clone, Default)]
struct Handlers {
    click: Option<ClickHandler>,
    secondary: Option<SecondaryHandler>,
    pin: Option<PinFor>,
    /// The pin of each link, by its place in the line, resolved from `pin` once a render.
    pins: Rc<[Option<Pin>]>,
}

/// A comma-separated line of links, such as a track's artists. A truncated line shows the leading
/// links that fit whole and ends in ", …" when some are left out, and when not even the first
/// one fits with that mark, the first one ellipsizes alone.
#[derive(IntoElement)]
pub struct InlineLinks {
    base: Div,
    id: SharedString,
    items: Vec<InlineLink>,
    fallback: SharedString,
    color: Hsla,
    text_size: Option<Pixels>,
    clip: bool,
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
            handlers: Handlers::default(),
        }
    }

    pub fn text_size(mut self, text_size: Pixels) -> Self {
        self.text_size = Some(text_size);
        self
    }

    pub fn truncate(mut self) -> Self {
        self.clip = true;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(SharedString, &mut App) + 'static) -> Self {
        self.handlers.click = Some(Rc::new(handler));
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

        // A clipped list ellipsizes its text rather than hiding overflow, so a text shadow
        // set on it is not cut off at the line box.
        let mut links = base
            .flex()
            .min_w_0()
            .when(!clip, |this| this.overflow_hidden())
            .text_color(color)
            .when_some(text_size, |this, text_size| this.text_size(text_size))
            .when(clip, |this| this.whitespace_nowrap());
        let count = items.len();
        links = match (count, clip) {
            (0, _) => {
                // the fallback is static text, so it is spoken as a label named by its value
                let spoken = div()
                    .id((ElementId::Name(id), "fallback"))
                    .role(gpui::accesskit::Role::Label)
                    .aria_value(fallback.clone());
                match clip {
                    true => links.child(spoken.min_w_0().text_ellipsis().child(fallback)),
                    false => links.child(spoken.child(fallback)),
                }
            }
            (1, _) => links.children(items.into_iter().map(|item| {
                link(&id, 0, 1, item, handlers.clone(), clip)
                    .flex_shrink(1.)
                    .into_any_element()
            })),
            (_, true) => links.child(Fitted::new(id, items, handlers)),
            (_, false) => links.children(items.into_iter().enumerate().map(|(index, item)| {
                joined(
                    index,
                    link(&id, index, count, item, handlers.clone(), false),
                )
            })),
        };
        links.style().refine(&overrides);
        links
    }
}

/// How many of a truncated line's links show.
#[derive(Clone, Copy)]
enum Fit {
    /// Every link fits whole.
    All,
    /// This many leading links show whole and the next one ellipsizes into the given width.
    Partial(usize, Pixels),
    /// This many leading links fit whole together with the closing ", …".
    Lead(usize),
    /// Only the first link shows, ellipsized to the given width.
    First(Pixels),
}

/// The links of a truncated line of several, laid out once its width is known. It asks for the
/// width of every link in a row and the height of one line, and picks which links show from the
/// width it is given.
struct Fitted {
    id: SharedString,
    items: Vec<InlineLink>,
    handlers: Handlers,
    child: Option<AnyElement>,
}

/// The measured text of a [`Fitted`] line, taken in the text style the line inherits: what the
/// line asks for when it is laid out. What only a line too narrow for every link needs is
/// measured once the line's width is known, and only as far as the fit looks.
struct Measured {
    labels: Vec<Pixels>,
    separator: Pixels,
}

impl Fitted {
    fn new(id: SharedString, items: Vec<InlineLink>, handlers: Handlers) -> Self {
        Self {
            id,
            items,
            handlers,
            child: None,
        }
    }

    /// The row for `fit`, sized to the line's own box.
    fn row(&self, fit: Fit, size: Size<Pixels>) -> AnyElement {
        let count = self.items.len();
        let shown = match fit {
            Fit::All => count,
            Fit::Partial(lead, _) => lead + 1,
            Fit::Lead(lead) => lead,
            Fit::First(_) => 1,
        };
        div()
            .flex()
            .w(size.width)
            .h(size.height)
            .children(self.items[..shown].iter().enumerate().map(|(index, item)| {
                let link = link(
                    &self.id,
                    index,
                    count,
                    item.clone(),
                    self.handlers.clone(),
                    true,
                );
                match fit {
                    Fit::First(width) => link.flex_shrink(1.).max_w(width).into_any_element(),
                    Fit::Partial(lead, width) if index == lead => div()
                        .flex()
                        .flex_none()
                        .child(div().flex_none().child(SEPARATOR))
                        .child(link.flex_shrink(1.).max_w(width))
                        .into_any_element(),
                    _ => joined(index, link),
                }
            }))
            .when(matches!(fit, Fit::Lead(_)), |this| {
                // the hidden links are named here, so a screen reader still hears them all
                let hidden = self.items[shown..]
                    .iter()
                    .map(|item| item.label.as_ref())
                    .collect::<Vec<_>>()
                    .join(SEPARATOR);
                this.child(
                    div()
                        .id((ElementId::Name(self.id.clone()), "more"))
                        .role(gpui::accesskit::Role::Label)
                        .aria_value(hidden)
                        .flex_none()
                        .child(MORE),
                )
            })
            .into_any_element()
    }
}

impl Measured {
    /// The width of the first `count` links in a row.
    fn lead(&self, count: usize) -> Pixels {
        let labels = self.labels[..count]
            .iter()
            .fold(Pixels::ZERO, |sum, width| sum + *width);
        labels + self.separator * count.saturating_sub(1) as f32
    }

    /// Shows as many links whole as fit, then as much of the next one as still reads, then a
    /// closing ", …", and only then the first link alone. `stub` measures the narrowest the link
    /// at an index may ellipsize to and `more` the closing ", …", each asked only when a link is
    /// left out and only for the links the fit weighs.
    fn fit(
        &self,
        width: Pixels,
        mut stub: impl FnMut(usize) -> Pixels,
        more: impl FnOnce() -> Pixels,
    ) -> Fit {
        let count = self.labels.len();
        let room = width + SLACK;
        if self.lead(count) <= room {
            return Fit::All;
        }
        let whole = (1..count)
            .rev()
            .find(|&lead| self.lead(lead) <= room)
            .unwrap_or(0);
        let (mut more, mut closing) = (Some(more), Pixels::ZERO);
        for lead in (1..=whole).rev() {
            let rest = width - self.lead(lead) - self.separator;
            if rest + SLACK >= stub(lead) {
                return Fit::Partial(lead, rest);
            }
            if let Some(more) = more.take() {
                closing = more();
            }
            if self.lead(lead) + closing <= room {
                return Fit::Lead(lead);
            }
        }
        // a first link that would fit whole is cut short, so the line still ends in "…"
        Fit::First(width.min(self.labels[0] - SLACK))
    }
}

impl Element for Fitted {
    type RequestLayoutState = Measured;
    type PrepaintState = ();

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
    ) -> (LayoutId, Measured) {
        let text = window.text_style();
        let rem = window.rem_size();
        let measured = Measured {
            labels: self
                .items
                .iter()
                .map(|item| measure(&text, item.label.clone(), window))
                .collect(),
            separator: measure(&text, SharedString::new_static(SEPARATOR), window),
        };
        let mut style = Style::default();
        style.size.width = measured.lead(self.items.len()).into();
        style.size.height = text.line_height_in_pixels(rem).into();
        style.min_size.width = Pixels::ZERO.into();
        style.flex_shrink = 1.;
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
    ) {
        // A line that fits whole, as most do, measures nothing more here.
        let fit = measured.fit(
            bounds.size.width,
            |index| {
                let stub = self.items[index]
                    .label
                    .chars()
                    .take(STUB)
                    .collect::<String>();
                measure(&window.text_style(), format!("{stub}…").into(), window)
            },
            || measure(&window.text_style(), SharedString::new_static(MORE), window),
        );
        let mut child = self.row(fit, bounds.size);
        child.layout_as_root(Size::<AvailableSpace>::from(bounds.size), window, cx);
        child.prepaint_at(bounds.origin, window, cx);
        self.child = Some(child);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _measured: &mut Measured,
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = self.child.as_mut() {
            child.paint(window, cx);
        }
    }
}

/// How wide `value` sets on one line in the `text` style.
fn measure(text: &TextStyle, value: SharedString, window: &Window) -> Pixels {
    let run = text.to_run(value.len());
    let font_size = text.font_size.to_pixels(window.rem_size());
    window
        .text_system()
        .shape_line(value, font_size, &[run], None)
        .width()
}

/// One link of the line, a link when it has a value and a click handler, a label otherwise.
fn link(
    id: &SharedString,
    index: usize,
    count: usize,
    item: InlineLink,
    handlers: Handlers,
    clip: bool,
) -> Stateful<Div> {
    let InlineLink { label, value } = item;
    let linking = handlers.click.is_some();
    let item = div()
        .id(ElementId::NamedInteger(id.clone(), index as u64))
        .aria_position_in_set(index + 1)
        .aria_size_of_set(count)
        .min_w_0()
        .when(clip, |this| this.text_ellipsis());
    match value {
        Some(value) => item
            .role(match linking {
                true => gpui::accesskit::Role::Link,
                false => gpui::accesskit::Role::Label,
            })
            .map(|this| match linking {
                true => this.aria_label(label.clone()),
                false => this.aria_value(label.clone()),
            })
            .hover(|style| style.underline())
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
            .when_some(handlers.click, |this, handler| {
                this.on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    handler(value.clone(), cx);
                })
            })
            .child(label),
        None => item
            .role(gpui::accesskit::Role::Label)
            .aria_value(label.clone())
            .child(label),
    }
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
    use std::cell::RefCell;

    use gpui::px;

    use super::{Fit, Measured};

    /// A line of links as wide as `labels`, set apart by six pixels.
    fn line(labels: &[f32]) -> Measured {
        Measured {
            labels: labels.iter().map(|width| px(*width)).collect(),
            separator: px(6.),
        }
    }

    #[test]
    fn a_line_that_fits_whole_measures_no_stub() {
        let asked = RefCell::new(Vec::new());

        let fit = line(&[40., 50.]).fit(
            px(200.),
            |index| {
                asked.borrow_mut().push(index);
                px(15.)
            },
            || panic!("measured the closing mark of a line that fits"),
        );

        assert!(matches!(fit, Fit::All));
        assert!(asked.borrow().is_empty());
    }

    #[test]
    fn a_short_line_measures_only_the_stub_it_ellipsizes() {
        let asked = RefCell::new(Vec::new());

        let fit = line(&[40., 50., 60.]).fit(
            px(120.),
            |index| {
                asked.borrow_mut().push(index);
                px(15.)
            },
            || panic!("measured the closing mark of a line that ellipsizes"),
        );

        assert!(matches!(fit, Fit::Partial(2, rest) if rest == px(18.)));
        assert_eq!(*asked.borrow(), [2]);
    }

    #[test]
    fn a_fit_walks_back_measuring_each_stub_it_weighs() {
        let asked = RefCell::new(Vec::new());

        let fit = line(&[20., 20., 20., 100.]).fit(
            px(75.),
            |index| {
                asked.borrow_mut().push(index);
                px(30.)
            },
            || px(10.),
        );

        assert!(matches!(fit, Fit::Lead(2)));
        assert_eq!(*asked.borrow(), [3, 2]);
    }

    #[test]
    fn a_line_too_narrow_for_its_first_link_cuts_that_one_short() {
        let fit = line(&[80., 50.]).fit(
            px(60.),
            |_| panic!("measured a stub with no whole link before it"),
            || panic!("measured the closing mark with no whole link before it"),
        );

        assert!(matches!(fit, Fit::First(width) if width == px(60.)));
    }
}
