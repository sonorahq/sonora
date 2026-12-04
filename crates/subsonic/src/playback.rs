//! Playback for a Subsonic server: what [`engine`] needs that is Subsonic's own.
//!
//! Almost nothing, as it turns out. The server hands over an ordinary audio file, so the stream
//! takes the bytes as they come and rodio decodes them. The threads, the queue, the preload and
//! the gapless join are the engine's.
//!
//! A seek past what has arrived of an original FLAC, Ogg or MP3 file does not wait for the
//! download to get there. It starts a second download at the target through a
//! [`ranged::File`], as long as the server said how long the file is and that it answers ranges.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use engine::{self, Fetch, Loudness};
use music::vault::{Recording, Shelf};
use music::{Ask, Codec, Encoding, PlaybackFactory, TrackId, Transcode};
use serde::{Deserialize, Serialize};
use sound::aac::Aac;
use sound::decode::{Decoded, Media};
use sound::mp4::{Input, Prepared, Remote};
use sound::ranged;
use sound::stream::{Plain, Stream};

use crate::client::{Details, Kept, SubsonicClient};

/// The bit rate in kilobits a second at or above which an MP4 file is Apple Lossless rather
/// than AAC, which tops out well below it.
const LOSSLESS_KBPS: u32 = 500;

/// A track downloading, and what the server says about its length and loudness.
#[derive(Clone)]
pub struct Loaded {
    stream: Stream,
    details: Details,
    prepared: Prepared,
    /// What a seek past the download fetches the file through. Only an original file the server
    /// sends with a length and answers ranges for has one, and a kept track is whole without it.
    file: Option<Arc<ranged::File>>,
    /// The MIME type the server sent the stream as, which tells a converted stream from the file.
    sent: Option<String>,
    /// The conversion Sonora asked for.
    transcode: Transcode,
}

/// Starts the playback engine for a session, signed in or offline.
pub fn factory(client: SubsonicClient) -> Arc<dyn PlaybackFactory> {
    engine::factory(move |config| Subsonic {
        client: client.clone(),
        media: ranged::media("subsonic", || client.http.clone()),
        shelf: config
            .vault
            .as_ref()
            .map(|vault| vault.shelf("subsonic").within(client.identity()).plain()),
    })
}

struct Subsonic {
    client: SubsonicClient,
    /// What a track Sonora asks for unconverted and a seek's download are fetched with, which
    /// gives up on a stalled request sooner than the api client. That includes a track the
    /// server converts on its own. A conversion Sonora asks for keeps the api client.
    media: reqwest::Client,
    /// Where played tracks are kept, so playing one again needs nothing from the server.
    shelf: Option<Shelf>,
}

/// What the server said about a track, kept beside it in the vault.
#[derive(Serialize, Deserialize)]
struct Facts {
    duration_ms: Option<u64>,
    lufs: Option<f32>,
    peak: Option<f32>,
    #[serde(default)]
    file: Kept,
    #[serde(default)]
    sent: Option<String>,
}

impl Facts {
    fn of(details: Details, sent: Option<String>) -> Self {
        Self {
            duration_ms: details.duration.map(|duration| duration.as_millis() as u64),
            lufs: details.loudness.map(|loudness| loudness.lufs),
            peak: details.loudness.and_then(|loudness| loudness.peak),
            file: details.file,
            sent,
        }
    }
}

/// A codec as far as telling a converted stream from the file goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Flac,
    Alac,
    Pcm,
    Aac,
    Vorbis,
    Mp3,
    Opus,
}

impl Subsonic {
    /// What tells two kept copies of one track id apart: the server it came from and the
    /// conversion it was asked for.
    fn variant(&self, transcode: Transcode) -> String {
        format!("{}|{transcode:?}", self.client.identity())
    }

