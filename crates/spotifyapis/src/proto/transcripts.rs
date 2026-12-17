//! The read-along transcript of a podcast episode, as the desktop client's Read along tab
//! reads it from `transcript-read-along`.

use anyhow::Result;
use serde::Deserialize;

use super::null_default;
use crate::{Session, http};

const ENDPOINT: &str = "/transcript-read-along/v2/episode";

/// What was said in an episode, sentence by sentence, with the time each word starts.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Transcript {
    #[serde(deserialize_with = "null_default")]
    pub language: String,
    #[serde(deserialize_with = "null_default")]
    pub section: Vec<Section>,
}

/// A heading or a sentence of the transcript.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Section {
    /// `None` where Spotify gave no start, which leaves the section untimed rather than at 0.
    pub start_ms: Option<i64>,
    pub text: Option<SectionText>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SectionText {
    pub sentence: Option<Sentence>,
}

/// One sentence, with the start of each word, counted in UTF-16 units as Spotify counts them.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Sentence {
    #[serde(deserialize_with = "null_default")]
    pub text: String,
    #[serde(deserialize_with = "null_default")]
    pub highlight: Vec<Highlight>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
/// A word of a sentence. Either field is `None` where Spotify gave none, so a missing timing is
/// never read as one at 0.
pub struct Highlight {
    pub num_chars: Option<u32>,
    pub start_ms: Option<i64>,
}

impl Session {
    /// Reads the transcript of the episode `episode_id`, a base62 id, or `None` when Spotify
    /// keeps none.
    pub async fn episode_transcript(&self, episode_id: &str) -> Result<Option<Transcript>> {
        let path =
            format!("{ENDPOINT}/{episode_id}?format=json&maxSentenceLength=100&excludeCC=false");
        match http::get_json::<Transcript>(self, &path, reqwest::header::HeaderMap::new()).await {
            Ok(transcript) => Ok(Some(transcript)),
            Err(error)
                if matches!(
                    http::status(&error),
                    Some(reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::GONE)
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}
