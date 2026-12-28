//! How an Apple Music track becomes bytes: the web playback lookup, the media playlist behind
//! it, the license round trip, and the response that carries the encrypted fMP4.
//!
//! Nothing here knows about audio output. It hands back a [`Media`] that reads as an ordinary
//! clear MP4, and the engine is what turns that into sound.

use std::fmt;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use music::cenc::Media;
use music::hls::attributes;
use music::vault::{Recording, Shelf};
use music::{Encoding, Offer, Quality};
use reqwest::header::{ACCEPT_ENCODING, HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use sound::ranged::{Address, Resuming};
use widevine::{self, Cdm};

use crate::auth::{self, AGENT};
use crate::client::AppleClient;

/// What the track's log lines and its decrypt thread are named.
const NAME: &str = "apple";

/// Where the web player asks what it may play.
const PLAYBACK: &str = "https://play.music.apple.com/WebObjects/MZPlay.woa/wa/webPlayback";

/// Where it exchanges a challenge for a license.
const LICENSE: &str =
    "https://play.itunes.apple.com/WebObjects/MZPlay.woa/wa/acquireWebPlaybackLicense";

/// The flavours a Widevine CDM can open, AAC at 256 kbps and HE-AAC at 64 kbps. The `cbcp` and
/// `ibhp` flavours are delivered under Apple's own `skd://` key system, which it cannot speak.
const FLAVORS: [&str; 2] = ["28:ctrp256", "32:ctrp64"];

/// The levels Apple Music serves Sonora, best first, one for each of `FLAVORS`.
pub(crate) const QUALITIES: &[Offer] = &[
    Offer {
        quality: Quality::High,
        encoding: Encoding::Aac { kbps: 256 },
        up_to: false,
    },
    Offer {
        quality: Quality::Low,
        encoding: Encoding::Aac { kbps: 64 },
        up_to: false,
    },
];

/// How long a playlist or license body may be. Both are small; this only bounds what a wrong
/// answer can cost.
const TEXT_CEILING: usize = 1 << 20;

/// A track resolved down to what it takes to read it: where the media is, and which key opens
/// it for encrypted catalog tracks, or a direct asset URL without a license for plain uploads.
#[derive(Clone, Debug)]
pub struct Resolved {
    /// The media file or fMP4 the track resolves to.
    pub asset: String,
    /// The Widevine key for an encrypted catalog stream, absent on a plain upload.
    pub key: Option<Key>,
    pub duration: Option<Duration>,
    /// The asset is the HE-AAC one, whose priming runs longer.
    pub extended: bool,
}

/// The Widevine key an encrypted stream is licensed with.
#[derive(Clone, Debug)]
pub struct Key {
    /// The `URI` of the Widevine key, passed back to the license endpoint verbatim.
    pub uri: String,
    /// The key id, decoded from the tail of `uri`.
    pub id: Vec<u8>,
    /// The catalog id the license is asked for. The license endpoint refuses a library id, so a
    /// library song is licensed under the `songId` web playback names for it.
    pub song: String,
}

/// A track ready to decode: decrypting as it is read, with its first seconds already in.
/// Clones share the one download and license, so a preloaded track can be both queued behind
/// the current one and kept for the load that follows it.
#[derive(Clone)]
pub struct Loaded {
    pub media: Media,
    pub duration: Option<Duration>,
    /// The asset is the HE-AAC one, whose priming runs longer.
    pub extended: bool,
}

/// What a kept track needs to be licensed again without the playback lookup. The key id is
/// no secret, since the file's own `pssh` carries it.
#[derive(Serialize, Deserialize)]
struct Facts {
    key_uri: String,
    key_id: Vec<u8>,
    /// Empty in a file kept before library songs played. Every such file was licensed under the
    /// id it is kept by.
    #[serde(default)]
    song_id: String,
    duration_ms: Option<u64>,
    extended: bool,
}

/// The asset chosen to play: an encrypted CENC stream or a plain audio file.
#[derive(Debug, PartialEq, Eq)]
enum Selected {
    Ctrp { flavor: &'static str, url: String },
    Plain(String),
}

/// Apple answered the license request and withheld the license. It is told apart from a request
/// that failed on the way, because a kept track is worth resolving again after this one.
#[derive(Debug)]
struct Withheld(String);

impl fmt::Display for Withheld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Withheld {}

/// Resolves a track, licenses it if encrypted, and hands back a reader over its cleartext.
///
/// The body and the license are fetched at the same time: the bytes do not depend on the
/// license, and the CDM is only needed to read what has already arrived, so the round trip
/// costs nothing that the download was not spending anyway. Unencrypted uploaded tracks fetch
/// a direct asset stream without a Widevine license exchange.
///
/// With a shelf, the file is kept as it arrives. A kept catalog track skips the lookup and
/// the download but is licensed afresh on every play, so it plays only while Apple still
/// hands this account its key. When Apple withholds the license for a kept track, the track is
/// resolved again, and downloaded again if it now comes under another key.
pub async fn prepare(
    http: &reqwest::Client,
    adam_id: &str,
    user_token: &str,
    quality: Quality,
    shelf: Option<&Shelf>,
) -> Result<Loaded> {
    let variant = quality.within(QUALITIES).id();
    let recalled = match shelf {
        Some(shelf) => recall(shelf, adam_id, variant).await,
        None => None,
    };
    let bearer = auth::bearer(http).await?;
    let kept = recalled.is_some();
    let (media, resolved) = match recalled {
        Some(recalled) => recalled,
        None => {
            log::info!("apple: resolving track {adam_id}");
            let resolved = resolve(http, adam_id, &bearer, user_token, quality).await?;
            let media = download(http, adam_id, user_token, variant, &resolved, shelf).await?;
            (media, resolved)
        }
    };
    let Some(key) = &resolved.key else {
        return Ok(Loaded {
            media,
            duration: resolved.duration,
            extended: resolved.extended,
        });
    };
    let error = match unlock(http, adam_id, key, &bearer, user_token).await {
        Ok(cdm) => return ready(media, &resolved, key, cdm).await,
        Err(error) => error,
    };
    if !kept || !error.is::<Withheld>() {
        return Err(error);
    }

    log::info!("apple: the kept copy of {adam_id} gets no license, resolving again: {error:#}");
    let fresh = resolve(http, adam_id, &bearer, user_token, quality).await?;
    let media = match &fresh.key {
        Some(now) if now.id == key.id => media,
        _ => {
            log::info!("apple: {adam_id} comes under another key now, downloading again");
            drop(media);
            download(http, adam_id, user_token, variant, &fresh, shelf).await?
        }
    };
    let Some(key) = &fresh.key else {
        return Ok(Loaded {
            media,
            duration: fresh.duration,
            extended: fresh.extended,
        });
    };
    let cdm = unlock(http, adam_id, key, &bearer, user_token).await?;
    ready(media, &fresh, key, cdm).await
}

/// Starts the download of a resolved track, keeping it on `shelf` as it arrives in place of any
/// copy already there.
async fn download(
    http: &reqwest::Client,
    adam_id: &str,
    user_token: &str,
    variant: &str,
    resolved: &Resolved,
    shelf: Option<&Shelf>,
) -> Result<Media> {
    if resolved.key.is_some() {
        widevine::require()?;
    }
    let asset = open_asset(http, &resolved.asset, user_token).await?;
    let total = asset.total();
    let source = match shelf {
        Some(shelf) => {
            let (key_uri, key_id, song_id) = match &resolved.key {
                Some(key) => (key.uri.clone(), key.id.clone(), key.song.clone()),
                None => (String::new(), Vec::new(), String::new()),
            };
            let facts = Facts {
                key_uri,
                key_id,
                song_id,
                duration_ms: resolved
                    .duration
                    .map(|duration| duration.as_millis() as u64),
                extended: resolved.extended,
            };
            let facts = move || serde_json::to_vec(&facts).ok();
            shelf.replace(adam_id, variant, facts, asset)
        }
        None => Recording::through(asset),
    };
    match resolved.key.is_some() {
        true => Ok(Media::pulling(NAME, source, total)),
        false => Media::plain(NAME, source, total).await,
    }
}

/// Licenses `key` for the track resolved as `adam_id` and hands back the CDM holding it. Fails
/// with [`Withheld`] when Apple answers without a license.
async fn unlock(
    http: &reqwest::Client,
    adam_id: &str,
    key: &Key,
    bearer: &str,
    user_token: &str,
) -> Result<Cdm> {
    widevine::require()?;

    log::info!("apple: opening widevine");
    let init = widevine::pssh(&key.id);
    // One exchange at a time, held until the license is in. Preloading the next track while
    // this one licenses is the ordinary case, and the CDM cannot have two challenges open.
    let _licensing = widevine::licensing().await;
    // The lease is held across the license request, so the challenge and its license reach
    // the same CDM host.
    let (cdm, challenge) = tokio::task::spawn_blocking(move || -> Result<(Cdm, Vec<u8>)> {
        let cdm = Cdm::open()?;
        let challenge = cdm.challenge(&init)?;
        Ok((cdm, challenge))
    })
    .await
    .context("the widevine challenge task failed")??;

    log::info!("apple: requesting license");
    let license = license(
        http, &challenge, &key.uri, adam_id, &key.song, bearer, user_token,
    )
    .await?;
    let cdm = tokio::task::spawn_blocking(move || -> Result<Cdm> {
        cdm.accept(&license)?;
        Ok(cdm)
    })
    .await
    .context("the widevine license task failed")??;
    log::info!("apple: license accepted");
    Ok(cdm)
}

/// Hands the licensed CDM to `media` and waits until its first seconds can be read.
async fn ready(mut media: Media, resolved: &Resolved, key: &Key, cdm: Cdm) -> Result<Loaded> {
    media.license(cdm, key.id.clone())?;
    media.decrypt_ahead();
    media.prime().await?;
    Ok(Loaded {
        media,
        duration: resolved.duration,
        extended: resolved.extended,
    })
}

/// The kept file of a track and what licensing it takes, when the vault has it.
async fn recall(shelf: &Shelf, adam_id: &str, variant: &str) -> Option<(Media, Resolved)> {
    let kept = shelf.find(adam_id, variant).await?;
    let facts = serde_json::from_slice::<Facts>(&kept.facts)
        .inspect_err(|error| log::warn!("apple: the kept facts of {adam_id} do not read: {error}"))
        .ok()?;
    let key = (!facts.key_uri.is_empty()).then_some(Key {
        uri: facts.key_uri,
        id: facts.key_id,
        song: match facts.song_id.is_empty() {
            true => adam_id.to_owned(),
            false => facts.song_id,
        },
    });
    let media = match key.is_some() {
        true => {
            log::info!("apple: {adam_id} comes from the vault and is licensed again");
            Media::pulling(NAME, kept.source, Some(kept.length))
        }
        false => {
            log::info!("apple: {adam_id} comes from the vault");
            Media::plain(NAME, kept.source, Some(kept.length))
                .await
                .ok()?
        }
    };
    let resolved = Resolved {
        asset: String::new(),
        key,
        duration: facts.duration_ms.map(Duration::from_millis),
        extended: facts.extended,
    };
    Some((media, resolved))
}

/// Asks web playback for the track and resolves it to a playable asset: an encrypted catalog
/// stream (by reading its media playlist at `quality`) or a direct URL for an unencrypted
/// uploaded track.
pub async fn resolve(
    http: &reqwest::Client,
    adam_id: &str,
    bearer: &str,
    user_token: &str,
    quality: Quality,
) -> Result<Resolved> {
    let body = match AppleClient::is_mine(adam_id) {
        true => serde_json::json!({ "universalLibraryId": adam_id }),
        false => serde_json::json!({ "salableAdamId": adam_id }),
    };
    let request = http
        .post(PLAYBACK)
        .header(USER_AGENT, AGENT)
        .header(reqwest::header::ORIGIN, "https://music.apple.com")
        .header(reqwest::header::REFERER, "https://music.apple.com/")
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {bearer}"))
        .header("x-apple-music-user-token", user_token)
        .json(&body);
    let response = send_reconnecting(request)
        .await
        .context("cannot reach apple web playback")?;
    let status = response.status();
    let answered: serde_json::Value = response
        .json()
        .await
        .with_context(|| format!("cannot read the web playback answer (http {status})"))?;
    if !status.is_success() {
        bail!("apple web playback refused the track: http {status}");
    }
    if let Some(reason) = answered
        .get("failureType")
        .and_then(serde_json::Value::as_str)
        .filter(|reason| !reason.is_empty())
    {
        bail!("apple web playback refused the track: {reason}");
    }

    let song = answered
        .get("songList")
        .and_then(serde_json::Value::as_array)
        .and_then(|songs| songs.first())
        .context("apple web playback listed no song")?;
    let selected = select(song, quality)?;
    match selected {
        Selected::Ctrp { flavor, url: asset } => {
            log::info!("apple: selected {flavor}");
            let playlist = read_playlist(http, &asset).await?;
            let (file, key_uri) = parse_playlist(&playlist, &asset)
                .context("the media playlist carries no widevine key")?;
            let encoded = key_uri
                .rsplit_once(',')
                .map(|(_, kid)| kid)
                .context("the widevine key uri names no key id")?;
            let key_id = STANDARD
                .decode(encoded)
                .context("the widevine key id is not base64")?;
            if key_id.len() != 16 {
                log::warn!("apple: the key id is {} bytes rather than 16", key_id.len());
            }

            Ok(Resolved {
                asset: file,
                key: Some(Key {
                    uri: key_uri,
                    id: key_id,
                    song: song_id(song).unwrap_or_else(|| adam_id.to_owned()),
                }),
                duration: duration(song),
                extended: flavor == FLAVORS[1],
            })
        }
        Selected::Plain(asset) => {
            log::info!("apple: selected plain asset");
            Ok(Resolved {
                asset,
                key: None,
                duration: duration(song),
                extended: false,
            })
        }
    }
}

/// The playback asset chosen from a song entry at `quality`: an encrypted CENC stream (falling
/// back to the other flavour Widevine can open) or a plain upload.
fn select(song: &serde_json::Value, quality: Quality) -> Result<Selected> {
    if song
        .get("hls-playlist-url")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|url| !url.is_empty())
    {
        bail!("the track is served as an hls playlist, which this path cannot read");
    }
    let assets = song
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .context("the song carries no assets")?;
    for asset in assets {
        log::debug!(
            "apple: asset flavor {}",
            asset
                .get("flavor")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("none")
        );
    }
    let url = |flavor: &str| {
        assets
            .iter()
            .find(|asset| asset.get("flavor").and_then(serde_json::Value::as_str) == Some(flavor))
            .and_then(|asset| asset.get("URL").and_then(serde_json::Value::as_str))
            .filter(|url| !url.is_empty())
            .map(str::to_owned)
    };
    let wanted = match quality.within(QUALITIES) {
        Quality::Low | Quality::Normal => FLAVORS[1],
        Quality::High | Quality::Lossless | Quality::HiRes => FLAVORS[0],
    };
    if let Some((flavor, url)) = std::iter::once(wanted)
        .chain(FLAVORS.into_iter().filter(|flavor| *flavor != wanted))
        .find_map(|flavor| url(flavor).map(|url| (flavor, url)))
    {
        return Ok(Selected::Ctrp { flavor, url });
    }
    if let Some(url) = assets.iter().find_map(|asset| {
        let flavor = asset.get("flavor").and_then(serde_json::Value::as_str);
        if !matches!(flavor, None | Some("item:audio")) {
            return None;
        }
        let url = asset.get("URL").and_then(serde_json::Value::as_str)?;
        if url.is_empty() {
            return None;
        }
        let path = url.split_once('?').map_or(url, |(path, _)| path);
        if path.ends_with(".m3u8") {
            return None;
        }
        Some(url.to_owned())
    }) {
        return Ok(Selected::Plain(url));
    }
    bail!("the track has none of the {FLAVORS:?} assets");
}

/// The track length, wherever this answer happens to carry it. Apple has moved it, and a
/// length is a nicety here: the catalog metadata already has one.
fn duration(song: &serde_json::Value) -> Option<Duration> {
    let millis = [
        song.pointer("/assets/0/metadata/durationInMillis"),
        song.pointer("/assets/0/metadata/duration"),
        song.pointer("/metadata/durationInMillis"),
        song.get("durationInMillis"),
    ]
    .into_iter()
    .flatten()
    .find_map(serde_json::Value::as_u64)?;
    Some(Duration::from_millis(millis))
}

/// The catalog id web playback names for a song. It is the one a license is asked for, and for
/// a library song it is the catalog id it was matched to, even one the catalog has since pulled.
fn song_id(song: &serde_json::Value) -> Option<String> {
    match song.get("songId")? {
        serde_json::Value::String(id) if !id.is_empty() => Some(id.clone()),
        serde_json::Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

async fn read_playlist(http: &reqwest::Client, url: &str) -> Result<String> {
    let request = http.get(url).header(USER_AGENT, AGENT);
    let response = send_reconnecting(request)
        .await
        .map_err(reqwest::Error::without_url)
        .context("cannot fetch the media playlist")?
        .error_for_status()
        .map_err(reqwest::Error::without_url)
        .context("apple refused the media playlist")?;
    if response
        .content_length()
        .is_some_and(|len| len as usize > TEXT_CEILING)
    {
        bail!("the media playlist is implausibly long");
    }
    let text = response
        .text()
        .await
        .map_err(reqwest::Error::without_url)
        .context("cannot read the media playlist")?;
    match text.len() > TEXT_CEILING {
        true => bail!("the media playlist is implausibly long"),
        false => Ok(text),
    }
}

/// The `METHOD` Apple gives the CENC key on a `ctrp` playlist. It carries no `KEYFORMAT` at
/// all; the key system is decided by what the license endpoint is asked for.
const CENC_METHOD: &str = "ISO-23001-7";

/// Pulls the fMP4 url and the CENC key uri out of a media playlist.
///
/// A playlist can carry more than one `EXT-X-KEY`, so the right one is picked by what it is
/// rather than by being first: either the Widevine `KEYFORMAT`, or Apple's own CENC method. A
/// FairPlay key is passed over, since `skd://` delivery is not something a Widevine CDM can
/// answer. The `URI` holds a comma, which is why attributes are split with the quoting rules
/// and not on commas alone.
fn parse_playlist(playlist: &str, base: &str) -> Option<(String, String)> {
    let mut key = None;
    let mut map = None;
    for line in playlist.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            // The key lines name a key id and a key system, never a credential, and which ones
            // an asset carries is the first thing to look at when a track will not open.
            log::debug!("apple: playlist key {rest}");
            let attributes = attributes(rest);
            let value = |wanted: &str| {
                attributes
                    .iter()
                    .find(|(name, _)| name == wanted)
                    .map(|(_, value)| value.as_str())
            };
            let cenc = value("KEYFORMAT") == Some(widevine::KEY_FORMAT)
                || value("METHOD") == Some(CENC_METHOD);
            if let Some(uri) = value("URI").filter(|uri| cenc && !uri.starts_with("skd://")) {
                key = Some(uri.to_owned());
            }
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            map = attributes(rest)
                .into_iter()
                .find(|(name, _)| name == "URI")
                .map(|(_, value)| value);
        }
    }
    Some((absolute(&map?, base), key?))
}

/// Resolves a playlist-relative url against the playlist's own.
fn absolute(url: &str, base: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        return url.to_owned();
    }
    match base.rsplit_once('/') {
        Some((root, _)) => format!("{root}/{url}"),
        None => url.to_owned(),
    }
}

