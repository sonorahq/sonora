//! The media playlist a SoundCloud transcoding resolves to: its init segment, its segments and
//! how long each plays, and the Widevine key of a protected stream.
//!
//! An AAC stream is fMP4: an `EXT-X-MAP` init segment, then segments of about ten seconds, each
//! one `styp`, `sidx`, `moof` and `mdat`. An MP3 stream has no init segment, and its segments are
//! byte ranges of one MP3 file. Either way the segments joined in order are one file a decoder
//! reads as it is. A protected stream names two keys, a Widevine one whose `data:` uri is a whole
//! `pssh` box, and a PlayReady one, which is passed over.

use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use music::hls::attributes;
use reqwest::Url;

/// The `METHOD` of a key that encrypts nothing.
const NO_KEY: &str = "NONE";

/// The most bytes a playlist may hold. A four hour mix is about fifteen hundred segments, each
/// listed with a few hundred bytes of signed url, so this only bounds what a wrong answer can
/// cost.
pub(crate) const CEILING: usize = 4 * 1024 * 1024;

/// What one media playlist says.
pub(crate) struct Playlist {
    /// The init segment, which an fMP4 stream has and an MP3 one does not.
    pub init: Option<String>,
    pub segments: Vec<Segment>,
    /// The Widevine key of a protected stream.
    pub key: Option<Key>,
    /// Whether the playlist names a key other than Widevine's: the PlayReady one beside it on a
    /// protected stream, or the AES-128 one Go+ streams come under. A stream the transcoding
    /// called clear must not name one, or ciphertext would reach the decoder.
    pub sealed: bool,
}

/// One media segment and how long it plays.
pub(crate) struct Segment {
    pub url: String,
    pub length: Duration,
}

/// The Widevine key a protected stream is licensed with.
#[derive(Clone)]
pub(crate) struct Key {
    /// The whole `pssh` box, which the CDM takes as init data as it is.
    pub pssh: Vec<u8>,
    /// The key the samples are encrypted under, which the CDM is asked to decrypt with.
    pub id: Vec<u8>,
}

impl Playlist {
    /// How long the segments play together, padding included.
    pub fn length(&self) -> Duration {
        self.segments.iter().map(|segment| segment.length).sum()
    }

    /// When each segment starts in the music, by adding up the lengths before it.
    pub fn starts(&self) -> Vec<Duration> {
        self.segments
            .iter()
            .scan(Duration::ZERO, |at, segment| {
                let start = *at;
                *at += segment.length;
                Some(start)
            })
            .collect()
    }

    /// Every url to fetch, in stream order: the init segment when there is one, then the media
    /// segments.
    pub fn urls(&self) -> Vec<String> {
        self.init
            .iter()
            .cloned()
            .chain(self.segments.iter().map(|segment| segment.url.clone()))
            .collect()
    }
}

/// Reads the media playlist `text`, fetched from `base`. Only a finished playlist is taken,
/// since every SoundCloud track is one, and a segment without an `#EXTINF` is refused rather
/// than placed at a guessed time.
pub(crate) fn parse(text: &str, base: &str) -> Result<Playlist> {
    let base = Url::parse(base).context("the playlist url does not parse")?;
    if !text.trim_start().starts_with("#EXTM3U") {
        bail!("soundcloud answered with something other than a playlist");
    }
    let mut playlist = Playlist {
        init: None,
        segments: Vec::new(),
        key: None,
        sealed: false,
    };
    let mut length = None;
    let mut ended = false;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            read_key(rest, &mut playlist)?;
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            let uri = value(&attributes(rest), "URI").context("the init segment names no uri")?;
            playlist.init = Some(join(&base, &uri)?);
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            length = rest
                .split(',')
                .next()
                .and_then(|seconds| seconds.trim().parse::<f64>().ok())
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
        } else if line.starts_with("#EXT-X-BYTERANGE") {
            // Segments that are ranges of one file would each be fetched whole.
            bail!("the playlist cuts its segments by byte range");
        } else if line == "#EXT-X-ENDLIST" {
            ended = true;
        } else if !line.starts_with('#') {
            let length = length.take().context("a segment has no #EXTINF")?;
            playlist.segments.push(Segment {
                url: join(&base, line)?,
                length,
            });
        }
    }
    if !ended {
        bail!("the playlist is not a finished one");
    }
    if playlist.segments.is_empty() {
        bail!("the playlist lists no segments");
    }
    Ok(playlist)
}

