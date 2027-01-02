use account::Member;
use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Focusable as _, Hsla, Pixels, SharedString, Window, div,
    linear_color_stop, linear_gradient, px, relative, svg,
};
use i18n::t;
use router::SettingsPage;
use state::{AccountSync, Showing, SigningIn, Sonora};
use ui::{
    ActiveTheme as _, Artwork, Avatar, Button, Emphasis, Emphasized as _, Field,
    FocusAfterFrame as _, Form, LEADING, Label, Picker, Room, Smooth as _, Spinner, Text,
};

use super::{Group, Layout, SettingsView, Slot};
use crate::shared::marks::ProviderMark;

/// The mark that stands for the account.
const MARK: &str = "icons/sonora.svg";

/// The least height of the invitation, and the covers that stand in it.
const PANEL: Pixels = px(208.);
const TILE: Pixels = px(84.);
const TILE_GAP: Pixels = px(10.);
/// How far each column of covers reaches above the panel, and how far the last one stands from its edge.
const RISE: [Pixels; 3] = [px(-56.), px(-20.), px(-72.)];
const INSET: Pixels = px(24.);
/// The Sonora mark and the services joined to it.
const BADGE: Pixels = px(56.);
const NODE: Pixels = px(40.);
const NODE_MARK: Pixels = px(20.);
/// The line between them.
const LINK: Pixels = px(20.);
const LINK_WIDTH: Pixels = px(1.);
/// The widest the invitation's words run when they are centred.
const PITCH: Pixels = px(460.);
/// The most services shown around the Sonora mark.
const SERVICES: usize = 4;
/// The listener's picture.
const FACE: Pixels = px(48.);

impl SettingsView {
    /// The listener's Sonora account, which stands apart from the streaming services since it is not
    /// an account with any of them.
    pub(super) fn sonora_account_group(&self) -> Group {
        Group::new("settings-account").cards(Slot::SonoraAccount)
    }

    /// The account's name and how its history stands, which the card shows and a search reads.
    pub(super) fn sonora_account_meta(&self, cx: &App) -> (SharedString, SharedString) {
        let account = Sonora::global(cx).account.read(cx);
        match account.member() {
            None => (t!("settings-account-pitch"), t!("settings-account-browser")),
            Some(member) => (
                member.name.clone().into(),
                match account.synced() {
                    AccountSync::Syncing => t!("settings-account-syncing"),
                    AccountSync::Synced => t!("settings-account-synced"),
                    AccountSync::Waiting => t!("settings-account-waiting"),
                },
            ),
        }
    }

    /// Who is signed in, or an invitation that is large enough to be noticed. The covers in it are the listener's own
    /// albums, and without any picture at all it shows the services the account joins.
    pub(super) fn sonora_account_section(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(member) = Sonora::global(cx).account.read(cx).member() {
            return self.account_member(member, cx);
        }
        self.gallery.update(cx, |gallery, cx| gallery.want(cx));
        match self.gallery.read(cx).showing().clone() {
            Showing::Nothing => self.account_services(cx),
            Showing::Looking => self.account_covers(&[], window, cx),
            Showing::Covers(covers) => self.account_covers(&covers, window, cx),
        }
    }

    /// Whether the section is a filled panel, which needs no line under it.
    pub(super) fn sonora_account_filled(&self, cx: &App) -> bool {
        Sonora::global(cx).account.read(cx).member().is_none()
    }

    /// Opens the browser to sign in on the server that is typed, or on the official one while the field is hidden.
    fn sign_in_account(&mut self, cx: &mut Context<Self>) {
        let server = self
            .account_custom
            .then(|| self.account_server.read(cx).text().to_string());
        Sonora::global(cx)
            .account
            .clone()
            .update(cx, |account, cx| account.sign_in(server.as_deref(), cx));
    }

    /// Shows or hides the field for the listener's own server.
    fn show_account_server(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.account_custom = shown;
        if shown {
            let field = self.account_server.read(cx).focus_handle(cx);
            field.focus_after_frame(window, cx);
        }
        Sonora::global(cx)
            .account
            .clone()
            .update(cx, |account, cx| account.cancel(cx));
        cx.notify();
    }

    /// Gives up the sign-in under way, or puts the field for the listener's own server away. Returns false when
    /// there was neither on show.
    pub(super) fn dismiss_account(&mut self, cx: &mut Context<Self>) -> bool {
        let account = Sonora::global(cx).account.clone();
        let signing = account.read(cx).signing().is_some();
        if self.page != SettingsPage::Providers || !(signing || self.account_custom) {
            return false;
        }
        if !signing {
            self.account_custom = false;
        }
        account.update(cx, |account, cx| account.cancel(cx));
        cx.notify();
        true
    }

