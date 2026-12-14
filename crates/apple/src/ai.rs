use std::collections::HashSet;

use anyhow::Result;
use async_trait::async_trait;
use music::ai_lists::{self, Listed};
use music::features::AiMarks;
use music::{Track, TrackId};
use tokio::sync::OnceCell;

/// The first year songs made by AI reached streaming services in numbers. Apple sometimes files
/// a newer AI project under an older band of the same name, so a listed artist's songs from
/// before this year, or with no date at all, are left alone.
const FIRST_AI_YEAR: u32 = 2023;

/// AI marks for Apple Music, read from Soul Over AI's list by the catalog artist id a song
/// credits, since Apple marks nothing itself. The list is fetched the first time it is needed
/// and kept for the session, and a failed fetch is tried again on the next ask.
pub struct Marks {
    http: reqwest::Client,
    artists: OnceCell<HashSet<String>>,
}

impl Marks {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            artists: OnceCell::new(),
        }
    }

    async fn artists(&self) -> Result<&HashSet<String>> {
        self.artists
            .get_or_try_init(|| ai_lists::soul_over_ai(&self.http, Listed::Apple))
            .await
    }
}

#[async_trait]
impl AiMarks for Marks {
    async fn made_by_ai(&self, tracks: &[Track]) -> Result<Vec<TrackId>> {
        let artists = self.artists().await?;
        Ok(tracks
            .iter()
            .filter(|track| {
                track
                    .release_date
                    .is_some_and(|date| date.year() >= FIRST_AI_YEAR)
            })
            .filter(|track| {
                track
                    .artist_refs
                    .iter()
                    .filter_map(|artist| artist.id.as_ref())
                    .any(|artist| artists.contains(artist.as_str()))
            })
            .filter_map(|track| track.id.clone())
            .collect())
    }
}
