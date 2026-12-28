//! The new releases of the artists an account follows, read, stored and grouped by the rules and
//! figures of `logic::releases`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Result, anyhow};
use futures::StreamExt as _;
use jiff::Timestamp;
use jiff::civil::Date;
use logic::releases::{
    self, LATEST, MONTHS_PER_LOAD, NewRelease, ReleaseKind, grouped, history, merge,
    reconcile_follows, today,
};
use music::features::NewReleases;
use music::{Album, ArtistCatalogue, ItemId, ReleaseDate, SavedArtist};
use serde::{Deserialize, Serialize};

use crate::covers::Covers;
use crate::library::{Covered, now};
use crate::session::Signed;
use crate::{CoreError, Sonora};

/// How many batches of artists are asked for at once, low enough that no provider sees a burst.
const AT_ONCE: usize = 2;
/// How many artists one provider call reads.
const BATCH: usize = 8;
/// How long an artist's stored releases are reused before they are asked for again.
const KEEP: Duration = Duration::from_secs(12 * 60 * 60);

/// The kinds of release the feed can be filtered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ReleaseFilter {
    Albums,
    /// Singles and EPs, which providers file together.
    Singles,
    Compilations,
    /// A release by someone else that a followed artist guests on.
    AppearsOn,
}

impl From<ReleaseFilter> for ReleaseKind {
    fn from(filter: ReleaseFilter) -> Self {
        match filter {
            ReleaseFilter::Albums => Self::Album,
            ReleaseFilter::Singles => Self::Single,
            ReleaseFilter::Compilations => Self::Compilation,
            ReleaseFilter::AppearsOn => Self::AppearsOn,
        }
    }
}

/// The stretch of time a group of releases came out in, seen from today. Weeks start on Monday.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ReleasePeriod {
    ThisWeek,
    LastWeek,
    /// A calendar month before last week, or the part of the current month before it.
    Month {
        year: i16,
        month: i8,
    },
}

impl From<releases::ReleasePeriod> for ReleasePeriod {
    fn from(period: releases::ReleasePeriod) -> Self {
        match period {
            releases::ReleasePeriod::ThisWeek => Self::ThisWeek,
            releases::ReleasePeriod::LastWeek => Self::LastWeek,
            releases::ReleasePeriod::Month { year, month } => Self::Month { year, month },
        }
    }
}

/// The releases that came out in one period, newest first.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ReleaseGroup {
    pub period: ReleasePeriod,
    pub releases: Vec<crate::Album>,
}

/// The feed as far as it is read.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct ReleaseFeed {
    pub groups: Vec<ReleaseGroup>,
    /// False when the account's service has no such feed, as for a guest.
    pub supported: bool,
    pub loading: bool,
    /// Whether anything came out in the period at all, whatever kinds are chosen.
    pub any: bool,
    /// How many followed artists have answered, and how many there are.
    pub answered: u32,
    pub followed: u32,
    /// Whether a further six months can lead to older releases.
    pub more: bool,
    /// Whether some artists did not answer, so the feed is not whole.
    pub incomplete: bool,
}

/// What a page asks of the feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReleaseStep {
    /// Fills the feed, reusing what is not half a day old.
    Open,
    /// Asks for every artist again.
    Refresh,
    /// Extends the feed by six months.
    Older,
    /// Asks again for the artists that did not answer.
    Retry,
    /// Also reads the releases that followed artists guest on.
    Appearances,
}

/// Hears that the feed changed, so the page asks for it again. Called from a background thread.
#[uniffi::export(with_foreign)]
pub trait ReleaseListener: Send + Sync {
    fn changed(&self);
}

/// The feed of one session of an account.
struct Feed {
    signed: Arc<Signed>,
    held: Mutex<Held>,
    /// Lets one read run at a time.
    turn: tokio::sync::Mutex<()>,
    /// Set once the account signed out, after which a read under way stores nothing. The feeds of
    /// every session of an account share it.
    left: Arc<AtomicBool>,
}

