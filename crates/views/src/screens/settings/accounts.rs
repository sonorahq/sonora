use std::path::PathBuf;
use std::time::Duration;

use gpui::accesskit::{Role, Toggled};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, FontWeight, Global, Hsla, Pixels,
    SharedString, WeakEntity, Window, div, px, relative, svg,
};
use i18n::t;
use music::{AccountChoices, ScanDepth, SignIn, SignInPrompt};
use router::{Destination, SettingsPage, navigate};
use state::{Failure, Outcome, Scan, SessionState, Sonora, Source, Toast, Toasts};
use ui::{
    ActiveTheme as _, Avatar, Button, Checkbox, ClippedText, HoverFade, Initials, LEADING, Label,
    MenuItem, Modal, Picker, Radio, Room, Skeleton, Text, Theme, mix,
};

use super::rows::DashedOutline;
use super::{Group, SettingsView, Slot};
use crate::shared::device_code::device_code;
use crate::shared::local;
use crate::shared::marks::ProviderMark;
use crate::shared::popups::{AccountPicker, CookiePrompt, CredentialsPrompt};
use crate::shared::row_button::RowButton as _;
use crate::shared::sign_in::SignInChoice as _;
use crate::shared::text;

/// The icon beside a provider's sign-in error.
const ERROR_ICON: Pixels = px(14.);
/// How large a provider's mark draws on its card, and how long it takes to turn to its brand
/// colour under the pointer.
const MARK: Pixels = px(24.);
const MARK_FADE: Duration = Duration::from_millis(160);
/// How many list rows tall a provider's card stands, before an error adds to it.
const CARD_HEIGHT: f32 = 1.25;
/// How strongly the theme's primary colour takes the border of the provider in use.
const ACTIVE_EDGE: f32 = 0.55;
/// How faint the mark of a provider with no account stands on its card.
const FAINT_MARK: f32 = 0.45;
/// How large a service's mark draws in the row that opens the streaming services page, and
/// how faint it stands there while it has no account.
const STRIP_MARK: Pixels = px(16.);
const UNUSED_MARK: f32 = 0.3;
/// How many buttons tall the sign-in choice stands, however few it lists.
const CHOICES: f32 = 3.;
/// What the offline card answers to, where a provider card answers to its slug.
const OFFLINE: &str = "offline";

/// What a row does when it is clicked.
pub(super) type Press = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// One provider's card. A provider that keeps an account per server still draws one card, which
/// stands for the account in use, or else the first one kept, or else the empty slot.
pub(super) struct Account {
    slug: &'static str,
    name: &'static str,
    /// What tells the card's account apart from the provider's others, for a provider that keeps
    /// one account per server.
    label: Option<SharedString>,
    /// Every kept account of the provider, which the card's switch menu lists once there are two.
    kept: Vec<Kept>,
    /// The empty slot the card's plus button signs another server in to, for a provider that
    /// keeps an account per server and already has one.
    spare: Option<&'static str>,
    /// The accounts or channels the stored sign-in can act as, which the card's switch menu
    /// lists once there are two.
    identities: Vec<music::Identity>,
    /// The stored sign-in the card's pencil button edits, for a server of the user's own.
    connection: Option<Box<music::Connection>>,
    options: Vec<SignIn>,
    web_sign_in: bool,
    stored: bool,
    /// Whether what is stored is the provider's guest session rather than an account.
    guest: bool,
    active: bool,
    cancel: bool,
    error: Option<Failure>,
}

/// One card of the streaming services page, in the order `Session::sources` lists them.
pub(super) enum Card {
    Account(Box<Account>),
    /// The offline card, with whether it is in use or the one just picked while it loads.
    Offline {
        active: bool,
    },
}

/// The settings view, for the account menu to add a server through from outside the page.
struct Installed(WeakEntity<SettingsView>);

impl Global for Installed {}

/// One kept account of a provider, as the card's switch menu lists it.
pub(super) struct Kept {
    slug: &'static str,
    label: SharedString,
    active: bool,
}

impl SettingsView {
    pub(super) fn accounts_groups(&self) -> Vec<Group> {
        vec![Group::new("settings-group-library").rows([
            Slot::AccountsLink,
            Slot::LocalFolder,
            Slot::RadioLink,
        ])]
    }

    /// The streaming services page: a card per provider and guest mode, then the library
    /// picker once an account that can be limited to a library is stored, since without one
    /// there is no server to list libraries from.
    pub(super) fn accounts_page_groups(&self, cx: &App) -> Vec<Group> {
        let scoped = self.session.read(cx).offers_libraries();
        vec![
            Group::untitled()
                .cards(Slot::Accounts)
                .rows(scoped.then_some(Slot::SubsonicLibrary)),
        ]
    }

    /// The row that opens the streaming services page. It ends in the mark of every service:
    /// the one in use in its brand colour, the others with an account in the foreground, and
    /// the rest faint. Screen readers hear the service in use, or guest mode when that is what
    /// plays, as the row's description.
    pub(super) fn accounts_link_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let cards = self.account_cards(cx);
        let faint = theme.muted_foreground.opacity(UNUSED_MARK);
        let current = cards.iter().find_map(|card| match card {
            Card::Offline { active: true } => Some(t!("login-offline-title")),
            Card::Account(account) if account.active => Some(match account.guest {
                true => t!("login-guest-title"),
                false => SharedString::from(account.name),
            }),
            _ => None,
        });
        let marks = cards
            .iter()
            .map(|card| match card {
                Card::Account(account) => {
                    let color = match (account.active, account.stored) {
                        (true, _) => ProviderMark::of(account.slug).brand(cx),
                        (false, true) => theme.foreground,
                        (false, false) => faint,
                    };
                    (ProviderMark::of(account.slug).logo(), color)
                }
                Card::Offline { active } => {
                    let color = match active {
                        true => theme.foreground,
                        false => faint,
                    };
                    (crate::shared::blend::LOCAL_MARK, color)
                }
            })
            .map(|(logo, color)| {
                svg()
                    .path(icons::path(logo))
                    .size(STRIP_MARK)
                    .flex_none()
                    .text_color(color)
            })
            .collect::<Vec<_>>();

