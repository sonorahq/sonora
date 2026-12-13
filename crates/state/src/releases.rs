use std::collections::{HashMap, HashSet};
use std::mem::DropGuard;
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use futures::StreamExt as _;
use gpui::{Context, Entity, Task};
use jiff::{Span, Timestamp, civil::Date, tz::TimeZone};
use music::features::NewReleases;
use music::{Album, ArtistCatalogue, ArtistRef, ItemId, ReleaseDate, ReleaseType, SavedArtist};
use serde::{Deserialize, Serialize};
use tokio::task::AbortHandle;

use crate::{Io, Library, LibraryEvent, Session, SessionEvent, SessionState, Shelf, join};

/// How many batches of artists are asked for at once. The provider decides how it reads one batch,
/// so this stays low enough that neither Spotify nor Apple sees a burst.
const AT_ONCE: usize = 2;
/// How many artists one provider call reads. Spotify answers a batch in a few metadata requests,
/// and the feed is merged and redrawn as each batch lands.
const BATCH: usize = 8;
/// How long an artist's stored releases are reused before they are asked for again. Refresh
/// asks past it.
const KEEP: Duration = Duration::from_secs(12 * 60 * 60);
const MONTHS_PER_LOAD: i32 = 6;
/// How many of the newest releases are stored apart from the feed, for a shelf that shows them
/// without reading it.
const LATEST: usize = 20;

/// The kinds of release the feed can be filtered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReleaseKind {
    Album,
    /// Singles and EPs, which providers file together.
    Single,
    Compilation,
    /// A release by someone else that a followed artist guests on.
    AppearsOn,
}

impl ReleaseKind {
    /// Every kind, in the order the filter lists them.
    pub const ALL: [Self; 4] = [
        Self::Album,
        Self::Single,
        Self::Compilation,
        Self::AppearsOn,
    ];

    /// The kind of an artist's own release.
    fn of(release_type: ReleaseType) -> Self {
        match release_type {
            ReleaseType::Single | ReleaseType::Ep => Self::Single,
            ReleaseType::Compilation => Self::Compilation,
            ReleaseType::Album | ReleaseType::Audiobook | ReleaseType::Podcast => Self::Album,
        }
    }
}

/// One release in the feed, with the day it came out as `YYYY-MM-DD`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRelease {
    pub album: Album,
    pub kind: ReleaseKind,
    pub day: ReleaseDate,
}

/// The stretch of time a group of the feed's releases came out in, seen from today. Weeks
/// start on Monday.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReleasePeriod {
    ThisWeek,
    LastWeek,
    /// A calendar month before last week, or the part of the current month before it.
    Month {
        year: i16,
        month: i8,
    },
}

/// The releases that came out in one period, as indices into the feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseGroup {
    pub period: ReleasePeriod,
    pub releases: Vec<usize>,
}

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

/// One artist's releases as `cache.sqlite` keeps them. Only releases from `since` onwards are
/// kept, so a wider window reads the artist again.
#[derive(Serialize, Deserialize)]
struct Stored {
    saved: u64,
    /// The cutoff as `YYYY-MM-DD`.
    since: String,
    /// Whether the artist has releases before `since`.
    older: bool,
    /// Whether appearances were read.
    appearances: bool,
    albums: Vec<Album>,
    appears_on: Vec<Album>,
}

