use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use music::Encoding;
use reqwest::header::AUTHORIZATION;
use serde::{Deserialize, Serialize};

use super::musicbrainz::{self, Identity};
use super::{Account, Audio, Details, Link, Play, Rejected, Secret, Service, host, root};

/// The public instance, used whenever the account names no `server` of its own.
const API: &str = "https://api.listenbrainz.org";
const SETTINGS: &str = "https://listenbrainz.org/settings/";
/// How many listens the endpoint takes in one call.
const BATCH: usize = 50;
const CLIENT: &str = "Sonora";
/// The version both the player and the submitting client report, since Sonora is both.
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Spotify's domain, for which ListenBrainz also takes the track's link as `spotify_id`.
const SPOTIFY: &str = "spotify.com";
/// YouTube Music's domain, for which ListenBrainz takes the video id as `youtube_id`.
const YOUTUBE: &str = "music.youtube.com";
/// ListenBrainz keeps at most this many tags on a listen, each at most `TAG_LENGTH` long.
const TAGS: usize = 50;
const TAG_LENGTH: usize = 64;
/// The one server kind `tapedeck_source` names.
const NAVIDROME: &str = "navidrome";
/// How long a now-playing report waits on MusicBrainz before it goes without the ids, so the
/// server hears of the track while it still plays. A lookup takes three requests a second apart.
const NOW_WAIT: Duration = Duration::from_secs(5);
/// How long one batch of listens waits on MusicBrainz in all. Lookups go one a second, so a full
/// batch would wait over a minute, and the listens still unknown after this go with whatever an
/// earlier lookup found.
const BATCH_WAIT: Duration = Duration::from_secs(20);

pub struct ListenBrainz;

#[async_trait]
impl Service for ListenBrainz {
    fn id(&self) -> &'static str {
        "listenbrainz"
    }

    fn link(&self) -> Link {
        Link::Token
    }

    fn signup(&self) -> Option<&'static str> {
        Some(SETTINGS)
    }

    fn batch(&self) -> usize {
        BATCH
    }

    /// Tapedeck and other servers read a listen's details from namespaced keys in its
    /// `additional_info`, and every other server ignores them.
    fn takes_details(&self) -> bool {
        true
    }

    async fn connect(&self, secret: Secret) -> Result<Account> {
        let Secret::Token { token, server } = secret else {
            bail!("listenbrainz needs a user token");
        };
        let token = token.trim().to_owned();
        if token.is_empty() {
            bail!("listenbrainz needs a user token");
        }
        let server = base(&server);
        let api = match server.is_empty() {
            true => API,
            false => server.as_str(),
        };

        let answer: Validation = super::http()
            .get(format!("{api}/1/validate-token"))
            .header(AUTHORIZATION, format!("Token {token}"))
            .send()
            .await
            .context("cannot reach listenbrainz")?
            .json()
            .await
            .context("cannot read the listenbrainz answer")?;

        if !answer.valid {
            let message = answer.message.unwrap_or_default();
            bail!("listenbrainz refused the token: {message}");
        }

        let name = answer
            .user_name
            .filter(|name| !name.is_empty())
            .or_else(|| (!server.is_empty()).then(|| host(&server)))
            .unwrap_or_default();
        Ok(Account {
            session: token,
            server,
            name,
            ..Account::default()
        })
    }

    async fn now_playing(&self, account: &Account, play: &Play, position: Duration) -> Result<()> {
        let identity = within(play, NOW_WAIT).await;
        let now = Now {
            position,
            paused: false,
        };
        let listen = listen(play, identity.as_ref(), Some(now));
        submit(account, "playing_now", &[listen]).await
    }

    /// Reports the pause as a now-playing listen that says it is paused, for a play that carries
    /// details, since only a server that reads them knows what a paused one means. Without them
    /// the report runs out by itself, as ListenBrainz has no way to take it back. It takes only
    /// the ids the now-playing report already found, so it never lands after a resume.
    async fn paused(&self, account: &Account, play: &Play, position: Duration) -> Result<()> {
        if play.details.is_none() {
            return Ok(());
        }
        let identity = musicbrainz::known(play);
        let now = Now {
            position,
            paused: true,
        };
        let listen = listen(play, identity.as_ref(), Some(now));
        submit(account, "playing_now", &[listen]).await
    }

    async fn scrobble(&self, account: &Account, plays: &[Play]) -> Result<()> {
        for batch in plays.chunks(BATCH) {
            let deadline = Instant::now() + BATCH_WAIT;
            let mut identities = Vec::with_capacity(batch.len());
            for play in batch {
                let left = deadline.saturating_duration_since(Instant::now());
                identities.push(within(play, left).await);
            }
            let listens: Vec<Listen<'_>> = batch
                .iter()
                .zip(&identities)
                .map(|(play, identity)| listen(play, identity.as_ref(), None))
                .collect();
            // `single` carries exactly one listen, and several go as an `import`
            let kind = match listens.len() {
                1 => "single",
                _ => "import",
            };
            submit(account, kind, &listens).await?;
        }
        Ok(())
    }
}

