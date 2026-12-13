//! A Widevine-protected track that decrypts as it is read, over bytes that are still arriving.
//!
//! Nothing here belongs to one service: Apple Music and SoundCloud both stream CENC fMP4, one as
//! a single file and the other as an init segment and media segments fetched one after another,
//! and to this body both are one file of `moof`/`mdat` pairs. The waiting, the seeking and the
//! splice are [`sound::stream`]'s, the same spool every other provider streams through. What is
//! here is the [`Cenc`] body: each `moof`/`mdat` pair is indexed as it completes, and a sample
//! is handed to the CDM the moment a reader asks for the bytes it covers. CENC is size
//! preserving and every sample carries its own IV, so decryption happens in place and in any
//! order, and playback starts on the first fragment rather than the last. Boxes between
//! fragments, such as the `styp` and `sidx` that open every segment of a segmented stream, are
//! framing and are passed over.
//!
//! A read decrypts whatever it lands on that is still encrypted, on whichever thread reads,
//! which is the engine's audio thread and never a tokio worker or the output callback. A sample
//! costs about one and a half milliseconds, nearly all of it inside the CDM rather than on the
//! way to its host process, so one second of audio costs about seventy, well inside what the
//! output has queued. Samples go to the host in runs, one round trip for each, and the track's
//! lock is let go for the trip, so the download keeps landing meanwhile.
//!
//! Samples are decrypted in place and cleartext must never reach the disk, so an encrypted
//! catalog track spools to a sealed file, which holds only ciphertext under a key that never
//! leaves the process. Unencrypted uploaded tracks carry no DRM and spool to disk as they are.
//!
//! A background pass keeps [`AHEAD`] of music decrypted past the last read, so the audio
//! thread seldom meets ciphertext, and goes no further while the track plays. A skip then
//! throws away that window rather than the rest of the track. The pass decrypts everything left
//! and gives the license back only when the keys are needed no longer: once nothing is left
//! encrypted, once no protected track has been read for [`IDLE`], or once the license is
//! [`LICENSE_AGE`] old. The CDM lives in a host process that exits when no track holds a
//! license, so a track that is paused, queued or left behind by another provider does not keep
//! it running. A track that plays on gives its license back well before the next one is
//! preloaded, so the host still exits between tracks and its session never piles up keys.

use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, bail};
use sound::stream::{Body, Job, Reader, Source, Spool, Stream, WeakStream};
use widevine::cenc::{self, Encrypted, Sample, Step};
use widevine::{Cdm, Part};

/// How much has to be in past the init segment before the decoder is let loose.
const PREROLL: usize = 256 * 1024;

/// The longest a box header can be: a size, a kind and a 64-bit size behind them.
const BOX_HEADER: usize = 16;

/// The pause between two runs of the background pass. It leaves the CDM free for a moment, so
/// a read on the audio thread never queues behind more than one run.
const PACE: Duration = Duration::from_micros(500);

/// How much music the background pass keeps decrypted past the last read. It covers a seek a
/// little way ahead and the whole of what the output queues, and it is all a skip throws away.
const AHEAD: Duration = Duration::from_secs(15);

/// How often the background pass looks again once it has filled the window.
const TICK: Duration = Duration::from_secs(1);

/// How long no protected track may go unread before the pass decrypts the rest of every
/// track and gives the licenses back. While one plays, the host is up for it anyway.
const IDLE: Duration = Duration::from_secs(15);

/// How old a license may grow before the pass decrypts the rest of its track. A skip mostly
/// comes sooner, and a key held no longer than this lets the CDM host exit between tracks. It
/// is counted on the wall clock, since the key expires by it and a machine can sleep with a
/// track half decrypted.
const LICENSE_AGE: Duration = Duration::from_secs(45);

/// The most samples one round trip to the CDM host carries. At about one and a half
/// milliseconds a sample this holds the host for about fifty.
const RUN: usize = 32;

/// The most bytes one round trip to the CDM host carries, whatever the samples are.
const RUN_BYTES: usize = 256 * 1024;

/// The fewest bytes a sample is assumed to hold when sizing the index, which caps what a
/// first fragment of implausibly small samples can make it reserve.
const MIN_SAMPLE: usize = 64;