        Button::new("accounts")
            .label(t!("settings-accounts"))
            .drill(cx)
            .aside(div().flex().items_center().gap_2().children(marks))
            .when_some(current, |row, current| row.aria_description(current))
            .on_click(|_, _, cx| navigate(Destination::Settings(SettingsPage::Accounts), cx))
            .into_any_element()
    }

    pub(super) fn music_folders_groups(&self) -> Vec<Group> {
        vec![Group::untitled().rows([Slot::Folders])]
    }

    pub(super) fn profile(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let muted = theme.muted_foreground;
        // The service the account belongs to, named next to the region so the card says which
        // provider it is rather than a bare country code.
        let provider = self
            .session
            .read(cx)
            .providers()
            .find(|info| info.active)
            .map(|info| info.name.to_string());

        let offline = self.session.read(cx).local_only();

        // The source in use is left out of the card list, so the controls its card would have
        // carried stand in for it here: the account picker, a guest sign-in, the cancel of a
        // running sign-in and the sign-out, with a plan refusal and a sign-in failure below.
        let active = self
            .account_cards(cx)
            .into_iter()
            .find_map(|card| match card {
                Card::Account(account) if account.active => Some(*account),
                _ => None,
            });
        let pending = self.session.read(cx).is_pending();
        let unplayable = active
            .as_ref()
            .is_some_and(|_| self.playback.read(cx).plan_refused());
        let status = match (unplayable, active.as_ref()) {
            (true, _) => Some((true, t!("settings-provider-plan-refused"))),
            (false, Some(account)) if account.guest => Some((false, t!("login-guest-title"))),
            _ => None,
        };
        let error = active.as_ref().and_then(|account| account.error.clone());
        let tools = self.profile_tools(active, offline, pending, cx);

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(match self.session.read(cx).state() {
                        SessionState::SignedIn(profile) => match &profile.avatar {
                            Some(avatar) => Avatar::new(Some(avatar.clone()))
                                .size(px(64.))
                                .into_any_element(),
                            None => Initials::new(profile.display_name.clone(), px(64.))
                                .when(offline, |this| this.icon(crate::shared::blend::LOCAL_MARK))
                                .into_any_element(),
                        },
                        _ => Skeleton::new().size(px(64.)).circle().into_any_element(),
                    })
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .flex_col()
                            .gap_1()
                            .child(match self.session.read(cx).state() {
                                SessionState::SignedIn(profile) => {
                                    Label::new(profile.display_name.clone())
                                        .spoken("settings-profile-name")
                                        .text_size(theme.text(Text::Large))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .into_any_element()
                                }
                                _ => Skeleton::new().w(px(140.)).h(px(14.)).into_any_element(),
                            })
                            .min_w_0()
                            .child(match self.session.read(cx).state() {
                                SessionState::SignedIn(profile) => {
                                    let account = match &provider {
                                        Some(provider) => t!(
                                            "settings-profile-account",
                                            provider = provider,
                                            account = &profile.id
                                        ),
                                        // an offline run names the folders it plays rather than an id
                                        None if self.session.read(cx).local_only() => {
                                            SharedString::from(
                                                self.session.read(cx).local_paths().join(", "),
                                            )
                                        }
                                        None => SharedString::from(profile.id.clone()),
                                    };
                                    div()
                                        .id("settings-profile-account")
                                        .role(Role::Label)
                                        .aria_value(account.clone())
                                        .child(ClippedText::new("account", account))
                                        .min_w_0()
                                        .truncate()
                                        .text_color(muted)
                                        .text_size(theme.text(Text::Small))
                                        .into_any_element()
                                }
                                _ => Skeleton::new().w(px(90.)).h(px(10.)).into_any_element(),
                            }),
                    )
                    .children(tools),
            )
            .when_some(status, |this, (alert, text)| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(theme.text(Text::Small))
                        .text_color(match alert {
                            true => theme.status_error,
                            false => muted,
                        })
                        .child(ClippedText::new("profile-status", text)),
                )
            })
            .when_some(error, |this, error| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            svg()
                                .path(icons::path("icons/circle-alert.svg"))
                                .size(ERROR_ICON)
                                .flex_none()
                                .text_color(theme.danger),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(theme.text(Text::Small))
                                .text_color(muted)
                                .child(ClippedText::new(
                                    "profile-error",
                                    crate::shared::trouble::short(&error),
                                )),
                        ),
                )
            })
    }

    /// The controls of the profile for the source in use, which the card list leaves out, so the
    /// profile is not a dead end: the cancel of a running sign-in, the picker of the provider's
    /// kept accounts or channels, a sign-in for a guest session, and the sign-out. An offline
    /// run has no provider account, so it offers only the way out; nothing in use offers none.
    fn profile_tools(
        &self,
        active: Option<Account>,
        offline: bool,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(account) = active else {
            // an offline run has no provider account of its own, but still leaves through here
            return offline.then(|| {
                self.sign_out_button("profile", self.session.read(cx).local_slug(), pending, cx)
            });
        };
        let Account {
            slug,
            name,
            kept,
            spare,
            identities,
            options,
            web_sign_in,
            guest,
            cancel,
            ..
        } = account;
        let mut tools = Vec::new();
        if cancel {
            tools.push(self.cancel_button(slug, cx));
        } else if !pending {
            if spare.is_some() || identities.len() > 1 {
                let kept = match spare {
                    Some(_) => kept,
                    None => Vec::new(),
                };
                let identities = if identities.len() > 1 {
                    identities
                } else {
                    Vec::new()
                };
                tools.push(self.accounts_picker(slug, kept, identities, spare, pending, cx));
            }
            if guest {
                tools.push(
                    Button::new(SharedString::from(format!("sign-in-{slug}-profile")))
                        .label(t!("login-sign-in", provider = name))
                        .small()
                        .outline()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.chosen = None;
                            this.start_sign_in(slug, name, &options, web_sign_in, guest, cx);
                        }))
                        .into_any_element(),
                );
            }
            tools.push(self.sign_out_button("profile", slug, pending, cx));
        }
        match tools.is_empty() {
            true => None,
            false => Some(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .children(tools)
                    .into_any_element(),
            ),
        }
    }

    /// The row that opens the music folders page, saying how many folders it watches.
    pub(super) fn local_folder_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let paths = self.session.read(cx).local_paths().len();
        let value = match paths {
            0 => t!("settings-local-folder-empty"),
            count => t!("settings-local-folder-count", count = count),
        };

        Button::new("music-folders")
            .label(t!("settings-music-folders"))
            .detail(value)
            .drill(cx)
            .on_click(|_, _, cx| navigate(Destination::Settings(SettingsPage::MusicFolders), cx))
            .into_any_element()
    }

    /// The row that opens the Subsonic library picker, saying which library the account reads.
    /// The stored choice names itself without asking the server, so the row is never blank
    /// waiting on a network answer.
    pub(super) fn subsonic_library_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let value: SharedString = match self.selected_libraries.as_slice() {
            [] => t!("settings-subsonic-library-all"),
            [library] => library_name(library),
            several => t!("settings-subsonic-library-several", count = several.len()),
        };

        Button::new("subsonic-library")
            .label(t!("settings-subsonic-library"))
            .detail(value)
            .drill(cx)
            .on_click(cx.listener(|this, _, _, cx| this.open_library_picker(cx)))
            .into_any_element()
    }

    /// Opens the library picker and has the session read the server's libraries. The cursor
    /// starts on the first choice already in effect: All libraries when the account is unscoped.
    fn open_library_picker(&mut self, cx: &mut Context<Self>) {
        self.library_picker = true;
        self.library_cursor = None;
        self.selected_libraries = self.session.read(cx).chosen_libraries();
        self.library_draft = self.selected_libraries.clone();
        self.library_account = self.session.read(cx).library_slug();
        self.session
            .update(cx, |session, cx| session.load_libraries(cx));
        cx.notify()
    }

    pub(super) fn close_library_picker(&mut self, cx: &mut Context<Self>) {
        self.library_picker = false;
        self.session
            .update(cx, |session, cx| session.forget_libraries(cx));
        cx.notify();
    }

    /// Keeps the libraries the account reads, the whole server when `choice` is empty. The
    /// session rebuilds itself around it when that account is the one in use, and a failure to
    /// keep it posts a toast.
    fn keep_libraries(&mut self, choice: Vec<music::Library>, cx: &mut Context<Self>) {
        if self.selected_libraries == choice {
            self.close_library_picker(cx);
            return;
        }
        let kept = self.session.update(cx, |session, cx| {
            session.choose_libraries(choice.clone(), cx)
        });
        if let Err(error) = kept {
            log::warn!("settings: cannot keep the library choice: {error:#}");
            Toasts::post(
                Toast::new(Outcome::Failed, "toast-subsonic-library-failed"),
                cx,
            );
            return;
        }
        self.selected_libraries = choice;
        self.close_library_picker(cx);
    }

    /// Answers a pick of one row. On a server that reads several libraries at once it ticks or
    /// unticks the row, All libraries clearing the rest, and Save keeps the result. Any other
    /// server keeps the row's choice at once.
    fn pick_library(&mut self, choice: Option<music::Library>, cx: &mut Context<Self>) {
        if !self.reads_several(cx) {
            self.keep_libraries(choice.into_iter().collect(), cx);
            return;
        }
        let Some(library) = choice else {
            self.library_draft.clear();
            cx.notify();
            return;
        };
        match self
            .library_draft
            .iter()
            .position(|ticked| ticked.id == library.id)
        {
            Some(at) => {
                self.library_draft.remove(at);
            }
            None => {
                self.library_draft.push(library);
                self.library_draft.sort_by_key(|ticked| ticked.id);
            }
        }
        cx.notify();
    }

    /// Keeps what is ticked in the open picker, the keyboard's Save. Called for the page's
    /// Submit action, which only an open picker of a server that reads several libraries binds.
    pub(super) fn library_save(&mut self, cx: &mut Context<Self>) {
        if !self.library_picker || !self.reads_several(cx) {
            cx.propagate();
            return;
        }
        let choice = self.library_draft.clone();
        self.keep_libraries(choice, cx);
    }

    /// Whether the server the picker lists reads several libraries at once.
    pub(super) fn reads_several(&self, cx: &App) -> bool {
        matches!(self.session.read(cx).libraries(), Some(Ok(libraries)) if libraries.several)
    }

    /// The picker's rows for the libraries the session holds, with the row the keyboard cursor
    /// is on. `None` while the libraries are still being read or could not be.
    fn library_choices(&self, cx: &App) -> Option<(Vec<LibraryRow>, usize)> {
        let Some(Ok(libraries)) = self.session.read(cx).libraries() else {
            return None;
        };
        let ticked = match libraries.several {
            true => &self.library_draft,
            false => &self.selected_libraries,
        };
        let rows = library_rows(&libraries.all, ticked);
        let cursor = self
            .library_cursor
            .unwrap_or_else(|| rows.iter().position(|row| row.selected).unwrap_or(0))
            // unticking a library the server no longer lists takes its row away
            .min(rows.len().saturating_sub(1));
        Some((rows, cursor))
    }

    /// One library choice in the picker, at `place`, its index and the length of the list. It is
    /// a checkbox on a server that reads several libraries at once (`several`) and a radio
    /// button elsewhere. The row reports the choice itself, so its mark stays silent, and it
    /// places itself in the set so the whole list reads in order.
    fn library_option(
        &self,
        row: LibraryRow,
        (position, count): (usize, usize),
        cursor: bool,
        several: bool,
        pick: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        let theme = *cx.theme();
        let id = match &row.choice {
            Some(library) => format!("library-{}", library.id),
            None => "library-all".to_owned(),
        };
        let (name, detail, selected) = (row.name, row.detail, row.selected);
        div()
            .id(id)
            .role(match several {
                true => Role::CheckBox,
                false => Role::RadioButton,
            })
            .aria_label(name.clone())
            .aria_toggled(Toggled::from(selected))
            .aria_position_in_set(position + 1)
            .aria_size_of_set(count)
            .flex()
            .items_center()
            .gap_3()
            .w_full()
            .min_h(theme.metrics.control)
            .px_2()
            .rounded(theme.radius)
            .cursor_pointer()
            .when(cursor, |this| this.bg(theme.secondary_hover))
            .hover(|this| this.bg(theme.secondary_hover))
            .on_click(pick)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .line_height(relative(LEADING))
                            .text_size(theme.text(Text::Body))
                            .child(ClippedText::new("name", name)),
                    )
                    .children(detail.map(|detail| {
                        div()
                            .truncate()
                            .line_height(relative(LEADING))
                            .text_size(theme.text(Text::Small))
                            .text_color(theme.muted_foreground)
                            .child(ClippedText::new("detail", detail))
                    })),
            )
            .child(match several {
                true => Checkbox::new("library-mark", selected)
                    .silent()
                    .into_any_element(),
                false => Radio::new("library-mark", selected)
                    .silent()
                    .into_any_element(),
            })
            .into_any_element()
    }

    /// Moves the picker's cursor one row. Called for the page's SelectNext and SelectPrevious
    /// actions; other pages and a closed picker see the keys as they always did.
    pub(super) fn library_walk(&mut self, step: isize, cx: &mut Context<Self>) {
        if !self.library_picker {
            cx.propagate();
            return;
        }
        let Some((rows, cursor)) = self.library_choices(cx) else {
            return;
        };
        if rows.is_empty() {
            return;
        }
        let place = (cursor as isize + step).rem_euclid(rows.len() as isize) as usize;
        self.library_cursor = Some(place);
        self.library_scroll.scroll_to_item(place);
        cx.notify();
    }

    /// Chooses the row under the cursor, the keyboard's click. Called for the page's Activate
    /// action; anything but the open picker sees the key as it always did.
    pub(super) fn library_activate(&mut self, cx: &mut Context<Self>) {
        if !self.library_picker {
            cx.propagate();
            return;
        }
        let Some((rows, cursor)) = self.library_choices(cx) else {
            return;
        };
        let Some(row) = rows.get(cursor) else {
            return;
        };
        self.pick_library(row.choice.clone(), cx);
    }

    /// The library picker: every library the server lists, plus the account's stored choice
    /// when the server no longer lists it, so a vanished library is reported by name and
    /// changed deliberately rather than silently widened back to everything. A server that
    /// reads several libraries at once ticks them and keeps them on Save.
    pub(super) fn library_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let several = self.reads_several(cx);
        let failure = match self.session.read(cx).libraries() {
            Some(Err(reason)) => Some(reason.clone()),
            _ => None,
        };
        let body = match (self.library_choices(cx), failure) {
            (None, None) => div()
                .flex()
                .flex_col()
                .gap_2()
                .w_full()
                .min_h(theme.metrics.control * 2.)
                .children((0..2).map(|index| {
                    div()
                        .id(("library-loading", index as usize))
                        .child(
                            Skeleton::new()
                                .w_full()
                                .h(theme.metrics.control)
                                .rounded(theme.radius),
                        )
                        .into_any_element()
                }))
                .into_any_element(),
            (None, Some(reason)) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap_3()
                .w_full()
                .min_h(theme.metrics.control * 2.)
                .child(
                    Label::new(reason)
                        .spoken("library-error")
                        .w_full()
                        .text_color(theme.muted_foreground)
                        .text_size(theme.text(Text::Small)),
                )
                .child(
                    Button::new("library-retry")
                        .label(t!("trouble-retry"))
                        .small()
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| this.open_library_picker(cx))),
                )
                .into_any_element(),
            (Some((options, under)), _) => {
                let count = options.len();
                let rows = options.into_iter().enumerate().map(|(position, row)| {
                    let choice = row.choice.clone();
                    let cursor = under == position;
                    self.library_option(
                        row,
                        (position, count),
                        cursor,
                        several,
                        cx.listener(move |this, _, _, cx| this.pick_library(choice.clone(), cx)),
                        cx,
                    )
                });
                div()
                    .id("library-options")
                    .role(match several {
                        true => Role::Group,
                        false => Role::RadioGroup,
                    })
                    .aria_label(t!("settings-subsonic-library"))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .w_full()
                    .max_h(theme.metrics.control * 6.)
                    .overflow_y_scroll()
                    .track_scroll(&self.library_scroll)
                    .children(rows)
                    .into_any_element()
            }
        };

        let modal = Modal::new("settings-subsonic-library", t!("settings-subsonic-library"))
            .w(px(420.))
            .close_button()
            .child(body);
        match several {
            true => modal.action(
                Button::new("library-save")
                    .primary()
                    .label(t!("common-save"))
                    .disabled(self.library_draft == self.selected_libraries)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let choice = this.library_draft.clone();
                        this.keep_libraries(choice, cx);
                    })),
            ),
            false => modal,
        }
        .on_dismiss(cx.listener(|this, _, _, cx| this.close_library_picker(cx)))
    }

    /// The music folders page's list: one row per watched folder with its remove button, then
    /// the row that adds a folder or scans them again, with how the last scan went.
    pub(super) fn folders(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let paths = self.session.read(cx).local_paths();

        let add = local::choose_button("add-local-folder")
            .label(t!("settings-add-folder"))
            .icon("icons/folder-plus.svg")
            .small()
            .primary();

        let scan = Scan::global(cx).read(cx);
        let scanning = scan.progress();
        // Until the walk is over there is no total to be a fraction of, and on a network share
        // that is the longest part, so it says so rather than showing nothing.
        let note = match (scanning, scan.done()) {
            (Some(progress), _) => Some(match progress.percent() {
                Some(percent) => t!("unit-percent", value = percent),
                None => t!("settings-scan-walking"),
            }),
            (None, Some(took)) => Some(t!("settings-scan-done", seconds = text::lapsed(took))),
            (None, None) => None,
        };

        let rescan = (!paths.is_empty()).then(|| {
            [
                Button::new("update-local-metadata")
                    .label(t!("settings-update-metadata"))
                    .icon("icons/file-music.svg")
                    .tooltip("settings-update-metadata-tooltip")
                    .small()
                    .outline()
                    .disabled(scanning.is_some())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.rescan_local_folder(ScanDepth::Changed, cx)
                    })),
                Button::new("rescan-local-folder")
                    .label(t!("settings-rescan"))
                    .icon("icons/refresh-cw.svg")
                    .tooltip("settings-rescan-tooltip")
                    .small()
                    .outline()
                    .disabled(scanning.is_some())
                    .on_click(
                        cx.listener(|this, _, _, cx| this.rescan_local_folder(ScanDepth::Full, cx)),
                    ),
            ]
        });

        let count = paths.len();
        let items = paths
            .into_iter()
            .enumerate()
            .map(|(index, path)| Self::local_folder_item((index, count), path, cx))
            .collect::<Vec<_>>();
        let list = (!items.is_empty()).then(|| {
            div()
                .id("local-folders")
                .role(Role::List)
                .aria_label(t!("settings-music-folders"))
                .flex()
                .flex_col()
                .children(items)
        });
        let empty = list.is_none().then(|| {
            Label::new(t!("settings-local-folder-none"))
                .spoken("local-folders-empty")
                .flex()
                .items_center()
                .h(theme.metrics.list_row)
                .text_color(theme.muted_foreground)
        });

        div()
            .flex()
            .flex_col()
            .children(list)
            .children(empty)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .min_h(theme.metrics.list_row)
                    .child(add)
                    .children(rescan.into_iter().flatten())
                    .child(div().flex_1())
                    .children(note.map(|note| {
                        Label::new(note)
                            .spoken("local-folders-scan")
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .text_size(theme.text(Text::Label))
                    })),
            )
            .into_any_element()
    }

    /// One watched folder, placed by its index and the list's length: its path with a button that
    /// opens it in the file manager, and the button that stops watching it.
    fn local_folder_item(
        (index, count): (usize, usize),
        path: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();

        div()
            .id(SharedString::from(format!("local-folder-item-{path}")))
            .role(Role::ListItem)
            .aria_label(path.clone())
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .h(theme.metrics.list_row)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(ClippedText::new("path", path.clone())),
                    )
                    .child(
                        Button::new(SharedString::from(format!("open-local-folder-{path}")))
                            .ghost()
                            .icon("icons/folder-open.svg")
                            .size_8()
                            .px_0()
                            .flex_none()
                            .tooltip("settings-open-folder")
                            .tint(theme.muted_foreground)
                            .on_click({
                                let path = path.clone();
                                move |_, _, _| {
                                    if let Err(error) = open::that_detached(&path) {
                                        log::warn!("settings: cannot open {path}: {error}");
                                    }
                                }
                            }),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("remove-local-folder-{path}")))
                    .ghost()
                    .icon("icons/trash-2.svg")
                    .size_8()
                    .px_0()
                    .tooltip("settings-remove-folder")
                    .tint(theme.muted_foreground)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.remove_local_folder(path.clone(), cx)
                    })),
            )
            .into_any_element()
    }

    /// Scans the music folders again at `depth`, a scan the user asked for and whose time the
    /// page reports.
    pub(super) fn rescan_local_folder(&mut self, depth: ScanDepth, cx: &mut Context<Self>) {
        Scan::global(cx).update(cx, |scan, _| scan.asked());
        Sonora::global(cx)
            .library
            .clone()
            .update(cx, |library, cx| library.rescan_local(depth, cx));
    }

    pub(super) fn remove_local_folder(&mut self, path: String, cx: &mut Context<Self>) {
        Sonora::global(cx)
            .library
            .clone()
            .update(cx, |library, cx| {
                library.remove_local_folder(PathBuf::from(path), cx)
            });
    }

    /// The cards as plain data, shared by the row, its height and its search entry, so the three
    /// never disagree about what is shown. The accounts of one provider share a card.
    pub(super) fn account_cards(&self, cx: &App) -> Vec<Card> {
        let session = self.session.read(cx);
        let signed_out = matches!(session.state(), SessionState::SignedOut);
        let offline = session.local_only();
        let waiting = match session.state() {
            SessionState::Authorizing(prompt) => {
                !matches!(prompt, Some(SignInPrompt::Accounts(..)))
            }
            _ => false,
        };
        let loading = session.is_pending();
        let chosen = self.chosen.filter(|_| loading);
        // a session on its way up reports no account yet, so while it loads the card it belongs
        // to keeps the radio rather than leaving the list blank
        let active = |info: &state::ProviderInfo| match chosen {
            Some(picked) => picked == info.slug,
            None if loading => info.active,
            None => info.active && !signed_out && !offline,
        };
        let mut groups: Vec<Vec<state::ProviderInfo>> = Vec::new();
        let mut local = None;
        for source in session.sources() {
            match source {
                Source::Account(info) => {
                    match groups.iter_mut().find(|group| group[0].kind == info.kind) {
                        Some(group) => group.push(info),
                        None => groups.push(vec![info]),
                    }
                }
                Source::Offline { active, .. } => {
                    local = Some(Card::Offline {
                        active: match chosen {
                            Some(picked) => picked == OFFLINE,
                            None => active,
                        },
                    });
                }
            }
        }
        groups
            .into_iter()
            .filter_map(|group| {
                let kept: Vec<Kept> = group
                    .iter()
                    .filter(|info| info.stored && !info.guest)
                    .map(|info| Kept {
                        slug: info.slug,
                        label: crate::shared::account_label(info)
                            .unwrap_or_else(|| SharedString::from(info.name)),
                        active: active(info),
                    })
                    .collect();
                let spare = group.iter().find(|info| info.spare).map(|info| info.slug);
                let cancel = waiting && group.iter().any(|info| info.pending);
                let error = group.iter().find_map(|info| info.error.clone());
                let shown = group
                    .iter()
                    .position(&active)
                    .or_else(|| group.iter().position(|info| info.stored))
                    .unwrap_or(0);
                let info = group.into_iter().nth(shown)?;
                Some(Card::Account(Box::new(Account {
                    slug: info.slug,
                    name: info.name,
                    label: crate::shared::account_label(&info),
                    kept,
                    spare,
                    active: active(&info),
                    identities: info.identities,
                    connection: info.connection,
                    options: info.options,
                    web_sign_in: info.web_sign_in,
                    stored: info.stored,
                    guest: info.guest,
                    cancel,
                    error,
                })))
            })
            .chain(local)
            .collect()
    }

    /// The words the accounts row answers a search with: every provider name, offline and
    /// guest mode.
    pub(super) fn account_words(&self, cx: &App) -> String {
        let mut names: Vec<String> = self
            .account_cards(cx)
            .iter()
            .map(|card| match card {
                Card::Account(account) => account.name.to_string(),
                Card::Offline { .. } => t!("login-offline-title").to_string(),
            })
            .collect();
        names.push(t!("login-guest-title").to_string());
        names.join(" ")
    }

    /// One card per provider, then the offline card, two to a line, or one where the page is
    /// tight. The source in use is left out of the list, since it stands on the profile above
    /// the cards as the account it is signed in to.
    pub(super) fn accounts_cards(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let pending = self.session.read(cx).is_pending();
        let cards = self
            .account_cards(cx)
            .into_iter()
            .filter(|card| match card {
                Card::Account(account) => !account.active,
                Card::Offline { active } => !active,
            })
            .collect::<Vec<_>>();
        let count = cards.len();
        let cards: Vec<AnyElement> = cards
            .into_iter()
            .enumerate()
            .map(|(place, card)| match card {
                Card::Account(account) => self.account_card(*account, pending, (place, count), cx),
                Card::Offline { active } => self.offline_card(active, pending, (place, count), cx),
            })
            .collect();
        let columns = match super::Layout::of(window, cx).room() {
            Room::Tight => 1,
            _ => 2,
        };

        div()
            .grid()
            .grid_cols(columns)
            .gap_2()
            .children(cards)
            .into_any_element()
    }

    /// A provider's card at `place`, its index and the length of the list. Clicking a provider
    /// that is signed in but not in use switches to it, clicking one signed out starts its
    /// sign-in, and one being signed in offers to stop. A provider that keeps an account per
    /// server adds a plus button for another server and, once it has two, a menu to switch
    /// between them. A sign-in that reaches several accounts or channels gets the same menu.
    pub(super) fn account_card(
        &self,
        account: Account,
        pending: bool,
        place: (usize, usize),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Account {
            slug,
            name,
            label,
            kept,
            spare,
            identities,
            connection,
            options,
            web_sign_in,
            stored,
            guest,
            active,
            cancel,
            error,
        } = account;
        let kind = music::credentials::kind(slug);
        let several = kept.len() > 1;
        // the account in use whose plan streams nothing says so in red
        let unplayable = active && self.playback.read(cx).plan_refused();
        let status = match (active, stored, guest) {
            (_, true, true) => Some(t!("login-guest-title")),
            (true, ..) if unplayable => Some(t!("settings-provider-plan-refused")),
            (true, ..) => Some(t!("settings-provider-current")),
            (false, true, false) => Some(t!("settings-provider-signed-in")),
            (false, false, _) => None,
        };
        // the card of a provider with several accounts or channels says which of them it
        // stands for
        let channels = identities.len() > 1;
        let identity = identities
            .iter()
            .find(|identity| identity.active)
            .map(|identity| SharedString::from(identity.account.name.clone()));
        let label = match channels {
            true => identity,
            false => label.filter(|_| several),
        };
        let status = match (status, label) {
            (Some(status), Some(label)) => Some(t!(
                "settings-provider-status-account",
                status = &status,
                account = &label
            )),
            (status, _) => status,
        };
        let offer = match (cancel, stored) {
            (true, _) => Offer::Cancel(self.cancel_button(slug, cx)),
            (false, true) => {
                let accounts = (spare.is_some() || channels).then(|| {
                    let kept = match spare {
                        Some(_) => kept,
                        None => Vec::new(),
                    };
                    // only the account in use ticks the channel it acts as
                    let identities = match channels {
                        true => identities
                            .into_iter()
                            .map(|identity| music::Identity {
                                active: active && identity.active,
                                ..identity
                            })
                            .collect(),
                        false => Vec::new(),
                    };
                    self.accounts_picker(slug, kept, identities, spare, pending, cx)
                });
                let edit =
                    connection.map(|connection| self.edit_button(slug, connection, pending, cx));
                Offer::Choice {
                    tools: edit.into_iter().chain(accounts).collect(),
                    leave: Some(self.sign_out_button(slug, slug, pending, cx)),
                }
            }
            (false, false) => Offer::SignIn {
                tools: Vec::new(),
                hint: SignIn::offer(&options),
            },
        };
        // a guest already in use signs in to an account from its own card
        let press: Option<Press> = match (cancel, stored, active) {
            (true, ..) => None,
            (false, true, true) if !guest => None,
            (false, true, false) => Some(Box::new(cx.listener(move |this, _, _, cx| {
                this.chosen = Some(slug);
                this.session
                    .update(cx, |session, cx| session.switch(slug, cx));
            }))),
            (false, ..) => Some(Box::new(cx.listener(move |this, _, _, cx| {
                this.chosen = None;
                this.start_sign_in(slug, name, &options, web_sign_in, guest, cx);
            }))),
        };

        ProviderCard {
            id: SharedString::from(format!("account-{kind}")),
            logo: Some(ProviderMark::of(slug).logo()),
            brand: ProviderMark::of(slug).brand(cx),
            active,
            stored,
            name: name.into(),
            status,
            alert: unplayable,
            offer,
            press: press.filter(|_| !pending),
            error,
            place,
        }
        .into_any_element()
    }

    /// The offline card, which plays only the music folders and keeps every account stored.
    /// Picking it with no folder chosen asks for one first, and its sign out button leaves it
    /// for the sign-in screen.
    pub(super) fn offline_card(
        &self,
        active: bool,
        pending: bool,
        place: (usize, usize),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = active.then(|| t!("settings-provider-current"));
        let leave = active.then(|| {
            let slug = self.session.read(cx).local_slug();
            self.sign_out_button(OFFLINE, slug, pending, cx)
        });
        let press: Option<Press> = (!active).then(|| -> Press {
            Box::new(cx.listener(|this, _, _, cx| {
                match this.session.read(cx).local_paths().is_empty() {
                    true => {
                        this.chosen = None;
                        local::choose_offline_folder(|_| {}, cx);
                    }
                    false => {
                        this.chosen = Some(OFFLINE);
                        this.session.update(cx, |session, cx| session.use_local(cx));
                    }
                }
            }))
        });

        ProviderCard {
            id: SharedString::from("account-offline"),
            logo: Some(crate::shared::blend::LOCAL_MARK),
            brand: cx.theme().foreground,
            active,
            stored: true,
            name: t!("login-offline-title"),
            status,
            alert: false,
            offer: Offer::Choice {
                tools: Vec::new(),
                leave,
            },
            press: press.filter(|_| !pending),
            error: None,
            place,
        }
        .into_any_element()
    }

    /// The chevron that opens the menu of the kept accounts of the provider `slug` belongs to, to
    /// switch to another of them or sign another server in to the empty slot `spare`. The
    /// `identities` of the account `slug` follow, to switch the one sign-in to another of its
    /// accounts or channels.
    fn accounts_picker(
        &self,
        slug: &'static str,
        kept: Vec<Kept>,
        identities: Vec<music::Identity>,
        spare: Option<&'static str>,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let kind = music::credentials::kind(slug);
        let identities = identities.into_iter().map(|identity| {
            let id = identity.account.id;
            MenuItem::new(
                SharedString::from(format!("identity-{slug}-{id}")),
                identity.account.name,
            )
            .selected(identity.active)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.popovers.close();
                this.chosen = Some(slug);
                let switched = this
                    .session
                    .update(cx, |session, cx| session.switch_identity(slug, &id, cx));
                if let Err(error) = switched {
                    log::warn!("settings: cannot switch the {slug} account: {error:#}");
                }
                cx.notify();
            }))
        });
        let accounts = kept.into_iter().map(|account| {
            let slug = account.slug;
            MenuItem::new(SharedString::from(format!("switch-{slug}")), account.label)
                .selected(account.active)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.popovers.close();
                    this.chosen = Some(slug);
                    this.session
                        .update(cx, |session, cx| session.switch(slug, cx));
                    cx.notify();
                }))
        });
        let add = spare.map(|spare| {
            MenuItem::new(
                SharedString::from(format!("add-account-{kind}")),
                t!("settings-provider-add-server"),
            )
            .icon("icons/plus.svg")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.popovers.close();
                this.add_account(spare, cx);
            }))
        });

        // the provider's own slug keys the popover, which no other control in settings uses
        Picker::icon(kind, &self.popovers, "icons/chevron-down.svg")
            .tooltip("settings-provider-accounts")
            .name(t!("settings-provider-accounts"))
            .tint(theme.muted_foreground)
            .disabled(pending)
            .items(accounts)
            .items(identities)
            .when(add.is_some(), |picker| {
                picker.item(MenuItem::separator(SharedString::from(format!(
                    "add-account-{kind}-rule"
                ))))
            })
            .items(add)
            .into_any_element()
    }

    /// Starts signing another server in to the empty slot `spare`, the way its provider asks.
    fn add_account(&mut self, spare: &'static str, cx: &mut Context<Self>) {
        let Some(info) = self
            .session
            .read(cx)
            .providers()
            .find(|info| info.slug == spare)
        else {
            return;
        };
        self.chosen = None;
        self.start_sign_in(spare, info.name, &info.options, info.web_sign_in, false, cx);
    }

    /// The button that stops a sign-in in flight.
    fn cancel_button(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        Button::new(SharedString::from(format!("cancel-{id}")))
            .label(t!("common-cancel"))
            .small()
            .outline()
            .on_click(cx.listener(|this, _, _, cx| this.abandon(cx)))
            .into_any_element()
    }

    /// The pencil that opens the stored sign-in of `slug` for editing, prefilled from
    /// `connection`.
    fn edit_button(
        &self,
        slug: &'static str,
        connection: Box<music::Connection>,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();

        Button::new(SharedString::from(format!("edit-{slug}")))
            .ghost()
            .icon("icons/pencil.svg")
            .tooltip("settings-provider-edit")
            .tint(theme.muted_foreground)
            .size(theme.metrics.control_small)
            .px_0()
            .disabled(pending)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.chosen = None;
                this.credentials.fill(&connection, cx);
                this.editing_credentials = true;
                this.credentials_for = Some(slug);
                cx.notify();
            }))
            .into_any_element()
    }

    /// The button that signs `slug` out, carrying `id` so the offline card's never clashes
    /// with a provider's own.
    fn sign_out_button(
        &self,
        id: &'static str,
        slug: &'static str,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();

        Button::new(SharedString::from(format!("sign-out-{id}")))
            .ghost()
            .icon("icons/log-out.svg")
            .tooltip("settings-sign-out")
            .tint(theme.muted_foreground)
            .size(theme.metrics.control_small)
            .px_0()
            .disabled(pending)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.chosen = None;
                this.session
                    .update(cx, |session, cx| session.forget(slug, cx));
            }))
            .into_any_element()
    }

    /// Starts a sign-in the way the provider asks for it. One method goes straight through,
    /// a server asks for its address and credentials, and anything with a choice to make puts
    /// the choice up in a dialog.
    pub(super) fn start_sign_in(
        &mut self,
        slug: &'static str,
        provider: &'static str,
        options: &[SignIn],
        web_sign_in: bool,
        guest: bool,
        cx: &mut Context<Self>,
    ) {
        let methods = SignIn::offered(options, guest);
        let buttons: usize = methods
            .iter()
            .map(|method| method.buttons(web_sign_in))
            .sum();
        match methods.as_slice() {
            [SignIn::Credentials { .. }] => self.open_credentials(slug, cx),
            [SignIn::Secret] if buttons == 1 => self.start_manual(slug, provider, cx),
            [method] if buttons == 1 => {
                let method = method.clone();
                self.session
                    .update(cx, |session, cx| session.sign_in(slug, method, cx));
            }
            [] => {}
            _ => {
                self.sign_in_for = Some((slug, provider));
                cx.notify();
            }
        }
    }

    /// Closes the dialog that is up, topmost first, the way clicking outside it does. A
    /// prompt a sign-in raised takes the sign-in down with it. Returns false when no dialog
    /// was up.
    pub(super) fn close_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if self.library_picker {
            self.close_library_picker(cx);
            return true;
        }
        if self.deleting_theme.is_some() {
            self.close_theme_delete(cx);
            return true;
        }
        if self.credentials_for.is_some() {
            self.abandon_credentials(cx);
            return true;
        }
        if self.scrobble_prompt.is_some() {
            self.close_scrobble(cx);
            return true;
        }
        let prompted = matches!(
            self.session.read(cx).state(),
            SessionState::Authorizing(Some(_))
        );
        if prompted {
            self.abandon(cx);
            return true;
        }
        if self.sign_in_for.is_some() {
            self.close_sign_in(cx);
            return true;
        }
        false
    }

    pub(super) fn close_sign_in(&mut self, cx: &mut Context<Self>) {
        self.sign_in_for = None;
        self.sign_in_running = false;
        cx.notify();
    }

    /// The choice of sign-in methods, for a provider that has more than one. The buttons are
    /// the same ones the card used to carry.
    pub(super) fn sign_in_prompt(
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
        let methods = info
            .map(|info| SignIn::offered(&info.options, info.guest))
            .unwrap_or_default();
        let buttons = methods.into_iter().flat_map(|method| {
            self.method_buttons(slug, provider, method, web_sign_in, pending, cx)
        });

        Modal::new(
            "settings-sign-in-prompt",
            t!("login-choose-title", provider = provider),
        )
        .w(px(420.))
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
                .children(buttons.map(|button| div().w_full().child(button))),
        )
        .on_dismiss(cx.listener(|this, _, _, cx| this.close_sign_in(cx)))
    }

    pub(super) fn abandon(&mut self, cx: &mut Context<Self>) {
        self.clear_secret(cx);
        self.clear_credentials(cx);
        self.session
            .update(cx, |session, cx| session.cancel_sign_in(cx));
    }

    pub(super) fn open_credentials(&mut self, slug: &'static str, cx: &mut Context<Self>) {
        self.editing_credentials = false;
        self.credentials_for = Some(slug);
        cx.notify();
    }

    pub(super) fn clear_credentials(&mut self, cx: &mut Context<Self>) {
        self.credentials_for = None;
        self.editing_credentials = false;
        self.credentials.clear(cx);
    }

    pub(super) fn abandon_credentials(&mut self, cx: &mut Context<Self>) {
        self.clear_credentials(cx);
        cx.notify();
    }

    pub(super) fn submit_credentials(&mut self, cx: &mut Context<Self>) {
        let Some(slug) = self.credentials_for else {
            return;
        };
        let editing = self.editing_credentials;
        let Some(method) = self.credentials.filled(slug, editing, cx) else {
            return;
        };
        self.clear_credentials(cx);
        self.session
            .update(cx, |session, cx| session.sign_in(slug, method, cx));
    }

    pub(super) fn credentials_prompt(&self, cx: &mut Context<Self>) -> impl IntoElement {
        CredentialsPrompt::new(&self.credentials)
            .provider(self.credentials_for.unwrap_or("subsonic"))
            .editing(self.editing_credentials)
            .on_submit(cx.listener(|this, _, _, cx| this.submit_credentials(cx)))
            .on_cancel(cx.listener(|this, _, _, cx| this.abandon_credentials(cx)))
    }

    pub(super) fn start_manual(
        &mut self,
        slug: &'static str,
        provider: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.manual_secret = Some((slug, provider));
        let hint = CookiePrompt::hint(slug);
        self.secret.update(cx, |input, cx| input.set_hint(hint, cx));
        self.session
            .update(cx, |session, cx| session.sign_in_with_cookies(slug, cx));
    }

    pub(super) fn clear_secret(&mut self, cx: &mut Context<Self>) {
        self.manual_secret = None;
        self.secret.update(cx, |input, cx| input.set_text("", cx));
    }

    pub(super) fn submit_secret(&mut self, cx: &mut Context<Self>) {
        let text = self.secret.read(cx).text().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.clear_secret(cx);
        self.session
            .update(cx, |session, cx| session.submit_input(text, cx));
    }

    /// The code a device sign-in is waiting on. Closing the dialog cancels the sign-in.
    pub(super) fn code_prompt(
        &self,
        code: String,
        url: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Modal::new("settings-code-prompt", t!("login-device-code", url = &url))
            .w(px(420.))
            .close_button()
            .detail(t!("login-authorizing"))
            .child(device_code(code, cx))
            .action(
                Button::new("settings-cancel-code")
                    .ghost()
                    .label(t!("common-cancel"))
                    .on_click(cx.listener(|this, _, _, cx| this.abandon(cx))),
            )
            .on_dismiss(cx.listener(|this, _, _, cx| this.abandon(cx)))
    }

    pub(super) fn secret_prompt(
        &self,
        slug: &'static str,
        provider: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        CookiePrompt::new(slug, provider, self.secret.clone())
            .on_submit(cx.listener(|this, _, _, cx| this.submit_secret(cx)))
            .on_cancel(cx.listener(|this, _, _, cx| this.abandon(cx)))
    }

    /// The buttons that start one sign-in method. A cookie sign-in yields the browser window
    /// only where a backend can draw one, and always the manual paste beside it.
    pub(super) fn method_buttons(
        &self,
        slug: &'static str,
        provider: &'static str,
        method: SignIn,
        web_sign_in: bool,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut buttons = Vec::new();
        let manual = matches!(method, SignIn::Secret);
        if !manual || web_sign_in {
            buttons.push(
                self.method_button(slug, provider, method, pending, cx)
                    .into_any_element(),
            );
        }
        if manual {
            buttons.push(
                Button::new(SharedString::from(format!("connect-{slug}-cookies-manual")))
                    .label(t!("login-connect-cookies"))
                    .secondary()
                    .disabled(pending)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sign_in_running = true;
                        this.start_manual(slug, provider, cx);
                    }))
                    .into_any_element(),
            );
        }
        buttons
    }

    pub(super) fn method_button(
        &self,
        slug: &'static str,
        provider: &'static str,
        method: SignIn,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let (id, label) = match &method {
            SignIn::Default => (
                format!("connect-{slug}"),
                t!("login-sign-in", provider = provider),
            ),
            SignIn::Anonymous => (format!("connect-{slug}-guest"), t!("login-guest-use")),
            SignIn::Secret => (
                format!("connect-{slug}-cookies"),
                t!("login-sign-in", provider = provider),
            ),
            SignIn::Path(_) => (
                format!("connect-{slug}-path"),
                t!("login-sign-in", provider = provider),
            ),
            SignIn::Credentials { .. } => (
                format!("connect-{slug}-server"),
                t!("login-sign-in", provider = provider),
            ),
        };

        let guest = matches!(method, SignIn::Anonymous);
        Button::new(SharedString::from(id))
            .label(label)
            .map(|button| match guest {
                true => button.icon("icons/hat-glasses.svg").outline(),
                false => button.primary(),
            })
            .disabled(pending)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sign_in_running = true;
                match &method {
                    SignIn::Credentials { .. } => this.open_credentials(slug, cx),
                    method => {
                        let method = method.clone();
                        this.session
                            .update(cx, |session, cx| session.sign_in(slug, method, cx));
                    }
                }
            }))
    }

    pub(super) fn account_modal(
        &self,
        accounts: AccountChoices,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        AccountPicker::new(accounts)
            .on_pick(cx.listener(|this, id: &SharedString, _, cx| {
                let id = id.to_string();
                this.session
                    .update(cx, |session, cx| session.submit_input(id, cx));
            }))
            .on_cancel(cx.listener(|this, _, _, cx| {
                this.session
                    .update(cx, |session, cx| session.cancel_sign_in(cx));
            }))
    }
}

