//! Genius, the crowd-annotated lyrics catalogue. Genius sheets carry no timestamps, so every
//! hit is plain text: the search lists candidate songs and each song's embed script, the one
//! Genius gives sites to show its lyrics, carries the sheet.

mod embed;

use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use lyrics::lrc;
use music::{LyricsAttribution, LyricsHit, LyricsProvider, LyricsQuery};
use serde::Deserialize;
use tokio::task::JoinSet;

const SOURCE: &str = "Genius";
const SEARCH: &str = "https://genius.com/api/search/song";
const SITE: &str = "https://genius.com";
const CANDIDATES: usize = 3;
const PAGE_SIZE: &str = "8";
/// Genius can be slow under load, and the shared client sets no timeout.
const TIMEOUT: Duration = Duration::from_secs(15);
const AGENT: &str = concat!(
    "sonora/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/sonorahq/sonora)"
);

pub struct Genius {
    http: reqwest::Client,
}

impl Genius {
    /// Sends every request through `http`, which the app shares between its lyrics sources.
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    /// Fetches the song's embed script and reads its lyrics, unless the search already marked
    /// it instrumental, in which case nothing is fetched.
    async fn sheet(&self, song: &Song) -> Result<Option<LyricsHit>> {
        if song.instrumental {
            return Ok(hit(song, None));
        }
        if song.id == 0 {
            anyhow::bail!("genius listed {} without a song id", song.path);
        }
        let url = format!("{SITE}/songs/{}/embed.js", song.id);
        let response = self
            .http
            .get(&url)
            .header("User-Agent", AGENT)
            .header("Accept", "text/javascript")
            .timeout(TIMEOUT)
            .send()
            .await
            .context("cannot reach genius")?;
        let status = response.status();
        if !status.is_success() {
            anyhow::bail!("genius answered with status {status} for {}", song.path);
        }
        let script = response
            .text()
            .await
            .context("cannot read the genius embed script")?;
        let Some(text) = embed::lyrics(&script) else {
            return Ok(None);
        };
        Ok(hit(song, Some(&text)))
    }
}

#[derive(Deserialize)]
struct SearchAnswer {
    response: Option<SearchResult>,
}

#[derive(Deserialize)]
struct SearchResult {
    #[serde(default)]
    sections: Vec<Section>,
}

#[derive(Deserialize)]
struct Section {
    #[serde(default)]
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    #[serde(default, rename = "type")]
    kind: String,
    result: Option<Song>,
}

#[derive(Deserialize)]
struct Song {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "primary_artist_names")]
    primary_artist_names: String,
    #[serde(default, rename = "artist_names")]
    artist_names: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    instrumental: bool,
}

impl Song {
    /// The artist Genius credits first, or every credited artist when it names no lead one.
    fn artist(&self) -> &str {
        match self.primary_artist_names.is_empty() {
            true => &self.artist_names,
            false => &self.primary_artist_names,
        }
    }

    /// Whether this is the queried track, judged as the lookup judges the hit built from it.
    /// Genius lists no length, so the length is never compared. A song whose path leaves the
    /// site is never taken, since the hit links that path as its Genius page.
    fn is(&self, query: &LyricsQuery) -> bool {
        self.path.starts_with('/')
            && !self.path.starts_with("//")
            && lyrics::matches(query, &self.title, self.artist(), None)
    }
}

#[async_trait]
impl LyricsProvider for Genius {
    fn name(&self) -> &'static str {
        SOURCE
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let wanted = format!("{} {}", query.title, query.artist);
        let response = self
            .http
            .get(SEARCH)
            .query(&[("q", wanted.as_str()), ("per_page", PAGE_SIZE)])
            .header("User-Agent", AGENT)
            .header("Accept", "application/json")
            .timeout(TIMEOUT)
            .send()
            .await
            .context("cannot reach genius")?;
        let status = response.status();
        if !status.is_success() {
            anyhow::bail!("genius answered with status {status}");
        }
        let answer: SearchAnswer = response
            .json()
            .await
            .context("cannot read the genius search response")?;
        let songs = answer
            .response
            .map(|response| response.sections)
            .unwrap_or_default()
            .into_iter()
            .flat_map(|section| section.hits)
            .filter(|hit| hit.kind == "song")
            .filter_map(|hit| hit.result)
            .collect::<Vec<_>>();