/// Exchanges the CDM's challenge for a license for `adam_id`, the id the track was resolved by,
/// asked for under `song`, the catalog id web playback named. Nothing about the license is
/// logged: it is the wrapped content key.
async fn license(
    http: &reqwest::Client,
    challenge: &[u8],
    key_uri: &str,
    adam_id: &str,
    song: &str,
    bearer: &str,
    user_token: &str,
) -> Result<Vec<u8>> {
    let envelope = serde_json::json!({
        "challenge": STANDARD.encode(challenge),
        "key-system": "com.widevine.alpha",
        "uri": key_uri,
        "adamId": song,
        "isLibrary": AppleClient::is_mine(adam_id),
        "user-initiated": true,
    });
    let request = http
        .post(LICENSE)
        .header(USER_AGENT, AGENT)
        .header(reqwest::header::ORIGIN, "https://music.apple.com")
        .header(reqwest::header::REFERER, "https://music.apple.com/")
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {bearer}"))
        .header("x-apple-music-user-token", user_token)
        .json(&envelope);
    let response = send_reconnecting(request)
        .await
        .context("cannot reach the apple license endpoint")?;
    let status = response.status();
    let answered: serde_json::Value = response
        .json()
        .await
        .with_context(|| format!("cannot read the license answer (http {status})"))?;
    if !status.is_success() {
        bail!("apple refused the license: http {status}");
    }
    // Apple answers 200 with the refusal in the body.
    if let Some(code) = answered
        .get("errorCode")
        .and_then(serde_json::Value::as_i64)
        .filter(|code| *code != 0)
    {
        bail!(Withheld(format!(
            "apple refused the license: error code {code}"
        )));
    }
    let encoded = answered
        .get("license")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            let status = answered.get("status").and_then(serde_json::Value::as_i64);
            Withheld(match status {
                Some(status) => format!("the license answer carries no license: status {status}"),
                None => "the license answer carries no license".to_owned(),
            })
        })?;
    STANDARD
        .decode(encoded)
        .context("the license is not base64")
}

