use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AbsoluteLength, Anchor, AnyElement, AnyWindowHandle, App, Bounds, ClickEvent, DefiniteLength,
    Div, ElementId, Entity, FocusHandle, Focusable as _, Global, Interactivity, Length,
    MouseButton, MouseClickEvent, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point,
    ScrollEvent, SharedString, Size, Stateful, StyleRefinement, Window, anchored, deferred, div,
    phi, point, px, svg,
};

use crate::Artwork;
use crate::clipped_text::ClippedText;
use crate::form::Submit;
use crate::glass::{Glass as _, blurring, popover_fill};
use crate::input::{FocusAfterFrame as _, FocusFallback, Input};
use crate::linger::Linger;
use crate::metrics::snapped;
use crate::motion::{Glow, PRESS_SCALE, Pressing as _, Rising as _, glow_fill};
use crate::scrollbar::Scrollbar;
use crate::scroller::MiddleScrolling as _;
use crate::separator::Separator;
use crate::shield::Shield;
use crate::smooth::Smooth as _;
use crate::table::{SelectNext, SelectPrevious};
use crate::theme::ActiveTheme as _;
use crate::tooltip::{Perch, Tipped as _};

pub const MENU_CONTEXT: &str = "Menu";

pub(crate) const ESCAPE_KEY: &str = "escape";

const SUBMENU_CLOSE_DELAY: Duration = Duration::from_millis(160);
const SUBMENU_FALLBACK_WIDTH: Pixels = px(236.);
const SUBMENU_TOP: Pixels = px(-14.);
const WINDOW_MARGIN: Pixels = px(8.);
pub(crate) const TRIGGER_GAP: Pixels = px(4.);
const PANEL_SLACK: Pixels = px(6.);
/// How far the pointer has to travel from where the button went down before letting go of it over
/// an item picks that item. A plain click never moves this far, so it only opens the menu.
pub(crate) const HOLD_REACH: f64 = 8.;
const SAFE_X: Pixels = px(6.);
const SAFE_Y: Pixels = px(12.);
const NEAR: usize = Near::InnerBar as usize + 1;
/// Paints a menu over a `Dropdown` panel, so a context menu opened from a field or from a row in
/// the panel is never drawn under it.
const PRIORITY: usize = 2;

type Close = Rc<dyn Fn(&(), &mut Window, &mut App) + 'static>;
type Action = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type StillHeld = Rc<dyn Fn(&App) -> bool>;
type Shown = Rc<dyn Fn(&mut App)>;
type Header = Box<dyn FnOnce(MenuGrip) -> AnyElement + 'static>;

#[derive(Default)]
struct Escape(Rc<RefCell<Option<Close>>>);

impl Global for Escape {}

#[derive(Clone, Default)]
pub(crate) struct Trigger(Rc<Cell<Option<Bounds<Pixels>>>>);

impl Trigger {
    pub(crate) fn observe(&self, bounds: Vec<Bounds<Pixels>>) {
        self.0
            .set(bounds.into_iter().reduce(|one, other| one.union(&other)));
    }

    fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.0.get()
    }

    fn contains(&self, position: Point<Pixels>, slack: Pixels) -> bool {
        self.0
            .get()
            .is_some_and(|bounds| grown(bounds, slack, slack).contains(&position))
    }
}

/// Where the pointer can be that keeps a submenu open. The `Inner` places are the gap, panel
/// and scrollbar of a submenu opened from inside this one.
#[derive(Clone, Copy)]
enum Near {
    Item,
    Gap,
    Panel,
    Bar,
    InnerGap,
    InnerPanel,
    InnerBar,
}

impl Near {
    /// The place this one counts as for the submenus enclosing it.
    fn inward(self) -> Self {
        match self {
            Self::Gap => Self::InnerGap,
            Self::Panel => Self::InnerPanel,
            Self::Bar => Self::InnerBar,
            inner => inner,
        }
    }
}

#[derive(Clone, Default)]
pub struct SubmenuState {
    open: Rc<Cell<bool>>,
    generation: Rc<Cell<u64>>,
    near: Rc<Cell<[bool; NEAR]>>,
    flip: Rc<Cell<Option<bool>>>,
    menu_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    panel_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Keeps the submenu open after the pointer leaves, set while its search holds a query so
    /// the list does not vanish mid-typing.
    held: Rc<Cell<bool>>,
    /// Closes the submenu as soon as the pointer is off both its item and its panel, rather than
    /// after `SUBMENU_CLOSE_DELAY`.
    instant: bool,
}

impl SubmenuState {
    /// A submenu that closes the moment the pointer leaves it, for a menu of sibling submenus
    /// where the delay would show the last one over the next. The pointer cannot cut across
    /// other items on its way to the panel.
    pub fn instant() -> Self {
        Self {
            instant: true,
            ..Self::default()
        }
    }

    fn is_open(&self) -> bool {
        self.open.get()
    }

    fn touched(&self) -> bool {
        self.near.get().iter().any(|there| *there)
    }

    fn near(&self, place: Near, hovered: bool, window: AnyWindowHandle, cx: &mut App) {
        let mut near = self.near.get();
        if near[place as usize] == hovered {
            return;
        }
        near[place as usize] = hovered;
        self.near.set(near);

        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);

        if self.touched() {
            if !self.open.replace(true) {
                cx.refresh_windows();
            }
            return;
        }