/// Where this account's instance lives. An empty `server` means the public one.
fn api(account: &Account) -> &str {
    match account.server.is_empty() {
        true => API,
        false => account.server.trim_end_matches('/'),
    }
}

/// The root an instance's `/1/` endpoints hang off. Users paste either the root or the API path
/// that tools such as multi-scrobbler print, so a trailing `/1` is dropped.
fn base(url: &str) -> String {
    let url = root(url);
    match url.strip_suffix("/1") {
        Some(rest) => rest.trim_end_matches('/').to_owned(),
        None => url,
    }
}

/// What MusicBrainz knows `play` as, waiting at most `wait` for a lookup and taking only what an
/// earlier one found once that is spent. A lookup cut short keeps running on its own task, so
/// what it finds is remembered for the next report of the same play rather than asked again.
async fn within(play: &Play, wait: Duration) -> Option<Identity> {
    if wait.is_zero() {
        return musicbrainz::known(play);
    }
    let play = play.clone();
    let lookup = tokio::spawn(async move { musicbrainz::identify(&play).await });
    tokio::time::timeout(wait, lookup)
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
}

async fn submit(account: &Account, kind: &str, payload: &[Listen<'_>]) -> Result<()> {
    let answer = super::http()
        .post(format!("{}/1/submit-listens", api(account)))
        .header(AUTHORIZATION, format!("Token {}", account.session))
        .json(&Submission {
            listen_type: kind,
            payload,
        })
        .send()
        .await
        .context("cannot reach listenbrainz")?;

    if answer.status().is_success() {
        return Ok(());
    }
    let status = answer.status();
    let body = answer.text().await.unwrap_or_default();
    // a bad request names a listen the server will never take, unlike a refused token or an
    // outage
    if status == reqwest::StatusCode::BAD_REQUEST {
        return Err(Rejected(format!("listenbrainz ({status}): {body}")).into());
    }
    bail!("listenbrainz refused the request ({status}): {body}");
}

/// Builds one listen. `now` is where a now-playing report stands, which a finished listen has
/// none of, and a now-playing report carries no start time. `identity` is what MusicBrainz knows
/// the play as, which lets a server link the listen without matching its names. Its release
/// goes along only when it is the album the listen names.
fn listen<'a>(play: &'a Play, identity: Option<&Identity>, now: Option<Now>) -> Listen<'a> {
    let named = identity.filter(|found| found.named);
    let provider = play.provider.as_ref();
    let on = |domain: &str| provider.filter(|provider| provider.domain.as_deref() == Some(domain));
    let spotify = on(SPOTIFY);
    let details = play.details.as_ref();
    Listen {
        listened_at: now.is_none().then(|| play.timestamp()),
        track_metadata: Metadata {
            artist_name: &play.artist,
            track_name: &play.title,
            release_name: play.release(),
            additional_info: Extra {
                duration_ms: (!play.duration.is_zero())
                    .then(|| play.duration.as_millis().min(u64::MAX as u128) as u64),
                media_player: CLIENT,
                media_player_version: VERSION,
                submission_client: CLIENT,
                submission_client_version: VERSION,
                recording_mbid: identity.map(|found| found.recording.clone()),
                release_mbid: named.and_then(|found| found.release.clone()),
                release_group_mbid: named.and_then(|found| found.release_group.clone()),
                track_mbid: named.and_then(|found| found.track.clone()),
                work_mbids: identity
                    .map(|found| found.works.clone())
                    .filter(|ids| !ids.is_empty()),
                artist_mbids: identity
                    .map(|found| found.credited.clone())
                    .filter(|ids| !ids.is_empty()),
                isrc: identity
                    .and_then(|found| found.isrc.clone())
                    .or_else(|| play.isrc.clone()),
                tracknumber: play.track_number.filter(|number| *number > 0),
                discnumber: play.disc_number.filter(|number| *number > 0),
                artist_names: Some(play.artists.iter().map(String::as_str).collect::<Vec<_>>())
                    .filter(|names| !names.is_empty()),
                release_artist_name: play.album_artist.as_deref(),
                tags: Some(
                    play.tags
                        .iter()
                        .map(String::as_str)
                        .filter(|tag| tag.chars().count() <= TAG_LENGTH)
                        .take(TAGS)
                        .collect::<Vec<_>>(),
                )
                .filter(|tags| !tags.is_empty()),
                music_service: provider.and_then(|provider| provider.domain.as_deref()),
                music_service_name: provider.map(|provider| provider.name.as_str()),
                origin_url: provider.and_then(|provider| provider.url.as_deref()),
                spotify_id: spotify.and_then(|provider| provider.url.as_deref()),
                spotify_album_id: spotify.and_then(|provider| provider.album_url.as_deref()),
                spotify_artist_ids: spotify
                    .map(|provider| {
                        provider
                            .artist_urls
                            .iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                    })
                    .filter(|ids| !ids.is_empty()),
                youtube_id: on(YOUTUBE).and_then(|provider| provider.id.as_deref()),
                tapedeck_audio: details
                    .and_then(|details| details.audio.as_ref())
                    .map(TapedeckAudio::of),
                tapedeck_device: details.map(TapedeckDevice::of),
                tapedeck_session: details.map(|details| TapedeckSession {
                    is_shuffle: details.shuffle,
                    queue_source: details.queue.as_deref(),
                }),
                tapedeck_source: details
                    .and_then(|details| details.navidrome.as_deref())
                    .map(|song_id| TapedeckSource {
                        kind: NAVIDROME,
                        song_id,
                    }),
                tapedeck_playback: details.and(now).map(|now| TapedeckPlayback {
                    position_ms: now.position.as_millis().min(u64::MAX as u128) as u64,
                    state: match now.paused {
                        true => "paused",
                        false => "playing",
                    },
                }),
            },
        },
    }
}

