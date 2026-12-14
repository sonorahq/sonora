//! The window where the listener passes an anti-bot check a provider's api ran into.
//!
//! A provider files the check in `music::challenge` and waits; this entity notices, opens the
//! check's page in a `webview` window the listener can see, and hands the cookies the page leaves
//! behind back to the provider, which repeats its own request with them. Closing the window gives
//! the request up. A host where webkit2gtk does not load answers every check with nothing.

use std::time::Duration;

use gpui::{App, AppContext as _, Context, Task};
use i18n::t;

/// How often an open window is looked at.
const POLL: Duration = Duration::from_millis(300);

/// The check window, while one is open.
pub struct Challenges {
    open: Option<Open>,
    task: Option<Task<()>>,
}

/// A check in front of the listener, and where its answer goes.
struct Open {
    page: webview::Page,
    answer: music::challenge::Answer,
}

impl Challenges {
    pub fn new(cx: &mut Context<Self>) -> Self {
        music::challenge::serve();
        let mut this = Self {
            open: None,
            task: None,
        };
        this.watch(cx);
        this
    }

    /// Runs for the life of the app. With no window open it sleeps until a provider files a
    /// check, and with one open it looks at the window every [`POLL`].
    fn watch(&mut self, cx: &mut Context<Self>) {
        self.task = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(open) = this.update(cx, |this, _| this.open.is_some()) else {
                    return;
                };
                match open {
                    true => cx.background_executor().timer(POLL).await,
                    false => music::challenge::asked().await,
                }
                if this.update(cx, |this, _| this.tick()).is_err() {
                    return;
                }
            }
        }));
    }

    fn tick(&mut self) {
        match self.open.is_some() {
            true => self.look(),
            false => self.start(),
        }
    }

    /// Opens a window for the check a provider is waiting on, if any.
    fn start(&mut self) {
        let Some((challenge, answer)) = music::challenge::wanted() else {
            return;
        };
        if answer.abandoned() {
            return;
        }
        if !webview::supported() {
            log::warn!("challenge: no browser engine here to show the check in");
            answer.give(None);
            return;
        }
        let target = webview::Target {
            url: challenge.url,
            landing: challenge.landing,
            domain: challenge.domain,
            proof: vec![challenge.proof],
            title: t!("challenge-window-title", provider = challenge.provider).to_string(),
            agent: challenge.agent,
            script: challenge.script,
            style: None,
            shown: true,
            sign_in: false,
        };
        match webview::Page::open(target) {
            Ok(page) => {
                log::info!("challenge: {} asks for a check", challenge.provider);
                self.open = Some(Open { page, answer });
            }
            Err(error) => {
                log::warn!("challenge: cannot open the check window: {error:#}");
                answer.give(None);
            }
        }
    }

    /// Hands the provider the cookies once the check is passed, or nothing once the listener
    /// closed the window.
    fn look(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if open.answer.abandoned() {
            log::info!("challenge: the check was given up while its window was open");
            self.open = None;
            return;
        }
        let cookies = match open.page.poll() {
            webview::Poll::Pending => return,
            webview::Poll::Closed => {
                log::info!("challenge: the check window was closed unanswered");
                None
            }
            webview::Poll::Cookies(header) => {
                log::info!("challenge: the check was passed");
                Some(header)
            }
        };
        if let Some(open) = self.open.take() {
            open.answer.give(cookies);
        }
    }
}

/// Starts the check window. Nothing reads it: the provider and the window meet in
/// `music::challenge`.
pub fn attach(cx: &mut App) -> gpui::Entity<Challenges> {
    cx.new(Challenges::new)
}
