//! The output queue every engine feeds. A decoder runs on its own thread and hands finished
//! samples to `Paced`, which appends them to the shared rodio output and blocks the writer once
//! enough is queued. Nothing here decodes or reaches the network, so the audio thread never
//! waits on either.

use std::collections::VecDeque;
use std::num::NonZero;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Result;
use ardftsrc::RealtimeResampler;
use rodio::{ChannelCount, SampleRate, Source};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::audio::{Chain, Chained, PublishedFormat, Volume};
use crate::output::{self, Output};

/// How many packets stay queued before a write blocks. This is what paces the decoder to real
/// time; deeper rides out network hiccups, but the decoder's position runs this far ahead of
/// what is heard.
const QUEUED_CHUNKS: usize = 26;
/// How many frames each piece of a flushed resampler tail is queued in.
const TAIL_FRAMES: usize = 1024;
/// How many played-out sample buffers are kept for the next packets. A clear retires the whole
/// queue at once, so this covers all of it and refilling after a seek allocates nothing.
const SPARES: usize = QUEUED_CHUNKS + 2;
/// How long a blocked write sleeps between looks at the queue.
const DRAIN_POLL: Duration = Duration::from_millis(10);
/// How often a watch looks for an output device to come back once none could be opened.
const WATCH_POLL: Duration = Duration::from_secs(1);
/// How many samples a chunk hands out before it adds them to the count of what was played. The
/// count is the position every report reads, so it lags by at most this, under a millisecond at
/// any rate a device runs at, for one atomic add where there was one per sample.
const REPORT_EVERY: u32 = 64;

/// What the cue does with the next write. It rides in an `AtomicU8`, so it converts at that
/// boundary and stays a type everywhere else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Admit {
    /// Writes pass through and nothing is reported.
    Open,
    /// A clear was asked for and the engine has not announced the new track or position yet,
    /// so every write is still the old one and is dropped.
    Cleared,
    /// The engine announced the new track or position; the next write is its first audio.
    Armed,
}

impl Admit {
    fn of(value: u8) -> Self {
        match value {
            1 => Self::Cleared,
            2 => Self::Armed,
            _ => Self::Open,
        }
    }
}

/// The output device went away, another one is wanted, or its rate changed. The engine reopens
/// rather than carrying on into silence or into a conversion.
#[derive(Debug)]
pub struct Gone;

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "audio output changed")
    }
}

impl std::error::Error for Gone {}

/// The queue's link to the event stream. `clear` retires every packet queued so far and refuses
/// the ones a decoder still writes from the old position, so the old audio stops when the user
/// acts. `arm` lets writes through again and has the first one reported, which is how a provider
/// marks audio from the new track or position rather than a decoder merely being ready.
#[derive(Clone)]
pub struct Cue {
    state: Arc<AtomicU8>,
    generation: Arc<AtomicU32>,
    /// Samples that have reached the output since the last clear, taken in batches of
    /// `REPORT_EVERY` and whatever a chunk has left when it ends.
    played: Arc<AtomicU64>,
    written: UnboundedSender<()>,
}

impl Cue {
    pub fn new() -> (Self, UnboundedReceiver<()>) {
        let (written, receiver) = unbounded_channel();
        let cue = Self {
            state: Arc::default(),
            generation: Arc::default(),
            played: Arc::default(),
            written,
        };
        (cue, receiver)
    }

    /// Moves the queue on a generation. Every chunk from before ends at its next sample, and
    /// nothing here touches rodio's own bookkeeping, which does not survive a clear that races
    /// a chunk ending on its own. The refusal goes up before the generation moves, so a write
    /// that sees the new generation also sees that it is refused.
    pub fn clear(&self) {
        self.state.store(Admit::Cleared as u8, Ordering::Relaxed);
        self.generation.fetch_add(1, Ordering::Release);
        self.played.store(0, Ordering::Relaxed);
    }

    /// Lets writes through again and has the next one reported.
    pub fn arm(&self) {
        self.state.store(Admit::Armed as u8, Ordering::Relaxed);
    }

    /// Whether a clear is still waiting for the engine to announce where it went.
    pub fn cleared(&self) -> bool {
        self.state() == Admit::Cleared
    }

    fn state(&self) -> Admit {
        Admit::of(self.state.load(Ordering::Relaxed))
    }

    /// Samples heard since the last clear, across every channel, short by fewer than
    /// `REPORT_EVERY` of the chunk playing. A chunk that has ended has handed in all of its own.
    pub fn played(&self) -> u64 {
        self.played.load(Ordering::Relaxed)
    }

    /// Decides a write: refused after a clear, reported when armed, plain otherwise. A clear
    /// that lands during the armed write wins, since that packet predates the seek behind it.
    ///
    /// Returns the generation the write belongs to, read before the decision, so its chunks
    /// are retired by a clear that lands while the write is still being resampled and queued.
    fn admit(&self) -> Option<u32> {
        let born = self.generation();
        match self.state() {
            Admit::Cleared => None,
            Admit::Armed => {
                let armed = self
                    .state
                    .compare_exchange(
                        Admit::Armed as u8,
                        Admit::Open as u8,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    )
                    .is_ok();
                if armed {
                    self.written.send(()).ok();
                }
                armed.then_some(born)
            }
            Admit::Open => Some(born),
        }
    }

