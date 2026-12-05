//! A track downloaded while it plays. The decoder reads from the front of one spool while the
//! response keeps filling the back, so playback starts after a short preroll instead of after
//! the whole file.
//!
//! The spool is an unlinked file in the cache directory, so a track sits in the page cache
//! rather than on the heap, and the kernel can drop it under pressure where it could never drop
//! a buffer. Memory is the fallback for a system where no such file can be made.
//!
//! Decrypted media goes to such a file too, but sealed: the file holds only ciphertext, under a
//! key made for it alone that never leaves the process, so a track of hundreds of megabytes
//! costs no more heap than any other and its cleartext never reaches the disk.
//!
//! A stream that never ends, such as a radio station, keeps only its latest bytes, in a spool
//! that is a ring of a fixed size, so it can play for days in the room of a few minutes.
//!
//! Every provider that streams a file over HTTP uses this. What differs between them is where
//! the bytes come from, which is [`Source`], and what happens to them, which is [`Body`].
//! Subsonic and YouTube Music take them as they come, Deezer decrypts each Blowfish stripe as
//! it lands, and Apple Music indexes CENC fragments and hands each sample to a CDM the moment a
//! reader asks for it. Everything else, the waiting and the seeking and what a broken
//! connection does, is the same for all of them and lives here.

mod sealed;

use std::borrow::Cow;
use std::fs::File;
use std::future::Future;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use bytes::Bytes;
use tokio::sync::watch;

use sealed::Sealed;

/// How much has to be in before the decoder is let loose on the spool. At any ordinary bitrate
/// this is several seconds of audio, and the download outruns playback many times over, so the
/// lead only grows from here.
pub const PREROLL: usize = 256 * 1024;

/// How long a read waits for bytes that have not arrived. rodio pulls the decoder on the audio
/// thread, so a wait there is silence: bounded, because a dead connection must not hold the
/// output for the rest of the session.
const PATIENCE: Duration = Duration::from_secs(20);

/// The most one track may spool unless its body allows more. A long album side is tens of
/// megabytes, so this is only a ceiling on what a wrong `Content-Length` or an endless body can
/// cost. It also bounds the room a spool in memory reserves up front.
const CEILING: usize = 256 * 1024 * 1024;

/// What a provider does to the body of one track: as it arrives, and before it is served.
///
/// Every method has an answer that suits a plain file, so a provider overrides only what it
/// actually does differently. `feed` and `flush` run on the tokio task pulling the response;
/// `limit`, `tail`, `ready` and `job` run on whichever thread is reading, under the spool's
/// lock. Only a [`Job`] runs without it.
pub trait Body: Send + 'static {
    /// What to append for one chunk of the response. `out` starts empty on every call, and
    /// whatever is left in it goes onto the end of the spool. The default passes the chunk on
    /// unchanged.
    fn feed(&mut self, chunk: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(chunk);
    }

    /// The response ended: append anything that was held back waiting for more.
    fn flush(&mut self, _out: &mut Vec<u8>) {}

    /// How far into the spool a read may be served. The default serves everything that has
    /// arrived; a provider that must account for bytes before handing them over answers less.
    ///
    /// The spool is mutable because accounting for bytes can mean preparing them: an fMP4 has
    /// its sample entry relabelled once its samples can be decrypted.
    fn limit(&mut self, spool: &mut Spool, _complete: bool) -> usize {
        spool.len()
    }

    /// How much of the end of the track a read may have without waiting for it.
    ///
    /// Zero, for a plain file: a read waits for what it asked for. A decoder that probes the
    /// end of a file before playing needs the last few kilobytes answered rather than waited
    /// on, or it holds playback until the whole track has arrived.
    fn tail(&self) -> u64 {
        0
    }

    /// Makes `range` readable, in place, doing every [`Job`] it takes there and then, under the
    /// spool's lock. A read goes through [`job`](Self::job) instead, so the download is not held
    /// up; this is for a caller that already holds the lock.
    fn ready(&mut self, spool: &mut Spool, range: Range<usize>) -> io::Result<()> {
        while let Some(mut job) = self.job(spool, range.clone())? {
            job.run();
            job.settle(self, spool)?;
        }
        Ok(())
    }

    /// What is left to do before `range` can be read: nothing, the default, or one [`Job`]. A
    /// read runs the job without the spool's lock, settles it under the lock again and then
    /// asks once more, so every job has to settle part of the range or fail.
    fn job(
        &mut self,
        _spool: &mut Spool,
        _range: Range<usize>,
    ) -> io::Result<Option<Box<dyn Job<Self>>>> {
        Ok(None)
    }

    /// Whether the spool will hold decrypted media, which must never reach the disk as it is.
    /// Its file is sealed: it holds only ciphertext, under a key that never leaves the process.
    fn confidential(&self) -> bool {
        false
    }

    /// The most this track may spool. A body whose tracks run longer than any ordinary file
    /// answers more, and its track may then reach the heap at that size if the disk fails it.
    fn ceiling(&self) -> usize {
        CEILING
    }

    /// How many recent bytes to keep in a ring, or `None` to spool the whole track up to its
    /// ceiling. A reader that falls behind the ring resumes at the oldest byte still held.
    fn window(&self) -> Option<usize> {
        None
    }
}

/// Slow work [`Body::job`] hands back to be done without the spool's lock, such as a round trip
/// to a CDM that can take seconds, so the download goes on landing and readers go on reading.
pub trait Job<B: ?Sized> {
    /// The slow part, without the lock. Whatever it comes to waits for [`settle`](Self::settle).
    fn run(&mut self);

    /// Puts what [`run`](Self::run) made into place, back under the lock, or answers why it
    /// could not. Anything may have changed in between, other jobs over the same bytes included.
    fn settle(self: Box<Self>, body: &mut B, spool: &mut Spool) -> io::Result<()>;
}

