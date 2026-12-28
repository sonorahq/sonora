//! Playback for files on disk: what [`engine`] needs that is local's own.
//!
//! A track id names a file, so a load opens a decoder over it for the length and reads its tags
//! for the ReplayGain, and the first open plays from that decoder. The threads, the queue, the
//! preload, the gapless join and the loudness gain are the engine's.
//!
//! Internet radio stations play through this engine too, whatever the provider, since they
//! belong to no account. A station id carries the address of its stream, which
//! [`music::stations`] tunes in to.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use engine::{self, Fetch, Loudness};
use music::{Ask, Encoding, PlaybackFactory, TrackId, stations};
use rodio::Source as _;
use sound::decode::{self, Decoded, Media};
use sound::radio::Tuned;

use super::{tags, wire};

/// A file that opened and decodes, how long the decoder says it is, and the ReplayGain its tags
/// carry. A station tuned in to has its stream instead, and no length or loudness.
#[derive(Clone)]
pub struct Loaded {
    length: Option<Duration>,
    /// Whether `length` was counted frame by frame because the file does not say it.
    counted: bool,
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
                let tuned = stations::tune(address).await?;
                log::debug!("playback: tuned in to a radio station");
                return Ok(Loaded {
                    length: None,
                    counted: false,
                    loudness: None,
                    encoding: None,
                    tuned: Some(tuned),
                    decoder: Arc::default(),
                });
            }
            TrackId::Provider(_) => bail!("the local engine plays only files and stations"),
        };
        tokio::task::spawn_blocking(move || {
            let counted = counted_length(&path);
            let decoder = decode(&path, counted.is_some())?;
            let tagged = tags::tagged(&path);
            Ok(Loaded {
                length: counted.or_else(|| decoder.total_duration()),
                counted: counted.is_some(),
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

    /// A file plays as it is. What a station does to its broadcast is not known.
    fn converted(&self, loaded: &Loaded) -> Option<bool> {
        loaded.tuned.is_none().then_some(false)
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
        let opened = loaded
            .decoder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let mut decoder = match opened.map_or_else(|| decode(path, loaded.counted), Ok) {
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

/// `wire::counted_length` past the tag in front of the audio.
fn counted_length(path: &Path) -> Option<Duration> {
    let mut file = File::open(path).ok()?;
    let skip = wire::id3v2_end_in(&mut file, path);
    wire::counted_length(file, skip)
}

/// Opens a local file and builds its decoder, reading the tag in front of the audio and the
/// first frame through the same open file. A file whose length had to be `counted` is opened
/// without its size, since the decoder would guess a length from it and cut the song off there.
fn decode(path: &Path, counted: bool) -> Result<Decoder> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let length = file.metadata().ok().map(|meta| meta.len());

    let tag = wire::id3v2_end_in(&mut file, path);
    let skip = wire::decodable_from(&mut file, tag);
    file.seek(SeekFrom::Start(skip))
        .with_context(|| format!("cannot read {}", path.display()))?;
    let reader = BufReader::new(Audio { file, skip });

    let mut builder = decode::builder()
        .with_data(Media::new(reader))
        .with_seekable(true)
        .with_gapless(true);

    if let Some(length) = length.filter(|_| !counted) {
        builder = builder.with_byte_len(length.saturating_sub(skip));
    }
    builder.build().context("cannot decode audio")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `count` silent MP3 frames of 1152 samples at 44.1 kHz, with the bitrate `index` names and
    /// the length that gives them.
    fn frames(index: u8, length: usize, count: usize) -> Vec<u8> {
        let mut frame = vec![0; length];
        frame[..4].copy_from_slice(&[0xff, 0xfb, index << 4, 0]);
        frame.repeat(count)
    }

    /// Nothing in such a file says how long it is, and its first frames promise far less than it
    /// holds. The song was cut off where that guess put its end.
    #[tokio::test]
    async fn a_vbr_mp3_without_a_header_plays_to_its_end() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("song.mp3");
        let (loud, quiet) = (frames(14, 1044, 40), frames(1, 104, 2000));
        std::fs::write(&path, [loud, quiet].concat()).unwrap();

        let id = TrackId::Local(path);
        let loaded = Local.load(&id, Ask::default()).await.unwrap();
        let samples = 2040 * 1152;
        let length = loaded.length.unwrap().as_secs_f64();
        assert!((length - f64::from(samples) / 44_100.).abs() < 0.001);

        // the first open plays from the decoder of the load, the second from one of its own
        for _ in 0..2 {
            let mut song = Local.open(&id, &loaded, Duration::ZERO).unwrap();
            let heard = song.take(samples as usize * 4, 1., Vec::new()).len();
            assert_eq!(heard, samples as usize * 2);
        }
    }

    /// A Xing frame can say the song holds no frames at all. Every seek then went to the start,
    /// while the position moved on as if it had landed.
    #[tokio::test]
    async fn a_seek_past_a_xing_frame_that_counts_nothing_lands() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("song.mp3");
        let mut xing = frames(9, 417, 1);
        xing[36..44].copy_from_slice(b"Xing\0\0\0\x01");
        std::fs::write(&path, [xing, frames(9, 417, 1000)].concat()).unwrap();

        let id = TrackId::Local(path);
        let loaded = Local.load(&id, Ask::default()).await.unwrap();
        let mut song = Local
            .open(
                &id,
                &loaded,
                Duration::from_secs_f64(900. * 1152. / 44_100.),
            )
            .unwrap();
        let left = song.take(1000 * 1152 * 2, 1., Vec::new()).len() / 2;
        assert!(left.abs_diff(100 * 1152) < 1152, "{left} samples left");
    }
}
