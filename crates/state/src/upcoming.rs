use gpui::{App, Context, Entity, Task};
use music::features::{UpcomingReleases, UpcomingSection};

use crate::{Io, Network, Session, SessionEvent, Shelf};

/// The current account's upcoming releases and the load that brings them in.
pub struct Upcoming {
    session: Entity<Session>,
    result: Option<Result<Vec<UpcomingSection>, String>>,
    task: Option<Task<()>>,
    opened: bool,
}

impl Upcoming {
    pub(crate) fn new(session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedOut | SessionEvent::SignedIn => {
                this.task = None;
                this.result = None;
                if this.opened && matches!(event, SessionEvent::SignedIn) {
                    this.reload(cx);
                }
                cx.notify();
            }
            SessionEvent::WentOffline => {
                this.task = None;
                cx.notify();
            }
            SessionEvent::Reconnected if this.opened => this.reload(cx),
            SessionEvent::Reconnected | SessionEvent::LocalChanged => {}
        })
        .detach();
        Self {
            session,
            result: None,
            task: None,
            opened: false,
        }
    }

    /// Whether the streaming account offers the hub.
    pub fn available(&self, cx: &App) -> bool {
        let session = self.session.read(cx);
        !session.local_only()
            && session
                .features_of(Shelf::Streaming)
                .has::<dyn UpcomingReleases>()
    }

    /// The last completed load, if there has been one for this account.
    pub fn result(&self) -> Option<&Result<Vec<UpcomingSection>, String>> {
        self.result.as_ref()
    }

    pub fn is_loading(&self) -> bool {
        self.task.is_some()
    }

    /// Fetches the hub while keeping existing cards visible during navigation or reconnection.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load(false, cx);
    }

    /// Shows the loading state once an explicit refresh starts.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(true, cx);
    }

    /// Starts one load at a time, keeping the previous result if the hub cannot load.
    fn load(&mut self, clear: bool, cx: &mut Context<Self>) {
        self.opened = true;
        if self.is_loading() || !self.available(cx) || Network::lost(cx) {
            cx.notify();
            return;
        }
        let Some(provider) = self
            .session
            .read(cx)
            .features_of(Shelf::Streaming)
            .get::<dyn UpcomingReleases>()
        else {
            return;
        };
        if clear {
            self.result = None;
        }
        self.task = Some(Io::global(cx).load(
            async move { provider.upcoming_releases().await },
            |this, result, cx| {
                this.task = None;
                this.result = Some(result.map_err(|error| {
                    log::warn!("upcoming releases: {error:#}");
                    crate::blamed(&error, cx)
                }));
                cx.notify();
            },
            cx,
        ));
        cx.notify();
    }
}