    /// The buttons of the sign-in. Every stage of it is as tall as the field for a server, so nothing moves when one takes
    /// the place of another.
    fn account_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let height = theme.metrics.field;
        let signing = Sonora::global(cx).account.read(cx).signing();
        let row = div().flex().flex_wrap().items_center().gap_2();
        if let Some(stage) = signing {
            return row
                .child(
                    Button::new("sonora-account-browser")
                        .secondary()
                        .h(height)
                        .leading(Spinner::new("sonora-account-spinner"))
                        .label(match stage {
                            SigningIn::Connecting => t!("settings-account-connecting"),
                            SigningIn::Browser => t!("settings-account-waiting-browser"),
                        })
                        .disabled(true),
                )
                .child(
                    Button::new("sonora-account-cancel")
                        .ghost()
                        .h(height)
                        .label(t!("common-cancel"))
                        .on_click(|_, _, cx| {
                            Sonora::global(cx)
                                .account
                                .clone()
                                .update(cx, |account, cx| account.cancel(cx));
                        }),
                )
                .into_any_element();
        }
        if self.account_custom {
            let go = Button::new("sonora-account-server-go")
                .flex_none()
                .primary()
                .h(height)
                .label(t!("settings-account-continue"))
                .on_click(cx.listener(|this, _, _, cx| this.sign_in_account(cx)));
            return row
                .child(
                    Form::new("sonora-account-server")
                        .w(Picker::WIDE)
                        .on_submit(cx.listener(|this, _, _, cx| this.sign_in_account(cx)))
                        .on_dismiss(cx.listener(|this, _, window, cx| {
                            this.show_account_server(false, window, cx);
                        }))
                        .field(Field::new(&self.account_server, cx).end(go)),
                )
                .child(
                    Button::new("sonora-account-cancel")
                        .ghost()
                        .h(height)
                        .label(t!("common-cancel"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_account_server(false, window, cx);
                        })),
                )
                .into_any_element();
        }
        row.child(
            Button::new("sonora-account-browser")
                .primary()
                .h(height)
                .label(t!("settings-account-browser"))
                .on_click(cx.listener(|this, _, _, cx| this.sign_in_account(cx))),
        )
        .child(
            Button::new("sonora-account-custom")
                .ghost()
                .h(height)
                .tint(theme.muted_foreground)
                .label(t!("settings-account-custom"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_account_server(true, window, cx);
                })),
        )
        .into_any_element()
    }

    /// `content` over a line for what went wrong with the last sign-in. The line keeps its place while it is empty, with
    /// as much room above, so an error moves nothing and the content stays in the middle.
    fn over_problem(&self, content: impl IntoElement, cx: &App) -> gpui::Div {
        let theme = *cx.theme();
        let line = theme.text(Text::Label) * LEADING;
        let problem = Sonora::global(cx).account.read(cx).problem();
        div()
            .flex()
            .flex_col()
            .justify_center()
            .gap_2()
            .child(div().flex_none().h(line))
            .child(content)
            .child(
                div()
                    .flex_none()
                    .min_h(line)
                    .when_some(problem, |this, problem| {
                        let problem = i18n::lookup(problem, None);
                        this.child(
                            div()
                                .id("sonora-account-problem")
                                .role(Role::Alert)
                                .aria_label(problem.clone())
                                .text_size(theme.text(Text::Label))
                                .line_height(relative(LEADING))
                                .text_color(theme.danger)
                                .child(problem),
                        )
                    }),
            )
    }

    fn account_pitch(&self, size: Text, cx: &App) -> gpui::Div {
        let theme = *cx.theme();
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .min_w_0()
            .child(
                Label::new(t!("settings-account"))
                    .eyebrow()
                    .heading("sonora-account-heading", 2),
            )
            .child(
                div()
                    .text_size(theme.text(size))
                    .line_height(relative(LEADING))
                    .emphasis(Emphasis::Title)
                    .child(t!("settings-account-pitch")),
            )
    }

    fn account_fill(cx: &App) -> Hsla {
        let theme = cx.theme();
        theme.background.blend(theme.secondary)
    }

    /// The invitation beside columns of covers that fade into the panel. A narrow page leaves the covers out.
    fn account_covers(
        &self,
        covers: &[SharedString],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let fill = Self::account_fill(cx);
        let roomy = Layout::of(window, cx).room().fits(Room::Roomy);
        let columns = RISE.into_iter().enumerate().map(|(column, rise)| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(TILE_GAP)
                .mt(rise)
                .children(
                    covers
                        .iter()
                        .skip(column)
                        .step_by(RISE.len())
                        .map(|cover| Artwork::new(Some(cover.clone())).size(TILE)),
                )
        });
        let veil = |angle: f32, from: f32, to: f32| {
            linear_gradient(
                angle,
                linear_color_stop(fill, from),
                linear_color_stop(fill.opacity(0.), to),
            )
        };
        // the panel grows with its words, and the covers stay in the middle of it
        let strip = || {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(INSET)
                .flex()
                .items_center()
                .child(
                    div()
                        .relative()
                        .h(PANEL)
                        .overflow_hidden()
                        .flex()
                        .items_start()
                        .gap(TILE_GAP)
                        .children(columns)
                        .child(div().absolute().inset_0().bg(veil(90., 0., 0.75)))
                        .child(div().absolute().inset_0().bg(veil(180., 0., 0.3)))
                        .child(div().absolute().inset_0().bg(veil(0., 0., 0.3))),
                )
        };
        div()
            .relative()
            .overflow_hidden()
            .smooth(theme.radius)
            .bg(fill)
            .when(roomy, |panel| panel.child(strip()))
            .child(
                self.over_problem(
                    div()
                        .flex()
                        .flex_col()
                        .gap_5()
                        .child(self.account_pitch(Text::Large, cx))
                        .child(self.account_actions(cx)),
                    cx,
                )
                .relative()
                .min_h(PANEL)
                .when(roomy, |words| words.w(relative(0.62)))
                .p_6(),
            )
            .into_any_element()
    }

    fn account_badge(&self, size: Pixels, cx: &App) -> gpui::Div {
        let theme = *cx.theme();
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size)
            .smooth(size * 0.26)
            .bg(theme.primary)
            .child(
                svg()
                    .path(icons::path(MARK))
                    .size(size * 0.54)
                    .text_color(theme.primary_foreground),
            )
    }

    /// The invitation under the listener's services, joined by the Sonora mark.
    fn account_services(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let fill = Self::account_fill(cx);
        let mut slugs = self.stored_services(cx);
        slugs.truncate(SERVICES);
        let line = || div().w(LINK).h(LINK_WIDTH).flex_none().bg(theme.border);
        let node = |slug: &'static str| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(NODE)
                .rounded_full()
                .bg(theme.control)
                .child(
                    svg()
                        .path(icons::path(ProviderMark::of(slug).logo()))
                        .size(NODE_MARK)
                        .text_color(theme.foreground),
                )
        };
        let half = slugs.len() / 2;
        let mut chain = Vec::new();
        for slug in &slugs[..half] {
            chain.push(node(slug).into_any_element());
            chain.push(line().into_any_element());
        }
        chain.push(self.account_badge(BADGE, cx).into_any_element());
        for slug in &slugs[half..] {
            chain.push(line().into_any_element());
            chain.push(node(slug).into_any_element());
        }
        self.over_problem(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_5()
                .child(div().flex().items_center().children(chain))
                .child(
                    self.account_pitch(Text::Large, cx)
                        .items_center()
                        .text_center()
                        .max_w(PITCH),
                )
                .child(self.account_actions(cx)),
            cx,
        )
        .items_center()
        .p_6()
        .smooth(theme.radius)
        .bg(fill)
        .into_any_element()
    }

    /// The listener with their picture, how the history stands and the way to their page.
    fn account_member(&self, member: &Member, cx: &App) -> AnyElement {
        let theme = *cx.theme();
        let (name, status) = self.sonora_account_meta(cx);
        let page = member.page();
        div()
            .flex()
            .items_center()
            .gap_4()
            .pb_4()
            .child(Avatar::person(name.clone(), member.picture()).size(FACE))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(theme.text(Text::Heading))
                            .line_height(relative(LEADING))
                            .emphasis(Emphasis::Title)
                            .child(name),
                    )
                    .child(
                        Label::new(status)
                            .text_color(theme.muted_foreground)
                            .status("sonora-account-sync"),
                    ),
            )
            .child(
                Button::new("sonora-account-profile")
                    .secondary()
                    .label(t!("settings-account-profile"))
                    .on_click(move |_, _, cx| cx.open_url(&page)),
            )
            .child(
                Button::new("sonora-account-leave")
                    .ghost()
                    .icon("icons/log-out.svg")
                    .tooltip("settings-account-leave")
                    .tint(theme.muted_foreground)
                    .on_click(|_, _, cx| {
                        Sonora::global(cx)
                            .account
                            .clone()
                            .update(cx, |account, cx| account.leave(cx));
                    }),
            )
            .into_any_element()
    }
}
