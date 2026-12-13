//! Spotify CDN streams and vault-sealed offline downloads.

use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;

use crate::{auth::sign_in_error, collection, session::Session, wire};
use aes::cipher::StreamCipherSeek as _;
use aes::cipher::{KeyIvInit as _, StreamCipher as _};
use anyhow::{Context as _, Result};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use http::HeaderMap;
use rodio::Source as _;
use serde::{Deserialize, Serialize};
use spotifyapis::access_point::AudioKeyError;
use spotifyapis::proto::extended_metadata::Track as TrackMessage;
use spotifyapis::proto::extended_metadata::{ExtensionKind, MetadataPayload};
use tokio::sync::watch;

use engine::{self, Fetch, Loudness};
use music::Quality;
use music::vault::{Recording, Shelf};
use music::{Ask, Encoding, PlaybackFactory, TrackId};
use sound::decode::{Decoded, Media as Decodable};
use sound::ranged::{self, Address, Reach, Resuming, Span};
use sound::stream::{Body, Source, Stream};

const VORBIS_HEADER_LEN: u64 = 0xa7;
const VORBIS_GAIN_OFFSET: u64 = 144;
const MEDIA_COUNTER: [u8; 16] = [
    0x72, 0xe0, 0x67, 0xfb, 0xdd, 0xcb, 0xcf, 0x77, 0xeb, 0xe8, 0xbc, 0x64, 0x3f, 0x63, 0x0d, 0x93,
];

/// No Spotify file format: the clear MP3 the DJ's voice comes as, which has no Vorbis header.
const SPEECH: i32 = -1;
/// Maximum CDN range size.
const MAX_RANGE: u64 = 2 * 1024 * 1024;
const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;

/// Where Spotify serves the clear first part of an audio file by the file's id, which its own
/// client plays from while the key is on its way. It is the file's first bytes as they read once
/// decrypted, 128 KiB for most files.
const HEADS: &str = "https://heads-fa-tls13.spotifycdn.com/head/";
/// How long the head file may take before the track starts the usual way instead.
const HEAD_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a track that started from its head plays before its key is asked for. A track
/// skipped sooner never asks, which keeps rapid skipping off the access point's rate limit.
const KEY_DELAY: Duration = Duration::from_secs(1);
/// Where a free account gets the Premium plan Spotify streams to.
const PREMIUM: &str = "https://www.spotify.com/premium/";

type Cipher = ctr::Ctr128BE<aes::Aes128>;

/// Vault metadata for an encrypted Spotify download.
#[derive(Serialize, Deserialize)]
struct Facts {
    /// The track's `TRACK_V4` metadata, in base64.
    metadata: String,
    /// The file's format, as Spotify's protocol numbers it.
    format: i32,
    file_id: String,
    key: Option<[u8; 16]>,
}

/// Uses Sonora's audio engine for saved tracks when the account is offline.
pub(crate) fn offline() -> Arc<dyn PlaybackFactory> {
    engine::factory(|config| Audio {
        shelf: config.vault.as_ref().map(|vault| vault.shelf("spotify")),
        session: None,
    })
}

/// Supplies encrypted vault entries or a progressive CDN stream to the shared decoder.
pub(super) struct Audio {
    pub(super) shelf: Option<Shelf>,
    pub(super) session: Option<Session>,
}

/// The metadata needed by the shared player before it opens a decoder.
#[derive(Clone)]
pub(super) struct Loaded {
    duration: Option<Duration>,
    loudness: Option<Loudness>,
    encoding: Option<Encoding>,
    arriving: Option<Stream<Unlocked>>,
    /// Range reader for seeks beyond buffered data, absent for complete downloads.
    reach: Option<Arc<Reach<Unlocked>>>,
    format: i32,
    /// The key still on its way, for a track that started from its head file.
    deferred: Option<Arc<Deferred>>,
}

