use std::time::Duration;

use gpui::prelude::*;
use gpui::{App, Context, Entity, Global, Render, Subscription, Window, div};
use i18n::t;
use music::features::{ShareDownloads, ShareTerms};
use state::{SessionEvent, Shelf, Sonora};
use ui::{ActiveTheme as _, Button, Checkbox, Modal, ModalFocus, TabBar, Text};

use crate::shared::overlay::Overlay;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a new share link works.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Lifetime {
    /// As long as the server is set to keep a link.
    #[default]
    Server,
    Day,
    Week,
    Month,
    Year,
}

impl Lifetime {
    const ALL: [Self; 5] = [Self::Server, Self::Day, Self::Week, Self::Month, Self::Year];

    fn key(self) -> &'static str {
        match self {
            Self::Server => "share-expires-server",
            Self::Day => "share-expires-day",
            Self::Week => "share-expires-week",
            Self::Month => "share-expires-month",
            Self::Year => "share-expires-year",
        }
    }

    fn span(self) -> Option<Duration> {
        match self {
            Self::Server => None,
            Self::Day => Some(DAY),
            Self::Week => Some(DAY * 7),
            Self::Month => Some(DAY * 30),
            Self::Year => Some(DAY * 365),
        }
    }
}

/// The dialog that sets how long a share link works and whether it offers a download, then has
/// the server make the link and copies it. It is one window-wide entity, drawn by the root over
/// whichever shell is up.
pub(crate) struct ShareEditor {
    /// The item to share, by the id its server knows it by. `None` while the dialog is closed.
    item: Option<String>,
    lifetime: Lifetime,
    downloadable: bool,
    focus: ModalFocus,
    _session: Subscription,
}

struct Installed(Entity<ShareEditor>);

impl Global for Installed {}

impl ShareEditor {
    pub fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let editor = cx.new(|cx| {
                // The item belongs to the server that was signed in when the dialog opened, and
                // the next one may know another item by the same id.
                let session = Sonora::global(cx).session.clone();
                let _session = cx.subscribe(&session, |this: &mut Self, _, event, cx| {
                    if matches!(event, SessionEvent::SignedIn | SessionEvent::SignedOut) {
                        this.item = None;
                        this.focus.clear();
                        cx.notify();
                    }
                });
                Self {
                    item: None,
                    lifetime: Lifetime::default(),
                    downloadable: false,
                    focus: ModalFocus::new(cx),
                    _session,
                }
            });
            cx.set_global(Installed(editor));
        }
        cx.global::<Installed>().0.clone()
    }

    /// Opens the dialog for `item` with every choice back at its default, so a link never offers
    /// a download because an earlier one did.
    pub fn open(item: String, window: &mut Window, cx: &mut App) {
        let editor = Self::entity(cx);
        editor.update(cx, |this, cx| {
            this.item = Some(item);
            this.lifetime = Lifetime::default();
            this.downloadable = false;
            this.focus.take_own(window, cx);
            cx.notify();
        });
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.item = None;
        self.focus.release(window, cx);
        cx.notify();
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.item.take() else {
            return;
        };
        let terms = ShareTerms {
            lifetime: self.lifetime.span(),
            downloadable: self.downloadable,
        };
        let links = Sonora::global(cx).links.clone();
        links.update(cx, |links, cx| links.share_on_terms(item, terms, cx));
        self.close(window, cx);
    }

    /// The choice of how long the link works, under its label.
    fn expiry(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let label = t!("share-expires");
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(div().text_size(theme.text(Text::Body)).child(label.clone()))
            .child(
                TabBar::segmented(
                    "share-expires",
                    Lifetime::ALL.map(|lifetime| (lifetime, i18n::lookup(lifetime.key(), None))),
                    self.lifetime,
                    cx.listener(|this, lifetime: &Lifetime, _, cx| {
                        this.lifetime = *lifetime;
                        cx.notify();
                    }),
                )
                .name(label)
                .max_w_full(),
            )
    }
}

impl Overlay for ShareEditor {
    fn open(&self, _: &Window, _: &App) -> bool {
        self.item.is_some()
    }
}

impl Render for ShareEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.item.is_none() {
            return div().into_any_element();
        }
        let theme = *cx.theme();
        let downloads = Sonora::global(cx)
            .session
            .read(cx)
            .features_of(Shelf::Streaming)
            .has::<ShareDownloads>();
        let downloadable = self.downloadable;

        Modal::new("share-editor", t!("share-title"))
            .focus(self.focus.handle())
            .w(theme.metrics.cover * 3.2)
            .child(self.expiry(cx))
            .when(downloads, |modal| {
                modal.child(
                    Checkbox::new("share-downloads", downloadable)
                        .label(t!("share-downloads"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.downloadable = !downloadable;
                            cx.notify();
                        })),
                )
            })
            .action(
                Button::new("cancel-share")
                    .ghost()
                    .label(t!("common-cancel"))
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .action(
                Button::new("copy-share")
                    .primary()
                    .label(t!("menu-copy-link"))
                    .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
            )
            .on_dismiss(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .on_submit(cx.listener(|this, _, window, cx| this.apply(window, cx)))
            .into_any_element()
    }
}