        let state = self.clone();
        let delay = match self.instant {
            true => Duration::ZERO,
            false => SUBMENU_CLOSE_DELAY,
        };
        cx.spawn(async move |cx| {
            // even with no delay this waits a turn, so a pointer moving from the item onto the
            // gap or the panel is seen there before the submenu closes
            cx.background_executor().timer(delay).await;
            let inside = cx.update(|cx| {
                cx.update_window(window, |_, window, _| state.covers(window.mouse_position()))
                    .unwrap_or(false)
            });
            cx.update(|cx| {
                if state.generation.get() == generation
                    && !state.touched()
                    && !state.held.get()
                    && !inside
                    && state.open.replace(false)
                {
                    state.flip.set(None);
                    cx.refresh_windows();
                }
            });
        })
        .detach();
    }

    /// Records the pointer at `place` of this submenu, and at the matching inner place of each
    /// submenu in `outer` that it opened from, so those stay open while the pointer is here.
    fn reach(
        &self,
        outer: &[SubmenuState],
        place: Near,
        hovered: bool,
        window: AnyWindowHandle,
        cx: &mut App,
    ) {
        self.near(place, hovered, window, cx);
        for state in outer {
            state.near(place.inward(), hovered, window, cx);
        }
    }

    fn measure_panel(&self, bounds: Bounds<Pixels>) {
        self.panel_bounds.set(Some(grown(bounds, SAFE_X, SAFE_Y)));
    }

    fn measure_menu(&self, bounds: Bounds<Pixels>) {
        self.menu_bounds.set(Some(bounds));
    }

    /// Whether the submenu opens to the left of its menu. Decided once from the panel width
    /// measured last time it was open, or a guess before that; `measure_reach` corrects it.
    fn flipped(&self, viewport_width: Pixels) -> bool {
        if let Some(flip) = self.flip.get() {
            return flip;
        }
        let Some(menu) = self.menu_bounds.get() else {
            return false;
        };
        let width = self
            .panel_bounds
            .get()
            .map(|bounds| bounds.size.width)
            .unwrap_or(SUBMENU_FALLBACK_WIDTH);
        let flip = flips(menu, width, viewport_width);
        self.flip.set(Some(flip));
        flip
    }

    /// Re-decides the side once the submenu's real width is known, so a wrong guess flips it
    /// and a submenu too wide for either side lands on the roomier one.
    fn measure_reach(&self, bounds: Bounds<Pixels>, window: &Window, cx: &mut App) {
        let Some(menu) = self.menu_bounds.get() else {
            return;
        };
        let flip = flips(menu, bounds.size.width, window.viewport_size().width);
        if self.flip.replace(Some(flip)) == Some(flip) {
            return;
        }
        cx.refresh_windows();
    }

    fn covers(&self, position: Point<Pixels>) -> bool {
        self.panel_bounds
            .get()
            .is_some_and(|bounds| bounds.contains(&position))
    }

    fn contains(&self, position: Point<Pixels>) -> bool {
        self.is_open() && self.covers(position)
    }

    pub fn reset(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.open.set(false);
        self.near.set([false; NEAR]);
        self.flip.set(None);
        self.held.set(false);
        self.menu_bounds.set(None);
        self.panel_bounds.set(None);
    }
}

/// A search field drawn above a menu's items, with the row the arrow keys have reached. The
/// menu focuses the field while it is drawn and hands focus back when it closes, so the owner
/// only filters its items by `query`.
#[derive(Clone)]
pub struct MenuSearch {
    input: Entity<Input>,
    cursor: Rc<Cell<Option<usize>>>,
    asked: Rc<RefCell<String>>,
    restore: Rc<RefCell<Option<Option<FocusHandle>>>>,
}

impl MenuSearch {
    pub fn new(hint: &'static str, cx: &mut App) -> Self {
        Self {
            input: cx.new(|cx| Input::new(hint, cx).compact().tucked()),
            cursor: Rc::default(),
            asked: Rc::default(),
            restore: Rc::default(),
        }
    }

    /// The field's text, trimmed and lowercased for matching.
    pub fn query(&self, cx: &App) -> String {
        self.input.read(cx).text().trim().to_lowercase()
    }

    /// Takes focus for the field once, remembering where it was so `release` can give it back.
    /// A query left over from a menu that went away without closing is emptied here.
    fn hold(&self, window: &mut Window, cx: &mut App) {
        if self.restore.borrow().is_some() {
            return;
        }
        if !self.input.read(cx).text().is_empty() {
            self.input.update(cx, |input, cx| input.set_text("", cx));
        }
        let own = self.input.read(cx).focus_handle(cx);
        let before = window.focused(cx).filter(|focus| *focus != own);
        *self.restore.borrow_mut() = Some(before);
        // This runs while the frame draws, so focusing now would report two focused nodes to the
        // accessibility tree. Focus after the frame instead, unless the menu has closed by then.
        let restore = self.restore.clone();
        window.defer(cx, move |window, cx| {
            if restore.borrow().is_some() {
                window.focus(&own, cx);
            }
        });
    }

    /// Empties the field and returns focus to where it was before `hold`. Without that, focus
    /// stays on a field that is no longer drawn and later actions reach no handler. Focus the
    /// user already moved elsewhere stays where it is. With `later` the focus moves once the frame
    /// has drawn, for a release that runs while one draws.
    fn release(&self, later: bool, window: &mut Window, cx: &mut App) {
        let Some(restore) = self.restore.borrow_mut().take() else {
            return;
        };
        self.cursor.set(None);
        self.input.update(cx, |input, cx| input.set_text("", cx));
        if !self.input.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        match (restore, later) {
            (Some(focus), false) => window.focus(&focus, cx),
            (Some(focus), true) => focus.focus_after_frame(window, cx),
            (None, false) => FocusFallback::release(window, cx),
            (None, true) => window.defer(cx, FocusFallback::release),
        }
    }

    /// Forgets the focus to hand back, for an owner about to open the menu afresh after it may
    /// have gone away without closing. The next open takes focus and empties the field.
    pub fn reset(&self) {
        self.restore.borrow_mut().take();
        self.cursor.set(None);
    }

    /// Takes in the field's current query, and says whether it changed since the last draw. A
    /// changed query drops the row the arrow keys had picked.
    fn renewed(&self, cx: &App) -> bool {
        let query = self.query(cx);
        if *self.asked.borrow() == query {
            return false;
        }
        self.cursor.set(None);
        *self.asked.borrow_mut() = query;
        true
    }

    /// The place among the `count` pickable rows the cursor is on. It points at the first
    /// match until the arrow keys move it, and nowhere while the field is empty.
    fn place(&self, count: usize) -> Option<usize> {
        let place = self
            .cursor
            .get()
            .or_else(|| (!self.asked.borrow().is_empty()).then_some(0))?;
        (count > 0).then(|| place.min(count - 1))
    }

