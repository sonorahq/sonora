use std::sync::Arc;
use std::time::Duration;

use crate::session::Session;
use anyhow::{Context as _, Result};
use async_trait::async_trait;
use futures::future::join_all;

use super::{auth, search};
use lyrics::{catalog, lrc};
use music::{Lyrics, LyricsHit, LyricsLine, LyricsProvider, LyricsQuery, LyricsWord, Voice};
use spotifyapis::proto::color_lyrics::{Line, Sheet, SyncData, SyncType};
use spotifyapis::proto::transcripts::Transcript;

const SOURCE: &str = "Spotify";
/// How long the last word of a transcript lasts, with no sentence after it to end it.
const WORD_TAIL_MS: i64 = 500;

/// A lyrics-only connection, independent of the selected playback provider.
pub struct SpotifyLyrics {
    account: Arc<auth::Account>,
}

impl SpotifyLyrics {
    pub fn new(config: auth::AuthConfig) -> Self {
        Self::with_account(Arc::new(auth::Account::new(config)))
    }

    pub fn from_env() -> Self {
        Self::new(auth::AuthConfig::from_env())
    }

    pub(super) fn with_account(account: Arc<auth::Account>) -> Self {
        Self { account }
    }
}

#[async_trait]
impl LyricsProvider for SpotifyLyrics {
    fn name(&self) -> &'static str {
        SOURCE
    }

    fn reads_episodes(&self) -> bool {
        true
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let Some(session) = self.account.session().await? else {
            return Ok(Vec::new());
        };
        if let Some(id) = query.id_for("spotify") {
            return Ok(lyrics(&session, id)
                .await?
                .filter(|sheet| !sheet.is_empty())
                .map(|sheet| catalog::hit(SOURCE, query, sheet))
                .into_iter()
                .collect());
        }
        // an episode is read only by its own id, never matched to a song of the same name
        if query.episode {
            return Ok(Vec::new());
        }
        let tracks =
            search::lyric_tracks(&session, &format!("{} {}", query.title, query.artist)).await?;
        let candidates = catalog::candidates(SOURCE, query, tracks);
        let session = &session;
        let results = join_all(candidates.into_iter().map(|(id, mut hit)| async move {
            lyrics(session, &id).await.map(|sheet| {
                sheet.filter(|sheet| !sheet.is_empty()).map(|sheet| {
                    hit.lyrics = sheet;
                    hit
                })
            })
        }))
        .await;
        let mut hits = Vec::new();
        let mut failure = None;
        for result in results {
            match result {
                Ok(Some(hit)) => hits.push(hit),
                Ok(None) => {}
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
        if hits.is_empty()
            && let Some(error) = failure
        {
            return Err(error);
        }
        Ok(hits)
    }
}

pub async fn lyrics(session: &Session, track_id: &str) -> Result<Option<Lyrics>> {
    // Spotify keeps no lyrics for an episode and answers 400 for one, but it keeps the
    // read-along transcript, which reads as word-synced lyrics
    if crate::podcasts::is_episode(track_id) {
        let id = track_id
            .strip_prefix(spotifyapis::id::EPISODE_PREFIX)
            .context("cannot read the episode id")?;
        let transcript = session
            .api()
            .episode_transcript(id)
            .await
            .context("cannot fetch the Spotify transcript")?;
        return Ok(transcript.and_then(read_along));
    }
    let answer = session
        .api()
        .lyrics(track_id)
        .await
        .map_err(auth::sign_in_error)
        .context("cannot fetch Spotify lyrics")?;
    Ok(answer.and_then(|answer| answer.lyrics).and_then(sheet))
}

/// A transcript as synced lyrics: a line per sentence, each word timed from its own start to
/// the next one, and the last to the next sentence.
fn read_along(transcript: Transcript) -> Option<Lyrics> {
    let sentences: Vec<_> = transcript
        .section
        .into_iter()
        // a section without a start has no place in time, so it is left out
        .filter_map(|section| Some((section.start_ms?, section.text?.sentence?)))
        .filter(|(_, sentence)| !sentence.text.trim().is_empty())
        .collect();
    let mut lines = Vec::with_capacity(sentences.len());
    for (index, (start, sentence)) in sentences.iter().enumerate() {
        let next = sentences.get(index + 1).map(|(start, _)| *start);
        let Some(start) = stamp(*start) else {
            continue;
        };
        let end = next.and_then(stamp).filter(|end| *end > start);
        // a word missing its start or length leaves the whole line without word timing, so no
        // neighbour takes its time
        let words: Option<Vec<(i64, u32)>> = sentence
            .highlight
            .iter()
            .map(|word| Some((word.start_ms?, word.num_chars?)))
            .collect();
        let words = words.unwrap_or_default();
        let data: Vec<SyncData> = words
            .iter()
            .enumerate()
            .map(|(at, &(begins, chars))| SyncData {
                start_time_ms: begins,
                end_time_ms: words
                    .get(at + 1)
                    .map(|after| after.0)
                    .or(next)
                    .unwrap_or(begins + WORD_TAIL_MS)
                    .max(begins + 1),
                num_chars: chars.into(),
            })
            .collect();
        lines.push(LyricsLine {
            start,
            end,
            text: sentence.text.trim().to_owned(),
            romanized: None,
            words: segments(&sentence.text, &data),
            secondary: Vec::new(),
            voice: Voice::Lead,
        });
    }
    lrc::normalize(&mut lines);
    (!lines.is_empty()).then(|| Lyrics::Synced {
        lines: lines.into(),
    })
}

fn sheet(sheet: Sheet) -> Option<Lyrics> {
    if sheet.sync_type() == SyncType::Unsynced {
        let text = sheet
            .lines
            .iter()
            .map(|verse| verse.words.trim())
            .filter(|words| !words.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        return (!text.trim().is_empty()).then(|| lyrics::plain(text));
    }

    let mut lines: Vec<LyricsLine> = sheet.lines.iter().filter_map(line).collect();
    lrc::normalize(&mut lines);
    (!lines.is_empty()).then(|| Lyrics::Synced {
        lines: lines.into(),
    })
}

fn line(line: &Line) -> Option<LyricsLine> {
    let text = line.words.trim();
    if text.is_empty() || text == "♪" {
        return None;
    }
    let start = stamp(line.start_time_ms)?;
    let words = segments(&line.words, &line.sync_data);
    Some(LyricsLine {
        start,
        end: stamp(line.end_time_ms).filter(|end| *end > start),
        text: text.to_owned(),
        romanized: None,
        words,
        secondary: Vec::new(),
        voice: Voice::Lead,
    })
}

/// Turns character counts into text spans, preserving line timing if spans are incomplete.
fn segments(text: &str, data: &[SyncData]) -> Option<Vec<LyricsWord>> {
    if data.is_empty() {
        return None;
    }
    let mut chars = text.char_indices().peekable();
    let mut words = Vec::with_capacity(data.len());
    for segment in data {
        let mut remaining = usize::try_from(segment.num_chars).ok()?;
        if remaining == 0 {
            continue;
        }
        let first = chars.peek()?.0;
        while remaining > 0 {
            remaining = remaining.checked_sub(chars.next()?.1.len_utf16())?;
        }
        let last = chars.peek().map_or(text.len(), |&(offset, _)| offset);
        let start = stamp(segment.start_time_ms)?;
        let end = stamp(segment.end_time_ms).filter(|end| *end > start)?;
        words.push(LyricsWord {
            start,
            end,
            text: text.get(first..last)?.to_owned(),
        });
    }
    (!words.is_empty() && chars.all(|(_, ch)| ch.is_whitespace())).then_some(words)
}

fn stamp(millis: i64) -> Option<Duration> {
    Some(Duration::from_millis(millis.try_into().ok()?))
}
