//! The page of an account on the streaming provider: who it is, what it shows to everyone and
//! whether the listener follows it. The pages opened last are kept, so going back to one shows it
//! at once.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use gpui::{App, Context, Entity, EventEmitter, Task};
use logic::library::Shelf;
use logic::profile::{as_artist, follow};
use music::features::{AccountFollows, Circles, Profiles};
use music::{Contributor, GenreItem, ItemId, Playlist, UserDetail};
use tokio::task::AbortHandle;

use crate::recent::FRESH;
use crate::{
    Io, Library, LibraryEvent, Outcome, Recent, Session, SessionEvent, Toasts, join, mosaic,
};

/// How many pages are kept.
const KEPT: usize = 16;

/// The provider has confirmed that the listener follows the account by this id, or no longer does.
pub struct Followed(pub String);

impl EventEmitter<Followed> for Profile {}

/// A page and when it was read.
struct Kept {
    user: Arc<UserDetail>,
    read: Instant,
}

pub struct Profile {
    /// The account on show.
    id: Option<String>,
    pages: Recent<String, Kept>,
    /// Whether the page is asked for while nobody is signed in who could read it.
    waiting: bool,
    error: Option<String>,
    library: Entity<Library>,
    session: Entity<Session>,
    io: Io,
    task: Option<Task<()>>,
    /// The read of the page on show, for the first time or again behind the kept one.
    request: Option<AbortHandle>,
    mosaics: mosaic::Tasks,
    /// Follows on their way to the provider, by the account they are of. They outlive the page
    /// they were made on, and an account takes no other press until its last one lands.
    follows: HashMap<String, Task<()>>,
}

impl Profile {
    /// The pages of `session`'s provider. `library` keeps the followed artists, whom an account
    /// that puts out music is one of.
    pub fn new(
        library: Entity<Library>,
        session: Entity<Session>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&library, |this, _, event, cx| {
            let LibraryEvent::ArtistFollowed(artist, followed) = event else {
                return;
            };
            if this
                .user()
                .is_some_and(|user| user.artist.as_ref() == Some(&artist.id))
            {
                this.stop_reading();
            }
            for page in this.pages.values_mut() {
                if page.user.artist.as_ref() == Some(&artist.id) {
                    follow(Arc::make_mut(&mut page.user), *followed);
                    cx.emit(Followed(page.user.who.id.clone()));
                }
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn => {
                this.pages.clear();
                if let Some(id) = this.id.clone() {
                    this.close();
                    this.open(&id, cx);
                }
            }
            SessionEvent::SignedOut => {
                // the page may still be open, so the next sign-in reads it again
                let id = this.id.take();
                this.close();
                this.pages.clear();
                this.waiting = id.is_some();
                this.id = id;
                this.follows.clear();
                cx.notify();
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();

        Self {
            id: None,
            pages: Recent::new(KEPT),
            waiting: false,
            error: None,
            library,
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
        Some(&*self.pages.get(self.id.as_ref()?)?.user)
    }

    /// Who the account `id` is, as far as a kept page tells.
    pub(crate) fn known(&self, id: &str) -> Option<&Contributor> {
        Some(&self.pages.get(id)?.user.who)
    }

    /// Whether the page is on its way with nothing to show meanwhile, also while it waits for a
    /// sign-in.
    pub fn is_loading(&self) -> bool {
        self.waiting || (self.request.is_some() && self.user().is_none())
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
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

    /// Shows the page of the account `id`. A kept one is up at once and is read again behind that
    /// once it is older than `FRESH`.
    pub fn open(&mut self, id: &str, cx: &mut Context<Self>) {
        let same = self.id.as_deref() == Some(id);
        if same && self.request.is_some() {
            return;
        }
        let id = id.to_owned();
        let fresh = self
            .pages
            .get(&id)
            .is_some_and(|page| page.read.elapsed() < FRESH);
        if same && fresh {
            return;
        }

        if !same {
            self.close();
        }
        self.id = Some(id.clone());
        self.waiting = false;
        self.error = None;
        // the page on show is the last one to be let go of
        if let Some(page) = self.pages.remove(&id) {
            self.pages.put(id.clone(), page);
        }
        self.build_mosaics(cx);
        cx.notify();
        // a read beside a follow on its way could bring back what was before it
        if fresh || (self.user().is_some() && self.follows.contains_key(&id)) {
            return;
        }

        let Some(profiles) = self.features(cx).get::<dyn Profiles>() else {
            // without anyone signed in the page waits, since the sign-in opens it again
            let session = self.session.read(cx);
            match session.client().is_some() || session.local_only() {
                true => self.error = Some("the provider keeps no account pages".to_owned()),
                false => self.waiting = true,
            }
            return;
        };

        let request = self.io.spawn({
            let id = id.clone();
            async move { profiles.user(&id).await }
        });
        self.request = Some(request.abort_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let loaded = join(request).await;

            this.update(cx, |this, cx| {
                this.request = None;
                match crate::settled(loaded, cx) {
                    Ok(user) => {
                        let page = Kept {
                            user: Arc::new(user),
                            read: Instant::now(),
                        };
                        this.pages.put(id, page);
                        // covers on their way are for the playlists as they were
                        this.mosaics.clear();
                        this.build_mosaics(cx);
                    }
                    Err(reason) => {
                        log::warn!("profile: cannot read an account: {reason}");
                        // a kept page stays up without its news
                        this.error = this.user().is_none().then_some(reason);
                    }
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
        self.close();
        self.pages.remove(&id);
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

        // a read that set out before the press would bring back what was
        self.stop_reading();
        let artist = self.user().and_then(as_artist);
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
                        Ok(()) => {
                            this.set_followed(&id, !was);
                            if let Some(artist) = artist {
                                this.library.update(cx, |library, cx| {
                                    library.artist_followed(artist, !was, cx);
                                });
                            }
                            cx.emit(Followed(id));
                        }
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
    /// match, unless its page is no longer kept or says so already.
    fn set_followed(&mut self, id: &str, followed: bool) {
        if let Some(page) = self.pages.get_mut(id) {
            follow(Arc::make_mut(&mut page.user), followed);
        }
    }

    /// The account on show, to change.
    fn shown(&mut self) -> Option<&mut UserDetail> {
        let page = self.pages.get_mut(self.id.as_ref()?)?;
        Some(Arc::make_mut(&mut page.user))
    }

    fn adopt_mosaics(&mut self) -> Vec<(ItemId, u32)> {
        let Some(user) = self.shown() else {
            return Vec::new();
        };

        let cache = mosaic::cache();
        let mut wanted = Vec::new();
        for playlist in playlists(user) {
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
        let Some(user) = self.shown() else {
            return;
        };
        for playlist in playlists(user).filter(|playlist| playlist.id == *id) {
            playlist.cover = Some(cover.clone());
        }
    }

    /// Stops reading the page on show.
    fn stop_reading(&mut self) {
        self.task = None;
        if let Some(request) = self.request.take() {
            request.abort();
        }
    }

    /// Leaves the page on show, which stays kept.
    fn close(&mut self) {
        self.stop_reading();
        self.mosaics.clear();
        self.id = None;
        self.waiting = false;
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
