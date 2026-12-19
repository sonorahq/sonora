use gpui::prelude::*;
use gpui::{AnyElement, App, Entity, Pixels, SharedString, Window, relative};
use ui::{ActiveTheme as _, LEADING, Label, TableSource, TableState, Text, snapped};

/// One row of a card grid: a heading over a group, or a run of cards by `(display, source row)`.
#[derive(Clone)]
pub(crate) enum DeckRow {
    Heading(usize),
    Cards(Vec<(usize, usize)>),
}

/// A stable key for one row of a card grid, used to keep the scrolled row in place when the grid
/// reflows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeckKey {
    Heading(usize),
    Card(usize),
}

/// Lays the table source's displayed rows into card-grid rows of `columns` cards each, keeping
/// any group headings.
pub(crate) fn deck<S: TableSource>(
    state: &Entity<TableState<S>>,
    columns: usize,
    cx: &App,
) -> Vec<DeckRow> {
    let state = state.read(cx);
    let delegate = state.delegate();
    let mut rows = Vec::new();
    let mut cards = Vec::with_capacity(columns);
    let mut group: Option<SharedString> = None;

    for display in 0..delegate.row_count() {
        let label = delegate.group(display, cx);
        match &label {
            Some(text) if group.as_ref() != Some(text) => {
                if !cards.is_empty() {
                    rows.push(DeckRow::Cards(std::mem::take(&mut cards)));
                }
                rows.push(DeckRow::Heading(display));
            }
            _ => {}
        }
        group = label;
        cards.push((display, delegate.row(display)));
        if cards.len() == columns {
            rows.push(DeckRow::Cards(std::mem::take(&mut cards)));
            cards.reserve(columns);
        }
    }
    if !cards.is_empty() {
        rows.push(DeckRow::Cards(cards));
    }

    rows
}

pub(crate) fn deck_key(rows: &[DeckRow], item_ix: usize) -> Option<DeckKey> {
    match rows.get(item_ix)? {
        DeckRow::Heading(display) => Some(DeckKey::Heading(*display)),
        DeckRow::Cards(cards) => cards.first().map(|(display, _)| DeckKey::Card(*display)),
    }
}

pub(crate) fn deck_row(rows: &[DeckRow], key: DeckKey) -> Option<usize> {
    rows.iter().position(|row| match (row, key) {
        (DeckRow::Heading(display), DeckKey::Heading(anchor)) => *display == anchor,
        (DeckRow::Cards(cards), DeckKey::Card(anchor)) => {
            cards.iter().any(|(display, _)| *display == anchor)
        }
        _ => false,
    })
}

pub(crate) fn head(display: usize, label: SharedString) -> AnyElement {
    Label::new(label)
        .title()
        .heading(("library-group", display), 2)
        .w_full()
        .pt_2()
        .line_height(relative(LEADING))
        .into_any_element()
}

pub(crate) fn head_height(window: &Window, cx: &App) -> Pixels {
    let title = gpui::px((cx.theme().text(Text::Title) / gpui::px(1.) * LEADING).round());

    snapped(head_lead(window) + title, window)
}

/// The room a letter heading keeps above its title, which `head` pads with `pt_2`.
pub(crate) fn head_lead(window: &Window) -> Pixels {
    snapped(window.rem_size() * 0.5, window)
}

/// The room above the first row of a deck. A letter heading brings room of its own above its
/// title, so a deck that opens on one starts that much higher and the title lines up with the
/// cards' side inset. Pass the rows the deck draws this frame, or it stays shifted until the
/// next redraw.
pub(crate) fn deck_lead(rows: &[DeckRow], inset: Pixels, window: &Window) -> Pixels {
    match rows.first() {
        Some(DeckRow::Heading(_)) => (inset - head_lead(window)).max(Pixels::ZERO),
        _ => inset,
    }
}

pub(crate) fn deck_gap(window: &Window) -> Pixels {
    snapped(window.rem_size() * 1.5, window)
}

pub(crate) fn deck_heights(rows: &[DeckRow], tile: Pixels, heading: Pixels) -> Vec<Pixels> {
    rows.iter()
        .map(|row| match row {
            DeckRow::Heading(_) => heading,
            DeckRow::Cards(_) => tile,
        })
        .collect()
}