/// One row of the library picker as plain data, so the modal's rows and the keyboard cursor
/// can never disagree about what is offered or where.
struct LibraryRow {
    choice: Option<music::Library>,
    name: SharedString,
    detail: Option<SharedString>,
    selected: bool,
}

/// All libraries first, then every ticked library the server no longer lists, named and still
/// ticked so it is changed deliberately rather than silently widened, then every library the
/// server lists.
fn library_rows(libraries: &[music::Library], ticked: &[music::Library]) -> Vec<LibraryRow> {
    let mut rows = vec![LibraryRow {
        choice: None,
        name: t!("settings-subsonic-library-all"),
        detail: None,
        selected: ticked.is_empty(),
    }];
    rows.extend(
        ticked
            .iter()
            .filter(|chosen| !libraries.iter().any(|library| library.id == chosen.id))
            .map(|chosen| LibraryRow {
                choice: Some(chosen.clone()),
                name: library_name(chosen),
                detail: Some(t!("settings-subsonic-library-unavailable")),
                selected: true,
            }),
    );
    rows.extend(libraries.iter().map(|library| LibraryRow {
        selected: ticked.iter().any(|chosen| chosen.id == library.id),
        choice: Some(library.clone()),
        name: library_name(library),
        detail: None,
    }));
    rows
}