    /// The generation the queue is on.
    fn generation(&self) -> u32 {
        self.generation.load(Ordering::Acquire)
    }
}

/// A packet of interleaved samples at one rate, ready for the queue.
pub struct Packet {
    samples: Vec<f32>,
    channels: ChannelCount,
    rate: SampleRate,
}

/// Sample buffers that have played out, handed back to the decoder for its next packets, so
/// steady playback reuses the same few buffers instead of allocating one per packet. The output
/// callback only ever tries the lock, so it never waits on the decoder.
#[derive(Clone)]
struct Spares(Arc<Mutex<Vec<Vec<f32>>>>);

impl Spares {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Vec::with_capacity(SPARES))))
    }

    /// An empty buffer with room for `wanted` samples, a spare one when there is one.
    fn take(&self, wanted: usize) -> Vec<f32> {
        let spare = self.0.lock().unwrap_or_else(PoisonError::into_inner).pop();
        let mut buffer = spare.unwrap_or_default();
        buffer.clear();
        buffer.reserve(wanted);
        buffer
    }

    /// Keeps `buffer` for a later packet. It is freed instead when the lock is busy or enough
    /// are kept already, and keeping one never allocates, because the list is sized up front.
    fn keep(&self, buffer: Vec<f32>) {
        if let Ok(mut spares) = self.0.try_lock()
            && spares.len() < SPARES
            && buffer.capacity() > 0
        {
            spares.push(buffer);
        }
    }
}

/// One packet in the output queue, which ends once the cue moves on a generation and counts
/// itself out of `live` as it ends or drops. The last one out clears the published format, and
/// its buffer goes back to the spares when it drops.
struct Chunk {
    samples: Vec<f32>,
    /// The next sample to hand out.
    at: usize,
    channels: ChannelCount,
    rate: SampleRate,
    /// Where the chunk announces its format to the chain as it starts playing.
    format: PublishedFormat,
    born: u32,
    generation: Arc<AtomicU32>,
    played: Arc<AtomicU64>,
    /// Samples handed out and not yet added to `played`.
    unreported: u32,
    live: Arc<AtomicUsize>,
    /// Whether the chunk still counts in `live`.
    queued: bool,
    spares: Spares,
}

impl Chunk {
    /// A chunk of `packet` for cue generation `born`, which a clear since retires.
    fn new(
        packet: Packet,
        born: u32,
        format: &PublishedFormat,
        cue: &Cue,
        live: &Arc<AtomicUsize>,
        spares: &Spares,
    ) -> Self {
        live.fetch_add(1, Ordering::Relaxed);
        Self {
            samples: packet.samples,
            at: 0,
            channels: packet.channels,
            rate: packet.rate,
            format: format.clone(),
            born,
            generation: cue.generation.clone(),
            played: cue.played.clone(),
            unreported: 0,
            live: live.clone(),
            queued: true,
            spares: spares.clone(),
        }
    }

    /// Hands in what was played and counts the chunk out, once. What a retired chunk played
    /// belongs to the old position, whose count the clear has set back to zero, so it is dropped.
    fn end(&mut self) {
        let unreported = std::mem::take(&mut self.unreported);
        if unreported > 0 && self.generation.load(Ordering::Relaxed) == self.born {
            self.played
                .fetch_add(u64::from(unreported), Ordering::Relaxed);
        }
        if std::mem::replace(&mut self.queued, false)
            && self.live.fetch_sub(1, Ordering::Relaxed) == 1
        {
            self.format.clear();
        }
    }
}

impl Iterator for Chunk {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.generation.load(Ordering::Relaxed) != self.born {
            self.end();
            return None;
        }
        let Some(&sample) = self.samples.get(self.at) else {
            self.end();
            return None;
        };
        if self.at == 0 {
            self.format.publish(self.rate, self.channels, self.born);
        }
        self.at += 1;
        self.unreported += 1;
        if self.unreported == REPORT_EVERY {
            self.unreported = 0;
            self.played
                .fetch_add(u64::from(REPORT_EVERY), Ordering::Relaxed);
        }
        Some(sample)
    }
}

impl Source for Chunk {
    /// What is left of the packet, and nothing once a clear has retired it. rodio reads the
    /// format again only where a span ends, so a span that ran on past this packet would play
    /// the next one in this one's channel count.
    ///
    /// Note a rodio bug: rodio's trait docs ask for the whole span, but its queue and mixer
    /// read this as what is left, so thats what we do here.
    ///
    /// TODO: When updating rodio, check if this behavior changed, and adjust this code accordingly.
    fn current_span_len(&self) -> Option<usize> {
        match self.generation.load(Ordering::Relaxed) == self.born {
            true => Some(self.samples.len() - self.at),
            false => Some(0),
        }
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        let nanos = 1_000_000_000u64.checked_mul(self.samples.len() as u64)?
            / u64::from(self.rate.get())
            / u64::from(self.channels.get());
        Some(Duration::from_nanos(nanos))
    }
}