    /// The track from the vault, when it was kept from this server in this format.
    async fn recall(&self, id: &str, transcode: Transcode) -> Option<Loaded> {
        let kept = self
            .shelf
            .as_ref()?
            .find(id, &self.variant(transcode))
            .await?;
        let facts = serde_json::from_slice::<Option<Facts>>(&kept.facts)
            .inspect_err(|error| {
                log::warn!("playback: the kept facts of {id} do not read: {error}")
            })
            .ok()?;
        let mut stream = Stream::pulling(kept.source, Some(kept.length), Plain)
            .primed()
            .await
            .inspect_err(|error| log::warn!("playback: the kept copy of {id} broke: {error:#}"))
            .ok()?;
        let prepared = Prepared::load(&mut stream, None).await.ok()?;
        log::debug!("playback: {id} started from the vault");
        let (details, sent) = facts.map_or_else(Default::default, |facts| {
            let details = Details {
                duration: facts.duration_ms.map(Duration::from_millis),
                loudness: facts.lufs.map(|lufs| Loudness {
                    lufs,
                    peak: facts.peak,
                }),
                label: None,
                file: facts.file,
            };
            (details, facts.sent)
        });
        Some(Loaded {
            stream,
            details,
            prepared,
            file: None,
            sent,
            transcode,
        })
    }
}

#[async_trait]
impl Fetch for Subsonic {
    type Loaded = Loaded;

    fn name(&self) -> &'static str {
        "subsonic"
    }

    fn shelf(&self) -> Option<&Shelf> {
        self.shelf.as_ref()
    }

    /// Opens the stream and asks for the length and loudness at the same time, so neither round
    /// trip waits on the other. The preroll usually covers the lookup entirely. A kept track
    /// asks the server nothing.
    async fn load(&self, track: &TrackId, ask: Ask) -> Result<Loaded> {
        let id = track.require_provider()?;
        if let Some(loaded) = self.recall(id, ask.transcode).await {
            return Ok(loaded);
        }
        let told = Arc::new(OnceLock::new());
        let (stream, details) = tokio::join!(
            async {
                let original = ask.transcode == Transcode::default();
                let http = match original {
                    true => &self.media,
                    false => &self.client.http,
                };
                let response = self.client.open_stream(http, id, ask.transcode).await?;
                let sent = response
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                let total = response.content_length();
                let remote = Remote::new(&response);
                let seekable = original && ranged::ranges(&response);
                let body = match &self.shelf {
                    Some(shelf) => {
                        let told = told.clone();
                        let sent = sent.clone();
                        let facts = move || {
                            let facts = told
                                .get()
                                .cloned()
                                .map(|details| Facts::of(details, sent.clone()));
                            serde_json::to_vec(&facts).ok()
                        };
                        shelf.keep(id, &self.variant(ask.transcode), facts, response)
                    }
                    None => Recording::through(response),
                };
                let mut stream = Stream::pulling(body, total, Plain).primed().await?;
                let prepared = Prepared::load(
                    &mut stream,
                    remote.as_ref().map(|remote| (&self.client.http, remote)),
                )
                .await?;
                let file = remote
                    .filter(|_| seekable)
                    .and_then(|remote| remote.file("subsonic", id, self.media.clone(), &stream));
                anyhow::Ok((stream, prepared, file, sent))
            },
            async {
                let details = self.client.details(id).await;
                told.set(details.clone()).ok();
                details
            },
        );
        let (stream, prepared, file, sent) = stream?;
        Ok(Loaded {
            stream,
            details,
            prepared,
            file,
            sent,
            transcode: ask.transcode,
        })
    }

    async fn label(&self, track: &TrackId) -> Option<String> {
        let id = track.provider()?;
        self.client.details(id).await.label
    }

    fn length(&self, loaded: &Loaded) -> Option<Duration> {
        loaded.details.duration
    }

    fn loudness(&self, loaded: &Loaded) -> Option<Loudness> {
        loaded.details.loudness
    }

    fn encoding(&self, loaded: &Loaded) -> Option<Encoding> {
        encodings(
            &loaded.details.file,
            loaded.sent.as_deref(),
            loaded.transcode,
        )
        .0
    }

    fn converted_from(&self, loaded: &Loaded) -> Option<Encoding> {
        encodings(
            &loaded.details.file,
            loaded.sent.as_deref(),
            loaded.transcode,
        )
        .1
    }

    async fn downloaded(&self, loaded: &Loaded) {
        loaded.stream.finished().await;
    }

    fn progress(&self, loaded: &Loaded) -> Option<f32> {
        let total = loaded.stream.total().filter(|total| *total > 0)?;
        Some(loaded.stream.arrived() as f32 / total as f32)
    }

    /// Opens a track whose metadata was prepared on the cancellable load task.
    fn open(&self, track: &TrackId, loaded: &Loaded, at: Duration) -> Option<Decoded> {
        let id = track.provider()?;
        let total = loaded.stream.total();
        let mut builder = rodio::Decoder::builder()
            .with_symphonia_decoder::<Aac>()
            .with_data(Media::new(loaded.prepared.reader(&loaded.stream)));
        if let Some(total) = total {
            builder = builder.with_byte_len(total);
        }
        let mut decoder = match builder
            .with_seekable(loaded.prepared.seekable(total, &loaded.stream))
            .build()
        {
            Ok(decoder) => decoder,
            Err(error) => {
                log::warn!("playback: cannot decode the subsonic track {id}: {error}");
                return None;
            }
        };
        if !at.is_zero()
            && let Err(error) = rodio::Source::try_seek(&mut decoder, at)
        {
            log::warn!(
                "playback: cannot start the subsonic track {id} at {}s: {error}",
                at.as_secs()
            );
        }
        Some(Decoded::new(decoder))
    }

    /// Opens the track at `at`, from a download started near `at` when the main one is far from
    /// it and the file allows that. Otherwise the decoder waits for the main download to get
    /// there, as [`open`](Fetch::open) does.
    fn open_near(
        &self,
        track: &TrackId,
        loaded: &Loaded,
        at: Duration,
    ) -> Option<(Decoded, Duration)> {
        let id = track.provider()?;
        let file = loaded.file.as_ref().zip(loaded.details.duration);
        let entered = file.and_then(|(file, length)| {
            file.enter(&loaded.stream, length, at, |reader| {
                ranged::forward("subsonic", id, Input::spliced(reader))
            })
        });
        entered
            .map(|(decoder, start)| (Decoded::new(decoder), start))
            .or_else(|| self.open(track, loaded, at).map(|source| (source, at)))
    }

    /// A decoder opened before a converted track finished arriving can only read forward, so
    /// every seek starts a fresh one that knows the length if the download has ended by then.
    fn reopen_to_seek(&self) -> bool {
        true
    }
}

