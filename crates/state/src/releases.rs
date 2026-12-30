use std::collections::{HashMap, HashSet};
use std::mem::DropGuard;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use archive::releases::{
    Answer, KEEP, Newest, Wanted, gather, keep_newest, key, newest, newest_key, now, remembered,
};
use futures::StreamExt as _;
use gpui::{Context, Entity, Task};
use jiff::{Timestamp, civil::Date};
use logic::releases::{
    LATEST, MONTHS_PER_LOAD, NewRelease, ReleaseKind, history, merge, reconcile_follows, today,
};
use music::features::NewReleases;
use music::{Album, ArtistCatalogue, ItemId, SavedArtist};
use tokio::task::AbortHandle;

use crate::session::AccountRemoved;
use crate::{Io, Library, LibraryEvent, Session, SessionEvent, SessionState, Shelf, join};

/// How many batches of artists are asked for at once. The provider decides how it reads one batch,
/// so this stays low enough that neither Spotify nor Apple sees a burst.
const AT_ONCE: usize = 2;
/// How many artists one provider call reads. Spotify answers a batch in a few metadata requests,
/// and the feed is merged and redrawn as each batch lands.
const BATCH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleasesState {
    /// Nothing asked for yet, or signed out.
    Idle,
    Loading,
    Ready,
    Failed,
    Offline,
    Unsupported,
}

/// The releases of every artist the user follows, newest first. Nothing is fetched until a
/// screen calls `load`. Each artist's releases are stored in `cache.sqlite` for `KEEP`, so a
/// later launch asks the provider only for the artists whose releases went stale.
pub struct Releases {
    session: Entity<Session>,
    io: Io,
    cache: storage::Cache,
    state: ReleasesState,
    /// Whether a screen has asked for the feed, so a sign-in knows to fetch it again.
    wanted: bool,
    /// The latest answer from each artist that has been loaded.
    gathered: HashMap<ItemId, (SavedArtist, ArtistCatalogue)>,
    /// Artists for whom the provider still has unread releases.
    older: HashMap<ItemId, SavedArtist>,
    releases: Rc<Vec<NewRelease>>,
    today: Date,
    /// When the last listing of followed artists or the oldest answer since then came from the
    /// provider, in Unix seconds, so a later visit reads the feed again once it is older than
    /// `KEEP`.
    oldest: Option<u64>,
    months: i32,
    has_older: bool,
    failed: HashMap<ItemId, SavedArtist>,
    /// Whether the last listing of followed artists failed, so a retry lists them again before
    /// it trusts `failed`.
    listing_failed: bool,
    /// Whether the feed reads appearances on other artists' releases. They are most of what a
    /// provider lists for an artist, so they are read only once the listener shows them.
    appearances: bool,
    /// Confirmed changes the provider's listing has yet to reflect.
    follow_changes: HashMap<ItemId, Option<SavedArtist>>,
    /// How many followed artists have answered, and how many there are.
    progress: (usize, usize),
    error: Option<String>,
    task: Option<Task<()>>,
    /// The newest releases as the feed listed them when it was last read to its end, here
    /// before the feed is read and without reading it.
    latest: Rc<Vec<Album>>,
    /// When `latest` came from the provider, in Unix seconds.
    latest_saved: Option<u64>,
    /// Reads `latest` from `cache.sqlite`.
    peeking: Option<Task<()>>,
    /// Whether `peeking` has ended, so the age of `latest` is known.
    peeked: bool,
    /// The `cache.sqlite` key the signed-in account's newest releases live under, which a
    /// sign-out deletes. A provider may name two accounts alike, as Apple names each by its
    /// storefront, so what one account stored must not outlast its session.
    stored: Option<String>,
    /// Whether a shelf asked for `latest` to be kept fresh before its age was known.
    freshening: bool,
}

