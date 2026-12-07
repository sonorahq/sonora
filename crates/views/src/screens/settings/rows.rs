use std::rc::Rc;

use gpui::accesskit::{Role, Toggled};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, Hsla, PathBuilder, Pixels, SharedString, Window, canvas, div,
    point, px,
};
use i18n::t;
use ui::{ActiveTheme as _, Button, Label, OptionCard, Room, SpokenLabel, Switch};

use super::SettingsView;

/// How long the dashes of a dashed outline run, how far apart they stand, and how thick its
/// line is.
const DASH: Pixels = px(6.);
const DASH_GAP: Pixels = px(4.);
const DASH_WIDTH: Pixels = px(1.);

/// One row of a group: the label at the start and the control at the end. A description waits
/// behind an info mark after the label, a warning behind a red mark before the control, and
/// both show their words the moment the pointer reaches them. Only a live status, as the
/// state of the update check, stays written under the label. It stands at least one list row
/// tall, with no inset, so labels line up with group headings. The label is text in the
/// accessibility tree and the marks are images named by their words, but nothing ties them to
/// the control, so the caller names a switch, picker or segmented control after the row as well.
#[derive(IntoElement)]
pub(crate) struct Row {
    title: SharedString,
    detail: Option<SharedString>,
    warning: Option<SharedString>,
    status: Option<SharedString>,
    control: AnyElement,
    disabled: bool,
    yielding: bool,
}

impl Row {
    pub(crate) fn new(title: SharedString, control: impl IntoElement) -> Self {
        Self {
            title,
            detail: None,
            warning: None,
            status: None,
            control: control.into_any_element(),
            disabled: false,
            yielding: false,
        }
    }

    /// A row that turns its setting on and off with `switch`, which screen readers hear by the
    /// row's title.
    pub(crate) fn switch(title: SharedString, switch: Switch) -> Self {
        let switch = switch.name(title.clone());
        Self::new(title, switch)
    }

    /// Lets the control give up width before the label does, for a text field that still works
    /// narrowed while a cut label says nothing.
    pub(crate) fn yielding(mut self) -> Self {
        self.yielding = true;
        self
    }

    /// Puts an explanation of the setting behind an info mark after the label.
    pub(crate) fn detail(mut self, detail: SharedString) -> Self {
        self.detail = Some(detail);
        self
    }

    /// Puts a warning about the setting behind a red mark before the control, for a setting
    /// something else takes out of use.
    pub(crate) fn warning(mut self, warning: SharedString) -> Self {
        self.warning = Some(warning);
        self
    }

    /// Writes a live status in muted text under the label, for what the listener reads at a
    /// glance rather than looks up.
    pub(crate) fn status(mut self, status: SharedString) -> Self {
        self.status = Some(status);
        self
    }

    /// Mutes an unavailable setting's label. The caller also disables its control.
    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Mutes a setting Soloist takes out of use while `unavailable`, with the reason behind a
    /// red mark before its control. The caller disables the control.
    pub(crate) fn taken_by_soloist(self, unavailable: bool) -> Self {
        match unavailable {
            true => self
                .disabled(true)
                .warning(t!("settings-soloist-unavailable")),
            false => self,
        }
    }
}

