use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use serde::Deserialize;

use lyrics::{lrc, ttml};
use music::answer::Bounded as _;
use music::{
    Isrc, Lyrics, LyricsAttribution, LyricsHit, LyricsProvider, LyricsQuery, LyricsSubmitter,
};

const SOURCE: &str = lyrics::UNISON;
const LOOKUP: &str = "https://unison.betterlyrics.org/lyrics";
const SITE: &str = "https://unison.betterlyrics.org";
/// How long one lookup may take, body included, since the shared client sets no timeout.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Community sheets are timed by hand, so they rank above the catalogue matches of the streaming
/// services and are never reshaped to another source's lines.
const TRUST: u32 = 120;
/// The track id parameters Unison resolves through BiniLink, by the provider kind they belong to.
const LINKED: [(&str, &str); 3] = [
    ("spotify", "spotify"),
    ("apple", "apple_music"),
    ("tidal", "tidal"),
];

/// Unison, the crowdsourced lyrics database of Better Lyrics, which serves the top-voted sheet
/// for a song. Its license asks every app to credit Unison and the sheet's submitter with links.
pub struct Unison {
    http: reqwest::Client,
}

impl Unison {
    /// Sends every request through `http`, which the app shares between its lyrics sources.
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    /// Asks for the top sheet. A video id is looked up alone, while a provider track id falls
    /// back to title and artist on Unison's side.
    async fn lookup(&self, params: &[(&str, &str)]) -> Result<Reply> {
        let response = self
            .http
            .get(LOOKUP)
            .query(params)
            .header("User-Agent", agent::reachable())
            .timeout(TIMEOUT)
            .send()
            .await
            .context("cannot reach unison")?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(Reply::Missing);
        }
        if status == reqwest::StatusCode::SERVICE_UNAVAILABLE {
            return Ok(Reply::Pending);
        }
        if !status.is_success() {
            anyhow::bail!("unison answered with status {status}");
        }
        let found: Found = response
            .json_within()
            .await
            .context("cannot read the unison response")?;
        Ok(found
            .data
            .map_or(Reply::Missing, |answer| Reply::Found(Box::new(answer))))
    }
}

/// What one lookup came back with.
enum Reply {
    Found(Box<Answer>),
    Missing,
    /// BiniLink is still linking a provider id, or is down, so only title and artist can answer
    /// for now.
    Pending,
}

#[derive(Deserialize)]
struct Found {
    data: Option<Answer>,
}

/// The top sheet Unison holds for a song.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    #[serde(default)]
    video_id: String,
    #[serde(default)]
    song: String,
    #[serde(default)]
    artist: String,
    album: Option<String>,
    isrc: Option<String>,
    #[serde(default)]
    lyrics: String,
    #[serde(default)]
    format: String,
    submitter: Option<Submitter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Submitter {
    key_id: String,
    display_name: String,
}

#[async_trait]
impl LyricsProvider for Unison {
    fn name(&self) -> &'static str {
        SOURCE
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let duration = query.duration.as_secs().to_string();
        let mut named = vec![
            ("song", query.title.as_str()),
            ("artist", query.artist.as_str()),
        ];
        if !query.duration.is_zero() {
            named.push(("duration", duration.as_str()));
        }
        // Unison looks the code up first and goes by the names when it holds no such recording.
        if let Some(isrc) = &query.isrc {
            named.push(("isrc", isrc.as_str()));
        }
        let ids = ids(query);
        let video = ids.iter().any(|(param, _)| *param == "v");
        let reply = match ids.is_empty() {
            true => self.lookup(&named).await?,
            false => match self.lookup(&[ids, named.clone()].concat()).await? {
                Reply::Missing if video => self.lookup(&named).await?,
                Reply::Pending => self.lookup(&named).await?,
                reply => reply,
            },
        };
        match reply {
            Reply::Found(answer) => Ok(answer.hit().into_iter().collect()),
            Reply::Missing => Ok(Vec::new()),
            Reply::Pending => anyhow::bail!("unison is not ready to answer yet"),
        }
    }
}

impl Answer {
    /// The answer as a hit credited to its page and submitter, or `None` when the sheet is empty
    /// or does not read.
    fn hit(self) -> Option<LyricsHit> {
        let (lyrics, writers) = match self.format.as_str() {
            "ttml" => {
                let sheet = ttml::parse(&self.lyrics)
                    .inspect_err(|error| {
                        log::warn!("lyrics: cannot read a unison sheet: {error:#}")
                    })
                    .ok()?;
                (sheet.lyrics, sheet.writers)
            }
            "lrc" => {
                let lines = lrc::parse(&self.lyrics);
                let lyrics = match lines.is_empty() {
                    true => lyrics::plain(self.lyrics.as_str()),
                    false => Lyrics::Synced {
                        lines: lines.into(),
                    },
                };
                (lyrics, Vec::new())
            }
            _ => (lyrics::plain(self.lyrics.as_str()), Vec::new()),
        };
        if lyrics.is_empty() {
            return None;
        }
        let attribution = (!self.video_id.is_empty()).then(|| LyricsAttribution {
            page: format!("{SITE}/song/{}", self.video_id),
            submitter: self.submitter.map(|submitter| LyricsSubmitter {
                page: format!("{SITE}/curator/{}", submitter.key_id),
                name: submitter.display_name,
            }),
        });
        Some(LyricsHit {
            source: SOURCE,
            trust: TRUST,
            lyrics,
            instrumental: false,
            title: self.song,
            artist: self.artist,
            album: self.album.filter(|album| !album.is_empty()),
            duration: None,
            isrc: self.isrc.as_deref().and_then(Isrc::read),
            writers,
            attribution,
        })
    }
}

/// The ids Unison can look the track up by: the video id of a YouTube track, or the track id of
/// a provider BiniLink knows.
fn ids(query: &LyricsQuery) -> Vec<(&'static str, &str)> {
    if let Some(id) = query.id_for("youtube") {
        return vec![("v", id)];
    }
    LINKED
        .iter()
        .filter_map(|(kind, param)| Some((*param, query.id_for(kind)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hit_links_its_song_page_and_submitter_as_the_license_asks() {
        let answer: Found = serde_json::from_str(
            r#"{"success":true,"data":{"videoId":"Ugr4KKK_SqY","song":"Explorer",
            "artist":"Justice","lyrics":"[00:15.00]First line","format":"lrc",
            "submitter":{"keyId":"542d18","displayName":"omnyx","reputation":1}}}"#,
        )
        .unwrap();
        let hit = answer.data.unwrap().hit().unwrap();
        assert!(hit.lyrics.synced());
        assert_eq!(
            hit.attribution,
            Some(LyricsAttribution {
                page: "https://unison.betterlyrics.org/song/Ugr4KKK_SqY".into(),
                submitter: Some(LyricsSubmitter {
                    name: "omnyx".into(),
                    page: "https://unison.betterlyrics.org/curator/542d18".into(),
                }),
            })
        );
    }
}
