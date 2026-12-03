use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::Result;
use async_trait::async_trait;
use lyrics::lrc;
use music::{Lyrics, LyricsHit, LyricsProvider, LyricsQuery};

use crate::auth::{self, Credentials};
use crate::{NAME, PlexClient, SLUG};

/// The same tier as lyrics read from a local file, since these are most often the tags of the
/// user's own files or what Plex fetched for them.
const TRUST: u32 = 100;

type Identity = (String, String, String);

/// Asks the connected Plex server for the lyrics of one of its tracks. Any other track, or no
/// stored sign-in, gets no answer.
pub struct PlexLyrics {
    /// The client last made, with the slug of the account it signs in as.
    client: Mutex<Option<(&'static str, Identity, PlexClient)>>,
}

impl PlexLyrics {
    pub fn new() -> Self {
        Self {
            client: Mutex::new(None),
        }
    }

    /// A client for the sign-in of the account `slug`, kept until the credentials change. This
    /// provider has no session handle, so it reads the same file the session was restored from.
    /// The files are read, and a new client built, on the blocking pool.
    async fn client(&self, slug: &'static str) -> Result<Option<PlexClient>> {
        let Some(stored) = tokio::task::spawn_blocking(move || auth::load(slug)).await? else {
            return Ok(None);
        };
        let identity = identity(&stored);
        if let Some((account, known, client)) = self.held().as_ref()
            && *account == slug
            && *known == identity
        {
            return Ok(Some(client.clone()));
        }
        let client =
            tokio::task::spawn_blocking(move || PlexClient::new(stored, auth::client_id()?, slug))
                .await??;
        *self.held() = Some((slug, identity, client.clone()));
        Ok(Some(client))
    }

    fn held(&self) -> MutexGuard<'_, Option<(&'static str, Identity, PlexClient)>> {
        self.client.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for PlexLyrics {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl LyricsProvider for PlexLyrics {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let Some(track) = query.key_for(SLUG) else {
            return Ok(Vec::new());
        };
        let id = track.id.as_str();
        let Some(client) = self.client(track.provider).await? else {
            return Ok(Vec::new());
        };
        let Some(lyrics) = client
            .lyrics_text(id)
            .await?
            .and_then(|text| sheet(&text))
            .filter(|lyrics| !lyrics.is_empty())
        else {
            return Ok(Vec::new());
        };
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
        }])
    }
}

fn identity(stored: &Credentials) -> Identity {
    (
        stored.server.id.clone(),
        stored.user.id.clone(),
        stored.server.token.clone(),
    )
}

/// The lyrics a text holds: timed when it reads as LRC, plain otherwise.
fn sheet(text: &str) -> Option<Lyrics> {
    let text = text.trim_start_matches('\u{feff}');
    let lines = lrc::parse(text);
    match lines.is_empty() {
        false => Some(Lyrics::Synced {
            lines: lines.into(),
        }),
        true => (!text.trim().is_empty()).then(|| lyrics::plain(text)),
    }
}
