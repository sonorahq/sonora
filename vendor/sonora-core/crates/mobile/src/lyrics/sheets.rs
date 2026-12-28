//! The lyrics the sources answered with, on the disk. The format is the desktop app's own.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use music::{Isrc, Lyrics, LyricsAttribution, LyricsHit};
use serde::{Deserialize, Serialize};

use super::Found;

const VERSION: u32 = 7;
/// How many songs keep their lyrics in the cache.
const CAPACITY: usize = 500;

#[derive(Serialize, Deserialize)]
struct Kept {
    stored: u64,
    /// The sources that replied, with or without lyrics.
    #[serde(default)]
    answered: Vec<String>,
    #[serde(default)]
    hits: Vec<Hit>,
}

#[derive(Serialize, Deserialize)]
struct Hit {
    source: String,
    #[serde(default)]
    trust: u32,
    lyrics: Lyrics,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    isrc: Option<Isrc>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    writers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attribution: Option<LyricsAttribution>,
}

/// The stored sheets. Every method waits for the disk, so none is called on a thread that others
/// need.
#[derive(Clone)]
pub(super) struct Sheets {
    /// Holds the last songs looked up. The system may empty it.
    cache: storage::Cache,
    /// Holds the lyrics of downloaded songs for as long as those are there.
    kept: storage::Cache,
}

impl Sheets {
    pub fn at(cache: PathBuf, kept: PathBuf) -> Self {
        Self {
            cache: storage::Cache::at(cache),
            kept: storage::Cache::at(kept),
        }
    }

    /// Drops what another version of the format wrote.
    pub fn migrate(&self) {
        for store in [&self.cache, &self.kept] {
            if let Err(error) = store.drop_lyrics_except(VERSION) {
                log::warn!("lyrics: cannot drop outdated sheets: {error:#}");
            }
        }
    }

    /// What is stored for `key` from the sources `known`.
    pub fn get(&self, key: &str, known: &[&'static str]) -> Option<Found> {
        [&self.kept, &self.cache].into_iter().find_map(|store| {
            read(store, key, known)
                .inspect_err(|error| log::warn!("lyrics: cannot read a stored sheet: {error:#}"))
                .ok()?
        })
    }

    /// Stores an answer in the cache, and with the downloads when `lasting` or when an older one is
    /// there.
    pub fn save(&self, key: &str, found: &Found, lasting: bool) {
        let lasting = lasting || self.kept.lyrics(key, VERSION).ok().flatten().is_some();
        let stores = [
            (&self.cache, CAPACITY, true),
            (&self.kept, i64::MAX as usize, lasting),
        ];
        for (store, capacity, _) in stores.into_iter().filter(|(.., wanted)| *wanted) {
            if let Err(error) = write(store, key, found, capacity) {
                log::warn!("lyrics: cannot store a sheet: {error:#}");
            }
        }
    }

    /// Lets go of the lyrics of every download.
    pub fn release_all(&self) {
        if let Err(error) = self
            .kept
            .open()
            .and_then(|connection| Ok(connection.execute("DELETE FROM lyrics", [])?))
        {
            log::warn!("lyrics: cannot drop the sheets of the downloads: {error:#}");
        }
    }

    /// Lets go of the lyrics stored with a download.
    pub fn release(&self, keys: &[String]) {
        let dropped = self.kept.open().and_then(|connection| {
            for key in keys {
                connection.execute("DELETE FROM lyrics WHERE key = ?", [key])?;
            }
            Ok(())
        });
        if let Err(error) = dropped {
            log::warn!("lyrics: cannot drop the sheets of a download: {error:#}");
        }
    }
}

fn read(store: &storage::Cache, key: &str, known: &[&'static str]) -> Result<Option<Found>> {
    let Some(value) = store.lyrics(key, VERSION)? else {
        return Ok(None);
    };
    let kept: Kept = serde_json::from_str(&value).context("the sheet is unreadable")?;
    let name = |source: &str| known.iter().copied().find(|name| *name == source);
    Ok(Some(Found {
        answered: kept
            .answered
            .iter()
            .filter_map(|source| name(source))
            .collect(),
        hits: kept
            .hits
            .into_iter()
            .filter_map(|hit| name(&hit.source).map(|source| hit.found(source)))
            .collect(),
    }))
}

fn write(store: &storage::Cache, key: &str, found: &Found, capacity: usize) -> Result<()> {
    let stored = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let kept = Kept {
        stored,
        answered: found
            .answered
            .iter()
            .map(|name| (*name).to_owned())
            .collect(),
        hits: found.hits.iter().map(Hit::of).collect(),
    };
    let row = (key.to_owned(), stored as i64, serde_json::to_string(&kept)?);
    store.keep_lyrics(VERSION, [row], capacity)
}

impl Hit {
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
            isrc: hit.isrc.clone(),
            writers: hit.writers.clone(),
            attribution: hit.attribution.clone(),
        }
    }

    fn found(self, source: &'static str) -> LyricsHit {
        LyricsHit {
            source,
            trust: self.trust,
            lyrics: self.lyrics,
            instrumental: self.instrumental,
            title: self.title,
            artist: self.artist,
            album: self.album,
            duration: self.duration,
            isrc: self.isrc,
            writers: self.writers,
            attribution: self.attribution,
        }
    }
}

/// Runs disk work of the sheets away from the threads the network code runs on.
pub(super) async fn off<T: Send + 'static>(
    sheets: &Arc<Sheets>,
    work: impl FnOnce(&Sheets) -> T + Send + 'static,
) -> Result<T> {
    let sheets = sheets.clone();
    tokio::task::spawn_blocking(move || work(&sheets))
        .await
        .context("the disk work was cut short")
}
