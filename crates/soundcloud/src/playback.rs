//! Playing SoundCloud tracks through the shared engine.
//!
//! A track is an HLS media playlist whose segments [`Parts`] fetches one after another into one
//! stream. An upload is clear AAC in fMP4, or MP3, and decodes as it arrives. A label release is
//! CENC under Widevine: the same segments go through [`Media`], which decrypts each sample
//! through the CDM as the decoder reaches it, the way Apple Music's tracks do.
//!
//! A seek splices the init segment onto the segment that covers the position. On a clear track
//! a seek past the download starts a second download at the target, since SoundCloud is where
//! mixes of several hours live and waiting for the download to reach the position would take as
//! long as fetching all of it. A protected track waits for its one download instead: a label
//! release is a song, a few megabytes that arrive in seconds, and its keys belong to that
//! download.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use engine::Fetch;
use music::cenc::Media;
use music::{
    Ask, Encoding, Offer, PlaybackFactory, Quality, SignInFailure, SignInProblem, TrackId,
};
use sound::decode::Decoded;
use sound::ranged;
use sound::stream::{Reader, Stream};
use sound::trim;

use crate::client::SoundCloudClient;
use crate::license;
use crate::segments::{Long, Parts, Renewal, Timeline, landing, lock};
use crate::transcoding::{self, Located, Protection, Transcoding};

/// What the engine's threads and the track's log lines are named.
const NAME: &str = "soundcloud";

/// How long a resolved track may take to license and arrive as far as the preroll before its
/// load fails.
const PRIMING: Duration = Duration::from_secs(30);

/// How far the catalog length may be from what the playlist adds up to and still be trusted to
/// cut the encoder's padding off the tail. The two agree to a few milliseconds on every track
/// looked at; a larger gap means one of them is wrong, and then nothing is cut.
const AGREEMENT: Duration = Duration::from_secs(1);

/// What SoundCloud serves: AAC at 256 kbps to Go+ subscribers and 160 kbps to everyone else,
/// and 96 kbps, which every track comes in and some uploads come in only.
pub(crate) const QUALITIES: &[Offer] = &[
    Offer {
        quality: Quality::High,
        encoding: Encoding::Aac { kbps: 256 },
        up_to: true,
    },
    Offer {
        quality: Quality::Normal,
        encoding: Encoding::Aac { kbps: 160 },
        up_to: false,
    },
    Offer {
        quality: Quality::Low,
        encoding: Encoding::Aac { kbps: 96 },
        up_to: false,
    },
];

/// Starts the playback engine for a signed-in session.
pub(crate) fn factory(client: SoundCloudClient) -> Arc<dyn PlaybackFactory> {
    let media = ranged::media(NAME, || client.http().clone());
    engine::factory(move |_config| SoundCloud {
        client: client.clone(),
        media: media.clone(),
    })
}

/// What the shared engine is given: how to fetch a SoundCloud track and open a decoder over it.
struct SoundCloud {
    client: SoundCloudClient,
    /// The http client segments and playlists come through, which gives up on a stalled request
    /// sooner than the api client does.
    media: reqwest::Client,
}

/// A track arriving, with how long the catalog says it is and how it is encoded.
#[derive(Clone)]
struct Loaded {
    arriving: Arriving,
    /// Where the segments of the main download start, in the music and in the stream.
    timeline: Arc<Mutex<Timeline>>,
    duration: Option<Duration>,
    /// How much of a decode from the top is music, when the catalog length can be trusted to
    /// say so.
    take: Option<Duration>,
    encoding: Encoding,
}

/// The download a track decodes from.
#[derive(Clone)]
enum Arriving {
    /// An upload, read as it comes, and what a seek past it needs.
    Clear {
        stream: Stream<Long>,
        reach: Arc<Reach>,
    },
    /// A label release, decrypting as it is read.
    Protected(Media),
}

