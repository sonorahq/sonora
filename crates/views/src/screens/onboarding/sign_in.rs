//! The sign-in to a music service, apart from the page that lists the services.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, IntoElement, Pixels, Render, SharedString, Window, div, px,
};
use i18n::t;
use music::{AccountChoices, SignIn, SignInPrompt};
use state::{ProviderInfo, Session, SessionState, Sonora, Usage};
use ui::{ActiveTheme as _, Button, Input, Modal};

use crate::shared::device_code::device_code;
use crate::shared::popups::{AccountPicker, CookiePrompt, Credentials, CredentialsPrompt};
use crate::shared::sign_in::SignInChoice as _;

/// How wide a sign-in choice or code dialog stands, as on the settings page.
const DIALOG: Pixels = px(420.);
/// How many buttons tall the sign-in choice stands, however few it lists.
const CHOICES: f32 = 3.;

/// The sign-in to a music service: which services there are, starting and giving up a sign-in, and
/// the dialogs a sign-in puts up. It draws only those dialogs, while the page lists the services.
pub(super) struct ServiceSignIn {
    session: Entity<Session>,
    usage: Entity<Usage>,
    secret: Entity<Input>,
    credentials: Credentials,
    credentials_for: Option<&'static str>,
    manual_secret: Option<(&'static str, &'static str)>,
    /// The provider whose sign-in methods are up in a dialog, with its name.
    choosing: Option<(&'static str, &'static str)>,
    /// Whether a method picked in that dialog is running, so the dialog closes once it settles.
    choice_running: bool,
}

impl ServiceSignIn {
    pub(super) fn new(session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        let usage = Sonora::global(cx).usage.clone();
        cx.observe(&usage, |_, _, cx| cx.notify()).detach();
        Self {
            session,
            usage,
            secret: cx.new(|cx| Input::new("login-cookie-hint", cx)),
            credentials: Credentials::new(cx),
            credentials_for: None,
            manual_secret: None,
            choosing: None,
            choice_running: false,
        }
    }

    fn acted(&self, cx: &mut Context<Self>) {
        self.usage.update(cx, |usage, cx| usage.report(cx));
    }

    /// Whether the listener still has to be asked about the usage count, and their answer so far.
    pub(super) fn usage(&self, cx: &App) -> Option<bool> {
        let usage = self.usage.read(cx);
        usage.asking().then(|| usage.consented())
    }

    pub(super) fn consent(&mut self, given: bool, cx: &mut Context<Self>) {
        self.usage.update(cx, |usage, cx| usage.consent(given, cx));
    }

    /// Every service once, through the account that is signing in or failed to, else the first.
    pub(super) fn providers(&self, cx: &App) -> Vec<ProviderInfo> {
        let mut providers: Vec<ProviderInfo> = Vec::new();
        for info in self.session.read(cx).providers() {
            match providers.iter().position(|shown| shown.kind == info.kind) {
                Some(at) if info.pending || info.error.is_some() => providers[at] = info,
                Some(_) => {}
                None => providers.push(info),
            }
        }
        providers
    }

    /// Whether any sign-in is under way, which leaves only the one that is pending to be cancelled.
    pub(super) fn pending(&self, cx: &App) -> bool {
        self.session.read(cx).is_pending()
    }

    /// The address of a sign-in that waits in the browser, for a button that copies it.
    pub(super) fn url(&self, cx: &App) -> Option<String> {
        match self.session.read(cx).state() {
            SessionState::Authorizing(Some(SignInPrompt::Url(url))) => Some(url.clone()),
            _ => None,
        }
    }

    /// Gives up the sign-in under way.
    pub(super) fn abandon(&mut self, cx: &mut Context<Self>) {
        self.acted(cx);
        self.clear_secret(cx);
        self.clear_credentials(cx);
        self.session
            .update(cx, |session, cx| session.cancel_sign_in(cx));
    }

    fn open_credentials(&mut self, slug: &'static str, cx: &mut Context<Self>) {
        self.acted(cx);
        self.credentials_for = Some(slug);
        cx.notify();
    }

    fn clear_credentials(&mut self, cx: &mut Context<Self>) {
        self.credentials_for = None;
        self.credentials.clear(cx);
    }

    fn clear_secret(&mut self, cx: &mut Context<Self>) {
        self.manual_secret = None;
        self.secret.update(cx, |input, cx| input.set_text("", cx));
    }

    fn abandon_credentials(&mut self, cx: &mut Context<Self>) {
        self.acted(cx);
        self.clear_credentials(cx);
        cx.notify();
    }

    fn submit_credentials(&mut self, cx: &mut Context<Self>) {
        let Some(slug) = self.credentials_for else {
            return;
        };
        let Some(method) = self.credentials.filled(slug, false, cx) else {
            return;
        };
        self.clear_credentials(cx);
        self.start(slug, method, cx);
    }

