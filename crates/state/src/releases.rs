use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use futures::StreamExt as _;
use gpui::{Context, Entity, Task};
use music::{Album, ArtistCatalogue, ArtistRef, MusicApi, ReleaseDate, ReleaseType, SavedArtist};
use serde::{Deserialize, Serialize};

use crate::{Io, Session, SessionEvent, join};

/// How many artists have their releases asked for at once. Spotify paces its own requests, and
/// the other providers rate-limit a burst, so a handful keeps the feed filling without tripping
/// either.
const AT_ONCE: usize = 4;
/// How many artists land before the feed is merged and redrawn, so a long list of followed
/// artists fills in steps rather than sorting the whole feed once per artist.
const BATCH: usize = 8;
/// How long an artist's stored releases are reused before they are asked for again. Refresh
/// asks past it.
const KEEP: Duration = Duration::from_secs(12 * 60 * 60);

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
    pub day: String,
}

/// The releases that came out on one day, as indices into the feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseDay {
    pub day: String,
    pub releases: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleasesState {
    /// Nothing asked for yet, or signed out.
    Idle,
    Loading,
    Ready,
    Failed,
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
    /// Each followed artist that answered, with their releases, in the order they answered.
    gathered: Vec<(SavedArtist, ArtistCatalogue)>,
    releases: Rc<Vec<NewRelease>>,
    /// How many followed artists have answered, and how many there are.
    progress: (usize, usize),
    error: Option<String>,
    task: Option<Task<()>>,
}

/// One artist's releases as `cache.sqlite` keeps them.
#[derive(Serialize, Deserialize)]
struct Stored {
    saved: u64,
    albums: Vec<Album>,
    appears_on: Vec<Album>,
}