/// A body that is already what it should be.
pub struct Plain;

impl Body for Plain {}

/// Where the bytes of one track come from, in file order. A single response is one, and so is
/// a provider that asks for the file a range at a time.
pub trait Source: Send + 'static {
    /// The next part of the body, or `None` once it has all arrived.
    fn chunk(&mut self) -> impl Future<Output = Result<Option<Bytes>>> + Send;
}

/// A failed read drops the url from its error, since a media url is often signed and the error
/// ends up in the log.
impl Source for reqwest::Response {
    async fn chunk(&mut self) -> Result<Option<Bytes>> {
        Ok(reqwest::Response::chunk(self)
            .await
            .map_err(reqwest::Error::without_url)?)
    }
}

/// The bytes of one track that have arrived so far, as a reader would see them. They live in
/// an unlinked file in the cache directory, which goes away with the last handle to it and is
/// sealed when the body is [`Body::confidential`], or in memory when no such file can be made or
/// written.
pub struct Spool {
    /// How many bytes have arrived, which is also where the next one goes.
    len: usize,
    /// The body length the server announced, which a body can size its own bookkeeping by.
    announced: Option<usize>,
    /// For a stream that never ends, the size of the ring the store is: byte `at` lives at
    /// `at % ring`, and only the last `ring` bytes are kept.
    ring: Option<usize>,
    store: Store,
}

/// Where a spool keeps its bytes, each at its place rather than its position in the track.
enum Store {
    File(File),
    /// A file that holds only ciphertext, for a confidential body. Boxed, since its expanded
    /// key runs to hundreds of bytes.
    Sealed(Box<Sealed>),
    Memory(Vec<u8>),
    /// Terminal state after a disk write failed and copying the untouched bytes into memory
    /// failed too, so neither partially overwritten ring bytes nor stale reads can leak out.
    Broken,
}

impl Store {
    /// Fills `out` from `place`.
    fn read(&self, place: usize, out: &mut [u8]) -> io::Result<()> {
        match self {
            Store::File(file) => read_exact_at(file, out, place as u64),
            Store::Sealed(sealed) => sealed.read(place, out),
            Store::Memory(held) => {
                out.copy_from_slice(&held[place..place + out.len()]);
                Ok(())
            }
            Store::Broken => Err(io::Error::other("the track spool lost its backing file")),
        }
    }

    /// Writes `bytes` at `place`. A store in memory grows as it is appended to.
    fn write(&mut self, place: usize, bytes: &[u8]) -> io::Result<()> {
        match self {
            Store::File(file) => write_all_at(file, bytes, place as u64),
            Store::Sealed(sealed) => sealed.write(place, bytes),
            Store::Memory(held) if place == held.len() => {
                held.extend_from_slice(bytes);
                Ok(())
            }
            Store::Memory(held) => {
                let end = place + bytes.len();
                if held.len() < end {
                    held.resize(end, 0);
                }
                held[place..end].copy_from_slice(bytes);
                Ok(())
            }
            Store::Broken => Err(io::Error::other("the track spool lost its backing file")),
        }
    }
}

impl Spool {
    /// A spool on disk, sealed when it is `confidential`, or in memory sized for `total` when
    /// the disk will not have one. The track may spool up to `ceiling` bytes, or keeps its last
    /// `ring` bytes when it has one.
    fn new(total: Option<u64>, ceiling: usize, ring: Option<usize>, confidential: bool) -> Self {
        let store = spool_file().and_then(|file| match confidential {
            true => Sealed::new(file).map(|sealed| Store::Sealed(Box::new(sealed))),
            false => Ok(Store::File(file)),
        });
        match store {
            Ok(store) => Self {
                len: 0,
                announced: announced(total, ceiling),
                ring,
                store,
            },
            Err(error) => {
                log::warn!("playback: cannot spool to disk, buffering in memory: {error}");
                Self::held(total, ceiling, ring)
            }
        }
    }

    /// A spool in memory for a track under the default ceiling, for a test to fill by hand.
    pub fn in_memory(total: Option<u64>) -> Self {
        Self::held(total, CEILING, None)
    }

    /// A spool in memory that reserves the known body length or enough for preroll. The initial
    /// reservation respects the default ceiling and the ring size.
    fn held(total: Option<u64>, ceiling: usize, ring: Option<usize>) -> Self {
        let room = total.map_or(PREROLL, |total| usize::try_from(total).unwrap_or(CEILING));
        let room = ring.map_or(room, |ring| room.min(ring));
        Self {
            len: 0,
            announced: announced(total, ceiling),
            ring,
            store: Store::Memory(Vec::with_capacity(room.min(CEILING))),
        }
    }

    /// The body length the server announced, if it did.
    pub fn announced(&self) -> Option<usize> {
        self.announced
    }

    /// How many bytes have arrived.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The oldest byte still kept: zero, unless a stream that never ends has let go of what came
    /// before.
    pub fn start(&self) -> usize {
        self.ring.map_or(0, |ring| self.len.saturating_sub(ring))
    }

    /// Fills `out` from position `at`. Asking for anything past what has arrived, or for what a
    /// ring has let go of, is an error.
    pub fn read_at(&self, at: usize, out: &mut [u8]) -> io::Result<()> {
        self.check(at, out.len())?;
        let mut done = 0;
        for (place, len) in self.runs(at, out.len()) {
            self.store.read(place, &mut out[done..done + len])?;
            done += len;
        }
        Ok(())
    }

    /// A copy of `range`, which must lie within what has arrived.
    pub fn bytes(&self, range: Range<usize>) -> io::Result<Vec<u8>> {
        let mut out = vec![0; range.end.saturating_sub(range.start)];
        self.read_at(range.start, &mut out)?;
        Ok(out)
    }