/// Keeps the same headers on a resumed request. Byte offsets must refer to the file itself,
/// including on the first request, which carries no Range header.
async fn open_asset(http: &reqwest::Client, url: &str, user_token: &str) -> Result<Resuming> {
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(AGENT));
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    let mut token =
        HeaderValue::from_str(user_token).context("cannot send the apple user token")?;
    token.set_sensitive(true);
    headers.insert("x-apple-music-user-token", token);
    let address = Address::new(NAME, http.clone(), url.to_owned()).headers(headers);
    Resuming::open(address).await
}

/// Sends `request` and sends it once more when the connection could not be opened. The play
/// hosts sit behind edges that are sometimes unreachable from a given network, and a second
/// try often reaches one that answers. A request that got past the connect step is never sent
/// again.
async fn send_reconnecting(request: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
    let again = request.try_clone();
    match request.send().await {
        Err(error) if error.is_connect() => {
            let Some(again) = again else {
                return Err(error);
            };
            log::info!(
                "apple: cannot connect, trying once more: {}",
                error.without_url()
            );
            again.send().await
        }
        answered => answered,
    }
}

#[cfg(test)]
mod tests {
    use sound::stream::Source;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn a_dropped_asset_resumes_at_the_first_missing_byte() {
        rustls::crypto::ring::default_provider()
            .install_default()
            .ok();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/asset", listener.local_addr().unwrap());
        let server = async {
            for (status, body) in [
                ("200 OK\r\nContent-Length: 8", "abcd"),
                (
                    "206 Partial Content\r\nContent-Range: bytes 4-7/8\r\nContent-Length: 4",
                    "efgh",
                ),
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    assert_ne!(socket.read_buf(&mut request).await.unwrap(), 0);
                }
                let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
                assert!(request.contains("x-apple-music-user-token: test\r\n"));
                assert!(request.contains("accept-encoding: identity\r\n"));
                assert_eq!(request.contains("range: bytes=4-\r\n"), body == "efgh");
                let response = format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n{body}");
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        };
        let read = async {
            let mut source = open_asset(&reqwest::Client::new(), &url, "test")
                .await
                .unwrap();
            let mut bytes = Vec::new();
            while let Some(chunk) = Source::chunk(&mut source).await.unwrap() {
                bytes.extend_from_slice(&chunk);
            }
            assert_eq!(bytes, b"abcdefgh");
        };
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(server, read) })
            .await
            .unwrap();
    }

    /// What a `28:ctrp256` playlist actually looks like: one CENC key, named by its method and
    /// carrying the key id in a `data:` uri, with no `KEYFORMAT` at all.
    const PLAYLIST: &str = r#"#EXTM3U