/// Decrypts CDN data using the keystream offset for the first byte received.
pub(super) struct Unlocked {
    /// What decrypts each chunk, or `None` for a stream whose [`Late`] source decrypts.
    cipher: Option<Cipher>,
    /// The key fetch of a stream that started from its head, which goes with the stream.
    _fetching: Option<Fetching>,
}

/// How far the key of a track that started from its head file has come.
#[derive(Clone)]
enum Grant {
    Waiting,
    Granted([u8; 16]),
    Refused(String),
    /// Nothing plays the track any more.
    GaveUp,
}

/// The key of a track that started from its head file, asked for once the track has played
/// for [`KEY_DELAY`].
pub(super) struct Deferred {
    grant: watch::Sender<Grant>,
}

/// The key fetch of a stream that started from its head. It drops with the last handle on the
/// stream and stops the fetch.
struct Fetching {
    deferred: Arc<Deferred>,
    task: tokio::task::AbortHandle,
}

/// The CDN download of a track that started from its head file. It holds the body back until the
/// key arrives, then decrypts it and drops the part the head already holds. A refused key breaks
/// the stream, so a playing track ends where its head does, and one still waiting to play is
/// spoiled and fetched again.
struct Late<S> {
    source: S,
    deferred: Arc<Deferred>,
    cipher: Option<Cipher>,
    /// The head the stream started from, compared against the file as it arrives.
    head: Bytes,
    /// How much of the file has arrived.
    at: usize,
}

/// Identifies the file when renewing its signed CDN URL.
struct Renewal {
    session: Session,
    file_id: String,
}

/// Opens the saved media with its stored key and presents only the audio to the decoder.
pub(super) struct Media {
    file: Box<dyn AudioReader>,
    total: Option<u64>,
    cipher: Option<Cipher>,
    header: u64,
    position: u64,
}

trait AudioReader: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> AudioReader for T {}

fn read_saved(shelf: Option<&Shelf>, id: &str) -> Result<(Facts, Media)> {
    let shelf = shelf.context("Spotify download vault is unavailable")?;
    let (facts, file) = shelf
        .open_pinned(id)
        .context("Spotify track is not downloaded")?;
    let facts: Facts =
        serde_json::from_slice(&facts).context("cannot read Spotify download metadata")?;
    let length = file.length();
    let media = Media::new(file, Some(length), facts.key, facts.format)?;
    Ok((facts, media))
}

#[async_trait]
impl Fetch for Audio {
    type Loaded = Loaded;

