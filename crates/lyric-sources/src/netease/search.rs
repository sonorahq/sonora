use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use serde::Deserialize;

use music::{LyricMatch, LyricsSearchSource, MatchKey};

use super::{AGENT, Named, NetEase, SEARCH, SOURCE};

/// NetEase's search type for words inside lyrics.
const BY_LYRICS: &str = "1006";
const LIMIT: &str = "10";
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    code: i64,
    result: Option<Found>,
}

#[derive(Deserialize)]
struct Found {
    #[serde(default)]
    songs: Vec<Song>,
}

/// A song as the lyric search lists it, with the whole of its lyrics in lower case.
#[derive(Deserialize)]
struct Song {
    id: u64,
    name: String,
    #[serde(default)]
    duration: u64,
    #[serde(default)]
    artists: Vec<Named>,
    album: Option<Named>,
    lyrics: Option<Text>,
}

#[derive(Deserialize)]
struct Text {
    #[serde(default)]
    txt: String,
}

#[async_trait]
impl LyricsSearchSource for NetEase {
    fn name(&self) -> &'static str {
        SOURCE
    }

    async fn search(&self, text: &str) -> Result<Vec<LyricMatch>> {
        let response = self
            .http
            .get(SEARCH)
            .query(&[("s", text), ("type", BY_LYRICS), ("limit", LIMIT)])
            .header("User-Agent", AGENT)
            .header("Referer", "https://music.163.com")
            .timeout(TIMEOUT)
            .send()
            .await
            // the url carries the phrase the listener typed, which never reaches the log
            .map_err(reqwest::Error::without_url)
            .context("cannot reach netease lyrics search")?;
        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(music::Throttled.into());
        }
        if !status.is_success() {
            bail!("netease lyrics search answered with status {status}");
        }
        let answer: Answer = response
            .json()
            .await
            .map_err(|_| anyhow::anyhow!("cannot read the netease lyrics search response"))?;
        // NetEase reports its own failures inside a successful response
        if answer.code == 429 {
            return Err(music::Throttled.into());
        }
        if answer.code != 200 {
            bail!("netease lyrics search answered with code {}", answer.code);
        }
        let songs = answer.result.map(|found| found.songs).unwrap_or_default();
        Ok(songs.into_iter().map(|song| found(song, text)).collect())
    }
}

fn found(song: Song, query: &str) -> LyricMatch {
    let artist = song
        .artists
        .into_iter()
        .filter_map(|artist| artist.name)
        .collect::<Vec<_>>()
        .join(", ");
    LyricMatch {
        key: MatchKey {
            source: SOURCE,
            id: song.id.to_string(),
        },
        isrc: None,
        title: song.name,
        artist,
        album: song
            .album
            .and_then(|album| album.name)
            .filter(|album| !album.is_empty()),
        release_date: None,
        duration: (song.duration > 0).then(|| Duration::from_millis(song.duration)),
        cover: None,
        excerpt: song
            .lyrics
            .map(|lyrics| excerpt(&lyrics.txt, query))
            .unwrap_or_default(),
    }
}

/// The lines of `lyrics` that hold `query`, joined by a slash, or nothing when they do not
/// hold it.
fn excerpt(lyrics: &str, query: &str) -> String {
    let Some(found) = lyrics::excerpt_match(lyrics, query) else {
        return String::new();
    };
    let start = lyrics[..found.start].rfind('\n').map_or(0, |at| at + 1);
    let end = lyrics[found.end..]
        .find('\n')
        .map_or(lyrics.len(), |at| found.end + at);
    lyrics[start..end]
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_songs_and_cuts_the_excerpt_to_the_matching_lines() {
        let answer: Answer = serde_json::from_str(
            r#"{"code":200,"result":{"songs":[{"id":3455022826,"name":"2.0 #2",
            "duration":127894,"artists":[{"name":"l0rna"}],"album":{"name":"2.0 #2"},
            "lyrics":{"txt":"lowlight\npensé en hablarte, pero\r\nno serviría de nada\nca' vez que sale tu nombre\n"}}]}}"#,
        )
        .unwrap();
        let song = answer.result.unwrap().songs.into_iter().next().unwrap();
        let hit = found(song, "Pensé en hablarte, pero no serviría de nada");
        assert_eq!(hit.key.id, "3455022826");
        assert_eq!(hit.isrc, None);
        assert_eq!(hit.artist, "l0rna");
        assert_eq!(hit.duration, Some(Duration::from_millis(127_894)));
        assert_eq!(hit.excerpt, "pensé en hablarte, pero / no serviría de nada");
    }

    #[test]
    fn leaves_no_excerpt_when_the_lyrics_do_not_hold_the_phrase() {
        assert_eq!(
            excerpt("pensé en mí\nno tenía idea", "no serviría de nada"),
            ""
        );
    }
}
