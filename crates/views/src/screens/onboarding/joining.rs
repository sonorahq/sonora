//! The sign-in to the Sonora account on its page.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Div, Entity, Pixels, SharedString, Window, div};
use i18n::t;
use state::SigningIn;
use ui::{ActiveTheme as _, Avatar, Field, Form, Spinner};

use super::controls::{acts, button};
use super::words::Voice;
use super::{Flow, Joined};

/// Where the sign-in stands and the buttons that move it on, no wider than `width`.
#[derive(IntoElement)]
pub(super) struct Joining {
    flow: Entity<Flow>,
    width: Pixels,
}

impl Joining {
    pub(super) fn new(flow: Entity<Flow>, width: Pixels) -> Self {
        Self { flow, width }
    }

    /// The listener with their picture.
    fn member(name: SharedString, picture: Option<SharedString>, cx: &App) -> Div {
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(Avatar::person(name.clone(), picture).size(cx.theme().metrics.field))
            .child(t!("onboarding-account-in", name = name.to_string()))
    }

    /// What the sign-in under way waits for, and the way out of it.
    fn signing(&self, stage: SigningIn, cx: &App) -> Div {
        let label = match stage {
            SigningIn::Connecting => t!("settings-account-connecting"),
            SigningIn::Browser => t!("settings-account-waiting-browser"),
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                button("onboarding-account-stage", label, cx)
                    .secondary()
                    .leading(Spinner::new("onboarding-account-spinner"))
                    .disabled(true),
            )
            .child(
                button("onboarding-account-cancel", t!("common-cancel"), cx)
                    .ghost()
                    .on_click(acts(&self.flow, Flow::cancel_join)),
            )
    }

    /// The button that opens the browser, and the field for the listener's own server while it is
    /// asked for.
    fn invitation(&self, problem: Option<SharedString>, cx: &App) -> Div {
        let flow = self.flow.read(cx);
        let other = match flow.custom {
            true => t!("common-cancel"),
            false => t!("settings-account-custom"),
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .when(flow.custom, |this| {
                this.child(
                    Form::new("onboarding-account-server")
                        .w(self.width)
                        .on_submit(acts(&self.flow, Flow::join))
                        .on_dismiss(acts(&self.flow, Flow::toggle_server))
                        .field(Field::new(&flow.server, cx)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button(
                            "onboarding-account-browser",
                            t!("settings-account-browser"),
                            cx,
                        )
                        .primary()
                        .on_click(acts(&self.flow, Flow::join)),
                    )
                    .child(
                        button("onboarding-account-custom", other, cx)
                            .ghost()
                            .on_click(acts(&self.flow, Flow::toggle_server)),
                    ),
            )
            .when_some(problem, |this, problem| {
                this.child(
                    div()
                        .id("onboarding-account-problem")
                        .role(Role::Alert)
                        .aria_label(problem.clone())
                        .text_color(cx.theme().danger)
                        .child(problem),
                )
            })
    }
}

impl RenderOnce for Joining {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = Voice::Line.size(cx);
        match self.flow.read(cx).joined(cx) {
            Joined::In(name, picture) => Self::member(name, picture, cx),
            Joined::Signing(stage) => self.signing(stage, cx),
            Joined::Out(problem) => self.invitation(problem, cx),
        }
        .text_size(size)
    }
}