impl RenderOnce for Row {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            title,
            detail,
            warning,
            status,
            control,
            disabled,
            yielding,
        } = self;
        let theme = *cx.theme();
        let info = detail.map(|detail| {
            ui::Hint::new(
                SharedString::from(format!("settings-row-detail-{title}")),
                detail,
            )
        });
        let warning = warning.map(|warning| {
            ui::Hint::new(
                SharedString::from(format!("settings-row-warning-{title}")),
                warning,
            )
            .warning()
        });

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .min_h(theme.metrics.list_row)
            .when(disabled, |this| this.text_color(theme.muted_foreground))
            .child(
                div()
                    .map(|this| match yielding {
                        true => this.flex_none(),
                        false => this.flex_1().min_w_0(),
                    })
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .min_w_0()
                            .child(
                                Label::new(title.clone())
                                    .spoken(SharedString::from(format!("settings-row-{title}")))
                                    .min_w_0()
                                    .truncate(),
                            )
                            .children(info),
                    )
                    .children(status.map(|status| {
                        div()
                            .id(SharedString::from(format!("settings-row-status-{title}")))
                            .role(Role::Paragraph)
                            .aria_label(status.clone())
                            .pr_8()
                            .text_size(theme.text(ui::Text::Small))
                            .text_color(theme.muted_foreground)
                            .child(status)
                    })),
            )
            .child(
                div()
                    .map(|this| match yielding {
                        true => this.flex_1().min_w_0().flex().justify_end(),
                        false => this.flex_none(),
                    })
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(warning)
                    .child(control),
            )
    }
}

/// What a stepper does with the value a button steps to.
type OnStep<V> = Rc<dyn Fn(&V, &mut Window, &mut App) + 'static>;

/// A value between a minus and a plus button that step it, for the end of a row. Each button
/// carries the value it steps to and hands it to `on_step`, and one with nowhere to step is
/// disabled. Screen readers hear each button by its name and the value as text, all inside one
/// group once `group` names it.
#[derive(IntoElement)]
pub(super) struct Stepper<V: Copy + 'static> {
    value: SpokenLabel,
    group: Option<(ElementId, SharedString)>,
    lower: Option<Step<V>>,
    higher: Option<Step<V>>,
    on_step: Option<OnStep<V>>,
}

/// One of a stepper's buttons and the value it steps to, `None` while it cannot step further.
struct Step<V> {
    id: ElementId,
    name: SharedString,
    next: Option<V>,
}

impl<V: Copy + 'static> Stepper<V> {
    pub(super) fn new(value: SpokenLabel) -> Self {
        Self {
            value,
            group: None,
            lower: None,
            higher: None,
            on_step: None,
        }
    }

    /// Gathers the buttons and the value into a group that screen readers hear as `name`.
    pub(super) fn group(mut self, id: impl Into<ElementId>, name: SharedString) -> Self {
        self.group = Some((id.into(), name));
        self
    }

    /// The minus button, which screen readers hear as `name` and which steps to `next`.
    pub(super) fn lower(
        mut self,
        id: impl Into<ElementId>,
        name: SharedString,
        next: Option<V>,
    ) -> Self {
        self.lower = Some(Step {
            id: id.into(),
            name,
            next,
        });
        self
    }

    /// The plus button, which screen readers hear as `name` and which steps to `next`.
    pub(super) fn higher(
        mut self,
        id: impl Into<ElementId>,
        name: SharedString,
        next: Option<V>,
    ) -> Self {
        self.higher = Some(Step {
            id: id.into(),
            name,
            next,
        });
        self
    }

    /// Runs `on_step` with the value a button steps to.
    pub(super) fn on_step(mut self, on_step: impl Fn(&V, &mut Window, &mut App) + 'static) -> Self {
        self.on_step = Some(Rc::new(on_step));
        self
    }
}

impl<V: Copy + 'static> RenderOnce for Stepper<V> {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            value,
            group,
            lower,
            higher,
            on_step,
        } = self;
        let button = |step: Step<V>, label: &'static str| {
            let handler = step.next.zip(on_step.clone());
            Button::new(step.id)
                .label(label)
                .name(step.name)
                .small()
                .outline()
                .disabled(step.next.is_none())
                .when_some(handler, |button, (next, on_step)| {
                    button.on_click(move |_, window, cx| on_step(&next, window, cx))
                })
        };
        let steps = div()
            .flex()
            .items_center()
            .gap_2()
            .children(lower.map(|step| button(step, "\u{2212}")))
            .child(value)
            .children(higher.map(|step| button(step, "+")));

        match group {
            Some((id, name)) => steps
                .id(id)
                .role(Role::Group)
                .aria_label(name)
                .into_any_element(),
            None => steps.into_any_element(),
        }
    }
}

