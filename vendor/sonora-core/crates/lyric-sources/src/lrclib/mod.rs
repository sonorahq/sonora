use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use lyrics::lrc;
use music::answer::Bounded as _;
use music::{Lyrics, LyricsHit, LyricsLine, LyricsProvider, LyricsQuery, LyricsWord, Voice};
use serde::Deserialize;

const SOURCE: &str = "LrcLib";
/// How far a lyricsfile's lines may start from those of the LRC in the same entry before the LRC
/// is used instead.
const DRIFT: Duration = Duration::from_secs(1);
/// Lines a lyricsfile and its LRC must share before their timing is compared at all.
const SHARED: usize = 3;
const ENDPOINT: &str = "https://lrclib.net/api/search";

pub struct LrcLib {
    http: reqwest::Client,
}

impl LrcLib {
    /// Sends every request through `http`, which the app shares between its lyrics sources.
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }
}

#[derive(Deserialize)]
struct Found {
    #[serde(rename = "trackName")]
    track_name: Option<String>,
    #[serde(rename = "artistName")]
    artist_name: Option<String>,
    #[serde(rename = "albumName")]
    album_name: Option<String>,
    duration: Option<f64>,
    #[serde(rename = "plainLyrics")]
    plain: Option<String>,
    #[serde(rename = "syncedLyrics")]
    synced: Option<String>,
    #[serde(default)]
    instrumental: bool,
    lyricsfile: Option<String>,
}

impl Found {
    /// Whether this is the queried track, judged as the lookup judges the hit built from it.
    fn is(&self, query: &LyricsQuery) -> bool {
        lyrics::matches(
            query,
            self.track_name.as_deref().unwrap_or_default(),
            self.artist_name.as_deref().unwrap_or_default(),
            self.length(),
        )
    }

    fn length(&self) -> Option<Duration> {
        self.duration
            .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
    }
}

#[derive(Deserialize)]
struct LyricsFile {
    lines: Option<Vec<FileLine>>,
}

#[derive(Deserialize)]
struct FileLine {
    text: String,
    start_ms: u64,
    end_ms: Option<u64>,
    words: Option<Vec<FileWord>>,
}

#[derive(Deserialize)]
struct FileWord {
    text: String,
    start_ms: u64,
    end_ms: Option<u64>,
}

#[async_trait]
impl LyricsProvider for LrcLib {
    fn name(&self) -> &'static str {
        SOURCE
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let response = self
            .http
            .get(ENDPOINT)
            .query(&[
                ("track_name", query.title.as_str()),
                ("artist_name", query.artist.as_str()),
            ])
            .header("User-Agent", agent::named())
            .send()
            .await
            .context("cannot reach lrclib")?;
        let status = response.status();
        if !status.is_success() {
            anyhow::bail!("lrclib answered with status {status}");
        }
        let found: Vec<Found> = response
            .json_within()
            .await
            .context("cannot read the lrclib response")?;
        // a search lists other songs by the artist too, whose sheets the lookup would drop, so
        // they are never parsed
        Ok(found
            .into_iter()
            .filter(|found| found.is(query))
            .filter_map(hit)
            .collect())
    }
}

fn hit(found: Found) -> Option<LyricsHit> {
    let labelled = found.plain.as_deref().is_some_and(lrc::only_instrumental);
    let synced = found
        .synced
        .as_deref()
        .map(lrc::parse)
        .filter(|lines| !lines.is_empty());
    let sheet = found
        .lyricsfile
        .as_deref()
        .and_then(filed)
        .filter(|filed| synced.as_deref().is_none_or(|synced| agrees(filed, synced)))
        .or(synced)
        .map(|lines| Lyrics::Synced {
            lines: lines.into(),
        })
        .or_else(|| {
            found
                .plain
                .as_deref()
                .filter(|_| !labelled)
                .map(lyrics::plain)
                .filter(|lyrics| !lyrics.is_empty())
        });
    let instrumental = found.instrumental || (sheet.is_none() && labelled);
    let duration = found.length();
    let lyrics = match (sheet, instrumental) {
        (Some(lyrics), _) => lyrics,
        (None, true) => lyrics::plain(""),
        (None, false) => return None,
    };

    Some(LyricsHit {
        source: SOURCE,
        trust: 0,
        lyrics,
        instrumental,
        title: found.track_name.unwrap_or_default(),
        artist: found.artist_name.unwrap_or_default(),
        album: found.album_name.filter(|name| !name.is_empty()),
        duration,
        isrc: None,
        writers: Vec::new(),
        attribution: None,
    })
}

fn filed(text: &str) -> Option<Vec<LyricsLine>> {
    let file: LyricsFile = serde_saphyr::from_str(text)
        .inspect_err(|error| log::warn!("lyrics: cannot read a lrclib lyricsfile: {error}"))
        .ok()?;
    let mut lines: Vec<LyricsLine> = file
        .lines
        .unwrap_or_default()
        .into_iter()
        .filter_map(|line| {
            Some(LyricsLine {
                start: lyrics::stamp(line.start_ms)?,
                end: line.end_ms.and_then(lyrics::stamp),
                words: line.words.and_then(worded),
                text: line.text,
                romanized: None,
                secondary: Vec::new(),
                voice: Voice::Lead,
            })
        })
        .collect();
    lrc::normalize(&mut lines);
    (!lines.is_empty()).then_some(lines)
}