impl Drop for Chunk {
    fn drop(&mut self) {
        self.end();
        self.spares.keep(std::mem::take(&mut self.samples));
    }
}

/// Where paced samples go when an engine plays with no output device: a headless process, a
/// test, or a caller that hands the samples to a pipe, a file or a platform player of its own.
/// Samples arrive resampled to [`Emit::rate`] and already run through the engine's equalizer,
/// volume, spectrum and meter, exactly as a device would hear them. No thread of the caller's
/// should block in [`Emit::write`] for long; return `true` from [`Emit::full`] to hold the
/// decoder back instead.
pub trait Emit: Send + 'static {
    /// The rate every write runs at. Packets at another rate are resampled to it first.
    fn rate(&self) -> u32;

    /// Interleaved samples at `rate`, `channels` wide, ready to hand on. Writes stop while the
    /// queue is paused and resume at `play`, so a cleared position is never written.
    fn write(&mut self, samples: &[f32], channels: u16, rate: u32);

    /// Whether writes must wait, so the decoder should queue no more for now.
    fn full(&self) -> bool {
        false
    }

    /// Playback started, through [`Paced::play`].
    fn play(&mut self) {}

    /// Playback paused, through [`Paced::pause`].
    fn pause(&mut self) {}

    /// Whether the sink can no longer take samples, which the engine reports as a lost output.
    fn failed(&self) -> bool {
        false
    }
}

/// The chunks an emit queue holds, as one source the chain pulls samples from. It is shared
/// between the queue that appends to it and the chain that drains it, both on the audio thread,
/// and dry between packets rather than silent, so an emit sink is written only what was played.
#[derive(Clone)]
struct ChunkSource {
    chunks: Arc<Mutex<VecDeque<Chunk>>>,
    /// Format of the last chunk seen, reported while the queue is dry.
    last: Arc<Mutex<(u16, u32)>>,
}

impl ChunkSource {
    fn new() -> Self {
        Self {
            chunks: Arc::default(),
            last: Arc::new(Mutex::new((2, 48_000))),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Chunk>> {
        self.chunks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Appends one chunk for the chain to hear.
    fn push(&self, chunk: Chunk) {
        self.lock().push_back(chunk);
    }

    /// The format and remaining samples of the chunk the chain hears next, and `None` once the
    /// queue is dry. A chunk spent or retired by a clear is dropped here, so its samples are
    /// never written and what it played is handed in on the drop.
    fn front(&self) -> Option<(u16, u32, usize)> {
        let mut chunks = self.lock();
        loop {
            let front = chunks.front()?;
            let spent = front.at >= front.samples.len();
            let retired = front.generation.load(Ordering::Relaxed) != front.born;
            if spent || retired {
                chunks.pop_front();
                continue;
            }
            return Some((
                front.channels.get(),
                front.rate.get(),
                front.samples.len() - front.at,
            ));
        }
    }
}

impl Iterator for ChunkSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        loop {
            let step = {
                let mut chunks = self.lock();
                let front = chunks.front_mut()?;
                let format = (front.channels.get(), front.rate.get());
                (front.next(), format)
            };
            match step.0 {
                Some(sample) => {
                    *self.last.lock().unwrap_or_else(PoisonError::into_inner) = step.1;
                    return Some(sample);
                }
                None => {
                    self.lock().pop_front();
                }
            }
        }
    }
}

impl Source for ChunkSource {
    fn total_duration(&self) -> Option<Duration> {
        None
    }

    fn current_span_len(&self) -> Option<usize> {
        self.front().map(|(_, _, left)| left).or(Some(0))
    }

    fn channels(&self) -> ChannelCount {
        let channels = match self.front() {
            Some((channels, _, _)) => channels,
            None => self.last.lock().unwrap_or_else(PoisonError::into_inner).0,
        };
        ChannelCount::new(channels).unwrap_or_else(|| ChannelCount::new(2).unwrap())
    }