#EXT-X-VERSION:6
#EXT-X-TARGETDURATION:6
#EXT-X-MAP:URI="audio.mp4"
#EXT-X-KEY:METHOD=ISO-23001-7,URI="data:;base64,AAAAABozqhkAHa+aTGXMNg=="
#EXTINF:6.00000,
#EXT-X-BYTERANGE:12345@0
audio.mp4
#EXT-X-ENDLIST
"#;

    /// And what a `cbcp` one looks like: FairPlay, which a Widevine CDM cannot answer.
    const FAIRPLAY: &str = r#"#EXTM3U
#EXT-X-MAP:URI="audio.mp4"
#EXT-X-KEY:METHOD=SAMPLE-AES,URI="skd://itunes.apple.com/P000000000/s1/e1",KEYFORMAT="com.apple.streamingkeydelivery",KEYFORMATVERSIONS="1"
#EXT-X-ENDLIST
"#;

    #[test]
    fn takes_the_cenc_key_and_the_file_it_maps_to() {
        let (file, key) =
            parse_playlist(PLAYLIST, "https://aod.itunes.apple.com/x/y/playlist.m3u8").unwrap();
        assert_eq!(file, "https://aod.itunes.apple.com/x/y/audio.mp4");
        assert_eq!(key, "data:;base64,AAAAABozqhkAHa+aTGXMNg==");
    }

    #[test]
    fn takes_a_key_the_widevine_keyformat_names() {
        let named = PLAYLIST.replace(
            "METHOD=ISO-23001-7,",
            r#"METHOD=SAMPLE-AES-CTR,KEYFORMAT="urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed","#,
        );
        let (_, key) = parse_playlist(&named, "https://x/y/playlist.m3u8").unwrap();
        assert_eq!(key, "data:;base64,AAAAABozqhkAHa+aTGXMNg==");
    }

    #[test]
    fn a_fairplay_playlist_is_refused() {
        assert_eq!(parse_playlist(FAIRPLAY, "https://x/y/playlist.m3u8"), None);
    }

    #[test]
    fn an_absolute_map_uri_is_left_alone() {
        assert_eq!(
            absolute("https://other/audio.mp4", "https://x/y/playlist.m3u8"),
            "https://other/audio.mp4"
        );
        assert_eq!(
            absolute("audio.mp4", "https://x/y/playlist.m3u8"),
            "https://x/y/audio.mp4"
        );
    }

    #[test]
    fn picks_the_ctrp256_asset() {
        let song = serde_json::json!({
            "assets": [
                { "flavor": "32:cbcp64", "URL": "https://x/cbcp.m3u8" },
                { "flavor": FLAVORS[0], "URL": "https://x/ctr.m3u8" },
            ]
        });
        assert_eq!(
            select(&song, Quality::High).unwrap(),
            Selected::Ctrp {
                flavor: FLAVORS[0],
                url: "https://x/ctr.m3u8".to_owned(),
            }
        );
    }

    #[test]
    fn a_song_with_no_ctr_asset_is_refused() {
        let song = serde_json::json!({
            "assets": [{ "flavor": "32:cbcp64", "URL": "https://x/cbcp.m3u8" }]
        });
        assert!(select(&song, Quality::High).is_err());
        assert!(select(&serde_json::json!({}), Quality::High).is_err());
    }

    #[test]
    fn reads_the_length_wherever_the_answer_carries_it() {
        let song =
            serde_json::json!({ "assets": [{ "metadata": { "durationInMillis": 12_000 } }] });
        assert_eq!(duration(&song), Some(Duration::from_secs(12)));
        assert_eq!(duration(&serde_json::json!({})), None);
    }
}
