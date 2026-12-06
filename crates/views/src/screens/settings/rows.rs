use gpui::accesskit::{Role, Toggled};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, Hsla, PathBuilder, Pixels, SharedString, Window, canvas, div, point, px,
};
use i18n::t;
use ui::{ActiveTheme as _, Button, Label, OptionCard, Room, Switch};

use super::SettingsView;

/// How long the dashes of a dashed outline run, how far apart they stand, and how thick its
/// line is.
const DASH: Pixels = px(6.);
const DASH_GAP: Pixels = px(4.);
const DASH_WIDTH: Pixels = px(1.);

/// How strongly a chip that is on fills with the accent, under the pointer and at rest, and
/// how strongly its border takes it.
const CHIP_FILL: f32 = 0.12;
const CHIP_HOVER: f32 = 0.2;
const CHIP_EDGE: f32 = 0.55;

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

/// The looks a settings page gives a button.
pub(super) trait SettingsButton: Sized {
    /// Makes the button a row that opens a page of its own, ending in a chevron. The whole row
    /// is the button, and a `detail` stands in muted text before the chevron.
    fn drill(self, cx: &App) -> Self;

    /// Makes the button a row that opens something outside Sonora, a page in the browser or a
    /// file, marked so.
    fn outward(self, cx: &App) -> Self;

    /// Makes the button a chip for one setting that turns on and off: its icon and short
    /// `label` in a bordered button, washed and edged with the accent while `on` and muted while
    /// off. A few stand side by side at the end of one row, so related switches share it.
    /// Screen readers hear a toggle button called `name`, the setting's full name, since the
    /// short label leans on the row's.
    fn chip(self, label: SharedString, name: SharedString, on: bool, cx: &App) -> Self;
}

impl SettingsButton for Button {
    fn drill(self, cx: &App) -> Self {
        whole(self, "icons/chevron-right.svg", cx)
    }

    fn outward(self, cx: &App) -> Self {
        whole(self, "icons/external-link.svg", cx)
    }

    fn chip(self, label: SharedString, name: SharedString, on: bool, cx: &App) -> Self {
        let theme = cx.theme();
        // a chip whose label already says it all is named by its label alone, so it is read once
        let named = name != label;

        self.outline()
            .small()
            .label(label)
            .when(named, |chip| chip.name(name))
            .toggled(on)
            .map(|chip| match on {
                true => chip
                    .fill(
                        theme.primary.opacity(CHIP_FILL),
                        theme.primary.opacity(CHIP_HOVER),
                    )
                    .border_color(theme.primary.opacity(CHIP_EDGE)),
                false => chip.tint(theme.muted_foreground),
            })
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

/// A row that is one button from edge to edge, ending in `trailing`. Its hover reaches a little
/// past the column on both sides, so the label still lines up with the rows around it.
fn whole(button: Button, trailing: &'static str, cx: &App) -> Button {
    button
        .ghost()
        .trailing(trailing)
        .h(cx.theme().metrics.list_row)
        .mx_neg_3()
        .px_3()
        .gap_3()
}