    fn walk(&self, count: usize, step: isize) {
        if count == 0 {
            return;
        }
        let place = match self.place(count) {
            Some(place) => (place as isize + step).rem_euclid(count as isize) as usize,
            None if step > 0 => 0,
            None => count - 1,
        };
        self.cursor.set(Some(place));
    }
}

/// What a searchable menu's panel needs to answer the arrow keys and Enter. `rows` holds the
/// item index of every row that can be picked, in order.
struct Keys {
    search: MenuSearch,
    rows: Rc<[usize]>,
    picked: Option<Action>,
    /// Whether the picked row keeps the menu open, so Enter neither closes it nor hands focus back.
    stays: bool,
    action: Option<Action>,
    searches: Rc<[MenuSearch]>,
    scrollbar: Option<Entity<Scrollbar>>,
}

impl Keys {
    fn bind(self, panel: Stateful<Div>) -> Stateful<Div> {
        let Self {
            search,
            rows,
            picked,
            stays,
            action,
            searches,
            scrollbar,
        } = self;
        let back = (search.clone(), rows.clone(), scrollbar.clone());

        panel
            .on_action(move |_: &SelectNext, _, cx| step(&search, &rows, 1, &scrollbar, cx))
            .on_action(move |_: &SelectPrevious, _, cx| {
                let (search, rows, scrollbar) = &back;
                step(search, rows, -1, scrollbar, cx)
            })
            .on_action(move |_: &Submit, window, cx| {
                let Some(press) = picked.as_ref() else {
                    return;
                };
                let click = ClickEvent::default();
                if !stays {
                    release(&searches, window, cx);
                }
                press(&click, window, cx);
                if let Some(action) = action.as_ref() {
                    action(&click, window, cx);
                }
            })
    }
}

struct Submenu {
    menu: Box<Menu>,
    state: SubmenuState,
}

pub struct MenuItem {
    id: ElementId,
    label: SharedString,
    detail: Option<AnyElement>,
    selected: bool,
    /// Whether a keyboard cursor the owner tracks rests on the row. It paints the row like a
    /// selected one but leaves out the check.
    highlighted: bool,
    checked: bool,
    disabled: bool,
    separator: bool,
    content: Option<AnyElement>,
    face: Option<SharedString>,
    icon: Option<&'static str>,
    leading: Option<AnyElement>,
    trailing: Option<AnyElement>,
    artwork: Option<Option<SharedString>>,
    tooltip: Option<SharedString>,
    press: Option<Action>,
    submenu: Option<Submenu>,
    /// Whether picking the item leaves the menu open, for a row that toggles something in place.
    stays: bool,
}

impl FluentBuilder for MenuItem {}

impl MenuItem {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail: None,
            selected: false,
            highlighted: false,
            checked: false,
            face: None,
            disabled: false,
            separator: false,
            content: None,
            icon: None,
            leading: None,
            trailing: None,
            artwork: None,
            tooltip: None,
            press: None,
            submenu: None,
            stays: false,
        }
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Marks the row the owner's own keyboard cursor is on, for a searchable list that keeps
    /// its cursor outside the menu. Unlike `selected`, it draws no check.
    pub fn highlighted(mut self, highlighted: bool) -> Self {
        self.highlighted = highlighted;
        self
    }

    pub fn separator(id: impl Into<ElementId>) -> Self {
        Self {
            disabled: true,
            separator: true,
            ..Self::new(id, "")
        }
    }

    pub fn detail(mut self, detail: impl IntoElement) -> Self {
        self.detail = Some(detail.into_any_element());
        self
    }

    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self.disabled = true;
        self
    }

    pub fn face(mut self, family: impl Into<SharedString>) -> Self {
        self.face = Some(family.into());
        self
    }

    /// Greys the row out and keeps it from being picked. An action that stops applying while its
    /// menu is open turns disabled rather than leaving, so the rows never move under the pointer.
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Shows the Fluent message `key` beside the pointer while the item is hovered.
    pub fn tooltip(mut self, key: impl Into<SharedString>) -> Self {
        self.tooltip = Some(key.into());
        self
    }

    pub fn icon(mut self, path: &'static str) -> Self {
        self.icon = Some(path);
        self
    }

    /// Draws `leading` before the label, such as a small picture of what the item chooses.
    pub fn leading(mut self, leading: impl IntoElement) -> Self {
        self.leading = Some(leading.into_any_element());
        self
    }

    /// Draws `trailing` at the end of the row after the label, such as badges or a small button.
    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    pub fn artwork(mut self, url: Option<impl Into<SharedString>>) -> Self {
        self.artwork = Some(url.map(Into::into));
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.press = Some(Rc::new(handler));
        self
    }

    /// Keeps the menu open after the item is picked, for a checked row that toggles in place.
    /// The caller rebuilds the menu on its next render, so the check follows the new state.
    pub fn stays_open(mut self) -> Self {
        self.stays = true;
        self
    }

    pub fn submenu(mut self, menu: Menu, state: SubmenuState) -> Self {
        let mut menu = menu;
        menu.hover_guard = Some(state.clone());
        self.submenu = Some(Submenu {
            menu: Box::new(menu),
            state,
        });
        self
    }
}

/// The press that opened a menu, which picks the row it is released over. A header drawn with
/// `Menu::header_with` gets it too, so its own buttons can be picked the same way.
#[derive(Clone)]
pub struct MenuPress {
    button: MouseButton,
    at: Point<Pixels>,
    /// Whether the press still counts, for a menu whose last frame can outlive the press.
    still_held: Option<StillHeld>,
}

impl MenuPress {
    /// The button whose release picks what it lands on.
    pub fn button(&self) -> MouseButton {
        self.button
    }

    /// The click that letting go at `event` makes, or `None` when the pointer stayed within
    /// `HOLD_REACH` of where the button went down or the press has already ended.
    pub fn release(&self, event: &MouseUpEvent, cx: &App) -> Option<ClickEvent> {
        if (event.position - self.at).magnitude() <= HOLD_REACH
            || self.still_held.as_ref().is_some_and(|held| !held(cx))
        {
            return None;
        }
        Some(ClickEvent::Mouse(MouseClickEvent {
            down: MouseDownEvent {
                button: self.button,
                position: self.at,
                modifiers: event.modifiers,
                click_count: 1,
                first_mouse: false,
            },
            up: event.clone(),
        }))
    }
}