/// Reads that start this far from the end never wait. A decoder probing for the end of the file
/// would otherwise hold playback until the whole track had downloaded.
const TAIL: u64 = 8 * 1024;

/// When a protected track was last read or licensed, in milliseconds since [`EPOCH`]. It is
/// shared by every track, whichever provider it came from, since they all license through the
/// one CDM host and one track's license costs nothing extra while another plays.
static ACTIVE: AtomicU64 = AtomicU64::new(0);

/// What [`ACTIVE`] counts from.
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The content keys for one track, held until every sample in it is cleartext.
struct Keys {
    cdm: Cdm,
    key_id: Vec<u8>,
    /// When the license landed, by the wall clock, which is what its life is counted from.
    since: SystemTime,
}

/// What one sample in the spool holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Seal {
    #[default]
    Encrypted,
    Clear,
    /// Its cleartext could not be written back, so the spool may hold a mix of the two that
    /// can be neither served nor decrypted again.
    Lost,
}

/// Where a track is with its license.
#[derive(Default)]
enum License {
    /// The exchange has not finished yet.
    #[default]
    Pending,
    /// Shared so reads and the background pass can decrypt outside the track's lock.
    Held(Arc<Keys>),
    /// Every sample was decrypted and the keys went back. Nothing is left to decrypt, so a
    /// read that still finds ciphertext is a bug.
    Released,
}

/// What the background pass is to do next.
enum Plan {
    /// Decrypt the run just gathered with these keys. `rest` is set when the run belongs to the
    /// pass that empties the track rather than to the window ahead of the reader.
    Decrypt { keys: Arc<Keys>, rest: bool },
    /// The window is full and the keys are still wanted. Look again after a [`TICK`].
    Wait,
    /// Nothing was left to decrypt, and these are the keys that were let go. They are dropped
    /// outside the track's lock.
    Finished(Option<Arc<Keys>>),
}

/// A run of encrypted samples copied out of the spool, to cross to the CDM host in one round
/// trip. Kept between runs, so decrypting a track allocates once rather than once a run.
#[derive(Default)]
struct Run {
    /// Each sample's index and its framing, in the order its bytes sit in `data`.
    samples: Vec<(usize, Sample)>,
    data: Vec<u8>,
}

/// A run a read hands to the CDM without the track's lock, and writes back under it.
struct Decrypting {
    /// Let go of once the CDM is done, so the last handle on a license that the background
    /// pass released meanwhile is never dropped under the lock: that closes its CDM session.
    keys: Option<Arc<Keys>>,
    run: Run,
    /// How long the CDM took, or why the run is still ciphertext.
    took: io::Result<Duration>,
}

/// One `moof`/`mdat` pair: where it is in the file, and where it starts in the music.
#[derive(Clone, Copy, Debug)]
struct Fragment {
    at: usize,
    start: Duration,
}

/// Where to start reading a track, and what part of the first fragment to throw away to land
/// exactly on the position that was asked for.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    /// The byte the fragments should start from, spliced behind the init segment.
    graft: usize,
    /// The end of the init segment, which is what gets spliced in front of it.
    head: usize,
    /// How far into that fragment the wanted position is.
    pub into: Duration,
}

/// The encrypted half of a protected track: what has been accounted for, and the keys that
/// turn it into sound.
#[derive(Default)]
pub struct Cenc {
    /// The provider the track came from, which its log lines and its decrypt thread are named by.
    name: &'static str,
    /// Whether this track is an unencrypted uploaded track rather than a CENC stream. Kept as a
    /// flag on `Cenc` to avoid boxing `Fetch::Source`.
    plain: bool,
    /// One past the end of the init segment, once `moov` has arrived whole.
    init_end: Option<usize>,
    /// What the init segment said about each encrypted track, which every later fragment is
    /// read against.
    tracks: Vec<Encrypted>,
    /// Ticks per second of the media timeline, from the init segment.
    timescale: u32,
    /// One past the last byte accounted for: every byte below this is either cleartext framing
    /// or a sample whose IV is known, which is what makes it safe to serve.
    walked: usize,
    /// How much of the file has to be in before the walk can take another step. Every read
    /// asks for a walk, so this is what keeps the asking free while a fragment is arriving.
    awaited: usize,
    /// Where each fragment starts, in the file and on the media timeline. This is what turns a
    /// position into a place to start reading, so a seek needs no winding.
    fragments: Vec<Fragment>,
    samples: Vec<Sample>,
    /// Per sample, in `samples` order. A sample must be decrypted exactly once: running
    /// cleartext through the cipher again would corrupt it.
    seals: Vec<Seal>,
    license: License,
    /// The sample just past the last one a read reached, which is where the window of the
    /// background pass starts. Zero until a read reaches a sample.
    reading: usize,
    /// The run a read decrypts on its way through.
    run: Run,
    /// How many samples have gone through the CDM, and how long that took. Playback pays this
    /// as it reads, so when a track is slow to start these two numbers say whether the CDM is
    /// the reason.
    spent: (usize, Duration),
}