/// The platform as people write it, `macOS` rather than Rust's `macos`.
fn platform() -> &'static str {
    match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "macOS",
        "windows" => "Windows",
        "freebsd" => "FreeBSD",
        other => other,
    }
}

/// The name a codec goes by in `tapedeck_audio`, whether it is lossless, its bit depth and its
/// bit rate. `None` for a codec Sonora has no name for.
fn codec(encoding: Encoding) -> Option<(&'static str, bool, Option<u8>, Option<u32>)> {
    let kbps = |kbps: u32| (kbps > 0).then_some(kbps);
    let known = match encoding {
        Encoding::Flac { depth, .. } => ("flac", true, Some(depth), None),
        Encoding::Alac { depth } => ("alac", true, Some(depth), None),
        Encoding::Pcm { depth } => ("pcm", true, Some(depth), None),
        Encoding::Aac { kbps: rate } => ("aac", false, None, kbps(rate)),
        Encoding::Vorbis { kbps: rate } => ("vorbis", false, None, kbps(rate)),
        Encoding::Mp3 { kbps: rate } => ("mp3", false, None, kbps(rate)),
        Encoding::Opus { kbps: rate } => ("opus", false, None, kbps(rate)),
        Encoding::Other => return None,
    };
    Some(known)
}

#[derive(Deserialize)]
struct Validation {
    valid: bool,
    user_name: Option<String>,
    message: Option<String>,
}