    /// The bytes of `range`, which must lie within what has arrived. A spool in memory lends
    /// them where they are, and only one on disk pays for a copy.
    pub fn view(&self, range: Range<usize>) -> io::Result<Cow<'_, [u8]>> {
        let len = range.end.saturating_sub(range.start);
        match (&self.store, self.runs(range.start, len)) {
            (Store::Memory(held), [(place, len), (_, 0)]) => {
                self.check(range.start, len)?;
                Ok(Cow::Borrowed(&held[place..place + len]))
            }
            _ => self.bytes(range).map(Cow::Owned),
        }
    }

    /// Overwrites the bytes at `at` with `bytes`, which must lie within what has arrived. If a
    /// file write fails, moves the spool into memory and writes the replacement there.
    pub fn write_at(&mut self, at: usize, bytes: &[u8]) -> io::Result<()> {
        self.check(at, bytes.len())?;
        self.put_or_hold(at, bytes)
    }

    /// Appends bytes, overwriting the oldest bytes in a full ring. If a file write fails, moves
    /// the spool into memory and retries the write.
    pub fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let skip = self.ring.map_or(0, |ring| bytes.len().saturating_sub(ring));
        let (at, bytes) = (self.len + skip, &bytes[skip..]);
        self.put_or_hold(at, bytes)?;
        self.len = at + bytes.len();
        Ok(())
    }

    /// Writes `bytes` at `at`, moving a file-backed spool into memory on a write error. Only the
    /// untouched spans are read back from disk, since the attempted range is replaced by `bytes`.
    /// If reading the untouched spans also fails, the spool breaks terminally so later reads
    /// cannot observe partially overwritten bytes.
    fn put_or_hold(&mut self, at: usize, bytes: &[u8]) -> io::Result<()> {
        let Err(error) = self.put(at, bytes) else {
            return Ok(());
        };
        if matches!(self.store, Store::Memory(_) | Store::Broken) {
            return Err(error);
        }
        log::warn!("playback: cannot spool to disk, buffering in memory: {error}");
        let kept = self.ring.map_or(self.len, |ring| self.len.min(ring));
        let mut held = vec![0; kept];
        for span in uncovered(kept, self.runs(at, bytes.len())) {
            if let Err(read_error) = self.store.read(span.start, &mut held[span.start..span.end]) {
                self.store = Store::Broken;
                return Err(read_error);
            }
        }
        self.store = Store::Memory(held);
        self.put(at, bytes)
    }

    /// Writes `bytes` where position `at` lives in the store. A store in memory grows as it is
    /// appended to, a ring only until it has filled once.
    fn put(&mut self, at: usize, bytes: &[u8]) -> io::Result<()> {
        let mut done = 0;
        for (place, len) in self.runs(at, bytes.len()) {
            self.store.write(place, &bytes[done..done + len])?;
            done += len;
        }
        Ok(())
    }

    /// Where `len` bytes from position `at` lie in the store: one run, or two where a ring wraps
    /// round, each as where it starts and how long it is. The second is empty when there is one.
    fn runs(&self, at: usize, len: usize) -> [(usize, usize); 2] {
        let Some(ring) = self.ring else {
            return [(at, len), (0, 0)];
        };
        let place = at % ring;
        let first = len.min(ring - place);
        [(place, first), (0, len - first)]
    }

    /// Checks that all of the `len` bytes from `at` have arrived and are still kept.
    fn check(&self, at: usize, len: usize) -> io::Result<()> {
        if at < self.start() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a read reaches back past what the stream keeps",
            ));
        }
        at.checked_add(len)
            .filter(|end| *end <= self.len)
            .map(drop)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "a read runs past what has arrived",
                )
            })
    }
}

struct Buffered<B> {
    /// The track so far, as a reader would see it.
    spool: Spool,
    /// The body length the server announced, if it did.
    total: Option<u64>,
    /// The response finished, one way or the other.
    complete: bool,
    failed: Option<String>,
    body: B,
}

struct Shared<B> {
    state: Mutex<Buffered<B>>,
    filled: Condvar,
}

impl<B: Body> Shared<B> {
    fn held(&self) -> io::Result<MutexGuard<'_, Buffered<B>>> {
        self.state
            .lock()
            .map_err(|_| io::Error::other("the track buffer is poisoned"))
    }

    fn finish(&self, failed: Option<String>) {
        if let Ok(mut state) = self.state.lock() {
            let mut tail = Vec::new();
            state.body.flush(&mut tail);
            let spooled = state.spool.append(&tail);
            if state.failed.is_none() {
                state.failed = failed.or_else(|| spooled.err().map(|error| error.to_string()));
            }
            state.complete = true;
        }
        self.filled.notify_all();
    }
}

/// One download in progress. Clones share the bytes, and `reader` hands out an independent
/// cursor over them, so a preloaded track can be decoded more than once.
pub struct Stream<B = Plain> {
    shared: Arc<Shared<B>>,
    arrived: watch::Receiver<usize>,
}

/// A handle on a [`Stream`] that does not keep it alive, for background work that should stop
/// once nothing else wants the track. The download stops when the last strong handle goes,
/// whatever weak ones are left.
pub struct WeakStream<B = Plain> {
    shared: Weak<Shared<B>>,
    arrived: watch::Receiver<usize>,
}

impl<B> Clone for Stream<B> {
    fn clone(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            arrived: self.arrived.clone(),
        }
    }
}

impl<B: Body> Stream<B> {
    /// Starts pulling `response` into a spool and returns at once. The download carries on in
    /// the background for as long as any reader or clone is alive; it stops on its own once all
    /// of them are gone.
    pub fn new(response: reqwest::Response, body: B) -> Self {
        let total = response.content_length();
        Self::pulling(response, total, body)
    }