impl SettingsView {
    /// Whether Soloist plays Spotify right now, which takes some settings out of use.
    pub(super) fn soloist_plays(&self, cx: &App) -> bool {
        self.soloist.read(cx).plays(cx)
    }

    /// The note under a setting of Sonora's own sound path, which Soloist goes around. While
    /// Soloist plays Spotify such a setting still reaches local files, so it stays in use and
    /// says so. `None` while Soloist does not play.
    pub(super) fn local_only(&self, cx: &App) -> Option<SharedString> {
        self.soloist_plays(cx)
            .then(|| t!("settings-soloist-local-only"))
    }
}

/// What an option card says to screen readers. The card draws its name but puts nothing in the
/// accessibility tree by itself, so each settings page announces its cards through this.
pub(super) trait Announced: StatefulInteractiveElement + Sized {
    /// Announces the card as the radio button at `place` among `count` options, named `name`
    /// and checked while `chosen`.
    fn choice(self, name: SharedString, chosen: bool, place: usize, count: usize) -> Self {
        self.role(Role::RadioButton)
            .aria_label(name)
            .aria_toggled(Toggled::from(chosen))
            .aria_position_in_set(place + 1)
            .aria_size_of_set(count)
    }
}

impl Announced for OptionCard {}

/// A dashed outline over its parent's edge, rounded by `radius`, for a card standing for
/// something not set up yet. GPUI's dashed border sizes its dashes by its width, which leaves a
/// hairline dotted, so the outline is stroked here with longer dashes. The parent is
/// positioned and keeps a transparent border of the line's width, so nothing moves when the
/// outline gives way to a border.
#[derive(IntoElement)]
pub(super) struct DashedOutline {
    color: Hsla,
    radius: Pixels,
}

impl DashedOutline {
    pub(super) fn new(color: Hsla, radius: Pixels) -> Self {
        Self { color, radius }
    }
}

impl RenderOnce for DashedOutline {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self { color, radius } = self;
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let half = DASH_WIDTH / 2.;
                let (left, top) = (bounds.left() + half, bounds.top() + half);
                let (right, bottom) = (bounds.right() - half, bounds.bottom() - half);
                if right <= left || bottom <= top {
                    return;
                }
                let round = (radius - half)
                    .min((right - left) / 2.)
                    .min((bottom - top) / 2.)
                    .max(Pixels::ZERO);
                let corner = point(round, round);
                let mut path = PathBuilder::stroke(DASH_WIDTH).dash_array(&[DASH, DASH_GAP]);
                path.move_to(point(left + round, top));
                path.line_to(point(right - round, top));
                path.arc_to(corner, Pixels::ZERO, false, true, point(right, top + round));
                path.line_to(point(right, bottom - round));
                path.arc_to(
                    corner,
                    Pixels::ZERO,
                    false,
                    true,
                    point(right - round, bottom),
                );
                path.line_to(point(left + round, bottom));
                path.arc_to(
                    corner,
                    Pixels::ZERO,
                    false,
                    true,
                    point(left, bottom - round),
                );
                path.line_to(point(left, top + round));
                path.arc_to(corner, Pixels::ZERO, false, true, point(left + round, top));
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            },
        )
        // a positioned child stands inside its parent's border, so the outline reaches back over
        // the border's width to trace the edge a border would
        .absolute()
        .top(-DASH_WIDTH)
        .right(-DASH_WIDTH)
        .bottom(-DASH_WIDTH)
        .left(-DASH_WIDTH)
    }
}

/// The grid option cards stand in: `columns` across where the page is wide, fewer as it narrows.
pub(super) fn grid(columns: u16, window: &Window, cx: &App) -> Div {
    let columns = match super::Layout::of(window, cx).room() {
        Room::Tight => columns.min(2),
        Room::Snug => columns.min(3),
        Room::Roomy => columns.min(4),
        Room::Wide | Room::Vast | Room::Grand => columns,
    };
    div().grid().grid_cols(columns.max(1)).gap_3()
}
