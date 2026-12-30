use std::cell::Cell;
use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable as _, Pixels, Render, SharedString,
    Window, canvas, div, px, rems,
};
use input::FILTER_CONTEXT;
use ui::{Activate, Dismiss, Input, Listing, PageDown, PageUp, SelectNext, SelectPrevious};
use ui::{ActiveTheme as _, Button, Slots};

const WIDEST: Pixels = px(280.);
/// The share of the row's free room an open field takes at most. The rest is for its spring, which
/// opens it a little too far before it settles.
const SETTLED: f32 = 0.97;
/// The room between two tools, in rems.
const GAP: f32 = 0.25;
/// The key of the search field's slot, which opens and closes like a tool.
const FIELD: &str = "search-field";

/// A width one part of the page measures and another reads on the next frame.
type Measured = Rc<Cell<Option<Pixels>>>;
type Apply = Box<dyn Fn(&str, &mut App)>;
type Tools = Box<dyn Fn(&App) -> Vec<Tool>>;

pub(crate) trait Searchable: 'static {
    fn search(&mut self, query: &str, cx: &mut Context<Self>)
    where
        Self: Sized;

    fn hint() -> SharedString
    where
        Self: Sized,
    {
        "common-search".into()
    }
}

pub(crate) trait Tooled: 'static {
    fn toolbar(&self) -> Entity<Toolbar>;

    fn tools(&self, cx: &App) -> Vec<Tool>;
}

/// One control of a page's toolbar, under a key that stays the same across frames. A page
/// hands over every tool it may show, hidden ones included, so one that goes away can still
/// be drawn while it fades and folds up.
pub(crate) struct Tool {
    key: &'static str,
    element: AnyElement,
    shown: bool,
    /// Whether the tool stands before the search, see [`Tool::leading`].
    leading: bool,
}

impl Tool {
    pub(crate) fn new(key: &'static str, element: impl IntoElement) -> Self {
        Self {
            key,
            element: element.into_any_element(),
            shown: true,
            leading: false,
        }
    }

    /// Whether the tool belongs in the toolbar now. A hidden one folds away and stops drawing.
    pub(crate) fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    /// Stands the tool before the search field, for one that adds to the list rather than changing
    /// how it shows.
    pub(crate) fn leading(mut self) -> Self {
        self.leading = true;
        self
    }
}

pub(crate) struct Toolbar {
    input: Entity<Input>,
    apply: Option<Apply>,
    tools: Option<Tools>,
    open: bool,
    /// Where focus was before the field took it, handed back when the field closes.
    restore: Option<FocusHandle>,
    /// The places of the tools and the search field, which grow and fold as they come and go.
    slots: Slots,
    /// How much room the page has for the toolbar, see [`Toolbar::room`].
    room: Measured,
    /// How much of it everything but the search field takes, gaps included.
    taken: Measured,
}

impl Toolbar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            Input::new("common-search", cx)
                .icon("icons/search.svg")
                .beside_buttons()
        });

        cx.observe(&input, |this, input, cx| {
            let query = input.read(cx).text().to_owned();
            if let Some(apply) = &this.apply {
                apply(&query, cx);
            }
            cx.notify();
        })
        .detach();

        Self {
            input,
            apply: None,
            tools: None,
            open: false,
            restore: None,
            slots: Slots::new(rems(GAP)),
            room: Rc::default(),
            taken: Rc::default(),
        }
    }

    pub fn searchable<V: Searchable + Tooled>(
        view: &Entity<V>,
        cx: &mut Context<V>,
    ) -> Entity<Self> {
        let view = view.clone();
        cx.new(|cx| {
            let mut toolbar = Self::new(cx);
            toolbar.bind(&view, cx);
            toolbar.wire(&view, cx);
            toolbar
        })
    }

    pub fn tooled<V: Tooled>(view: &Entity<V>, cx: &mut Context<V>) -> Entity<Self> {
        let view = view.clone();
        cx.new(|cx| {
            let mut toolbar = Self::new(cx);
            toolbar.wire(&view, cx);
            toolbar
        })
    }

    pub fn bind<V: Searchable>(&mut self, view: &Entity<V>, cx: &mut Context<Self>) {
        let target = view.downgrade();
        self.apply = Some(Box::new(move |query, cx| {
            let query = query.to_owned();
            target.update(cx, |view, cx| view.search(&query, cx)).ok();
        }));
        self.input
            .update(cx, |input, cx| input.set_hint(V::hint(), cx));
        cx.notify();
    }

    pub fn wire<V: Tooled>(&mut self, view: &Entity<V>, cx: &mut Context<Self>) {
        let source = view.downgrade();
        self.tools = Some(Box::new(move |cx| {
            source
                .upgrade()
                .map(|view| view.read(cx).tools(cx))
                .unwrap_or_default()
        }));

        cx.observe(view, |_, _, cx| {
            if !ui::scrolling(cx) {
                cx.notify();
            }
        })
        .detach();
        cx.notify();
    }

    /// Shows the tools straight where they belong on the next frame, for a page that comes
    /// back into view, so tools it gained or lost while away do not slide.
    pub fn rest(&mut self, cx: &mut Context<Self>) {
        self.slots.rest();
        cx.notify();
    }

    /// Reports the room the toolbar has to whoever lays it out, as an element to put in the box
    /// that bounds it. An open search field fits itself into that room instead of being cut
    /// short by it, which would stop its spring dead.
    pub(crate) fn room(&self) -> impl IntoElement + use<> {
        let room = self.room.clone();
        canvas(
            move |bounds, _, _| room.set(Some(bounds.size.width)),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// How wide the open search field stands.
    fn field_width(&self) -> Pixels {
        match (self.room.get(), self.taken.get()) {
            (Some(room), Some(taken)) => ((room - taken) * SETTLED).clamp(Pixels::ZERO, WIDEST),
            _ => WIDEST,
        }
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.apply.is_none() {
            return;
        }

        self.open = true;
        let own = self.input.read(cx).focus_handle(cx);
        if !own.is_focused(window) {
            self.restore = window.focused(cx);
        }
        window.focus(&own, cx);
        cx.notify();
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.open {
            true => self.close(window, cx),
            false => self.focus(window, cx),
        }
    }

    /// Empties and hides the field, and hands focus back to where it was before the field took
    /// it. Focus left on a field that is no longer drawn reaches no handler, shortcuts included.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.input.update(cx, |input, cx| input.set_text("", cx));
        let restore = self.restore.take();
        if self.input.read(cx).focus_handle(cx).is_focused(window) {
            match restore {
                Some(focus) => window.focus(&focus, cx),
                None => ui::FocusFallback::release(window, cx),
            }
        }
        cx.notify();
    }
}

