//! A SoundCloud stream's segments fetched one after another into one stream, so to a decoder,
//! and to the CENC body of a protected track, it is one file.
//!
//! [`Timeline`] notes where each part lands in the stream, and the playlist says when each one
//! starts in the music, so a seek splices the init segment onto the segment that covers the
//! position instead of decoding its way there. A segment's url is signed and lapses after a few
//! hours, so a refused one is resolved again through [`Renewal`] and the download carries on
//! from the part it was on.

use std::sync::{Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use bytes::Bytes;
use sound::ranged::{Backoff, Failure};
use sound::stream::{self, Body, Stream};

use crate::client::SoundCloudClient;
use crate::transcoding::{self, Transcoding};

/// What the download logs as and names its waits by.
const NAME: &str = "soundcloud";

/// How many times one download asks for fresh urls when the signed ones it holds are refused.
const RENEWALS: u32 = 3;

/// The most one segment may hold. A segment is ten seconds, a few hundred kilobytes at the
/// highest preset, so this only bounds what a wrong answer can cost.
const SEGMENT_CEILING: usize = 16 * 1024 * 1024;

/// The most one clear track may spool. SoundCloud is where DJ mixes of several hours live, and
/// at 256 kbps this holds more than seventeen of them. On a 32-bit target it is as much as a size
/// can count.
const SPOOL_CEILING: u64 = 2 * 1024 * 1024 * 1024;

/// Where the segments a download carries start, in the music and in the stream.
pub(crate) struct Timeline {
    /// When each media segment the download carries starts, from the playlist.
    pub starts: Vec<Duration>,
    /// Whether the stream opens with an init segment, which an fMP4 stream does and an MP3 one
    /// does not.
    pub head: bool,
    /// Where each part starts in the stream: the init segment first when there is one, then the
    /// media segments. It grows as the parts arrive.
    pub offsets: Vec<usize>,
}

/// Where to start reading to land on a position, and how much of the first segment to throw
/// away to land exactly on it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    /// The end of the init segment, which is spliced in front of the segment. Zero for a
    /// stream without one.
    pub head: usize,
    /// Where the segment starts in the stream.
    pub graft: usize,
    /// How far into that segment the position is.
    pub into: Duration,
}

/// The parts of a SoundCloud stream, fetched one after another and handed to the stream as one
/// body. Each part is fetched whole before any of it is handed over, so a connection that drops
/// part way is asked again rather than ending the track. It writes where each part starts into
/// the timeline, and stops once nothing holds the timeline, which is how an abandoned track
/// stops downloading.
pub(crate) struct Parts {
    http: reqwest::Client,
    /// The init segment's url when there is one, then the media segments' in order from
    /// `first`.
    urls: Vec<String>,
    head: bool,
    /// The index of the first media segment this download carries. It is past zero for a
    /// download a seek started.
    first: usize,
    /// The index in `urls` of the part to fetch next.
    next: usize,
    /// How many bytes have been handed to the stream, which is where the next part starts.
    sent: usize,
    timeline: Weak<Mutex<Timeline>>,
    renewal: Renewal,
}

/// What a download needs to resolve the track again once the signed urls it holds are refused.
pub(crate) struct Renewal {
    client: SoundCloudClient,
    media: reqwest::Client,
    id: String,
    /// The encode the download started in, which fresh urls have to be for too.
    transcoding: Transcoding,
    /// How many more times the urls may be renewed.
    left: u32,
}

/// The body of a clear SoundCloud track, taken as it comes but allowed to run as long as a mix
/// does.
pub(crate) struct Long;

impl Timeline {
    pub fn new(starts: Vec<Duration>, head: bool) -> Self {
        Self {
            starts,
            head,
            offsets: Vec::new(),
        }
    }

    /// The index among `starts` of the segment covering `at`.
    pub fn index(&self, at: Duration) -> Option<usize> {
        self.starts
            .partition_point(|start| *start <= at)
            .checked_sub(1)
    }

    /// How many media segments have started arriving.
    fn arrived(&self) -> usize {
        self.offsets.len().saturating_sub(usize::from(self.head))
    }

    /// Whether the segment covering `at` is one of the next two parts to arrive, so waiting
    /// for it costs no more than a download started there would.
    pub fn due(&self, at: Duration) -> bool {
        self.index(at)
            .is_some_and(|index| index <= self.arrived() + 1)
    }

    /// The segment covering `at`, once the download has reached it.
    pub fn entry(&self, at: Duration) -> Option<Entry> {
        let index = self.index(at)?;
        let skip = usize::from(self.head);
        Some(Entry {
            head: match self.head {
                true => *self.offsets.get(1)?,
                false => 0,
            },
            graft: *self.offsets.get(index + skip)?,
            into: at.saturating_sub(self.starts[index]),
        })
    }

    /// The end of the init segment, once the first media segment has started arriving behind
    /// it.
    pub fn header(&self) -> Option<usize> {
        self.head.then(|| self.offsets.get(1).copied()).flatten()
    }

