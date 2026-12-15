//! Finding a listen in MusicBrainz, for the services whose records link a play to its recording,
//! release and artist there.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use reqwest::StatusCode;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::Play;

const API: &str = "https://musicbrainz.org/ws/2";
const RESULTS: &str = "10";
/// How many releases of one recording are weighed for the one a play links to.
const RELEASE_RESULTS: &str = "50";
/// MusicBrainz refuses a client that does not say who it is.
const AGENT: &str = concat!(
    "sonora/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/sonorahq/sonora)"
);
/// MusicBrainz allows one request a second from a client, and answers 503 to one that sends more.
const SPACING: Duration = Duration::from_secs(1);
/// How long to wait before asking again after MusicBrainz said it was busy, which is what its
/// `Retry-After` asks for, and how many times to ask before giving up. Under load it sheds about
/// half of all searches.
const BUSY_WAIT: Duration = Duration::from_secs(1);
pub(crate) const ATTEMPTS: usize = 5;
const REQUEST_WAIT: Duration = Duration::from_secs(10);
/// How far the length of a recording may stray from the play's before it counts as another take.
const LENGTH_SLACK: Duration = Duration::from_secs(10);
/// How many recent answers are kept, so a now-playing report and the listen that follows it ask
/// once between them.
const REMEMBERED: usize = 32;

/// What MusicBrainz knows a listen as. The ids are bare UUIDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub recording: String,
    pub release: Option<String>,
    /// The release group `release` belongs to.
    pub release_group: Option<String>,
    /// The recording's track on `release`.
    pub track: Option<String>,
    /// The id of the credited artist whose name is the play's artist.
    pub artist: Option<String>,
    pub isrc: Option<String>,
}

/// The shared MusicBrainz client used across scrobbling services.
pub(crate) fn shared() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| Client::new(API, SPACING, BUSY_WAIT))
}

/// The recording `play` is, found by its ISRC when the provider gave one, and otherwise by a search
/// on its title and artist that only takes a recording whose title, artist and length agree with
/// the play. `None` when nothing matches or MusicBrainz cannot be asked, since the listen is sent
/// either way.
pub async fn identify(play: &Play) -> Option<Identity> {
    shared().identify(play).await
}

/// A MusicBrainz lookup client with its own rate limit clock and answer cache.
pub(crate) struct Client {
    api: String,
    spacing: Duration,
    busy_wait: Duration,
    answers: Mutex<VecDeque<(Key, Option<Identity>)>>,
    last: tokio::sync::Mutex<Option<Instant>>,
}

impl Client {
    /// Creates a client against `api`, spacing requests by `spacing` and waiting `busy_wait`
    /// between 503 retries.
    pub(crate) fn new(api: impl Into<String>, spacing: Duration, busy_wait: Duration) -> Self {
        let api = api.into().trim_end_matches('/').to_owned();
        Self {
            api,
            spacing,
            busy_wait,
            answers: Mutex::new(VecDeque::new()),
            last: tokio::sync::Mutex::const_new(None),
        }
    }

    /// The recording `play` is, found by its ISRC when the provider gave one, and otherwise by a
    /// search on its title and artist that only takes a recording whose title, artist and length
    /// agree with the play. Returns `Ok(None)` and caches it when MusicBrainz knew nothing
    /// matching, while lookup failures stay uncached and propagate for retry classification.
    pub(crate) async fn try_identify(&self, play: &Play) -> Result<Option<Identity>> {
        let key = Key::of(play);
        if let Some(known) = self.recall(&key) {
            return Ok(known);
        }
        let found = self.lookup(play).await?;
        self.remember(key, found.clone());
        Ok(found)
    }

    /// Best-effort wrapper around [`Self::try_identify`] for listens that still submit without
    /// MusicBrainz ids when MusicBrainz cannot be asked.
    pub(crate) async fn identify(&self, play: &Play) -> Option<Identity> {
        match self.try_identify(play).await {
            Ok(found) => found,
            Err(error) => {
                log::info!("scrobble: cannot find the listen in musicbrainz: {error:#}");
                None
            }
        }
    }

    /// The answer already kept for `play`, without asking MusicBrainz.
    pub(crate) fn known(&self, play: &Play) -> Option<Identity> {
        self.recall(&Key::of(play)).flatten()
    }