/// What the stream Sonora decodes is encoded as, and what the file the server keeps is encoded
/// as when the server converted it on the way. Without the file's own details only the stream's
/// codec is known, and nothing is said of a conversion. A stream of another codec than the file, or of
/// the same lossy codec at a lower bit rate than the file's, is a converted one. `sent` is the
/// MIME type the stream came as, which an Ogg or MP4 container leaves ambiguous, so the codec
/// asked for or the file's own settles it.
fn encodings(
    file: &Kept,
    sent: Option<&str>,
    transcode: Transcode,
) -> (Option<Encoding>, Option<Encoding>) {
    let kept = file_kind(file);
    let asked = transcode.codec.map(|codec| match codec {
        Codec::Mp3 => Kind::Mp3,
        Codec::Opus => Kind::Opus,
        Codec::Aac => Kind::Aac,
    });
    let streamed = sent
        .map(mime_kinds)
        .and_then(|kinds| {
            [asked, kept]
                .into_iter()
                .flatten()
                .find(|kind| kinds.contains(kind))
                .or_else(|| kinds.first().copied())
        })
        .or(asked);
    let original = kept.map(|kind| encoding(kind, file.kbps, file));
    let converted = match (kept, streamed) {
        (Some(kept), Some(streamed)) if kept != streamed => Some(streamed),
        (Some(kept), Some(_)) => transcode
            .bitrate
            .zip(file.kbps)
            .filter(|(asked, own)| !lossless(kept) && asked < own)
            .map(|_| kept),
        _ => None,
    };
    match (converted, kept) {
        (Some(streamed), _) => {
            let delivered = encoding(streamed, transcode.bitrate, &Kept::default());
            (Some(delivered), original)
        }
        // the file is unknown, so whether the stream is a conversion of it is too
        (None, None) => (
            streamed.map(|kind| encoding(kind, transcode.bitrate, &Kept::default())),
            None,
        ),
        (None, Some(_)) => (original, None),
    }
}