    fn sample_rate(&self) -> SampleRate {
        let rate = match self.front() {
            Some((_, rate, _)) => rate,
            None => self.last.lock().unwrap_or_else(PoisonError::into_inner).1,
        };
        SampleRate::new(rate).unwrap_or_else(|| SampleRate::new(48_000).unwrap())
    }
}

/// What a paced queue feeds: the shared device stream, or an [`Emit`] sink with no device.
enum Target {
    Player(Arc<rodio::Player>),
    Emit(Box<EmitTarget>),
}

/// An emit sink and the chain that feeds it, pulled only while playing through it.
struct EmitTarget {
    sink: Box<dyn Emit>,
    /// Chunks waiting for the chain, shared with the chain's own source.
    source: ChunkSource,
    chain: Chained<ChunkSource>,
    playing: bool,
}

/// The shared rodio output with a paced queue in front of it. A write blocks once enough is
/// queued, which keeps a decoder in step with playback. A write on an output that has to reopen
/// reports it gone; the output also says so on `changed` itself, playing or not.
pub struct Paced {
    /// `None` when the queue feeds an [`Emit`] sink instead of a device.
    output: Option<Output>,
    /// The chain's volume, shared with the output's chain or the emit chain as built.
    volume: Volume,
    queue: Queue,
    changed: UnboundedSender<()>,
}

/// What one player is fed, all at the device's rate already, so a pause or a clear acts on it at
/// once. A packet at another rate goes through the resampler, and one at the device's rate goes in
/// as it is.
struct Queue {
    /// The device player, or the emit sink no device plays through.
    target: Target,
    /// Where every chunk appended to `target` publishes its format.
    format: PublishedFormat,
    /// The rate the device runs at.
    rate: u32,
    cue: Cue,
    /// Chunks appended and not yet played out or retired.
    live: Arc<AtomicUsize>,
    spares: Spares,
    /// ardftsrc at its good preset, for every packet that is not at the device's rate.
    resampler: RealtimeResampler,
    /// The cue generation the audio the resampler holds belongs to.
    generation: u32,
    /// Whether the player runs while the output is paused, only to let retired chunks out.
    draining: bool,
}

impl Paced {
    /// Claims the output device, paused until the caller starts it.
    pub fn open(cue: Cue, chain: Chain, changed: UnboundedSender<()>) -> Result<Self> {
        let volume = chain.volume.clone();
        let output = Output::open(chain, changed.clone())?;
        output.sink().pause();
        let queue = Queue::new(
            output.sink().clone(),
            output.format().clone(),
            output.rate(),
            cue,
        );
        Ok(Self {
            output: Some(output),
            volume,
            queue,
            changed,
        })
    }

    /// Feeds an [`Emit`] sink instead of a device, paused until the caller starts it. The chain
    /// runs exactly as it does for a device, so the sink hears the equalizer, the volume and
    /// the meter each engine already maintains, and a cue clear retires queued audio unwritten.
    pub fn open_emit(
        cue: Cue,
        chain: Chain,
        changed: UnboundedSender<()>,
        emit: Box<dyn Emit>,
    ) -> Self {
        let volume = chain.volume.clone();
        let queue = Queue::new_emit(chain, cue, emit);
        Self {
            output: None,
            volume,
            queue,
            changed,
        }
    }

    pub fn play(&mut self) -> Result<(), Gone> {
        match &self.output {
            Some(output) if output.failed() => return Err(self.disconnected()),
            Some(output) => {
                self.queue.draining = false;
                output.play();
                // a stream that paused on a device the system no longer plays on retires as it wakes
                if output.failed() {
                    return Err(self.disconnected());
                }
            }
            None => {
                if self.queue.emit_failed() {
                    return Err(self.disconnected());
                }
                self.queue.emit_play();
            }
        }
        Ok(())
    }

    /// Holds the output silent until `play`. After a clear nothing queued can sound any more, so
    /// the player runs on to let the retired chunks out, and its chain idles rather than
    /// filtering the silence of a paused player for as long as another engine plays. The first
    /// chunk queued after that pauses the player again. An emit sink simply stops being
    /// written to, and what a clear retired is dropped when it next drains.
    pub fn pause(&mut self) {
        match &self.output {
            Some(output) => match self.queue.cue.cleared() {
                true => {
                    output.rest();
                    self.queue.drain();
                }
                false => output.pause(),
            },
            None => self.queue.emit_pause(),
        }
    }

    pub fn set_volume(&self, gain: f32) {
        match &self.output {
            Some(output) => output.set_volume(gain),
            None => self.volume.set(gain),
        }
    }

    /// Services an emit sink, which no device thread drains or watches the way a device's
    /// stream does: writes what is queued while it has room, so audio left pending when it
    /// filled is resumed without waiting for another packet. A sink that has failed is a lost
    /// output, reported even while paused or full, when no write or play would notice it. A
    /// device queue needs neither, and its loss is reported by the stream itself.
    pub fn service(&mut self) -> Result<(), Gone> {
        if self.output.is_some() {
            return Ok(());
        }
        self.queue.drain_emit();
        match self.queue.emit_failed() {
            true => Err(self.disconnected()),
            false => Ok(()),
        }
    }

    /// An empty sample buffer with room for `wanted` samples, for the next packet. It is one
    /// that has played out when there is one, so filling the queue in step with the output
    /// allocates nothing.
    pub fn buffer(&self, wanted: usize) -> Vec<f32> {
        self.queue.spares.take(wanted)
    }

    /// Queues one packet. A packet the cue refuses is dropped, so a decoder that has been
    /// retired makes no sound while it winds down. This never blocks: a caller with nothing
    /// else to do waits through `drain`, one with commands to answer waits through `full`.
    ///
    /// Returns how many samples, at the device's rate, it added to the queue. Resampling holds
    /// some audio back until more is written or `flush` lets it out, so that is not always the
    /// packet's length.
    pub fn write(&mut self, packet: Packet) -> Result<usize, Gone> {
        if self.output.as_ref().is_some_and(|output| output.failed()) || self.queue.emit_failed() {
            return Err(self.disconnected());
        }
        Ok(self.queue.write(packet))
    }