    /// The answer kept for `key`, `Some(None)` when MusicBrainz was asked and knew nothing.
    fn recall(&self, key: &Key) -> Option<Option<Identity>> {
        let remembered = self.answers.lock().ok()?;
        remembered
            .iter()
            .find(|(known, _)| known == key)
            .map(|(_, found)| found.clone())
    }

    fn remember(&self, key: Key, found: Option<Identity>) {
        let Ok(mut remembered) = self.answers.lock() else {
            return;
        };
        remembered.retain(|(known, _)| *known != key);
        if remembered.len() >= REMEMBERED {
            remembered.pop_front();
        }
        remembered.push_back((key, found));
    }

    /// Asks by ISRC first, then by title and artist. An ISRC MusicBrainz does not know falls
    /// through to the search, since many recordings there carry none.
    async fn lookup(&self, play: &Play) -> Result<Option<Identity>> {
        if let Some(isrc) = play.isrc.as_deref().filter(|isrc| !isrc.is_empty()) {
            let found = self
                .recordings(&format!("isrc:\"{}\"", quoted(isrc)))
                .await?;
            let titles = titles(&play.title);
            let chosen = found
                .iter()
                .find(|recording| titles.contains(&fold(&recording.title)))
                .or_else(|| found.first());
            if let Some(recording) = chosen {
                return Ok(Some(self.identity(recording, play).await));
            }
        }

        let titles = titles(&play.title);
        if titles.is_empty() {
            return Ok(None);
        }
        let terms = titles
            .iter()
            .map(|title| format!("recording:\"{}\"", quoted(title)))
            .collect::<Vec<_>>()
            .join(" OR ");
        let query = format!("({terms}) AND artist:\"{}\"", quoted(&play.artist));
        let found = self.recordings(&query).await?;
        let Some(recording) = found
            .iter()
            .find(|recording| matches(recording, play, &titles))
        else {
            return Ok(None);
        };
        Ok(Some(self.identity(recording, play).await))
    }

    /// The recordings a search finds, best scored first.
    async fn recordings(&self, query: &str) -> Result<Vec<Recording>> {
        let found: Found = self
            .ask(
                &format!("{}/recording", self.api),
                &[("query", query), ("fmt", "json"), ("limit", RESULTS)],
            )
            .await
            .context("cannot search musicbrainz")?;
        Ok(found.recordings)
    }

    /// Every release a recording appears on, with whether each has front art and its release
    /// group.
    async fn releases(&self, recording: &str) -> Result<Vec<Release>> {
        let found: Releases = self
            .ask(
                &format!("{}/release", self.api),
                &[
                    ("recording", recording),
                    ("inc", "release-groups"),
                    ("fmt", "json"),
                    ("limit", RELEASE_RESULTS),
                ],
            )
            .await
            .context("cannot list the releases of a musicbrainz recording")?;
        Ok(found.releases)
    }

    /// The recording's track on the release `release`, from a lookup of the release's tracks.
    async fn track_on(&self, release: &str, recording: &str) -> Result<Option<String>> {
        let found: Release = self
            .ask(
                &format!("{}/release/{release}", self.api),
                &[("inc", "recordings"), ("fmt", "json")],
            )
            .await
            .context("cannot read the tracks of a musicbrainz release")?;
        Ok(found
            .media
            .into_iter()
            .flat_map(|medium| medium.tracks)
            .find(|track| {
                track
                    .recording
                    .as_ref()
                    .is_some_and(|found| found.id == recording)
            })
            .map(|track| track.id))
    }

    /// Sends one request, waiting its turn under MusicBrainz's rate limit and asking again while
    /// the server says it is busy.
    async fn ask<T: DeserializeOwned>(&self, url: &str, query: &[(&str, &str)]) -> Result<T> {
        for attempt in 0..ATTEMPTS {
            if attempt > 0 && !self.busy_wait.is_zero() {
                tokio::time::sleep(self.busy_wait).await;
            }
            self.turn().await;
            let answer = super::http()
                .get(url)
                .header(reqwest::header::USER_AGENT, AGENT)
                .query(query)
                .timeout(REQUEST_WAIT)
                .send()
                .await
                .context("cannot reach musicbrainz")?;
            if answer.status() == StatusCode::SERVICE_UNAVAILABLE {
                continue;
            }
            return answer
                .error_for_status()
                .context("musicbrainz refused the request")?
                .json()
                .await
                .context("cannot read the musicbrainz answer");
        }
        Err(super::Temporary("musicbrainz stayed busy".into()).into())
    }