struct Held {
    /// The latest answer from each artist that has been loaded.
    gathered: HashMap<ItemId, (SavedArtist, ArtistCatalogue)>,
    /// Artists for whom the provider still has unread releases.
    older: HashMap<ItemId, SavedArtist>,
    failed: HashMap<ItemId, SavedArtist>,
    /// Whether the last listing of followed artists failed, so a retry lists them again.
    listing_failed: bool,
    releases: Vec<NewRelease>,
    has_older: bool,
    today: Date,
    months: i32,
    /// When the oldest answer of the feed came from the provider, in seconds since 1970.
    oldest: Option<i64>,
    /// Whether appearances are read. They are most of what a provider lists for an artist.
    appearances: bool,
    /// Follows the provider's own listing may not reflect yet.
    follows: HashMap<ItemId, Option<SavedArtist>>,
    /// Whether a follow changed since the feed was read.
    unsettled: bool,
    progress: (usize, usize),
    ready: bool,
    loading: bool,
    /// The newest releases as the feed listed them when it was last read whole.
    latest: Option<Vec<Album>>,
    latest_saved: Option<i64>,
    listener: Option<Arc<dyn ReleaseListener>>,
}

impl Default for Held {
    fn default() -> Self {
        Self {
            gathered: HashMap::new(),
            older: HashMap::new(),
            failed: HashMap::new(),
            listing_failed: false,
            releases: Vec::new(),
            has_older: false,
            today: today(),
            months: MONTHS_PER_LOAD,
            oldest: None,
            appearances: false,
            follows: HashMap::new(),
            unsettled: false,
            progress: (0, 0),
            ready: false,
            loading: false,
            latest: None,
            latest_saved: None,
            listener: None,
        }
    }
}

impl Held {
    fn merge(&mut self) {
        let window = history(self.today, self.months);
        (self.releases, self.has_older) = merge(self.gathered.values(), window);
    }

    fn stale(&self) -> bool {
        self.unsettled || self.today != today() || self.oldest.is_some_and(aged)
    }
}

/// Whether something saved at `saved` is too old to be reused.
fn aged(saved: i64) -> bool {
    now().saturating_sub(saved) >= KEEP.as_secs() as i64
}

impl Feed {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `write`, which stores something of this feed, unless the account signed out.
    fn store(&self, cache: &storage::Cache, slug: &str, write: impl FnOnce()) {
        if self.left.load(Ordering::SeqCst) {
            return;
        }
        write();
        // A sign-out that came during the write forgot too early.
        if self.left.load(Ordering::SeqCst) {
            drop_stored(cache, slug);
        }
    }

    fn changed(&self) {
        let listener = self.held().listener.clone();
        if let Some(listener) = listener {
            listener.changed();
        }
    }
}

/// Deletes everything stored of the feed of `slug`. This blocks on sqlite.
fn drop_stored(cache: &storage::Cache, slug: &str) {
    for prefix in [newest_key(slug), format!("releases-v4/{slug}/")] {
        if let Err(error) = cache.forget(&prefix) {
            log::warn!("releases: cannot forget the releases of {slug}: {error:#}");
        }
    }
}

/// The feeds of every account, by slug.
pub(crate) struct Feeds {
    cache: storage::Cache,
    covers: Arc<Covers>,
    feeds: Mutex<HashMap<String, Arc<Feed>>>,
}

impl Feeds {
    pub fn new(cache: storage::Cache, covers: Arc<Covers>) -> Self {
        Self {
            cache,
            covers,
            feeds: Mutex::default(),
        }
    }

    fn feed(&self, slug: &str, signed: &Arc<Signed>) -> Arc<Feed> {
        let mut feeds = self.feeds.lock().unwrap_or_else(PoisonError::into_inner);
        let former = feeds.get(slug);
        if let Some(feed) = former
            && Arc::ptr_eq(&feed.signed, signed)
        {
            return feed.clone();
        }
        let left = former.map(|feed| feed.left.clone()).unwrap_or_default();
        let feed = Arc::new(Feed {
            signed: signed.clone(),
            held: Mutex::default(),
            turn: tokio::sync::Mutex::default(),
            left,
        });
        feeds.insert(slug.to_owned(), feed.clone());
        feed
    }

    /// Drops the feed of an account and what was stored of it.
    pub fn forget(&self, slug: &str) {
        if let Some(feed) = self
            .feeds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(slug)
        {
            feed.left.store(true, Ordering::SeqCst);
        }
        drop_stored(&self.cache, slug);
    }

    /// Notes that an artist is followed or no longer is, which the next look at the feed reads.
    pub fn follow(&self, slug: &str, signed: &Arc<Signed>, id: &str, artist: Option<SavedArtist>) {
        let feed = self.feed(slug, signed);
        let mut held = feed.held();
        held.follows.insert(ItemId::provider(id), artist);
        held.unsettled = true;
    }