/// What a header's own buttons need to act like the rows below them.
#[derive(Clone)]
pub struct MenuGrip {
    press: Option<MenuPress>,
    action: Option<Action>,
    searches: Rc<[MenuSearch]>,
}

impl MenuGrip {
    /// The press that opened the menu, when letting go of it can pick a button.
    pub fn press(&self) -> Option<&MenuPress> {
        self.press.as_ref()
    }

    /// Closes the menu the way picking a row does. A menu that stays open after its rows are
    /// picked stays open here too.
    pub fn close(&self, window: &mut Window, cx: &mut App) {
        let Some(action) = self.action.as_ref() else {
            return;
        };
        release(&self.searches, window, cx);
        action(&ClickEvent::default(), window, cx);
    }
}

#[derive(IntoElement)]
pub struct Menu {
    base: Stateful<Div>,
    items: Vec<MenuItem>,
    /// What a screen reader calls the menu, read as focus enters it.
    name: Option<SharedString>,
    dismiss: Option<Close>,
    action: Option<Action>,
    priority: usize,
    deferred: bool,
    scrollbar: Option<Entity<Scrollbar>>,
    header: Option<Header>,
    search: Option<MenuSearch>,
    hover_guard: Option<SubmenuState>,
    /// The states of the submenus this submenu sits inside, outermost first.
    outer: Vec<SubmenuState>,
    trigger: Option<Trigger>,
    pressed: Option<MenuPress>,
    above: bool,
    /// How far from its trigger the panel opens when it stands beside it rather than under it.
    beside: Option<Pixels>,
    /// What the panel lines up with when that is more than its trigger, see [`Menu::along`].
    along: Option<Bounds<Pixels>>,
    shown: Option<Shown>,
}

impl Menu {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            base: div().id(id),
            items: Vec::new(),
            name: None,
            dismiss: None,
            action: None,
            priority: PRIORITY,
            deferred: true,
            scrollbar: None,
            header: None,
            search: None,
            hover_guard: None,
            outer: Vec::new(),
            trigger: None,
            pressed: None,
            above: false,
            beside: None,
            along: None,
            shown: None,
        }
    }

    /// Runs `shown` after each frame that draws the menu, so a submenu can start work the
    /// moment it opens, such as fetching what one of its items copies. It runs again every
    /// frame the menu stays open, so it has to be cheap to repeat.
    pub fn on_shown(mut self, shown: impl Fn(&mut App) + 'static) -> Self {
        self.shown = Some(Rc::new(shown));
        self
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.items.push(item);
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = MenuItem>) -> Self {
        self.items.extend(items);
        self
    }

    /// Puts `items` before the ones already added, with a separator after them when the menu
    /// held anything.
    pub fn lead(mut self, items: impl IntoIterator<Item = MenuItem>) -> Self {
        let mut led: Vec<MenuItem> = items.into_iter().collect();
        if !led.is_empty() && !self.items.is_empty() {
            led.push(MenuItem::separator("lead-separator"));
        }
        self.items.splice(0..0, led);
        self
    }

    /// Names the menu for screen readers, usually after the button or setting that opens it.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub(crate) fn trigger(mut self, trigger: Trigger) -> Self {
        self.trigger = Some(trigger);
        self
    }

    /// Where the right button that opened a context menu went down. Letting go of it over an
    /// item picks that item, as long as the pointer moved `HOLD_REACH` away first.
    pub(crate) fn pressed_at(mut self, at: Point<Pixels>) -> Self {
        self.pressed = Some(MenuPress {
            button: MouseButton::Right,
            at,
            still_held: None,
        });
        self
    }

    /// Where the left button held on the trigger went down, picking an item on release like
    /// `pressed_at`. A release is ignored once `still_held` says the press has ended.
    pub(crate) fn held_at(
        mut self,
        at: Point<Pixels>,
        still_held: impl Fn(&App) -> bool + 'static,
    ) -> Self {
        self.pressed = Some(MenuPress {
            button: MouseButton::Left,
            at,
            still_held: Some(Rc::new(still_held)),
        });
        self
    }

    /// Grows the panel upward from where the menu is placed instead of downward, for one opened
    /// at a point along the bottom of the window. Only a menu with no trigger takes it, since a
    /// trigger already says which side to open on.
    pub(crate) fn above(mut self) -> Self {
        self.above = true;
        self
    }

    /// Lines the panel up with `bounds` rather than with its trigger, for a trigger that is only
    /// the end of a wider control.
    pub(crate) fn along(mut self, bounds: Bounds<Pixels>) -> Self {
        self.along = Some(bounds);
        self
    }

    /// Opens the panel to the right of its trigger, `gap` clear of it and level with its top,
    /// rather than under it. The window's edges push it back in where it would not fit. A menu
    /// with no trigger ignores it.
    pub fn beside(mut self, gap: Pixels) -> Self {
        self.beside = Some(gap);
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn(&(), &mut Window, &mut App) + 'static) -> Self {
        self.dismiss = Some(Rc::new(handler));
        self
    }

    pub(crate) fn on_action(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some(Rc::new(handler));
        self
    }

    pub fn priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }

    pub fn scrollbar(mut self, scrollbar: Entity<Scrollbar>) -> Self {
        self.scrollbar = Some(scrollbar);
        self
    }

    pub fn header(mut self, header: impl IntoElement) -> Self {
        let header = header.into_any_element();
        self.header = Some(Box::new(move |_| header));
        self
    }

    /// Draws the header `build` makes from the menu's grip, so a button in it can close the menu
    /// and can be picked by letting go of the press that opened it, the way a row can.
    pub fn header_with<E: IntoElement>(
        mut self,
        build: impl FnOnce(MenuGrip) -> E + 'static,
    ) -> Self {
        self.header = Some(Box::new(move |grip| build(grip).into_any_element()));
        self
    }

    /// Draws `search` as the header. The arrow keys and Enter then walk and pick the rows
    /// that can be clicked, and the field keeps focus for as long as the menu is drawn.
    pub fn search(mut self, search: MenuSearch) -> Self {
        let input = search.input.clone();
        self.header = Some(Box::new(move |_| input.into_any_element()));
        self.search = Some(search);
        self
    }

    /// The searches in this menu and its submenus, for a caller that closes the menu some way
    /// the menu does not see and has to hand their focus back itself.
    pub(crate) fn searches(&self) -> Rc<[MenuSearch]> {
        self.search
            .iter()
            .chain(
                self.items
                    .iter()
                    .filter_map(|item| item.submenu.as_ref()?.menu.search.as_ref()),
            )
            .cloned()
            .collect()
    }

    fn inline(mut self) -> Self {
        self.deferred = false;
        self
    }
}