    fn start(&mut self, slug: &'static str, method: SignIn, cx: &mut Context<Self>) {
        self.acted(cx);
        self.manual_secret = None;
        self.session
            .update(cx, |session, cx| session.sign_in(slug, method, cx));
    }

    fn start_manual(&mut self, slug: &'static str, provider: &'static str, cx: &mut Context<Self>) {
        self.acted(cx);
        self.manual_secret = Some((slug, provider));
        let hint = CookiePrompt::hint(slug);
        self.secret.update(cx, |input, cx| input.set_hint(hint, cx));
        self.session
            .update(cx, |session, cx| session.sign_in_with_cookies(slug, cx));
    }

    fn submit_secret(&mut self, cx: &mut Context<Self>) {
        let text = self.secret.read(cx).text().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.acted(cx);
        self.clear_secret(cx);
        self.session
            .update(cx, |session, cx| session.submit_input(text, cx));
    }

    /// Starts a sign-in the way the provider asks for it, as the settings page does. One method
    /// goes straight through, a server asks for its address and credentials, and anything with
    /// a choice to make puts the choice up in a dialog.
    pub(super) fn pick(&mut self, slug: &'static str, cx: &mut Context<Self>) {
        let Some(info) = self
            .session
            .read(cx)
            .providers()
            .find(|info| info.slug == slug)
        else {
            return;
        };
        let methods = SignIn::offered(&info.options, false);
        let buttons: usize = methods
            .iter()
            .map(|method| method.buttons(info.web_sign_in))
            .sum();
        match methods.as_slice() {
            [SignIn::Credentials { .. }] => self.open_credentials(slug, cx),
            [SignIn::Secret] if buttons == 1 => self.start_manual(slug, info.name, cx),
            [method] if buttons == 1 => self.start(slug, method.clone(), cx),
            [] => {}
            _ => {
                self.acted(cx);
                self.choosing = Some((slug, info.name));
                cx.notify();
            }
        }
    }

    fn close_choice(&mut self, cx: &mut Context<Self>) {
        self.choosing = None;
        self.choice_running = false;
        cx.notify();
    }

    /// Plays only the music folders, without any streaming account. With no folder chosen yet
    /// it asks for one first, and a cancelled picker leaves the screen as it was.
    pub(super) fn offline(&mut self, cx: &mut Context<Self>) {
        self.acted(cx);
        match self.session.read(cx).local_paths().is_empty() {
            true => crate::shared::local::choose_offline_folder(|_| {}, cx),
            false => self.session.update(cx, |session, cx| session.use_local(cx)),
        }
    }

    /// The choice of sign-in methods, for a provider that has more than one, the same dialog
    /// the settings page puts up.
    fn choice_prompt(
        &self,
        slug: &'static str,
        provider: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *cx.theme();
        let pending = self.session.read(cx).is_pending();
        let info = self
            .session
            .read(cx)
            .providers()
            .find(|info| info.slug == slug);
        let web_sign_in = info.as_ref().is_some_and(|info| info.web_sign_in);
        let buttons = SignIn::offered(&info.map(|info| info.options).unwrap_or_default(), false)
            .into_iter()
            .flat_map(|method| {
                self.method_buttons(slug, provider, method, web_sign_in, pending, cx)
            })
            .collect::<Vec<_>>();

        Modal::new(
            "login-sign-in-prompt",
            t!("login-choose-title", provider = provider),
        )
        .w(DIALOG)
        .close_button()
        .detail(t!("login-choose-detail", provider = provider))
        .child(
            div()
                .flex()
                .flex_col()
                .justify_center()
                .gap_3()
                .w_full()
                .min_h(theme.metrics.control * CHOICES)
                .children(
                    buttons
                        .into_iter()
                        .map(|button| div().w_full().child(button)),
                ),
        )
        .on_dismiss(cx.listener(|this, _, _, cx| {
            if this.choice_running {
                this.abandon(cx);
            }
            this.close_choice(cx);
        }))
    }

