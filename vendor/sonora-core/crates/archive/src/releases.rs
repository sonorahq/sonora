//! The releases of followed artists as `cache.sqlite` keeps them, so a later launch asks the
//! provider only for the artists whose releases went stale.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use jiff::civil::Date;
use music::features::NewReleases;
use music::{Album, ArtistCatalogue, ReleaseDate, SavedArtist};
use serde::{Deserialize, Serialize};

/// How long an artist's stored releases are reused before they are asked for again. Refresh
/// asks past it.
pub const KEEP: Duration = Duration::from_secs(12 * 60 * 60);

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
pub struct Newest {
    pub saved: u64,
    pub albums: Vec<Album>,
}

/// The newest releases stored for `account` on the provider `slug`, or `None` when none were
/// stored or they cannot be read. This blocks on sqlite.
pub fn newest(cache: &storage::Cache, slug: &str, account: &str) -> Option<Newest> {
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
pub fn keep_newest(cache: &storage::Cache, key: &str, stored: Newest, started: i64) {
    let written = serde_json::to_string(&stored)
        .map_err(anyhow::Error::from)
        .and_then(|value| cache.write_newer(key, &value, started));
    if let Err(error) = written {
        log::warn!("releases: cannot store the newest releases: {error:#}");
    }
}

/// Where the newest releases of one account are kept. They come from the artists that
/// account follows, so another account on the same provider never reads them.
pub fn newest_key(slug: &str, account: &str) -> String {
    format!("releases-newest-v2/{slug}/{account}")
}

/// One artist's releases, whether older ones exist, and when the provider gave them in Unix
/// seconds.
pub type Answer = (ArtistCatalogue, bool, u64);

/// What one feed read asks of each artist.
#[derive(Clone, Copy)]
pub struct Wanted {
    pub since: Date,
    pub appearances: bool,
    /// When the read started, so a slower older read never overwrites a newer stored answer.
    pub started: i64,
}

/// The releases of a batch of artists, in order, as the provider gives them, trimmed to the
/// window and stored for next time in one write.
pub async fn gather(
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
pub fn key(slug: &str, artist: &SavedArtist) -> String {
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
pub fn remembered(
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

/// Now, in seconds since the epoch, the way stored releases are dated.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