impl Cenc {
    /// Indexes whatever has arrived since the last walk. Free when the box the walk stopped at
    /// is still short, and otherwise one box header read per box plus each whole fragment.
    fn index(&mut self, spool: &mut Spool) {
        let arrived = spool.len();
        if arrived < self.awaited {
            return;
        }
        if self.init_end.is_none() && !self.init(spool) {
            return;
        }
        while self.walked < arrived {
            let Some((kind, end)) = self.whole(spool, self.walked) else {
                break;
            };
            // A fragment is read with the box behind it, which is its mdat when the file is
            // well formed, so the parser sees the pair it expects.
            let end = match &kind {
                b"moof" => match self.whole(spool, end) {
                    Some((_, behind)) => behind,
                    None => break,
                },
                _ => end,
            };
            let Ok(window) = spool.view(self.walked..end) else {
                break;
            };
            match cenc::read_fragment(&window, self.walked, &self.tracks) {
                Step::Fragment {
                    samples,
                    next,
                    decode,
                } => {
                    if let Some(start) = self.moment(decode) {
                        self.fragments.push(Fragment {
                            at: self.walked,
                            start,
                        });
                    }
                    if self.samples.is_empty() {
                        self.reserve(spool.announced(), samples.len(), next - self.walked);
                    }
                    self.seals
                        .resize(self.samples.len() + samples.len(), Seal::Encrypted);
                    self.samples.extend(samples);
                    self.walked = next;
                }
                Step::Other { next } => self.walked = next,
                Step::Partial => break,
            }
        }
    }

    /// Makes room for every sample of the track, going by how densely the first fragment, of
    /// `span` bytes, packed its `found` samples. A track of unknown length is left to grow.
    ///
    /// Growing the index a fragment at a time would leave a trail of freed, ever larger copies
    /// in the heap. A guess on the high side costs only address space, since an index this big
    /// is mapped and the pages it never fills are never touched.
    fn reserve(&mut self, total: Option<usize>, found: usize, span: usize) {
        let (Some(total), Some(start)) = (total, self.init_end) else {
            return;
        };
        let fragments = total.saturating_sub(start).div_ceil(span.max(1));
        let expected = found.saturating_mul(fragments + 1).min(total / MIN_SAMPLE);
        self.samples.reserve_exact(expected);
        self.seals.reserve_exact(expected);
    }

    /// Reads the init segment once `moov` has arrived whole, relabels its sample entry in the
    /// spool, and starts the fragment walk behind it. False while `moov` is still arriving.
    fn init(&mut self, spool: &mut Spool) -> bool {
        let mut at = 0;
        let end = loop {
            let Some((kind, end)) = self.whole(spool, at) else {
                return false;
            };
            if &kind == b"moov" {
                break end;
            }
            at = end;
        };
        let Ok(mut front) = spool.bytes(0..end) else {
            return false;
        };
        let Some(init) = cenc::read_init(&front) else {
            return false;
        };
        log::debug!(
            "{}: init segment is {} bytes, {} encrypted track(s)",
            self.name,
            init.end,
            init.tracks.len()
        );
        // The relabel is applied once and never taken off: the fragment walk only ever
        // moves forward, so nothing reads the sample entry again.
        cenc::unlock(&mut front, &init);
        if let Err(error) = spool.write_at(0, &front) {
            log::warn!("{}: cannot relabel the sample entry: {error}", self.name);
            return false;
        }
        self.walked = init.end;
        self.init_end = Some(init.end);
        self.timescale = init.timescale;
        self.tracks = init.tracks;
        true
    }