    /// Waits until [`Self::spacing`] has passed since the last request any lookup sent.
    async fn turn(&self) {
        if self.spacing.is_zero() {
            return;
        }
        let mut last = self.last.lock().await;
        if let Some(sent) = *last {
            let due = sent + self.spacing;
            let now = Instant::now();
            if due > now {
                tokio::time::sleep(due - now).await;
            }
        }
        *last = Some(Instant::now());
    }

    /// The ids a matched recording gives the play. The release is looked up among all of the
    /// recording's releases, falling back to the few the search listed when that lookup fails. The
    /// recording's track on it comes from the search when the search listed that release, and from
    /// a lookup of the release otherwise.
    async fn identity(&self, recording: &Recording, play: &Play) -> Identity {
        let artist = fold(&play.artist);
        let listed = self.releases(&recording.id).await.unwrap_or_else(|error| {
            log::info!("scrobble: {error:#}");
            Vec::new()
        });
        let release = match listed.is_empty() {
            true => best_release(&recording.releases, play),
            false => best_release(&listed, play),
        };
        let searched = release.and_then(|release| {
            recording
                .releases
                .iter()
                .find(|listed| listed.id == release.id)
                .and_then(|listed| listed.media.iter().flat_map(|medium| &medium.tracks).next())
                .map(|track| track.id.clone())
        });
        let track = match (searched, release) {
            (Some(track), _) => Some(track),
            (None, Some(release)) => self
                .track_on(&release.id, &recording.id)
                .await
                .unwrap_or_else(|error| {
                    log::info!("scrobble: {error:#}");
                    None
                }),
            (None, None) => None,
        };
        Identity {
            recording: recording.id.clone(),
            release: release.map(|release| release.id.clone()),
            release_group: release
                .and_then(|release| release.group.as_ref())
                .map(|group| group.id.clone()),
            track,
            artist: recording
                .credit
                .iter()
                .find(|credit| fold(&credit.name) == artist || fold(&credit.artist.name) == artist)
                .map(|credit| credit.artist.id.clone()),
            isrc: play
                .isrc
                .clone()
                .filter(|isrc| !isrc.is_empty())
                .or_else(|| recording.isrcs.first().cloned()),
        }
    }
}

/// Which play an answer belongs to.
#[derive(Clone, PartialEq, Eq)]
struct Key {
    artist: String,
    title: String,
    album: Option<String>,
    isrc: Option<String>,
    seconds: u64,
}

impl Key {
    fn of(play: &Play) -> Self {
        Self {
            artist: play.artist.clone(),
            title: play.title.clone(),
            album: play.album.clone(),
            isrc: play.isrc.clone(),
            seconds: play.duration.as_secs(),
        }
    }
}

#[derive(Deserialize)]
struct Found {
    #[serde(default)]
    recordings: Vec<Recording>,
}

#[derive(Deserialize)]
struct Recording {
    id: String,
    title: String,
    /// The length in milliseconds, absent when nobody entered one.
    length: Option<u64>,
    #[serde(rename = "artist-credit", default)]
    credit: Vec<Credit>,
    #[serde(default)]
    releases: Vec<Release>,
    #[serde(default)]
    isrcs: Vec<String>,
}

#[derive(Deserialize)]
struct Credit {
    /// The name as this recording credits it, which may differ from the artist's own.
    name: String,
    artist: CreditedArtist,
}

