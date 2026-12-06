use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::Result;
use async_trait::async_trait;
use music::features::AiMarks;
use music::{Track, TrackId};
use spotifyapis::proto::extended_metadata::{ExtensionKind, Reputation};

use crate::collection::{self, BATCH};
use crate::session::Session;

const ARTIST_PREFIX: &str = "spotify:artist:";

/// Spotify's AI marks. Spotify marks artists it believes are AI personas rather than songs,
/// so a track counts as made by AI when one of its artists is marked. Each artist's answer is
/// kept for the rest of the session.
pub struct Marks {
    session: Session,
    artists: Mutex<HashMap<String, bool>>,
}

impl Marks {
    pub fn new(session: Session) -> Self {
        Self {
            session,
            artists: Mutex::new(HashMap::new()),
        }
    }

    fn known(&self) -> MutexGuard<'_, HashMap<String, bool>> {
        self.artists.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl AiMarks for Marks {
    async fn made_by_ai(&self, tracks: &[Track]) -> Result<Vec<TrackId>> {
        let unknown: Vec<String> = {
            let known = self.known();
            let mut seen = HashSet::new();
            artist_ids(tracks)
                .filter(|artist| !known.contains_key(*artist) && seen.insert(*artist))
                .map(|artist| format!("{ARTIST_PREFIX}{artist}"))
                .collect()
        };
        if !unknown.is_empty() {
            let answered = collection::project(
                &self.session,
                &unknown,
                ExtensionKind::OnPlatformReputation,
                BATCH,
                |_, reputation: Reputation| {
                    Some(
                        reputation
                            .verification
                            .is_some_and(|verified| verified.ai_persona.is_some()),
                    )
                },
            )
            .await?;
            let mut known = self.known();
            // an artist Spotify answered nothing for counts as made by people
            for uri in &unknown {
                let marked = answered.get(uri).copied().unwrap_or(false);
                if let Some(artist) = uri.strip_prefix(ARTIST_PREFIX) {
                    known.insert(artist.to_owned(), marked);
                }
            }
        }
        let known = self.known();
        Ok(tracks
            .iter()
            .filter(|track| {
                artist_ids(std::slice::from_ref(track))
                    .any(|artist| known.get(artist) == Some(&true))
            })
            .filter_map(|track| track.id.clone())
            .collect())
    }
}

/// The Spotify ids of every artist credited on `tracks`.
fn artist_ids(tracks: &[Track]) -> impl Iterator<Item = &str> {
    tracks
        .iter()
        .flat_map(|track| track.artist_refs.iter())
        .filter_map(|artist| artist.id.as_ref())
        .map(|artist| artist.as_str())
}
