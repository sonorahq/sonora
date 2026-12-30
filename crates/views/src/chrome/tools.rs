use std::cell::RefCell;
use std::rc::Rc;

use crate::chrome::Tool;
use gpui::prelude::*;
use gpui::{App, div};
use i18n::t;
use ui::{
    ActiveTheme as _, Button, Filter, FilterChange, Label, MenuItem, Mode, Offer, Picker, Popovers,
    RangeScrubber, RangeState, Sort, SortAxis, Switch, Text,
};

const FILTERS: &str = "filters";
const SORTS: &str = "sorts";
const VIEWS: &str = "view-toggle";
#[derive(Default)]
pub(crate) struct Sliders(RefCell<Vec<(&'static str, RangeState)>>);

impl Sliders {
    fn state(&self, key: &'static str) -> RangeState {
        let mut cache = self.0.borrow_mut();
        if let Some((_, state)) = cache.iter().find(|(known, _)| *known == key) {
            return state.clone();
        }

        let state = RangeState::new(key);
        cache.push((key, state.clone()));
        state
    }
}

pub(crate) fn sorts(
    group: &Popovers,
    axes: Vec<SortAxis>,
    rank: impl Fn(&'static str, &mut App) + 'static,
    cx: &App,
) -> Tool {
    let theme = *cx.theme();
    let sorted = axes.iter().any(|axis| axis.order.is_some());
    let rank = Rc::new(rank);

    let picker = Picker::icon(SORTS, group, "icons/arrow-up-down.svg")
        .large()
        .tooltip("tool-sort")
        .sticky()
        .tint(match sorted {
            true => theme.primary,
            false => theme.muted_foreground,
        })
        .items(axes.into_iter().map(move |axis| {
            let key = axis.key;
            let rank = rank.clone();
            let arrow = axis
                .order
                .filter(|_| axis.directed)
                .map(|order| match order {
                    Sort::Ascending => "icons/chevron-up.svg",
                    Sort::Descending => "icons/chevron-down.svg",
                });

            MenuItem::new(key, axis.label)
                .selected(axis.order.is_some())
                .when_some(arrow, MenuItem::icon)
                .on_click(move |_, _, cx| rank(key, cx))
        }));
    Tool::new(SORTS, picker)
}

pub(crate) fn filters(
    group: &Popovers,
    sliders: &Sliders,
    axes: Vec<Filter>,
    filter_fn: impl Fn(FilterChange, &mut App) + 'static,
    cx: &App,
) -> Tool {
    let theme = *cx.theme();
    let narrowed = axes.iter().any(Filter::narrowed);
    let filter_fn = Rc::new(filter_fn);

    let offered = axes.iter().filter(|axis| axis.offer() != Offer::Hidden);
    let items = offered.map(|axis| match axis {
        Filter::Range(axis) => {
            let key = axis.key;
            let unit = axis.unit;
            let copy = axis.clone();
            let filter_fn = filter_fn.clone();
            let state = sliders.state(key);

            MenuItem::new(key, axis.label.clone()).content(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .py_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(Label::new(axis.label.clone()).eyebrow())
                            .child(
                                Label::new(format!(
                                    "{} - {}",
                                    unit.say(axis.value.0),
                                    unit.say(axis.value.1)
                                ))
                                .spoken(gpui::SharedString::from(format!("{key}-range")))
                                .text_size(theme.text(Text::Small))
                                .text_color(match axis.whole() {
                                    true => theme.muted_foreground,
                                    false => theme.primary,
                                }),
                            ),
                    )
                    .child(
                        RangeScrubber::new(&state, axis.share())
                            .name(axis.label.clone())
                            .values(unit.say(axis.value.0), unit.say(axis.value.1))
                            .stops(axis.stops())
                            .colors(theme.progress_bar, theme.muted, theme.foreground)
                            .on_change(move |share: &(f32, f32), _, cx| {
                                filter_fn(FilterChange::Range(key, copy.at(*share)), cx);
                            }),
                    ),
            )
        }
        Filter::Flag(axis) => {
            let key = axis.key;
            let on = axis.on;
            let idle = axis.offer == Offer::Idle;
            let filter_fn = filter_fn.clone();

            // A switch says the row turns something on, where a bare name reads as a command.
            MenuItem::new(key, axis.label.clone())
                .trailing(Switch::new(key, on).name(axis.label.clone()).disabled(idle))
                .when(idle, MenuItem::disabled)
                .on_click(move |_, _, cx| filter_fn(FilterChange::Flag(key, !on), cx))
        }
    });

    let reset = filter_fn.clone();

    let picker = Picker::icon(FILTERS, group, "icons/funnel.svg")
        .large()
        .tooltip("tool-filters")
        .tint(match narrowed {
            true => theme.primary,
            false => theme.muted_foreground,
        })
        .sticky()
        .width(Picker::WIDE)
        .items(items)
        .item(MenuItem::separator("filters-end"))
        .item(
            MenuItem::new("filters-reset", t!("filter-reset"))
                .icon("icons/x.svg")
                .when(!narrowed, MenuItem::disabled)
                .on_click(move |_, _, cx| reset(FilterChange::Reset, cx)),
        );
    Tool::new(FILTERS, picker)
}

pub(crate) fn views(
    group: &Popovers,
    mode: Mode,
    shift: impl Fn(Mode, &mut App) + 'static,
    cx: &App,
) -> Tool {
    let next = match mode {
        Mode::List => Mode::Grid,
        Mode::Grid => Mode::List,
    };
    let group = group.clone();

    Tool::new(
        VIEWS,
        Button::new(VIEWS)
            .icon(next.icon())
            .tooltip(next.key())
            .ghost()
            .tint(cx.theme().muted_foreground)
            .on_click(move |_, _, cx| {
                group.close();
                shift(next, cx);
            }),
    )
}