/// What a seek past a clear download needs to start another download at its target, and the
/// last one it started.
struct Reach {
    /// The runtime the downloads run on, which the audio thread enters to start one.
    runtime: tokio::runtime::Handle,
    /// The init segment's url when there is one, then every media segment's.
    urls: Vec<String>,
    head: bool,
    id: String,
    /// The encode the main download plays, which a seek's download fetches and renews too.
    transcoding: Transcoding,
    /// The download the last seek past the main one started. It is only replaced once a
    /// decoder over the next one has opened, so the decoder still playing never loses it.
    ahead: Mutex<Option<Ahead>>,
}

/// A download a seek started at its target, running to the end of the track beside the main
/// one: the init segment, then the media segments from `first` on, placed by their own timeline.
#[derive(Clone)]
struct Ahead {
    stream: Stream<Long>,
    first: usize,
    timeline: Arc<Mutex<Timeline>>,
}

impl SoundCloud {
    /// What a download of `transcoding` of track `id` needs to resolve it again.
    fn renewal(&self, id: &str, transcoding: &Transcoding) -> Renewal {
        Renewal::new(
            self.client.clone(),
            self.media.clone(),
            id,
            transcoding.clone(),
        )
    }

    /// Starts the download a located track describes, licenses it when it is protected, and
    /// waits for the preroll.
    ///
    /// A protected track's segments start arriving while the license is fetched: the bytes do
    /// not depend on it, and the CDM is only needed to read what has already arrived.
    async fn arrive(&self, id: &str, located: Located) -> Result<Loaded> {
        let Located {
            transcoding,
            playlist,
            token,
            duration,
        } = located;
        let head = playlist.init.is_some();
        let urls = playlist.urls();
        let take = duration.filter(|duration| duration.abs_diff(playlist.length()) <= AGREEMENT);
        let timeline = Arc::new(Mutex::new(Timeline::new(playlist.starts(), head)));
        let parts = Parts::new(
            self.media.clone(),
            urls.clone(),
            head,
            0,
            Arc::downgrade(&timeline),
            self.renewal(id, &transcoding),
        );
        let arriving = match transcoding.protection {
            Protection::Widevine => {
                let key = playlist
                    .key
                    .context("the protected stream names no widevine key")?;
                let token = token.context("the protected stream came without a license token")?;
                let mut media = Media::pulling(NAME, parts, None);
                let cdm = license::license(self.client.http(), &key.pssh, &token).await?;
                media.license(cdm, key.id)?;
                media.decrypt_ahead();
                media.prime().await?;
                Arriving::Protected(media)
            }
            Protection::Clear => Arriving::Clear {
                stream: Stream::pulling(parts, None, Long).primed().await?,
                reach: Arc::new(Reach {
                    runtime: tokio::runtime::Handle::current(),
                    urls,
                    head,
                    id: id.to_owned(),
                    transcoding: transcoding.clone(),
                    ahead: Mutex::new(None),
                }),
            },
        };
        Ok(Loaded {
            arriving,
            timeline,
            duration,
            take,
            encoding: transcoding.encoding(),
        })
    }

    /// Opens a clear track on the segment covering `at`, out of the main download when it has
    /// that segment or is about to, and out of a download started there when it is not.
    fn open_clear(
        &self,
        id: &str,
        loaded: &Loaded,
        stream: &Stream<Long>,
        reach: &Reach,
        at: Duration,
    ) -> Option<(Decoded, Duration)> {
        if at.is_zero() {
            let decoder = ranged::forward(NAME, id, stream.reader())?;
            let header = header(stream, &loaded.timeline);
            let (skip, take) = trimming(header.as_deref(), loaded.take);
            return Some((Decoded::trimmed(decoder, skip, take), Duration::ZERO));
        }
        let (reader, into, started) = match landing(stream, &loaded.timeline, at) {
            Some(entry) => (stream.spliced(entry.head, entry.graft), entry.into, None),
            None => self.leap(id, loaded, reach, at)?,
        };
        let decoder = ranged::forward(NAME, id, reader)?;
        if let Some(ahead) = started {
            *lock(&reach.ahead) = Some(ahead);
        }
        Some((Decoded::trimmed(decoder, into, None), at))
    }

