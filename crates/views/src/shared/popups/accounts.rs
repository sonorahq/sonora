use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, SharedString, Window, div, px};
use i18n::t;
use music::{AccountChoice, AccountChoices, AccountKind};
use ui::{
    ActiveTheme as _, Avatar, Button, Emphasis, Emphasized as _, Glowing as _, Modal, Smooth as _,
    Text,
};

const AVATAR: gpui::Pixels = px(32.);

type Pick = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;
type Cancel = Rc<dyn Fn(&(), &mut Window, &mut App)>;

/// The modal a sign-in shows when it can go on as more than one account or profile. A pick
/// hands the chosen id to `on_pick`.
#[derive(IntoElement)]
pub(crate) struct AccountPicker {
    kind: AccountKind,
    accounts: Vec<AccountChoice>,
    pick: Option<Pick>,
    cancel: Option<Cancel>,
}

impl AccountPicker {
    pub(crate) fn new(choices: AccountChoices) -> Self {
        Self {
            kind: choices.kind,
            accounts: choices.accounts,
            pick: None,
            cancel: None,
        }
    }

    pub(crate) fn on_pick(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.pick = Some(Rc::new(handler));
        self
    }

    pub(crate) fn on_cancel(
        mut self,
        handler: impl Fn(&(), &mut Window, &mut App) + 'static,
    ) -> Self {
        self.cancel = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for AccountPicker {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            kind,
            accounts,
            pick,
            cancel,
        } = self;
        let (title, detail) = match kind {
            AccountKind::Session => (t!("login-account-title"), t!("login-account-detail")),
            AccountKind::Profile => (t!("login-profile-title"), t!("login-profile-detail")),
            AccountKind::Server => (
                t!("login-server-pick-title"),
                t!("login-server-pick-detail"),
            ),
            AccountKind::Library => (t!("login-library-title"), t!("login-library-detail")),
        };
        let theme = *cx.theme();
        let dismissed = cancel.clone();

        Modal::new("account-picker", title)
            .w(px(440.))
            .detail(detail)
            .child(div().flex().flex_col().gap_2().children({
                let total = accounts.len();
                accounts
                    .into_iter()
                    .enumerate()
                    .map(move |(place, account)| {
                        let pick = pick.clone();
                        let id = SharedString::from(account.id);
                        div()
                            .id(SharedString::from(format!("account-{id}")))
                            .role(Role::Button)
                            .aria_label(SharedString::from(account.name.clone()))
                            .when_some(account.detail.clone(), |this, detail| {
                                this.aria_description(SharedString::from(detail))
                            })
                            .aria_position_in_set(place + 1)
                            .aria_size_of_set(total)
                            .flex()
                            .items_center()
                            .gap_3()
                            .w_full()
                            .p_2()
                            .smooth(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .cursor_pointer()
                            .focusable()
                            .tab_index(0)
                            .focus_visible(|style| style.border_color(theme.primary))
                            .child(
                                Avatar::person(account.name.clone(), None::<SharedString>)
                                    .size(AVATAR),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .emphasis(Emphasis::Name)
                                            .child(ui::ClippedText::new("name", account.name)),
                                    )
                                    .when_some(account.detail, |this, detail| {
                                        this.child(
                                            div()
                                                .min_w_0()
                                                .text_size(theme.text(Text::Small))
                                                .text_color(theme.muted_foreground)
                                                .child(ui::ClippedText::new("detail", detail)),
                                        )
                                    }),
                            )
                            .on_click(move |_, window, cx| {
                                if let Some(pick) = &pick {
                                    pick(&id, window, cx);
                                }
                            })
                            .glowed(theme.secondary_hover)
                    })
            }))
            .action(
                Button::new("cancel-account")
                    .ghost()
                    .label(t!("common-cancel"))
                    .on_click(move |_, window, cx| {
                        if let Some(cancel) = &cancel {
                            cancel(&(), window, cx);
                        }
                    }),
            )
            .on_dismiss(move |_, window, cx| {
                if let Some(dismissed) = &dismissed {
                    dismissed(&(), window, cx);
                }
            })
    }
}