    /// Whether the queue holds all it should, so the next packet can wait.
    pub fn full(&self) -> bool {
        self.queue.full()
    }

    /// Flush the resampler. This ends the stream, so it is for when nothing follows: the end of
    /// the queue, or a writer that stops.
    pub fn flush(&mut self) -> usize {
        let born = self.queue.cue.generation();
        self.queue.flush(born)
    }

    /// Samples already written that the resampler has yet to queue, at the device's rate. Added
    /// to what the writes returned, it is where the next write starts, to within a frame.
    pub fn held_back(&self) -> usize {
        self.queue.held_back()
    }

    /// The rate the device runs at, or the emit sink runs at. A packet at any other rate is
    /// resampled before it is heard.
    pub fn rate(&self) -> u32 {
        self.output
            .as_ref()
            .map_or_else(|| self.queue.rate, |output| output.rate())
    }

    /// Has a direct output run at the rate a track made at `rate` Hz plays best at, as the track
    /// starts being heard, when following each track's rate is on. Every packet is resampled to
    /// the device's rate either way, so a device that refuses, or a shared one, changes nothing.
    /// An emit sink runs at one rate throughout, so there is nothing to follow.
    pub fn follow_rate(&self, rate: u32) {
        if self.output.is_some() {
            output::follow_track_rate(rate);
        }
    }

    /// The short wait between looks at the queue, for a writer that has to see the moment a
    /// given sample is heard, as at a gapless join.
    pub const fn poll() -> Duration {
        DRAIN_POLL
    }

    /// Tells the engine the output is gone.
    pub fn disconnected(&self) -> Gone {
        self.changed.send(()).ok();
        Gone
    }
}

/// A resampler between two rates that start equal: the input format is a placeholder, each
/// packet starts a span in its own, so the config is valid at any non-zero rate from the start.
fn resampler_at(rate: u32) -> RealtimeResampler {
    let config = ardftsrc::PRESET_GOOD
        .with_input_rate(rate as usize)
        .with_output_rate(rate as usize)
        .with_channels(2);
    RealtimeResampler::new(config)
        .expect("PRESET_GOOD at a non-zero rate, in stereo, is a valid config")
}

impl Queue {
    /// A queue for `player`, whose chunks publish into `format`, on a device that runs at `rate`.
    fn new(player: Arc<rodio::Player>, format: PublishedFormat, rate: u32, cue: Cue) -> Self {
        let generation = cue.generation.load(Ordering::Relaxed);
        Self {
            target: Target::Player(player),
            format,
            rate,
            cue,
            live: Arc::default(),
            spares: Spares::new(),
            resampler: resampler_at(rate),
            generation,
            draining: false,
        }
    }

    /// A queue for an emit sink that runs at the sink's rate, its chunks publishing into a
    /// format of their own and heard through `chain` only when the sink is playing.
    fn new_emit(chain: Chain, cue: Cue, sink: Box<dyn Emit>) -> Self {
        let format = PublishedFormat::default();
        let rate = sink.rate();
        let generation = cue.generation.load(Ordering::Relaxed);
        let source = ChunkSource::new();
        let chained = chain.apply(source.clone(), format.clone(), rate, false);
        Self {
            target: Target::Emit(Box::new(EmitTarget {
                sink,
                source,
                chain: chained,
                playing: false,
            })),
            format,
            rate,
            cue,
            live: Arc::default(),
            spares: Spares::new(),
            resampler: resampler_at(rate),
            generation,
            draining: false,
        }
    }

    /// Lets the player run while the output is paused, so the chunks a clear retired play out
    /// and the chain idles. The next chunk appended pauses it again, to wait for `play`.
    fn drain(&mut self) {
        if let Target::Player(player) = &self.target {
            player.play();
            self.draining = true;
        }
    }

    /// Whether an emit sink has failed, which a player queue never reports on its own.
    fn emit_failed(&self) -> bool {
        matches!(&self.target, Target::Emit(target) if target.sink.failed())
    }

    /// Starts writing to an emit sink, and writes what is already queued.
    fn emit_play(&mut self) {
        if let Target::Emit(target) = &mut self.target {
            target.playing = true;
            target.sink.play();
        }
        self.drain_emit();
    }

    /// Stops writing to an emit sink until `emit_play`.
    fn emit_pause(&mut self) {
        if let Target::Emit(target) = &mut self.target {
            target.playing = false;
            target.sink.pause();
        }
    }

    /// Writes what the chain hears next to an emit sink, a chunk at a time so every write
    /// carries one format, until the queue is dry or the sink is full.
    fn drain_emit(&mut self) {
        loop {
            let Target::Emit(target) = &mut self.target else {
                return;
            };
            if !target.playing || target.sink.full() || target.sink.failed() {
                return;
            }
            let Some((channels, rate, left)) = target.source.front() else {
                return;
            };
            let mut batch: Vec<f32> = Vec::with_capacity(left.min(8192));
            while batch.len() < left.min(8192) {
                match target.chain.next() {
                    Some(sample) => batch.push(sample),
                    None => break,
                }
            }
            if batch.is_empty() {
                return;
            }
            target.sink.write(&batch, channels, rate);
        }
    }

