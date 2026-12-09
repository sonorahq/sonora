use std::collections::HashSet;

use anyhow::Result;
use async_trait::async_trait;
use music::ai_lists::{self, AiSList, Listed};
use music::features::AiMarks;
use music::{ArtistRef, Track, TrackId};
use tokio::sync::OnceCell;

/// The fewest letters an artist name needs before it is matched against AiSList's handles.
const SHORTEST_NAME: usize = 4;

/// AI marks for YouTube Music, which marks no song itself. A song counts as made by AI when a
/// channel it credits is on Soul Over AI's list or AiSList, or when the name of one goes by a
/// handle on AiSList. Both lists are fetched the first time they are needed and kept for the
/// session, and a failed fetch is tried again on the next ask.
pub struct Marks {
    http: net::Http,
    lists: OnceCell<Lists>,
}

/// The two lists as one, Soul Over AI's channel ids folded in with AiSList's.
struct Lists {
    channels: HashSet<String>,
    aislist: AiSList,
}

impl Default for Marks {
    fn default() -> Self {
        Self {
            http: music::tls::client(),
            lists: OnceCell::new(),
        }
    }
}

impl Marks {
    async fn lists(&self) -> Result<&Lists> {
        self.lists
            .get_or_try_init(|| async {
                let http = self.http.client();
                let (listed, mut aislist) = tokio::try_join!(
                    ai_lists::soul_over_ai(&http, Listed::YouTube),
                    ai_lists::aislist(&http),
                )?;
                let mut channels = std::mem::take(&mut aislist.channels);
                channels.extend(listed);
                Ok(Lists { channels, aislist })
            })
            .await
    }
}

impl Lists {
    /// Whether either list names `artist`, by channel id or by handle.
    fn holds(&self, artist: &ArtistRef) -> bool {
        artist
            .id
            .as_ref()
            .is_some_and(|id| self.channels.contains(id.as_str()))
            || self.aislist.names(&artist.name, SHORTEST_NAME)
    }
}

#[async_trait]
impl AiMarks for Marks {
    async fn made_by_ai(&self, tracks: &[Track]) -> Result<Vec<TrackId>> {
        let lists = self.lists().await?;
        Ok(tracks
            .iter()
            .filter(|track| track.artist_refs.iter().any(|artist| lists.holds(artist)))
            .filter_map(|track| track.id.clone())
            .collect())
    }
}