/// What a library is called in settings: the server's name for it, or its id when it has none.
fn library_name(library: &music::Library) -> SharedString {
    match library.name.clone().filter(|name| !name.is_empty()) {
        Some(name) => SharedString::from(name),
        None => t!("settings-subsonic-library-unnamed", id = library.id),
    }
}

/// How tall one line of `step` text stands at the leading every label is set in.
fn line(theme: &Theme, step: Text) -> Pixels {
    px((theme.text(step) / px(1.) * LEADING).round())
}

/// What a service card ends with.
pub(super) enum Offer {
    /// The card is a choice between accounts. The `tools` always show, and the sign out button
    /// after them, at the card's very end, shows on hover when there is an account to leave.
    Choice {
        tools: Vec<AnyElement>,
        leave: Option<AnyElement>,
    },
    /// A quiet word (`hint`), as "Sign in", for a service with no account yet. The card's own
    /// click answers it, and the `tools` before it are buttons for another way in.
    SignIn {
        tools: Vec<AnyElement>,
        hint: SharedString,
    },
    /// The button that stops a sign-in in flight.
    Cancel(AnyElement),
    /// Controls of the caller's own, as a linked scrobbler's switch and disconnect button.
    Control(AnyElement),
}

/// One service as a card: its mark when it has one, the name over a muted status, and the
/// `offer` at the end. A streaming provider and a scrobbler both draw as one. The service in use
/// (`active`) has its mark in its `brand` colour, and its status and border in the theme's
/// primary colour. One with an account (`stored`) shares its secondary fill with a muted mark,
/// and one without has only a dashed outline and a faint mark. Under the pointer the mark warms to its colour and the fill
/// lightens. The sign out button keeps a slot of its own at the very end, shown on hover and
/// always on the active card, so nothing moves as it comes and goes. A sign-in error wraps under the name on a
/// line of its own, and a status that reports trouble (`alert`) is red. Screen readers hear the
/// card as one node named after the service, a radio button for an account to switch to, a
/// button for one to sign in to and a group around controls of its own, with the status, hint
/// and error as its description.
#[derive(IntoElement)]
pub(super) struct ProviderCard {
    pub(super) id: SharedString,
    pub(super) logo: Option<&'static str>,
    pub(super) brand: Hsla,
    pub(super) active: bool,
    pub(super) stored: bool,
    pub(super) name: SharedString,
    pub(super) status: Option<SharedString>,
    pub(super) alert: bool,
    pub(super) offer: Offer,
    pub(super) press: Option<Press>,
    pub(super) error: Option<Failure>,
    /// The card's index in the list and the list's length.
    pub(super) place: (usize, usize),
}