    fn name(&self) -> &'static str {
        "spotify"
    }

    fn shelf(&self) -> Option<&Shelf> {
        self.shelf.as_ref()
    }

    async fn load(&self, track: &TrackId, ask: Ask) -> Result<Loaded> {
        let id = track.require_provider()?;
        if let Some(session) = &self.session
            && let Some(media) = session.dj_speech(id)
        {
            return speech(session, media).await;
        }
        if let Some(shelf) = &self.shelf {
            shelf.settle().await;
            if self.session.is_none() || shelf.holds(id) {
                let shelf = shelf.clone();
                let id = id.to_owned();
                let saved = tokio::task::spawn_blocking(move || {
                    read_saved(Some(&shelf), &id)
                        .map(|(facts, mut media)| Loaded::from_facts(&facts, media.loudness()))
                })
                .await
                .context("cannot open Spotify download")?;
                if saved.is_ok() || self.session.is_none() {
                    return saved;
                }
            }
        }
        let session = self
            .session
            .as_ref()
            .context("Spotify playback requires sign-in")?;
        let variant = variant(ask.quality);
        if let Some(shelf) = &self.shelf
            && let Some(kept) = shelf.find(id, variant).await
            && let Ok(facts) = serde_json::from_slice::<Facts>(&kept.facts)
        {
            return Loaded::streaming(&facts, kept.source, Some(kept.length), None).await;
        }
        let mut media = resolve_media(session, id, ask.quality).await?;
        // a download keeps the whole file anyway, and its refusals have to fail the load
        let heads =
            session.heads_allowed() && self.shelf.as_ref().is_none_or(|shelf| !shelf.is_wanted(id));
        let (opened, head) = tokio::join!(open_file(session, &media.facts.file_id), async {
            match heads {
                true => head_file(&media.facts.file_id).await,
                false => None,
            }
        });
        let (response, address) = opened?;
        let total = response.total();
        if let Some(head) = head.filter(|head| {
            total.is_some_and(|total| {
                head.len() as u64 > VORBIS_HEADER_LEN && (head.len() as u64) < total
            })
        }) {
            return self.headed(session, id, variant, media, (response, address), head);
        }
        media.fetch_key(session).await?;
        soloist::granted();
        let facts = media.facts;
        let reach = facts.key.map(|key| {
            Reach::new("spotify", id, move |start| {
                (address.clone(), Unlocked::at(&key, start))
            })
        });
        let source = match &self.shelf {
            Some(shelf) => {
                let facts = serde_json::to_vec(&facts)?;
                shelf.keep(id, variant, move || Some(facts), response)
            }
            None => Recording::through(response),
        };
        Loaded::streaming(&facts, source, total, reach).await
    }

    async fn downloaded(&self, loaded: &Loaded) {
        if let Some(arriving) = &loaded.arriving {
            arriving.finished().await;
        }
    }

    fn progress(&self, loaded: &Loaded) -> Option<f32> {
        let arriving = loaded.arriving.as_ref()?;
        let total = arriving.total().filter(|total| *total > 0)?;
        Some((arriving.arrived() as f32 / total as f32).min(1.0))
    }

    fn length(&self, loaded: &Loaded) -> Option<Duration> {
        loaded.duration
    }

    fn loudness(&self, loaded: &Loaded) -> Option<Loudness> {
        loaded.loudness
    }

    fn encoding(&self, loaded: &Loaded) -> Option<Encoding> {
        loaded.encoding
    }

    fn reopen_to_seek(&self) -> bool {
        // An incomplete Ogg stream can scan forward from the start but cannot seek backward.
        true
    }

    fn abandon(&self, loaded: &Loaded) {
        if let Some(deferred) = &loaded.deferred {
            deferred.give_up();
        }
    }

    fn spoiled(&self, loaded: &Loaded) -> bool {
        loaded
            .deferred
            .as_ref()
            .is_some_and(|deferred| deferred.refused())
    }

    fn refused(&self, error: &anyhow::Error) -> bool {
        if error.downcast_ref::<AudioKeyError>() == Some(&AudioKeyError::Denied) {
            soloist::denied();
            return true;
        }
        false
    }

    fn open(&self, track: &TrackId, loaded: &Loaded, at: Duration) -> Option<Decoded> {
        let id = track.provider()?;
        let mut media = match &loaded.arriving {
            Some(stream) => {
                Media::new(stream.reader(), stream.total(), None, loaded.format).ok()?
            }
            None => read_saved(self.shelf.as_ref(), id).ok()?.1,
        };
        let len = media.length().filter(|_| {
            loaded.arriving.as_ref().is_none_or(|stream| {
                stream
                    .total()
                    .is_some_and(|total| stream.arrived() as u64 >= total)
            })
        });
        media.seek(SeekFrom::Start(0)).ok()?;
        let mut builder = rodio::Decoder::builder()
            .with_symphonia_decoder::<sound::aac::Aac>()
            .with_data(Decodable::new(BufReader::new(media)))
            .with_seekable(len.is_some())
            .with_gapless(true);
        if let Some(len) = len {
            builder = builder.with_byte_len(len);
        }
        let mut decoder = builder
            .build()
            .inspect_err(|error| log::warn!("spotify: cannot decode saved track {id}: {error}"))
            .ok()?;
        if !at.is_zero() {
            decoder.try_seek(at).ok()?;
        }
        Some(Decoded::new(decoder))
    }

    /// Opens a range near the seek target when the main stream is too far behind.
    fn open_near(
        &self,
        track: &TrackId,
        loaded: &Loaded,
        at: Duration,
    ) -> Option<(Decoded, Duration)> {
        let id = track.provider()?;
        // A range download needs the key from its first byte, so a track still waiting for it
        // seeks within the stream it has.
        let reach = loaded.reach.as_ref().filter(|_| {
            loaded
                .deferred
                .as_ref()
                .is_none_or(|deferred| deferred.key().is_some())
        });
        let entered = loaded
            .arriving
            .as_ref()
            .zip(reach)
            .zip(loaded.duration)
            .filter(|((stream, _), _)| ranged::ahead(stream, at))
            .and_then(|((stream, reach), length)| {
                let span = Span::measure(stream, length, |spool| {
                    ranged::ogg::head_after(spool, VORBIS_HEADER_LEN as usize)
                })?;
                reach.enter(stream, span, at, |reader| {
                    let mut media = Media::new(reader, None, None, loaded.format).ok()?;
                    media.seek(SeekFrom::Start(0)).ok()?;
                    ranged::forward("spotify", id, BufReader::new(media))
                })
            });
        match entered {
            Some(decoder) => Some((Decoded::new(decoder), at)),
            None => self.open(track, loaded, at).map(|source| (source, at)),
        }
    }
}