impl Styled for Menu {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Menu {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Menu {}

impl RenderOnce for Menu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            mut base,
            items,
            name,
            dismiss,
            action,
            priority,
            deferred: should_defer,
            scrollbar,
            header,
            search,
            hover_guard,
            outer,
            trigger,
            pressed,
            above,
            beside,
            along,
            shown,
        } = self;
        if let Some(shown) = shown {
            cx.defer(move |cx| shown(cx));
        }

        if let Some(search) = search.as_ref() {
            search.hold(window, cx);
        }
        let mut searches: Vec<MenuSearch> = search.iter().cloned().collect();
        for submenu in items.iter().filter_map(|item| item.submenu.as_ref()) {
            let Some(inner) = submenu.menu.search.as_ref() else {
                continue;
            };
            match submenu.state.is_open() {
                true => submenu.state.held.set(!inner.query(cx).is_empty()),
                false => inner.release(true, window, cx),
            }
            searches.push(inner.clone());
        }
        let searches: Rc<[MenuSearch]> = searches.into();
        let header = header.map(|header| {
            header(MenuGrip {
                press: pressed.clone(),
                action: action.clone(),
                searches: searches.clone(),
            })
        });
        let dismiss = dismiss.map(|dismiss| -> Close {
            let searches = searches.clone();
            Rc::new(move |_, window, cx| {
                release(&searches, window, cx);
                dismiss(&(), window, cx);
            })
        });
        let pickable: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.disabled && item.press.is_some())
            .map(|(place, _)| place)
            .collect();
        let renewed = search.as_ref().is_some_and(|search| search.renewed(cx));
        if let Some(scrollbar) = scrollbar.as_ref().filter(|_| renewed) {
            scrollbar.read(cx).scroll().scroll_to_item(0);
        }
        let cursor = search
            .as_ref()
            .and_then(|search| search.place(pickable.len()))
            .map(|place| pickable[place]);
        let picked = cursor.and_then(|place| items[place].press.clone());
        let picked_stays = cursor.is_some_and(|place| items[place].stays);

        if let (Some(scrollbar), Some(guard)) = (scrollbar.as_ref(), hover_guard.clone()) {
            let outer = outer.clone();
            scrollbar.update(cx, |scrollbar, _| {
                scrollbar.set_hover_guard(move |hovered, window, cx| {
                    guard.reach(&outer, Near::Bar, hovered, window, cx)
                });
            });
        }

        let theme = *cx.theme();
        let overrides = std::mem::take(base.style());
        let panel = Trigger::default();
        let nested = hover_guard.is_some();
        let inner_outer: Vec<SubmenuState> =
            outer.iter().cloned().chain(hover_guard.clone()).collect();
        let dismiss_guards = submenu_states(&items);
        let bounds_guards: Vec<_> = items
            .iter()
            .filter_map(|item| item.submenu.as_ref().map(|submenu| submenu.state.clone()))
            .collect();
        let viewport_width = window.viewport_size().width;
        let tucked = crate::metrics::tucked(theme.panel_radius(), window);

        let keys = search.map(|search| Keys {
            search,
            rows: pickable.into(),
            picked,
            stays: picked_stays,
            action: action.clone().filter(|_| !picked_stays),
            searches: searches.clone(),
            scrollbar: scrollbar.clone(),
        });
        let row_searches = searches.clone();
        // Separators and custom content are not choices, so a screen reader counts only the
        // items around them when it says how far down the menu it is.
        let mut choices = 0;
        let positions: Vec<Option<usize>> = items
            .iter()
            .map(|item| match item.separator || item.content.is_some() {
                true => None,
                false => {
                    choices += 1;
                    Some(choices)
                }
            })
            .collect();
        let (row_window, row_cx) = (&mut *window, &mut *cx);
        let row_press = pressed.clone();
        let rows = items.into_iter().enumerate().map(move |(place, item)| {
            let MenuItem {
                id,
                label,
                detail,
                selected,
                highlighted,
                checked,
                disabled,
                separator,
                content,
                face,
                icon,
                leading,
                trailing,
                artwork,
                tooltip,
                press,
                submenu,
                stays,
            } = item;

            if let Some(content) = content {
                return div()
                    .id(id)
                    .flex()
                    .w_full()
                    .min_w_0()
                    .flex_col()
                    .px_3()
                    .py_1()
                    .child(content)
                    .into_any_element();
            }

            if separator {
                return Separator::horizontal().mx_2().my_1().into_any_element();
            }
            let action = action.clone();
            let press_action = action.clone().filter(|_| !stays);
            let press = press.filter(|_| !disabled).map(|press| match stays {
                true => press,
                false => releasing(press, &row_searches),
            });
            let submenu_state = submenu.as_ref().map(|submenu| submenu.state.clone());
            let expanded = submenu.as_ref().map(|submenu| submenu.state.is_open());
            let has_artwork = artwork.is_some();
            let leading = leading.filter(|_| !has_artwork && icon.is_none());
            let detailed = detail.is_some();
            let pressable = press.is_some();
            let pressed = row_press.clone().filter(|_| !disabled);
            let row_id = id.clone();
            // The row keeps its hover fill for a short fade after the pointer leaves. It feeds the
            // glow itself, since a row with a submenu already listens for hover.
            let glow = Glow::keyed(&row_id, row_window, row_cx);
            let marked = selected || highlighted || cursor == Some(place);
            let fill = match disabled {
                true => None,
                false => {
                    let level = glow.update(row_cx, |glow, cx| glow.level(false, row_window, cx));
                    let rest = marked.then_some(theme.secondary_active);
                    glow_fill(rest, theme.secondary_hover, level)
                }
            };

            let row = div()
                .id(id)
                .relative()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                // The gap is part of the row's own width, so a menu widens rather than letting
                // a trailing mark crowd the label.
                .gap_3()
                .px_3()
                .when_else(detailed, |this| this.py_2(), |this| this.py_1())
                .smooth(tucked)
                .role(gpui::accesskit::Role::MenuItem)
                .aria_label(label.clone())
                .when_some(positions[place], |this, position| {
                    this.aria_position_in_set(position)
                        .aria_size_of_set(choices)
                })
                .when(selected, |this| this.aria_selected(true))
                .when(checked, |this| {
                    this.aria_toggled(gpui::accesskit::Toggled::True)
                })
                .when_some(expanded, |this, open| this.aria_expanded(open))
                .when_else(
                    disabled,
                    |this| this.text_color(theme.muted_foreground).cursor_default(),
                    |this| this.cursor_pointer(),
                )
                .when(marked, |this| this.bg(theme.secondary_active))
                .when_some(fill, |this, fill| this.bg(fill))
                // the label column fills the row, so a detail wraps at the menu's width rather
                // than at the label's
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .when_some(artwork, |this, artwork| {
                            this.child(Artwork::new(artwork).size(px(20.)).flex_none())
                        })
                        .when_some(leading, |this, leading| {
                            this.child(div().flex_none().child(leading))
                        })
                        .when_some(icon.filter(|_| !has_artwork), |this, icon| {
                            this.child(
                                svg()
                                    .path(icons::path(icon))
                                    .size(px(14.))
                                    .flex_none()
                                    .text_color(if disabled {
                                        theme.muted_foreground
                                    } else {
                                        theme.popover_foreground
                                    }),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .min_w_0()
                                        .when_some(face, |this, family| {
                                            this.font(gpui::font(family))
                                        })
                                        .child(
                                            ClippedText::new("label", label)
                                                .quiet(tooltip.is_some()),
                                        ),
                                )
                                .when_some(detail, |this, detail| this.child(detail)),
                        ),
                )
                .when_some(trailing, |this, trailing| {
                    this.child(div().flex_none().child(trailing))
                })
                .when(selected || checked, |this| {
                    this.child(div().flex_none().child("✓"))
                })
                .when(submenu.is_some(), |this| {
                    this.child(div().flex_none().child("›"))
                })
                .on_hover(move |hovered, window, cx| {
                    glow.update(cx, |glow, cx| {
                        glow.hover(*hovered);
                        cx.notify();
                    });
                    if let Some(state) = submenu_state.as_ref() {
                        state.near(Near::Item, *hovered, window.window_handle(), cx);
                    }
                })
                .when_some(tooltip.clone(), |this, key| {
                    this.aria_description(i18n::lookup(&key, None))
                })
                .when_some(tooltip, |this, key| this.tip(key, Perch::Follow))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when_some(press, |this, press| {
                    let released = press.clone();
                    let release_action = press_action.clone();
                    this.on_click(move |event, window, cx| {
                        press(event, window, cx);
                        if let Some(action) = press_action.as_ref() {
                            action(event, window, cx);
                        }
                    })
                    .when_some(pressed.clone(), |this, press| {
                        this.on_mouse_up(press.button(), move |event, window, cx| {
                            let Some(click) = press.release(event, cx) else {
                                return;
                            };
                            released(&click, window, cx);
                            if let Some(action) = release_action.as_ref() {
                                action(&click, window, cx);
                            }
                        })
                    })
                })
                .when_some(submenu, |this, mut submenu| {
                    if submenu.menu.action.is_none() {
                        submenu.menu.action = action.clone();
                    }
                    if submenu.menu.pressed.is_none() {
                        submenu.menu.pressed = pressed;
                    }
                    submenu.menu.priority = submenu.menu.priority.max(priority + 1);
                    submenu.menu.outer = inner_outer.clone();
                    let gap_outer = inner_outer.clone();
                    let gap_state = submenu.state.clone();
                    let reach_state = submenu.state.clone();
                    match submenu.state.is_open() {
                        false => this,
                        true => this.child({
                            let flip_left = submenu.state.flipped(viewport_width);
                            let panel = div()
                                .absolute()
                                .top(SUBMENU_TOP)
                                .w(px(0.))
                                .when(flip_left, |this| this.right_full())
                                .when(!flip_left, |this| this.left_full())
                                .on_children_prepainted(move |bounds, window, cx| {
                                    if let Some(bounds) =
                                        bounds.into_iter().reduce(|one, other| one.union(&other))
                                    {
                                        reach_state.measure_reach(bounds, window, cx);
                                    }
                                })
                                .child(
                                    anchored()
                                        .anchor(match flip_left {
                                            true => Anchor::TopRight,
                                            false => Anchor::TopLeft,
                                        })
                                        .snap_to_window_with_margin(WINDOW_MARGIN)
                                        .child(
                                            div()
                                                .id("submenu-safe-area")
                                                .occlude()
                                                .pt_3()
                                                .pb_3()
                                                .when(flip_left, |this| this.pl_3().pr_1())
                                                .when(!flip_left, |this| this.pl_1().pr_3())
                                                .on_hover(move |hovered, window, cx| {
                                                    gap_state.reach(
                                                        &gap_outer,
                                                        Near::Gap,
                                                        *hovered,
                                                        window.window_handle(),
                                                        cx,
                                                    )
                                                })
                                                .child(submenu.menu.inline().relative()),
                                        ),
                                );
                            deferred(panel).with_priority(priority + 1)
                        }),
                    }
                });
            // A row that can be picked shrinks under the pointer the way a button does.
            match pressable {
                true => row
                    .pressing(&row_id, PRESS_SCALE, row_window, row_cx)
                    .into_any_element(),
                false => row.into_any_element(),
            }
        });
        let rows: Vec<AnyElement> = rows.collect();

        let content = match scrollbar.as_ref() {
            Some(scrollbar) => {
                scrollbar.read(cx).sync();
                let gliding = scrollbar.clone();

                div()
                    .middle_scroll(scrollbar)
                    .id("menu-scroll-content")
                    .flex()
                    .flex_1()
                    .w_full()
                    .min_w_0()
                    .min_h_0()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(scrollbar.read(cx).scroll())
                    .on_scroll(move |event: &ScrollEvent, window, cx| {
                        if event.delta.precise() {
                            return;
                        }
                        gliding.update(cx, |bar, _| bar.nudge(window));
                    })
                    .children(rows)
                    .into_any_element()
            }
            None => div()
                .flex()
                .flex_col()
                .on_children_prepainted({
                    let panel = panel.clone();
                    move |bounds, _, _| panel.observe(bounds)
                })
                .gap(px(2.))
                .children(rows)
                .into_any_element(),
        };
        let scrolls = scrollbar.is_some();
        let body = match scrollbar {
            Some(scrollbar) => div()
                .relative()
                .flex()
                .flex_1()
                .w_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .on_children_prepainted({
                    let panel = panel.clone();
                    move |bounds, _, _| panel.observe(bounds)
                })
                .child(content)
                .child(scrollbar)
                .into_any_element(),
            None => content,
        };
        let body = match header {
            Some(header) => div()
                .flex()
                .flex_col()
                .flex_1()
                .w_full()
                .min_w_0()
                .min_h_0()
                .gap_1()
                .on_children_prepainted({
                    let panel = panel.clone();
                    move |bounds, _, _| panel.observe(bounds)
                })
                .child(div().w_full().child(header))
                .child(body)
                .into_any_element(),
            None => body,
        };
        let shielded = should_defer && !nested;
        let chrome = snapped(theme.metrics.title_bar, window);
        let mut overrides = overrides;
        let width = overrides.size.width.take();
        let floor = overrides.min_size.width.take();
        let ceiling = overrides.max_size.height.take();
        // A panel that scrolls never runs past the window. Under a trigger it may grow as far
        // as the roomier side allows, since the anchor moves it above when it fits there better.
        let room = trigger
            .as_ref()
            .and_then(Trigger::bounds)
            .filter(|_| scrolls && beside.is_none())
            .map(|bounds| {
                let below = window.viewport_size().height - bounds.bottom() - WINDOW_MARGIN;
                let above = bounds.top() - WINDOW_MARGIN;
                below.max(above) - TRIGGER_GAP
            });
        let ceiling = match (ceiling, room) {
            (
                Some(Length::Definite(DefiniteLength::Absolute(AbsoluteLength::Pixels(fixed)))),
                Some(room),
            ) => Some(fixed.min(room).into()),
            (None, Some(room)) => Some(room.into()),
            (ceiling, _) => ceiling,
        };
        let right = overrides.inset.left.is_none() && overrides.inset.right.is_some();
        let corner = match (right, above && trigger.is_none()) {
            (true, false) => Anchor::TopRight,
            (false, false) => Anchor::TopLeft,
            (true, true) => Anchor::BottomRight,
            (false, true) => Anchor::BottomLeft,
        };
        let perch = trigger
            .as_ref()
            .and_then(|trigger| trigger.bounds())
            .map(|bounds| along.unwrap_or(bounds))
            .map(|bounds| match beside {
                Some(gap) => (point(bounds.right() + gap, bounds.top()), None),
                None => {
                    let x = match right {
                        true => bounds.right(),
                        false => bounds.left(),
                    };
                    let position = point(x, bounds.top() - TRIGGER_GAP);
                    let offset =
                        point(Pixels::ZERO, bounds.size.height + TRIGGER_GAP + TRIGGER_GAP);
                    (position, Some(offset))
                }
            });
        let frosting = blurring(cx);
        let fill = popover_fill(cx);
        let panel_looks = div()
            .on_children_prepainted({
                let guard = hover_guard.clone();
                move |bounds, _, _| {
                    let Some(bounds) = bounds.into_iter().reduce(|one, other| one.union(&other))
                    else {
                        return;
                    };
                    if let Some(guard) = guard.as_ref() {
                        guard.measure_panel(bounds);
                    }
                    for guard in &bounds_guards {
                        guard.measure_menu(bounds);
                    }
                }
            })
            .id("menu-panel")
            .role(gpui::accesskit::Role::Menu)
            .when_some(name, |this, name| this.aria_label(name))
            .flex()
            .flex_col()
            // the menu sets its own type size and leading, since one opened from a large search
            // field or a page header would otherwise take that text and draw bigger or shorter
            // rows than everywhere else
            .text_size(theme.text(crate::Text::Body))
            .line_height(phi())
            .p_1()
            .smooth(theme.panel_radius())
            .border_1()
            .gap_1()
            .border_color(theme.border)
            .bg(fill)
            .shadow_md()
            .text_color(theme.popover_foreground)
            .key_context(MENU_CONTEXT)
            .when_some(keys, |this, keys| keys.bind(this))
            .when_some(width, |this, width| this.w(width))
            .when_some(floor, |this, floor| this.min_w(floor))
            .when_some(ceiling, |this, ceiling| this.max_h(ceiling))
            .when_some(hover_guard, |this, guard| {
                this.on_hover(move |hovered, window, cx| {
                    guard.reach(&outer, Near::Panel, *hovered, window.window_handle(), cx)
                })
            })
            .occlude()
            // A press on the panel leaves the keyboard in the field it was in, so a context menu
            // opened from a row in a field's dropdown does not put the dropdown away.
            .capture_any_mouse_down(|_, window, cx| crate::input::keep_focus(window, cx))
            .child(body);
        if let Some(dismiss) = dismiss.clone().filter(|_| shielded) {
            arm(dismiss, cx);
        }

        let rising = panel_looks.rising("menu-rise");
        // The renderer drops a backdrop while a paint filter is open and the entrance is one,
        // so the panel cannot carry its own frost on the way in: it would arrive only once the
        // rise was over, which reads as a blink. The frost is a sibling underneath instead,
        // sized to the panel and fading in on the same curve.
        // A context menu opened somewhere else is another showing of the same element, so the
        // one before it still fades out where it stood. A menu held open from its trigger stays
        // the same showing once the button comes up, so it does not rise a second time.
        let turn = pressed
            .filter(|press| press.button == MouseButton::Right)
            .map_or(0, |MenuPress { at, .. }| {
                u64::from(f32::from(at.x).to_bits()) << 32 | u64::from(f32::from(at.y).to_bits())
            });
        let frosted = Linger::new(
            "menu-linger",
            div()
                .relative()
                .when(frosting, |this| {
                    this.frost_under(theme.panel_radius(), "menu-frost")
                })
                .child(rising),
        )
        .turn(turn);
        let surface = match should_defer {
            true => {
                let anchored = anchored().anchor(corner);
                match perch {
                    Some((position, Some(offset))) => anchored.position(position).offset(offset),
                    // A panel beside its trigger has no other side to switch to, so the window
                    // pushes it back in instead.
                    Some((position, None)) => anchored
                        .position(position)
                        .snap_to_window_with_margin(WINDOW_MARGIN),
                    None => anchored.snap_to_window_with_margin(WINDOW_MARGIN),
                }
                .child(frosted)
                .into_any_element()
            }
            false => frosted.into_any_element(),
        };

        let mut menu = base
            .absolute()
            .flex()
            .flex_col()
            .when_some(dismiss, |this, dismiss| {
                let blocked = move |position: Point<Pixels>| {
                    let reachable = !shielded || position.y < chrome;
                    panel.contains(position, PANEL_SLACK)
                        || dismiss_guards.iter().any(|guard| guard.contains(position))
                        || reachable
                            && trigger
                                .as_ref()
                                .is_some_and(|trigger| trigger.contains(position, Pixels::ZERO))
                };
                this.on_mouse_down_out(move |event, window, cx| {
                    if !blocked(event.position) {
                        dismiss(&(), window, cx);
                        // A right press elsewhere means to open that place's menu, not
                        // only to put this one away: the shield over the window took the
                        // press, so it never reached the element under it. Press it again
                        // once the shield is out of the hitboxes, a frame on, and that
                        // element opens its menu as if pressed now.
                        if shielded && event.button == MouseButton::Right {
                            let down = event.clone();
                            window.on_next_frame(move |window, _| {
                                window.on_next_frame(move |window, cx| {
                                    window.dispatch_event(PlatformInput::MouseDown(down), cx);
                                });
                            });
                        }
                    }
                })
            })
            .when(shielded, |this| {
                let viewport = window.viewport_size();
                this.child(
                    anchored().position(point(Pixels::ZERO, chrome)).child(
                        Shield::new("menu-shield")
                            .w(viewport.width)
                            .h(viewport.height - chrome),
                    ),
                )
            })
            .child(surface);

        menu.style().refine(&overrides);

        if should_defer {
            deferred(menu).with_priority(priority).into_any_element()
        } else {
            menu.into_any_element()
        }
    }
}

