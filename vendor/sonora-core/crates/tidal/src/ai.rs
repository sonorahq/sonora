use anyhow::Result;
use async_trait::async_trait;
use music::features::AiMarks;
use music::{Track, TrackId};

/// Tidal's AI marks, which arrive with every track Tidal lists, so answering asks Tidal nothing.
pub struct Marks;

#[async_trait]
impl AiMarks for Marks {
    async fn made_by_ai(&self, tracks: &[Track]) -> Result<Vec<TrackId>> {
        Ok(tracks
            .iter()
            .filter(|track| track.meta.ai)
            .filter_map(|track| track.id.clone())
            .collect())
    }
}