#[derive(Deserialize)]
struct CreditedArtist {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Releases {
    #[serde(default)]
    releases: Vec<Release>,
}

#[derive(Deserialize)]
struct Release {
    id: String,
    title: String,
    status: Option<String>,
    /// What the Cover Art Archive holds for the release. Only a release lookup or browse says, a
    /// search leaves it out.
    #[serde(rename = "cover-art-archive")]
    art: Option<Art>,
    #[serde(rename = "release-group")]
    group: Option<Group>,
    /// The release's discs. A search lists only the searched recording's track on each, a
    /// release lookup with its recordings lists every track, and a browse lists none.
    #[serde(default)]
    media: Vec<Medium>,
}

#[derive(Deserialize)]
struct Group {
    id: String,
}

#[derive(Deserialize)]
struct Medium {
    /// A search names the list `track` and a lookup names it `tracks`.
    #[serde(alias = "track", default)]
    tracks: Vec<ReleaseTrack>,
}

#[derive(Deserialize)]
struct ReleaseTrack {
    id: String,
    /// What the track is a recording of. Only a release lookup says, since a search lists only
    /// the searched recording's track.
    recording: Option<RecordingRef>,
}

#[derive(Deserialize)]
struct RecordingRef {
    id: String,
}

#[derive(Deserialize)]
struct Art {
    #[serde(default)]
    front: bool,
}

/// Whether a search result is the play rather than a namesake, a live take or another edit.
fn matches(recording: &Recording, play: &Play, titles: &[String]) -> bool {
    let artist = fold(&play.artist);
    let credited = recording
        .credit
        .iter()
        .any(|credit| fold(&credit.name) == artist || fold(&credit.artist.name) == artist);
    let length = match (recording.length, play.duration.is_zero()) {
        (Some(millis), false) => {
            Duration::from_millis(millis).abs_diff(play.duration) <= LENGTH_SLACK
        }
        _ => true,
    };
    credited && length && titles.contains(&fold(&recording.title))
}

/// The release a play links to, which is where teal.fm takes its cover from. A pseudo-release,
/// which only lists another release under a translated title and seldom has art, comes last.
/// Otherwise the play's own album comes first, then a release with front art, then an official
/// one over a bootleg, and among equals the first MusicBrainz listed.
fn best_release<'a>(releases: &'a [Release], play: &Play) -> Option<&'a Release> {
    let album = play.release().map(fold);
    let rank = |release: &Release| {
        (
            release.status.as_deref() != Some("Pseudo-Release"),
            album.as_deref() == Some(fold(&release.title).as_str()),
            release.art.as_ref().is_some_and(|art| art.front),
            release.status.as_deref() == Some("Official"),
        )
    };
    releases.iter().rev().max_by_key(|release| rank(release))
}

/// The titles a recording of the play may carry in MusicBrainz, folded: the title as the provider
/// gave it, without a bracketed featured-artist note, and without a ` - ` translation after it,
/// since MusicBrainz credits featured artists apart and keeps a title in its own script.
fn titles(title: &str) -> Vec<String> {
    let bare = unfeatured(title);
    let mut titles = vec![fold(title), fold(&bare)];
    if let Some((before, _)) = bare.split_once(" - ") {
        titles.push(fold(before));
    }
    titles.retain(|title| !title.is_empty());
    titles.dedup();
    titles
}

/// `title` without the bracketed notes that name a featured artist, such as `(feat. X)`.
fn unfeatured(title: &str) -> String {
    let mut kept = String::with_capacity(title.len());
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[']) {
        let close = match rest.as_bytes()[open] {
            b'(' => ')',
            _ => ']',
        };
        let Some(length) = rest[open..].find(close) else {
            break;
        };
        let inside = rest[open + 1..open + length].trim_start().to_lowercase();
        let featuring = ["feat.", "feat ", "featuring ", "ft.", "ft ", "with "]
            .iter()
            .any(|word| inside.starts_with(word));
        kept.push_str(&rest[..open]);
        if !featuring {
            kept.push_str(&rest[open..=open + length]);
        }
        rest = &rest[open + length + 1..];
    }
    kept.push_str(rest);
    kept
}