#[derive(Serialize)]
struct Submission<'a> {
    listen_type: &'a str,
    payload: &'a [Listen<'a>],
}

#[derive(Serialize)]
struct Listen<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    listened_at: Option<i64>,
    track_metadata: Metadata<'a>,
}

#[derive(Serialize)]
struct Metadata<'a> {
    artist_name: &'a str,
    track_name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_name: Option<&'a str>,
    additional_info: Extra<'a>,
}

/// Where a now-playing report stands.
#[derive(Clone, Copy)]
struct Now {
    position: Duration,
    paused: bool,
}

/// The listen's `additional_info`. Every optional key is left out when unknown, and the
/// `tapedeck_*` keys are sent only for a play that carries details.
#[derive(Serialize)]
struct Extra<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
    media_player: &'static str,
    media_player_version: &'static str,
    submission_client: &'static str,
    submission_client_version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    recording_mbid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_mbid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_group_mbid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    track_mbid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    work_mbids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artist_mbids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    isrc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tracknumber: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    discnumber: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artist_names: Option<Vec<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_artist_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tags: Option<Vec<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    music_service: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    music_service_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin_url: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spotify_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spotify_album_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spotify_artist_ids: Option<Vec<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    youtube_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tapedeck_audio: Option<TapedeckAudio>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tapedeck_device: Option<TapedeckDevice<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tapedeck_session: Option<TapedeckSession<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tapedeck_source: Option<TapedeckSource<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tapedeck_playback: Option<TapedeckPlayback>,
}

/// How the track was encoded. The codec, depth, rate and bit rate describe the source file, and
/// the `delivery_*` keys appear only when a server converted it on the way.
#[derive(Serialize)]
struct TapedeckAudio {
    #[serde(skip_serializing_if = "Option::is_none")]
    codec: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_lossless: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bit_depth: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    channels: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bitrate: Option<u32>,
    is_transcoded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery_codec: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery_bitrate: Option<u32>,
}

impl TapedeckAudio {
    fn of(audio: &Audio) -> Self {
        let source = audio.source.and_then(codec);
        let delivered = audio.delivered.and_then(codec);
        let rate = match audio.source {
            Some(Encoding::Flac { rate, .. }) => Some(rate),
            _ => audio.rate,
        };
        Self {
            codec: source.map(|(name, ..)| name),
            is_lossless: source.map(|(_, lossless, ..)| lossless),
            sample_rate: rate.filter(|rate| *rate > 0),
            bit_depth: source.and_then(|(_, _, depth, _)| depth),
            channels: audio.channels.filter(|channels| *channels > 0),
            bitrate: source.and_then(|(.., kbps)| kbps),
            is_transcoded: audio.delivered.is_some(),
            delivery_codec: delivered.map(|(name, ..)| name),
            delivery_bitrate: delivered.and_then(|(.., kbps)| kbps),
        }
    }
}

/// What played the track. Tapedeck keys the device on `machine_id`, which is left out while the
/// install has none yet rather than sent empty.
#[derive(Serialize)]
struct TapedeckDevice<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    machine_id: Option<&'a str>,
    player_name: &'static str,
    player_version: &'static str,
    platform: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_device: Option<&'a str>,
}

impl<'a> TapedeckDevice<'a> {
    fn of(details: &'a Details) -> Self {
        Self {
            machine_id: Some(details.machine.as_str()).filter(|id| !id.is_empty()),
            player_name: CLIENT,
            player_version: VERSION,
            platform: platform(),
            output_device: details.output.as_deref(),
        }
    }
}

#[derive(Serialize)]
struct TapedeckSession<'a> {
    is_shuffle: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    queue_source: Option<&'a str>,
}

#[derive(Serialize)]
struct TapedeckSource<'a> {
    kind: &'static str,
    song_id: &'a str,
}

#[derive(Serialize)]
struct TapedeckPlayback {
    position_ms: u64,
    state: &'static str,
}
