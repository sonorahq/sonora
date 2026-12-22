//! Playback for a Jellyfin server: what [`engine`] needs that is Jellyfin's own.
//!
//! The server sends a track's original file, or converts it when the settings ask, so the
//! stream takes the bytes as they come and rodio decodes them. The threads, the queue, the
//! preload and the gapless join are the engine's. Played and downloaded tracks are kept in the
//! vault as plain files, so they play again with no network.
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
use music::{Ask, Encoding, PlaybackFactory, TrackId, Transcode};
use serde::{Deserialize, Serialize};
use sound::decode::{self, Decoded, Media};
use sound::mp4::{Input, Prepared, Remote};
use sound::ranged;
use sound::stream::{Plain, Stream};

use crate::client::{Details, JellyfinClient};

/// How long playback lets the server take to say a track's length and loudness.
const DETAILS_PATIENCE: Duration = Duration::from_secs(5);

/// A track downloading, and what the server says about its length, loudness and encoding.
#[derive(Clone)]
pub struct Loaded {
    stream: Stream,
    details: Details,
    prepared: Prepared,
    /// What a seek past the download fetches the file through. Only an original file the server
    /// sends with a length and answers ranges for has one, and a kept track is whole without it.
    file: Option<Arc<ranged::File>>,
    /// Whether the server converted the file before sending it. `None` for a copy kept under a
    /// bitrate cap before this was noted.
    converted: Option<bool>,
}

/// Starts the playback engine for a session, signed in or offline.
pub fn factory(client: JellyfinClient) -> Arc<dyn PlaybackFactory> {
    engine::factory(move |config| Jellyfin {
        client: client.clone(),
        media: ranged::media("jellyfin", || client.http.clone()),
        shelf: config
            .vault
            .as_ref()
            .map(|vault| vault.shelf("jellyfin").within(client.identity()).plain()),
    })
}

struct Jellyfin {
    client: JellyfinClient,
    /// What an original file and a seek's download are fetched with, which gives up on a
    /// stalled request sooner than the api client. A transcode keeps the api client, since the
    /// server may pause one that runs far ahead.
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
    encoding: Option<Encoding>,
    #[serde(default)]
    converted: Option<bool>,
}

impl Facts {
    fn new(details: &Details, converted: Option<bool>) -> Self {
        Self {
            duration_ms: details.duration.map(|duration| duration.as_millis() as u64),
            lufs: details.loudness.map(|loudness| loudness.lufs),
            peak: details.loudness.and_then(|loudness| loudness.peak),
            encoding: details.encoding,
            converted,
        }
    }
}

impl Jellyfin {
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
        let converted = facts
            .as_ref()
            .and_then(|facts| facts.converted)
            .or_else(|| converts(transcode));
        // a copy kept before its facts arrived asks the server for them again
        let details = match facts {
            Some(facts) => Details {
                duration: facts.duration_ms.map(Duration::from_millis),
                loudness: facts.lufs.map(|lufs| Loudness {
                    lufs,
                    peak: facts.peak,
                }),
                encoding: facts.encoding,
                label: None,
            },
            None => self.details(id).await,
        };
        Some(Loaded {
            stream,
            details,
            prepared,
            file: None,
            converted,
        })
    }

    /// The track's details from the server, or none once they take longer than
    /// [`DETAILS_PATIENCE`], since playback never waits on them.
    async fn details(&self, id: &str) -> Details {
        tokio::time::timeout(DETAILS_PATIENCE, self.client.details(id))
            .await
            .unwrap_or_default()
    }
}

#[async_trait]
impl Fetch for Jellyfin {
    type Loaded = Loaded;

    fn name(&self) -> &'static str {
        "jellyfin"
    }

    fn shelf(&self) -> Option<&Shelf> {
        self.shelf.as_ref()
    }

    /// Opens the stream and asks for the length and loudness at the same time, so neither round
    /// trip waits on the other. An MP4 file whose index sits at its end fetches that index by
    /// a range request before the rest arrives. A kept track asks the server nothing.
    async fn load(&self, track: &TrackId, ask: Ask) -> Result<Loaded> {
        let id = track.require_provider()?;
        if let Some(loaded) = self.recall(id, ask.transcode).await {
            return Ok(loaded);
        }
        let original = ask.transcode == Transcode::default();
        let told = Arc::new(OnceLock::new());
        let (stream, details) = tokio::join!(
            async {
                let http = match original {
                    true => &self.media,
                    false => &self.client.http,
                };
                let response = self.client.open_stream(http, id, ask.transcode).await?;
                let total = response.content_length();
                // under a bitrate cap the server sends a file that fits as it is, with its
                // length, which it cannot name while it converts
                let converted = converts(ask.transcode).or_else(|| Some(total.is_none()));
                let remote = Remote::new(&response)
                    .map(|remote| remote.authorized(self.client.server(), &self.client.header));
                let seekable = original && ranged::ranges(&response);
                let body = match &self.shelf {
                    Some(shelf) => {
                        let told = told.clone();
                        let facts = move || {
                            let facts = told.get().map(|details| Facts::new(details, converted));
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
                    .and_then(|remote| remote.file("jellyfin", id, self.media.clone(), &stream));
                anyhow::Ok((stream, prepared, file, converted))
            },
            async {
                let details = self.details(id).await;
                told.set(details.clone()).ok();
                details
            },
        );
        let (stream, prepared, file, converted) = stream?;
        Ok(Loaded {
            stream,
            details,
            prepared,
            file,
            converted,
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

    /// The file's own encoding. A converted stream is whatever the conversion made, which the
    /// server does not describe, so it is left to the decoder.
    fn encoding(&self, loaded: &Loaded) -> Option<Encoding> {
        (loaded.converted == Some(false))
            .then_some(loaded.details.encoding)
            .flatten()
    }

    fn converted(&self, loaded: &Loaded) -> Option<bool> {
        loaded.converted
    }

    fn gated(&self, error: &anyhow::Error) -> bool {
        error.downcast_ref::<music::SignInFailure>().is_some()
    }

    async fn downloaded(&self, loaded: &Loaded) {
        loaded.stream.finished().await;
    }

    fn progress(&self, loaded: &Loaded) -> Option<f32> {
        let total = loaded.stream.total().filter(|total| *total > 0)?;
        Some(loaded.stream.arrived() as f32 / total as f32)
    }

    /// Opens a decoder over a stream whose metadata was prepared on the cancellable load task,
    /// and places it at `at`.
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
                log::warn!("playback: cannot decode the jellyfin track {id}: {error}");
                return None;
            }
        };
        if !at.is_zero()
            && let Err(error) = rodio::Source::try_seek(&mut decoder, at)
        {
            log::warn!(
                "playback: cannot start the jellyfin track {id} at {}s: {error}",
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
                ranged::forward("jellyfin", id, Input::spliced(reader))
            })
        });
        entered
            .map(|(decoder, start)| (Decoded::new(decoder), start))
            .or_else(|| self.open(track, loaded, at).map(|source| (source, at)))
    }

    /// A decoder opened before its track finished arriving may only read forward, so every seek
    /// starts a fresh one that can seek freely once the download has ended.
    fn reopen_to_seek(&self) -> bool {
        true
    }
}

/// Whether the server converts a track asked for as `transcode`: never with nothing asked, always
/// into a chosen format. `None` for a bitrate cap alone, which a track may already fit.
fn converts(transcode: Transcode) -> Option<bool> {
    match (transcode.codec, transcode.bitrate) {
        (None, None) => Some(false),
        (Some(_), _) => Some(true),
        (None, Some(_)) => None,
    }
}