    /// The kind and end of the box at `at`, once all of it has arrived. Short of that it
    /// records how much has to arrive first, so the walk is not retried before then.
    fn whole(&mut self, spool: &Spool, at: usize) -> Option<([u8; 4], usize)> {
        let arrived = spool.len();
        let mut head = [0u8; BOX_HEADER];
        let read = BOX_HEADER.min(arrived.saturating_sub(at));
        spool.read_at(at, &mut head[..read]).ok()?;
        let Some((kind, total)) = cenc::extent(&head[..read]) else {
            if read < BOX_HEADER {
                self.awaited = at + BOX_HEADER;
            }
            return None;
        };
        let end = at.checked_add(total)?;
        if end > arrived {
            self.awaited = end;
            return None;
        }
        Some((kind, end))
    }

    /// The keys, for a read that met ciphertext.
    fn keys(&self) -> io::Result<Arc<Keys>> {
        match &self.license {
            License::Held(keys) => Ok(keys.clone()),
            License::Pending => Err(io::Error::other("the track has no license loaded")),
            License::Released => {
                log::error!(
                    "{}: a sample of {} is still encrypted after the license was released",
                    self.name,
                    self.samples.len()
                );
                Err(io::Error::other(
                    "a sample is still encrypted after the license was released",
                ))
            }
        }
    }

    /// Copies the encrypted samples among `indices` into `run`, up to one round trip's worth.
    /// Samples that are cleartext already or lost are passed over.
    fn gather(
        &self,
        spool: &Spool,
        indices: impl Iterator<Item = usize>,
        run: &mut Run,
    ) -> io::Result<()> {
        run.samples.clear();
        run.data.clear();
        for index in indices {
            if self.seals[index] != Seal::Encrypted {
                continue;
            }
            let sample = &self.samples[index];
            if !run.samples.is_empty()
                && (run.samples.len() == RUN || run.data.len() + sample.len > RUN_BYTES)
            {
                break;
            }
            let at = run.data.len();
            run.data.resize(at + sample.len, 0);
            if spool.read_at(sample.start, &mut run.data[at..]).is_err() {
                return Err(io::Error::other("a sample runs past the track"));
            }
            run.samples.push((index, sample.clone()));
        }
        Ok(())
    }

    /// Writes a decrypted run back into the spool. A sample some read decrypted in the
    /// meantime is left alone, since it must not be written twice. Answers how many were
    /// written.
    fn settle(&mut self, spool: &mut Spool, run: &Run) -> io::Result<usize> {
        let mut at = 0;
        let mut written = 0;
        for (index, sample) in &run.samples {
            let bytes = &run.data[at..at + sample.len];
            at += sample.len;
            if self.seals[*index] != Seal::Encrypted {
                continue;
            }
            if let Err(error) = spool.write_at(sample.start, bytes) {
                self.seals[*index] = Seal::Lost;
                log::error!(
                    "{}: cannot keep the cleartext of sample {index}: {error}",
                    self.name
                );
                return Err(error);
            }
            self.seals[*index] = Seal::Clear;
            written += 1;
        }
        Ok(written)
    }

    /// Picks the background pass's next run: the encrypted samples in the window ahead of the
    /// reader, or in the whole track once the keys are needed no longer. Releases the license
    /// when the download is `complete` and nothing is left encrypted.
    fn plan(&mut self, spool: &mut Spool, complete: bool, run: &mut Run) -> io::Result<Plan> {
        self.index(spool);
        let keys = match &self.license {
            License::Held(keys) => keys.clone(),
            License::Pending => return Ok(Plan::Wait),
            License::Released => return Ok(Plan::Finished(None)),
        };
        let rest = idle() || keys.since.elapsed().map_or(true, |age| age >= LICENSE_AGE);
        let reading = self.reading.min(self.samples.len());
        match rest {
            true => self.gather(spool, (reading..self.samples.len()).chain(0..reading), run)?,
            false => self.gather(spool, reading..self.horizon(reading), run)?,
        }
        if !run.samples.is_empty() {
            return Ok(Plan::Decrypt { keys, rest });
        }
        if !complete || self.seals.contains(&Seal::Encrypted) {
            return Ok(Plan::Wait);
        }
        drop(keys);
        let keys = match std::mem::replace(&mut self.license, License::Released) {
            License::Held(keys) => Some(keys),
            License::Pending | License::Released => None,
        };
        Ok(Plan::Finished(keys))
    }