    /// The newest releases the last read of the feed found, without asking the provider.
    pub async fn latest(&self, slug: &str, signed: &Arc<Signed>) -> Vec<Album> {
        if !signed.features.has::<dyn NewReleases>() {
            return Vec::new();
        }
        let feed = self.feed(slug, signed);
        if let Some(latest) = feed.held().latest.clone() {
            return latest;
        }
        let (cache, covers, owner) = (self.cache.clone(), self.covers.clone(), slug.to_owned());
        let stored = tokio::task::spawn_blocking(move || newest(&cache, &covers, &owner))
            .await
            .ok()
            .flatten();
        let mut held = feed.held();
        if held.latest.is_none() {
            held.latest_saved = stored.as_ref().map(|stored| stored.saved);
            held.latest = Some(stored.map(|stored| stored.albums).unwrap_or_default());
        }
        held.latest.clone().unwrap_or_default()
    }

    /// Reads the feed when its newest releases are half a day old or were never stored, and
    /// answers with them. Nothing comes back when they were fresh.
    pub async fn freshen(&self, slug: &str, signed: &Arc<Signed>) -> Option<Vec<Album>> {
        if !signed.features.has::<dyn NewReleases>() {
            return None;
        }
        self.latest(slug, signed).await;
        let feed = self.feed(slug, signed);
        let (saved, unsettled) = {
            let held = feed.held();
            (held.latest_saved, held.unsettled)
        };
        if saved.is_some_and(|saved| !aged(saved)) && !unsettled {
            return None;
        }
        self.read(slug, signed, ReleaseStep::Open)
            .await
            .inspect_err(|error| log::warn!("releases: the feed did not load: {error:#}"))
            .ok()?;
        feed.held().latest.clone()
    }

    /// Takes one step with the feed and returns when its read has ended. A service without such a
    /// feed answers at once. It fails when no artist answered.
    async fn read(&self, slug: &str, signed: &Arc<Signed>, step: ReleaseStep) -> Result<()> {
        let Some(releases) = signed.features.get::<dyn NewReleases>() else {
            return Ok(());
        };
        let feed = self.feed(slug, signed);
        let _turn = feed.turn.lock().await;
        let (artists, fresh) = {
            let mut held = feed.held();
            match step {
                ReleaseStep::Open if held.ready && !held.stale() => return Ok(()),
                ReleaseStep::Open => (None, false),
                ReleaseStep::Refresh => {
                    held.months = MONTHS_PER_LOAD;
                    (None, true)
                }
                ReleaseStep::Older => {
                    held.months += MONTHS_PER_LOAD;
                    if held.older.is_empty() {
                        held.merge();
                        drop(held);
                        feed.changed();
                        return Ok(());
                    }
                    (
                        Some(held.older.values().cloned().collect::<Vec<_>>()),
                        false,
                    )
                }
                ReleaseStep::Retry if held.failed.is_empty() || held.listing_failed => (None, true),
                ReleaseStep::Retry => (Some(held.failed.values().cloned().collect()), true),
                ReleaseStep::Appearances if held.appearances => return Ok(()),
                ReleaseStep::Appearances => {
                    held.appearances = true;
                    (None, false)
                }
            }
        };
        let loading = Loading::begin(&feed);
        let outcome = self.fetch(slug, &feed, releases, artists, fresh).await;
        drop(loading);
        outcome
    }