    /// `Paced::write` past the check on the output.
    fn write(&mut self, packet: Packet) -> usize {
        let Some(born) = self.cue.admit() else {
            self.spares.keep(packet.samples);
            return 0;
        };

        self.forget_cleared(born);
        let device = self.rate;
        let rate = packet.rate.get();
        if rate == device {
            // What the resampler holds of another rate goes first, as the span this packet
            // would have started lets it out, and then the packet itself, as it is.
            let tail = self.flush(born);
            return tail + self.append(packet, born);
        }
        let resampler = &mut self.resampler;
        let channels = usize::from(packet.channels.get());

        // pieces about as long as the packet, so a resampled queue paces like the packets did
        let frames = packet.samples.len() / channels;
        let piece = (frames as u64 * u64::from(device)).div_ceil(u64::from(rate)) as usize;
        let written = resampler.write_span(
            rate as usize,
            channels,
            packet.samples.iter().map(|&sample| f64::from(sample)),
        );
        // the resampler has copied what it needs, so the buffer goes round for the next packet
        self.spares.keep(packet.samples);
        if let Err(error) = written {
            log::error!("sink: cannot resample a packet: {error}");
            resampler.reset();
            return 0;
        }
        self.queue_ready(piece, born)
    }

    fn full(&self) -> bool {
        self.live.load(Ordering::Relaxed) > QUEUED_CHUNKS
            || matches!(&self.target, Target::Emit(target) if target.sink.full())
    }

    /// `Paced::flush`, for audio written in cue generation `born`.
    fn flush(&mut self, born: u32) -> usize {
        self.forget_cleared(born);
        let resampler = &mut self.resampler;
        if resampler.is_empty() {
            return 0;
        }
        if self.cue.cleared() {
            resampler.reset();
            return 0;
        }
        if let Err(error) = resampler.finalize() {
            log::error!("sink: cannot flush the resampler: {error}");
            resampler.reset();
            return 0;
        }
        self.queue_ready(TAIL_FRAMES, born)
    }

    fn held_back(&self) -> usize {
        self.resampler.samples_outstanding()
    }

    /// Queues what the resampler has ready in pieces of `frames` frames, as audio of cue
    /// generation `born`, and returns how many samples that added. A partial piece waits for the
    /// next write (except the tail of a span, which is queued as it is).
    fn queue_ready(&mut self, frames: usize, born: u32) -> usize {
        let mut queued = 0;
        loop {
            let Some(span) = self.resampler.read_span(frames) else {
                return queued;
            };
            let (channels, rate) = (span.channels() as u16, span.sample_rate() as u32);
            let mut samples = self.spares.take(span.len());
            samples.extend(span.map(|sample| sample as f32));
            let Some(packet) = packet(samples, channels, rate) else {
                continue;
            };
            queued += self.append(packet, born);
        }
    }

    /// Puts `packet` on the player as one chunk of cue generation `born`, and returns how many
    /// samples it holds. An emit queue holds the chunk for its chain and writes what the chain
    /// hears straight away, unless the sink is paused or full.
    fn append(&mut self, packet: Packet, born: u32) -> usize {
        let queued = packet.samples.len();
        if queued == 0 {
            self.spares.keep(packet.samples);
            return 0;
        }
        let chunk = Chunk::new(
            packet,
            born,
            &self.format,
            &self.cue,
            &self.live,
            &self.spares,
        );
        let draining = std::mem::take(&mut self.draining);
        match &mut self.target {
            Target::Player(player) => {
                if draining {
                    player.pause();
                }
                player.append(chunk);
            }
            Target::Emit(target) => target.source.push(chunk),
        }
        if matches!(&self.target, Target::Emit(target) if target.playing) {
            self.drain_emit();
        }
        queued
    }

