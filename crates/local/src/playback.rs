//! Playback for files on disk: what [`engine`] needs that is local's own.
//!
//! A track id names a file, so a load only reads its header for the length and its tags for the
//! ReplayGain, and a decoder opens over the file itself. The threads, the queue, the preload, the
//! gapless join and the loudness gain are the engine's.
//!
//! Internet radio stations play through this engine too, whatever the provider, since they
//! belong to no account. A station id carries the address of its stream, which
//! [`sound::radio`] tunes in to.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use engine::{self, Fetch, Loudness};
use music::{Ask, Encoding, PlaybackFactory, TrackId};
use rodio::Source as _;
use sound::aac::Aac;
use sound::decode::{Decoded, Media};
use sound::radio::{self, Tuned};

use super::{tags, wire};

/// A file that opened and decodes, how long the decoder says it is, and the ReplayGain its tags
/// carry. A station tuned in to has its stream instead, and no length or loudness.
#[derive(Clone)]
pub struct Loaded {
    length: Option<Duration>,
    loudness: Option<Loudness>,
    encoding: Option<Encoding>,
    tuned: Option<Tuned>,
}

/// Starts the engine that plays files and radio stations, which needs no sign-in.
pub fn factory() -> Arc<dyn PlaybackFactory> {
    engine::factory(|_| Local)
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
                });
            }
            TrackId::Provider(_) => bail!("the local engine plays only files and stations"),
        };
        tokio::task::spawn_blocking(move || {
            let length = decode(&path)?.total_duration();
            let tagged = tags::tagged(&path);
            Ok(Loaded {
                length,
                loudness: tagged.as_ref().and_then(tags::loudness),
                encoding: tagged.as_ref().and_then(tags::encoding),
                tuned: None,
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
        let mut decoder = match decode(path) {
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

/// Opens a local file and builds its decoder.
fn decode(path: &Path) -> Result<rodio::Decoder<'static, Media>> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let length = file.metadata().ok().map(|meta| meta.len());

    let skip = wire::id3v2_end(path);
    if skip > 0 {
        let _ = file.seek(SeekFrom::Start(skip));
    }
    let gapless = !wire::has_lying_xing_frame_count(path, skip);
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
