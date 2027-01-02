use std::cell::Cell;
use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable as _, MouseButton,
    MouseDownEvent, Pixels, Render, SharedString, Subscription, Window, canvas, div, px, rems,
};
use input::FILTER_CONTEXT;
use ui::{Activate, Dismiss, Input, Listing, PageDown, PageUp, SelectNext, SelectPrevious};
use ui::{ActiveTheme as _, Button, Slots, Springs, Sprung};

const WIDEST: Pixels = px(280.);
/// The room an open search field gets before anything around it steps aside, enough for the hint
/// of every page.
const NARROWEST: Pixels = px(200.);
/// How close the width of an open field and what steps aside for it have to come to their place.
const LANDING: f32 = 0.5;
const ASIDE_REST: f32 = 0.01;
/// The share of the row's free room an open field takes at most. The rest is for its spring, which
/// opens it a little too far before it settles.
const SETTLED: f32 = 0.97;
/// The room between two tools, in rems.
const GAP: f32 = 0.25;
/// The key of the search field's slot, which opens and closes like a tool.
const FIELD: &str = "search-field";

/// A value one part of the page measures and another reads on the next frame.
type Measured<T> = Rc<Cell<Option<T>>>;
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

/// The room a page has for its toolbar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Room {
    /// How wide the toolbar may stand beside what shares its row.
    pub(crate) beside: Pixels,
    /// How wide it may stand over it.
    pub(crate) whole: Pixels,
    /// How much of `whole` an open search field leaves alone, as long as it has enough itself once
    /// the other tools have folded away.
    pub(crate) spare: Pixels,
}

/// How an open search field fits into the room of a page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Fit {
    width: Pixels,
    /// Whether the field takes the place of what shares the toolbar's row.
    covers: bool,
    /// Whether the other tools fold away, so only the field and its button stand.
    alone: bool,
}

impl Fit {
    /// The field in `room`, where the toolbar without it takes `taken` and its button alone
    /// `toggle`, each with the gap before the field.
    fn of(room: Room, taken: Pixels, toggle: Pixels) -> Self {
        let settled = |width: Pixels| (width * SETTLED).clamp(Pixels::ZERO, WIDEST);
        let over = |free: Pixels| settled((free - room.spare).max(free.min(NARROWEST)));
        let (beside, whole) = (room.beside - taken, room.whole - taken);
        if beside >= NARROWEST {
            return Self {
                width: settled(beside),
                covers: false,
                alone: false,
            };
        }
        match whole - room.spare >= NARROWEST {
            true => Self {
                width: over(whole),
                covers: true,
                alone: false,
            },
            false => Self {
                width: over(room.whole - toggle),
                covers: true,
                alone: true,
            },
        }
    }
}

pub(crate) struct Toolbar {
    input: Entity<Input>,
    apply: Option<Apply>,
    tools: Option<Tools>,
    open: bool,
    /// Where focus was before the field took it, handed back when the field closes.
    restore: Option<FocusHandle>,
    /// Closes an open field that loses focus while empty.
    unfocused: Option<Subscription>,
    /// Whether the field was open when the press on its button landed. The press takes the focus
    /// and may close the field before the click arrives, which would open it again.
    pressed_open: bool,
    /// The places of the tools and the search field, which grow and fold as they come and go.
    slots: Slots,
    /// How much room the page has for the toolbar.
    room: Measured<Room>,
    /// How much of it everything but the search field takes, gaps included.
    taken: Measured<Pixels>,
    /// How the field fits, which a closing one keeps from when it was open.
    fit: Fit,
    /// How wide the open field stands, and how far what shares its row has stepped aside.
    width: Sprung,
    covering: Sprung,
    /// Whether the other tools folded away for the field and are not all back yet.
    folded: bool,
    /// How many times the toolbar came to rest. It is part of the toolbar's element id, so its
    /// buttons forget the icons they showed on the page before.
    visit: usize,
    /// Whether an open field has yet to learn the room of the page it came to.
    arriving: bool,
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
            unfocused: None,
            pressed_open: false,
            slots: Slots::new(rems(GAP)),
            room: Rc::default(),
            taken: Rc::default(),
            fit: Fit::default(),
            width: Sprung::at(0.),
            covering: Sprung::at(0.),
            folded: false,
            visit: 0,
            arriving: false,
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