impl RenderOnce for ProviderCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ProviderCard {
            id,
            logo,
            brand,
            active,
            stored,
            name,
            status,
            alert,
            offer,
            press,
            error,
            place: (position, count),
        } = self;
        let theme = *cx.theme();
        let role = match offer {
            Offer::Choice { .. } => Role::RadioButton,
            Offer::SignIn { .. } => Role::Button,
            Offer::Cancel(_) | Offer::Control(_) => Role::Group,
        };
        let hint = match &offer {
            Offer::SignIn { hint, .. } => Some(hint.clone()),
            _ => None,
        };
        let description = status
            .iter()
            .chain(hint.iter())
            .cloned()
            .chain(error.as_ref().map(crate::shared::trouble::short))
            .map(|part| part.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let fade = window.use_keyed_state((ElementId::from(id.clone()), "mark"), cx, |_, _| {
            HoverFade::new(MARK_FADE)
        });
        let hover = fade.update(cx, |fade, cx| fade.level(window, cx));
        let hover = match press.is_some() {
            true => hover,
            false => 0.,
        };
        let rest = match stored {
            true => theme.muted_foreground,
            false => theme.muted_foreground.opacity(FAINT_MARK),
        };
        let mark = match active {
            true => brand,
            false => mix(rest, brand, hover),
        };
        let (fill, edge) = match (active, stored) {
            (true, _) => (theme.secondary, theme.primary.opacity(ACTIVE_EDGE)),
            (false, true) => (mix(theme.secondary, theme.muted, hover), theme.border),
            (false, false) => (theme.secondary.opacity(hover), theme.border),
        };
        let trailing = match offer {
            Offer::Choice { tools, leave } => div()
                .flex()
                .items_center()
                .children(tools)
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .w(theme.metrics.control_small)
                        .opacity(match active {
                            true => 1.,
                            false => hover,
                        })
                        .children(leave.filter(|_| active || hover > 0.)),
                )
                .into_any_element(),
            Offer::SignIn { tools, hint } => div()
                .flex()
                .items_center()
                .gap_2()
                .children(tools)
                .child(
                    div()
                        .text_size(theme.text(Text::Label))
                        .text_color(mix(theme.muted_foreground, theme.foreground, hover))
                        .child(hint),
                )
                .into_any_element(),
            Offer::Cancel(control) | Offer::Control(control) => control,
        };

        div()
            .id(id)
            .role(role)
            .aria_label(name.clone())
            .when(role == Role::RadioButton, |this| {
                this.aria_toggled(Toggled::from(active))
            })
            .when(!description.is_empty(), |this| {
                this.aria_description(description)
            })
            .aria_position_in_set(position + 1)
            .aria_size_of_set(count)
            .flex()
            .flex_col()
            .justify_center()
            .min_h(theme.metrics.list_row * CARD_HEIGHT)
            .px_5()
            .relative()
            .rounded(theme.radius)
            // a card with no account keeps its border's room, drawn as an outline of long
            // dashes instead
            .border_1()
            .border_color(match stored {
                true => edge,
                false => edge.opacity(0.),
            })
            .when(!stored, |this| {
                this.child(DashedOutline::new(edge, theme.radius))
            })
            .bg(fill)
            .on_hover(move |hovered, window, cx| {
                fade.update(cx, |fade, _| fade.set(*hovered));
                window.refresh();
            })
            .when_some(press, |this, press| {
                this.cursor_pointer()
                    .on_click(move |event, window, cx| press(event, window, cx))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .children(logo.map(|logo| {
                        svg()
                            .path(icons::path(logo))
                            .flex_none()
                            .size(MARK)
                            .text_color(mark)
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .line_height(relative(LEADING))
                                    .text_size(theme.text(Text::Body))
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(!stored && !active, |this| {
                                        this.text_color(mix(
                                            theme.muted_foreground,
                                            theme.foreground,
                                            hover,
                                        ))
                                    })
                                    .child(ClippedText::new("name", name)),
                            )
                            .children(status.map(|status| {
                                div()
                                    .truncate()
                                    .line_height(relative(LEADING))
                                    .text_size(theme.text(Text::Small))
                                    .text_color(match (alert, active) {
                                        (true, _) => theme.status_error,
                                        (false, true) => theme.primary,
                                        (false, false) => theme.muted_foreground,
                                    })
                                    .child(ClippedText::new("status", status))
                            })),
                    )
                    .child(div().flex().flex_none().items_center().child(trailing)),
            )
            .when_some(error, |this, error| {
                let notice = match error.problem {
                    Some(music::SignInProblem::Subscription) => {
                        crate::shared::trouble::trouble(error, false, cx)
                    }
                    _ => account_error(&error, cx).into_any_element(),
                };
                this.child(
                    div()
                        .flex()
                        .gap_3()
                        .pt_1()
                        .pb_2()
                        .child(div().flex_none().w(MARK))
                        .child(div().flex_1().min_w_0().child(notice)),
                )
            })
    }
}

