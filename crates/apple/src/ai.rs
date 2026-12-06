use std::collections::HashSet;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::features::AiMarks;
use music::{Track, TrackId};
use serde_json::Value;
use tokio::sync::OnceCell;

/// Soul Over AI's list of artists making AI music, published under CC BY 4.0 by Soul Over AI
/// (https://souloverai.com). Apple marks nothing itself, so this list stands in for it. The
/// project stopped updating it in February 2026, so the url names that last build.
const LIST: &str = "https://raw.githubusercontent.com/xoundbyte/soul-over-ai/c9e2e0f036a04d4f9f62b2614912b96bcdc8c017/dist/artists.json";
/// The first year songs made by AI reached streaming services in numbers. Apple sometimes files
/// a newer AI project under an older band of the same name, so a listed artist's songs from
/// before this year, or with no date at all, are left alone.
const FIRST_AI_YEAR: u32 = 2023;

/// AI marks for Apple Music, read from Soul Over AI's list by the catalog artist id a song
/// credits. The list is fetched the first time it is needed and kept for the session, and a
/// failed fetch is tried again on the next ask.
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
            .get_or_try_init(|| async {
                let list: Value = self
                    .http
                    .get(LIST)
                    .send()
                    .await
                    .context("cannot reach the list of ai artists")?
                    .error_for_status()
                    .context("the list of ai artists is not there")?
                    .json()
                    .await
                    .context("the list of ai artists is not json")?;
                Ok(listed(&list))
            })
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

/// The Apple artist ids of the list. An entry the list took back is left out, and so is an
/// artist who says AI made only parts of their songs, such as the mastering or the lyrics.
fn listed(list: &Value) -> HashSet<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter(|artist| artist["removed"].as_bool() != Some(true))
        .filter(|artist| artist["disclosure"].as_str() != Some("partial"))
        .filter_map(|artist| artist["apple"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}
