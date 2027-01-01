use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Pixels, SharedString, Task, div, px};
use i18n::t;
use jiff::Timestamp;
use ui::{ActiveTheme as _, Emphasis, Emphasized as _, Motion, Motioned as _, Smooth as _, Text};

/// How far a new digit drops in from above as the countdown ticks.
const TICK_DROP: Pixels = px(8.);
/// The narrowest a unit of the pill gets, so the row keeps still as digits change.
const UNIT_WIDTH: Pixels = px(64.);
/// The thin rule between two units of the pill.
const DIVIDER: Pixels = px(1.);

/// The time left before a release, split into the units the countdown shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Left {
    pub(crate) days: i64,
    pub(crate) hours: i64,
    pub(crate) minutes: i64,
    pub(crate) seconds: i64,
}

impl Left {
    fn new(left: i64) -> Self {
        Self {
            days: left / 86_400,
            hours: left / 3_600 % 24,
            minutes: left / 60 % 60,
            seconds: left % 60,
        }
    }

    /// The whole countdown as one sentence, for screen readers and plain text.
    pub(crate) fn label(self) -> SharedString {
        t!(
            "release-countdown-left",
            days = self.days,
            hours = self.hours,
            minutes = self.minutes,
            seconds = self.seconds,
        )
    }
}

/// Gives the visible page the time left before `release_at` and a redraw at the next second
/// boundary. `None` once the release instant has passed.
pub(crate) fn left<T: 'static>(
    release_at: Option<i64>,
    tick: &mut Option<Task<()>>,
    cx: &Context<T>,
) -> Option<Left> {
    let Some((now, left)) = release_at.and_then(|target| {
        let now = Timestamp::now();
        let left = target.saturating_sub(now.as_second());
        (left > 0).then_some((now, left))
    }) else {
        *tick = None;
        return None;
    };

    if tick.as_ref().is_none_or(Task::is_ready) {
        let wait = Duration::from_secs(1) - Duration::from_nanos(now.subsec_nanosecond() as u64);
        *tick = Some(cx.spawn(async move |entity, cx| {
            cx.background_executor().timer(wait).await;
            entity.update(cx, |_, cx| cx.notify()).ok();
        }));
    }

    Some(Left::new(left))
}

/// Gives the visible page a localized countdown sentence. See [`left`].
pub(crate) fn label<T: 'static>(
    release_at: Option<i64>,
    tick: &mut Option<Task<()>>,
    cx: &Context<T>,
) -> Option<SharedString> {
    left(release_at, tick, cx).map(Left::label)
}

/// The countdown as a pill of days, hours, minutes and seconds, each digit dropping in as it
/// changes. Screen readers hear the whole sentence once, not the units.
pub(crate) fn pill(id: &'static str, left: Left, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let animates = ui::motion::animates(cx);
    let units = [
        (
            "days",
            left.days,
            t!("release-countdown-days", count = left.days),
        ),
        (
            "hours",
            left.hours,
            t!("release-countdown-hours", count = left.hours),
        ),
        (
            "minutes",
            left.minutes,
            t!("release-countdown-minutes", count = left.minutes),
        ),
        (
            "seconds",
            left.seconds,
            t!("release-countdown-seconds", count = left.seconds),
        ),
    ];
    let last = units.len() - 1;

    div()
        .id(id)
        .role(Role::Label)
        .aria_value(left.label())
        .flex()
        .items_center()
        .w_auto()
        .flex_none()
        .py_2()
        .px_2()
        .smooth(theme.radius * 2.)
        .bg(theme.secondary)
        .children(
            units
                .into_iter()
                .enumerate()
                .map(|(index, (unit, value, name))| {
                    let digits = div()
                        .relative()
                        .child(SharedString::from(value.to_string()));
                    let digits = match animates {
                        true => digits
                            .motion((unit, value as usize), Motion::Quick, |element, delta| {
                                element
                                    .top(TICK_DROP * (delta - 1.))
                                    .opacity(delta.clamp(0., 1.))
                            })
                            .into_any_element(),
                        false => digits.into_any_element(),
                    };

                    div()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .min_w(UNIT_WIDTH)
                                .px_3()
                                .gap_0p5()
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .text_size(theme.text(Text::Large))
                                        .emphasis(Emphasis::Figures)
                                        .font_features(ui::tabular())
                                        .text_color(theme.foreground)
                                        .child(digits),
                                )
                                .child(
                                    div()
                                        .text_size(theme.text(Text::Tiny))
                                        .text_color(theme.muted_foreground)
                                        .child(name),
                                ),
                        )
                        .when(index < last, |this| {
                            this.child(div().w(DIVIDER).h_6().bg(theme.border))
                        })
                }),
        )
        .into_any_element()
}