impl Render for Toolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tools = match self.tools.as_ref() {
            Some(tools) => tools(cx),
            None => Vec::new(),
        };
        let (mut leading, mut tools_after) = (Vec::new(), Vec::new());
        for tool in tools {
            let drawn = self
                .slots
                .slot(tool.key, tool.shown, tool.element, window, cx);
            match tool.leading {
                true => leading.extend(drawn),
                false => tools_after.extend(drawn),
            }
        }
        let field = self.apply.is_some().then(|| {
            let field = div()
                .flex()
                .relative()
                .flex_1()
                .min_w_0()
                .child(self.input.clone())
                // A closing field takes no click, which would hand it focus as it goes.
                .when(!self.open, |this| {
                    this.child(div().absolute().inset_0().occlude())
                });
            let width = self.field_width();
            self.slots.sized(FIELD, self.open, width, field, window, cx)
        });
        self.slots.settle();

        let field = field.flatten();
        let place = field.is_some().then_some(leading.len());
        let taken = self.taken.clone();
        let gap = rems(GAP).to_pixels(window.rem_size());

        div()
            .on_children_prepainted(move |bounds, _, _| {
                let others = bounds
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| Some(*index) != place)
                    .map(|(_, bounds)| bounds.size.width + gap);
                taken.set(Some(others.fold(Pixels::ZERO, |sum, width| sum + width)));
            })
            .id("toolbar")
            .role(Role::Toolbar)
            .when(self.apply.is_some(), |this| {
                this.aria_label(i18n::lookup("common-search", None))
            })
            .flex()
            .min_w_0()
            .items_center()
            .justify_end()
            .gap(rems(GAP))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.close(window, cx)))
            // The field answers the keys it has no use for by walking the page's list, and
            // keeps them from reaching the page, which would take the focus off the query.
            .when(self.open, |this| {
                this.key_context(FILTER_CONTEXT)
                    .on_action(|_: &SelectNext, window, cx| {
                        walk(window, cx, |list, window, cx| list.select_next(window, cx));
                    })
                    .on_action(|_: &SelectPrevious, window, cx| {
                        walk(window, cx, |list, window, cx| {
                            list.select_previous(window, cx)
                        });
                    })
                    .on_action(|_: &PageDown, window, cx| {
                        walk(window, cx, |list, window, cx| list.page_down(window, cx));
                    })
                    .on_action(|_: &PageUp, window, cx| {
                        walk(window, cx, |list, window, cx| list.page_up(window, cx));
                    })
                    .on_action(|_: &Activate, window, cx| {
                        walk(window, cx, |list, _, cx| list.activate(cx));
                    })
            })
            .children(leading)
            // The field opens to the left of its button, so nothing after it moves.
            .when(self.apply.is_some(), |this| {
                this.children(field).child(
                    Button::new("search-toggle")
                        .icon(match self.open {
                            true => "icons/x.svg",
                            false => "icons/search.svg",
                        })
                        .tooltip(match self.open {
                            true => "common-dismiss",
                            false => "common-search",
                        })
                        .ghost()
                        .tint(cx.theme().muted_foreground)
                        .aria_expanded(self.open)
                        .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx))),
                )
            })
            .children(tools_after)
    }
}

/// Hands a key the filter field has no use for to the list the page shows, and stops it there,
/// since the page would answer the same key by taking the focus for its rows.
fn walk(window: &mut Window, cx: &mut App, step: impl FnOnce(&dyn Listing, &mut Window, &mut App)) {
    let Some(list) = ui::shown_listing(cx) else {
        return;
    };

    step(list.as_ref(), window, cx);
    cx.stop_propagation();
}
