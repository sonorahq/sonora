//! Lyrics lookup for the web shell, asking the same standalone sources the desktop app uses and
//! turning the best sheets into JSON with line and word timings.

use std::sync::Arc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use music::{Lyrics, LyricsHit, LyricsProvider, LyricsQuery, Track, TrackId, TrackKey};
use serde_json::{Map, Value, json};
use tokio::task::JoinSet;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(12);

fn providers() -> &'static [Arc<dyn LyricsProvider>] {
    static SOURCES: OnceLock<Vec<Arc<dyn LyricsProvider>>> = OnceLock::new();
    SOURCES.get_or_init(|| {
        let http = music::tls::client();
        vec![
            Arc::new(lyric_sources::lrcred::LrcRed::new(http.clone())),
            Arc::new(lyric_sources::unison::Unison::new(http.clone())),
            Arc::new(lyric_sources::lrclib::LrcLib::new(http.clone())),
            Arc::new(lyric_sources::kugou::Kugou::new(http.clone())),
            Arc::new(lyric_sources::netease::NetEase::new(http)),
        ]
    })
}

fn query_for(track: &Track) -> LyricsQuery {
    let key = track.id.as_ref().and_then(|id| match id {
        TrackId::Provider(scoped) => {
            let raw = scoped.to_string();
            let (slug, id) = raw.split_once(':').unwrap_or(("youtube", raw.as_str()));
            let provider = match slug {
                "youtube" => "youtube",
                "subsonic" => "subsonic",
                "jellyfin" => "jellyfin",
                "plex" => "plex",
                "deezer" => "deezer",
                "tidal" => "tidal",
                "soundcloud" => "soundcloud",
                _ => return None,
            };
            Some(TrackKey {
                provider,
                kind: provider,
                id: id.to_owned(),
            })
        }
        TrackId::Local(_) | TrackId::Station(_) => None,
    });
    LyricsQuery {
        title: track.name.clone(),
        artist: track.artists.to_string(),
        album: (!track.album.is_empty()).then(|| track.album.to_string()),
        duration: track.duration,
        isrc: None,
        track: key,
    }
}

/// Looks up `track`, ranks the matching sheets in the desktop priority order, romanizes them and
/// answers one JSON bundle the Now Playing lyrics panel can show.
pub async fn lookup(track: Track) -> Value {
    let query = query_for(&track);
    let mut tasks = JoinSet::new();
    for provider in providers() {
        let provider = Arc::clone(provider);
        let query = query.clone();
        tasks.spawn(async move {
            let name = provider.name();
            match provider.search(&query).await {
                Ok(mut found) => {
                    found.retain(|hit| lyrics::matched(&query, hit));
                    log::debug!(
                        "lyrics: {name} returned {} matching answer(s) for {}",
                        found.len(),
                        query.title
                    );
                    found
                }
                Err(error) => {
                    log::warn!("lyrics: {name} did not answer: {error:#}");
                    Vec::new()
                }
            }
        });
    }
    let mut hits = Vec::new();
    let deadline = Instant::now() + LOOKUP_TIMEOUT;
    let mut answered = false;
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            tasks.abort_all();
            break;
        };
        match tokio::time::timeout(remaining, tasks.join_next()).await {
            Ok(Some(Ok(mut found))) => {
                answered = true;
                hits.append(&mut found);
            }
            Ok(Some(Err(error))) => {
                log::warn!("lyrics: a source task failed: {error}");
            }
            Ok(None) => break,
            Err(_) => {
                tasks.abort_all();
                break;
            }
        }
    }
    let instrumental = lyrics::instrumental(&query, &hits);
    let priority = vec![
        lyrics::LRC_RED.to_owned(),
        lyrics::UNISON.to_owned(),
        "LrcLib".to_owned(),
        "Kugou".to_owned(),
        "NetEase".to_owned(),
    ];
    let mut ranked =
        lyrics::rank_with_priority(&query, hits, &priority, lyrics::Preference::SourceOrder);
    lyrics::reshape(&mut ranked);
    let mut romanizer = lyrics::romanize::Romanizer::new(lyrics::romanize::Scripts::ALL);
    romanizer.hits(&mut ranked);
    let sheets: Vec<Value> = ranked.iter().map(sheet_json).collect();
    let status = if !sheets.is_empty() {
        "ready"
    } else if instrumental {
        "instrumental"
    } else if !answered {
        "failed"
    } else {
        "missing"
    };
    json!({
        "status": status,
        "sheets": sheets,
    })
}

fn sheet_json(hit: &LyricsHit) -> Value {
    let mut out = Map::new();
    out.insert("source".to_owned(), json!(hit.source));
    if let Some(credit) = lyrics::credit(hit.source) {
        out.insert(
            "credit".to_owned(),
            json!({"name": credit.name, "url": credit.url}),
        );
    } else {
        out.insert("credit".to_owned(), Value::Null);
    }
    out.insert(
        "attribution".to_owned(),
        serde_json::to_value(&hit.attribution).unwrap_or(Value::Null),
    );
    out.insert("title".to_owned(), json!(hit.title));
    out.insert("artist".to_owned(), json!(hit.artist));
    out.insert("instrumental".to_owned(), json!(hit.instrumental));
    out.insert("synced".to_owned(), json!(hit.lyrics.synced()));
    out.insert("worded".to_owned(), json!(hit.lyrics.worded()));
    match &hit.lyrics {
        Lyrics::Plain { text, romanized } => {
            out.insert("plain".to_owned(), json!(text));
            out.insert(
                "plain_romanized".to_owned(),
                json!(romanized.as_ref().map(|text| text.text.clone())),
            );
        }
        Lyrics::Synced { lines } => {
            let lines: Vec<Value> = lines
                .iter()
                .map(|line| {
                    let words =
                        line.words
                            .as_ref()
                            .filter(|words| !words.is_empty())
                            .map(|words| {
                                words
                                    .iter()
                                    .map(|word| {
                                        json!({
                                            "start_ms": millis(word.start),
                                            "end_ms": millis(word.end),
                                            "text": word.text,
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            });
                    let secondary: Vec<Value> = line
                        .secondary
                        .iter()
                        .map(|lane| {
                            json!({
                                "text": lane.text,
                                "romanized": lane.romanized.as_ref().map(|text| text.text.clone()),
                            })
                        })
                        .collect();
                    json!({
                        "start_ms": millis(line.start),
                        "end_ms": line.end.map(millis),
                        "text": line.text,
                        "romanized": line.romanized.as_ref().map(|text| text.text.clone()),
                        "words": words,
                        "secondary": secondary,
                    })
                })
                .collect();
            out.insert("lines".to_owned(), Value::Array(lines));
        }
    }
    Value::Object(out)
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis() as u64
}