/// The codec of a file, by its extension and then by its MIME type. An `.ogg` file whose MIME
/// type names Opus is Opus. An MP4 file holds Apple
/// Lossless or AAC, and servers report a bit depth for both, so its bit rate tells them apart:
/// AAC never comes near [`LOSSLESS_KBPS`]. An MP4 file of unknown bit rate stays unknown.
fn file_kind(file: &Kept) -> Option<Kind> {
    let mp4 = || match file.kbps? >= LOSSLESS_KBPS {
        true => Some(Kind::Alac),
        false => Some(Kind::Aac),
    };
    if let Some(suffix) = file.suffix.as_deref() {
        return match suffix.to_ascii_lowercase().as_str() {
            "flac" => Some(Kind::Flac),
            "alac" => Some(Kind::Alac),
            "m4a" | "m4b" | "mp4" => mp4(),
            "aac" => Some(Kind::Aac),
            "wav" | "wave" | "aif" | "aiff" | "aifc" => Some(Kind::Pcm),
            "mp3" => Some(Kind::Mp3),
            // an Ogg file is Vorbis unless its MIME type names Opus
            "ogg" | "oga" => match file.content_type.as_deref().map(mime_kinds) {
                Some([Kind::Opus]) => Some(Kind::Opus),
                _ => Some(Kind::Vorbis),
            },
            "opus" => Some(Kind::Opus),
            _ => None,
        };
    }
    match mime_kinds(file.content_type.as_deref()?) {
        [Kind::Aac, Kind::Alac] => mp4(),
        kinds => kinds.first().copied(),
    }
}

/// The codecs a MIME type may carry, the likelier first. A container type such as Ogg or MP4
/// names more than one, unless its `codecs` parameter says which. A server that converts into
/// Ogg sends Opus unless told otherwise, as Navidrome does, so Opus comes first there.
fn mime_kinds(mime: &str) -> &'static [Kind] {
    let mime = mime.to_ascii_lowercase();
    let mut parts = mime.split(';').map(str::trim);
    let base = parts.next().unwrap_or_default();
    let opus = parts.any(|part| part.contains("opus"));
    match base {
        "audio/flac" | "audio/x-flac" => &[Kind::Flac],
        "audio/mpeg" | "audio/mp3" | "audio/mpeg3" | "audio/x-mpeg" => &[Kind::Mp3],
        "audio/opus" => &[Kind::Opus],
        "audio/ogg" | "application/ogg" | "audio/x-ogg" if opus => &[Kind::Opus],
        "audio/ogg" | "application/ogg" | "audio/x-ogg" => &[Kind::Opus, Kind::Vorbis],
        "audio/aac" | "audio/aacp" | "audio/x-aac" => &[Kind::Aac],
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => &[Kind::Aac, Kind::Alac],
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/aiff" | "audio/x-aiff" => &[Kind::Pcm],
        _ => &[],
    }
}

fn lossless(kind: Kind) -> bool {
    matches!(kind, Kind::Flac | Kind::Alac | Kind::Pcm)
}

/// A codec with what is known of its figures. A lossless one with no known bit depth, or a FLAC
/// with no known sample rate, cannot be spelled and reads as [`Encoding::Other`]. A lossy one
/// with no known bit rate carries zero.
fn encoding(kind: Kind, kbps: Option<u32>, file: &Kept) -> Encoding {
    let kbps = kbps.unwrap_or(0);
    match (kind, file.depth, file.rate) {
        (Kind::Flac, Some(depth), Some(rate)) => Encoding::Flac { depth, rate },
        (Kind::Alac, Some(depth), _) => Encoding::Alac { depth },
        (Kind::Pcm, Some(depth), _) => Encoding::Pcm { depth },
        (Kind::Flac | Kind::Alac | Kind::Pcm, ..) => Encoding::Other,
        (Kind::Aac, ..) => Encoding::Aac { kbps },
        (Kind::Vorbis, ..) => Encoding::Vorbis { kbps },
        (Kind::Mp3, ..) => Encoding::Mp3 { kbps },
        (Kind::Opus, ..) => Encoding::Opus { kbps },
    }
}
