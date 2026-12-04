//! The output queue every engine feeds. A decoder runs on its own thread and hands finished
//! samples to `Paced`, which appends them to the shared rodio output and blocks the writer once
//! enough is queued. Nothing here decodes or reaches the network, so the audio thread never
//! waits on either.

use std::num::NonZero;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Result;
use ardftsrc::RealtimeResampler;
use rodio::{ChannelCount, SampleRate, Source};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::audio::{Chain, PublishedFormat};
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

/// One packet in the output queue. It ends as soon as the cue moves on a generation, and counts
/// itself out of `live` as it ends or drops, whichever comes first, so `live` is the number still
/// to play. The last one out clears the published format, so the chain idles until the next one
/// starts. Its buffer goes back to the spares when it drops.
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
            self.format.publish(self.rate, self.channels);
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

/// The shared rodio output with a paced queue in front of it. A write blocks once enough is
/// queued, which keeps a decoder in step with playback. A write on an output that has to reopen
/// reports it gone; the output also says so on `changed` itself, playing or not.
pub struct Paced {
    output: Output,
    queue: Queue,
    changed: UnboundedSender<()>,
}

/// What one player is fed, everything at the device's rate already, so a pause or a clear acts
/// on it at once. A packet at the device's rate goes in as it is, its buffer and all. Any other
/// goes through the resampler, where a change of rate or channels starts a new span, which keeps
/// the order of what is written without a flush.
struct Queue {
    player: Arc<rodio::Player>,
    /// Where every chunk appended to `player` publishes its format.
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
}

impl Paced {
    /// Claims the output device, paused until the caller starts it.
    pub fn open(cue: Cue, chain: Chain, changed: UnboundedSender<()>) -> Result<Self> {
        let output = Output::open(chain, changed.clone())?;
        output.sink().pause();
        let queue = Queue::new(
            output.sink().clone(),
            output.format().clone(),
            output.rate(),
            cue,
        );
        Ok(Self {
            output,
            queue,
            changed,
        })
    }

    pub fn play(&mut self) -> Result<(), Gone> {
        if self.output.failed() {
            return Err(self.disconnected());
        }
        self.output.play();
        // a stream that paused on a device the system no longer plays on retires as it wakes
        if self.output.failed() {
            return Err(self.disconnected());
        }
        Ok(())
    }

    /// Holds the output silent. After a clear nothing queued can sound any more, so the player
    /// runs on to let the retired chunks out, and its chain idles rather than filtering the
    /// silence of a paused player for as long as another engine plays.
    pub fn pause(&self) {
        match self.queue.cue.cleared() {
            true => self.output.stop(),
            false => self.output.pause(),
        }
    }