    /// The buttons that start one sign-in method. A cookie sign-in yields the browser window
    /// only where a backend can draw one, and always the manual paste beside it.
    fn method_buttons(
        &self,
        slug: &'static str,
        provider: &'static str,
        method: SignIn,
        web_sign_in: bool,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut buttons = Vec::new();
        if matches!(method, SignIn::Anonymous) {
            buttons.push(
                Button::new(SharedString::from(format!("sign-in-{slug}-guest")))
                    .label(t!("login-guest-use"))
                    .icon("icons/hat-glasses.svg")
                    .secondary()
                    .disabled(pending)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choice_running = true;
                        this.start(slug, SignIn::Anonymous, cx);
                    }))
                    .into_any_element(),
            );
            return buttons;
        }
        let manual = matches!(method, SignIn::Secret);
        if !manual || web_sign_in {
            let id = match &method {
                SignIn::Secret => format!("sign-in-{slug}-cookies"),
                SignIn::Credentials { .. } => format!("sign-in-{slug}-server"),
                _ => format!("sign-in-{slug}"),
            };
            buttons.push(
                Button::new(SharedString::from(id))
                    .label(t!("login-sign-in", provider = provider))
                    .primary()
                    .disabled(pending)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choice_running = true;
                        match &method {
                            SignIn::Credentials { .. } => this.open_credentials(slug, cx),
                            method => this.start(slug, method.clone(), cx),
                        }
                    }))
                    .into_any_element(),
            );
        }
        if manual {
            buttons.push(
                Button::new(SharedString::from(format!("sign-in-{slug}-cookies-manual")))
                    .label(t!("login-connect-cookies"))
                    .secondary()
                    .disabled(pending)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choice_running = true;
                        this.start_manual(slug, provider, cx);
                    }))
                    .into_any_element(),
            );
        }
        buttons
    }

    /// The code a device sign-in is waiting on. Closing the dialog cancels the sign-in.
    fn code_prompt(&self, code: String, url: String, cx: &mut Context<Self>) -> impl IntoElement {
        Modal::new("login-code-prompt", t!("login-device-code", url = &url))
            .w(DIALOG)
            .close_button()
            .detail(t!("login-authorizing"))
            .child(device_code(code, cx))
            .action(
                Button::new("login-cancel-code")
                    .ghost()
                    .label(t!("common-cancel"))
                    .on_click(cx.listener(|this, _, _, cx| this.abandon(cx))),
            )
            .on_dismiss(cx.listener(|this, _, _, cx| this.abandon(cx)))
    }

    fn account_modal(&self, accounts: AccountChoices, cx: &mut Context<Self>) -> impl IntoElement {
        AccountPicker::new(accounts)
            .on_pick(cx.listener(|this, id: &SharedString, _, cx| {
                this.acted(cx);
                let id = id.to_string();
                this.session
                    .update(cx, |session, cx| session.submit_input(id, cx));
            }))
            .on_cancel(cx.listener(|this, _, _, cx| this.abandon(cx)))
    }

    fn credentials_prompt(&self, cx: &mut Context<Self>) -> impl IntoElement {
        CredentialsPrompt::new(&self.credentials)
            .provider(self.credentials_for.unwrap_or("subsonic"))
            .on_submit(cx.listener(|this, _, _, cx| this.submit_credentials(cx)))
            .on_cancel(cx.listener(|this, _, _, cx| this.abandon_credentials(cx)))
    }

    fn secret_prompt(
        &self,
        slug: &'static str,
        provider: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        CookiePrompt::new(slug, provider, self.secret.clone())
            .on_submit(cx.listener(|this, _, _, cx| this.submit_secret(cx)))
            .on_cancel(cx.listener(|this, _, _, cx| this.abandon(cx)))
    }
}

impl Render for ServiceSignIn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = self.session.read(cx).is_pending();
        let prompt = match self.session.read(cx).state() {
            SessionState::Authorizing(prompt) => prompt.clone(),
            _ => None,
        };
        let manual_secret = self
            .manual_secret
            .filter(|_| matches!(&prompt, Some(SignInPrompt::Secret)));
        if self.choice_running && !pending {
            self.choosing = None;
            self.choice_running = false;
        }
        let (mut accounts, mut code) = (None, None);
        match prompt {
            Some(SignInPrompt::Accounts(choices)) => accounts = Some(choices),
            Some(SignInPrompt::Code { code: digits, url }) => code = Some((digits, url)),
            _ => {}
        }
        // only one dialog is ever up: a prompt the sign-in raised hides the choice behind it
        let taken = accounts.is_some()
            || code.is_some()
            || manual_secret.is_some()
            || self.credentials_for.is_some();
        let choosing = self.choosing.filter(|_| !taken);
        div()
            .when_some(manual_secret, |this, (slug, provider)| {
                this.child(self.secret_prompt(slug, provider, cx).into_any_element())
            })
            .when(self.credentials_for.is_some(), |this| {
                this.child(self.credentials_prompt(cx).into_any_element())
            })
            .when_some(accounts, |this, accounts| {
                this.child(self.account_modal(accounts, cx).into_any_element())
            })
            .when_some(code, |this, (code, url)| {
                this.child(self.code_prompt(code, url, cx).into_any_element())
            })
            .when_some(choosing, |this, (slug, provider)| {
                this.child(self.choice_prompt(slug, provider, cx).into_any_element())
            })
    }
}