    /// Starts pulling `source` into a spool and returns at once, like [`new`](Self::new).
    /// `total` is the body length when it is known up front.
    pub fn pulling(source: impl Source, total: Option<u64>, body: B) -> Self {
        Self::seeded(&[], source, total, body)
    }

    /// Starts pulling `source` into a spool that already holds `head`, like
    /// [`pulling`](Self::pulling). The head never passes through the body, since it is meant to
    /// be copied out of another spool that already holds the track as a reader sees it. `total`
    /// counts the head too.
    pub fn seeded(head: &[u8], source: impl Source, total: Option<u64>, body: B) -> Self {
        let (ceiling, ring) = (body.ceiling(), body.window());
        let mut spool = Spool::new(total, ceiling, ring, body.confidential());
        let failed = match head.is_empty() {
            true => None,
            false => spool
                .append(head)
                .err()
                .map(|error| format!("cannot keep the track: {error}")),
        };
        let complete = failed.is_some();
        let shared = Arc::new(Shared {
            state: Mutex::new(Buffered {
                spool,
                total,
                complete,
                failed,
                body,
            }),
            filled: Condvar::new(),
        });
        let (progress, arrived) = watch::channel(head.len());
        if !complete {
            tokio::spawn(pump(source, Arc::downgrade(&shared), progress));
        }
        Self { shared, arrived }
    }

    /// Starts the download and waits for the preroll, or for the whole body of a track shorter
    /// than that.
    pub async fn open(response: reqwest::Response, body: B) -> Result<Self> {
        Self::new(response, body).primed().await
    }

    /// Waits for the preroll, or for the whole body of a track shorter than that.
    pub async fn primed(mut self) -> Result<Self> {
        let wanted = self.total().map_or(PREROLL, |total| {
            usize::try_from(total).unwrap_or(usize::MAX).min(PREROLL)
        });
        self.wait_for(wanted).await?;
        Ok(self)
    }

    /// Waits until the download has ended, whether it finished or broke.
    pub async fn finished(&self) {
        let mut arrived = self.arrived.clone();
        while !self.done() {
            if arrived.changed().await.is_err() {
                break;
            }
        }
    }

    /// Waits until `wanted` bytes have arrived, or the download ends. Nothing here blocks a
    /// thread: this is the async side of the same spool the readers wait on.
    pub async fn wait_for(&mut self, wanted: usize) -> Result<()> {
        loop {
            let arrived = *self.arrived.borrow_and_update();
            if arrived >= wanted || self.done() {
                break;
            }
            if self.arrived.changed().await.is_err() {
                break;
            }
        }
        match self.failed() {
            Some(failed) => bail!("the stream broke before playback could start: {failed}"),
            None => Ok(()),
        }
    }

    /// An independent cursor over the track.
    pub fn reader(&self) -> Reader<B> {
        Reader {
            shared: self.shared.clone(),
            head: 0,
            from: 0,
            at: 0,
        }
    }

    /// A cursor that serves the first `head` bytes and then carries on from `from`, so a
    /// decoder can be opened part way into a file that describes itself up front.
    pub fn spliced(&self, head: usize, from: usize) -> Reader<B> {
        Reader {
            shared: self.shared.clone(),
            head,
            from,
            at: 0,
        }
    }

    /// The body length the server announced, or the length it turned out to be once the
    /// download ended.
    pub fn total(&self) -> Option<u64> {
        let state = self.shared.state.lock().ok()?;
        state
            .total
            .or_else(|| state.complete.then_some(state.spool.len() as u64))
    }

    /// How much has arrived so far.
    pub fn arrived(&self) -> usize {
        self.shared
            .state
            .lock()
            .map(|state| state.spool.len())
            .unwrap_or(0)
    }

    /// Reaches the provider's own half of the spool, and again on every chunk that lands,
    /// until it answers something or the download ends. The third argument is whether the body
    /// is complete, so a question with no answer left can say so rather than wait.
    ///
    /// This blocks whichever thread asks, bounded by the same patience a read has. It is for a
    /// question a reader would otherwise have to guess at, where guessing is worse than
    /// waiting: where in the file a position is, when the download has not reached it yet.
    pub fn awaiting<T>(
        &self,
        mut read: impl FnMut(&mut B, &mut Spool, bool) -> Option<T>,
    ) -> Option<T> {
        let mut state = self.shared.state.lock().ok()?;
        let deadline = Instant::now() + PATIENCE;
        loop {
            let Buffered {
                spool,
                body,
                complete,
                failed,
                ..
            } = &mut *state;
            let (complete, broken) = (*complete, failed.is_some());
            if let Some(found) = read(body, spool, complete) {
                return Some(found);
            }
            if complete || broken {
                return None;
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            let (held, timed_out) = self.shared.filled.wait_timeout(state, left).ok()?;
            if timed_out.timed_out() {
                return None;
            }
            state = held;
        }
    }

    /// Reaches the provider's own half of the spool, for anything it keeps there.
    pub fn with<T>(&self, read: impl FnOnce(&mut B, &mut Spool) -> T) -> Option<T> {
        let mut state = self.shared.state.lock().ok()?;
        let Buffered { spool, body, .. } = &mut *state;
        Some(read(body, spool))
    }

    pub fn done(&self) -> bool {
        self.shared
            .state
            .lock()
            .map(|state| state.complete)
            .unwrap_or(true)
    }

    pub fn failed(&self) -> Option<String> {
        self.shared.state.lock().ok()?.failed.clone()
    }

    pub fn downgrade(&self) -> WeakStream<B> {
        WeakStream {
            shared: Arc::downgrade(&self.shared),
            arrived: self.arrived.clone(),
        }
    }
}

impl<B: Body> WeakStream<B> {
    pub fn upgrade(&self) -> Option<Stream<B>> {
        Some(Stream {
            shared: self.shared.upgrade()?,
            arrived: self.arrived.clone(),
        })
    }

