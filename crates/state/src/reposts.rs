//! The tracks the listener reposted to their followers, where the provider lets them repost.
//! They are read once the account signs in, and a repost changes at once on screen and then with
//! the provider, which puts it back as it was when it refuses.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{App, Context, Entity, Task};
use music::TrackId;
use music::features::Reposts as Reposting;

use crate::library::Shelf;
use crate::{Io, Outcome, Session, SessionEvent, Toasts, join};

pub struct Reposts {
    session: Entity<Session>,
    io: Io,
    /// The provider's ids of the tracks the listener reposted, and whether all of them are read.
    ids: HashSet<String>,
    loaded: bool,
    read: Option<Task<()>>,
    /// Reposts on their way to the provider.
    writes: Vec<Task<()>>,
    /// The tracks whose repost is on its way, which take no other toggle until it lands, so two
    /// writes never race each other to the provider.
    pending: HashSet<String>,
}

impl Reposts {
    pub fn new(session: Entity<Session>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn => {
                this.writes.clear();
                this.pending.clear();
                this.load(cx);
            }
            // a repost still on its way belongs to the account that left
            SessionEvent::SignedOut => {
                this.ids.clear();
                this.loaded = false;
                this.read = None;
                this.writes.clear();
                this.pending.clear();
                cx.notify();
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();
        let mut reposts = Self {
            session,
            io,
            ids: HashSet::new(),
            loaded: false,
            read: None,
            writes: Vec::new(),
            pending: HashSet::new(),
        };
        reposts.load(cx);
        reposts
    }

    /// Whether the listener can repost `track`: one of a provider that lets them repost.
    pub fn can_repost(&self, track: &TrackId, cx: &App) -> bool {
        self.reposting(track, cx).is_some()
    }

    /// The provider of `track`'s reposting, where it lets the listener repost.
    fn reposting(&self, track: &TrackId, cx: &App) -> Option<Arc<dyn Reposting>> {
        if track.is_local() || track.is_station() {
            return None;
        }
        self.session
            .read(cx)
            .features_of(Shelf::of_track(track))
            .get::<dyn Reposting>()
    }

    /// Whether every track the listener reposted is read, so `reposted` tells for any of them.
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// Whether the listener reposted `track`.
    pub fn reposted(&self, track: &TrackId) -> bool {
        track.provider().is_some_and(|id| self.ids.contains(id))
    }

    /// Reposts `track` to the listener's followers, or takes the repost back. A press while the
    /// last one is still on its way is ignored.
    pub fn toggle(&mut self, track: &TrackId, cx: &mut Context<Self>) {
        let Some(client) = self.reposting(track, cx) else {
            return;
        };
        let Some(id) = track.provider().map(str::to_owned) else {
            return;
        };
        if !self.pending.insert(id.clone()) {
            return;
        }
        let reposted = !self.ids.contains(&id);
        self.flip(&id, reposted, cx);
        let asked = id.clone();
        let write = self
            .io
            .spawn(async move { client.set_reposted(&asked, reposted).await });
        self.writes.retain(|task| !task.is_ready());
        self.writes.push(cx.spawn(async move |this, cx| {
            let done = join(write).await;
            this.update(cx, |this, cx| {
                this.pending.remove(&id);
                match crate::settled(done, cx) {
                    Ok(()) => {
                        let key = match reposted {
                            true => "toast-reposted",
                            false => "toast-repost-removed",
                        };
                        Toasts::show(Outcome::Done, key, cx);
                    }
                    Err(reason) => {
                        log::warn!("reposts: cannot change a repost: {reason}");
                        this.flip(&id, !reposted, cx);
                        Toasts::show(Outcome::Failed, "toast-repost-failed", cx);
                    }
                }
            })
            .ok();
        }));
    }

    fn flip(&mut self, id: &str, reposted: bool, cx: &mut Context<Self>) {
        match reposted {
            true => self.ids.insert(id.to_owned()),
            false => self.ids.remove(id),
        };
        cx.notify();
    }

    /// Reads every track the listener reposted, where the streaming provider lets them repost.
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self
            .session
            .read(cx)
            .features_of(Shelf::Streaming)
            .get::<dyn Reposting>()
        else {
            return;
        };
        let read = self.io.spawn(async move { client.reposted_tracks().await });
        self.read = Some(cx.spawn(async move |this, cx| {
            let read = join(read).await;
            this.update(cx, |this, cx| match read {
                Ok(ids) => {
                    // a repost the listener made while the list was on its way stays
                    this.ids.extend(ids);
                    this.loaded = true;
                    cx.notify();
                }
                Err(error) => log::warn!("reposts: cannot read the reposts: {error:#}"),
            })
            .ok();
        }));
    }
}
