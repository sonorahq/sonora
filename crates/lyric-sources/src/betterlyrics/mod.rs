use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use serde::Deserialize;

use lyrics::ttml;
use music::{LyricsHit, LyricsProvider, LyricsQuery};

const SOURCE: &str = "BetterLyrics";
const LOOKUP: &str = "https://lyrics-api.boidu.dev/getLyrics";
/// How long one lookup may take, body included, since the shared client sets no timeout.
const TIMEOUT: Duration = Duration::from_secs(10);
/// TTML sheets are timed word by word, so they rank above plain catalogue matches and are never
/// reshaped to another source's lines.
const TRUST: u32 = 140;
const AGENT: &str = concat!(
    "sonora/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/sonorahq/sonora; team@sonorahq.org)"
);

/// BetterLyrics, which serves TTML word-synced lyrics by title, artist, duration and album.
pub struct BetterLyrics {
    http: reqwest::Client,
}

impl BetterLyrics {
    /// Sends every request through `http`, which the app shares between its lyrics sources.
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    /// Requests a TTML sheet for `query`, narrowed to `album` when given. Returns `None` when the
    /// service has no sheet for that lookup.
    async fn fetch(&self, query: &LyricsQuery, album: Option<&str>) -> Result<Option<String>> {
        let duration = query.duration.as_secs().to_string();
        let mut params = vec![("s", query.title.as_str()), ("a", query.artist.as_str())];
        if !query.duration.is_zero() {
            params.push(("d", duration.as_str()));
        }
        if let Some(album) = album {
            params.push(("al", album));
        }

        let response = self
            .http
            .get(LOOKUP)
            .query(&params)
            .header("User-Agent", AGENT)
            .header("Accept", "application/json")
            .timeout(TIMEOUT)
            .send()
            .await
            .context("cannot reach betterlyrics")?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::NO_CONTENT {
            return Ok(None);
        }
        if !status.is_success() {
            anyhow::bail!("betterlyrics answered with status {status}");
        }
        let reply: Reply = response
            .json()
            .await
            .context("cannot read the betterlyrics response")?;
        Ok((!reply.ttml.trim().is_empty()).then_some(reply.ttml))
    }
}

#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    ttml: String,
}

#[async_trait]
impl LyricsProvider for BetterLyrics {
    fn name(&self) -> &'static str {
        SOURCE
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let album = query
            .album
            .as_deref()
            .map(str::trim)
            .filter(|album| !album.is_empty());
        let mut raw = self.fetch(query, album).await?;
        if raw.is_none() && album.is_some() {
            raw = self.fetch(query, None).await?;
        }
        let Some(raw) = raw else {
            return Ok(Vec::new());
        };

        let sheet = ttml::parse(&raw)?;
        if sheet.lyrics.is_empty() {
            return Ok(Vec::new());
        }

        Ok(vec![LyricsHit {
            source: SOURCE,
            trust: TRUST,
            lyrics: sheet.lyrics,
            instrumental: false,
            title: query.title.clone(),
            artist: query.artist.clone(),
            album: query.album.clone(),
            duration: (!query.duration.is_zero()).then_some(query.duration),
            writers: sheet.writers,
            attribution: None,
        }])
    }
}
