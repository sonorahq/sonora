//! The menu a right click on an item in a bar opens: take the item out of its bar, or arrange
//! the bars.
//!
//! One menu is open at a time, whichever bar it was opened in, so the item it is about lives in
//! a global and every bar draws the menu while it is about one of its own slots.

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Global, MouseButton, MouseDownEvent, Pixels, Point, div};
use i18n::t;
use router::{Destination, navigate};
use state::{Item, Slot};
use ui::{Menu, MenuItem, Popup};

use super::{Look, items, label, remove};

/// The item a right click picked: where it stands, and where the pointer was.
#[derive(Clone, Copy)]
struct Picked {
    slot: Slot,
    index: usize,
    item: Item,
    at: Point<Pixels>,
}

/// The item the open menu is about, if one is open.
#[derive(Default)]
struct Open(Option<Picked>);

impl Global for Open {}

/// Redraws the bar `cx` belongs to whenever an item's menu opens or closes, since the bar draws
/// it. Bars draw from a cache that only their own notify clears.
pub(crate) fn watch_menu<T: 'static>(cx: &mut Context<T>) {
    cx.default_global::<Open>();
    cx.observe_global::<Open>(|_, cx| cx.notify()).detach();
}

/// Wraps `element`, the item at `index` of `slot`, so a right click on it opens its menu
/// rather than the bar's own.
pub(crate) fn pickable(slot: Slot, index: usize, item: Item, element: AnyElement) -> AnyElement {
    div()
        .flex()
        .map(|this| match (slot.stacks(), super::look(item, slot)) {
            (true, _) => this.flex_col().w_full(),
            // A field gives way in a narrow bar, as it does standing in the bar on its own.
            (false, Look::Field { .. }) => this.flex_shrink_1().min_w_0().items_center(),
            (false, Look::Button) => this.flex_none().items_center(),
        })
        .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            // The bars are arranged by dragging while the customize page shows.
            if super::tiled(cx) {
                return;
            }
            cx.set_global(Open(Some(Picked {
                slot,
                index,
                item,
                at: event.position,
            })));
        })
        .child(element)
        .into_any_element()
}

/// The open menu, while it is about an item of one of `slots`, which the bar drawing it holds.
pub(crate) fn item_menu(slots: &[Slot], cx: &App) -> Option<Popup> {
    let picked = cx.try_global::<Open>()?.0?;
    if !slots.contains(&picked.slot) {
        return None;
    }
    let name = i18n::lookup(label(picked.item), None);
    let menu = Menu::new("panel-item-menu")
        .name(name.clone())
        .item(
            MenuItem::new(
                "panel-item-remove",
                t!("panels-remove", name = name.as_ref()),
            )
            .icon("icons/x.svg")
            .on_click(move |_, _, cx| {
                // The arrangement may have changed under the open menu, so the item is checked
                // to still stand where it was picked.
                if items(picked.slot, cx).get(picked.index) == Some(&picked.item) {
                    remove(picked.slot, picked.index, cx);
                }
            }),
        )
        .item(MenuItem::separator("panel-item-rule"))
        .item(
            MenuItem::new("panel-item-customize", t!("panels-customize"))
                .icon("icons/pencil.svg")
                .on_click(|_, _, cx| navigate(Destination::Customize, cx)),
        );
    let popup = Popup::new(picked.at, menu).on_close(|_, _, cx| cx.set_global(Open(None)));
    Some(match picked.slot {
        Slot::Player => popup.above(),
        _ => popup,
    })
}