impl Audio {
    /// Starts track `id` from its head file and fetches the key behind it. The CDN download
    /// still runs from the first byte, so the vault keeps the whole encrypted file as before.
    fn headed(
        &self,
        session: &Session,
        id: &str,
        variant: &'static str,
        media: ResolvedMedia,
        (response, address): (Resuming, Address),
        head: Bytes,
    ) -> Result<Loaded> {
        let deferred = Arc::new(Deferred {
            grant: watch::Sender::new(Grant::Waiting),
        });
        let task = tokio::spawn(fetch_later(
            deferred.clone(),
            session.clone(),
            (media.track, media.file),
        ));
        let fetching = Fetching {
            deferred: deferred.clone(),
            task: task.abort_handle(),
        };
        let mut facts = media.facts;
        let total = response.total();
        let format = facts.format;
        let duration = Loaded::from_facts(&facts, None).duration;
        let source = match &self.shelf {
            Some(shelf) => {
                let granted = deferred.clone();
                let describe = move || {
                    facts.key = Some(granted.key()?);
                    serde_json::to_vec(&facts).ok()
                };
                shelf.keep(id, variant, describe, response)
            }
            None => Recording::through(response),
        };
        let late = Late {
            source,
            deferred: deferred.clone(),
            cipher: None,
            head: head.clone(),
            at: 0,
        };
        let stream = Stream::seeded(
            &head,
            late,
            total,
            Unlocked {
                cipher: None,
                _fetching: Some(fetching),
            },
        );
        let loudness = Media::new(stream.reader(), total, None, format)?.loudness();
        let granted = deferred.clone();
        let reach = Reach::new("spotify", id, move |start| {
            (
                address.clone(),
                Unlocked::at(&granted.key().unwrap_or_default(), start),
            )
        });
        log::debug!("spotify: starting {id} from its head file");
        Ok(Loaded {
            duration,
            loudness,
            encoding: Loaded::encoding(format),
            arriving: Some(stream),
            reach: Some(Arc::new(reach)),
            format,
            deferred: Some(deferred),
        })
    }
}