/// The newest releases of a feed as `cache.sqlite` keeps them.
#[derive(Serialize, Deserialize)]
struct Newest {
    saved: u64,
    albums: Vec<Album>,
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

/// The newest releases stored for `account` on the provider `slug`, or `None` when none were
/// stored or they cannot be read. This blocks on sqlite.
fn newest(cache: &storage::Cache, slug: &str, account: &str) -> Option<Newest> {
    let stored = cache.read(&newest_key(slug, account), |text| {
        serde_json::from_str::<Newest>(text).ok()
    });
    match stored {
        Ok(stored) => stored.flatten(),
        Err(error) => {
            log::warn!("releases: {error:#}");
            None
        }
    }
}

/// Stores the newest releases of the feed read from `started` on under `key`, unless a later
/// read stored its own already. This blocks on sqlite.
fn keep_newest(cache: &storage::Cache, key: &str, stored: Newest, started: i64) {
    let written = serde_json::to_string(&stored)
        .map_err(anyhow::Error::from)
        .and_then(|value| cache.write_newer(key, &value, started));
    if let Err(error) = written {
        log::warn!("releases: cannot store the newest releases: {error:#}");
    }
}

/// Where the newest releases of one account are kept. They come from the artists that
/// account follows, so another account on the same provider never reads them.
fn newest_key(slug: &str, account: &str) -> String {
    format!("releases-newest-v2/{slug}/{account}")
}

/// The id of the signed-in account, which what is stored for one listener is kept under.
pub(crate) fn account(session: &Session) -> Option<String> {
    match session.state() {
        SessionState::SignedIn(profile) => Some(profile.id.clone()),
        _ => None,
    }
}

/// Keeps confirmed edits visible until the provider's followed list catches up.
fn reconcile_follows(
    artists: &mut Vec<SavedArtist>,
    changes: &mut HashMap<ItemId, Option<SavedArtist>>,
) {
    if changes.is_empty() {
        return;
    }
    let listed: HashSet<&ItemId> = artists.iter().map(|artist| &artist.id).collect();
    changes.retain(|id, change| listed.contains(id) != change.is_some());
    artists.retain(|artist| !matches!(changes.get(&artist.id), Some(None)));
    artists.extend(changes.values().flatten().cloned());
}

fn today() -> Date {
    Timestamp::now()
        .to_zoned_datetime(TimeZone::system())
        .date()
}

/// Keeps each cutoff anchored to today, including when a shorter month clamps the day.
fn history(today: Date, months: i32) -> RangeInclusive<Date> {
    today.saturating_sub(Span::new().months(months))..=today
}

/// The releases of the given kinds, grouped by the period they came out in, newest first.
pub fn groups(releases: &[NewRelease], kinds: &HashSet<ReleaseKind>) -> Vec<ReleaseGroup> {
    grouped(releases, kinds, today())
}

/// `groups` as seen from `today`. The feed is already sorted newest first, so a period's
/// releases sit next to each other.
fn grouped(
    releases: &[NewRelease],
    kinds: &HashSet<ReleaseKind>,
    today: Date,
) -> Vec<ReleaseGroup> {
    let monday = today.saturating_sub(Span::new().days(today.weekday().to_monday_zero_offset()));
    let last_monday = monday.saturating_sub(Span::new().weeks(1));
    let mut groups: Vec<ReleaseGroup> = Vec::new();
    for (index, release) in releases.iter().enumerate() {
        if !kinds.contains(&release.kind) {
            continue;
        }
        let Some(day) = release.day.full_day() else {
            continue;
        };
        let period = match day {
            day if day >= monday => ReleasePeriod::ThisWeek,
            day if day >= last_monday => ReleasePeriod::LastWeek,
            day => ReleasePeriod::Month {
                year: day.year(),
                month: day.month(),
            },
        };
        match groups.last_mut() {
            Some(last) if last.period == period => last.releases.push(index),
            _ => groups.push(ReleaseGroup {
                period,
                releases: vec![index],
            }),
        }
    }
    groups
}

/// Merges the releases in the date window and reports whether any precede it. An artist's own
/// release wins over the same one listed as an appearance.
fn merge<'a>(
    gathered: impl Iterator<Item = &'a (SavedArtist, ArtistCatalogue)> + Clone,
    window: RangeInclusive<Date>,
) -> (Vec<NewRelease>, bool) {
    let mut placed = HashSet::new();
    let mut releases: Vec<NewRelease> = Vec::new();
    let mut has_older = false;
    let own = gathered.clone().flat_map(|(artist, catalogue)| {
        catalogue
            .albums
            .iter()
            .map(move |album| (artist, album, ReleaseKind::of(album.release_type)))
    });
    let guest = gathered.flat_map(|(artist, catalogue)| {
        catalogue
            .appears_on
            .iter()
            .map(move |album| (artist, album, ReleaseKind::AppearsOn))
    });
    for (artist, album, kind) in own.chain(guest) {
        if album.id.is_empty() {
            continue;
        }
        let Some(released) = album.release_date else {
            continue;
        };
        let Some(day) = released.full_day() else {
            continue;
        };
        if !placed.insert(&album.id) {
            continue;
        }
        has_older |= day < *window.start();
        if !window.contains(&day) {
            continue;
        }
        let credited = ArtistRef {
            name: artist.name.clone(),
            id: Some(artist.id.clone()),
            ..Default::default()
        };
        releases.push(NewRelease {
            album: album.clone().credit(&credited),
            kind,
            day: released,
        });
    }
    releases.sort_by(|left, right| {
        right
            .day
            .cmp(&left.day)
            .then_with(|| left.album.name.cmp(&right.album.name))
            .then_with(|| left.album.id.cmp(&right.album.id))
    });
    (releases, has_older)
}