    /// The sample [`AHEAD`] of music past sample `from`, counted in whole fragments, or the end
    /// of the index when the track runs out first or its fragments carry no times.
    fn horizon(&self, from: usize) -> usize {
        let Some(sample) = self.samples.get(from) else {
            return self.samples.len();
        };
        let within = self
            .fragments
            .partition_point(|fragment| fragment.at <= sample.start);
        let Some(fragment) = within.checked_sub(1).map(|index| self.fragments[index]) else {
            return self.samples.len();
        };
        let until = fragment.start + AHEAD;
        let beyond = self
            .fragments
            .partition_point(|fragment| fragment.start < until);
        match self.fragments.get(beyond) {
            Some(fragment) => self
                .samples
                .partition_point(|sample| sample.start < fragment.at),
            None => self.samples.len(),
        }
    }

    /// A fragment's decode time as a position, once the timescale is known.
    fn moment(&self, ticks: Option<u64>) -> Option<Duration> {
        let ticks = ticks?;
        (self.timescale > 0)
            .then(|| Duration::from_secs_f64(ticks as f64 / f64::from(self.timescale)))
    }

    /// Where to start reading to land on `at`. `None` when the fragment covering it has not
    /// been indexed yet, which leaves the caller to wind there the slow way.
    fn entry(&self, at: Duration, complete: bool) -> Option<Entry> {
        let last = self.fragments.last()?;
        // Past the end of what is indexed the answer would be the last fragment, which is not
        // where the listener asked to be.
        if at > last.start && !complete {
            return None;
        }
        let found = self
            .fragments
            .iter()
            .rev()
            .find(|fragment| fragment.start <= at)?;
        Some(Entry {
            graft: found.at,
            head: self.init_end?,
            into: at.saturating_sub(found.start),
        })
    }
}

impl Body for Cenc {
    /// Everything below the walk is either framing or a sample whose IV is known. Once the body
    /// is complete there is nothing more coming, so whatever is left is served as it is. Plain
    /// uploads expose the whole spool as it arrives.
    fn limit(&mut self, spool: &mut Spool, complete: bool) -> usize {
        if self.plain {
            return spool.len();
        }
        self.index(spool);
        match complete {
            true => spool.len(),
            false => self.walked,
        }
    }

    fn tail(&self) -> u64 {
        match self.plain {
            true => 0,
            false => TAIL,
        }
    }

    /// Samples are decrypted in place, so the spool is sealed. Uploaded plain tracks are not
    /// secret and spool to disk as they are.
    fn confidential(&self) -> bool {
        !self.plain
    }

    /// The next run of samples overlapping the range that are not cleartext yet, to go through
    /// the CDM. Bytes outside any sample are framing, and cost nothing.
    fn job(
        &mut self,
        spool: &mut Spool,
        range: Range<usize>,
    ) -> io::Result<Option<Box<dyn Job<Self>>>> {
        touch();
        // Samples are sorted and disjoint, so the ones that can overlap are a search away.
        let first = self
            .samples
            .partition_point(|sample| sample.end() <= range.start);
        let end = self
            .samples
            .partition_point(|sample| sample.start < range.end);
        if first >= end {
            return Ok(None);
        }
        self.reading = end;
        if self.seals[first..end].contains(&Seal::Lost) {
            return Err(io::Error::other(
                "a sample was lost when its cleartext could not be kept",
            ));
        }
        let mut run = std::mem::take(&mut self.run);
        let gathered = self.gather(spool, first..end, &mut run);
        let keys = gathered.and_then(|()| match run.samples.is_empty() {
            true => Ok(None),
            false => self.keys().map(Some),
        });
        match keys {
            Ok(Some(keys)) => Ok(Some(Box::new(Decrypting {
                keys: Some(keys),
                run,
                took: Err(io::Error::other("the run never went through the CDM")),
            }))),
            nothing => {
                self.run = run;
                nothing.map(|_| None)
            }
        }
    }
}