        let mut picked: Vec<Song> = Vec::new();
        // a song the lookup would drop for not being the track is never fetched
        for song in songs.into_iter().filter(|song| song.is(query)) {
            if picked.len() >= CANDIDATES || picked.iter().any(|other| other.path == song.path) {
                continue;
            }
            picked.push(song);
        }
        if picked.is_empty() {
            return Ok(Vec::new());
        }

        let mut tasks = JoinSet::new();
        for (index, song) in picked.into_iter().enumerate() {
            let genius = Self {
                http: self.http.clone(),
            };
            tasks.spawn(async move {
                let found = genius.sheet(&song).await.inspect_err(|error| {
                    log::warn!("lyrics: genius did not hand over {}: {error:#}", song.path);
                });
                (index, found)
            });
        }

        let mut found: Vec<(usize, Result<Option<LyricsHit>>)> = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            if let Ok(answer) = joined {
                found.push(answer);
            }
        }
        // answers arrive as their scripts finish, so restore the order the search listed them in
        found.sort_by_key(|(index, _)| *index);

        let mut hits = Vec::new();
        let mut failure = None;
        for (_, answer) in found {
            match answer {
                Ok(Some(hit)) => hits.push(hit),
                Ok(None) => {}
                Err(error) => failure = failure.or(Some(error)),
            }
        }
        // a sheet that failed is not the same as a catalogue with nothing to offer: leaving the
        // error out here would have the lookup remember Genius as answered with no sheet
        if hits.is_empty()
            && let Some(error) = failure
        {
            return Err(error);
        }
        Ok(hits)
    }
}

/// Builds the hit for `song` from its sheet text. `None` text means the search already marked
/// the song instrumental and no script was fetched.
fn hit(song: &Song, text: Option<&str>) -> Option<LyricsHit> {
    let labelled = text.is_some_and(lrc::only_instrumental);
    let quiet = song.instrumental || labelled;
    let lyrics = match quiet {
        true => lyrics::plain(""),
        false => lyrics::plain(text?),
    };
    if lyrics.is_empty() && !quiet {
        return None;
    }

    Some(LyricsHit {
        source: SOURCE,
        trust: 0,
        lyrics,
        instrumental: quiet,
        title: song.title.clone(),
        artist: song.artist().to_owned(),
        album: None,
        duration: None,
        writers: Vec::new(),
        attribution: Some(LyricsAttribution {
            page: format!("{SITE}{}", song.path),
            submitter: None,
        }),
        language: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(path: &str) -> Song {
        Song {
            id: 1063,
            title: "Bohemian Rhapsody".into(),
            primary_artist_names: "Queen".into(),
            artist_names: "Queen".into(),
            path: path.into(),
            instrumental: false,
        }
    }

    fn query(title: &str, artist: &str) -> LyricsQuery {
        LyricsQuery {
            title: title.into(),
            artist: artist.into(),
            album: None,
            duration: Duration::ZERO,
            track: None,
        }
    }

    #[test]
    fn only_genius_song_paths_are_taken() {
        assert!(song("/Queen-bohemian-rhapsody-lyrics").is(&query("Bohemian Rhapsody", "Queen")));
        assert!(
            !song("/Queen-bohemian-rhapsody-lyrics").is(&query("Bohemian Rhapsody", "The Muppets"))
        );
        assert!(!song("https://evil.example/x").is(&query("Bohemian Rhapsody", "Queen")));
        assert!(!song("//evil.example/x").is(&query("Bohemian Rhapsody", "Queen")));
    }

    #[test]
    fn a_hit_links_its_genius_page_and_reads_plain_text() {
        let hit = hit(
            &song("/Queen-bohemian-rhapsody-lyrics"),
            Some("Is this the real life?"),
        )
        .expect("the sheet has lyrics");
        assert!(!hit.lyrics.synced());
        assert!(!hit.instrumental);
        assert_eq!(
            hit.attribution.unwrap().page,
            "https://genius.com/Queen-bohemian-rhapsody-lyrics"
        );
    }

    #[test]
    fn an_instrumental_song_needs_no_script_and_a_blank_sheet_is_dropped() {
        let mut quiet = song("/x-lyrics");
        quiet.instrumental = true;
        assert!(hit(&quiet, None).expect("instrumental").instrumental);
        assert!(hit(&song("/x-lyrics"), None).is_none());
        assert!(hit(&song("/x-lyrics"), Some("   ")).is_none());
        assert!(
            hit(&song("/x-lyrics"), Some("[Instrumental]"))
                .expect("labelled")
                .instrumental
        );
    }
}