/// One artist's releases, whether older ones exist, and when the provider gave them in Unix
/// seconds.
type Answer = (ArtistCatalogue, bool, u64);

/// What one feed read asks of each artist.
#[derive(Clone, Copy)]
struct Wanted {
    since: Date,
    appearances: bool,
    /// When the read started, so a slower older read never overwrites a newer stored answer.
    started: i64,
}

/// The releases of a batch of artists, in order, as the provider gives them, trimmed to the
/// window and stored for next time in one write.
async fn gather(
    releases: Arc<dyn NewReleases>,
    cache: storage::Cache,
    slug: &'static str,
    artists: Vec<SavedArtist>,
    wanted: Wanted,
) -> Result<Vec<(SavedArtist, Result<Answer>)>> {
    let ids: Vec<String> = artists.iter().map(|artist| artist.id.to_string()).collect();
    let read = releases
        .releases_since(&ids, wanted.since, wanted.appearances)
        .await;
    let mut answers: Vec<Option<Result<Answer>>> = artists.iter().map(|_| None).collect();
    let mut stored = Vec::new();
    match read {
        Ok(read) => {
            let saved = now();
            for ((artist, answer), slot) in artists.iter().zip(read).zip(&mut answers) {
                let answer = answer.map(|(catalogue, older)| {
                    let (catalogue, older) = within(catalogue, older, wanted);
                    (catalogue, older, saved)
                });
                if let Ok((catalogue, older, saved)) = &answer {
                    stored.push((
                        key(slug, artist),
                        Stored {
                            saved: *saved,
                            since: wanted.since.to_string(),
                            older: *older,
                            appearances: wanted.appearances,
                            albums: catalogue.albums.clone(),
                            appears_on: catalogue.appears_on.clone(),
                        },
                    ));
                }
                *slot = Some(answer);
            }
        }
        Err(error) => {
            let reason = format!("{error:#}");
            for slot in &mut answers {
                *slot = Some(Err(anyhow!(reason.clone())));
            }
        }
    }
    if !stored.is_empty() {
        tokio::task::spawn_blocking(move || remember(&cache, &stored, wanted.started))
            .await
            .ok();
    }

    Ok(artists
        .into_iter()
        .zip(answers)
        .map(|(artist, answer)| {
            let answer =
                answer.unwrap_or_else(|| Err(anyhow!("the provider gave no answer for an artist")));
            (artist, answer)
        })
        .collect())
}

/// What an artist's releases are stored under in `cache.sqlite`.
fn key(slug: &str, artist: &SavedArtist) -> String {
    format!("releases-v4/{slug}/{}", artist.id)
}

/// Keeps the releases from the cutoff onwards, since the feed has no place for the rest. Dropping
/// an older release flags the artist for a later, wider read.
fn within(catalogue: ArtistCatalogue, older: bool, wanted: Wanted) -> (ArtistCatalogue, bool) {
    let mut dropped = false;
    let mut keep = |album: &Album| {
        let day = album.release_date.and_then(ReleaseDate::full_day);
        dropped |= day.is_some_and(|day| day < wanted.since);
        day.is_some_and(|day| day >= wanted.since)
    };
    let ArtistCatalogue {
        mut albums,
        mut appears_on,
        ..
    } = catalogue;
    albums.retain(&mut keep);
    appears_on.retain(&mut keep);
    (
        ArtistCatalogue {
            albums,
            appears_on,
            ..ArtistCatalogue::default()
        },
        older || dropped,
    )
}

/// The releases stored under each of `keys`, in order, or `None` for one that is missing,
/// unreadable, older than `KEEP`, starts after the cutoff or lacks the appearances the read asks
/// for. They come out of one read, and it blocks on sqlite.
fn remembered(
    cache: &storage::Cache,
    keys: &[String],
    wanted: Wanted,
) -> Result<Vec<Option<Answer>>> {
    let stored = cache.read_all(keys, |text| serde_json::from_str::<Stored>(text).ok())?;
    let fresh = |stored: &Stored| {
        now().saturating_sub(stored.saved) < KEEP.as_secs()
            && stored
                .since
                .parse::<Date>()
                .is_ok_and(|since| since <= wanted.since)
            && (stored.appearances || !wanted.appearances)
    };
    Ok(stored
        .into_iter()
        .map(|stored| {
            let stored = stored.flatten().filter(fresh)?;
            Some((
                ArtistCatalogue {
                    albums: stored.albums,
                    appears_on: stored.appears_on,
                    ..ArtistCatalogue::default()
                },
                stored.older,
                stored.saved,
            ))
        })
        .collect())
}