/// A provider's sign-in error in one line, for the fixed-height card. The full notice does
/// not fit a measured row.
pub(super) fn account_error(error: &Failure, cx: &App) -> impl IntoElement {
    let theme = *cx.theme();
    div()
        .flex()
        .items_center()
        .gap_2()
        .h(line(&theme, Text::Small).max(ERROR_ICON))
        .child(
            svg()
                .path(icons::path("icons/circle-alert.svg"))
                .size(ERROR_ICON)
                .flex_none()
                .text_color(theme.danger),
        )
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .line_height(relative(LEADING))
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .child(ClippedText::new(
                    "error",
                    crate::shared::trouble::short(error),
                )),
        )
}

/// Makes the settings view the one `add_server` reaches.
pub(super) fn install(cx: &mut Context<SettingsView>) {
    let view = cx.entity().downgrade();
    cx.set_global(Installed(view));
}

/// Opens the streaming services page and starts signing another server in to the empty slot
/// `spare`, for the account menu. Nothing happens before the settings view exists.
pub(crate) fn add_server(spare: &'static str, cx: &mut App) {
    let Some(view) = cx
        .try_global::<Installed>()
        .and_then(|view| view.0.upgrade())
    else {
        return;
    };
    navigate(Destination::Settings(SettingsPage::Accounts), cx);
    view.update(cx, |this, cx| this.add_account(spare, cx));
}
