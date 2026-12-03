use std::sync::Mutex;

use anyhow::Result;
use async_trait::async_trait;
use lyrics::lrc;
use music::{Lyrics, LyricsHit, LyricsProvider, LyricsQuery};

use crate::auth::{self, Credentials};
use crate::{JellyfinClient, NAME, SLUG, wire};

/// The same tier as lyrics read from a local file, since these are most often the sidecar
/// files and tags of the user's own music.
const TRUST: u32 = 100;

/// Asks the connected Jellyfin server for the lyrics of one of its tracks, word-timed where the
/// file times its words. Any other track, or no stored sign-in, gets no answer.
pub struct JellyfinLyrics {
    /// The client last made, with the sign-in and the [`net::generation`] it was made for.
    client: Mutex<Option<(Credentials, u64, JellyfinClient)>>,
}

impl JellyfinLyrics {
    pub fn new() -> Self {
        Self {
            client: Mutex::new(None),
        }
    }

    /// A client for the sign-in of the account `slug`, kept until the sign-in or the proxy changes.
    /// This provider has no session handle, so it reads the same file the session was restored
    /// from.
    fn client(&self, slug: &str) -> Option<JellyfinClient> {
        let stored = auth::load(slug)?;
        let route = net::generation();
        let mut held = self
            .client
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((known, made, client)) = held.as_ref()
            && known.token == stored.token
            && known.server == stored.server
            && *made == route
        {
            return Some(client.clone());
        }
        let client = JellyfinClient::new(&stored);
        *held = Some((stored, route, client.clone()));
        Some(client)
    }
}

impl Default for JellyfinLyrics {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl LyricsProvider for JellyfinLyrics {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let Some(track) = query.key_for(SLUG) else {
            return Ok(Vec::new());
        };
        let id = track.id.as_str();
        let Some(client) = self.client(track.provider) else {
            return Ok(Vec::new());
        };
        let Some(answer) = client.lyrics(id).await? else {
            return Ok(Vec::new());
        };
        let lyrics = match wire::synced(&answer) {
            Some(mut lines) => {
                lrc::normalize(&mut lines);
                Lyrics::Synced {
                    lines: lines.into(),
                }
            }
            None => lyrics::plain(
                answer
                    .lyrics
                    .iter()
                    .map(|line| line.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
        };
        if lyrics.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![LyricsHit {
            source: NAME,
            trust: TRUST,
            lyrics,
            instrumental: false,
            title: query.title.clone(),
            artist: query.artist.clone(),
            album: query.album.clone(),
            duration: (!query.duration.is_zero()).then_some(query.duration),
            writers: Vec::new(),
            attribution: None,
        }])
    }
}