/// Stores the releases of every artist in `stored` under its key, in one write. It blocks on
/// sqlite.
fn remember(cache: &storage::Cache, stored: &[(String, Stored)], started: i64) {
    let entries: Vec<(String, String)> = stored
        .iter()
        .filter_map(|(key, stored)| match serde_json::to_string(stored) {
            Ok(value) => Some((key.clone(), value)),
            Err(error) => {
                log::warn!("releases: cannot encode stored releases: {error:#}");
                None
            }
        })
        .collect();
    if let Err(error) = cache.write_all_newer(&entries, started) {
        log::warn!("releases: {error:#}");
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn album(id: &str, name: &str, date: &str, release_type: ReleaseType) -> Album {
        Album {
            id: ItemId::provider(id),
            name: name.to_owned(),
            release_date: ReleaseDate::parse(date),
            release_type,
            ..Default::default()
        }
    }

    fn artist(id: &str) -> SavedArtist {
        SavedArtist {
            id: ItemId::provider(id),
            name: id.to_uppercase(),
            ..Default::default()
        }
    }

    #[test]
    fn confirmed_follows_override_a_stale_provider_listing() {
        let mut changes = HashMap::from([
            (ItemId::provider("added"), Some(artist("added"))),
            (ItemId::provider("removed"), None),
        ]);
        let mut listed = vec![artist("removed")];
        reconcile_follows(&mut listed, &mut changes);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id.as_str(), "added");
        assert_eq!(changes.len(), 2);

        reconcile_follows(&mut listed, &mut changes);
        assert_eq!(listed.len(), 1);
        assert!(changes.is_empty());
    }

    fn ids(releases: &[NewRelease]) -> Vec<&str> {
        releases
            .iter()
            .map(|release| release.album.id.as_str())
            .collect()
    }

    #[test]
    fn a_day_needs_a_full_date() {
        let day_of = |value| ReleaseDate::parse(value).and_then(ReleaseDate::full_day);
        assert_eq!(day_of("2024-05-17"), Some(date(2024, 5, 17)));
        assert_eq!(day_of("2024-05-17T00:00:00Z"), Some(date(2024, 5, 17)));
        assert_eq!(day_of("2024"), None);
        assert_eq!(day_of("2024-05"), None);
        assert_eq!(day_of(""), None);
        assert_eq!(day_of("2024-13-01"), None);
        assert_eq!(day_of("2024-05-00"), None);
        assert_eq!(day_of("2024-02-30"), None);
        assert_eq!(day_of("May 17, 2024"), None);
    }

    #[test]
    fn the_feed_runs_newest_first_and_by_name_within_a_day() {
        let gathered = [
            (
                artist("a"),
                ArtistCatalogue {
                    albums: vec![
                        album("old", "Old", "2020-01-01", ReleaseType::Album),
                        album("zed", "Zed", "2024-05-17", ReleaseType::Single),
                        album("earlier", "Earlier", "2024-05-16", ReleaseType::Single),
                        album("future", "Future", "2024-11-18", ReleaseType::Album),
                    ],
                    ..Default::default()
                },
            ),
            (
                artist("b"),
                ArtistCatalogue {
                    albums: vec![album("abc", "Abc", "2024-05-17", ReleaseType::Album)],
                    ..Default::default()
                },
            ),
        ];

        let today = date(2024, 11, 17);
        let (recent, has_older) = merge(gathered.iter(), history(today, MONTHS_PER_LOAD));
        assert_eq!(ids(&recent), ["abc", "zed"]);
        assert!(has_older);
        let (earlier, has_older) = merge(gathered.iter(), history(today, 2 * MONTHS_PER_LOAD));
        assert_eq!(ids(&earlier), ["abc", "zed", "earlier"]);
        assert!(has_older);
        let (empty, has_older) =
            merge(gathered.iter(), history(date(2025, 5, 19), MONTHS_PER_LOAD));
        assert!(empty.is_empty());
        assert!(has_older);
        let (all, has_older) = merge(gathered.iter(), history(today, 60));
        assert_eq!(ids(&all), ["abc", "zed", "earlier", "old"]);
        assert!(!has_older);
        let month_end = date(2024, 8, 31);
        assert_eq!(*history(month_end, 6).start(), date(2024, 2, 29));
        assert_eq!(*history(month_end, 12).start(), date(2023, 8, 31));
    }

    #[test]
    fn a_release_without_a_full_date_is_left_out() {
        let gathered = [(
            artist("a"),
            ArtistCatalogue {
                albums: vec![
                    album("year", "Year", "2005", ReleaseType::Album),
                    album("day", "Day", "2005-03-01", ReleaseType::Album),
                ],
                ..Default::default()
            },
        )];

        let (releases, _) = merge(gathered.iter(), Date::MIN..=Date::MAX);
        assert_eq!(ids(&releases), ["day"]);
    }

    #[test]
    fn a_shared_release_is_listed_once_and_as_its_own_artists() {
        let shared = album("duet", "Duet", "2024-01-01", ReleaseType::Single);
        let gathered = [
            (
                artist("guest"),
                ArtistCatalogue {
                    appears_on: vec![shared.clone()],
                    ..Default::default()
                },
            ),
            (
                artist("host"),
                ArtistCatalogue {
                    albums: vec![shared],
                    ..Default::default()
                },
            ),
        ];

        let (releases, _) = merge(gathered.iter(), Date::MIN..=Date::MAX);
        assert_eq!(ids(&releases), ["duet"]);
        assert_eq!(releases[0].kind, ReleaseKind::Single);
        assert_eq!(releases[0].album.artists, "HOST");
    }

    #[test]
    fn eps_count_as_singles() {
        assert_eq!(ReleaseKind::of(ReleaseType::Ep), ReleaseKind::Single);
        assert_eq!(
            ReleaseKind::of(ReleaseType::Compilation),
            ReleaseKind::Compilation
        );
    }

    #[test]
    fn groups_split_at_monday_and_by_month_before_last_week() {
        let gathered = [(
            artist("a"),
            ArtistCatalogue {
                albums: vec![
                    album("sunday", "Sunday", "2024-11-17", ReleaseType::Single),
                    album("monday", "Monday", "2024-11-11", ReleaseType::Album),
                    album("friday", "Friday", "2024-11-08", ReleaseType::Single),
                    album(
                        "sunday-before",
                        "Sunday before",
                        "2024-11-03",
                        ReleaseType::Album,
                    ),
                    album("first", "First", "2024-11-01", ReleaseType::Compilation),
                    album("october", "October", "2024-10-25", ReleaseType::Single),
                ],
                ..Default::default()
            },
        )];
        let (releases, _) = merge(gathered.iter(), Date::MIN..=Date::MAX);
        // 2024-11-17 is a Sunday, so this week began on the 11th and last week on the 4th.
        let today = date(2024, 11, 17);
        let shape = |kinds: &HashSet<ReleaseKind>| {
            grouped(&releases, kinds, today)
                .into_iter()
                .map(|group| {
                    let ids: Vec<_> = group
                        .releases
                        .iter()
                        .map(|&index| releases[index].album.id.as_str().to_owned())
                        .collect();
                    (group.period, ids)
                })
                .collect::<Vec<_>>()
        };
        let november = ReleasePeriod::Month {
            year: 2024,
            month: 11,
        };
        let october = ReleasePeriod::Month {
            year: 2024,
            month: 10,
        };

        let all: HashSet<_> = ReleaseKind::ALL.into_iter().collect();
        assert_eq!(
            shape(&all),
            [
                (
                    ReleasePeriod::ThisWeek,
                    vec!["sunday".to_owned(), "monday".to_owned()]
                ),
                (ReleasePeriod::LastWeek, vec!["friday".to_owned()]),
                (
                    november,
                    vec!["sunday-before".to_owned(), "first".to_owned()]
                ),
                (october, vec!["october".to_owned()]),
            ]
        );

        let singles: HashSet<_> = [ReleaseKind::Single].into_iter().collect();
        assert_eq!(
            shape(&singles),
            [
                (ReleasePeriod::ThisWeek, vec!["sunday".to_owned()]),
                (ReleasePeriod::LastWeek, vec!["friday".to_owned()]),
                (october, vec!["october".to_owned()]),
            ]
        );
    }
}
