use std::sync::Mutex;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use lyrics::lrc;
use music::{
    Lyrics, LyricsHit, LyricsLane, LyricsLine, LyricsProvider, LyricsQuery, LyricsWord, Voice,
};
use opensubsonic::data::{Agent, Cue, CueLine, StructuredLyrics};

use crate::auth::{self, Credentials};
use crate::{NAME, SLUG, SubsonicClient};

/// The same tier as lyrics read from a local file, since these are most often the tags of the
/// user's own files.
const TRUST: u32 = 100;

type Identity = (String, String, String);

/// Asks the connected Subsonic server for the lyrics of one of its tracks. Any other track, or no
/// stored sign-in, gets no answer.
pub struct SubsonicLyrics {
    client: Mutex<Option<(Identity, SubsonicClient)>>,
}

impl SubsonicLyrics {
    pub fn new() -> Self {
        Self {
            client: Mutex::new(None),
        }
    }

    /// A client for the sign-in of the account `slug`, kept until the credentials change. This
    /// provider has no session handle, so it reads the same file the session was restored from.
    fn client(&self, slug: &str) -> Result<Option<SubsonicClient>> {
        let Some(stored) = auth::load(slug) else {
            return Ok(None);
        };
        let identity = identity(&stored);
        let mut held = self
            .client
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((known, client)) = held.as_ref()
            && *known == identity
        {
            return Ok(Some(client.clone()));
        }
        let signature = stored
            .signature
            .clone()
            .unwrap_or_else(|| auth::sign(&stored.username, &stored.password));
        let client = SubsonicClient::new(
            stored.server,
            stored.username,
            stored.password,
            &signature,
            stored.libraries.iter().map(|library| library.id).collect(),
        )?;
        *held = Some((identity, client.clone()));
        Ok(Some(client))
    }
}

impl Default for SubsonicLyrics {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl LyricsProvider for SubsonicLyrics {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let Some(track) = query.key_for(SLUG) else {
            return Ok(Vec::new());
        };
        let id = track.id.as_str();
        let Some(client) = self.client(track.provider)? else {
            return Ok(Vec::new());
        };
        let sheets = match client.lyrics_by_song(id).await {
            Ok(list) => structured(list.structured_lyrics),
            Err(error) => {
                log::info!("subsonic: no structured lyrics, asking by name: {error:#}");
                let legacy = client.lyrics_by_name(&query.artist, &query.title).await?;
                legacy
                    .value
                    .and_then(|text| legacy_sheet(&text))
                    .map(|lyrics| (lyrics, None))
                    .into_iter()
                    .collect()
            }
        };
        Ok(sheets
            .into_iter()
            .map(|(lyrics, language)| LyricsHit {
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
                language,
            })
            .collect())
    }
}

fn identity(stored: &Credentials) -> Identity {
    (
        stored.server.clone(),
        stored.username.clone(),
        stored.password.clone(),
    )
}

/// The main-lane entries of a structured answer, each as the lyrics it holds and the language it
/// names, unless that is unknown (`und` or `xxx`). Translations and pronunciations are not shown.
fn structured(entries: Vec<StructuredLyrics>) -> Vec<(Lyrics, Option<String>)> {
    entries
        .into_iter()
        .filter(|entry| matches!(entry.kind.as_deref(), None | Some("main")))
        .filter_map(|entry| {
            let language = Some(entry.lang.clone())
                .filter(|lang| !lang.is_empty() && lang != "und" && lang != "xxx");
            sheet(entry).map(|lyrics| (lyrics, language))
        })
        .filter(|(lyrics, _)| !lyrics.is_empty())
        .collect()
}