impl Releases {
    pub fn new(
        session: Entity<Session>,
        library: &Entity<Library>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            // A sign-in from offline comes without a sign-out first, so the newest releases
            // of whoever was signed in before go here too.
            SessionEvent::SignedIn => {
                this.follow_changes.clear();
                this.clear();
                this.drop_latest();
                this.stored = None;
                if this.wanted {
                    this.fetch(false, None, cx);
                }
                cx.notify();
            }
            SessionEvent::SignedOut => {
                this.follow_changes.clear();
                this.clear();
                this.drop_latest();
                this.forget_latest();
                cx.notify();
            }
            SessionEvent::WentOffline
                if matches!(this.state, ReleasesState::Loading | ReleasesState::Ready) =>
            {
                this.task = None;
                this.state = ReleasesState::Offline;
                this.update_feed();
                cx.notify();
            }
            SessionEvent::Reconnected if this.state == ReleasesState::Offline => {
                this.fetch(false, None, cx);
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();
        cx.subscribe(&session, |this, _, AccountRemoved(slug), _| {
            let (cache, kept) = (this.cache.clone(), newest_key(slug, ""));
            drop(this.io.spawn_blocking(move || {
                if let Err(error) = cache.forget(&kept) {
                    log::warn!("releases: cannot drop the newest releases: {error:#}");
                }
            }));
        })
        .detach();
        cx.subscribe(library, |this, _, event, cx| {
            let LibraryEvent::ArtistFollowed(artist, saved) = event else {
                return;
            };
            if Shelf::of(&artist.id) != Shelf::Streaming {
                return;
            }
            this.follow_changes
                .insert(artist.id.clone(), saved.then(|| artist.clone()));
            if this.wanted {
                this.fetch(false, None, cx);
            }
        })
        .detach();

        Self {
            session,
            io,
            cache: storage::Cache::standard(),
            state: ReleasesState::Idle,
            wanted: false,
            gathered: HashMap::new(),
            older: HashMap::new(),
            releases: Rc::new(Vec::new()),
            today: today(),
            oldest: None,
            months: MONTHS_PER_LOAD,
            has_older: false,
            failed: HashMap::new(),
            listing_failed: false,
            appearances: false,
            follow_changes: HashMap::new(),
            progress: (0, 0),
            error: None,
            task: None,
            latest: Rc::new(Vec::new()),
            latest_saved: None,
            peeking: None,
            peeked: false,
            stored: None,
            freshening: false,
        }
    }

    /// The newest releases the feed listed when it was last read to its end, which may be days
    /// ago, without the appearances on other artists' releases. Empty until `peek` has found
    /// stored ones or the feed has been read.
    pub fn latest(&self) -> Rc<Vec<Album>> {
        self.latest.clone()
    }

    /// Brings back the newest releases stored by the last read of the feed, without asking the
    /// provider for anything, so a shelf can show them while the feed waits for its own page.
    pub fn peek(&mut self, cx: &mut Context<Self>) {
        if self.peeking.is_some() || !self.latest.is_empty() {
            return;
        }
        let session = self.session.read(cx);
        if session.local_only()
            || !session
                .features_of(Shelf::Streaming)
                .has::<dyn NewReleases>()
        {
            return;
        }
        let (Some(slug), Some(account)) = (session.provider_slug(), account(session)) else {
            return;
        };

        self.stored = Some(newest_key(slug, &account));
        let cache = self.cache.clone();
        let read = self
            .io
            .spawn_blocking(move || newest(&cache, slug, &account));
        self.peeking = Some(cx.spawn(async move |this, cx| {
            let stored = read.await.ok().flatten();
            this.update(cx, |this, cx| {
                this.peeked = true;
                if let Some(stored) = stored
                    && this.latest_saved.is_none()
                {
                    this.latest = Rc::new(stored.albums);
                    this.latest_saved = Some(stored.saved);
                    cx.notify();
                }
                if this.freshening {
                    this.freshen(cx);
                }
            })
            .ok();
        }));
    }

    /// Reads the feed without a page asking for it, when the newest releases are older than
    /// `KEEP` or were never stored, so a shelf of them does not go stale between visits to
    /// the feed's own page. Called before `peek` has ended, it waits for the age that brings.
    pub fn freshen(&mut self, cx: &mut Context<Self>) {
        if !self.peeked && self.latest_saved.is_none() {
            self.freshening = true;
            return;
        }
        self.freshening = false;
        let fresh = self
            .latest_saved
            .is_some_and(|saved| now().saturating_sub(saved) < KEEP.as_secs());
        if !fresh {
            self.load(cx);
        }
    }

    pub fn state(&self) -> ReleasesState {
        self.state
    }

    /// The feed, newest first. Releases without a full date are left out, since a day-by-day
    /// list has nowhere to put them.
    pub fn releases(&self) -> Rc<Vec<NewRelease>> {
        self.releases.clone()
    }

    /// How many followed artists have answered so far, and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        self.progress
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_loading(&self) -> bool {
        self.state == ReleasesState::Loading
    }

    /// Whether a further six months can lead to older releases, even after an empty period.
    pub fn can_load_more(&self) -> bool {
        self.state == ReleasesState::Ready && (self.has_older || !self.older.is_empty())
    }

    /// Whether some artists still need a retry after the last load.
    pub fn is_incomplete(&self) -> bool {
        self.state == ReleasesState::Ready && !self.failed.is_empty()
    }

    /// Extends the visible feed by six calendar months, keeping the previous releases.
    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        if !self.can_load_more() {
            return;
        }
        self.months += MONTHS_PER_LOAD;
        if self.older.is_empty() {
            self.update_feed();
            cx.notify();
        } else {
            self.fetch(false, Some(self.older.values().cloned().collect()), cx);
        }
    }

