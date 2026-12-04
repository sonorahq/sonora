use anyhow::{Context as _, Result};
use async_trait::async_trait;
use lyrics::catalog;
use music::{Lyrics, LyricsHit, LyricsProvider, LyricsQuery};
use serde_json::{Value, json};
use tokio::sync::OnceCell;
use ytmusic::{Client, YtMusic, nav::Nav as _, parse::find_renderers};

const SOURCE: &str = "YouTube Music";

/// Looks up public lyrics with a guest client, initialized on the first lookup.
pub struct YouTubeLyrics {
    api: OnceCell<YtMusic>,
}

impl YouTubeLyrics {
    pub fn new() -> Self {
        Self {
            api: OnceCell::new(),
        }
    }

    /// Builds the client on the blocking pool because reqwest reads the system root store.
    async fn api(&self) -> Result<&YtMusic> {
        self.api
            .get_or_try_init(|| async {
                tokio::task::spawn_blocking(YtMusic::anonymous)
                    .await
                    .context("cannot build the youtube lyrics client")
            })
            .await
    }

    async fn sheet(api: &YtMusic, id: &str) -> Result<Option<Lyrics>> {
        let next = api
            .execute(
                "next",
                Client::Music,
                json!({
                    "videoId": id,
                    "playlistId": format!("RDAMVM{id}"),
                    "enablePersistentPlaylistPanel": true,
                }),
            )
            .await?;
        let Some(browse) = browse_id(&next) else {
            return Ok(None);
        };
        let response = api
            .execute("browse", Client::Music, json!({"browseId": browse}))
            .await?;
        Ok(find_renderers(&response, "musicDescriptionShelfRenderer")
            .into_iter()
            .filter_map(|shelf| shelf.run_text(&["description"]))
            .find(|text| !text.trim().is_empty())
            .map(lyrics::plain))
    }
}

impl Default for YouTubeLyrics {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl LyricsProvider for YouTubeLyrics {
    fn name(&self) -> &'static str {
        SOURCE
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let api = self.api().await?;
        if let Some(id) = query.id_for("youtube")
            && let Some(sheet) = Self::sheet(api, id).await?
        {
            return Ok(vec![catalog::hit(SOURCE, query, sheet)]);
        }
        // Videos can lack lyrics even when the corresponding album recording has them. The search
        // goes out signed out so it stays out of the account's search history.
        let tracks = api
            .search_songs_with(&format!("{} {}", query.title, query.artist), false)
            .await?
            .into_iter()
            .enumerate()
            .map(|(index, track)| super::wire::track(track, index as u32))
            .collect();
        let mut hits = Vec::new();
        for (id, mut hit) in catalog::candidates(SOURCE, query, tracks) {
            if query.id_for("youtube") == Some(id.as_str()) {
                continue;
            }
            if let Some(sheet) = Self::sheet(api, &id).await? {
                hit.lyrics = sheet;
                hits.push(hit);
            }
        }
        Ok(hits)
    }
}

fn browse_id(next: &Value) -> Option<&str> {
    find_renderers(next, "browseEndpoint")
        .into_iter()
        .find_map(|endpoint| {
            let kind = endpoint.str_at(&[
                "browseEndpointContextSupportedConfigs",
                "browseEndpointContextMusicConfig",
                "pageType",
            ]);
            let id = endpoint.str_at(&["browseId"])?;
            (kind == Some("MUSIC_PAGE_TYPE_TRACK_LYRICS") || id.starts_with("MPLYt")).then_some(id)
        })
}