    /// Waits until the download has ended, whether it finished or broke, without keeping it
    /// alive in the meantime. False when every strong handle went first.
    pub async fn finished(&mut self) -> bool {
        loop {
            match self.upgrade() {
                Some(stream) if stream.done() => return true,
                Some(_) => {}
                None => return false,
            }
            if self.arrived.changed().await.is_err() {
                return self.upgrade().is_some_and(|stream| stream.done());
            }
        }
    }
}

/// Pulls the body into the spool, one chunk at a time, and stops as soon as nothing is left
/// that could read it.
async fn pump<S: Source, B: Body>(
    mut source: S,
    weak: Weak<Shared<B>>,
    progress: watch::Sender<usize>,
) {
    let mut staged = Vec::new();
    loop {
        let chunk = match source.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => {
                if let Some(shared) = weak.upgrade() {
                    shared.finish(None);
                }
                progress.send_modify(|_| {});
                return;
            }
            Err(error) => {
                log::warn!("playback: the stream broke: {error:#}");
                if let Some(shared) = weak.upgrade() {
                    shared.finish(Some(format!("{error:#}")));
                }
                progress.send_modify(|_| {});
                return;
            }
        };
        let Some(shared) = weak.upgrade() else {
            return;
        };
        let filled = {
            let Ok(mut state) = shared.state.lock() else {
                return;
            };
            let Buffered { spool, body, .. } = &mut *state;
            let ceiling = body.ceiling();
            if body.window().is_none()
                && spool
                    .len()
                    .checked_add(chunk.len())
                    .is_none_or(|end| end > ceiling)
            {
                drop(state);
                shared.finish(Some(format!("the track is longer than {ceiling} bytes")));
                progress.send_modify(|_| {});
                return;
            }
            staged.clear();
            body.feed(&chunk, &mut staged);
            if let Err(error) = spool.append(&staged) {
                drop(state);
                log::warn!("playback: cannot keep the track: {error}");
                shared.finish(Some(format!("cannot keep the track: {error}")));
                progress.send_modify(|_| {});
                return;
            }
            spool.len()
        };
        shared.filled.notify_all();
        progress.send(filled).ok();
    }
}

/// A cursor over a `Stream`. Reading past what has arrived blocks the caller until more does,
/// so a decoder simply waits out a slow connection.
pub struct Reader<B = Plain> {
    shared: Arc<Shared<B>>,
    /// The end of the part served from the front of the file, when this cursor is spliced.
    head: usize,
    /// Where the rest is served from. Zero for a plain cursor.
    from: usize,
    /// Where the cursor is, in what it presents rather than in the file.
    at: u64,
}

impl<B: Body> Reader<B> {
    /// The byte in the file that `at` presents, which differs only past the head of a splice.
    fn place(&self, at: u64) -> u64 {
        match at < self.head as u64 {
            true => at,
            false => self.from as u64 + (at - self.head as u64),
        }
    }

    /// A length in the file, as this cursor presents it.
    fn presented(&self, length: usize) -> u64 {
        self.head as u64 + length.saturating_sub(self.from) as u64
    }

    /// The end of the track: the announced length, or the final length once the download ends.
    /// A server that announced nothing makes this wait for the last byte.
    fn end(&self) -> u64 {
        let Ok(mut state) = self.shared.state.lock() else {
            return 0;
        };
        loop {
            if let Some(total) = state.total {
                return self.presented(total as usize);
            }
            if state.complete {
                return self.presented(state.spool.len());
            }
            let Ok((held, timed_out)) = self.shared.filled.wait_timeout(state, PATIENCE) else {
                return 0;
            };
            if timed_out.timed_out() {
                return self.presented(held.spool.len());
            }
            state = held;
        }
    }
}

impl<B: Body> Read for Reader<B> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let mut state = self.shared.held()?;
        loop {
            let Buffered {
                spool,
                body,
                complete,
                total,
                ..
            } = &mut *state;
            // a ring has let go of where this cursor was, so it goes on from the oldest byte kept
            if self.place(self.at) < spool.start() as u64 {
                self.at = self.presented(spool.start());
            }
            let limit = self.presented(body.limit(spool, *complete));
            if self.at < limit {
                // A read never crosses a splice: the bytes on either side of it are nowhere
                // near each other in the file.
                let wanted = match self.at < self.head as u64 {
                    true => out.len().min(self.head - self.at as usize),
                    false => out.len(),
                };
                let start = self.place(self.at) as usize;
                let end = (start + wanted).min(self.place(limit) as usize);
                // A round trip to a CDM can take seconds, and the download must not wait on it.
                // Anything may move while the lock is let go, a ring included, so the read
                // starts over once the job has settled.
                if let Some(mut job) = body.job(spool, start..end)? {
                    drop(state);
                    job.run();
                    state = self.shared.held()?;
                    let Buffered { spool, body, .. } = &mut *state;
                    job.settle(body, spool)?;
                    continue;
                }
                spool.read_at(start, &mut out[..end - start])?;
                self.at += (end - start) as u64;
                return Ok(end - start);
            }
            let ending = total
                .map(|total| self.presented(total as usize))
                .is_some_and(|total| self.at + body.tail() >= total && self.at < total);
            if let Some(failed) = &state.failed {
                return Err(io::Error::other(failed.clone()));
            }
            if state.complete || ending {
                return Ok(0);
            }
            let (held, timed_out) = self
                .shared
                .filled
                .wait_timeout(state, PATIENCE)
                .map_err(|_| io::Error::other("the track buffer is poisoned"))?;
            if timed_out.timed_out() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the track stopped arriving",
                ));
            }
            state = held;
        }
    }
}

