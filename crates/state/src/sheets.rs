//! The lyrics the services answered with, kept in the cache database one track at a time, so
//! only the sheets something asks for are ever read into memory.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use music::{Lyrics as Sheet, LyricsAttribution, LyricsHit};
use serde::{Deserialize, Serialize};

const VERSION: u32 = 7;
const PASSING: bool = cfg!(debug_assertions);
const CAPACITY: usize = 500;

/// Everything the services said about one track. A service in `answered` replied, even if it had
/// nothing, so a lookup asks it again only while nothing usable is stored. One that failed is
/// left out and gets asked next time.
#[derive(Serialize, Deserialize)]
struct Kept {
    stored: u64,
    #[serde(default)]
    answered: Vec<String>,
    #[serde(default)]
    hits: Vec<Held>,
}

#[derive(Serialize, Deserialize)]
struct Held {
    source: String,
    #[serde(default)]
    trust: u32,
    lyrics: Sheet,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duration: Option<Duration>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    writers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attribution: Option<LyricsAttribution>,
}

/// One track's answer on its way to the database.
pub(crate) struct Unsaved {
    key: String,
    kept: Kept,
}

/// The stored sheets. Every method blocks on sqlite and json, so a caller runs it off the main
/// thread. Debug builds neither read nor write them, so a lookup always reaches the services.
#[derive(Clone)]
pub(crate) struct Sheets {
    cache: storage::Cache,
}

impl Sheets {
    pub(crate) fn new(cache: storage::Cache) -> Self {
        Self { cache }
    }

    /// The hits stored for `key` and the services that answered, limited to the sources in
    /// `known`. `None` when nothing is stored.
    pub(crate) fn get(
        &self,
        key: &str,
        known: &[&'static str],
    ) -> Option<(Vec<LyricsHit>, Vec<&'static str>)> {
        if PASSING {
            return None;
        }
        let value = self
            .cache
            .lyrics(key, VERSION)
            .inspect_err(|error| log::warn!("lyrics: cannot read the cached sheet: {error:#}"))
            .ok()??;
        parse(&value, known)
    }

    /// The newest answer stored under a key starting with `prefix`. This is how a
    /// record written under an older key shape for the same track is found again.
    pub(crate) fn get_prefix(
        &self,
        prefix: &str,
        known: &[&'static str],
    ) -> Option<(Vec<LyricsHit>, Vec<&'static str>)> {
        self.matching(prefix, "", known).into_iter().next()
    }

    /// Every answer stored under a key starting with `prefix` and ending with
    /// `suffix`, newest first.
    pub(crate) fn matching(
        &self,
        prefix: &str,
        suffix: &str,
        known: &[&'static str],
    ) -> Vec<(Vec<LyricsHit>, Vec<&'static str>)> {
        if PASSING {
            return Vec::new();
        }
        let rows = match self.cache.lyrics_matching(prefix, suffix, VERSION) {
            Ok(rows) => rows,
            Err(error) => {
                log::warn!("lyrics: cannot read the cached sheet: {error:#}");
                return Vec::new();
            }
        };
        rows.iter()
            .filter_map(|(_, value)| parse(value, known))
            .collect()
    }

    /// An answer to store under `key`, stamped with the time it was found.
    pub(crate) fn unsaved(key: String, hits: &[LyricsHit], answered: &[&'static str]) -> Unsaved {
        Unsaved {
            key,
            kept: Kept {
                stored: now(),
                answered: answered.iter().map(|name| (*name).to_owned()).collect(),
                hits: hits.iter().map(Held::of).collect(),
            },
        }
    }

    /// Writes `unsaved` and drops the oldest sheets past the capacity.
    pub(crate) fn save(&self, unsaved: Vec<Unsaved>) {
        if PASSING || unsaved.is_empty() {
            return;
        }
        if let Err(error) = self.keep(unsaved.into_iter().map(|entry| (entry.key, entry.kept))) {
            log::warn!("lyrics: cannot save the cached sheets: {error:#}");
        }
    }

    /// Deletes the token file of a lyrics source Sonora no longer asks, in every build. Release
    /// builds also delete the old `lyrics.json` and every sheet stored by an older format, since
    /// sheets from before version 6 can hold lyrics from that source.
    pub(crate) fn migrate(&self) {
        remove(&dropped_token_path());
        if PASSING {
            return;
        }
        remove(&legacy_path());
        if let Err(error) = self.cache.drop_lyrics_except(VERSION) {
            log::warn!("lyrics: cannot drop outdated cached sheets: {error:#}");
        }
    }

    fn keep(&self, entries: impl IntoIterator<Item = (String, Kept)>) -> anyhow::Result<()> {
        let rows = entries.into_iter().filter_map(|(key, kept)| {
            let value = serde_json::to_string(&kept)
                .inspect_err(|error| log::warn!("lyrics: cannot serialize a sheet: {error}"))
                .ok()?;
            Some((key, i64::try_from(kept.stored).unwrap_or(i64::MAX), value))
        });
        self.cache.keep_lyrics(VERSION, rows, CAPACITY)
    }
}

fn parse(value: &str, known: &[&'static str]) -> Option<(Vec<LyricsHit>, Vec<&'static str>)> {
    let kept: Kept = serde_json::from_str(value)
        .inspect_err(|error| log::warn!("lyrics: cannot read the cached sheet: {error}"))
        .ok()?;
    let answered = kept
        .answered
        .iter()
        .filter_map(|source| known.iter().copied().find(|name| name == source))
        .collect();
    let hits = kept
        .hits
        .into_iter()
        .filter_map(|held| held.hit(known))
        .collect();
    Some((hits, answered))
}

impl Held {
    fn of(hit: &LyricsHit) -> Self {
        Self {
            source: hit.source.to_owned(),
            trust: hit.trust,
            lyrics: hit.lyrics.clone(),
            instrumental: hit.instrumental,
            title: hit.title.clone(),
            artist: hit.artist.clone(),
            album: hit.album.clone(),
            duration: hit.duration,
            writers: hit.writers.clone(),
            attribution: hit.attribution.clone(),
        }
    }

    fn hit(self, known: &[&'static str]) -> Option<LyricsHit> {
        let source = known.iter().copied().find(|name| *name == self.source)?;
        Some(LyricsHit {
            source,
            trust: self.trust,
            lyrics: self.lyrics,
            instrumental: self.instrumental,
            title: self.title,
            artist: self.artist,
            album: self.album,
            duration: self.duration,
            writers: self.writers,
            attribution: self.attribution,
        })
    }
}

fn legacy_path() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("sonora")
        .join("lyrics.json")
}

/// The user token a removed lyrics source kept next to the cache.
fn dropped_token_path() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("sonora")
        .join("musixmatch.json")
}

/// Deletes `path`, logging anything but its absence.
fn remove(path: &Path) {
    match fs::remove_file(path) {
        Ok(()) => log::info!("lyrics: removed {}", path.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log::warn!("lyrics: cannot remove {}: {error}", path.display()),
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
