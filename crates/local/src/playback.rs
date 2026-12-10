//! Playback for files on disk: what [`engine`] needs that is local's own.
//!
//! A track id names a file, so a load opens a decoder over it for the length and reads its tags
//! for the ReplayGain, and the first open plays from that decoder. The threads, the queue, the
//! preload, the gapless join and the loudness gain are the engine's.
//!
//! Internet radio stations play through this engine too, whatever the provider, since they
//! belong to no account. A station id carries the address of its stream, which
//! [`sound::radio`] tunes in to.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use engine::{self, Fetch, Loudness};
use music::{Ask, Encoding, PlaybackConfig, PlaybackEvents, PlaybackFactory, Player, TrackId};
use rodio::Source as _;
use sound::aac::Aac;
use sound::decode::{Decoded, Media};
use sound::radio::{self, Tuned};
use sound::sink::Emit;

use super::{tags, wire};

/// A file that opened and decodes, how long the decoder says it is, and the ReplayGain its tags
/// carry. A station tuned in to has its stream instead, and no length or loudness.
#[derive(Clone)]
pub struct Loaded {
    length: Option<Duration>,
    loudness: Option<Loudness>,
    encoding: Option<Encoding>,
    tuned: Option<Tuned>,
    /// The decoder the load built to learn the length, which the first open takes, so starting
    /// the track opens and probes nothing on the audio thread. Later opens build their own.
    decoder: Arc<Mutex<Option<Decoder>>>,
}

/// A decoder over a local file.
type Decoder = rodio::Decoder<'static, Media>;

/// Starts the engine that plays files and radio stations, which needs no sign-in.
pub fn factory() -> Arc<dyn PlaybackFactory> {
    engine::factory(|_| Local)
}

/// Starts that engine handing its samples to `emit` instead of an output device, for a
/// caller with no device to play on. The pair it hands back is what a factory's start returns.
pub fn start_with_emit(
    config: PlaybackConfig,
    emit: Box<dyn Emit>,
) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
    engine::start_with_emit(Local, config, emit)
}

struct Local;

#[async_trait]
impl Fetch for Local {
    type Loaded = Loaded;

    fn name(&self) -> &'static str {
        "local"
    }

    /// Opens the file off the engine's runtime to check it decodes, and reads its length, its
    /// ReplayGain and its encoding while it is there. A station is tuned in to instead.
    async fn load(&self, id: &TrackId, _ask: Ask) -> Result<Loaded> {
        let path = match id {
            TrackId::Local(path) => path.clone(),
            TrackId::Station(address) => {
                let tuned = radio::tune(address).await?;
                log::debug!("playback: tuned in to a radio station");
                return Ok(Loaded {
                    length: None,
                    loudness: None,
                    encoding: None,
                    tuned: Some(tuned),
                    decoder: Arc::default(),
                });
            }
            TrackId::Provider(_) => bail!("the local engine plays only files and stations"),
        };
        tokio::task::spawn_blocking(move || {
            let decoder = decode(&path)?;
            let tagged = tags::tagged(&path);
            Ok(Loaded {
                length: decoder.total_duration(),
                loudness: tagged.as_ref().and_then(tags::loudness),
                encoding: tagged.as_ref().and_then(tags::encoding),
                tuned: None,
                decoder: Arc::new(Mutex::new(Some(decoder))),
            })
        })
        .await
        .context("cannot probe the local file")?
    }

    fn length(&self, loaded: &Loaded) -> Option<Duration> {
        loaded.length
    }

    fn loudness(&self, loaded: &Loaded) -> Option<Loudness> {
        loaded.loudness
    }

    fn encoding(&self, loaded: &Loaded) -> Option<Encoding> {
        loaded.encoding
    }

    fn titles(&self, loaded: &Loaded) -> Option<tokio::sync::watch::Receiver<Option<String>>> {
        loaded.tuned.as_ref().map(Tuned::titles)
    }

    /// Opens the file at `at`. A station always starts live, wherever `at` points, since there
    /// is nothing to seek to that it has already sent.
    fn open(&self, id: &TrackId, loaded: &Loaded, at: Duration) -> Option<Decoded> {
        if let Some(tuned) = &loaded.tuned {
            return tuned
                .decode()
                .inspect_err(|error| log::warn!("playback: cannot decode the station: {error:#}"))
                .ok();
        }
        let path = id.local()?;
        let loaded = loaded
            .decoder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let mut decoder = match loaded.map_or_else(|| decode(path), Ok) {
            Ok(decoder) => decoder,
            Err(error) => {
                log::warn!("playback: cannot decode the local track {id}: {error:#}");
                return None;
            }
        };
        if !at.is_zero()
            && let Err(error) = decoder.try_seek(at)
        {
            log::warn!("playback: cannot start {id} at {}s: {error}", at.as_secs());
        }
        Some(Decoded::new(decoder))
    }
}

/// A file read from `skip` on, with every position counted from there, so the decoder never
/// sees the ID3v2 tag in front of the audio. A seek back to the first frame then lands on that
/// frame, not inside the tag, where a cover picture can pass for a frame header.
struct Audio {
    file: File,
    skip: u64,
}

impl Read for Audio {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

impl Seek for Audio {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let pos = match pos {
            SeekFrom::Start(at) => SeekFrom::Start(at.saturating_add(self.skip)),
            relative => relative,
        };
        Ok(self.file.seek(pos)?.saturating_sub(self.skip))
    }
}

/// Opens a local file and builds its decoder, reading the tag in front of the audio and the
/// first frame through the same open file.
fn decode(path: &Path) -> Result<Decoder> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let length = file.metadata().ok().map(|meta| meta.len());

    let skip = wire::id3v2_end_in(&mut file, path);
    let gapless = !wire::has_lying_xing_frame_count(&mut file, skip);
    file.seek(SeekFrom::Start(skip))
        .with_context(|| format!("cannot read {}", path.display()))?;
    let reader = BufReader::new(Audio { file, skip });

    let mut builder = rodio::Decoder::builder()
        .with_symphonia_decoder::<Aac>()
        .with_data(Media::new(reader))
        .with_seekable(true)
        .with_gapless(gapless);

    if let Some(length) = length {
        builder = builder.with_byte_len(length.saturating_sub(skip));
    }
    builder.build().context("cannot decode audio")
}