    /// A reader on the segment covering `at` out of a download started for a seek: the last
    /// one when it has that segment or is about to, and otherwise a new one from that segment
    /// on, which comes back to be kept once a decoder over it opens.
    fn leap(
        &self,
        id: &str,
        loaded: &Loaded,
        reach: &Reach,
        at: Duration,
    ) -> Option<(Reader<Long>, Duration, Option<Ahead>)> {
        let (index, starts) = {
            let main = lock(&loaded.timeline);
            let index = main.index(at)?;
            (index, main.starts[index..].to_vec())
        };
        let held = lock(&reach.ahead).clone();
        if let Some(Ahead {
            stream,
            first,
            timeline,
        }) = &held
            && *first <= index
            && let Some(entry) = landing(stream, timeline, at)
        {
            return Some((stream.spliced(entry.head, entry.graft), entry.into, None));
        }
        let skip = usize::from(reach.head);
        let urls = reach.urls[..skip]
            .iter()
            .chain(reach.urls.get(index + skip..)?)
            .cloned()
            .collect();
        let timeline = Arc::new(Mutex::new(Timeline::new(starts, reach.head)));
        let parts = Parts::new(
            self.media.clone(),
            urls,
            reach.head,
            index,
            Arc::downgrade(&timeline),
            self.renewal(&reach.id, &reach.transcoding),
        );
        let stream = {
            let _entered = reach.runtime.enter();
            Stream::pulling(parts, None, Long)
        };
        log::info!(
            "{NAME}: fetching {id} from segment {index} to reach {}s",
            at.as_secs()
        );
        let Some(entry) = stream.awaiting(|_, _, _| lock(&timeline).entry(at)) else {
            log::warn!(
                "playback: the soundcloud track {id} did not arrive at {}s: {}",
                at.as_secs(),
                stream.failed().as_deref().unwrap_or("it took too long")
            );
            return None;
        };
        let reader = stream.spliced(entry.head, entry.graft);
        let ahead = Ahead {
            stream,
            first: index,
            timeline,
        };
        Some((reader, entry.into, Some(ahead)))
    }
}

#[async_trait]
impl Fetch for SoundCloud {
    type Loaded = Loaded;

    fn name(&self) -> &'static str {
        NAME
    }

    /// Nothing is kept, and a protected track is licensed afresh on every play.
    fn plays_offline(&self) -> bool {
        false
    }

    /// Picks the transcoding that best fits the level asked for, resolves it and starts the
    /// download, waiting only for the preroll, and for that no longer than `PRIMING`.
    async fn load(&self, track: &TrackId, ask: Ask) -> Result<Loaded> {
        let id = numeric(track.require_provider()?);
        let located = transcoding::locate(&self.client, &self.media, id, ask.quality).await?;
        log::info!(
            "{NAME}: {id} streams as {} {:?}, {} segments",
            located.transcoding.preset,
            located.transcoding.protection,
            located.playlist.segments.len()
        );
        tokio::time::timeout(PRIMING, self.arrive(id, located))
            .await
            .context("the soundcloud track did not start arriving in time")?
    }

    fn length(&self, loaded: &Loaded) -> Option<Duration> {
        loaded.duration
    }

    fn encoding(&self, loaded: &Loaded) -> Option<Encoding> {
        Some(loaded.encoding)
    }

    /// A track that failed because SoundCloud refused the session is the listener having to
    /// sign in again, not the track being unplayable.
    fn gated(&self, error: &anyhow::Error) -> bool {
        error.chain().any(|cause| {
            cause
                .downcast_ref::<SignInFailure>()
                .is_some_and(|failure| failure.0 == SignInProblem::Credentials)
        })
    }

    /// Resolves once the last segment is in, so the next track waits rather than taking
    /// bandwidth from this one.
    async fn downloaded(&self, loaded: &Loaded) {
        match &loaded.arriving {
            Arriving::Clear { stream, .. } => stream.finished().await,
            Arriving::Protected(media) => media.finished().await,
        }
    }

    /// The playlist gives no sizes, so a track reports segments against their count.
    fn progress(&self, loaded: &Loaded) -> Option<f32> {
        Some(lock(&loaded.timeline).progress())
    }

    /// A segmented stream has no index for symphonia to jump around in, so a seek opens a
    /// second decoder at the target.
    fn reopen_to_seek(&self) -> bool {
        true
    }

    fn open(&self, track: &TrackId, loaded: &Loaded, at: Duration) -> Option<Decoded> {
        self.open_near(track, loaded, at).map(|(source, _)| source)
    }

    /// Builds a decoder placed at `at`, opened without the track's length, which would have
    /// symphonia read every fragment to build a sample table. A position splices the init
    /// segment onto the segment that covers it and trims what comes before the position off the
    /// front. `None` when the position cannot be reached, which leaves a seek where it was
    /// rather than starting the track again.
    fn open_near(
        &self,
        track: &TrackId,
        loaded: &Loaded,
        at: Duration,
    ) -> Option<(Decoded, Duration)> {
        let id = numeric(track.provider()?);
        let (source, start) = match &loaded.arriving {
            Arriving::Clear { stream, reach } => self.open_clear(id, loaded, stream, reach, at),
            Arriving::Protected(media) => open_protected(id, loaded, media, at),
        }?;
        log::debug!(
            "playback: {id} decodes at {} Hz, {} channels",
            source.sample_rate(),
            source.channels()
        );
        Some((source, start))
    }
}