impl Releases {
    pub fn new(session: Entity<Session>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn if this.wanted => {
                this.clear();
                this.fetch(false, cx);
            }
            SessionEvent::SignedOut => {
                this.clear();
                cx.notify();
            }
            SessionEvent::SignedIn
            | SessionEvent::Reconnected
            | SessionEvent::WentOffline
            | SessionEvent::LocalChanged => {}
        })
        .detach();

        Self {
            session,
            io,
            cache: storage::Cache::standard(),
            state: ReleasesState::Idle,
            wanted: false,
            gathered: Vec::new(),
            releases: Rc::new(Vec::new()),
            progress: (0, 0),
            error: None,
            task: None,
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

    /// Fetches the feed unless it is loaded or loading, reusing what each artist stored.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.wanted = true;
        if matches!(self.state, ReleasesState::Loading | ReleasesState::Ready) {
            return;
        }
        self.fetch(false, cx);
    }

    /// Drops the feed and asks the provider for every artist again, past what was stored.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.wanted = true;
        self.clear();
        self.fetch(true, cx);
    }

    /// Lists the followed artists, then asks for their releases `AT_ONCE` at a time and merges
    /// them into the feed as they land. A `fresh` fetch skips the stored releases.
    fn fetch(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let Some(client) = self.session.read(cx).client() else {
            return;
        };
        let slug = self.session.read(cx).provider_slug().unwrap_or("streaming");

        self.state = ReleasesState::Loading;
        self.error = None;
        cx.notify();

        let io = self.io.clone();
        let cache = self.cache.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let lister = client.clone();
            let listed = join(io.spawn(async move { lister.saved_artists().await })).await;
            let artists = match this.update(cx, |_, cx| crate::settled(listed, cx)) {
                Ok(Ok(artists)) => artists,
                Ok(Err(reason)) => {
                    this.update(cx, |this, cx| {
                        this.state = ReleasesState::Failed;
                        this.error = Some(reason);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Err(_) => return,
            };

            let total = artists.len();
            let kept = this.update(cx, |this, cx| {
                this.progress = (0, total);
                cx.notify();
            });
            if kept.is_err() {
                return;
            }

            let mut failed = 0;
            let mut answers = futures::stream::iter(artists)
                .map(|artist| {
                    let task = io.spawn(gather(
                        client.clone(),
                        cache.clone(),
                        io.clone(),
                        slug,
                        artist.id.clone(),
                        fresh,
                    ));
                    async move { (artist, join(task).await) }
                })
                .buffer_unordered(AT_ONCE)
                .ready_chunks(BATCH);

            while let Some(batch) = answers.next().await {
                let kept = this.update(cx, |this, cx| {
                    for (artist, answer) in batch {
                        this.progress.0 += 1;
                        match answer {
                            Ok(catalogue) => this.gathered.push((artist, catalogue)),
                            Err(error) => {
                                failed += 1;
                                log::warn!(
                                    "releases: cannot list the releases of {}: {error:#}",
                                    artist.id
                                );
                            }
                        }
                    }
                    this.releases = Rc::new(merge(&this.gathered));
                    cx.notify();
                });
                if kept.is_err() {
                    return;
                }
            }

            this.update(cx, |this, cx| {
                this.state = match failed > 0 && failed == total {
                    true => ReleasesState::Failed,
                    false => ReleasesState::Ready,
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn clear(&mut self) {
        self.task = None;
        self.state = ReleasesState::Idle;
        self.gathered.clear();
        self.releases = Rc::new(Vec::new());
        self.progress = (0, 0);
        self.error = None;
    }
}

/// The releases of the given kinds, grouped by the day they came out, newest day first. The
/// feed is already sorted, so a day's releases sit next to each other.
pub fn days(releases: &[NewRelease], kinds: &HashSet<ReleaseKind>) -> Vec<ReleaseDay> {
    let mut days: Vec<ReleaseDay> = Vec::new();
    for (index, release) in releases.iter().enumerate() {
        if !kinds.contains(&release.kind) {
            continue;
        }
        match days.last_mut() {
            Some(last) if last.day == release.day => last.releases.push(index),
            _ => days.push(ReleaseDay {
                day: release.day.clone(),
                releases: vec![index],
            }),
        }
    }
    days
}

/// The feed made of every artist's releases: each release once, newest day first and by name
/// within a day. An artist's own release wins over the same one listed as an appearance, and a
/// release without a full date is left out.
fn merge(gathered: &[(SavedArtist, ArtistCatalogue)]) -> Vec<NewRelease> {
    let mut placed: HashMap<String, usize> = HashMap::new();
    let mut releases: Vec<NewRelease> = Vec::new();
    let own = gathered.iter().flat_map(|(artist, catalogue)| {
        catalogue
            .albums
            .iter()
            .map(move |album| (artist, album, ReleaseKind::of(album.release_type)))
    });
    let guest = gathered.iter().flat_map(|(artist, catalogue)| {
        catalogue
            .appears_on
            .iter()
            .map(move |album| (artist, album, ReleaseKind::AppearsOn))
    });
    for (artist, album, kind) in own.chain(guest) {
        if album.id.is_empty() || placed.contains_key(&album.id) {
            continue;
        }
        let Some(day) = album.release_date.and_then(|date| day_of(&date.to_string())) else {
            continue;
        };
        let credited = ArtistRef {
            name: artist.name.clone(),
            id: Some(artist.id.clone()),
            ..Default::default()
        };
        placed.insert(album.id.clone(), releases.len());
        releases.push(NewRelease {
            album: album.clone().credit(&credited),
            kind,
            day,
        });
    }
    releases.sort_by(|left, right| {
        right
            .day
            .cmp(&left.day)
            .then_with(|| left.album.name.cmp(&right.album.name))
    });
    releases
}

/// The `YYYY-MM-DD` day of a release date, or `None` when it names only a year or a month.
/// Anything after the day, like a time, is dropped.
fn day_of(release_date: &str) -> Option<String> {
    let day = release_date.trim().get(..10)?;
    let bytes = day.as_bytes();
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if !(digits(0..4) && bytes[4] == b'-' && digits(5..7) && bytes[7] == b'-' && digits(8..10)) {
        return None;
    }
    let month: u8 = day[5..7].parse().ok()?;
    let date: u8 = day[8..10].parse().ok()?;
    match (1..=12).contains(&month) && (1..=31).contains(&date) {
        true => Some(day.to_owned()),
        false => None,
    }
}

/// One artist's releases: what was stored within `KEEP` unless `fresh`, and otherwise the
/// provider's answer, which is stored for next time.
async fn gather(
    client: Arc<dyn MusicApi>,
    cache: storage::Cache,
    io: Io,
    slug: &'static str,
    artist_id: String,
    fresh: bool,
) -> Result<ArtistCatalogue> {
    let key = format!("releases/{slug}/{artist_id}");
    if !fresh {
        let (cache, key) = (cache.clone(), key.clone());
        let stored = io
            .spawn_blocking(move || remembered(&cache, &key))
            .await
            .ok()
            .flatten();
        if let Some(stored) = stored {
            return Ok(stored);
        }
    }

    let catalogue = client.artist_releases(&artist_id).await?;
    let stored = Stored {
        saved: now(),
        albums: catalogue.albums.clone(),
        appears_on: catalogue.appears_on.clone(),
    };
    io.spawn_blocking(move || remember(&cache, &key, &stored))
        .await
        .ok();
    Ok(catalogue)
}

/// The releases stored under `key`, or `None` when they are missing, unreadable or older than
/// `KEEP`. It blocks on sqlite.
fn remembered(cache: &storage::Cache, key: &str) -> Option<ArtistCatalogue> {
    let stored = cache.read(key, |text| serde_json::from_str::<Stored>(text).ok());
    match stored {
        Ok(Some(Some(stored))) if now().saturating_sub(stored.saved) < KEEP.as_secs() => {
            Some(ArtistCatalogue {
                albums: stored.albums,
                top_tracks: Vec::new(),
                appears_on: stored.appears_on,
            })
        }
        Ok(_) => None,
        Err(error) => {
            log::warn!("releases: {error:#}");
            None
        }
    }
}

/// Stores an artist's releases under `key`. It blocks on sqlite.
fn remember(cache: &storage::Cache, key: &str, stored: &Stored) {
    let value = match serde_json::to_string(stored) {
        Ok(value) => value,
        Err(error) => {
            log::warn!("releases: cannot encode stored releases: {error:#}");
            return;
        }
    };
    if let Err(error) = cache.write(key, &value, stored.saved as i64) {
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

    fn album(id: &str, name: &str, date: &str, release_type: ReleaseType) -> Album {
        Album {
            id: id.to_owned(),
            name: name.to_owned(),
            release_date: ReleaseDate::parse(date),
            release_type,
            ..Default::default()
        }
    }

    fn artist(id: &str) -> SavedArtist {
        SavedArtist {
            id: id.to_owned(),
            name: id.to_uppercase(),
            ..Default::default()
        }
    }

    fn ids(releases: &[NewRelease]) -> Vec<&str> {
        releases
            .iter()
            .map(|release| release.album.id.as_str())
            .collect()
    }

    #[test]
    fn a_day_needs_a_full_date() {
        assert_eq!(day_of("2024-05-17"), Some("2024-05-17".to_owned()));
        assert_eq!(
            day_of("2024-05-17T00:00:00Z"),
            Some("2024-05-17".to_owned())
        );
        assert_eq!(day_of("2024"), None);
        assert_eq!(day_of("2024-05"), None);
        assert_eq!(day_of(""), None);
        assert_eq!(day_of("2024-13-01"), None);
        assert_eq!(day_of("2024-05-00"), None);
        assert_eq!(day_of("May 17, 2024"), None);
    }

    #[test]
    fn the_feed_runs_newest_first_and_by_name_within_a_day() {
        let gathered = vec![
            (
                artist("a"),
                ArtistCatalogue {
                    albums: vec![
                        album("old", "Old", "2020-01-01", ReleaseType::Album),
                        album("zed", "Zed", "2024-05-17", ReleaseType::Single),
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

        assert_eq!(ids(&merge(&gathered)), ["abc", "zed", "old"]);
    }

    #[test]
    fn a_release_without_a_full_date_is_left_out() {
        let gathered = vec![(
            artist("a"),
            ArtistCatalogue {
                albums: vec![
                    album("year", "Year", "2005", ReleaseType::Album),
                    album("day", "Day", "2005-03-01", ReleaseType::Album),
                ],
                ..Default::default()
            },
        )];

        assert_eq!(ids(&merge(&gathered)), ["day"]);
    }

    #[test]
    fn a_shared_release_is_listed_once_and_as_its_own_artists() {
        let shared = album("duet", "Duet", "2024-01-01", ReleaseType::Single);
        let gathered = vec![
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

        let releases = merge(&gathered);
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
    fn days_group_neighbours_and_skip_filtered_kinds() {
        let gathered = vec![(
            artist("a"),
            ArtistCatalogue {
                albums: vec![
                    album("one", "One", "2024-05-17", ReleaseType::Album),
                    album("two", "Two", "2024-05-17", ReleaseType::Single),
                    album("three", "Three", "2024-05-10", ReleaseType::Compilation),
                    album("four", "Four", "2024-05-01", ReleaseType::Single),
                ],
                ..Default::default()
            },
        )];
        let releases = merge(&gathered);

        let all: HashSet<_> = ReleaseKind::ALL.into_iter().collect();
        let grouped = days(&releases, &all);
        let shape: Vec<_> = grouped
            .iter()
            .map(|day| (day.day.as_str(), day.releases.len()))
            .collect();
        assert_eq!(
            shape,
            [("2024-05-17", 2), ("2024-05-10", 1), ("2024-05-01", 1)]
        );

        let singles: HashSet<_> = [ReleaseKind::Single].into_iter().collect();
        let grouped = days(&releases, &singles);
        let shape: Vec<_> = grouped
            .iter()
            .map(|day| {
                let names: Vec<_> = day
                    .releases
                    .iter()
                    .map(|&index| releases[index].album.id.as_str())
                    .collect();
                (day.day.as_str(), names)
            })
            .collect();
        assert_eq!(
            shape,
            [("2024-05-17", vec!["two"]), ("2024-05-01", vec!["four"])]
        );
    }
}