impl<B: Body> Seek for Reader<B> {
    /// Free: nothing is waited on or made ready until something is read from the new position.
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::Current(delta) => i128::from(self.at) + i128::from(delta),
            SeekFrom::End(delta) => i128::from(self.end()) + i128::from(delta),
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot seek before the start",
            ));
        }
        self.at = target as u64;
        Ok(self.at)
    }
}

/// Subtracts the store-offset runs being overwritten from `0..kept`, leaving only the untouched
/// spans that must be read off disk when falling back to memory.
fn uncovered(kept: usize, skip: [(usize, usize); 2]) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    if kept > 0 {
        ranges.push(0..kept);
    }
    for (start, len) in skip {
        let cut_start = start.min(kept);
        let cut_end = start.saturating_add(len).min(kept);
        if cut_start >= cut_end {
            continue;
        }
        let mut next = Vec::with_capacity(ranges.len() + 1);
        for range in ranges {
            if cut_end <= range.start || cut_start >= range.end {
                next.push(range);
            } else {
                if range.start < cut_start {
                    next.push(range.start..cut_start);
                }
                if cut_end < range.end {
                    next.push(cut_end..range.end);
                }
            }
        }
        ranges = next;
    }
    ranges
}

/// An announced body length as a size, when it fits under `ceiling`.
fn announced(total: Option<u64>, ceiling: usize) -> Option<usize> {
    total
        .and_then(|total| usize::try_from(total).ok())
        .filter(|total| *total <= ceiling)
}

/// A file in Sonora's cache directory with no name, so nothing is left behind however the
/// process ends.
fn spool_file() -> io::Result<File> {
    let folder = dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("sonora");
    std::fs::create_dir_all(&folder)?;
    tempfile::tempfile_in(folder)
}

#[cfg(unix)]
fn read_exact_at(file: &File, out: &mut [u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, out, at)
}

#[cfg(unix)]
fn write_all_at(file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, bytes, at)
}

/// Every caller holds the spool's lock, so moving the shared cursor cannot race another read.
#[cfg(not(unix))]
fn read_exact_at(mut file: &File, out: &mut [u8], at: u64) -> io::Result<()> {
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(out)
}