fn arm(close: Close, cx: &mut App) {
    if cx.try_global::<Escape>().is_none() {
        let armed: Rc<RefCell<Option<Close>>> = Rc::default();
        let watched = armed.clone();
        cx.observe_keystrokes(move |event, window, cx| {
            if event.keystroke.key != ESCAPE_KEY {
                return;
            }
            let Some(close) = watched.borrow_mut().take() else {
                return;
            };
            close(&(), window, cx);
        })
        .detach();

        cx.set_global(Escape(armed));
    }

    let armed = cx.global::<Escape>().0.clone();
    *armed.borrow_mut() = Some(close);
}

/// Picks the side a submenu of `width` opens on: the right when it fits, else the left when
/// that fits, else whichever side has more room and lets it overlap the menu.
fn flips(menu: Bounds<Pixels>, width: Pixels, viewport_width: Pixels) -> bool {
    let right = viewport_width - menu.right() - WINDOW_MARGIN;
    let left = menu.left() - WINDOW_MARGIN;
    match (right >= width, left >= width) {
        (true, _) => false,
        (false, true) => true,
        (false, false) => left > right,
    }
}

/// The states of every submenu reachable from `items`, nested ones included, so a click in any
/// of their panels does not count as a click outside the menu.
fn submenu_states(items: &[MenuItem]) -> Vec<SubmenuState> {
    items
        .iter()
        .filter_map(|item| item.submenu.as_ref())
        .flat_map(|submenu| {
            std::iter::once(submenu.state.clone()).chain(submenu_states(&submenu.menu.items))
        })
        .collect()
}

