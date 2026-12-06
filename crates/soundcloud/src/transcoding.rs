//! Which of a track's transcodings to play, and what resolving one gives back.
//!
//! `GET tracks/{id}` lists `media.transcodings`, each a protocol, a preset and a mime type, and
//! hands over the `track_authorization` that resolving one needs. Resolving answers with the url
//! of a media playlist, and for a protected protocol with the `licenseAuthToken` the license
//! server wants. Uploads come as clear `hls`; label releases only as `ctr-encrypted-hls`, CENC
//! under Widevine, and `cbc-encrypted-hls`, which is FairPlay's `cbcs` and is passed over. A
//! Go+ track comes to a free account only as a thirty second `snipped` preview, and Sonora
//! refuses that rather than play a preview as if it were the track.

use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use music::{Encoding, Quality};
use serde_json::Value;

use crate::client::SoundCloudClient;
use crate::hls::{self, Playlist};
use crate::playback::QUALITIES;

/// The bit rate SoundCloud's MP3 presets stream at.
const MP3_KBPS: u32 = 128;

/// How a transcoding's segments are protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Protection {
    Clear,
    /// CENC under Widevine, `ctr-encrypted-hls`.
    Widevine,
}

/// What a transcoding's segments hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    /// AAC in fMP4.
    Aac,
    /// MP3, cut into byte ranges of one file.
    Mp3,
}

/// One way SoundCloud streams a track that Sonora can play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Transcoding {
    /// The api-v2 url that resolves to the media playlist.
    pub url: String,
    pub protection: Protection,
    pub format: Format,
    /// SoundCloud's name for the encode, such as `aac_160k`.
    pub preset: String,
    pub kbps: u32,
}

/// A track resolved down to what playing it takes.
pub(crate) struct Located {
    pub transcoding: Transcoding,
    pub playlist: Playlist,
    /// What the license server wants for a protected stream.
    pub token: Option<String>,
    /// How long the track is, by the catalog.
    pub duration: Option<Duration>,
}

impl Transcoding {
    /// How the stream is encoded, as the signal path shows it.
    pub fn encoding(&self) -> Encoding {
        match self.format {
            Format::Aac => Encoding::Aac { kbps: self.kbps },
            Format::Mp3 => Encoding::Mp3 { kbps: self.kbps },
        }
    }

    /// Whether `other` is the same encode, whatever url it is reached by today.
    pub fn same(&self, other: &Self) -> bool {
        self.protection == other.protection
            && self.format == other.format
            && self.preset == other.preset
    }
}

/// Looks the track up, picks the transcoding that best fits `quality` and resolves it down to
/// its media playlist.
pub(crate) async fn locate(
    client: &SoundCloudClient,
    media: &reqwest::Client,
    id: &str,
    quality: Quality,
) -> Result<Located> {
    let track = client.get(&format!("tracks/{id}"), &[]).await?;
    let transcoding = choose(&track, quality)?;
    let (playlist, token) = resolve(client, media, &track, &transcoding).await?;
    Ok(Located {
        transcoding,
        playlist,
        token,
        duration: duration(&track),
    })
}

/// Resolves the same encode of track `id` again, for fresh urls once the signed ones lapse.
pub(crate) async fn relocate(
    client: &SoundCloudClient,
    media: &reqwest::Client,
    id: &str,
    wanted: &Transcoding,
) -> Result<Playlist> {
    let track = client.get(&format!("tracks/{id}"), &[]).await?;
    let found = playable(&track)
        .into_iter()
        .find(|transcoding| transcoding.same(wanted))
        .with_context(|| format!("soundcloud no longer streams {id} as {}", wanted.preset))?;
    Ok(resolve(client, media, &track, &found).await?.0)
}

/// The transcoding to play at `quality`: AAC before MP3, the best at or below the level asked
/// for before anything above it, and a clear stream before a protected one of the same encode.
/// A protected one is only considered when this machine can open it, so a track that also
/// streams clear plays without a CDM.
fn choose(track: &Value, quality: Quality) -> Result<Transcoding> {
    let wanted = match quality.within(QUALITIES) {
        Quality::Low => 96,
        Quality::Normal => 160,
        Quality::High | Quality::Lossless | Quality::HiRes => 256,
    };
    let every = playable(track);
    let protected = every
        .iter()
        .filter(|transcoding| transcoding.protection == Protection::Widevine)
        .count();
    // A track that only streams protected says why it cannot play when there is no CDM, the
    // way every protected provider does, so the app can offer the module.
    if protected > 0 && protected == every.len() {
        widevine::require()?;
    }
    let opens = protected > 0 && widevine::available();
    let chosen = every
        .into_iter()
        .filter(|transcoding| opens || transcoding.protection == Protection::Clear)
        .min_by_key(|transcoding| {
            let fits = transcoding.kbps <= wanted;
            (
                transcoding.format == Format::Mp3,
                !fits,
                match fits {
                    true => wanted - transcoding.kbps,
                    false => transcoding.kbps - wanted,
                },
                transcoding.protection == Protection::Widevine,
            )
        });
    if let Some(chosen) = chosen {
        return Ok(chosen);
    }
    let listed = listed(track);
    if listed.iter().any(|(_, _, snipped)| *snipped) {
        bail!("soundcloud only previews this track to this account, it needs Go+");
    }
    if listed.is_empty() {
        let policy = track
            .get("policy")
            .and_then(Value::as_str)
            .unwrap_or("none");
        bail!("soundcloud streams nothing for this track here (policy {policy})");
    }
    let protocols: Vec<&str> = listed.iter().map(|(protocol, _, _)| *protocol).collect();
    bail!("soundcloud streams this track only as {protocols:?}, which sonora cannot open");
}

