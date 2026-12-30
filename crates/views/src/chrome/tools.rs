use std::cell::RefCell;
use std::rc::Rc;

use crate::chrome::Tool;
use gpui::prelude::*;
use gpui::{App, IntoElement, RenderOnce, SharedString, Window, div};
use i18n::t;
use ui::{
    ActiveTheme as _, Button, Filter, FilterChange, Label, MenuItem, Mode, Picker, Popovers,
    RangeScrubber, RangeState, Sort, SortAxis, Switch, Text,
};

const FILTERS: &str = "filters";
const SORTS: &str = "sorts";
const VIEWS: &str = "view-toggle";
/// How strongly the filter button and the chips of its filters take the accent, at rest and under
/// the pointer.
const LIT_FILL: f32 = 0.14;
const LIT_HOVER: f32 = 0.24;

/// Applies a changed filter to the list it narrows.
type Change = Rc<dyn Fn(FilterChange, &mut App)>;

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
    let narrowed = axes.iter().filter(|axis| axis.narrowed()).count();
    let filter_fn = Rc::new(filter_fn);

    let offered = axes.iter().filter(|axis| !axis.idle());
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
            let filter_fn = filter_fn.clone();

            // A switch says the row turns something on, where a bare name reads as a command.
            MenuItem::new(key, axis.label.clone())
                .trailing(Switch::new(key, on).name(axis.label.clone()))
                .on_click(move |_, _, cx| filter_fn(FilterChange::Flag(key, !on), cx))
        }
    });

    let reset = filter_fn.clone();

    // While anything is narrowed the button is a filled pill that counts the filters.
    let button = Button::new("filters-picker").icon("icons/funnel.svg");
    let button = match narrowed {
        0 => button.ghost().tint(theme.muted_foreground),
        count => button
            .label(count.to_string())
            .fill(
                theme.primary.opacity(LIT_FILL),
                theme.primary.opacity(LIT_HOVER),
            )
            .tint(theme.primary),
    };
    let picker = Picker::button(FILTERS, group, button)
        .name(t!("tool-filters"))
        .tooltip("tool-filters")
        .sticky()
        .width(Picker::WIDE)
        .items(items)
        .when(narrowed > 0, |picker| {
            picker.item(MenuItem::separator("filters-end")).item(
                MenuItem::new("filters-reset", t!("filter-reset"))
                    .icon("icons/x.svg")
                    .on_click(move |_, _, cx| reset(FilterChange::Reset, cx)),
            )
        });
    Tool::new(FILTERS, picker)
}

pub(crate) fn views(
    group: &Popovers,
    mode: Mode,
    shift: impl Fn(Mode, &mut App) + 'static,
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
            .on_click(move |_, _, cx| {
                group.close();
                shift(next, cx);
            }),
    )
}

/// The filters that narrow a list right now, each as a chip a press takes off. It draws nothing
/// while the whole list shows.
#[derive(IntoElement)]
pub(crate) struct FilterChips {
    axes: Vec<Filter>,
    change: Change,
    summary: Option<SharedString>,
}

impl FilterChips {
    pub(crate) fn new(
        axes: Vec<Filter>,
        change: impl Fn(FilterChange, &mut App) + 'static,
    ) -> Self {
        Self {
            axes,
            change: Rc::new(change),
            summary: None,
        }
    }

    /// Ends the chips with how much of the list they leave.
    pub(crate) fn summary(mut self, summary: impl Into<SharedString>) -> Self {
        self.summary = Some(summary.into());
        self
    }

    /// Whether any filter is on, so a caller can leave out the room the chips take.
    pub(crate) fn any(&self) -> bool {
        self.axes.iter().any(Filter::narrowed)
    }
}

impl RenderOnce for FilterChips {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let any = self.any();
        let change = self.change;
        let chips = self.axes.into_iter().filter(Filter::narrowed).map(|axis| {
            let change = change.clone();
            let (key, label) = match &axis {
                Filter::Range(range) => (
                    range.key,
                    t!(
                        "filter-range",
                        name = range.label.to_string(),
                        low = range.unit.say(range.value.0).to_string(),
                        high = range.unit.say(range.value.1).to_string()
                    ),
                ),
                Filter::Flag(flag) => (flag.key, flag.label.clone()),
            };
            Button::new(SharedString::from(format!("filter-chip-{key}")))
                .small()
                .name(t!("filter-remove", name = label.to_string()))
                .label(label)
                .trailing("icons/x.svg")
                .fill(
                    theme.primary.opacity(LIT_FILL),
                    theme.primary.opacity(LIT_HOVER),
                )
                .tint(theme.primary)
                .on_click(move |_, _, cx| {
                    let whole = match &axis {
                        Filter::Range(range) => FilterChange::Range(range.key, range.bounds),
                        Filter::Flag(flag) => FilterChange::Flag(flag.key, false),
                    };
                    change(whole, cx);
                })
        });

        div()
            .flex()
            .items_center()
            .min_w_0()
            .gap_2()
            .children(chips)
            .when_some(self.summary.filter(|_| any), |this, summary| {
                this.child(
                    div()
                        .flex_none()
                        .text_size(theme.text(Text::Label))
                        .text_color(theme.muted_foreground)
                        .child(Label::new(summary).spoken("filter-summary")),
                )
            })
    }
}