impl Loaded {
    /// Primes the stream and decrypts its bytes into the spool.
    async fn streaming(
        facts: &Facts,
        source: impl Source,
        total: Option<u64>,
        reach: Option<Reach<Unlocked>>,
    ) -> Result<Self> {
        let key = facts.key.context("Spotify gave no key for the track")?;
        let stream = Stream::pulling(source, total, Unlocked::at(&key, 0))
            .primed()
            .await?;
        let mut media = Media::new(stream.reader(), total, None, facts.format)?;
        let mut loaded = Self::from_facts(facts, media.loudness());
        loaded.arriving = Some(stream);
        loaded.reach = reach.map(Arc::new);
        Ok(loaded)
    }

    fn from_facts(facts: &Facts, loudness: Option<Loudness>) -> Self {
        let duration = STANDARD
            .decode(&facts.metadata)
            .ok()
            .and_then(|raw| {
                MetadataPayload::from_bytes(raw.into())
                    .decode::<TrackMessage>()
                    .ok()
            })
            .and_then(|track| track.duration_ms)
            .and_then(|ms| u64::try_from(ms).ok())
            .map(Duration::from_millis);
        Self {
            duration,
            loudness,
            encoding: Self::encoding(facts.format),
            arriving: None,
            reach: None,
            format: facts.format,
            deferred: None,
        }
    }

    fn encoding(format: i32) -> Option<Encoding> {
        match format {
            0 => Some(super::VORBIS_LOW.encoding),
            1 => Some(super::VORBIS_NORMAL.encoding),
            2 => Some(super::VORBIS_HIGH.encoding),
            _ => None,
        }
    }
}

impl Media {
    fn new(
        file: impl AudioReader + 'static,
        total: Option<u64>,
        key: Option<[u8; 16]>,
        format: i32,
    ) -> Result<Self> {
        let header = if matches!(format, 0..=2) {
            VORBIS_HEADER_LEN
        } else {
            0
        };
        anyhow::ensure!(
            total.is_none_or(|total| total > header),
            "Spotify track has no audio"
        );
        let cipher = key.map(|key| Cipher::new(&key.into(), &MEDIA_COUNTER.into()));
        Ok(Self {
            file: Box::new(file),
            total,
            cipher,
            header,
            position: 0,
        })
    }

    fn length(&self) -> Option<u64> {
        self.total.map(|length| length - self.header)
    }

    fn seek_raw(&mut self, position: u64) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(position))?;
        if let Some(cipher) = &mut self.cipher {
            cipher.seek(position);
        }
        Ok(())
    }

    fn read_raw(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buffer)?;
        if let Some(cipher) = &mut self.cipher {
            cipher.apply_keystream(&mut buffer[..count]);
        }
        Ok(count)
    }

    fn loudness(&mut self) -> Option<Loudness> {
        if self.header == 0 {
            return None;
        }
        self.seek_raw(VORBIS_GAIN_OFFSET).ok()?;
        let mut values = [0; 8];
        self.file.read_exact(&mut values).ok()?;
        if let Some(cipher) = &mut self.cipher {
            cipher.apply_keystream(&mut values);
        }
        let gain = f32::from_le_bytes(values[..4].try_into().ok()?);
        let peak = f32::from_le_bytes(values[4..].try_into().ok()?);
        gain.is_finite()
            .then(|| Loudness::replay_gain(gain, peak.is_finite().then_some(peak)))
    }
}

impl Read for Media {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.read_raw(buffer)?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for Media {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.position.checked_add_signed(by),
            SeekFrom::End(by) => self.length().and_then(|len| len.checked_add_signed(by)),
        };
        let invalid =
            || io::Error::new(io::ErrorKind::InvalidInput, "invalid Spotify download seek");
        let position = position.ok_or_else(invalid)?;
        self.seek_raw(position.checked_add(self.header).ok_or_else(invalid)?)?;
        self.position = position;
        Ok(position)
    }
}

/// The selected file and the identity needed to request its authorized audio key.
struct ResolvedMedia {
    track: [u8; 16],
    file: [u8; 20],
    facts: Facts,
}

