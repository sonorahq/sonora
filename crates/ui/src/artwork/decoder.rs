//! The threads covers decode on, and the buffers each of them keeps between covers.

use fast_image_resize::Resizer;
use futures::channel::oneshot;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

/// How many covers decode at once. A decode holds the whole source image, so this bounds
/// the transient memory, and running decodes on their own threads keeps those buffers in a
/// couple of malloc arenas rather than one per worker thread.
const DECODERS: usize = 2;
/// The largest buffer a thread keeps for its next cover, one of 2000 pixels a side.
const SPARE_BYTES: usize = 16 * 1024 * 1024;
/// How long a thread keeps its buffers after a cover, longer than a steady scroll takes to reach
/// the next row of them.
const SPARE_FOR: Duration = Duration::from_secs(1);

type Job = Box<dyn FnOnce(&mut Spare) + Send>;

/// The buffers one cover left for the next to decode and scale in.
#[derive(Default)]
pub(super) struct Spare {
    pixels: Vec<u8>,
    pub(super) resizer: Resizer,
}

impl Spare {
    /// A buffer of `len` zeroes. It is cleared, since a decoder leaves the rest of it alone when a
    /// file ends early.
    pub(super) fn zeroed(&mut self, len: usize) -> Vec<u8> {
        let mut pixels = std::mem::take(&mut self.pixels);
        pixels.clear();
        pixels.resize(len, 0);
        pixels
    }

    /// Keeps `pixels` for the next cover, unless it is larger than `SPARE_BYTES`.
    pub(super) fn keep(&mut self, pixels: Vec<u8>) {
        if pixels.capacity() <= SPARE_BYTES {
            self.pixels = pixels;
        }
    }

    fn is_empty(&self) -> bool {
        self.pixels.capacity() == 0 && self.resizer.size_of_internal_buffers() == 0
    }
}

/// The queue the decoder threads take their jobs from.
#[derive(Default)]
struct Decoders {
    jobs: Mutex<VecDeque<Job>>,
    ready: Condvar,
}

impl Decoders {
    /// Starts the threads and answers their queue, or none when not a single one could start.
    fn start() -> Option<Arc<Self>> {
        let decoders = Arc::new(Self::default());
        let started = (0..DECODERS).filter(|index| {
            let decoders = decoders.clone();
            std::thread::Builder::new()
                .name(format!("artwork-{index}"))
                .spawn(move || decoders.run())
                .inspect_err(|error| log::warn!("artwork: cannot start a decoder: {error}"))
                .is_ok()
        });
        (started.count() > 0).then_some(decoders)
    }

    fn push(&self, job: Job) {
        self.jobs().push_back(job);
        self.ready.notify_one();
    }

    /// Runs one job after another. A job that panics takes only its buffers with it.
    fn run(&self) {
        let mut spare = Spare::default();
        loop {
            let job = self.next(&mut spare);
            if catch_unwind(AssertUnwindSafe(|| job(&mut spare))).is_err() {
                spare = Spare::default();
            }
        }
    }

    /// Waits for a job, and lets the buffers in `spare` go when none comes for `SPARE_FOR`.
    fn next(&self, spare: &mut Spare) -> Job {
        let mut jobs = self.jobs();
        loop {
            if let Some(job) = jobs.pop_front() {
                return job;
            }
            if spare.is_empty() {
                jobs = self
                    .ready
                    .wait(jobs)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            let (woken, waited) = self
                .ready
                .wait_timeout(jobs, SPARE_FOR)
                .unwrap_or_else(PoisonError::into_inner);
            jobs = woken;
            if waited.timed_out() {
                *spare = Spare::default();
            }
        }
    }

    fn jobs(&self) -> MutexGuard<'_, VecDeque<Job>> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs `decode` on one of the `DECODERS` artwork threads and resolves with its result, or
/// with none when it panicked. A job whose caller stopped waiting is skipped, and without any
/// thread it runs in place.
pub(super) fn on_decoder<T: Send + 'static>(
    decode: impl FnOnce(&mut Spare) -> T + Send + 'static,
) -> impl std::future::Future<Output = Option<T>> + Send + 'static {
    static QUEUE: OnceLock<Option<Arc<Decoders>>> = OnceLock::new();

    let (sender, receiver) = oneshot::channel();
    let job: Job = Box::new(move |spare| {
        if !sender.is_canceled() {
            sender.send(decode(spare)).ok();
        }
    });
    match QUEUE.get_or_init(Decoders::start) {
        Some(decoders) => decoders.push(job),
        None => job(&mut Spare::default()),
    }

    async move { receiver.await.ok() }
}
