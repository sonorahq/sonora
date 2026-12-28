use std::time::{SystemTime, UNIX_EPOCH};

use music::{ItemId, Playlist, PlaylistDetail, Track};
use serde::{Deserialize, Serialize};

/// The part of a key every kept page shares after the provider's slug. The slug comes first, so
/// signing out of a provider drops its pages along with its library snapshots.
const PART: &str = "playlist-pages";

/// Whole playlist pages of one provider as their last full read left them, filed in
/// `cache.sqlite` under its slug and the playlist id. Every method blocks on sqlite and json, so
/// a caller runs it off the main thread.
#[derive(Clone)]
pub struct PlaylistPages {
    cache: storage::Cache,
    provider: String,
}

/// What a library row said about a playlist when its page was kept. A page whose stamp still
/// matches the row needs no fresh copy ahead of time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    track_count: u32,
    modified_at: Option<i64>,
}

/// A kept page: the playlist, every one of its rows and the stamp it was checked against.
#[derive(Serialize, Deserialize)]
struct Kept<P, T> {
    stamp: Stamp,
    playlist: P,
    tracks: T,
}

/// A kept page read for its stamp alone. Serde skips over the rows rather than building them.
#[derive(Deserialize)]
struct Heading {
    stamp: Stamp,
}

impl Stamp {
    pub fn of(playlist: &Playlist) -> Self {
        Self {
            track_count: playlist.track_count,
            modified_at: playlist.modified_at,
        }
    }
}

impl PlaylistPages {
    pub fn new(cache: storage::Cache, provider: impl Into<String>) -> Self {
        Self {
            cache,
            provider: provider.into(),
        }
    }

    /// The kept page of a playlist, or `None` when there is none or it no longer parses.
    pub fn read(&self, id: &ItemId) -> Option<PlaylistDetail> {
        let kept = self
            .cache
            .read(&self.key(id), |value| {
                serde_json::from_str::<Kept<Playlist, Vec<Track>>>(value)
            })
            .inspect_err(|error| log::warn!("catalog: cannot read a kept playlist: {error:#}"))
            .ok()??
            .inspect_err(|error| log::debug!("catalog: a kept playlist no longer parses: {error}"))
            .ok()?;
        let mut tracks = kept.tracks;
        music::share_text(&mut tracks);
        Some(PlaylistDetail {
            playlist: kept.playlist,
            tracks,
            continuation: None,
        })
    }

    /// The stamps of the kept pages of `ids`, in order, `None` where no page is kept.
    pub fn stamps(&self, ids: &[ItemId]) -> Vec<Option<Stamp>> {
        let keys: Vec<String> = ids.iter().map(|id| self.key(id)).collect();
        match self
            .cache
            .read_all(&keys, |value| serde_json::from_str::<Heading>(value))
        {
            Ok(read) => read
                .into_iter()
                .map(|heading| Some(heading?.ok()?.stamp))
                .collect(),
            Err(error) => {
                log::warn!("catalog: cannot read the kept playlists: {error:#}");
                vec![None; ids.len()]
            }
        }
    }

    /// Keeps a playlist's whole page. `at` is how new its rows are, in milliseconds, and a page
    /// older than the one already kept leaves that one in place.
    pub fn keep(&self, stamp: Stamp, playlist: &Playlist, tracks: &[Track], at: i64) {
        let kept = Kept {
            stamp,
            playlist,
            tracks,
        };
        let written = serde_json::to_string(&kept)
            .map_err(anyhow::Error::from)
            .and_then(|value| self.cache.write_newer(&self.key(&playlist.id), &value, at));
        if let Err(error) = written {
            log::warn!("catalog: cannot keep a playlist: {error:#}");
        }
    }

    /// Drops the kept page of a playlist whose rows changed without anyone reading them again.
    pub fn remove(&self, id: &ItemId) {
        if let Err(error) = self.cache.remove(&self.key(id)) {
            log::warn!("catalog: cannot drop a kept playlist: {error:#}");
        }
    }

    /// Drops every kept page of the provider.
    pub fn clear(&self) {
        let pages = format!("{}/{PART}/", self.provider);
        if let Err(error) = self.cache.forget(&pages) {
            log::warn!("catalog: cannot drop the kept playlists: {error:#}");
        }
    }

    fn key(&self, id: &ItemId) -> String {
        format!("{}/{PART}/{}", self.provider, id.as_str())
    }
}

/// Now, in milliseconds since the epoch, which is what [`PlaylistPages::keep`] compares.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playlist(count: u32) -> Playlist {
        Playlist {
            id: ItemId::provider("p.1"),
            track_count: count,
            modified_at: Some(1),
            ..Default::default()
        }
    }

    #[test]
    fn an_older_read_never_replaces_a_newer_page() {
        let dir = tempfile::tempdir().unwrap();
        let pages =
            PlaylistPages::new(storage::Cache::at(dir.path().join("cache.sqlite")), "apple");
        let (newer, older) = (playlist(2), playlist(1));
        pages.keep(Stamp::of(&newer), &newer, &[], 20);
        pages.keep(Stamp::of(&older), &older, &[], 10);
        let id = ItemId::provider("p.1");
        assert_eq!(pages.read(&id).unwrap().playlist.track_count, 2);
        assert_eq!(
            pages.stamps(&[id, ItemId::provider("p.2")]),
            vec![Some(Stamp::of(&newer)), None]
        );
        pages.remove(&newer.id);
        assert!(pages.read(&newer.id).is_none());
        pages.keep(Stamp::of(&newer), &newer, &[], 30);
        pages.clear();
        assert!(pages.read(&newer.id).is_none());
    }
}
