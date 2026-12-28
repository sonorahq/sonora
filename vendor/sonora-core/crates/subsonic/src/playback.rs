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
use music::{Ask, PlaybackFactory, TrackId, Transcode};
use serde::{Deserialize, Serialize};
use sound::decode::{self, Decoded, Media};
use sound::mp4::{Input, Prepared, Remote};
use sound::ranged;
use sound::stream::{Plain, Stream};

use crate::client::{Details, SubsonicClient};

/// How long a kept track lets the server take to say its length and loudness.
const DETAILS_PATIENCE: Duration = Duration::from_secs(5);

/// A track downloading, and what the server says about its length and loudness.
#[derive(Clone)]
pub struct Loaded {
    stream: Stream,
    details: Details,
    prepared: Prepared,
    /// What a seek past the download fetches the file through. Only an original file the server
    /// sends with a length and answers ranges for has one, and a kept track is whole without it.
    file: Option<Arc<ranged::File>>,
    /// Whether the server converted the file before sending it, when that could be told.
    converted: Option<bool>,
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
    kbps: Option<u32>,
    #[serde(default)]
    converted: Option<bool>,
}

impl Facts {
    /// The facts of a track that arrived as a response `sent` bytes long.
    fn new(details: &Details, sent: Option<u64>) -> Self {
        Self {
            duration_ms: details.duration.map(|duration| duration.as_millis() as u64),
            lufs: details.loudness.map(|loudness| loudness.lufs),
            peak: details.loudness.and_then(|loudness| loudness.peak),
            kbps: details.kbps,
            converted: converted(sent, details.size),
        }
    }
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
        // a small file can arrive whole before the server says anything of it, and a copy kept
        // that way asks again
        let (details, converted) = match facts.filter(|facts| facts.duration_ms.is_some()) {
            Some(facts) => (
                Details {
                    duration: facts.duration_ms.map(Duration::from_millis),
                    loudness: facts.lufs.map(|lufs| Loudness {
                        lufs,
                        peak: facts.peak,
                    }),
                    kbps: facts.kbps,
                    size: None,
                    label: None,
                },
                facts.converted,
            ),
            None => {
                let details = tokio::time::timeout(DETAILS_PATIENCE, self.client.details(id))
                    .await
                    .unwrap_or_default();
                let converted = converted(Some(kept.length), details.size);
                (details, converted)
            }
        };
        Some(Loaded {
            stream,
            details,
            prepared,
            file: None,
            converted,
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
    /// asks the server nothing unless it was kept without them.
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
                let total = response.content_length();
                let remote = Remote::new(&response);
                let seekable = original && ranged::ranges(&response);
                let body = match &self.shelf {
                    Some(shelf) => {
                        let told = told.clone();
                        let facts = move || {
                            let facts = told.get().map(|details| Facts::new(details, total));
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
                anyhow::Ok((stream, prepared, file, total))
            },
            async {
                let details = self.client.details(id).await;
                told.set(details.clone()).ok();
                details
            },
        );
        let (stream, prepared, file, total) = stream?;
        Ok(Loaded {
            converted: converted(total, details.size),
            stream,
            details,
            prepared,
            file,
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

    /// The bit rate the server states, which is that of the file and not of a conversion.
    fn kbps(&self, loaded: &Loaded) -> Option<u32> {
        (loaded.converted == Some(false))
            .then_some(loaded.details.kbps)
            .flatten()
    }

    fn converted(&self, loaded: &Loaded) -> Option<bool> {
        loaded.converted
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
        let mut builder =
            decode::builder().with_data(Media::new(loaded.prepared.reader(&loaded.stream)));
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

/// Whether a response `sent` bytes long is a conversion of the file the server holds, which is
/// `held` bytes. The server may convert a track it was asked nothing about, or send the file as
/// it is when it already fits what was asked, so only the response tells. It cannot name a
/// length while it still converts, so none means it does.
fn converted(sent: Option<u64>, held: Option<u64>) -> Option<bool> {
    match sent {
        Some(sent) => held.map(|held| sent != held),
        None => Some(true),
    }
}

#[cfg(test)]
mod tests {
    use super::converted;

    #[test]
    fn a_response_as_long_as_the_file_is_the_file() {
        assert_eq!(converted(Some(900), Some(900)), Some(false));
        assert_eq!(
            converted(Some(300), Some(900)),
            Some(true),
            "kept by the server"
        );
        assert_eq!(converted(None, Some(900)), Some(true), "still converting");
        assert_eq!(converted(Some(900), None), None, "the server did not say");
    }
}