/// Whether a lyricsfile keeps time with the LRC of its own entry. Some entries carry a
/// lyricsfile whose every line starts seconds late, so one whose shared lines sit more than
/// [`DRIFT`] from the LRC at the median loses to it. Fewer than [`SHARED`] shared lines count as
/// agreeing.
fn agrees(filed: &[LyricsLine], synced: &[LyricsLine]) -> bool {
    let keyed: Vec<(String, Duration)> = synced
        .iter()
        .map(|line| (folded(&line.text), line.start))
        .filter(|(key, _)| !key.is_empty())
        .collect();
    let mut gaps: Vec<i128> = filed
        .iter()
        .filter_map(|line| {
            let key = folded(&line.text);
            keyed
                .iter()
                .filter(|(other, _)| *other == key)
                .map(|(_, start)| line.start.as_millis() as i128 - start.as_millis() as i128)
                .min_by_key(|gap| gap.unsigned_abs())
        })
        .collect();
    if gaps.len() < SHARED {
        return true;
    }
    gaps.sort_unstable();
    gaps[gaps.len() / 2].unsigned_abs() <= DRIFT.as_millis()
}

/// A line folded for comparison: its letters and digits, lowercased.
fn folded(text: &str) -> String {
    text.chars()
        .filter(|letter| letter.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn worded(words: Vec<FileWord>) -> Option<Vec<LyricsWord>> {
    let words: Vec<LyricsWord> = words
        .into_iter()
        .filter_map(|word| {
            let start = lyrics::stamp(word.start_ms)?;
            Some(LyricsWord {
                start,
                end: word.end_ms.and_then(lyrics::stamp).unwrap_or(start),
                text: word.text,
            })
        })
        .collect();
    (!words.is_empty()).then_some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_synced_over_plain() {
        let found = Found {
            track_name: Some("Jaded".to_owned()),
            artist_name: Some("Spiritbox".to_owned()),
            album_name: Some("Jaded".to_owned()),
            duration: Some(263.),
            plain: Some("plain".to_owned()),
            synced: Some("[00:01.00] synced".to_owned()),
            lyricsfile: None,
            instrumental: false,
        };

        assert!(hit(found).unwrap().lyrics.synced());
    }

    #[test]
    fn skips_an_entry_without_any_lyrics() {
        let found = Found {
            track_name: Some("Jaded".to_owned()),
            artist_name: Some("Spiritbox".to_owned()),
            album_name: None,
            duration: Some(263.),
            plain: Some("   ".to_owned()),
            synced: None,
            lyricsfile: None,
            instrumental: false,
        };

        assert!(hit(found).is_none());
    }

    #[test]
    fn a_lyricsfile_with_words_beats_the_lrc() {
        let found = Found {
            track_name: Some("Jaded".to_owned()),
            artist_name: Some("Spiritbox".to_owned()),
            album_name: None,
            duration: Some(263.),
            plain: None,
            synced: Some("[00:01.00] line only".to_owned()),
            instrumental: false,
            lyricsfile: Some(
                "version: '1.0'\nmetadata:\n  title: Jaded\n  artist: Spiritbox\nlines:\n- text: 'Hello world'\n  start_ms: 1200\n  end_ms: 2800\n  words:\n  - text: 'Hello '\n    start_ms: 1200\n    end_ms: 1900\n  - text: 'world'\n    start_ms: 1900\n    end_ms: 2800\n"
                    .to_owned(),
            ),
        };

        let lyrics = hit(found).unwrap().lyrics;
        assert!(lyrics.worded());
        let Lyrics::Synced { lines } = &lyrics else {
            unreachable!()
        };
        assert_eq!(lines[0].text, "Hello world");
        assert_eq!(lines[0].end, Some(Duration::from_millis(2800)));
    }

    #[test]
    fn an_empty_lyricsfile_line_preserves_an_instrumental_pause() {
        let lines = filed(
            "lines:\n- text: sung\n  start_ms: 9360\n  end_ms: 11970\n- text: ''\n  start_ms: 11970\n  end_ms: 24160\n- text: next\n  start_ms: 24160\n  end_ms: 27050\n",
        )
        .expect("the lyricsfile is valid");

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].end, Some(Duration::from_millis(11_970)));
        assert_eq!(lines[1].start, Duration::from_millis(24_160));
    }

    #[test]
    fn a_lyricsfile_line_with_null_words_still_parses() {
        let lines = filed(
            "lines:\n- text: 'Birds flying high'\n  start_ms: 5590\n  end_ms: 13350\n  words: null\n- text: 'Sun in the sky'\n  start_ms: 13350\n  end_ms: 18000\n",
        )
        .expect("a line with words: null is valid");

        assert_eq!(lines.len(), 2);
        assert!(lines[0].words.is_none());
        assert_eq!(lines[0].text, "Birds flying high");
    }

    #[test]
    fn a_broken_lyricsfile_falls_back_to_the_lrc() {
        let found = Found {
            track_name: Some("Jaded".to_owned()),
            artist_name: Some("Spiritbox".to_owned()),
            album_name: None,
            duration: Some(263.),
            plain: None,
            synced: Some("[00:01.00] line only".to_owned()),
            lyricsfile: Some(": not yaml [".to_owned()),
            instrumental: false,
        };

        let lyrics = hit(found).unwrap().lyrics;
        assert!(lyrics.synced());
        assert!(!lyrics.worded());
    }
}