    async fn fetch(
        &self,
        slug: &str,
        feed: &Arc<Feed>,
        releases: Arc<dyn NewReleases>,
        artists: Option<Vec<SavedArtist>>,
        fresh: bool,
    ) -> Result<()> {
        let started = Timestamp::now().as_microsecond();
        let artists = match artists {
            Some(artists) => artists,
            None => {
                let mut artists = match feed.signed.api.saved_artists().await {
                    Ok(artists) => artists,
                    Err(error) => {
                        feed.held().listing_failed = true;
                        return Err(error);
                    }
                };
                let mut held = feed.held();
                let held = &mut *held;
                held.listing_failed = false;
                held.unsettled = false;
                held.today = today();
                held.oldest = Some(now());
                reconcile_follows(&mut artists, &mut held.follows);
                let followed: HashSet<_> =
                    artists.iter().map(|artist| artist.id.as_str()).collect();
                held.gathered.retain(|id, _| followed.contains(id.as_str()));
                held.older.retain(|id, _| followed.contains(id.as_str()));
                held.failed.retain(|id, _| followed.contains(id.as_str()));
                held.merge();
                artists
            }
        };
        let wanted = {
            let mut held = feed.held();
            held.progress = (0, artists.len());
            let since = *history(held.today, held.months).start();
            Wanted {
                since,
                appearances: held.appearances,
                started,
            }
        };
        feed.changed();

        // What every artist stored comes out of one read and lands at once.
        let stored = match fresh {
            true => Vec::new(),
            false => {
                let keys: Vec<_> = artists.iter().map(|artist| key(slug, artist)).collect();
                let (cache, covers, owner) =
                    (self.cache.clone(), self.covers.clone(), slug.to_owned());
                tokio::task::spawn_blocking(move || {
                    remembered(&cache, &covers, &owner, &keys, wanted)
                })
                .await
                .map_err(anyhow::Error::from)
                .flatten()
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
        if !known.is_empty() {
            receive(feed, known);
        }
        let batches: Vec<Vec<SavedArtist>> = asking.chunks(BATCH).map(<[_]>::to_vec).collect();
        let mut answers = futures::stream::iter(batches)
            .map(|batch| {
                gather(
                    releases.clone(),
                    feed,
                    &self.cache,
                    &self.covers,
                    slug,
                    batch,
                    wanted,
                )
            })
            .buffer_unordered(AT_ONCE);
        while let Some(batch) = answers.next().await {
            receive(feed, batch);
        }

        let newest = {
            let mut held = feed.held();
            held.merge();
            if held.gathered.is_empty() && !held.failed.is_empty() {
                return Err(anyhow!("no followed artist answered with releases"));
            }
            held.ready = true;
            // A read some artists failed shows only part of what is new, so it never replaces a
            // whole read's releases and is not stored.
            let whole = held.failed.is_empty();
            if whole || held.latest.as_ref().is_none_or(Vec::is_empty) {
                let own = held
                    .releases
                    .iter()
                    .filter(|release| release.kind != ReleaseKind::AppearsOn);
                held.latest = Some(
                    own.take(LATEST)
                        .map(|release| release.album.clone())
                        .collect(),
                );
            }
            whole.then(|| {
                let saved = held.oldest.unwrap_or_else(now);
                held.latest_saved = Some(saved);
                Newest {
                    saved,
                    albums: held.latest.clone().unwrap_or_default(),
                }
            })
        };
        if let Some(newest) = newest {
            let (cache, covers, owner) = (self.cache.clone(), self.covers.clone(), slug.to_owned());
            let feed = feed.clone();
            let write = move || {
                feed.store(&cache, &owner, || {
                    keep_newest(&cache, &covers, &owner, newest, started)
                });
            };
            tokio::task::spawn_blocking(write).await.ok();
        }
        Ok(())
    }
}

/// Marks the feed as loading while it lives.
struct Loading(Arc<Feed>);

impl Loading {
    fn begin(feed: &Arc<Feed>) -> Self {
        feed.held().loading = true;
        feed.changed();
        Self(feed.clone())
    }
}

impl Drop for Loading {
    fn drop(&mut self) {
        self.0.held().loading = false;
        self.0.changed();
    }
}

/// Takes in what a batch of artists answered.
fn receive(feed: &Feed, batch: Vec<(SavedArtist, Result<Answer>)>) {
    {
        let mut held = feed.held();
        for (artist, answer) in batch {
            held.progress.0 += 1;
            match answer {
                Ok((catalogue, has_older, saved)) => {
                    held.oldest = Some(held.oldest.map_or(saved, |oldest| oldest.min(saved)));
                    held.failed.remove(&artist.id);
                    match has_older {
                        true => held.older.insert(artist.id.clone(), artist.clone()),
                        false => held.older.remove(&artist.id),
                    };
                    held.gathered.insert(artist.id.clone(), (artist, catalogue));
                }
                Err(error) => {
                    log::warn!(
                        "releases: cannot list the releases of {}: {error:#}",
                        artist.id
                    );
                    held.failed.insert(artist.id.clone(), artist);
                }
            }
        }
        held.merge();
    }
    feed.changed();
}

/// One artist's releases as `cache.sqlite` keeps them. Only releases from `since` onwards are
/// kept, so a wider window reads the artist again.
#[derive(Serialize, Deserialize)]
struct Stored {
    saved: i64,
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
    saved: i64,
    albums: Vec<Album>,
}

/// The newest releases stored for the account `slug`, or `None` when none were
/// stored or they cannot be read. This blocks on sqlite.
fn newest(cache: &storage::Cache, covers: &Covers, slug: &str) -> Option<Newest> {
    let stored = cache.read(&newest_key(slug), |text| {
        serde_json::from_str::<Newest>(text).ok()
    });
    match stored {
        Ok(stored) => stored.flatten().map(|mut stored| {
            sign(covers, slug, &mut stored.albums);
            stored
        }),
        Err(error) => {
            log::warn!("releases: {error:#}");
            None
        }
    }
}

/// Stores the newest releases of the feed read from `started` on, unless a later
/// read stored its own already. This blocks on sqlite.
fn keep_newest(
    cache: &storage::Cache,
    covers: &Covers,
    slug: &str,
    mut stored: Newest,
    started: i64,
) {
    bare(covers, slug, &mut stored.albums);
    let written = serde_json::to_string(&stored)
        .map_err(anyhow::Error::from)
        .and_then(|value| cache.write_newer(&newest_key(slug), &value, started));
    if let Err(error) = written {
        log::warn!("releases: cannot store the newest releases: {error:#}");
    }
}

/// One artist's releases, whether older ones exist, and when the provider gave them in Unix
/// seconds.
type Answer = (ArtistCatalogue, bool, i64);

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
    feed: &Arc<Feed>,
    cache: &storage::Cache,
    covers: &Covers,
    slug: &str,
    artists: Vec<SavedArtist>,
    wanted: Wanted,
) -> Vec<(SavedArtist, Result<Answer>)> {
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
                if let (Ok((catalogue, older, saved)), false) =
                    (&answer, feed.left.load(Ordering::SeqCst))
                {
                    let (mut albums, mut appears_on) =
                        (catalogue.albums.clone(), catalogue.appears_on.clone());
                    bare(covers, slug, &mut albums);
                    bare(covers, slug, &mut appears_on);
                    stored.push((
                        key(slug, artist),
                        Stored {
                            saved: *saved,
                            since: wanted.since.to_string(),
                            older: *older,
                            appearances: wanted.appearances,
                            albums,
                            appears_on,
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
        let (feed, cache, owner) = (feed.clone(), cache.clone(), slug.to_owned());
        let write =
            move || feed.store(&cache, &owner, || remember(&cache, &stored, wanted.started));
        tokio::task::spawn_blocking(write).await.ok();
    }

    artists
        .into_iter()
        .zip(answers)
        .map(|(artist, answer)| {
            let answer =
                answer.unwrap_or_else(|| Err(anyhow!("the provider gave no answer for an artist")));
            (artist, answer)
        })
        .collect()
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
    covers: &Covers,
    slug: &str,
    keys: &[String],
    wanted: Wanted,
) -> Result<Vec<Option<Answer>>> {
    let stored = cache.read_all(keys, |text| serde_json::from_str::<Stored>(text).ok())?;
    let fresh = |stored: &Stored| {
        !aged(stored.saved)
            && stored
                .since
                .parse::<Date>()
                .is_ok_and(|since| since <= wanted.since)
            && (stored.appearances || !wanted.appearances)
    };
    Ok(stored
        .into_iter()
        .map(|stored| {
            let mut stored = stored.flatten().filter(fresh)?;
            sign(covers, slug, &mut stored.albums);
            sign(covers, slug, &mut stored.appears_on);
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

/// Where the newest releases of an account are kept, which a sign-out deletes.
fn newest_key(slug: &str) -> String {
    format!("releases-newest-v2/{slug}/")
}

fn bare(covers: &Covers, slug: &str, albums: &mut [Album]) {
    for album in albums {
        album.covers(&mut |cover| Some(covers.bare(slug, cover)));
    }
}

fn sign(covers: &Covers, slug: &str, albums: &mut [Album]) {
    for album in albums {
        album.covers(&mut |cover| covers.signed(slug, cover));
    }
}

#[uniffi::export]
impl Sonora {
    /// Takes one step with the feed of new releases and returns when that has ended. The listener
    /// hears of everything that lands on the way, and `release_feed` tells what is there.
    pub async fn read_releases(
        &self,
        provider: String,
        step: ReleaseStep,
        listener: Arc<dyn ReleaseListener>,
    ) -> Result<(), CoreError> {
        let signed = self.accounts.arrived(&provider).await?;
        let releases = self.pages.releases.clone();
        self.run(async move {
            releases.feed(&provider, &signed).held().listener = Some(listener);
            releases.read(&provider, &signed, step).await
        })
        .await
    }

    /// The new releases of the chosen kinds as far as they are read, grouped by when they came out.
    pub fn release_feed(&self, provider: String, kinds: Vec<ReleaseFilter>) -> ReleaseFeed {
        let Ok(signed) = self.accounts.signed(&provider) else {
            return ReleaseFeed::default();
        };
        let feed = self.pages.releases.feed(&provider, &signed);
        let held = feed.held();
        let kinds: HashSet<_> = kinds.into_iter().map(ReleaseKind::from).collect();
        let copier = self.accounts.copier(&provider);
        let groups = grouped(&held.releases, &kinds, held.today)
            .into_iter()
            .map(|group| ReleaseGroup {
                period: group.period.into(),
                releases: group
                    .releases
                    .into_iter()
                    .map(|at| copier.album(&held.releases[at].album))
                    .collect(),
            })
            .collect();
        ReleaseFeed {
            groups,
            supported: signed.features.has::<dyn NewReleases>(),
            loading: held.loading,
            any: !held.releases.is_empty(),
            answered: held.progress.0 as u32,
            followed: held.progress.1 as u32,
            more: held.ready && !held.loading && (held.has_older || !held.older.is_empty()),
            incomplete: held.ready && !held.failed.is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use music::ReleaseType;

    use super::*;
    use crate::player::tests::{FakeFactory, Folder, NoCatalogue};

    #[test]
    fn a_read_that_outlives_the_sign_out_stores_nothing() {
        let signed = || {
            Arc::new(Signed {
                api: Arc::new(NoCatalogue::default()),
                playback: Arc::new(FakeFactory(Default::default())),
                shape: music::Shape::Saved,
                features: Default::default(),
                account: crate::Account {
                    slug: "one".into(),
                    kind: "one".into(),
                    service: "One".into(),
                    name: "Ada".into(),
                    avatar: None,
                    profile: Some("ada".into()),
                    page: None,
                    authenticated: true,
                    away: false,
                    opening: false,
                    catalog: false,
                    downloads: false,
                },
                person: "Ada".into(),
            })
        };
        let folder = Folder::new();
        let cache = storage::Cache::at(folder.0.join("cache.sqlite"));
        let covers = Arc::new(Covers::in_memory());
        let feeds = Feeds::new(cache.clone(), covers.clone());
        let write = || {
            keep_newest(
                &cache,
                &covers,
                "one",
                Newest {
                    saved: now(),
                    albums: Vec::new(),
                },
                1,
            )
        };
        let stored = || newest(&cache, &covers, "one").is_some();

        let feed = feeds.feed("one", &signed());
        feed.store(&cache, "one", write);
        assert!(stored());
        // a new session does not hide the old read from the sign-out
        feeds.feed("one", &signed());
        feeds.forget("one");
        feed.store(&cache, "one", write);
        assert!(!stored());

        let feed = feeds.feed("one", &signed());
        feed.store(&cache, "one", || {
            feeds.forget("one");
            write();
        });
        assert!(!stored());
    }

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
        let november = releases::ReleasePeriod::Month {
            year: 2024,
            month: 11,
        };
        let october = releases::ReleasePeriod::Month {
            year: 2024,
            month: 10,
        };

        let all: HashSet<_> = [
            ReleaseKind::Album,
            ReleaseKind::Single,
            ReleaseKind::Compilation,
            ReleaseKind::AppearsOn,
        ]
        .into_iter()
        .collect();
        assert_eq!(
            shape(&all),
            [
                (
                    releases::ReleasePeriod::ThisWeek,
                    vec!["sunday".to_owned(), "monday".to_owned()]
                ),
                (releases::ReleasePeriod::LastWeek, vec!["friday".to_owned()]),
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
                (releases::ReleasePeriod::ThisWeek, vec!["sunday".to_owned()]),
                (releases::ReleasePeriod::LastWeek, vec!["friday".to_owned()]),
                (october, vec!["october".to_owned()]),
            ]
        );
    }
}