    /// How much of the download has arrived, by parts, since the playlist gives no sizes.
    pub fn progress(&self) -> f32 {
        let parts = self.starts.len() + usize::from(self.head);
        self.offsets.len().min(parts) as f32 / parts.max(1) as f32
    }
}

impl Parts {
    /// A download of `urls`, the init segment when `head` says there is one and then the media
    /// segments from index `first` on, placing each part in `timeline` as it arrives.
    pub fn new(
        http: reqwest::Client,
        urls: Vec<String>,
        head: bool,
        first: usize,
        timeline: Weak<Mutex<Timeline>>,
        renewal: Renewal,
    ) -> Self {
        Self {
            http,
            urls,
            head,
            first,
            next: 0,
            sent: 0,
            timeline,
            renewal,
        }
    }

    /// Fetches the next part whole. A failed connection or server is asked again with a growing
    /// wait, and a refused url is renewed before the same part is asked for again. `None` once
    /// every part is in or the track was abandoned, which is checked before every attempt.
    async fn fetch(&mut self) -> Result<Option<Bytes>> {
        let mut backoff = Backoff::new(NAME);
        loop {
            if self.timeline.strong_count() == 0 {
                return Ok(None);
            }
            let Some(url) = self.urls.get(self.next) else {
                return Ok(None);
            };
            match whole(&self.http, url).await {
                Ok(part) => return Ok(Some(part)),
                Err(Failure::Expired(error)) => {
                    log::debug!("{NAME}: part {} was refused: {error:#}", self.next);
                    self.renew().await?;
                }
                Err(Failure::Passing(error)) => backoff.wait(error).await?,
                Err(Failure::Final(error)) => return Err(error),
            }
        }
    }

    /// Swaps in fresh urls for the same parts, so the download carries on from the part it was
    /// on.
    async fn renew(&mut self) -> Result<()> {
        let playlist = self.renewal.playlist().await?;
        let count = self.first + self.urls.len() - usize::from(self.head);
        if playlist.segments.len() != count || playlist.init.is_some() != self.head {
            bail!(
                "soundcloud now cuts the track into {} segments rather than {count}",
                playlist.segments.len()
            );
        }
        self.urls = playlist
            .init
            .into_iter()
            .chain(
                playlist
                    .segments
                    .into_iter()
                    .skip(self.first)
                    .map(|segment| segment.url),
            )
            .collect();
        Ok(())
    }
}

impl stream::Source for Parts {
    async fn chunk(&mut self) -> Result<Option<Bytes>> {
        let Some(part) = self
            .fetch()
            .await
            .context("cannot fetch a segment of the soundcloud track")?
        else {
            return Ok(None);
        };
        let Some(timeline) = self.timeline.upgrade() else {
            return Ok(None);
        };
        lock(&timeline).offsets.push(self.sent);
        self.sent += part.len();
        self.next += 1;
        Ok(Some(part))
    }
}

impl Renewal {
    pub fn new(
        client: SoundCloudClient,
        media: reqwest::Client,
        id: &str,
        transcoding: Transcoding,
    ) -> Self {
        Self {
            client,
            media,
            id: id.to_owned(),
            transcoding,
            left: RENEWALS,
        }
    }

    /// A fresh playlist for the same encode of the same track. It fails once `RENEWALS` are
    /// spent, since a refusal that outlasts them is not a lapsed url.
    async fn playlist(&mut self) -> Result<crate::hls::Playlist> {
        if self.left == 0 {
            bail!("soundcloud keeps refusing the segments of {}", self.id);
        }
        self.left -= 1;
        log::info!("{NAME}: asking for fresh urls for {}", self.id);
        transcoding::relocate(&self.client, &self.media, &self.id, &self.transcoding).await
    }
}

impl Body for Long {
    fn ceiling(&self) -> usize {
        usize::try_from(SPOOL_CEILING).unwrap_or(usize::MAX)
    }
}

/// Where to read a download to land on `at`: at once when it has the segment, after a wait when
/// the segment is about to arrive, and `None` when it is further off than that.
pub(crate) fn landing<B: Body>(
    stream: &Stream<B>,
    timeline: &Mutex<Timeline>,
    at: Duration,
) -> Option<Entry> {
    let due = {
        let timeline = lock(timeline);
        if let Some(entry) = timeline.entry(at) {
            return Some(entry);
        }
        timeline.due(at)
    };
    match due {
        true => stream.awaiting(|_, _, _| lock(timeline).entry(at)),
        false => None,
    }
}

/// Locks `mutex` even when a thread panicked holding it: the timeline is only ever appended to,
/// so what it holds stays true.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One request for a part, read whole. A part longer than `SEGMENT_CEILING` is refused before
/// it can fill memory, since nothing past here would stop it.
async fn whole(http: &reqwest::Client, url: &str) -> Result<Bytes, Failure> {
    let mut response = Failure::check(http.get(url).send().await?, NAME)?;
    let mut part = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if part.len() + chunk.len() > SEGMENT_CEILING {
            return Err(Failure::Final(anyhow!(
                "a segment runs past {SEGMENT_CEILING} bytes"
            )));
        }
        part.extend_from_slice(&chunk);
    }
    Ok(Bytes::from(part))
}