impl Job<Cenc> for Decrypting {
    fn run(&mut self) {
        if let Some(keys) = self.keys.take() {
            self.took = decrypt(&keys, &mut self.run);
        }
    }

    /// Writes the cleartext back, leaving alone any sample another read or the background pass
    /// decrypted while the lock was let go. If this redundant decrypt failed after every sample in
    /// the run was already cleared by another read, the read continues cleanly.
    fn settle(self: Box<Self>, cenc: &mut Cenc, spool: &mut Spool) -> io::Result<()> {
        let Self { run, took, .. } = *self;
        let settled = match took {
            Ok(took) => {
                let settled = cenc.settle(spool, &run).map(|_| ());
                if settled.is_ok() {
                    cenc.spent.0 += run.samples.len();
                    cenc.spent.1 += took;
                }
                settled
            }
            Err(_)
                if run
                    .samples
                    .iter()
                    .all(|(index, _)| cenc.seals[*index] == Seal::Clear) =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        };
        cenc.run = run;
        settled
    }
}

/// One protected track being downloaded and decrypted. Clones share the download, the license
/// and the index, so a track can be lined up behind the one playing and read twice without
/// paying for any of it twice.
#[derive(Clone)]
pub struct Media(Stream<Cenc>);

impl Media {
    /// Starts pulling the encrypted file from `source`, which is `total` bytes long when that is
    /// known. Nothing can be decrypted until [`license`](Self::license) supplies the keys, so
    /// the license exchange can run while the body is arriving. `name` is the provider, which
    /// the track's log lines are prefixed with.
    pub fn pulling(name: &'static str, source: impl Source, total: Option<u64>) -> Self {
        Self(Stream::pulling(
            source,
            total,
            Cenc {
                name,
                ..Cenc::default()
            },
        ))
    }

    /// How much of the encrypted file has arrived, from 0 to 1, when its length is known.
    pub fn progress(&self) -> Option<f32> {
        let total = self.0.total().filter(|total| *total > 0)?;
        Some(self.0.arrived() as f32 / total as f32)
    }

    /// Starts pulling an unencrypted file from `source` and waits for its preroll, for a
    /// provider whose catalog mixes protected tracks with plain ones, such as Apple Music's
    /// uploads.
    pub async fn plain(
        name: &'static str,
        source: impl Source,
        total: Option<u64>,
    ) -> Result<Self> {
        Stream::pulling(
            source,
            total,
            Cenc {
                name,
                plain: true,
                ..Cenc::default()
            },
        )
        .primed()
        .await
        .map(Self)
    }

    /// Hands the track its content keys. Until this lands, a read that needs a sample fails
    /// rather than waiting, so it is called before any reader exists.
    ///
    /// A read decrypts what it lands on, and a seek splices straight to its own fragment rather
    /// than reading its way there. A background pass decrypts ahead of the reader and gives
    /// the keys back once they are needed no longer, see [`Self::decrypt_ahead`].
    pub fn license(&self, cdm: Cdm, key_id: Vec<u8>) -> Result<()> {
        touch();
        let installed = self.0.with(|cenc, _| {
            cenc.license = License::Held(Arc::new(Keys {
                cdm,
                key_id,
                since: SystemTime::now(),
            }));
        });
        match installed {
            Some(()) => Ok(()),
            None => bail!("the track buffer is poisoned"),
        }
    }

    /// Starts the background pass on a thread of its own: it keeps [`AHEAD`] of music
    /// decrypted past the reader, and decrypts the rest and drops the track's license, which
    /// lets the CDM host exit, once the keys are needed no longer. Call it once per download,
    /// after [`Self::license`]. It holds the track only weakly, so a track dropped meanwhile
    /// stops the pass and is not kept downloading.
    pub fn decrypt_ahead(&self) {
        let weak = self.0.downgrade();
        let name = self.0.with(|cenc, _| cenc.name).unwrap_or_default();
        let spawned = std::thread::Builder::new()
            .name(format!("{name}-decrypt"))
            .spawn(move || ahead(&weak, name));
        if let Err(error) = spawned {
            log::warn!("{name}: cannot start the decrypt pass, keeping the license: {error}");
        }
    }

