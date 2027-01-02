//! What the first page of the setup is made of: the music services, and what a sign-in has to say.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Entity, SharedString, Window, div, px, svg};
use i18n::t;
use state::ProviderInfo;
use ui::{ActiveTheme as _, Button, Checkbox, Emphasized as _, Room, Smooth as _, Spinner};

use super::controls::button;
use super::frame::Frame;
use super::words::Voice;
use super::{ServiceSignIn, Step};
use crate::shared::copy_text;
use crate::shared::marks::ProviderMark;
use crate::shared::trouble::trouble;

/// The largest [`ProviderMark::evened`], so that every logo fits one box.
const LARGEST: f32 = 1.3;
/// The corners of the light under the pointer, in the corners the theme gives a button.
const CORNER: f32 = 2.;

/// The services in columns as wide as the plateau's words. Every logo stands in one box, whose left
/// edge is the edge of the words, and the light under the pointer reaches past it.
#[derive(IntoElement)]
pub(super) struct Services {
    service: Entity<ServiceSignIn>,
    frame: Frame,
}

impl Services {
    pub(super) fn new(service: Entity<ServiceSignIn>, frame: Frame) -> Self {
        Self { service, frame }
    }

    /// The button of one service. Pressed again while its sign-in runs, it gives that up.
    fn entry(&self, info: ProviderInfo, pending: bool, cx: &App) -> Button {
        let theme = cx.theme();
        let (tall, side) = match self.frame.grand {
            true => (px(76.), px(38.)),
            false => (px(56.), px(32.)),
        };
        let mark = ProviderMark::of(info.slug);
        let resting = pending && !info.pending;
        let logo = match info.pending {
            true => Spinner::new("onboarding-pending").into_any_element(),
            false => svg()
                .path(icons::path(mark.logo()))
                .size(side * (mark.evened() / LARGEST))
                .text_color(match resting {
                    true => theme.muted_foreground,
                    false => theme.foreground,
                })
                .into_any_element(),
        };
        let service = self.service.clone();
        Button::new(SharedString::from(format!(
            "onboarding-service-{}",
            info.slug
        )))
        .ghost()
        .row()
        .flex_1()
        .min_w_0()
        .h(tall)
        .px(theme.metrics.pad * 2.)
        .justify_start()
        .smooth(theme.radius * CORNER)
        .leading(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(side)
                .child(logo),
        )
        .label(info.name)
        .when_some(mark.hint(), |button, hint| button.tooltip(hint))
        .text_size(Voice::Line.size(cx))
        .gap_4()
        .disabled(resting)
        .on_click(move |_, _, cx| {
            service.update(cx, |service, cx| match info.pending {
                true => service.abandon(cx),
                false => service.pick(info.slug, cx),
            });
        })
    }
}

impl RenderOnce for Services {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let reach = cx.theme().metrics.pad * 2.;
        let service = self.service.read(cx);
        let (providers, pending) = (service.providers(cx), service.pending(cx));
        let count = providers.len();
        let columns = match Room::of(self.frame.inner(Step::Service)).fits(Room::Snug) {
            true => 3,
            false => 2,
        };
        let mut entries: Vec<Button> = providers
            .into_iter()
            .enumerate()
            .map(|(index, info)| {
                self.entry(info, pending, cx)
                    .aria_position_in_set(index + 1)
                    .aria_size_of_set(count)
            })
            .collect();
        let mut rows = Vec::new();
        while !entries.is_empty() {
            let row: Vec<Button> = entries.drain(..columns.min(entries.len())).collect();
            // an unfinished row keeps the columns of the full ones
            let short = columns - row.len();
            rows.push(
                div()
                    .flex()
                    .w_full()
                    .gap_1()
                    .children(row)
                    .children((0..short).map(|_| div().flex_1())),
            );
        }
        // the rows stand so tall that their own room is part of the space under the heading
        div()
            .id("onboarding-services")
            .role(Role::List)
            .aria_label(Step::Service.title())
            .mt(-reach)
            .mx(-reach)
            .flex()
            .flex_col()
            .gap_1()
            .children(rows)
    }
}

/// What went wrong with a sign-in, the address one waits for in the browser, and the question about
/// the usage count, which stand over the buttons of the first page.
#[derive(IntoElement)]
pub(super) struct SignInNotes(pub(super) Entity<ServiceSignIn>);

impl RenderOnce for SignInNotes {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let service = self.0.read(cx);
        let failure = service
            .providers(cx)
            .into_iter()
            .find_map(|info| info.error);
        let (url, consent) = (service.url(cx), service.usage(cx));
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_5()
            .when_some(failure, |this, failure| {
                this.child(trouble(failure, false, cx))
            })
            .when_some(url, |this, url| {
                this.child(
                    button("onboarding-copy-url", t!("menu-copy-link"), cx)
                        .secondary()
                        .icon("icons/link.svg")
                        .on_click(move |_, _, cx| {
                            copy_text(url.clone(), "toast-link-copied", cx);
                        }),
                )
            })
            .when_some(consent, |this, given| {
                this.child(
                    Checkbox::new("onboarding-usage", given)
                        .label(t!("login-usage-consent"))
                        .text_size(Voice::Note.size(cx))
                        .emphasis(Voice::Note.emphasis())
                        .on_click(move |_, _, cx| {
                            self.0.update(cx, |service, cx| service.consent(!given, cx));
                        }),
                )
            })
    }
}
