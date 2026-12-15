//! Genius attaches annotations to passages called referents. The lyrics themselves stay
//! with the listener's chosen source.

mod auth;

use std::collections::HashSet;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use music::{Annotation, AnnotationAccount, AnnotationSource, LyricsQuery};
use serde::Deserialize;
use serde::de::DeserializeOwned;

const WAIT: Duration = Duration::from_secs(12);
const PAGE: usize = 50;

/// A Genius client sharing the connection pool of the other lyrics services.
pub struct Genius {
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct Envelope<T> {
    response: T,
}

#[derive(Deserialize)]
struct Search {
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Hit {
    #[serde(rename = "song")]
    Song { result: Song },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Song {
    id: u64,
    title: String,
    primary_artist: Artist,
}

#[derive(Deserialize)]
struct Artist {
    name: String,
}

#[derive(Deserialize)]
struct Page {
    referents: Vec<Referent>,
}

#[derive(Deserialize)]
struct Referent {
    fragment: Option<String>,
    #[serde(default)]
    is_description: bool,
    annotations: Vec<Note>,
}

#[derive(Deserialize)]
struct Note {
    id: u64,
    body: Body,
    #[serde(default)]
    verified: bool,
    #[serde(default)]
    votes_total: i64,
}

#[derive(Deserialize)]
struct Body {
    plain: Option<String>,
}

impl Genius {
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        token: &str,
        query: &[(&str, &str)],
    ) -> Result<T> {
        let reply = self
            .http
            .get(format!("https://api.genius.com/{path}"))
            .bearer_auth(token)
            .timeout(WAIT)
            .query(query)
            .send()
            .await?
            .error_for_status()?
            .json::<Envelope<T>>()
            .await?;
        Ok(reply.response)
    }
}

#[async_trait]
impl AnnotationSource for Genius {
    fn redirect_uri(&self) -> &'static str {
        auth::REDIRECT
    }

    async fn connect(
        &self,
        client_id: &str,
        secret: &str,
        return_message: &str,
    ) -> Result<AnnotationAccount> {
        self.sign_in(client_id, secret, return_message).await
    }

    async fn annotations(&self, token: &str, query: &LyricsQuery) -> Result<Vec<Annotation>> {
        let search = format!("{} {}", query.title, query.artist);
        let songs: Search = self.get("search", token, &[("q", &search)]).await?;
        let Some(song) = songs.best(query) else {
            return Ok(Vec::new());
        };
        let id = song.id.to_string();
        let mut notes = Vec::new();
        let mut seen = HashSet::new();
        for page in 1..=10 {
            let page: Page = self
                .get(
                    "referents",
                    token,
                    &[
                        ("song_id", &id),
                        ("text_format", "plain"),
                        ("per_page", &PAGE.to_string()),
                        ("page", &page.to_string()),
                    ],
                )
                .await?;
            let last = page.referents.len() < PAGE;
            let before = seen.len();
            for referent in page.referents {
                if let Some((id, note)) = referent.explanation()
                    && seen.insert(id)
                {
                    notes.push(note);
                }
            }
            if last || seen.len() == before {
                break;
            }
        }
        Ok(notes)
    }
}

impl Search {
    /// Prefer the exact title over a live version or remix returned ahead of it.
    fn best(self, query: &LyricsQuery) -> Option<Song> {
        self.hits
            .into_iter()
            .filter_map(|hit| {
                let Hit::Song { result } = hit else {
                    return None;
                };
                lyrics::matches(query, &result.title, &result.primary_artist.name, None)
                    .then_some(result)
            })
            .min_by_key(|song| !song.title.eq_ignore_ascii_case(&query.title))
    }
}

impl Referent {
    /// Ignore song descriptions and empty embeds. Prefer a verified explanation, then votes.
    fn explanation(self) -> Option<(u64, Annotation)> {
        let fragment = self.fragment?;
        if self.is_description || fragment.trim().is_empty() {
            return None;
        }
        let note = self
            .annotations
            .into_iter()
            .filter(|note| {
                note.body
                    .plain
                    .as_ref()
                    .is_some_and(|body| !body.trim().is_empty())
            })
            .max_by_key(|note| (note.verified, note.votes_total))?;
        Some((
            note.id,
            Annotation {
                fragment,
                body: note.body.plain?.trim().to_owned(),
                url: format!("https://genius.com/{}", note.id),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Envelope, LyricsQuery, Page, Search};

    #[test]
    fn search_checks_artist_and_prefers_the_original_song() {
        let search: Search = serde_json::from_value(json!({"hits": [
            {"type": "artist", "result": {"id": 8}},
            {"type": "song", "result": {"id": 1, "title": "Snow", "primary_artist": {"name": "Else"}}},
            {"type": "song", "result": {"id": 2, "title": "Snow (Live)", "primary_artist": {"name": "River"}}},
            {"type": "song", "result": {"id": 3, "title": "Snow", "primary_artist": {"name": "River"}}}
        ]})).unwrap();
        let query = LyricsQuery {
            title: "Snow".into(),
            artist: "River".into(),
            ..Default::default()
        };
        assert_eq!(search.best(&query).unwrap().id, 3);
    }

    #[test]
    fn reads_the_verified_plain_explanation_and_ignores_empty_embeds() {
        let page: Envelope<Page> = serde_json::from_value(json!({"response": {"referents": [
            {"fragment": "a passage", "annotations": [
                {"id": 1, "votes_total": 10, "body": {"plain": "popular"}},
                {"id": 2, "verified": true, "body": {"plain": "verified"}},
                {"id": 3, "votes_total": 20, "verified": true, "body": {"plain": "  "}}
            ]},
            {"fragment": "a passage", "is_description": true, "annotations": [
                {"id": 4, "body": {"plain": "song description"}}
            ]}
        ]}}))
        .unwrap();
        let notes = page
            .response
            .referents
            .into_iter()
            .filter_map(|r| r.explanation())
            .collect::<Vec<_>>();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].1.body, "verified");
        assert_eq!(notes[0].1.url, "https://genius.com/2");
    }
}
