use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, Window, div};
use i18n::t;
use state::{GeniusState, Network};
use ui::{Button, Field, Form, Input, Label, Modal};

use crate::shared::copy_text;

use super::{Row, SettingsView};

/// These inputs live only as long as the dialog, including the masked client secret.
pub(super) struct Prompt {
    client: Entity<Input>,
    secret: Entity<Input>,
}

impl SettingsView {
    pub(super) fn genius_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let detail = t!("settings-genius-detail");
        let (status, action) = match self.genius.read(cx).state() {
            GeniusState::Connected(name) => (
                t!("settings-genius-connected", name = name),
                Button::new("genius-disconnect").label(t!("settings-scrobble-disconnect")),
            ),
            GeniusState::Connecting => (
                t!("settings-scrobble-waiting"),
                Button::new("genius-cancel").label(t!("common-cancel")),
            ),
            state => {
                let status = match state {
                    GeniusState::Failed(key) => i18n::lookup(key, None),
                    _ => detail,
                };
                let button = Button::new("genius-connect")
                    .small()
                    .outline()
                    .label(t!("settings-scrobble-connect"))
                    .name(t!("settings-genius-connect"))
                    .disabled(Network::offline(cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.genius_prompt = Some(Prompt {
                            client: cx.new(|cx| Input::new("settings-genius-client", cx)),
                            secret: cx.new(|cx| Input::new("settings-genius-secret", cx).masked()),
                        });
                        cx.notify();
                    }));
                return Row::new(t!("settings-genius"), button)
                    .status(status)
                    .into_any_element();
            }
        };
        let button = action
            .small()
            .outline()
            .on_click(cx.listener(|this, _, _, cx| {
                this.genius.update(cx, |genius, cx| genius.disconnect(cx));
            }));
        Row::new(t!("settings-genius"), button)
            .status(status)
            .detail(detail)
            .into_any_element()
    }

    pub(super) fn genius_modal(&self, prompt: &Prompt, cx: &mut Context<Self>) -> impl IntoElement {
        let redirect = self.genius.read(cx).redirect_uri();
        let title = t!("settings-genius-connect");
        Modal::new("settings-genius", title.clone())
            .detail(t!("settings-genius-setup"))
            .child(
                Form::new("genius-form")
                    .name(title)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(Label::new(redirect).spoken("genius-redirect"))
                            .child(
                                Button::new("genius-copy")
                                    .ghost()
                                    .small()
                                    .icon("icons/copy.svg")
                                    .tooltip("settings-genius-copy")
                                    .on_click(move |_, _, cx| {
                                        copy_text(redirect, "toast-link-copied", cx)
                                    }),
                            )
                            .child(
                                Button::new("genius-create")
                                    .outline()
                                    .small()
                                    .label(t!("settings-genius-create"))
                                    .on_click(|_, _, cx| {
                                        cx.open_url("https://genius.com/api-clients")
                                    }),
                            ),
                    )
                    .field(Field::new(&prompt.client, cx))
                    .field(Field::new(&prompt.secret, cx))
                    .on_submit(cx.listener(|this, _, window, cx| this.link_genius(window, cx)))
                    .on_dismiss(cx.listener(|this, _, _, cx| this.close_genius(cx))),
            )
            .action(
                Button::new("genius-dismiss")
                    .ghost()
                    .label(t!("common-cancel"))
                    .on_click(cx.listener(|this, _, _, cx| this.close_genius(cx))),
            )
            .action(
                Button::new("genius-submit")
                    .primary()
                    .label(t!("settings-scrobble-connect"))
                    .on_click(cx.listener(|this, _, window, cx| this.link_genius(window, cx))),
            )
            .on_dismiss(cx.listener(|this, _, _, cx| this.close_genius(cx)))
    }

    fn link_genius(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = &self.genius_prompt else {
            return;
        };
        for field in [&prompt.client, &prompt.secret] {
            if field.read(cx).text().trim().is_empty() {
                field.update(cx, |field, cx| field.focus(window, cx));
                return;
            }
        }
        let client = prompt.client.read(cx).text().to_owned();
        let secret = prompt.secret.read(cx).text().to_owned();
        self.close_genius(cx);
        self.genius
            .update(cx, |genius, cx| genius.connect(client, secret, cx));
    }

    pub(super) fn close_genius(&mut self, cx: &mut Context<Self>) {
        self.genius_prompt = None;
        cx.notify();
    }
}