impl ResolvedMedia {
    async fn fetch_key(&mut self, session: &Session) -> Result<()> {
        self.facts.key = Some(
            session
                .audio_keys()
                .get(self.track, self.file)
                .await
                .map_err(key_error)?,
        );
        Ok(())
    }
}

/// Maps a failed key request like a sign-in failure, and marks a free account so playback
/// stops at once rather than failing every later track the same way.
fn key_error(error: anyhow::Error) -> anyhow::Error {
    let free = error.downcast_ref::<AudioKeyError>() == Some(&AudioKeyError::Premium);
    let error = sign_in_error(error);
    match free {
        true => error.context(music::Unsubscribed { upgrade: PREMIUM }),
        false => error,
    }
}

/// Asks for the key of a track that started from its head once it has played for
/// [`KEY_DELAY`], unless nothing plays it any more, and hands the answer to the stream.
async fn fetch_later(
    deferred: Arc<Deferred>,
    session: Session,
    (track, file): ([u8; 16], [u8; 20]),
) {
    tokio::time::sleep(KEY_DELAY).await;
    if !matches!(*deferred.grant.borrow(), Grant::Waiting) {
        return;
    }
    let grant = match session.audio_keys().get(track, file).await {
        Ok(key) => {
            soloist::granted();
            Grant::Granted(key)
        }
        Err(error) => {
            log::warn!("spotify: cannot get the key of a track playing from its head: {error:#}");
            session.refuse_heads();
            Grant::Refused(format!("{error:#}"))
        }
    };
    deferred.settle(grant);
}

/// The head file of `file_id`, when Spotify serves one that looks like the start of an Ogg
/// file. Anything else answers `None`, and the track starts the usual way.
async fn head_file(file_id: &str) -> Option<Bytes> {
    let http = spotifyapis::media_client().ok()?;
    let fetched = async {
        http.get(format!("{HEADS}{file_id}"))
            .timeout(HEAD_TIMEOUT)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await
    };
    match fetched.await {
        Ok(head) if head.starts_with(b"OggS") => Some(head),
        Ok(_) => None,
        Err(error) => {
            log::debug!("spotify: cannot fetch a head file: {}", error.without_url());
            None
        }
    }
}

/// Resolves the track and its playable file for playback or saving.
async fn resolve_media(session: &Session, id: &str, quality: Quality) -> Result<ResolvedMedia> {
    let requested = format!("spotify:track:{id}");
    let (track, wire) = metadata(session, &[requested])
        .await?
        .into_iter()
        .next()
        .context("Spotify omitted the track for download")?;
    let (playable, wire, (format, file)) = match vorbis(&track, quality) {
        Some(file) => (track, wire, file),
        None => {
            let alternatives: Vec<_> = track
                .alternative
                .iter()
                .filter_map(|track| spotifyapis::id::base62(track.gid()))
                .map(|id| format!("spotify:track:{id}"))
                .collect();
            metadata(session, &alternatives)
                .await?
                .into_iter()
                .find_map(|(track, wire)| {
                    let file = vorbis(&track, quality)?;
                    Some((track, wire, file))
                })
                .context("Spotify has no playable download for this track")?
        }
    };
    let track = <[u8; 16]>::try_from(playable.gid()).context("invalid Spotify audio track ID")?;
    let mut file_id = String::with_capacity(file.len() * 2);
    wire::append_hex(&mut file_id, &file);
    Ok(ResolvedMedia {
        track,
        file,
        facts: Facts {
            metadata: STANDARD.encode(wire.as_bytes()),
            format,
            file_id,
            key: None,
        },
    })
}

