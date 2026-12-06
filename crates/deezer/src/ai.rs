use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use anyhow::Result;
use async_trait::async_trait;
use music::features::AiMarks;
use music::{Track, TrackId};

use crate::client::DeezerClient;

/// Deezer's AI marks. Deezer marks albums rather than songs, so a track counts as made by AI
/// when its album is marked, and each album's answer is kept for the rest of the session.
pub struct Marks {
    client: DeezerClient,
    albums: Mutex<HashMap<String, bool>>,
}

impl Marks {
    pub fn new(client: DeezerClient) -> Self {
        Self {
            client,
            albums: Mutex::new(HashMap::new()),
        }
    }

    fn known(&self) -> std::sync::MutexGuard<'_, HashMap<String, bool>> {
        self.albums.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl AiMarks for Marks {
    async fn made_by_ai(&self, tracks: &[Track]) -> Result<Vec<TrackId>> {
        let unknown: Vec<String> = {
            let known = self.known();
            let mut seen = HashSet::new();
            tracks
                .iter()
                .filter_map(|track| track.album_id.as_ref())
                .map(|album| album.as_str())
                .filter(|album| !known.contains_key(*album) && seen.insert(*album))
                .map(str::to_owned)
                .collect()
        };
        if !unknown.is_empty() {
            let asked: Vec<&str> = unknown.iter().map(String::as_str).collect();
            let answered = self.client.albums_made_by_ai(&asked).await?;
            self.known().extend(answered);
        }
        let known = self.known();
        Ok(tracks
            .iter()
            .filter(|track| {
                track
                    .album_id
                    .as_ref()
                    .is_some_and(|album| known.get(album.as_str()) == Some(&true))
            })
            .filter_map(|track| track.id.clone())
            .collect())
    }
}
