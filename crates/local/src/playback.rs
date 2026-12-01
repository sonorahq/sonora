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
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use beat::Analysis;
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
    /// The track's beat grid once a measurement has filled it. The load only opens the file, so
    /// a measurement that is not cached runs behind it and lands here; the engine reads the slot
    /// when a transition needs the grid, and finds none still when the measurement is under way.
    analysis: Arc<OnceLock<Analysis>>,
}

/// Starts the engine that plays files and radio stations, which needs no sign-in. Whether a beat
/// grid is measured at all is the crossfade the engine starts with: no fade, no measurement.
pub fn factory() -> Arc<dyn PlaybackFactory> {
    engine::factory(|config| Local {
        crossfade: config.crossfade,
    })
}

/// The local fetch, which measures beat grids only for a playback that can use one.
struct Local {
    crossfade: Duration,
}

#[async_trait]
impl Fetch for Local {
    type Loaded = Loaded;

    fn name(&self) -> &'static str {
        "local"
    }

    /// Opens the file off the engine's runtime to check it decodes, and reads its length, its
    /// ReplayGain and its encoding while it is there. A station is tuned in to instead. A beat
    /// grid already stored goes straight in; one that is not waits on the measuring worker
    /// behind this load, so playback never waits on the measurement.
    async fn load(&self, id: &TrackId, _ask: Ask) -> Result<Loaded> {
        let measure = !self.crossfade.is_zero();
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
                    analysis: Arc::new(OnceLock::new()),
                });
            }
            TrackId::Provider(_) => bail!("the local engine plays only files and stations"),
        };
        tokio::task::spawn_blocking(move || {
            let length = decode(&path)?.total_duration();
            let tagged = tags::tagged(&path);
            let analysis = Arc::new(OnceLock::new());
            if measure {
                match cached(&path) {
                    Some(saved) => {
                        analysis.set(saved).ok();
                    }
                    None => measure_later(&path, analysis.clone()),
                }
            }
            Ok(Loaded {
                length,
                loudness: tagged.as_ref().and_then(tags::loudness),
                encoding: tagged.as_ref().and_then(tags::encoding),
                tuned: None,
                analysis,
            })
        })
        .await
        .context("cannot probe the local file")?
    }

    fn length(&self, loaded: &Loaded) -> Option<Duration> {
        loaded.length
    }

    /// The beat grid once a measurement has filled the slot, which is never before the load has
    /// returned: the engine reads it at the gate of a transition and finds none still while the
    /// measurement is under way.
    fn analysis(&self, loaded: &Loaded) -> Option<Arc<Analysis>> {
        loaded.analysis.get().cloned().map(Arc::new)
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

/// The key a file's beat grid is cached under, when the file carries a stamp a replacement can
/// be told by. `beat2` because a grid from `beat` counted its beats from the excerpt rather than
/// from the start of the track, which put an entry point five seconds before where it belongs.
/// The file's own stamp is part of the key, at the precision the file system keeps it and with
/// its size beside it, so a file replaced in place is measured again rather than served the grid
/// of whatever it used to hold. A file with no stamp shares no key: it is measured every time
/// rather than stored under a name another file answers to.
fn cache_key(path: &Path) -> Option<String> {
    let stamped = std::fs::metadata(path).ok().and_then(|meta| {
        let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some((since.as_nanos(), meta.len()))
    });
    let id = path.display().to_string();
    stamped.map(|(nanos, size)| format!("beat2:{id}:{nanos}:{size}"))
}

/// A beat grid already measured for the file at `path`, straight from the cache, or `None` when
/// it has never been measured. Nothing here decodes audio, so it is cheap enough to run beside a
/// load or a scan.
pub(crate) fn cached(path: &Path) -> Option<Analysis> {
    let cache = storage::Cache::standard();
    let key = cache_key(path)?;
    cache
        .read(&key, |value| serde_json::from_str::<Analysis>(value).ok())
        .ok()
        .flatten()
        .flatten()
}

/// A cached beat grid for the file at `path`, or measures one from it and caches it. Measuring
/// decodes a couple of minutes of audio, so it runs on the measuring worker rather than on a
/// load or a scan.
fn measured(path: &Path) -> Option<Analysis> {
    if let Some(saved) = cached(path) {
        return Some(saved);
    }
    let analysis = analyze(path)?;
    if let (Some(key), Ok(json)) = (cache_key(path), serde_json::to_string(&analysis)) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        storage::Cache::standard().write(&key, &json, now).ok();
    }
    Some(analysis)
}