    /// Retries the artists that failed while leaving the successful answers visible.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if self.is_loading() {
            return;
        }
        if self.failed.is_empty() {
            self.reload(cx);
        } else if self.listing_failed {
            self.fetch(true, None, cx);
        } else {
            self.fetch(true, Some(self.failed.values().cloned().collect()), cx);
        }
    }

    /// Starts reading appearances, which the feed skips until the listener shows them. A feed
    /// already asked for is read again, and stored answers without appearances are not reused.
    pub fn show_appearances(&mut self, cx: &mut Context<Self>) {
        if self.appearances {
            return;
        }
        self.appearances = true;
        if self.wanted && self.state != ReleasesState::Offline {
            self.fetch(false, None, cx);
        }
    }

    /// Fetches the feed unless it is loaded or loading, reusing what each artist stored. A feed
    /// older than `KEEP` or from an earlier day is read again.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.wanted = true;
        let stale = self.state == ReleasesState::Ready
            && (self.today != today()
                || self
                    .oldest
                    .is_some_and(|saved| now().saturating_sub(saved) >= KEEP.as_secs()));
        if !stale
            && matches!(
                self.state,
                ReleasesState::Loading
                    | ReleasesState::Ready
                    | ReleasesState::Offline
                    | ReleasesState::Unsupported
            )
        {
            return;
        }
        self.fetch(false, None, cx);
    }

    /// Drops the feed and asks the provider for every artist again, past what was stored.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.wanted = true;
        if self.state == ReleasesState::Offline {
            return;
        }
        self.clear();
        self.fetch(true, None, cx);
    }

    /// Reads releases `AT_ONCE` artists at a time, keeping earlier answers when extending the
    /// window. A `fresh` fetch skips the stored releases.
    fn fetch(&mut self, fresh: bool, artists: Option<Vec<SavedArtist>>, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        if session.local_only() {
            self.state = ReleasesState::Unsupported;
            cx.notify();
            return;
        }
        let Some(client) = session.client() else {
            if matches!(session.state(), SessionState::Offline(_)) {
                self.state = ReleasesState::Offline;
                cx.notify();
            }
            return;
        };
        let Some(releases) = session
            .features_of(Shelf::Streaming)
            .get::<dyn NewReleases>()
        else {
            self.state = ReleasesState::Unsupported;
            cx.notify();
            return;
        };
        let slug = session.provider_slug().unwrap_or("streaming");
        let listener = account(session);
        if let Some(account) = &listener {
            self.stored = Some(newest_key(slug, account));
        }

        let full_listing = artists.is_none();
        if full_listing {
            self.today = today();
        }
        let since = *history(self.today, self.months).start();
        let started = Timestamp::now().as_microsecond();
        self.state = ReleasesState::Loading;
        self.error = None;
        cx.notify();

        let io = self.io.clone();
        let cache = self.cache.clone();
        let newest_cache = self.cache.clone();
        let appearances = self.appearances;
        self.task = Some(cx.spawn(async move |this, cx| {
            let mut artists = match artists {
                Some(artists) => artists,
                None => {
                    let lister = client.clone();
                    let request = io.spawn(async move { lister.saved_artists().await });
                    let _abort = DropGuard::new(request.abort_handle(), |handle: AbortHandle| {
                        handle.abort()
                    });
                    let listed = join(request).await;
                    match this.update(cx, |_, cx| crate::settled(listed, cx)) {
                        Ok(Ok(artists)) => artists,
                        Ok(Err(reason)) => {
                            this.update(cx, |this, cx| {
                                this.state = ReleasesState::Failed;
                                this.listing_failed = true;
                                this.error = Some(reason);
                                cx.notify();
                            })
                            .ok();
                            return;
                        }
                        Err(_) => return,
                    }
                }
            };

            let kept = this.update(cx, |this, cx| {
                if full_listing {
                    this.listing_failed = false;
                    this.oldest = Some(now());
                    reconcile_follows(&mut artists, &mut this.follow_changes);
                    let followed: HashSet<_> =
                        artists.iter().map(|artist| artist.id.as_str()).collect();
                    let before = this.gathered.len();
                    this.gathered.retain(|id, _| followed.contains(id.as_str()));
                    this.older.retain(|id, _| followed.contains(id.as_str()));
                    this.failed.retain(|id, _| followed.contains(id.as_str()));
                    if this.gathered.len() != before {
                        this.update_feed();
                    }
                }
                this.progress = (0, artists.len());
                cx.notify();
            });
            if kept.is_err() {
                return;
            }

            let wanted = Wanted {
                since,
                appearances,
                started,
            };
            // What every artist stored comes out of one read and lands in one redraw, so a warm
            // cache merges the feed once rather than once per batch.
            let stored = match fresh {
                true => Vec::new(),
                false => {
                    let keys: Vec<_> = artists.iter().map(|artist| key(slug, artist)).collect();
                    let cache = cache.clone();
                    join(io.spawn_blocking(move || remembered(&cache, &keys, wanted)))
                        .await
                        .unwrap_or_else(|error| {
                            log::warn!("releases: {error:#}");
                            Vec::new()
                        })
                }
            };
            let mut stored = stored.into_iter();
            let mut known = Vec::new();
            let mut asking = Vec::new();
            for artist in artists {
                match stored.next().flatten() {
                    Some(answer) => known.push((artist, Ok(answer))),
                    None => asking.push(artist),
                }
            }
            if !known.is_empty() && this.update(cx, |this, cx| this.receive(known, cx)).is_err() {
                return;
            }

            let batches: Vec<Vec<SavedArtist>> = asking.chunks(BATCH).map(<[_]>::to_vec).collect();
            let mut answers = futures::stream::iter(batches)
                .map(|batch| {
                    let task = io.spawn(gather(
                        releases.clone(),
                        cache.clone(),
                        slug,
                        batch.clone(),
                        wanted,
                    ));
                    let abort =
                        DropGuard::new(task.abort_handle(), |handle: AbortHandle| handle.abort());
                    async move {
                        let _abort = abort;
                        match join(task).await {
                            Ok(answers) => answers,
                            Err(error) => {
                                let reason = format!("{error:#}");
                                batch
                                    .into_iter()
                                    .map(|artist| (artist, Err(anyhow!(reason.clone()))))
                                    .collect()
                            }
                        }
                    }
                })
                .buffer_unordered(AT_ONCE);

            while let Some(batch) = answers.next().await {
                if this.update(cx, |this, cx| this.receive(batch, cx)).is_err() {
                    return;
                }
            }

            let newest = this.update(cx, |this, cx| {
                this.update_feed();
                this.state = match this.gathered.is_empty() && !this.failed.is_empty() {
                    true => ReleasesState::Failed,
                    false => ReleasesState::Ready,
                };
                // Answers stored by an earlier read are as old as that read, so the newest
                // releases are no fresher than the oldest of them.
                let read = this.oldest.unwrap_or_else(now);
                // A read some artists failed shows only part of what is new. It never replaces
                // a whole read's releases, and it is neither stored nor counted as fresh, so
                // the next visit to Home reads again.
                let whole = this.failed.is_empty();
                if this.state == ReleasesState::Ready && (whole || this.latest.is_empty()) {
                    this.latest = Rc::new(
                        this.releases
                            .iter()
                            .filter(|release| release.kind != ReleaseKind::AppearsOn)
                            .take(LATEST)
                            .map(|release| release.album.clone())
                            .collect(),
                    );
                }
                let newest = (this.state == ReleasesState::Ready && whole).then(|| {
                    this.latest_saved = Some(read);
                    (this.latest.clone(), read)
                });
                cx.notify();
                newest
            });
            if let (Ok(Some((newest, read))), Some(account)) = (newest, listener) {
                let albums = newest.as_ref().clone();
                let key = newest_key(slug, &account);
                let stored = Newest {
                    saved: read,
                    albums,
                };
                io.spawn_blocking(move || keep_newest(&newest_cache, &key, stored, started))
                    .await
                    .ok();
            }
        }));
    }

    /// Takes in what a batch of artists answered and redraws the feed once for all of them.
    fn receive(&mut self, batch: Vec<(SavedArtist, Result<Answer>)>, cx: &mut Context<Self>) {
        let mut received_releases = false;
        for (artist, answer) in batch {
            self.progress.0 += 1;
            match answer {
                Ok((catalogue, has_older, saved)) => {
                    received_releases = true;
                    self.oldest = Some(self.oldest.map_or(saved, |oldest| oldest.min(saved)));
                    self.failed.remove(&artist.id);
                    if has_older {
                        self.older.insert(artist.id.clone(), artist.clone());
                    } else {
                        self.older.remove(&artist.id);
                    }
                    self.gathered.insert(artist.id.clone(), (artist, catalogue));
                }
                Err(error) => {
                    crate::noted(&error, cx);
                    log::warn!(
                        "releases: cannot list the releases of {}: {error:#}",
                        artist.id
                    );
                    self.error.get_or_insert_with(|| format!("{error:#}"));
                    self.failed.insert(artist.id.clone(), artist);
                }
            }
        }
        if received_releases {
            self.update_feed();
        }
        cx.notify();
    }

    fn update_feed(&mut self) {
        let (releases, has_older) = merge(self.gathered.values(), history(self.today, self.months));
        self.releases = Rc::new(releases);
        self.has_older = has_older;
    }

    /// Lets go of the newest releases held in memory and of the reads that bring them back.
    fn drop_latest(&mut self) {
        self.peeking = None;
        self.peeked = false;
        self.freshening = false;
        self.latest = Rc::new(Vec::new());
        self.latest_saved = None;
    }

    /// Deletes the newest releases the account that signed out stored, so an account the
    /// provider names alike never finds them.
    fn forget_latest(&mut self) {
        let Some(key) = self.stored.take() else {
            return;
        };
        let cache = self.cache.clone();
        drop(self.io.spawn_blocking(move || {
            if let Err(error) = cache.forget(&key) {
                log::warn!("releases: cannot forget the newest releases: {error:#}");
            }
        }));
    }

    fn clear(&mut self) {
        self.task = None;
        self.state = ReleasesState::Idle;
        self.gathered.clear();
        self.older.clear();
        self.releases = Rc::new(Vec::new());
        self.months = MONTHS_PER_LOAD;
        self.has_older = false;
        self.failed.clear();
        self.listing_failed = false;
        self.oldest = None;
        self.progress = (0, 0);
        self.error = None;
    }
}

/// The id of the signed-in account, which what is stored for one listener is kept under.
pub(crate) fn account(session: &Session) -> Option<String> {
    match session.state() {
        SessionState::SignedIn(profile) => Some(profile.id.clone()),
        _ => None,
    }
}