/// Takes one `#EXT-X-KEY` into `playlist`: the Widevine key of a protected stream, nothing for
/// one that says it is clear, and for any other key the mark that the stream is sealed.
fn read_key(tag: &str, playlist: &mut Playlist) -> Result<()> {
    let attributes = attributes(tag);
    // The key lines name a key id and a key system, never a credential, and which ones a
    // stream carries is the first thing to look at when a track will not open.
    log::debug!(
        "soundcloud: playlist key {:?} {:?}",
        value(&attributes, "METHOD"),
        value(&attributes, "KEYFORMAT")
    );
    if value(&attributes, "METHOD").as_deref() == Some(NO_KEY) {
        return Ok(());
    }
    if value(&attributes, "KEYFORMAT").as_deref() != Some(widevine::KEY_FORMAT) {
        playlist.sealed = true;
        return Ok(());
    }
    let uri = value(&attributes, "URI").context("the widevine key names no uri")?;
    let (_, encoded) = uri
        .split_once(";base64,")
        .context("the widevine key is not a data uri")?;
    let pssh = STANDARD
        .decode(encoded.trim())
        .context("the widevine key is not base64")?;
    let id = key_id(&pssh)
        .or_else(|| value(&attributes, "KEYID").and_then(|id| hex(&id)))
        .context("the widevine key names no key id")?;
    if id.len() != 16 {
        log::warn!(
            "soundcloud: the key id is {} bytes rather than 16",
            id.len()
        );
    }
    playlist.key = Some(Key { pssh, id });
    Ok(())
}

/// The value of the attribute `name`, when the tag has it.
fn value(attributes: &[(String, String)], name: &str) -> Option<String> {
    attributes
        .iter()
        .find(|(found, _)| found == name)
        .map(|(_, value)| value.clone())
}

/// A playlist url made absolute against the playlist's own. SoundCloud's are absolute already,
/// and keep their signed query either way.
fn join(base: &Url, url: &str) -> Result<String> {
    Ok(base
        .join(url)
        .context("a playlist url does not parse")?
        .into())
}

/// The first key id a Widevine `pssh` box names: field 2 of the `WidevinePsshData` protobuf it
/// carries. `None` for a box that is not Widevine's or names no key.
fn key_id(pssh: &[u8]) -> Option<Vec<u8>> {
    if pssh.get(4..8)? != b"pssh".as_slice() || pssh.get(12..28)? != widevine::SYSTEM_ID.as_slice()
    {
        return None;
    }
    let version = *pssh.get(8)?;
    let mut at = 28;
    if version > 0 {
        // A version 1 box lists its key ids up front, sixteen bytes each.
        let count = u32::from_be_bytes(pssh.get(at..at + 4)?.try_into().ok()?) as usize;
        at += 4 + count.checked_mul(16)?;
    }
    let size = u32::from_be_bytes(pssh.get(at..at + 4)?.try_into().ok()?) as usize;
    let mut data = pssh.get(at + 4..(at + 4).checked_add(size)?)?;
    while !data.is_empty() {
        let tag = varint(&mut data)?;
        match tag & 7 {
            0 => {
                varint(&mut data)?;
            }
            2 => {
                let len = usize::try_from(varint(&mut data)?).ok()?;
                let field = data.get(..len)?;
                data = &data[len..];
                if tag >> 3 == 2 {
                    return Some(field.to_vec());
                }
            }
            _ => return None,
        }
    }
    None
}

/// Reads one protobuf varint off the front of `data`.
fn varint(data: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// The bytes of a `0x`-prefixed hex attribute such as `KEYID`.
fn hex(text: &str) -> Option<Vec<u8>> {
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))?;
    if digits.len() % 2 != 0 {
        return None;
    }
    (0..digits.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok())
        .collect()
}
