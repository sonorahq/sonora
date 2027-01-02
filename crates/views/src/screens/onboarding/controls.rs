//! The buttons at the foot of every page.

use gpui::prelude::*;
use gpui::{App, Context, Entity, SharedString, Window, div};
use i18n::t;
use ui::Button;

use super::words::Voice;
use super::{Flow, Step};

/// The buttons of one page. The way on always starts on the left edge of the words, then come the
/// way back and the way past. It is the main button once the page is done. The first page and the one
/// of the player bar cannot be left before that.
#[derive(IntoElement)]
pub(super) struct Controls {
    flow: Entity<Flow>,
    set: Set,
}

/// Which buttons a page has and how they look.
#[derive(Clone, Copy, PartialEq)]
struct Set {
    /// The Fluent key of the way on, `None` when signing in is the only one.
    onward: Option<&'static str>,
    ready: bool,
    first: bool,
    /// Whether the way on stays shut until the page is done.
    held: bool,
    /// Whether the rest of the guide can be skipped.
    skips: bool,
}

impl Set {
    fn of(flow: &Flow, step: Step, cx: &App) -> Self {
        let (ready, first) = (flow.ready(step, cx), step == Step::Service);
        Self {
            onward: match step {
                Step::Service if flow.brief => None,
                Step::Account if !ready => Some("onboarding-skip"),
                Step::More => Some("onboarding-finish"),
                _ => Some("onboarding-next"),
            },
            ready,
            first,
            held: !ready && matches!(step, Step::Service | Step::Bar),
            skips: matches!(step, Step::Panels | Step::Sessions),
        }
    }
}

impl Controls {
    pub(super) fn new(flow: Entity<Flow>, step: Step, cx: &App) -> Self {
        let set = Set::of(flow.read(cx), step, cx);
        Self { flow, set }
    }

    /// Whether two pages have the same buttons, so they can stay as the page changes.
    pub(super) fn alike(flow: &Flow, one: Step, other: Step, cx: &App) -> bool {
        Set::of(flow, one, cx) == Set::of(flow, other, cx)
    }
}

impl RenderOnce for Controls {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Set {
            onward,
            ready,
            first,
            held,
            skips,
        } = self.set;
        let service = self.flow.read(cx).service.clone();
        let pending = service.read(cx).pending(cx);
        div()
            .flex()
            .items_center()
            .gap_2()
            .when_some(onward, |this, label| {
                this.child(
                    button("onboarding-next", i18n::translate(label), cx)
                        .map(|button| match ready {
                            true => button.primary(),
                            false => button.secondary(),
                        })
                        .disabled(held)
                        .on_click(acts(&self.flow, Flow::next)),
                )
            })
            .child(match first {
                true => button("onboarding-offline", t!("login-offline-use"), cx)
                    .secondary()
                    .disabled(pending || ready)
                    .on_click(acts(&service, super::ServiceSignIn::offline)),
                false => button("onboarding-back", t!("onboarding-back"), cx)
                    .secondary()
                    .on_click(acts(&self.flow, Flow::back)),
            })
            .when(skips, |this| {
                this.child(
                    button("onboarding-skip", t!("onboarding-skip-guide"), cx)
                        .ghost()
                        .on_click(acts(&self.flow, Flow::finish)),
                )
            })
    }
}

/// A button of the setup, whose label is as large as its text.
pub(super) fn button(id: &'static str, label: SharedString, cx: &App) -> Button {
    Button::new(id)
        .large()
        .text_size(Voice::Line.size(cx))
        .label(label)
}

/// A handler that runs `act` on `entity`, whatever the event says.
pub(super) fn acts<T: 'static, E>(
    entity: &Entity<T>,
    act: fn(&mut T, &mut Context<T>),
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let entity = entity.clone();
    move |_, _, cx| entity.update(cx, act)
}
