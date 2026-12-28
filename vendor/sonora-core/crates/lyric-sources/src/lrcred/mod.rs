use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use serde::Deserialize;

use lyrics::ttml;
use music::answer::Bounded as _;
use music::{Isrc, LyricsHit, LyricsProvider, LyricsQuery};

const SOURCE: &str = lyrics::LRC_RED;
const SEARCH: &str = "https://lrc.red/api/v1";
const TRUST: u32 = 180;

/// The lrc.red catalogue of Apple Music lyrics. Its terms ask every client to name itself with a
/// link and a contact email in the User-Agent.
pub struct LrcRed {
    http: reqwest::Client,
}

impl LrcRed {
    /// Sends every request through `http`, which the app shares between its lyrics sources.
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    /// The catalogue's entry for the queried recording, looked up by its ISRC. The catalogue
    /// ignores every other parameter next to a code, so the names are never sent along.
    async fn recording(&self, query: &LyricsQuery) -> Result<Vec<Match>> {
        let Some(isrc) = &query.isrc else {
            return Ok(Vec::new());
        };
        let mut found = self.list(&[("isrc", isrc.as_str())]).await?;
        found.retain(|found| {
            let isrc = found.isrc.as_deref().and_then(Isrc::read);
            lyrics::same_recording(query, isrc.as_ref(), found.duration())
        });
        Ok(found)
    }

    /// Looks the song up by its names, on its album first and on any album after that.
    async fn named(&self, query: &LyricsQuery) -> Result<Vec<Match>> {
        let album = query.album.as_deref().filter(|album| !album.is_empty());
        let found = self.find(query, album).await?;
        if !found.is_empty() || album.is_none() {
            return Ok(found);
        }
        log::debug!(
            "lyrics: apple catalogue found no album match for {}, retrying without the album",
            query.title
        );
        self.find(query, None).await
    }

    /// Searches the catalogue by title, artist and length, narrowed to `album` when given, and
    /// keeps the results for the queried song. The catalogue may name an album edition
    /// differently or answer with another artist's song from that album, so a caller can retry
    /// without it.
    async fn find(&self, query: &LyricsQuery, album: Option<&str>) -> Result<Vec<Match>> {
        let duration = query.duration.as_secs().to_string();
        let mut params = vec![
            ("track", query.title.as_str()),
            ("artist", query.artist.as_str()),
        ];
        if let Some(album) = album {
            params.push(("album", album));
        }
        if !query.duration.is_zero() {
            params.push(("duration", duration.as_str()));
        }

        let mut found = self.list(&params).await?;
        found.retain(|found| {
            lyrics::matches(
                query,
                &found.track_name,
                &found.artist_name,
                found.duration(),
            )
        });
        Ok(found)
    }

    /// What the catalogue lists for `params`, unfiltered.
    async fn list(&self, params: &[(&str, &str)]) -> Result<Vec<Match>> {
        let response = self
            .http
            .get(SEARCH)
            .query(params)
            .header("User-Agent", agent::reachable())
            .send()
            .await
            .context("cannot reach the apple lyrics catalogue")?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if !status.is_success() {
            anyhow::bail!("the apple lyrics catalogue answered with status {status}");
        }
        let found: Found = response
            .json_within()
            .await
            .context("cannot read the apple lyrics catalogue response")?;
        Ok(found.results)
    }

    async fn sheet(&self, url: &str) -> Result<String> {
        if !url.starts_with("https://") {
            anyhow::bail!("the apple lyrics catalogue offered an insecure sheet");
        }
        let response = self
            .http
            .get(url)
            .header("User-Agent", agent::reachable())
            .send()
            .await
            .context("cannot reach the apple lyrics sheet")?;
        let status = response.status();
        if !status.is_success() {
            anyhow::bail!("the apple lyrics sheet answered with status {status}");
        }
        response
            .text_within()
            .await
            .context("cannot read the apple lyrics sheet")
    }
}

#[derive(Deserialize)]
struct Found {
    #[serde(default)]
    results: Vec<Match>,
}

#[derive(Deserialize)]
struct Match {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    /// Null for a recording the catalogue files under no album.
    album_name: Option<String>,
    #[serde(default)]
    duration: u64,
    isrc: Option<String>,
    #[serde(default)]
    timing_type: String,
    #[serde(rename = "lyricsUrl")]
    lyrics_url: Option<String>,
}

/// How closely a sheet follows the song, the best kind first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Timing {
    Words,
    Lines,
    Untimed,
}

impl Match {
    fn timing(&self) -> Timing {
        match self.timing_type.as_str() {
            "word" | "syllable" => Timing::Words,
            "line" => Timing::Lines,
            _ => Timing::Untimed,
        }
    }

    fn duration(&self) -> Option<Duration> {
        (self.duration > 0).then(|| Duration::from_secs(self.duration))
    }
}

#[async_trait]
impl LyricsProvider for LrcRed {
    fn name(&self) -> &'static str {
        SOURCE
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let (mut found, failed) = match self.recording(query).await {
            Ok(found) => (found, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        // Over half the catalogue has no timing, so an untimed sheet of the recording only stands
        // when the names find no timed one.
        if found.iter().all(|found| found.timing() == Timing::Untimed) {
            match self.named(query).await {
                Ok(named) => found.extend(named),
                Err(error) if found.is_empty() => return Err(error),
                Err(error) => log::debug!("lyrics: cannot look the song up by name: {error:#}"),
            }
        }
        // An empty answer is remembered, so a lookup that broke off must not pass for one.
        if found.is_empty()
            && let Some(error) = failed
        {
            return Err(error);
        }
        found.sort_by_key(Match::timing);
        let Some((best, url)) = found
            .iter()
            .find_map(|found| Some((found, found.lyrics_url.as_deref()?)))
        else {
            return Ok(Vec::new());
        };

        let sheet = ttml::parse(&self.sheet(url).await?)?;
        if sheet.lyrics.is_empty() {
            return Ok(Vec::new());
        }

        Ok(vec![LyricsHit {
            source: SOURCE,
            trust: TRUST,
            lyrics: sheet.lyrics,
            instrumental: false,
            title: best.track_name.clone(),
            artist: best.artist_name.clone(),
            album: best.album_name.clone().filter(|album| !album.is_empty()),
            duration: best.duration(),
            isrc: best.isrc.as_deref().and_then(Isrc::read),
            writers: sheet.writers,
            attribution: None,
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_song_without_an_album_does_not_spoil_the_answer() {
        let found: Found = serde_json::from_str(
            r#"{"results":[{"album_name":null,"artist_name":"Lil Nas X, Jack Harlow",
            "duration":214,"id":"US23A1904684","isrc":"US23A1904684",
            "lyricsUrl":"https://lrc.red/s/US23A1904684.ttml","timing_type":"line",
            "track_name":"Industry Baby (Mixed)"}],"source":"HIT-LRC-RED","total":1}"#,
        )
        .unwrap();
        assert_eq!(found.results[0].album_name, None);
    }
}