/// A name the way two catalogues are compared: lowercase with its spaces collapsed, and with the
/// typographic apostrophes, quotes, dashes and ellipses MusicBrainz prefers spelled the plain way
/// most providers write them.
fn fold(text: &str) -> String {
    let plain = text
        .replace(['’', '‘', 'ʼ', '＇'], "'")
        .replace(['“', '”'], "\"")
        .replace(['‐', '‑', '–', '—'], "-")
        .replace('…', "...");
    plain
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// `text` made safe inside a quoted Lucene term, which MusicBrainz searches are.
fn quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{Scripted, play};

    const RECORDING_MBID: &str = "11111111-2222-3333-4444-555555555555";

    fn matched_recording_body() -> String {
        serde_json::json!({
            "recordings": [{
                "id": RECORDING_MBID,
                "title": "Title",
                "length": 200_000,
                "artist-credit": [{
                    "name": "Artist",
                    "artist": {
                        "id": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
                        "name": "Artist"
                    }
                }]
            }]
        })
        .to_string()
    }

    /// A search names a disc's tracks `track` and a release lookup names them `tracks`.
    #[test]
    fn reads_tracks_of_a_search_and_a_lookup() {
        let searched: Release = serde_json::from_str(
            r#"{"id":"r","title":"t","media":[{"track":[{"id":"s","number":"7"}]}]}"#,
        )
        .unwrap();
        let looked_up: Release = serde_json::from_str(
            r#"{"id":"r","title":"t","release-group":{"id":"g"},
                "media":[{"tracks":[{"id":"l","recording":{"id":"x"}}]}]}"#,
        )
        .unwrap();
        assert_eq!(searched.media[0].tracks[0].id, "s");
        assert_eq!(looked_up.media[0].tracks[0].id, "l");
        assert_eq!(looked_up.group.map(|group| group.id).as_deref(), Some("g"));
    }

    #[tokio::test]
    async fn transient_lookup_failures_are_retryable_and_uncached() {
        let mut replies = vec![("503 Service Unavailable", "{}".into()); ATTEMPTS];
        replies.push(("502 Bad Gateway", "{}".into()));
        replies.push(("403 Forbidden", "{}".into()));
        replies.push(("200 OK", matched_recording_body()));
        replies.push(("200 OK", r#"{"releases":[]}"#.into()));
        let server = Scripted::start(replies).await;
        let client = Client::new(server.url(), Duration::ZERO, Duration::ZERO);
        let listen = play(None);

        let busy = client.try_identify(&listen).await.unwrap_err();
        assert!(crate::Temporary::in_error(&busy));
        assert!(client.recall(&Key::of(&listen)).is_none());
        assert_eq!(server.requests().len(), ATTEMPTS);

        let gateway = client.try_identify(&listen).await.unwrap_err();
        assert!(crate::Temporary::in_error(&gateway));
        assert!(client.recall(&Key::of(&listen)).is_none());
        assert_eq!(server.requests().len(), ATTEMPTS + 1);

        let forbidden = client.try_identify(&listen).await.unwrap_err();
        assert!(!crate::Temporary::in_error(&forbidden));
        assert!(client.recall(&Key::of(&listen)).is_none());
        assert_eq!(server.requests().len(), ATTEMPTS + 2);

        let found = client.try_identify(&listen).await.unwrap().unwrap();
        assert_eq!(found.recording, RECORDING_MBID);
        assert_eq!(server.requests().len(), ATTEMPTS + 4);

        let cached = client.try_identify(&listen).await.unwrap().unwrap();
        assert_eq!(cached, found);
        assert_eq!(server.requests().len(), ATTEMPTS + 4);
    }

    #[tokio::test]
    async fn genuine_no_match_succeeds_and_is_cached() {
        let server = Scripted::start(vec![("200 OK", r#"{"recordings":[]}"#.into())]).await;
        let client = Client::new(server.url(), Duration::ZERO, Duration::ZERO);
        let listen = play(None);

        assert!(client.try_identify(&listen).await.unwrap().is_none());
        assert_eq!(client.recall(&Key::of(&listen)), Some(None));
        assert_eq!(server.requests().len(), 1);

        assert!(client.try_identify(&listen).await.unwrap().is_none());
        assert_eq!(server.requests().len(), 1);
    }

    #[tokio::test]
    async fn best_effort_identify_does_not_cache_transient_failures() {
        let server = Scripted::start(vec![
            ("502 Bad Gateway", "{}".into()),
            ("200 OK", matched_recording_body()),
            ("200 OK", r#"{"releases":[]}"#.into()),
        ])
        .await;
        let client = Client::new(server.url(), Duration::ZERO, Duration::ZERO);
        let listen = play(None);

        assert!(client.identify(&listen).await.is_none());
        assert!(client.recall(&Key::of(&listen)).is_none());
        assert_eq!(server.requests().len(), 1);

        let found = client.identify(&listen).await.unwrap();
        assert_eq!(found.recording, RECORDING_MBID);
        assert_eq!(server.requests().len(), 3);
    }
}