    pub fn set_volume(&self, gain: f32) {
        self.output.set_volume(gain);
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
        if self.output.failed() {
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

    /// The rate the device runs at. A packet at any other rate is resampled before it is heard.
    pub fn rate(&self) -> u32 {
        self.output.rate()
    }

    /// Has a direct output run at the rate a track made at `rate` Hz plays best at, as the track
    /// starts being heard, when following each track's rate is on. Every packet is resampled to
    /// the device's rate either way, so a device that refuses, or a shared one, changes nothing.
    pub fn follow_rate(&self, rate: u32) {
        output::follow_track_rate(rate);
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

impl Queue {
    /// A queue for `player`, whose chunks publish into `format`, on a device that runs at `rate`.
    fn new(player: Arc<rodio::Player>, format: PublishedFormat, rate: u32, cue: Cue) -> Self {
        // the input format is a placeholder: each packet starts a span in its own
        let config = ardftsrc::PRESET_GOOD
            .with_input_rate(rate as usize)
            .with_output_rate(rate as usize)
            .with_channels(2);
        // rodio refuses a zero rate when the output opens, so the config is always valid
        let resampler = RealtimeResampler::new(config)
            .expect("PRESET_GOOD at the device's non-zero rate, in stereo, is a valid config");
        let generation = cue.generation.load(Ordering::Relaxed);
        Self {
            player,
            format,
            rate,
            cue,
            live: Arc::default(),
            spares: Spares::new(),
            resampler,
            generation,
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
    /// samples it holds.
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
        self.player.append(chunk);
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
    use crate::audio::{METER_HOLD, Meter, Volume};
    use crate::equalizer::{Curve, EqualizerWriter};
    use crate::spectrum::{Analyzer, Spectrum};

    /// A queue on a bare player, on a device at `rate`, and what the player sends on.
    fn queue_at(rate: u32, cue: &Cue) -> (Queue, impl Source) {
        let (player, heard) = rodio::Player::new();
        let queue = Queue::new(
            Arc::new(player),
            PublishedFormat::default(),
            rate,
            cue.clone(),
        );
        (queue, heard)
    }

    /// `frames` frames of a quiet tone in `channels` channels, moving `step` radians a frame.
    fn tone(frames: usize, channels: usize, step: f32) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| std::iter::repeat_n((i as f32 * step).sin() * 0.5, channels))
            .collect()
    }

    fn same_bits(heard: &[f32], sent: &[f32]) -> bool {
        heard.len() == sent.len()
            && heard
                .iter()
                .zip(sent)
                .all(|(heard, sent)| heard.to_bits() == sent.to_bits())
    }

    /// A packet at the device's rate needs no resampler: it is queued as one chunk, its buffer
    /// and all, nothing is held back, and every sample is heard bit for bit.
    #[test]
    fn a_packet_at_the_device_rate_goes_in_as_it_is() {
        let (cue, _written) = Cue::new();
        let (mut queue, heard) = queue_at(48_000, &cue);
        let samples = tone(4_096, 2, 0.01);
        let added = queue.write(packet(samples.clone(), 2, 48_000).unwrap());
        assert_eq!(added, samples.len());
        assert_eq!(queue.held_back(), 0);
        assert_eq!(
            queue.live.load(Ordering::Relaxed),
            1,
            "one chunk for the packet"
        );
        let heard: Vec<f32> = heard.take(samples.len()).collect();
        assert!(same_bits(&heard, &samples));
    }

    /// Where a track at another rate is followed by one at the device's, what the resampler
    /// held of the first is let out ahead of the second, and the second starts exactly where
    /// the count of what was written, with what was held back, said it would: where a gapless
    /// join is placed. Back at another rate, the resampler starts afresh and holds nothing over.
    #[test]
    fn a_change_to_the_device_rate_lets_the_resampled_tail_out_first() {
        let (cue, _written) = Cue::new();
        let (mut queue, mut heard) = queue_at(48_000, &cue);
        let mut written = 0;
        for _ in 0..8 {
            written += queue.write(packet(tone(4_096, 2, 0.003), 2, 44_100).unwrap());
        }
        let held = queue.held_back();
        assert!(held > 0, "the resampler holds some of the first track back");

        // louder than anything resampled from the quiet tone, so it is found where it lands
        let marked: Vec<f32> = (0..4_096).map(|i| 2. + i as f32).collect();
        let added = queue.write(packet(marked.clone(), 2, 48_000).unwrap());
        let tail = added - marked.len();
        assert!(tail.abs_diff(held) <= 2, "{held} held back, {tail} let out");
        assert_eq!(queue.held_back(), 0);
        let out: Vec<f32> = heard.by_ref().take(written + added).collect();
        let first = out.iter().position(|sample| *sample == 2.).unwrap();
        assert_eq!(first, written + tail);
        assert!(first.abs_diff(written + held) <= 2);
        assert!(same_bits(&out[first..], &marked));

        let again = queue.write(packet(tone(4_096, 2, 0.003), 2, 44_100).unwrap());
        let flushed = queue.flush(cue.generation());
        assert!(again + flushed > 0);
        assert_eq!(queue.held_back(), 0);
        let out: Vec<f32> = heard.take(again + flushed).collect();
        assert!(
            out.iter().all(|sample| sample.abs() < 2.),
            "nothing of the second track"
        );
    }

    /// The count of what played, which every position is read from, moves in batches while a
    /// chunk plays and is whole once it ends. A chunk a clear retired adds nothing to the count
    /// of the position the clear went to.
    #[test]
    fn what_played_is_counted_in_batches_and_whole_at_the_end() {
        let (cue, _written) = Cue::new();
        let (mut queue, mut heard) = queue_at(48_000, &cue);
        queue.write(packet(tone(500, 2, 0.01), 2, 48_000).unwrap());
        let mut pull = |samples: usize| heard.by_ref().take(samples).for_each(drop);
        pull(63);
        assert_eq!(cue.played(), 0);
        pull(1);
        assert_eq!(cue.played(), 64);
        pull(1_000 - 64);
        assert_eq!(cue.played(), 960);
        pull(1);
        assert_eq!(
            cue.played(),
            1_000,
            "the chunk ran out and handed in the rest"
        );

        queue.write(packet(tone(500, 2, 0.01), 2, 48_000).unwrap());
        pull(10);
        cue.clear();
        pull(10);
        assert_eq!(cue.played(), 0);
    }

    /// Once its queue runs dry a chain passes the player's silence through untouched and
    /// reports the device's rate, rather than filtering silence at the rate of whatever played
    /// last, and the next chunk starts it as if it were new.
    #[test]
    fn a_chain_idles_once_its_queue_runs_dry() {
        let (cue, _) = Cue::new();
        let (live, spares) = (Arc::default(), Spares::new());
        let music = tone(1_024, 2, 0.05);
        let append = |player: &rodio::Player, format: &PublishedFormat| {
            let packet = packet(music.clone(), 2, 32_000).unwrap();
            player.append(Chunk::new(
                packet,
                cue.generation(),
                format,
                &cue,
                &live,
                &spares,
            ));
        };

        let (player, mut chain, format) = open(Meter::default(), 12.);
        append(&player, &format);
        let first: Vec<f32> = chain.by_ref().take(music.len()).collect();
        assert_eq!(chain.sample_rate().get(), 32_000);
        let silence: Vec<f32> = chain.by_ref().take(64).collect();
        assert_eq!(live.load(Ordering::Relaxed), 0);
        assert!(silence.iter().all(|sample| sample.to_bits() == 0));
        assert_eq!(chain.sample_rate().get(), 48_000, "the device's rate");

        append(&player, &format);
        let again: Vec<f32> = chain.take(music.len()).collect();
        assert!(same_bits(&again, &first), "the chain started afresh");
    }

    /// Each read of the meter has the chain feed it for a while. Nobody reading, it is fed
    /// nothing, and the next read has only what came after the one before.
    #[test]
    fn the_meter_is_fed_only_while_it_is_read() {
        let (cue, _) = Cue::new();
        let (live, spares) = (Arc::default(), Spares::new());
        let meter = Meter::default();
        // flat, so the silence after a loud stretch is silent rather than the filters ringing
        let (player, mut chain, format) = open(meter.clone(), 0.);
        let hold = (METER_HOLD.as_secs_f64() * 48_000.) as usize;
        let append = |samples: Vec<f32>| {
            let packet = packet(samples, 2, 48_000).unwrap();
            player.append(Chunk::new(
                packet,
                cue.generation(),
                &format,
                &cue,
                &live,
                &spares,
            ));
        };
        append(vec![0.5; 2_000]);
        append(vec![0.; (hold + 100) * 2]);
        append(vec![0.5; 4_000]);
        let mut pull = |samples: usize| chain.by_ref().take(samples).for_each(drop);

        pull(1_000);
        assert_eq!(meter.take(), 0., "nobody read it yet");
        pull(1_000);
        assert!(meter.take() > 0., "the read before has it fed");
        pull((hold + 100) * 2 + 1_000);
        assert_eq!(meter.take(), 0., "what came after the hold went unheard");
        pull(1_000);
        assert!(meter.take() > 0.);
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

        let (player, chain, format) = open(Meter::default(), 12.);
        append(&player, &format, &stereo, 2);
        let alone: Vec<f32> = chain.take(stereo.len()).collect();

        let (player, chain, format) = open(Meter::default(), 12.);
        append(&player, &format, &mono[..3], 1);
        append(&player, &format, &stereo, 2);
        let ended: Vec<f32> = chain.skip(3).take(stereo.len()).collect();

        let (player, mut chain, format) = open(Meter::default(), 12.);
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

    /// A player and the chain its queue plays through, as an output opens them on a 48 kHz
    /// device, feeding `meter`, with every band of the equalizer at `gain_db`.
    fn open(meter: Meter, gain_db: f64) -> (rodio::Player, impl Source, PublishedFormat) {
        let (player, queue) = rodio::Player::new();
        let format = PublishedFormat::default();
        let writer = EqualizerWriter::new(true, Curve::bands(&[gain_db; 10]));
        let chain = Chain {
            volume: Volume::new(0.5),
            equalizer: writer.reader(),
            spectrum: Spectrum::new(),
            meter,
            analyzer: Analyzer::default(),
        };
        (
            player,
            chain.apply(queue, format.clone(), 48_000, false),
            format,
        )
    }
}
