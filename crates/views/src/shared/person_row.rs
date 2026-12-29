//! Rows that stand for one person in a list, as a song's credits and fans are.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ElementId, Stateful, div};
use router::{Destination, Link as _};
use state::{Peek, Spot};
use ui::{ActiveTheme as _, Glowing as _, Smooth as _};

use crate::shared::ahead::rest;

/// An empty row for one person, keyed `id`, laid out as one line and padded for the light it
/// takes under the pointer. The caller adds the face, the name and anything else in order, and
/// steps the list out by the theme's pad so the row's text lines up with what stands above it.
pub(crate) fn person_row(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id)
        .flex()
        .items_center()
        .min_w_0()
        .gap_3()
        .px(theme.metrics.pad)
        .py(theme.metrics.pad / 2.)
        .smooth(theme.radius)
}

/// `row` opening `to` when pressed and lit under the pointer, reading `peek` ahead while the
/// pointer rests on it. The row takes the link role, so it takes no other. Someone without a page
/// to open leaves the row a plain one, which still reads out under its name.
pub(crate) fn opening(
    row: Stateful<Div>,
    to: impl Into<Option<Destination>>,
    peek: Option<Peek>,
    cx: &App,
) -> AnyElement {
    let Some(to) = to.into() else {
        return row.role(Role::Group).into_any_element();
    };
    let row = row.link(to).glowed(cx.theme().secondary_hover);
    match peek {
        Some(peek) => row
            .on_hover(move |resting, _, cx| rest(peek.clone(), Spot::Link, *resting, cx))
            .into_any_element(),
        None => row.into_any_element(),
    }
}