/// Fetches the DJ's voice for a spoken link: a clear MP3 Spotify synthesises on request.
async fn speech(session: &Session, media: Bytes) -> Result<Loaded> {
    let url = session
        .api()
        .speech_url(media)
        .await
        .map_err(sign_in_error)
        .context("cannot get the Spotify DJ's voice")?;
    let http = spotifyapis::media_client()?;
    let response = Resuming::open(Address::new("spotify", http.clone(), url)).await?;
    let total = response.total();
    let unlocked = Unlocked {
        cipher: None,
        _fetching: None,
    };
    let stream = Stream::pulling(Recording::through(response), total, unlocked)
        .primed()
        .await?;
    Ok(Loaded {
        duration: None,
        loudness: None,
        encoding: None,
        arriving: Some(stream),
        reach: None,
        format: SPEECH,
        deferred: None,
    })
}

/// Opens the first working signed CDN URL and returns its address.
async fn open_file(session: &Session, file_id: &str) -> Result<(Resuming, Address)> {
    let http = spotifyapis::media_client()?;
    let renewal: Arc<dyn ranged::Renew> = Arc::new(Renewal {
        session: session.clone(),
        file_id: file_id.to_owned(),
    });
    for url in session
        .api()
        .audio_urls(file_id)
        .await
        .map_err(sign_in_error)?
    {
        let address = Address::new("spotify", http.clone(), url)
            .capped(MAX_RANGE)
            .renewed(renewal.clone());
        let Ok(file) = Resuming::open(address.clone()).await else {
            continue;
        };
        anyhow::ensure!(
            file.total().is_some_and(|total| total <= MAX_DOWNLOAD),
            "Spotify track is too large"
        );
        return Ok((file, address));
    }
    anyhow::bail!("cannot open Spotify audio on its CDN")
}

/// Batches track metadata for the requested track and, when needed, its market alternatives.
async fn metadata(
    session: &Session,
    uris: &[String],
) -> Result<Vec<(TrackMessage, MetadataPayload)>> {
    let kind = ExtensionKind::TrackV4;
    let requests: Vec<_> = uris
        .iter()
        .map(|uri| (uri.as_str(), std::slice::from_ref(&kind)))
        .collect();
    let mut known = collection::extended_batch(session, &requests).await?;
    Ok(uris
        .iter()
        .filter_map(|uri| {
            let raw = known.remove(&(kind, uri.clone()))?;
            Some((raw.decode().ok()?, raw))
        })
        .collect())
}

fn variant(quality: Quality) -> &'static str {
    match quality {
        Quality::Low => "vorbis-96",
        Quality::Normal => "vorbis-160",
        _ => "vorbis-320",
    }
}

/// Picks the requested Vorbis bitrate first, then looks for a supported fallback.
fn vorbis(track: &TrackMessage, quality: Quality) -> Option<(i32, [u8; 20])> {
    let choices = match quality {
        Quality::Normal => [1, 0, 2],
        Quality::Low => [0, 1, 2],
        _ => [2, 1, 0],
    };
    choices.into_iter().find_map(|format| {
        track
            .file
            .iter()
            .filter(|file| file.format == Some(format))
            .find_map(|file| Some((format, file.file_id().try_into().ok()?)))
    })
}

impl Unlocked {
    /// Creates a decryptor at the requested file offset.
    fn at(key: &[u8; 16], start: u64) -> Self {
        let mut cipher = Cipher::new(&(*key).into(), &MEDIA_COUNTER.into());
        cipher.seek(start);
        Self {
            cipher: Some(cipher),
            _fetching: None,
        }
    }
}

impl Body for Unlocked {
    fn feed(&mut self, chunk: &[u8], out: &mut Vec<u8>) {
        let at = out.len();
        out.extend_from_slice(chunk);
        if let Some(cipher) = &mut self.cipher {
            cipher.apply_keystream(&mut out[at..]);
        }
    }

    fn confidential(&self) -> bool {
        true
    }
}

impl Deferred {
    /// The key, once it has arrived.
    fn key(&self) -> Option<[u8; 16]> {
        match *self.grant.borrow() {
            Grant::Granted(key) => Some(key),
            _ => None,
        }
    }