fn sheet(entry: StructuredLyrics) -> Option<Lyrics> {
    let offset = entry.offset.unwrap_or(0.);
    if entry.synced {
        let mut lines: Vec<LyricsLine> = Vec::new();
        let cue_lines: Option<&Vec<CueLine>> = entry.cue_line.as_ref();
        let agents = entry.agents.as_ref();
        let main_agent: Option<&Agent> = agents.into_iter().flatten().find(|&a| a.role == "main");

        if let Some(cue_lines) = cue_lines.filter(|l| !l.is_empty()) {
            let groups: Vec<Vec<&CueLine>> = group_cues(cue_lines, main_agent, entry.line.len());

            lines = entry
                .line
                .iter()
                .enumerate()
                .filter_map(|(idx, line)| {
                    let start = shifted(line.start?, offset);
                    let Some(group) = groups.get(idx).filter(|g| !g.is_empty()) else {
                        return Some(LyricsLine {
                            start,
                            end: None,
                            text: line.value.trim().to_owned(),
                            romanized: None,
                            translated: None,
                            words: None,
                            secondary: Vec::new(),
                            voice: Voice::Lead,
                        });
                    };

                    Some(LyricsLine {
                        start,
                        text: group[0]
                            .value
                            .as_deref()
                            .unwrap_or(&line.value)
                            .trim()
                            .to_owned(),
                        end: group[0].end.map(|end| shifted(end, offset)),
                        romanized: None,
                        translated: None,
                        voice: get_agent(
                            agents.map_or(&[], Vec::as_slice),
                            group[0].agent_id.as_deref(),
                        )
                        .filter(|a| a.role == "voice")
                        .map_or(Voice::Lead, |_| Voice::Counter),
                        words: Some(parse_cues(&group[0].cue, offset)).filter(|w| !w.is_empty()),
                        secondary: parse_secondaries(group, offset),
                    })
                })
                .collect();
        }
        if lines.is_empty() {
            lines = entry
                .line
                .iter()
                .filter_map(|line| {
                    Some(LyricsLine {
                        start: shifted(line.start?, offset),
                        end: None,
                        text: line.value.trim().to_owned(),
                        romanized: None,
                        translated: None,
                        words: None,
                        secondary: Vec::new(),
                        voice: Voice::Lead,
                    })
                })
                .collect();
        }
        lrc::normalize(&mut lines);
        if !lines.is_empty() {
            return Some(Lyrics::Synced {
                lines: lines.into(),
            });
        }
    }
    let text = entry
        .line
        .iter()
        .map(|line| line.value.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    Some(lyrics::plain(text))
}

/// A line's start in the player's time. A positive offset shows the lyrics sooner.
fn shifted(start: f64, offset: f64) -> Duration {
    Duration::try_from_secs_f64((start - offset).max(0.) / 1_000.).unwrap_or_default()
}

fn legacy_sheet(text: &str) -> Option<Lyrics> {
    let lines = lrc::parse(text.trim_start_matches('\u{feff}'));
    match lines.is_empty() {
        false => Some(Lyrics::Synced {
            lines: lines.into(),
        }),
        true => (!text.trim().is_empty()).then(|| lyrics::plain(text)),
    }
}

/// Groups cue lines by line index, putting the main agent's cue line first in each group.
fn group_cues<'a>(
    lines: &'a [CueLine],
    main: Option<&Agent>,
    count: usize,
) -> Vec<Vec<&'a CueLine>> {
    let mut groups: Vec<Vec<&CueLine>> = vec![Vec::new(); count];

    for line in lines {
        let Some(group) = line
            .index
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| groups.get_mut(index))
        else {
            continue;
        };

        group.push(line);
    }

    let Some(main) = main else {
        return groups;
    };
    for group in &mut groups {
        if group.len() > 1
            && let Some(pos) = group
                .iter()
                .position(|&l| l.agent_id.as_ref().is_some_and(|id| id == main.id.as_str()))
        {
            group.swap(0, pos);
        }
    }

    groups
}

/// Finds the agent with the given id, if the cue line names one.
fn get_agent<'a>(list: &'a [Agent], id: Option<&str>) -> Option<&'a Agent> {
    let target = id?;
    list.iter().find(|&agent| agent.id == target)
}

/// The timed words of a cue line. Each word keeps the spaces the server sent with it, since
/// Navidrome puts the space between two words at the end of the first.
fn parse_cues(cues: &[Cue], offset: f64) -> Vec<LyricsWord> {
    cues.iter()
        .filter_map(|m| {
            Some(LyricsWord {
                start: shifted(m.start?, offset),
                end: shifted(m.end?, offset),
                text: m.value.clone()?,
            })
        })
        .collect()
}

fn parse_secondaries(cues: &[&CueLine], offset: f64) -> Vec<LyricsLane> {
    if cues.len() <= 1 {
        return Vec::new();
    }

    let mut out = Vec::new();
    for &cue in cues[1..].iter() {
        let words = parse_cues(&cue.cue, offset);
        let Some(start) = words
            .first()
            .map(|word| word.start)
            .or_else(|| cue.start.map(|start| shifted(start, offset)))
        else {
            continue;
        };
        let end = cue
            .end
            .map(|end| shifted(end, offset))
            .or_else(|| words.last().map(|word| word.end));

        out.push(LyricsLane {
            start,
            end,
            text: cue.value.as_deref().unwrap_or_default().trim().to_owned(),
            romanized: None,
            translated: None,
            words: Some(words),
        });
    }
    out
}