    /// Shows the tools straight where they belong on the next frame, with no slide and no icon
    /// swap. Call it on every move between pages and once a page learns which tools it has.
    pub fn rest(&mut self, cx: &mut Context<Self>) {
        self.slots.rest();
        self.visit += 1;
        self.arriving = self.open;
        if self.arriving {
            self.room.set(None);
        }
        cx.notify();
    }

    /// Reports the room the toolbar has to whoever lays it out, as an element to put in the box
    /// that bounds it. An open search field fits itself into that room instead of being cut
    /// short by it, which would stop its spring dead.
    pub(crate) fn room(&self) -> impl IntoElement + use<> {
        let room = self.room.clone();
        canvas(
            move |bounds, window, _| {
                let width = bounds.size.width;
                let now = Some(Room {
                    beside: width,
                    whole: width,
                    spare: Pixels::ZERO,
                });
                // The toolbar was laid out with the room of the frame before.
                if room.replace(now) != now {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// Tells the toolbar its room, for a page that knows it before it lays the toolbar out.
    pub(crate) fn fit_in(&self, room: Room) {
        self.room.set(Some(room));
    }

    /// How wide the toolbar stands with its search closed, once it has been laid out.
    pub(crate) fn closed(&self, window: &Window) -> Option<Pixels> {
        let gap = rems(GAP).to_pixels(window.rem_size());
        self.taken
            .get()
            .map(|taken| (taken - gap).max(Pixels::ZERO))
    }

    /// How opaque something may be that stands right where the search field opens.
    pub(crate) fn clearance(&self) -> f32 {
        self.slots.clearance(FIELD)
    }

    /// How opaque something may be that shares the toolbar's row. It steps aside only for a field
    /// that has no room beside it.
    pub(crate) fn beside(&self) -> f32 {
        1. - self.covering.position() * (1. - self.clearance())
    }

    /// Fits an open field into the room there is now and answers how wide it stands. One that has
    /// just opened starts out with its fit, and one that is open eases into another.
    fn follow_fit(&mut self, window: &Window, cx: &App) -> Pixels {
        if self.open {
            let gap = rems(GAP).to_pixels(window.rem_size());
            let toggle = cx.theme().metrics.control + gap;
            self.fit = match self.room.get() {
                Some(room) => Fit::of(room, self.taken.get().unwrap_or(toggle), toggle),
                None => Fit {
                    width: WIDEST,
                    ..Fit::default()
                },
            };
            if self.arriving || self.clearance() >= 1. {
                self.width.jump(self.fit.width.as_f32());
                self.covering.jump(f32::from(self.fit.covers));
            }
        }
        let (width, covers) = (self.fit.width.as_f32(), f32::from(self.fit.covers));
        self.covering
            .follow(covers, Springs::RESIZE, ASIDE_REST, window, cx);
        px(self
            .width
            .follow(width, Springs::RESIZE, LANDING, window, cx))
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
        if self.unfocused.is_none() {
            self.unfocused = Some(cx.on_blur(&own, window, Self::leave));
        }
        window.focus(&own, cx);
        cx.notify();
    }

    /// Closes the field once the focus has moved on, unless it holds a query, which still filters
    /// the page. Another window coming to the front takes the focus only for a while.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open && window.is_window_active() && self.input.read(cx).text().is_empty() {
            self.close(window, cx);
        }
    }

    fn toggle(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let open = match event {
            ClickEvent::Mouse(_) => self.pressed_open,
            _ => self.open,
        };
        match open {
            true => self.close(window, cx),
            false => self.focus(window, cx),
        }
    }

    /// Empties and hides the field, and hands focus back to where it was before the field took
    /// it. Focus left on a field that is no longer drawn reaches no handler, shortcuts included.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.unfocused = None;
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
        let shown = (self.clearance(), self.beside());
        if self.arriving {
            self.slots.rest();
        }
        let width = self.follow_fit(window, cx);
        self.arriving &= self.open && self.room.get().is_none();
        let alone = self.open && self.fit.alone;
        let (mut leading, mut tools_after) = (Vec::new(), Vec::new());
        for tool in tools {
            let drawn = self
                .slots
                .slot(tool.key, tool.shown && !alone, tool.element, window, cx);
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
            self.slots.sized(FIELD, self.open, width, field, window, cx)
        });
        self.slots.settle();
        // The page read how opaque its own buttons may be before this frame's step.
        if shown != (self.clearance(), self.beside()) {
            window.request_animation_frame();
        }
        self.folded = alone || self.folded && !self.slots.resting();

        let field = field.flatten();
        let place = field.is_some().then_some(leading.len());
        // Tools that folded away for the field still count, or they would come right back.
        let standing = !self.folded && (field.is_none() || self.open);
        let taken = self.taken.clone();
        let gap = rems(GAP).to_pixels(window.rem_size());

        div()
            .on_children_prepainted(move |bounds, window, _| {
                if !standing {
                    return;
                }
                let others = bounds
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| Some(*index) != place)
                    .map(|(_, bounds)| bounds.size.width + gap);
                let now = Some(others.fold(Pixels::ZERO, |sum, width| sum + width));
                // The page made room for the toolbar of the frame before.
                if taken.replace(now) != now {
                    window.request_animation_frame();
                }
            })
            .id(("toolbar", self.visit))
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
                        .capture_any_mouse_down(cx.listener(
                            |this, event: &MouseDownEvent, _, _| {
                                if event.button == MouseButton::Left {
                                    this.pressed_open = this.open;
                                }
                            },
                        ))
                        .on_click(
                            cx.listener(|this, event, window, cx| this.toggle(event, window, cx)),
                        ),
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

#[cfg(test)]
mod tests {
    use super::*;