/// A beat measurement a load handed off, with the slot it fills.
struct Measure {
    path: PathBuf,
    analysis: Arc<OnceLock<Analysis>>,
}

/// The one measuring worker's inbox, created together with the worker. One file is measured at
/// a time, so a queue of loads never holds a head and a tail of PCM each: the work decodes a
/// couple of minutes of audio, and only a transition ever waits on its result.
static MEASURE: Mutex<Option<mpsc::Sender<Measure>>> = Mutex::new(None);

/// Hands the measurement of `path` to the measuring worker, which fills `analysis` when it is
/// done. Called off the load path, so playback starts without it.
fn measure_later(path: &Path, analysis: Arc<OnceLock<Analysis>>) {
    let request = Measure {
        path: path.to_owned(),
        analysis,
    };
    let mut inbox = MEASURE.lock().unwrap_or_else(PoisonError::into_inner);
    match inbox.as_ref() {
        Some(sender) => {
            sender.send(request).ok();
        }
        None => {
            let (sender, requests) = mpsc::channel::<Measure>();
            let spawned = std::thread::Builder::new()
                .name("beat-measure".to_owned())
                .spawn(move || {
                    while let Ok(request) = requests.recv() {
                        if let Some(measured) = measured(&request.path) {
                            request.analysis.set(measured).ok();
                        }
                    }
                });
            match spawned {
                Ok(_) => {
                    sender.send(request).ok();
                    *inbox = Some(sender);
                }
                Err(error) => {
                    log::warn!("playback: cannot spawn the measuring worker: {error}");
                }
            }
        }
    }
}

/// Decodes the first part of a local file and measures its beat grid, then the last minute of it
/// for where its music stops: a close of silence belongs to a transition as much as an opening
/// of it does, and a fade over silence has nothing to blend with.
fn analyze(path: &Path) -> Option<Analysis> {
    let decoder = decode(path).ok()?;
    let length = decoder.total_duration();
    let (rate, channels) = (decoder.sample_rate().get(), decoder.channels().get());
    let mut source = Decoded::new(decoder);
    let limit = 65 * rate as usize * channels as usize;
    let mut samples = Vec::new();
    while samples.len() < limit {
        let before = samples.len();
        samples = source.take(4096 * channels as usize, 1.0, samples);
        if samples.len() == before {
            break;
        }
    }
    let mut analysis = beat::analyze(&samples, rate, channels)?;

    const TAIL: Duration = Duration::from_secs(60);
    if let Some(length) = length {
        if length > TAIL && source.try_seek(length - TAIL).is_ok() {
            let limit = 60 * rate as usize * channels as usize;
            let mut tail = Vec::new();
            while tail.len() < limit {
                let before = tail.len();
                tail = source.take(4096 * channels as usize, 1.0, tail);
                if tail.len() == before {
                    break;
                }
            }
            analysis.music_end = beat::music_end(&tail, rate, channels)
                .map(|at| length.as_secs_f32() - TAIL.as_secs_f32() + at)
                .unwrap_or(0.);
        } else if length <= TAIL {
            // A track no longer than the tail is already decoded in front of us, so where its
            // music stops is measured from where it started rather than never at all.
            analysis.music_end = beat::music_end(&samples, rate, channels).unwrap_or(0.);
        }
    }
    Some(analysis)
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
