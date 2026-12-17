use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use jiff::{Timestamp, fmt::rfc2822::DateTimeParser};
use reqwest::{StatusCode, header};
use serde::Deserialize;

use music::{Isrc, LyricMatch, LyricsSearchSource, MatchKey, ReleaseDate, Throttled};

use super::{AGENT, LrcRed, SOURCE};

const ENDPOINT: &str = "https://lrc.red/search.json";
const TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_COOLDOWN: Duration = Duration::from_secs(60);

/// The first page of the service's reverse search.
#[derive(Deserialize)]
struct SearchPage {
    hits: Vec<SearchHit>,
}

/// A recording and unverified excerpt as lrc.red sends them.
#[derive(Deserialize)]
struct SearchHit {
    isrc: String,
    title: String,
    artist: String,
    album: Option<String>,
    year: Option<i32>,
    duration: Option<f64>,
    cover: Option<String>,
    line: Option<String>,
}

#[async_trait]
impl LyricsSearchSource for LrcRed {
    fn name(&self) -> &'static str {
        SOURCE
    }

    async fn search(&self, text: &str) -> Result<Vec<LyricMatch>> {
        let cooling_down = self
            .search_cooldown
            .lock()
            .await
            .is_some_and(|(start, wait)| start.elapsed() < wait);
        if cooling_down {
            return Err(
                anyhow::Error::new(Throttled).context("lrc.red lyrics search is cooling down")
            );
        }

        let response = self
            .http
            .get(ENDPOINT)
            .query(&[("q", text), ("in", "lyrics")])
            .header(header::USER_AGENT, AGENT)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("cannot reach lrc.red lyrics search")?;

        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let value = response.headers().get(header::RETRY_AFTER);
            let cooldown = (Instant::now(), retry_after(value, Timestamp::now()));
            *self.search_cooldown.lock().await = Some(cooldown);
            return Err(anyhow::Error::new(Throttled)
                .context("lrc.red lyrics search answered with status 429"));
        }
        if !status.is_success() {
            bail!("lrc.red lyrics search answered with status {status}");
        }
        let page: SearchPage = response
            .json()
            .await
            .map_err(|_| anyhow::anyhow!("cannot read the lrc.red lyrics search response"))?;
        Ok(page.hits.into_iter().map(LyricMatch::from).collect())
    }
}

impl From<SearchHit> for LyricMatch {
    fn from(hit: SearchHit) -> Self {
        let isrc = Isrc::read(&hit.isrc);
        Self {
            key: MatchKey {
                source: SOURCE,
                id: isrc
                    .as_ref()
                    .map_or(hit.isrc, |code| code.as_str().to_owned()),
            },
            isrc,
            title: hit.title,
            artist: hit.artist,
            album: hit.album.filter(|album| !album.is_empty()),
            release_date: hit
                .year
                .and_then(|year| ReleaseDate::from_parts(year, 0, 0)),
            duration: hit
                .duration
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                .filter(|duration| !duration.is_zero()),
            cover: hit.cover.filter(|cover| cover.starts_with("https://")),
            excerpt: hit.line.unwrap_or_default(),
        }
    }
}

/// Retry-After carries either seconds or an HTTP date. Use a short cooldown when it is absent.
fn retry_after(value: Option<&header::HeaderValue>, now: Timestamp) -> Duration {
    let Some(value) = value.and_then(|value| value.to_str().ok()).map(str::trim) else {
        return DEFAULT_COOLDOWN;
    };
    if let Ok(seconds) = value.parse::<u64>() {
        return Duration::from_secs(seconds);
    }
    DateTimeParser::new()
        .parse_timestamp(value)
        .map_or(DEFAULT_COOLDOWN, |date| {
            Duration::try_from(date.duration_since(now)).unwrap_or_default()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_first_page_with_raw_excerpt() {
        let page: SearchPage = serde_json::from_str(include_str!("search.json")).unwrap();
        let hit = LyricMatch::from(page.hits.into_iter().next().unwrap());
        assert_eq!(hit.isrc.as_ref().map(Isrc::as_str), Some("GBUM71100986"));
        assert_eq!(
            hit.title,
            "Bohemian Rhapsody (Operatic Section / 2011 A Cappella Mix)"
        );
        assert_eq!(hit.artist, "Queen");
        assert_eq!(
            hit.album.as_deref(),
            Some("Queen 40: Limited Edition Collector's Box Set, Vol. 1")
        );
        assert_eq!(hit.release_date, Some(ReleaseDate::Year(1975)));
        assert_eq!(hit.duration, Some(Duration::from_millis(64_969)));
        assert_eq!(
            hit.cover.as_deref(),
            Some("https://lrc.red/s/GBUM71100986.webp")
        );
        assert_eq!(hit.excerpt, "I see a little sillouette of a man…");
    }

    #[test]
    fn keeps_hits_with_unusable_metadata() {
        let page: SearchPage = serde_json::from_str(
            r#"{"hits":[{"isrc":"gbUM71100986","title":"Song","artist":"Artist","duration":-1,"cover":"/cover.webp"}]}"#,
        )
        .unwrap();
        let hit = LyricMatch::from(page.hits.into_iter().next().unwrap());
        assert!(hit.isrc.is_some_and(|isrc| isrc.as_str() == "GBUM71100986"));
        assert_eq!(hit.duration, None);
        assert_eq!(hit.album, None);
        assert_eq!(hit.cover, None);
        assert!(hit.excerpt.is_empty());
    }

    #[test]
    fn reads_retry_after_seconds_and_http_dates() {
        let now = "2026-03-04T12:00:00Z".parse().unwrap();
        for (value, seconds) in [
            ("45", 45),
            ("Wed, 04 Mar 2026 12:02:00 GMT", 120),
            ("Wed, 04 Mar 2026 11:58:00 GMT", 0),
            ("invalid", 60),
        ] {
            let value = header::HeaderValue::from_static(value);
            assert_eq!(retry_after(Some(&value), now), Duration::from_secs(seconds));
        }
        assert_eq!(retry_after(None, now), DEFAULT_COOLDOWN);
    }
}