    /// Whether Spotify refused the key, which leaves the track nothing past its head.
    fn refused(&self) -> bool {
        matches!(*self.grant.borrow(), Grant::Refused(_))
    }

    /// Records how the fetch ended, unless the track was given up on first.
    fn settle(&self, grant: Grant) {
        self.grant.send_if_modified(|held| {
            let waiting = matches!(held, Grant::Waiting);
            if waiting {
                *held = grant;
            }
            waiting
        });
    }

    /// Marks the key as unwanted, which ends a source still waiting for it.
    fn give_up(&self) {
        self.settle(Grant::GaveUp);
    }
}

impl Drop for Fetching {
    fn drop(&mut self) {
        self.task.abort();
        self.deferred.give_up();
    }
}

impl<S: Source> Source for Late<S> {
    async fn chunk(&mut self) -> Result<Option<Bytes>> {
        let cipher = match &mut self.cipher {
            Some(cipher) => cipher,
            None => {
                let mut grant = self.deferred.grant.subscribe();
                let settled = grant
                    .wait_for(|held| !matches!(held, Grant::Waiting))
                    .await
                    .map(|held| held.clone());
                match settled {
                    Ok(Grant::Granted(key)) => self
                        .cipher
                        .insert(Cipher::new(&key.into(), &MEDIA_COUNTER.into())),
                    Ok(Grant::Refused(problem)) => anyhow::bail!(problem),
                    // only a stream nothing reads any more gives up, so it ends quietly
                    _ => return Ok(None),
                }
            }
        };
        loop {
            let Some(chunk) = self.source.chunk().await? else {
                return Ok(None);
            };
            let mut plain = chunk.to_vec();
            cipher.apply_keystream(&mut plain);
            let start = self.at;
            self.at += plain.len();
            let covered = self.head.len().saturating_sub(start).min(plain.len());
            if covered > 0 && plain[..covered] != self.head[start..start + covered] {
                log::warn!("spotify: the head file differs from the track it starts");
            }
            if covered < plain.len() {
                return Ok(Some(Bytes::from(plain).slice(covered..)));
            }
        }
    }
}

#[async_trait]
impl ranged::Renew for Renewal {
    async fn url(&self) -> Result<(String, HeaderMap)> {
        let urls = self
            .session
            .api()
            .audio_urls(&self.file_id)
            .await
            .map_err(sign_in_error)?;
        let url = urls.into_iter().next().context("Spotify gave no CDN url")?;
        Ok((url, HeaderMap::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seek_ahead_decrypts_at_the_same_file_offset() {
        let key = [0x34; 16];
        let bytes = [0x56; 64];
        let mut whole = Vec::new();
        Unlocked::at(&key, 0).feed(&bytes, &mut whole);

        let mut ranged = Vec::new();
        Unlocked::at(&key, 19).feed(&bytes[19..], &mut ranged);
        assert_eq!(ranged, whole[19..]);
    }

    /// Only a refused key spoils a track that started from its head. One still on its way
    /// must not, or every preload would be fetched twice.
    #[test]
    fn only_a_refused_key_spoils_a_headed_track() {
        let audio = Audio {
            shelf: None,
            session: None,
        };
        let facts = Facts {
            metadata: String::new(),
            format: 2,
            file_id: String::new(),
            key: None,
        };
        let spoiled = |grant: Grant| {
            let deferred = Arc::new(Deferred {
                grant: watch::Sender::new(Grant::Waiting),
            });
            deferred.settle(grant);
            let loaded = Loaded {
                deferred: Some(deferred),
                ..Loaded::from_facts(&facts, None)
            };
            audio.spoiled(&loaded)
        };
        assert!(!spoiled(Grant::Waiting));
        assert!(!spoiled(Grant::Granted([0; 16])));
        assert!(!spoiled(Grant::GaveUp));
        assert!(spoiled(Grant::Refused("throttled".to_owned())));
    }
}