/// Every transcoding of `track` Sonora can play: a whole track, not a preview, as one media
/// playlist rather than the adaptive master, in a protocol and a format it reads.
fn playable(track: &Value) -> Vec<Transcoding> {
    let Some(transcodings) = track
        .pointer("/media/transcodings")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    transcodings
        .iter()
        .filter_map(|transcoding| {
            if transcoding.get("snipped").and_then(Value::as_bool) == Some(true) {
                return None;
            }
            let protection = match transcoding.pointer("/format/protocol")?.as_str()? {
                "hls" => Protection::Clear,
                "ctr-encrypted-hls" => Protection::Widevine,
                _ => return None,
            };
            let mime = transcoding.pointer("/format/mime_type")?.as_str()?;
            let format = match mime.split(';').next()?.trim() {
                "audio/mp4" => Format::Aac,
                "audio/mpeg" => Format::Mp3,
                _ => return None,
            };
            let preset = transcoding.get("preset")?.as_str()?.to_owned();
            let kbps = match format {
                Format::Aac => preset_kbps(&preset).unwrap_or_default(),
                Format::Mp3 => MP3_KBPS,
            };
            Some(Transcoding {
                url: transcoding.get("url")?.as_str()?.to_owned(),
                protection,
                format,
                preset,
                kbps,
            })
        })
        .collect()
}

/// Every transcoding the track lists, as its protocol, its preset and whether it is a preview,
/// for saying why none of them plays.
fn listed(track: &Value) -> Vec<(&str, &str, bool)> {
    track
        .pointer("/media/transcodings")
        .and_then(Value::as_array)
        .map(|transcodings| {
            transcodings
                .iter()
                .map(|transcoding| {
                    (
                        transcoding
                            .pointer("/format/protocol")
                            .and_then(Value::as_str)
                            .unwrap_or_default(),
                        transcoding
                            .get("preset")
                            .and_then(Value::as_str)
                            .unwrap_or_default(),
                        transcoding.get("snipped").and_then(Value::as_bool) == Some(true),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The bit rate an AAC preset names, `aac_160k` being 160.
fn preset_kbps(preset: &str) -> Option<u32> {
    preset.strip_prefix("aac_")?.strip_suffix('k')?.parse().ok()
}

/// How long the track is by the catalog: the whole of it, not what a preview plays.
fn duration(track: &Value) -> Option<Duration> {
    ["full_duration", "duration"]
        .into_iter()
        .find_map(|key| track.get(key).and_then(Value::as_u64))
        .filter(|millis| *millis > 0)
        .map(Duration::from_millis)
}

/// Resolves `transcoding` of `track` to its media playlist, read and parsed, and the license
/// token a protected one comes with.
async fn resolve(
    client: &SoundCloudClient,
    media: &reqwest::Client,
    track: &Value,
    transcoding: &Transcoding,
) -> Result<(Playlist, Option<String>)> {
    let authorization = track
        .get("track_authorization")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let query: &[(&str, &str)] = match authorization.is_empty() {
        true => &[],
        false => &[("track_authorization", authorization)],
    };
    let answer = client
        .get(&transcoding.url, query)
        .await
        .context("cannot resolve the soundcloud stream")?;
    let url = answer
        .get("url")
        .and_then(Value::as_str)
        .filter(|url| !url.is_empty())
        .context("soundcloud resolved the stream to no url")?;
    let token = answer
        .get("licenseAuthToken")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .map(str::to_owned);
    let text = read_playlist(media, url).await?;
    let playlist = hls::parse(&text, url)?;
    // A clear stream that names a key would reach the decoder as ciphertext, and a protected
    // one without its key or token could never be licensed.
    let fits = match transcoding.protection {
        Protection::Clear => !playlist.sealed && playlist.key.is_none(),
        Protection::Widevine => playlist.key.is_some() && token.is_some(),
    };
    if !fits {
        bail!(
            "soundcloud's {} stream does not carry the keys it should",
            transcoding.preset
        );
    }
    Ok((playlist, token))
}

/// Fetches a media playlist, bounded by [`hls::CEILING`]. The url is signed, so an error never
/// carries it.
async fn read_playlist(media: &reqwest::Client, url: &str) -> Result<String> {
    let mut response = media
        .get(url)
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .context("cannot fetch the soundcloud playlist")?;
    let status = response.status();
    if !status.is_success() {
        bail!("soundcloud answered {status} for the playlist");
    }
    let mut text = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)
        .context("cannot read the soundcloud playlist")?
    {
        if text.len() + chunk.len() > hls::CEILING {
            bail!("the soundcloud playlist is implausibly long");
        }
        text.extend_from_slice(&chunk);
    }
    String::from_utf8(text).context("the soundcloud playlist is not text")
}
