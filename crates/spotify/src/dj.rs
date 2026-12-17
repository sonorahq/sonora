//! Spotify's DJ. It reads as a playlist with no songs, and its songs come from a listening
//! session Spotify starts each time the playlist's context is resolved. Between songs the DJ
//! talks: Spotify synthesises each spoken link on request, and Sonora plays it in the queue
//! like a song. A spoken link that introduces a section opens it, which is where asking the DJ
//! for something else jumps to.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::features::{Dj, DjBatch, DjPage};
use music::{Track, TrackId};
use spotifyapis::proto::connect_state::ContextTrack;
use spotifyapis::proto::sequence_proxy::{Chain, ResolvedSequence};

use crate::{
    auth::sign_in_error,
    collection,
    connect::sequence,
    session::{DjReport, DjSpeech, Session},
};

/// The id every account's DJ playlist has.
pub(crate) const PLAYLIST: &str = "37i9dQZF1EYkqdzj48dyYq";
/// The metadata a spoken link carries when it introduces a new section.
pub(crate) const INTRODUCES_SECTION: &str = "jump_track";
const TRACK_PREFIX: &str = "spotify:track:";

/// Answers which tracks open a section of the DJ sets the session loaded.
pub struct Sections {
    session: Session,
}

/// One row of a DJ set as Sonora plays it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part<'a> {
    /// A song, by its URI.
    Song(&'a str),
    /// A spoken link Spotify can voice, by the id it plays under.
    Speech(&'a str),
    /// A row Sonora cannot play, such as a spoken link Spotify sent no voice for.
    Silent,
}

impl Sections {
    pub fn new(session: Session) -> Self {
        Self { session }
    }
}

/// Carries introductions across a page boundary until their song arrives.
#[derive(Clone, Default)]
struct Pending {
    said: Vec<Track>,
    opening: bool,
}

/// The remaining pages of this particular Spotify listening session.
struct More {
    session: Session,
    chain: Chain,
    pending: Pending,
}

#[async_trait]
impl DjPage for More {
    async fn load(&self) -> Result<DjBatch> {
        let session = &self.session;
        let (set, next) = session
            .api()
            .continue_sequence(session.device_id(), self.chain.clone(), 3)
            .await
            .map_err(sign_in_error)?;
        hydrate(session, set, next, Some(self.pending.clone()), true).await
    }
}

#[async_trait]
impl Dj for Sections {
    async fn start(&self) -> Result<DjBatch> {
        let session = &self.session;
        // The first page may hold only the welcome, the second normally has the first songs.
        let (set, next) = session
            .api()
            .start_sequence(
                &format!("spotify:playlist:{PLAYLIST}"),
                session.device_id(),
                2,
            )
            .await
            .map_err(sign_in_error)?;
        let mut batch = hydrate(session, set, next, None, true).await?;
        let has_song = |tracks: &[Track]| {
            tracks
                .iter()
                .any(|track| track.playable && track.id.as_ref().is_some_and(|id| !self.speaks(id)))
        };
        while !has_song(&batch.tracks) {
            let Some(page) = batch.next else { break };
            batch = page.load().await?;
        }
        Ok(batch)
    }

    fn name(&self) -> String {
        "DJ".to_owned()
    }

    fn is_dj(&self, id: &str) -> bool {
        id == PLAYLIST
    }

    fn opens_section(&self, track: &TrackId) -> bool {
        track
            .provider()
            .is_some_and(|id| self.session.opens_dj_section(id))
    }

    fn speaks(&self, track: &TrackId) -> bool {
        track
            .provider()
            // A link restored from an earlier launch has lost its voice, but is still no song
            .is_some_and(|id| {
                self.session.dj_speech(id).is_some() || spotifyapis::id::raw_id(id).is_none()
            })
    }

    fn lead_in(&self, song: &TrackId) -> Vec<Track> {
        song.provider()
            .map(|id| self.session.dj_lead_in(id))
            .unwrap_or_default()
    }
}

/// Starts a new DJ set and loads its songs in order, remembering which tracks open a section,
/// what each spoken link says and which links lead to each song.
pub(crate) async fn tracks(session: &Session) -> Result<Vec<Track>> {
    let set = sequence::resolve(session, &format!("spotify:playlist:{PLAYLIST}"))
        .await
        .context("cannot resolve the Spotify DJ")?;
    Ok(hydrate(session, set, None, None, false).await?.tracks)
}

/// Associates each song with all speech since the previous song, even across batches. A set
/// played back keeps its spoken links in `tracks` so they stay with the songs they came from.
async fn hydrate(
    session: &Session,
    set: ResolvedSequence,
    next: Option<Chain>,
    pending: Option<Pending>,
    with_speech: bool,
) -> Result<DjBatch> {
    let fresh = pending.is_none();
    let mut pending = pending.unwrap_or_default();
    let mut voiced = HashMap::new();
    let mut spoken: HashMap<&str, &ContextTrack> = HashMap::new();
    let rows = set.tracks.iter().map(|row| {
        let uri = row.uri.as_deref().unwrap_or_default();
        let introduces = row
            .metadata
            .get(INTRODUCES_SECTION)
            .is_some_and(|value| value == "true");
        let jump = row
            .metadata
            .get("provider")
            .is_some_and(|provider| provider == "narration/jump");
        let media = row.uid.as_ref().and_then(|uid| set.speech.get(uid));
        let part = match (uri.starts_with(TRACK_PREFIX), media) {
            (true, _) => Part::Song(uri),
            _ if jump => Part::Silent,
            (false, Some(media)) if !uri.is_empty() => {
                let decision_id = row
                    .uid
                    .as_ref()
                    .and_then(|uid| set.decision_ids.get(uid))
                    .cloned()
                    .unwrap_or_default();
                voiced.insert(
                    uri.to_owned(),
                    DjSpeech {
                        media: media.clone(),
                        report: DjReport {
                            provider: row.metadata.get("provider").cloned().unwrap_or_default(),
                            decision_id,
                            sequence_provider_id: set
                                .sequence_provider_id
                                .clone()
                                .unwrap_or_default(),
                        },
                    },
                );
                spoken.insert(uri, row);
                Part::Speech(uri)
            }
            (false, _) => Part::Silent,
        };
        (part, introduces)
    });
    let (parts, openers) = sections(rows, &mut pending.opening);
    let songs: Vec<String> = parts
        .iter()
        .filter_map(|part| match part {
            Part::Song(uri) => Some((*uri).to_owned()),
            _ => None,
        })
        .collect();
    let hydrated: HashMap<String, Track> =
        collection::ordered_tracks(session, &songs, collection::TRACK_DETAILS)
            .await?
            .into_iter()
            .filter_map(|track| Some((track.id.as_ref()?.provider()?.to_owned(), track)))
            .collect();
    // The set lists its songs alone, each holding the spoken links said before it
    let mut tracks = Vec::new();
    let mut lead_ins = HashMap::new();
    let mut said = pending.said;
    for part in &parts {
        match part {
            Part::Song(uri) => {
                let Some(id) = uri.strip_prefix(TRACK_PREFIX) else {
                    continue;
                };
                let Some(song) = hydrated.get(id) else {
                    continue;
                };
                // an empty lead-in clears what an earlier set said before the same song
                let lead_in = std::mem::take(&mut said);
                if with_speech {
                    tracks.extend(lead_in.iter().cloned());
                }
                lead_ins.insert(id.to_owned(), lead_in);
                tracks.push(song.clone());
            }
            Part::Speech(id) => said.extend(spoken.get(id).map(|row| speech_track(id, row))),
            Part::Silent => {}
        }
    }
    session.remember_dj(fresh, openers, voiced, lead_ins);
    pending.said = said;
    Ok(DjBatch {
        tracks,
        next: next.map(|chain| {
            Arc::new(More {
                session: session.clone(),
                chain,
                pending,
            }) as Arc<dyn DjPage>
        }),
    })
}

/// A spoken link as a track of the queue, credited to the DJ's voice.
fn speech_track(id: &str, row: &ContextTrack) -> Track {
    let text = |key: &str| -> Arc<str> {
        row.metadata
            .get(key)
            .map(String::as_str)
            .unwrap_or_default()
            .into()
    };
    Track {
        id: Some(TrackId::Provider(id.to_owned())),
        name: row.metadata.get("title").cloned().unwrap_or_default(),
        playable: true,
        artists: text("album_artist_name"),
        album: text("album_title"),
        album_artist: text("album_artist_name"),
        cover: row.metadata.get("image_url").map(|url| url.as_str().into()),
        ..Track::default()
    }
}

/// Picks the rows of a DJ set Sonora plays, and the ids of those that open a section: a spoken
/// link that introduces one, or the first song after it when Spotify sent no voice for it.
/// Each row comes with whether it introduces a section.
fn sections<'a>(
    rows: impl IntoIterator<Item = (Part<'a>, bool)>,
    opening: &mut bool,
) -> (Vec<Part<'a>>, HashSet<String>) {
    let mut parts = Vec::new();
    let mut openers = HashSet::new();
    for (part, introduces) in rows {
        *opening |= introduces;
        let id = match part {
            Part::Song(uri) => uri.strip_prefix(TRACK_PREFIX),
            Part::Speech(id) => Some(id),
            Part::Silent => None,
        };
        let Some(id) = id else {
            continue;
        };
        if std::mem::take(opening) {
            openers.insert(id.to_owned());
        }
        parts.push(part);
    }
    (parts, openers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_intro_can_open_the_next_batch() {
        let mut opening = false;
        sections([(Part::Silent, true)], &mut opening);
        let (_, openers) = sections(
            [
                (Part::Song("spotify:track:a"), false),
                (Part::Song("spotify:track:b"), false),
            ],
            &mut opening,
        );
        assert_eq!(openers, HashSet::from(["a".to_owned()]));
    }

    #[test]
    fn an_introduction_opens_its_section() {
        let (parts, openers) = sections(
            [
                (Part::Speech("welcome"), false),
                (Part::Speech("intro"), true),
                (Part::Song("spotify:track:a"), false),
                (Part::Song("spotify:track:b"), false),
                (Part::Speech("outro"), false),
                (Part::Silent, true),
                (Part::Song("spotify:track:c"), false),
            ],
            &mut false,
        );
        assert_eq!(parts.len(), 6);
        assert!(!parts.contains(&Part::Silent));
        assert_eq!(openers, HashSet::from(["intro".to_owned(), "c".to_owned()]));
    }
}