    /// Waits for the init segment and the preroll behind it, so the decoder opens against a
    /// cushion rather than an empty buffer.
    pub async fn prime(&mut self) -> Result<()> {
        loop {
            let (wanted, arrived) = self
                .0
                .with(|cenc, spool| {
                    cenc.index(spool);
                    (cenc.init_end.map(|end| end + PREROLL), spool.len())
                })
                .unwrap_or((None, 0));
            match wanted {
                Some(wanted) => {
                    self.0.wait_for(wanted).await?;
                    break;
                }
                // Nothing to measure the preroll from yet; take another chunk and look again.
                None if self.0.done() => bail!("the track carries no moov"),
                None => self.0.wait_for(arrived + 1).await?,
            }
        }
        let (name, samples, indexed) = self
            .0
            .with(|cenc, spool| (cenc.name, cenc.samples.len(), spool.len()))
            .unwrap_or_default();
        log::info!(
            "{name}: prebuffer ready, {} KiB in, {samples} samples indexed",
            indexed / 1024
        );
        Ok(())
    }

    /// Waits until the download has ended, whether it finished or broke.
    pub async fn finished(&self) {
        self.0.finished().await;
    }

    /// Whether the track is an unencrypted upload rather than a CENC stream.
    pub fn is_plain(&self) -> bool {
        self.0.with(|cenc, _| cenc.plain).unwrap_or(false)
    }

    /// The total byte length of the track, when the server announced one or the download finished.
    pub fn total(&self) -> Option<u64> {
        self.0.total()
    }

    /// A cursor over the whole track.
    pub fn reader(&self) -> Reader<Cenc> {
        self.0.reader()
    }

    /// A cursor that starts at `entry`: the init segment, then the fragment covering the
    /// position. Nothing before it is read at all.
    pub fn reader_at(&self, entry: Entry) -> Reader<Cenc> {
        self.0.spliced(entry.head, entry.graft)
    }

    /// Where to start reading to land on `at`, waiting for the fragment that covers it when
    /// the download has not reached it yet.
    ///
    /// The wait is the point. Seeking past what has arrived is ordinary, and the alternative
    /// to waiting is answering nothing, which starts the track from the beginning instead of
    /// where the listener asked to be. A plain file waits for the same bytes inside the read
    /// that follows its seek; a fragmented one has to wait for the index first.
    pub fn entry(&self, at: Duration) -> Option<Entry> {
        self.0.awaiting(|cenc, spool, complete| {
            cenc.index(spool);
            cenc.entry(at, complete)
        })
    }

    /// The init segment, once it has arrived: `ftyp` and `moov`, with the sample entry already
    /// relabelled. It carries the edit list, which is what says where the music starts.
    pub fn header(&self) -> Option<Vec<u8>> {
        self.0.with(|cenc, spool| {
            let end = cenc.init_end?;
            spool.bytes(0..end).ok()
        })?
    }

    /// How many samples the CDM has decrypted for this track so far, and how long it spent.
    /// Read after the decoder opens, this says how much of the wait was decryption.
    pub fn spent(&self) -> (usize, Duration) {
        self.0.with(|cenc, _| cenc.spent).unwrap_or_default()
    }

    /// How many samples the track has indexed so far, decrypted or not.
    pub fn samples(&self) -> usize {
        self.0
            .with(|cenc, _| cenc.samples.len())
            .unwrap_or_default()
    }
}

