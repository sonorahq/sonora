//! The page of an account on the streaming provider: who it is, what it shows to everyone and
//! whether the listener follows it.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Context, Entity, Task};
use logic::library::Shelf;
use music::features::{AccountFollows, Circles, Profiles};
use music::{GenreItem, ItemId, Playlist, UserDetail};
use tokio::task::AbortHandle;

use crate::{Io, Outcome, Session, SessionEvent, Toasts, join, mosaic};

pub struct Profile {
    id: Option<String>,
    user: Option<Arc<UserDetail>>,
    loading: bool,
    error: Option<String>,
    session: Entity<Session>,
    io: Io,
    task: Option<Task<()>>,
    request: Option<AbortHandle>,
    mosaics: mosaic::Tasks,
    /// Follows on their way to the provider, by the account they are of. They outlive the page
    /// they were made on, and an account takes no other press until its last one lands.
    follows: HashMap<String, Task<()>>,
}

impl Profile {
    pub fn new(session: Entity<Session>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn => {
                if let Some(id) = this.id.clone() {
                    this.clear();
                    this.open(&id, cx);
                }
            }
            SessionEvent::SignedOut => {
                this.clear();
                this.follows.clear();
                cx.notify();
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();

        Self {
            id: None,
            user: None,
            loading: false,
            error: None,
            session,
            io,
            task: None,
            request: None,
            mosaics: HashMap::new(),
            follows: HashMap::new(),
        }
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn user(&self) -> Option<&UserDetail> {
        self.user.as_deref()
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The link that opens the account on its service, or `None` where it has no public page.
    pub fn url(&self, cx: &App) -> Option<String> {
        self.features(cx)
            .get::<dyn Profiles>()?
            .user_url(self.id()?)
    }

    /// Whether the accounts around this one can be listed.
    pub fn has_circles(&self, cx: &App) -> bool {
        self.features(cx).has::<dyn Circles>()
    }

    /// Whether the listener follows the account, or `None` where they cannot change that, as on
    /// their own page.
    pub fn followed(&self, cx: &App) -> Option<bool> {
        self.user()?
            .followed
            .filter(|_| self.features(cx).has::<dyn AccountFollows>())
    }

    fn features<'a>(&self, cx: &'a App) -> &'a music::Features {
        self.session.read(cx).features_of(Shelf::Streaming)
    }

    pub fn open(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.id.as_deref() == Some(id) && (self.loading || self.user.is_some()) {
            return;
        }

        self.clear();
        self.id = Some(id.to_owned());
        cx.notify();

        let Some(profiles) = self.features(cx).get::<dyn Profiles>() else {
            // without anyone signed in the page waits, since the sign-in opens it again
            if self.session.read(cx).client().is_some() {
                self.error = Some("the provider keeps no account pages".to_owned());
            }
            return;
        };

        self.loading = true;
        let id = id.to_owned();
        let request = self.io.spawn({
            let id = id.clone();
            async move { profiles.user(&id).await }
        });
        self.request = Some(request.abort_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let loaded = join(request).await;

            this.update(cx, |this, cx| {
                if this.id.as_deref() != Some(id.as_str()) {
                    return;
                }

                this.loading = false;
                this.request = None;
                match crate::settled(loaded, cx) {
                    Ok(user) => {
                        this.user = Some(Arc::new(user));
                        this.build_mosaics(cx);
                    }
                    Err(reason) => this.error = Some(reason),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Drops the profile and fetches it again, so the page shows its loading state until the
    /// new one lands.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else {
            return;
        };
        self.clear();
        self.open(&id, cx);
    }

    /// Follows the account, or stops following it, at once on screen and then with the provider.
    /// A refusal puts the page back as it was and says so.
    pub fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        let (Some(id), Some(was)) = (self.id.clone(), self.followed(cx)) else {
            return;
        };
        let Some(client) = self.features(cx).get::<dyn AccountFollows>() else {
            return;
        };
        if self.follows.contains_key(&id) {
            return;
        }

        self.set_followed(&id, !was);
        cx.notify();
        let asked = id.clone();
        let write = self
            .io
            .spawn(async move { client.set_user_followed(&asked, !was).await });
        let task = cx.spawn({
            let id = id.clone();
            async move |this, cx| {
                let done = join(write).await;
                this.update(cx, |this, cx| {
                    this.follows.remove(&id);
                    // the page may have been read again meanwhile, so either answer is set
                    match crate::settled(done, cx) {
                        Ok(()) => this.set_followed(&id, !was),
                        Err(reason) => {
                            log::warn!("profile: cannot change a follow: {reason}");
                            this.set_followed(&id, was);
                            Toasts::show(Outcome::Failed, "toast-follow-failed", cx);
                        }
                    }
                    cx.notify();
                })
                .ok();
            }
        });
        self.follows.insert(id, task);
    }

    /// Marks the account `id` as followed or not and counts the listener among its followers to
    /// match, unless the page shows another account or says so already.
    fn set_followed(&mut self, id: &str, followed: bool) {
        if self.id.as_deref() != Some(id) {
            return;
        }
        if let Some(user) = self.user.as_mut() {
            follow(Arc::make_mut(user), followed);
        }
    }

    fn adopt_mosaics(&mut self) -> Vec<(ItemId, u32)> {
        let Some(user) = self.user.as_mut() else {
            return Vec::new();
        };

        let cache = mosaic::cache();
        let mut wanted = Vec::new();
        for playlist in playlists(Arc::make_mut(user)) {
            if playlist
                .cover
                .as_deref()
                .is_some_and(|cover| cache.available(cover))
            {
                continue;
            }
            playlist.cover = cache.cached(&playlist.id, playlist.track_count);
            if playlist.cover.is_none() {
                wanted.push((playlist.id.clone(), playlist.track_count));
            }
        }

        wanted
    }

    fn build_mosaics(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<_> = self
            .adopt_mosaics()
            .into_iter()
            .filter(|(id, _)| !self.mosaics.contains_key(id))
            .collect();
        let Some(client) = self.session.read(cx).client() else {
            return;
        };
        self.mosaics.extend(mosaic::fetch_covers(
            &self.io,
            client,
            wanted,
            None,
            |this| &mut this.mosaics,
            Self::paint_mosaic,
            cx,
        ));
    }

    fn paint_mosaic(
        &mut self,
        id: ItemId,
        stamp: u32,
        covers: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if covers.len() < mosaic::TILES {
            self.mosaics.remove(&id);
            return;
        }

        let task = mosaic::paint(
            &self.io,
            id.clone(),
            stamp,
            covers,
            |this| &mut this.mosaics,
            Self::set_playlist_cover,
            cx,
        );
        self.mosaics.insert(id, task);
    }

    /// Puts `cover` on the playlist `id` on every shelf it stands on.
    fn set_playlist_cover(&mut self, id: &ItemId, cover: String) {
        let Some(user) = self.user.as_mut() else {
            return;
        };
        for playlist in playlists(Arc::make_mut(user)).filter(|playlist| playlist.id == *id) {
            playlist.cover = Some(cover.clone());
        }
    }

    fn clear(&mut self) {
        self.task = None;
        self.mosaics.clear();
        if let Some(request) = self.request.take() {
            request.abort();
        }
        self.id = None;
        self.user = None;
        self.loading = false;
        self.error = None;
    }
}

/// Every playlist on the page, whichever shelf holds it.
fn playlists(user: &mut UserDetail) -> impl Iterator<Item = &mut Playlist> {
    user.shelves
        .iter_mut()
        .flat_map(|shelf| &mut shelf.items)
        .filter_map(|item| match item {
            GenreItem::Playlist(playlist) => Some(playlist),
            _ => None,
        })
}

/// Marks `user` as followed or not, one follower more or fewer. Nothing is counted twice when it
/// is marked so already.
fn follow(user: &mut UserDetail, followed: bool) {
    if user.followed.replace(followed) == Some(followed) {
        return;
    }
    user.followers = user.followers.map(|count| match followed {
        true => count + 1,
        false => count.saturating_sub(1),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_follow_counts_once_and_a_refusal_takes_it_back() {
        let mut user = UserDetail {
            followers: Some(7),
            followed: Some(false),
            ..UserDetail::default()
        };

        follow(&mut user, true);
        follow(&mut user, true);
        assert_eq!((user.followed, user.followers), (Some(true), Some(8)));

        follow(&mut user, false);
        assert_eq!((user.followed, user.followers), (Some(false), Some(7)));
    }
}