#[cfg(not(unix))]
fn write_all_at(mut file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    use std::io::Write as _;
    file.seek(SeekFrom::Start(at))?;
    file.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// A stream without a response behind it, so the spool can be driven by hand.
    fn stream<B: Body>(body: B, total: Option<u64>) -> Stream<B> {
        let shared = Arc::new(Shared {
            state: Mutex::new(Buffered {
                spool: Spool::in_memory(total),
                total,
                complete: false,
                failed: None,
                body,
            }),
            filled: Condvar::new(),
        });
        let (_, arrived) = watch::channel(0usize);
        Stream { shared, arrived }
    }

    fn feed<B: Body>(stream: &Stream<B>, chunk: &[u8]) {
        let mut state = stream.shared.state.lock().unwrap();
        let Buffered { spool, body, .. } = &mut *state;
        let mut staged = Vec::new();
        body.feed(chunk, &mut staged);
        spool.append(&staged).unwrap();
    }

    fn finish<B: Body>(stream: &Stream<B>, failed: Option<String>) {
        stream.shared.finish(failed);
    }

    #[test]
    fn a_read_serves_what_arrived_and_then_ends() {
        let stream = stream(Plain, Some(8));
        let mut reader = stream.reader();
        feed(&stream, &[1, 2, 3, 4]);
        finish(&stream, None);

        let mut out = [0u8; 8];
        assert_eq!(reader.read(&mut out).unwrap(), 4);
        assert_eq!(&out[..4], &[1, 2, 3, 4]);
        assert_eq!(reader.read(&mut out).unwrap(), 0, "the body is complete");
    }

    #[test]
    fn seeking_is_absolute_and_clamped_at_zero() {
        let stream = stream(Plain, Some(100));
        finish(&stream, None);
        let mut reader = stream.reader();
        assert_eq!(reader.seek(SeekFrom::Start(5)).unwrap(), 5);
        assert_eq!(reader.seek(SeekFrom::Current(3)).unwrap(), 8);
        assert_eq!(reader.seek(SeekFrom::End(-10)).unwrap(), 90);
        assert!(reader.seek(SeekFrom::Current(-200)).is_err());
    }

    #[test]
    fn a_broken_download_surfaces_as_an_error() {
        let stream = stream(Plain, Some(8));
        let mut reader = stream.reader();
        finish(&stream, Some("the connection dropped".to_owned()));
        assert!(reader.read(&mut [0u8; 8]).is_err());
    }

    /// A body that accounts for bytes before serving them, the way a CENC index does.
    struct Half;

    impl Body for Half {
        fn limit(&mut self, spool: &mut Spool, _complete: bool) -> usize {
            spool.len() / 2
        }
    }

    #[test]
    fn a_body_can_hold_back_what_it_has_not_accounted_for() {
        let stream = stream(Half, None);
        let mut reader = stream.reader();
        feed(&stream, &[1, 2, 3, 4, 5, 6]);
        let mut out = [0u8; 6];
        assert_eq!(reader.read(&mut out).unwrap(), 3);
        assert_eq!(&out[..3], &[1, 2, 3]);
    }

    /// A body that transforms what arrives, the way a stripe cipher does.
    struct Doubling;

    impl Body for Doubling {
        fn feed(&mut self, chunk: &[u8], out: &mut Vec<u8>) {
            out.extend(chunk.iter().map(|byte| byte * 2));
        }

        fn flush(&mut self, out: &mut Vec<u8>) {
            out.push(255);
        }
    }

    #[test]
    fn a_body_shapes_the_bytes_as_they_arrive() {
        let stream = stream(Doubling, None);
        let mut reader = stream.reader();
        feed(&stream, &[1, 2, 3]);
        finish(&stream, None);
        let mut out = Vec::new();
        reader.read_to_end(&mut out).unwrap();
        assert_eq!(out, vec![2, 4, 6, 255], "fed, then flushed");
    }

    /// Without this a decoder probing the end of the file would hold playback until the whole
    /// track had arrived. A plain body waits instead, which is why it is not the default.
    #[test]
    fn a_tail_read_does_not_wait_when_the_body_allows_it() {
        struct Probing;
        impl Body for Probing {
            fn tail(&self) -> u64 {
                8
            }
        }

        let stream = stream(Probing, Some(64));
        let mut reader = stream.reader();
        reader.seek(SeekFrom::End(-4)).unwrap();
        assert_eq!(reader.read(&mut [0u8; 4]).unwrap(), 0);
    }

    /// A spliced cursor presents the head of the file followed by a later part of it, which is
    /// what lets a decoder open at a position instead of reading its way there.
    #[test]
    fn a_spliced_cursor_joins_the_head_to_a_later_part() {
        let stream = stream(Plain, Some(10));
        feed(&stream, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        finish(&stream, None);

        let mut reader = stream.spliced(3, 7);
        let mut out = Vec::new();
        reader.read_to_end(&mut out).unwrap();
        assert_eq!(out, vec![0, 1, 2, 7, 8, 9]);
        // And it reports its own length, not the file's.
        assert_eq!(reader.seek(SeekFrom::End(0)).unwrap(), 6);
    }

    /// A spool sealed on disk, as a confidential body gets one.
    fn sealed(file: File, ring: Option<usize>) -> Spool {
        Spool {
            len: 0,
            announced: None,
            ring,
            store: Store::Sealed(Box::new(Sealed::new(file).unwrap())),
        }
    }

    /// Numbers that look random and come out the same on every run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, below: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % below as u64) as usize
        }

        fn bytes(&mut self, len: usize) -> Vec<u8> {
            (0..len).map(|_| self.roll(256) as u8).collect()
        }
    }

    /// Gives a sealed spool and one in memory the same appends and rewrites, of every length and
    /// at every alignment, and asks both the same reads, which must answer alike.
    fn sealed_answers_as_memory_does(ring: Option<usize>) {
        let mut dice = Dice(0x5eed_cafe_f00d_1234);
        let mut sealed = sealed(tempfile::tempfile().unwrap(), ring);
        let mut held = Spool::held(None, CEILING, ring);
        for _ in 0..600 {
            let kept = held.len() - held.start();
            match dice.roll(3) {
                0 => {
                    let len = [0, 1, 15, 17, 4095, 70_000][dice.roll(6)] + dice.roll(40);
                    let bytes = dice.bytes(len);
                    sealed.append(&bytes).unwrap();
                    held.append(&bytes).unwrap();
                }
                1 if kept > 0 => {
                    let at = held.start() + dice.roll(kept);
                    let len = 1 + dice.roll(held.len() - at);
                    let bytes = dice.bytes(len);
                    sealed.write_at(at, &bytes).unwrap();
                    held.write_at(at, &bytes).unwrap();
                }
                _ if kept > 0 => {
                    let at = held.start() + dice.roll(kept);
                    let range = at..at + dice.roll(held.len() - at + 1);
                    assert_eq!(
                        sealed.view(range.clone()).unwrap(),
                        held.view(range.clone()).unwrap(),
                        "{range:?}"
                    );
                }
                _ => {}
            }
            assert_eq!((sealed.len(), sealed.start()), (held.len(), held.start()));
        }
        let kept = held.start()..held.len();
        assert!(kept.len() > 4096, "the test reached something");
        assert_eq!(
            sealed.bytes(kept.clone()).unwrap(),
            held.bytes(kept).unwrap()
        );
    }

    #[test]
    fn a_sealed_spool_answers_as_one_in_memory_does() {
        sealed_answers_as_memory_does(None);
    }

    /// A ring writes over its oldest bytes on every lap, which is a rewrite like any other.
    #[test]
    fn a_sealed_ring_answers_as_one_in_memory_does() {
        sealed_answers_as_memory_does(Some(10_000));
    }

    /// What a confidential body spools reaches the disk only as ciphertext.
    #[test]
    fn a_confidential_spool_keeps_only_ciphertext_on_disk() {
        let clear: Vec<u8> = (0..1 << 20).map(|at: usize| (at % 251) as u8).collect();
        let mut spool = Spool::new(Some(clear.len() as u64), CEILING, None, true);
        for chunk in clear.chunks(16_384) {
            spool.append(chunk).unwrap();
        }
        spool.write_at(1000, &clear[..5000]).unwrap();
        let Store::Sealed(sealed) = &spool.store else {
            panic!("a confidential spool is sealed on disk");
        };
        let mut disk = vec![0; clear.len()];
        read_exact_at(&sealed.file, &mut disk, 0).unwrap();

        let agreeing = disk.iter().zip(&clear).filter(|(a, b)| a == b).count();
        assert!(
            agreeing < clear.len() / 64,
            "{agreeing} bytes are cleartext"
        );
        assert!(!disk.windows(32).any(|window| window == &clear[..32]));
        let mut expected = clear.clone();
        expected[1000..6000].copy_from_slice(&clear[..5000]);
        assert_eq!(spool.bytes(0..clear.len()).unwrap(), expected);
        assert!(matches!(
            Spool::new(None, CEILING, None, false).store,
            Store::File(_)
        ));
    }

    /// A sealed spool the disk stops taking moves into memory with everything it held.
    #[test]
    fn a_sealed_spool_the_disk_fails_moves_into_memory() {
        let named = tempfile::NamedTempFile::new().unwrap();
        let mut spool = sealed(named.reopen().unwrap(), None);
        spool.append(&[1, 2, 3, 4]).unwrap();
        spool.write_at(1, &[9, 9]).unwrap();
        if let Store::Sealed(sealed) = &mut spool.store {
            // The same file, but one that can no longer be written, as a full disk leaves it.
            sealed.file = File::open(named.path()).unwrap();
        }
        spool.append(&[5, 6]).unwrap();
        assert!(matches!(spool.store, Store::Memory(_)));
        assert_eq!(spool.bytes(0..6).unwrap(), [1, 9, 9, 4, 5, 6]);
    }

    /// A failed in-place rewrite also falls back to memory, restoring untouched bytes from disk
    /// and applying the caller's replacement bytes over the failed range.
    #[test]
    fn a_sealed_spool_falls_back_to_memory_on_failed_rewrite() {
        let named = tempfile::NamedTempFile::new().unwrap();
        let initial: Vec<u8> = (0..4096).map(|at| (at % 251) as u8).collect();
        let replacement = vec![0xAA; 1024];
        let mut spool = sealed(named.reopen().unwrap(), None);
        spool.append(&initial).unwrap();
        if let Store::Sealed(sealed) = &mut spool.store {
            sealed.file = File::open(named.path()).unwrap();
        }
        spool.write_at(1024, &replacement).unwrap();
        assert!(matches!(spool.store, Store::Memory(_)));
        let mut expected = initial;
        expected[1024..2048].copy_from_slice(&replacement);
        assert_eq!(spool.bytes(0..4096).unwrap(), expected);
    }

    /// If both a disk write and the fallback read fail, the spool breaks terminally so neither
    /// partially overwritten ring bytes nor later writes proceed against a half-damaged file.
    #[test]
    fn a_failed_fallback_copy_breaks_the_spool_cleanly() {
        let mut spool = sealed(tempfile::tempfile().unwrap(), Some(8));
        spool
            .append(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13])
            .unwrap();
        // Replace with an empty read-only file: both the write and reading untouched spans fail.
        let empty = tempfile::NamedTempFile::new().unwrap();
        if let Store::Sealed(sealed) = &mut spool.store {
            sealed.file = File::open(empty.path()).unwrap();
        }
        assert!(spool.append(&[14, 15, 16, 17]).is_err());
        assert!(matches!(spool.store, Store::Broken));
        assert!(spool.bytes(6..14).is_err());
        assert!(spool.append(&[18, 19]).is_err());
    }

    /// A body whose reads need a job that holds on until the test lets it go, the way a round
    /// trip to a CDM can.
    struct Gated(Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>);

    /// The gated job: says it has started, waits to be let go, then puts its cleartext down.
    struct Gate {
        started: mpsc::Sender<()>,
        go: mpsc::Receiver<()>,
    }

    impl Body for Gated {
        fn job(
            &mut self,
            _spool: &mut Spool,
            _range: Range<usize>,
        ) -> io::Result<Option<Box<dyn Job<Self>>>> {
            Ok(self
                .0
                .take()
                .map(|(started, go)| Box::new(Gate { started, go }) as Box<dyn Job<Self>>))
        }
    }

    impl Job<Gated> for Gate {
        fn run(&mut self) {
            self.started.send(()).unwrap();
            self.go.recv().unwrap();
        }

        fn settle(self: Box<Self>, _body: &mut Gated, spool: &mut Spool) -> io::Result<()> {
            spool.write_at(0, b"opened")
        }
    }

    /// A response the test hands over a chunk at a time.
    struct Chunks(tokio::sync::mpsc::UnboundedReceiver<Bytes>);

    impl Source for Chunks {
        async fn chunk(&mut self) -> Result<Option<Bytes>> {
            Ok(self.0.recv().await)
        }
    }

    /// A read's job runs without the spool's lock, so the download keeps landing while it does,
    /// and the read then starts over on what has landed.
    #[test]
    fn the_download_goes_on_while_a_job_runs() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (respond, chunks) = tokio::sync::mpsc::unbounded_channel();
        let (started, on_start) = mpsc::channel();
        let (go, gone) = mpsc::channel();
        let stream = {
            let _entered = runtime.enter();
            Stream::pulling(Chunks(chunks), None, Gated(Some((started, gone))))
        };
        // The pump's own progress, which a wait reads without the spool's lock: anything that
        // took the lock here would wait out a job that held it, and hang rather than fail.
        let mut arrived = stream.arrived.clone();
        let mut landing = |wanted: usize| {
            runtime.block_on(async {
                let landed = arrived.wait_for(|arrived| *arrived >= wanted);
                matches!(
                    tokio::time::timeout(Duration::from_secs(5), landed).await,
                    Ok(Ok(_))
                )
            })
        };
        respond.send(Bytes::from_static(b"cipher")).unwrap();
        assert!(landing(6));

        let mut reader = stream.reader();
        let reading = std::thread::spawn(move || {
            let mut out = [0u8; 16];
            let read = reader.read(&mut out).unwrap();
            out[..read].to_vec()
        });
        on_start
            .recv_timeout(Duration::from_secs(5))
            .expect("the read hands out its job");
        for _ in 0..3 {
            respond.send(Bytes::from(vec![0u8; 1024])).unwrap();
        }
        assert!(landing(6 + 3 * 1024), "the job held the download up");

        go.send(()).unwrap();
        let read = reading.join().unwrap();
        assert_eq!(read, [&b"opened"[..], &[0; 10]].concat());
    }
}