fn grown(bounds: Bounds<Pixels>, x: Pixels, y: Pixels) -> Bounds<Pixels> {
    Bounds {
        origin: Point {
            x: bounds.origin.x - x,
            y: bounds.origin.y - y,
        },
        size: Size {
            width: bounds.size.width + x * 2.,
            height: bounds.size.height + y * 2.,
        },
    }
}

/// Hands focus back from every search in `searches`, before the menu holding them goes away.
pub(crate) fn release(searches: &[MenuSearch], window: &mut Window, cx: &mut App) {
    for search in searches {
        search.release(false, window, cx);
    }
}

/// Wraps an item's press so the menu's searches give focus back first. A press that opens a
/// dialog then keeps the focus the dialog takes.
fn releasing(press: Action, searches: &Rc<[MenuSearch]>) -> Action {
    let searches = searches.clone();
    Rc::new(move |event, window, cx| {
        release(&searches, window, cx);
        press(event, window, cx);
    })
}

/// Moves a search's cursor `by` rows through `rows` and scrolls the row it lands on into view.
/// The field is notified rather than the window refreshed, so a cached view holding the menu
/// draws again too.
fn step(
    search: &MenuSearch,
    rows: &[usize],
    by: isize,
    scrollbar: &Option<Entity<Scrollbar>>,
    cx: &mut App,
) {
    search.walk(rows.len(), by);
    let Some(place) = search.cursor.get() else {
        return;
    };
    if let Some(scrollbar) = scrollbar {
        scrollbar.read(cx).scroll().scroll_to_item(rows[place]);
    }
    search.input.update(cx, |_, cx| cx.notify());
}

/// Whether a menu is open and waiting for escape to close it, so a dialog under it leaves that
/// escape to the menu.
pub(crate) fn menu_open(cx: &App) -> bool {
    cx.try_global::<Escape>()
        .is_some_and(|escape| escape.0.borrow().is_some())
}