/// The background pass over one track: tops up the window ahead of the reader every
/// [`TICK`], and once the keys are needed no longer decrypts the rest and releases the license.
/// Runs go through the CDM outside the track's lock, so a read of cleartext never waits on
/// them. Stops when every other handle on the track is gone, or on a failure, which leaves the
/// keys in place for the reads to use.
fn ahead(weak: &WeakStream<Cenc>, name: &str) {
    let began = Instant::now();
    let mut count = 0usize;
    let mut emptying = false;
    let mut run = Run::default();
    loop {
        let Some(stream) = weak.upgrade() else {
            return;
        };
        let complete = stream.done();
        let plan = stream.with(|cenc, spool| cenc.plan(spool, complete, &mut run));
        drop(stream);
        let keys = match plan {
            Some(Ok(Plan::Decrypt { keys, rest })) => {
                if rest && !emptying {
                    log::info!("{name}: the keys are needed no longer, decrypting the rest");
                }
                emptying = rest;
                keys
            }
            Some(Ok(Plan::Wait)) => {
                std::thread::sleep(TICK);
                continue;
            }
            Some(Ok(Plan::Finished(keys))) => {
                drop(keys);
                log::info!(
                    "{name}: decrypted {count} samples ahead over {:.1}s, license released",
                    began.elapsed().as_secs_f32()
                );
                return;
            }
            Some(Err(error)) => {
                log::warn!("{name}: cannot decrypt ahead, keeping the license: {error}");
                return;
            }
            None => return,
        };
        let decrypted = decrypt(&keys, &mut run);
        drop(keys);
        if let Err(error) = decrypted {
            log::warn!("{name}: cannot decrypt ahead, keeping the license: {error}");
            return;
        }
        let Some(stream) = weak.upgrade() else {
            return;
        };
        match stream.with(|cenc, spool| cenc.settle(spool, &run)) {
            Some(Ok(written)) => count += written,
            Some(Err(error)) => {
                log::warn!("{name}: cannot decrypt ahead, keeping the license: {error}");
                return;
            }
            None => return,
        }
        drop(stream);
        std::thread::sleep(PACE);
    }
}

/// Sends a gathered run through the CDM in one round trip, leaving its cleartext in place of
/// the ciphertext. Answers how long the CDM took.
fn decrypt(keys: &Keys, run: &mut Run) -> io::Result<Duration> {
    let parts: Vec<Part<'_>> = run
        .samples
        .iter()
        .map(|(_, sample)| Part {
            iv: &sample.iv,
            subs: &sample.subs,
            len: sample.len,
        })
        .collect();
    let began = Instant::now();
    keys.cdm
        .decrypt(&keys.key_id, &parts, &mut run.data)
        .map_err(|error| io::Error::other(format!("{error:#}")))?;
    Ok(began.elapsed())
}

/// Whether no protected track has been read for [`IDLE`].
fn idle() -> bool {
    let now = EPOCH.elapsed().as_millis() as u64;
    now.saturating_sub(ACTIVE.load(Ordering::Relaxed)) >= IDLE.as_millis() as u64
}

/// Notes that a protected track is in use, which puts off [`idle`].
fn touch() {
    ACTIVE.store(EPOCH.elapsed().as_millis() as u64, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An encrypted sample cannot be served without keys, and the failure must be an error
    /// rather than ciphertext reaching the decoder.
    #[test]
    fn a_sample_without_a_license_is_refused() {
        let mut cenc = Cenc {
            walked: 64,
            samples: vec![Sample {
                start: 16,
                len: 16,
                iv: [0; 16],
                subs: Default::default(),
            }],
            seals: vec![Seal::Encrypted],
            ..Cenc::default()
        };
        let mut spool = Spool::in_memory(None);
        spool.append(&[7u8; 64]).unwrap();
        assert!(
            cenc.ready(&mut spool, 0..8).is_ok(),
            "framing needs no keys"
        );
        assert!(cenc.ready(&mut spool, 0..32).is_err(), "a sample does");
    }

    /// A position is answered with the last fragment that starts at or before it, and with
    /// nothing at all while the track past it is still arriving.
    #[test]
    fn a_position_finds_the_fragment_that_covers_it() {
        let cenc = Cenc {
            init_end: Some(1000),
            fragments: vec![
                Fragment {
                    at: 1000,
                    start: Duration::ZERO,
                },
                Fragment {
                    at: 5000,
                    start: Duration::from_secs(10),
                },
                Fragment {
                    at: 9000,
                    start: Duration::from_secs(20),
                },
            ],
            ..Cenc::default()
        };
        let entry = cenc.entry(Duration::from_secs(12), false).unwrap();
        assert_eq!(entry.graft, 5000);
        assert_eq!(entry.head, 1000);
        assert_eq!(entry.into, Duration::from_secs(2));
        // Past the indexed end, only a finished download can answer.
        assert!(cenc.entry(Duration::from_secs(30), false).is_none());
        assert_eq!(
            cenc.entry(Duration::from_secs(30), true).unwrap().graft,
            9000
        );
    }
}