    /// Drops what the resampler holds once audio of another cue generation, `born`, is written,
    /// since what it holds is then the old position, which is not heard. It goes by the write's
    /// own generation, so a write a clear overtakes leaves its audio to the next one to drop.
    fn forget_cleared(&mut self, born: u32) {
        if born == self.generation {
            return;
        }
        self.generation = born;
        self.resampler.reset();
    }
}

/// Waits for an output device to come back and then tells `notify`, which the engine takes the
/// way it takes the device changing: it reopens the output and reloads where it was.
/// This is what an engine that could not open a device at all waits on. A machine whose only
/// device has gone, a Bluetooth headset that dropped its link, has nothing to reopen on and
/// nothing else asks the system again, so without the watch playback stays silent until the app
/// restarts. The watch ends when the engine listening on `notify` is gone, so the caller has to
/// keep that engine alive while it waits, and an engine's audio thread does that by staying up.
///
/// A device that is present is not enough: ALSA always names a default one, and without the
/// sound server's plugin it never opens. Reporting it anyway would restart the engine every poll,
/// so the watch waits until a stream actually opens.
pub fn watch_for_output(notify: UnboundedSender<()>) {
    std::thread::spawn(move || {
        while !notify.is_closed() {
            std::thread::sleep(WATCH_POLL);
            if !output::output_openable() {
                continue;
            }
            log::info!("sink: an output device is available again, reopening");
            notify.send(()).ok();
            return;
        }
    });
}

/// A packet of interleaved samples at one rate, ready for the queue. It takes the buffer over
/// rather than copying it, so a buffer from [`Paced::buffer`] goes round without allocating.
pub fn packet(samples: Vec<f32>, channels: u16, rate: u32) -> Option<Packet> {
    Some(Packet {
        samples,
        channels: NonZero::new(channels)?,
        rate: NonZero::new(rate)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{Meter, Volume};
    use crate::equalizer::{Curve, EqualizerWriter};
    use crate::spectrum::{Analyzer, Spectrum};

    /// Every write an emit sink was handed, with the format it was handed at.
    type Written = Arc<Mutex<Vec<(Vec<f32>, u16, u32)>>>;

    /// An emit sink that only remembers, at the rate it is handed everything.
    struct Remember {
        written: Written,
    }

    impl Emit for Remember {
        fn rate(&self) -> u32 {
            48_000
        }

        fn write(&mut self, samples: &[f32], channels: u16, rate: u32) {
            self.written
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((samples.to_vec(), channels, rate));
        }
    }

    /// An emit queue writes nothing while paused, and on `play` writes what was queued through
    /// the chain unchanged at unity gain, at the sink's rate and the packet's channels.
    #[test]
    fn an_emit_sink_hears_the_chain_only_while_playing() {
        let (cue, _) = Cue::new();
        let (changed, _) = unbounded_channel();
        let written: Written = Arc::default();
        let chain = Chain {
            volume: Volume::new(1.0),
            equalizer: EqualizerWriter::new(false, Curve::bands(&[])).reader(),
            spectrum: Spectrum::new(),
            meter: Meter::default(),
            analyzer: Analyzer::default(),
        };
        let mut paced = Paced::open_emit(
            cue,
            chain,
            changed,
            Box::new(Remember {
                written: written.clone(),
            }),
        );
        let tone: Vec<f32> = (0..512).flat_map(|i| [i as f32 * 0.001, 0.]).collect();
        paced
            .write(packet(tone.clone(), 2, 48_000).unwrap())
            .unwrap();
        assert!(written.lock().unwrap().is_empty());

        paced.play().unwrap();
        let heard = written.lock().unwrap();
        let joined: Vec<f32> = heard
            .iter()
            .flat_map(|(samples, _, _)| samples.clone())
            .collect();
        assert_eq!(joined, tone);
        assert!(
            heard
                .iter()
                .all(|(_, channels, rate)| *channels == 2 && *rate == 48_000)
        );
    }

    /// A chain at unity gain with the equalizer off, as a device would hear it unchanged.
    fn unity_chain() -> Chain {
        Chain {
            volume: Volume::new(1.0),
            equalizer: EqualizerWriter::new(false, Curve::bands(&[])).reader(),
            spectrum: Spectrum::new(),
            meter: Meter::default(),
            analyzer: Analyzer::default(),
        }
    }

    /// An emit sink that fills on its first write and stays full until it is unbarred, unless
    /// the barring was given up first.
    struct Gated {
        written: Written,
        barred: Arc<std::sync::atomic::AtomicBool>,
        armed: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Emit for Gated {
        fn rate(&self) -> u32 {
            48_000
        }

        fn full(&self) -> bool {
            self.barred.load(Ordering::SeqCst)
        }

        fn write(&mut self, samples: &[f32], channels: u16, rate: u32) {
            self.written
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((samples.to_vec(), channels, rate));
            if self.armed.load(Ordering::SeqCst) {
                self.barred.store(true, Ordering::SeqCst);
            }
        }
    }

    /// Pending samples a full sink left behind are written in full once it has room again and
    /// the queue is serviced, with no further packet written in between.
    #[test]
    fn a_full_emit_sink_resumes_its_pending_samples_on_service() {
        let (cue, _) = Cue::new();
        let (changed, _) = unbounded_channel();
        let written: Written = Arc::default();
        let barred = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut paced = Paced::open_emit(
            cue,
            unity_chain(),
            changed,
            Box::new(Gated {
                written: written.clone(),
                barred: barred.clone(),
                armed: armed.clone(),
            }),
        );
        let tone: Vec<f32> = (0..24_576).map(|i| (i % 977) as f32 * 0.001).collect();
        paced
            .write(packet(tone.clone(), 2, 48_000).unwrap())
            .unwrap();
        paced.play().unwrap();
        let heard: usize = written
            .lock()
            .unwrap()
            .iter()
            .map(|(samples, _, _)| samples.len())
            .sum();
        assert_eq!(
            heard, 8192,
            "only the first batch fits before the sink fills"
        );

        armed.store(false, Ordering::SeqCst);
        barred.store(false, Ordering::SeqCst);
        paced.service().unwrap();
        let heard = written.lock().unwrap();
        let joined: Vec<f32> = heard
            .iter()
            .flat_map(|(samples, _, _)| samples.clone())
            .collect();
        assert_eq!(joined, tone);
    }

    /// An emit sink that remembers its writes and can be failed on demand.
    struct Dead {
        written: Written,
        failed: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Emit for Dead {
        fn rate(&self) -> u32 {
            48_000
        }

        fn write(&mut self, samples: &[f32], channels: u16, rate: u32) {
            self.written
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((samples.to_vec(), channels, rate));
        }

        fn failed(&self) -> bool {
            self.failed.load(Ordering::SeqCst)
        }
    }

    /// A sink that fails while paused is reported by servicing the queue, before any play or
    /// write would notice, and the loss is announced on the changed channel as a lost output.
    #[test]
    fn a_failed_emit_sink_is_reported_while_paused() {
        let (cue, _) = Cue::new();
        let (changed, mut lost) = unbounded_channel();
        let written: Written = Arc::default();
        let failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut paced = Paced::open_emit(
            cue,
            unity_chain(),
            changed,
            Box::new(Dead {
                written: written.clone(),
                failed: failed.clone(),
            }),
        );
        paced
            .write(packet(vec![0.25; 512], 2, 48_000).unwrap())
            .unwrap();
        paced.service().unwrap();
        assert!(
            written.lock().unwrap().is_empty(),
            "nothing writes while paused"
        );

        failed.store(true, Ordering::SeqCst);
        assert!(paced.service().is_err());
        assert!(
            lost.try_recv().is_ok(),
            "the loss is announced as a lost output"
        );
        assert!(written.lock().unwrap().is_empty());
    }

    /// A stereo track comes out the same whichever way the mono one before it stopped: on its
    /// own, or cut short by a skip with more of its packets still queued. A sample counted into
    /// the wrong frame carries the mono track's filter state into the stereo one.
    #[test]
    fn a_new_track_starts_on_a_fresh_frame() {
        let (cue, _) = Cue::new();
        let (live, spares) = (Arc::default(), Spares::new());
        let append =
            |player: &rodio::Player, format: &PublishedFormat, samples: &[f32], channels| {
                let packet = packet(samples.to_vec(), channels, 48_000).unwrap();
                player.append(Chunk::new(
                    packet,
                    cue.generation(),
                    format,
                    &cue,
                    &live,
                    &spares,
                ));
            };
        let tone = |i: usize| (i as f32 * 0.05).sin();
        let mono: Vec<f32> = (0..256).map(tone).collect();
        let stereo: Vec<f32> = (1..1_025).flat_map(|i| [tone(i), 0.]).collect();

        let (player, chain, format) = open();
        append(&player, &format, &stereo, 2);
        let alone: Vec<f32> = chain.take(stereo.len()).collect();

        let (player, chain, format) = open();
        append(&player, &format, &mono[..3], 1);
        append(&player, &format, &stereo, 2);
        let ended: Vec<f32> = chain.skip(3).take(stereo.len()).collect();

        let (player, mut chain, format) = open();
        for _ in 0..3 {
            append(&player, &format, &mono, 1);
        }
        chain.by_ref().take(32).for_each(drop);
        cue.clear();
        append(&player, &format, &stereo, 2);
        let skipped: Vec<f32> = chain.take(stereo.len()).collect();

        for (case, heard) in [("ended", ended), ("skipped", skipped)] {
            assert!(
                heard == alone,
                "{case}: {:?} for {:?}",
                &heard[..6],
                &alone[..6]
            );
        }
    }

    /// A track armed while the output is paused stays silent until it plays, even though the
    /// player runs on to let out what the clear retired, as it does while another output keeps
    /// the shared stream pulling.
    #[test]
    fn a_track_armed_while_paused_waits_for_play() {
        let (cue, _) = Cue::new();
        let (player, mut chain, format) = open();
        let player = Arc::new(player);
        let mut queue = Queue::new(player.clone(), format, 48_000, cue.clone());
        cue.clear();
        queue.drain();
        cue.arm();
        let tone: Vec<f32> = (1..=512)
            .flat_map(|i| [(i as f32 * 0.05).sin(); 2])
            .collect();
        queue.write(packet(tone, 2, 48_000).unwrap());

        let paused: Vec<f32> = chain.by_ref().take(256).collect();
        assert!(
            paused.iter().all(|sample| *sample == 0.),
            "heard {:?} while paused",
            &paused[..6]
        );
        player.play();
        assert!(chain.take(256).any(|sample| sample != 0.));
    }

    /// A player and the chain its queue plays through, as an output opens them.
    fn open() -> (rodio::Player, impl Iterator<Item = f32>, PublishedFormat) {
        let (player, queue) = rodio::Player::new();
        let format = PublishedFormat::default();
        let writer = EqualizerWriter::new(true, false, Curve::bands(&[12.; 10]));
        let chain = Chain {
            volume: Volume::new(0.5),
            equalizer: writer.reader(),
            spectrum: Spectrum::new(),
            meter: Meter::default(),
            analyzer: Analyzer::default(),
        };
        (
            player,
            chain.apply(queue, format.clone(), 48_000, false),
            format,
        )
    }
}