    const TOGGLE: Pixels = px(36.);
    const TAKEN: Pixels = px(108.);

    fn fit(beside: f32, whole: f32, spare: f32) -> Fit {
        let room = Room {
            beside: px(beside),
            whole: px(whole),
            spare: px(spare),
        };
        Fit::of(room, TAKEN, TOGGLE)
    }

    #[test]
    fn a_search_field_asks_for_room_before_it_gets_cramped() {
        let roomy = fit(600., 900., 0.);
        assert_eq!(
            (roomy.width, roomy.covers, roomy.alone),
            (WIDEST, false, false)
        );

        // what shares the row steps aside first, then the other tools
        let covering = fit(250., 400., 0.);
        assert!(covering.covers && !covering.alone);
        assert!(covering.width >= NARROWEST);
        let alone = fit(60., 240., 0.);
        assert!(alone.covers && alone.alone);
        assert!(alone.width > px(190.) && alone.width + TOGGLE <= px(240.));
    }

    #[test]
    fn a_title_keeps_its_room_only_while_the_field_has_enough() {
        assert_eq!(fit(0., 500., 120.).width, px(272.) * SETTLED);
        // the other tools go before the title does
        let tight = fit(0., 350., 120.);
        assert_eq!((tight.width, tight.alone), (NARROWEST * SETTLED, true));
    }

    #[test]
    fn a_field_never_leaves_its_room() {
        for whole in 0..1000 {
            let fit = fit(0., whole as f32, 120.);
            let taken = match fit.alone {
                true => TOGGLE,
                false => TAKEN,
            };
            assert!(fit.width >= Pixels::ZERO);
            assert!(fit.width == Pixels::ZERO || fit.width + taken <= px(whole as f32));
        }
    }
}