/// Opens a protected track at `at`. Only the header is read here; the rest decrypts as it is
/// pulled. A position past the download waits for the fragment that covers it to arrive.
fn open_protected(
    id: &str,
    loaded: &Loaded,
    media: &Media,
    at: Duration,
) -> Option<(Decoded, Duration)> {
    let opening = Instant::now();
    let (reader, skip, take) = match at.is_zero() {
        true => {
            let (skip, take) = trimming(media.header().as_deref(), loaded.take);
            (media.reader(), skip, take)
        }
        false => {
            let Some(entry) = media.entry(at) else {
                log::warn!(
                    "playback: the soundcloud track {id} did not arrive at {}s",
                    at.as_secs()
                );
                return None;
            };
            (media.reader_at(entry), entry.into, None)
        }
    };
    let decoder = ranged::forward(NAME, id, reader)?;
    // What the open cost, and how much of that was the CDM. A slow start shows up here first.
    let (samples, decrypting) = media.spent();
    log::info!(
        "{NAME}: decoder started in {:.2}s, {samples} of {} samples decrypted in {:.2}s",
        opening.elapsed().as_secs_f32(),
        media.samples(),
        decrypting.as_secs_f32()
    );
    Some((Decoded::trimmed(decoder, skip, take), at))
}

/// What to cut off a decode from the top: what the init segment's edit list says, and
/// otherwise nothing at the front and the catalog length at the back. SoundCloud's encode says
/// its music starts at once and does not say where it ends, so the tail is the catalog's.
fn trimming(header: Option<&[u8]>, take: Option<Duration>) -> (Duration, Option<Duration>) {
    let edit = header.and_then(trim::from_mp4);
    (
        edit.map_or(Duration::ZERO, |edit| edit.skip),
        edit.and_then(|edit| edit.take).or(take),
    )
}

/// The init segment of a clear fMP4 download, once the first media segment has started
/// arriving behind it. `None` for an MP3 stream, which has none.
fn header(stream: &Stream<Long>, timeline: &Mutex<Timeline>) -> Option<Vec<u8>> {
    let end = lock(timeline).header()?;
    stream.with(|_, spool| spool.bytes(0..end).ok()).flatten()
}

/// The numeric id `tracks/{id}` takes, from an id that may also be a `soundcloud:tracks:` urn.
fn numeric(id: &str) -> &str {
    id.rsplit(':').next().unwrap_or(id)
}
