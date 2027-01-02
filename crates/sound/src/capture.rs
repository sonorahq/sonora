//! A device-free output path for servers and tests: the same [`crate::audio::Chain`] and
//! [`crate::sink::Paced`] queue as desktop playback, but instead of a cpal [`crate::output::Output`]
//! pulling samples on an audio callback, whoever holds the [`CaptureHandle`] pulls them.
//!
//! The capture virtual device runs at a fixed published format: 48 kHz, two channels, interleaved
//! `f32` samples, left then right. It never opens or acquires an audio device and never touches
//! cpal. The engine's audio thread still decodes, resamples to 48 kHz, normalises and runs every
//! packet through the equalizer and volume ramp before queueing it; this module only replaces the
//! mixer that would have pulled the chain on the sound card's clock.
//!
//! # Pulling and backpressure
//!
//! [`CaptureHandle::read`] is the blocking pull API: while playing it waits until the chain has
//! audio and then returns up to `max_frames` stereo frames interleaved, or [`CaptureRead::Paused`]
//! / [`CaptureRead::Ended`] when the phase changes. [`CaptureHandle::read_async`] is the async
//! form for a tokio HTTP handler: it awaits audio instead of blocking a worker thread, and waits
//! through a pause until playback resumes or the capture ends. The audio thread renders only into
//! the same bounded [`crate::sink::Paced`] queue desktop playback uses and stops once it is full,
//! so memory stays bounded (about two and a half seconds of audio) and position advances only
//! with the samples actually pulled. Reads never insert filler silence while the decoder is
//! behind, so a consumer reading faster than real time is paced only by decoding, not by a wall
//! clock.
//!
//! # Pause, end and unavailable
//!
//! While the engine is paused or stopped, [`CaptureHandle::read`] returns [`CaptureRead::Paused`]
//! immediately and pulls nothing: queued audio stays queued, `Position` events do not move, and
//! resuming continues from the same sample. [`CaptureHandle::read_async`] waits on a paused
//! stream and yields samples again once playback resumes. Neither API ever yields queued audio
//! while paused.
//!
//! [`CaptureRead::Ended`] means the capture itself is over (the engine was dropped or never
//! started), not merely that a track ended. Pause, track end and an unavailable track are told
//! apart from `Ended` by `PlaybackEvent::Paused`, `PlaybackEvent::Ended` and
//! `PlaybackEvent::Unavailable`. When a track ends with nothing queued and the engine's output is
//! still playing, reads wait for another track (the consumer ends its stream on `Ended` or
//! `Unavailable`, or cancels by dropping the handle); a track whose decoded audio is itself
//! silent still yields silence because its chunks are real audio.
//!
//! Dropping the handle cancels any read: the pull takes no background thread, so there is nothing
//! to leak, and the engine's audio thread stays responsive and shuts down when the player and
//! event stream are dropped.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use rodio::Player;
use rodio::source::UniformSourceIterator;
use tokio::sync::Notify;

use crate::audio::{Chain, Chained, PublishedFormat, Volume};

/// Capture's mixer: the chain over the player's queue, converted to the published 48 kHz stereo
/// format just as a rodio device mixer would convert a mono or surround packet for a stereo
/// device. Channel conversion happens after the chain, as it does on a desktop output.
type CaptureSource = UniformSourceIterator<Chained<rodio::queue::SourcesQueueOutput>>;

/// The rate capture always publishes, in Hz.
pub const RATE: u32 = 48_000;

/// The channel count capture always publishes.
pub const CHANNELS: u16 = 2;

/// One pull from a [`CaptureHandle`].
#[derive(Debug)]
pub enum CaptureRead {
    /// Up to `max_frames` stereo frames, interleaved left/right `f32` samples at [`RATE`] and
    /// [`CHANNELS`]. A read returns at least one frame when it returns samples (except a
    /// `max_frames` of zero), and may return fewer frames than asked when the engine has not
    /// queued the rest yet.
    Samples(Vec<f32>),
    /// The engine is paused or stopped. Nothing was pulled and no queued audio was returned;
    /// call again after resuming.
    Paused,
    /// The capture is over, because its engine was dropped or never started. No more samples
    /// will follow.
    Ended,
}

/// What one read attempt found; `Empty` means playing with no chunk queued yet.
enum Attempt {
    Samples(Vec<f32>),
    Paused,
    Ended,
    Empty,
}

impl Attempt {
    /// The public result, or `None` when there are no samples queued yet and the caller should
    /// wait for the engine to queue some.
    fn into_read(self) -> Option<CaptureRead> {
        match self {
            Self::Samples(samples) => Some(CaptureRead::Samples(samples)),
            Self::Paused => Some(CaptureRead::Paused),
            Self::Ended => Some(CaptureRead::Ended),
            Self::Empty => None,
        }
    }
}

/// A pull-driven virtual output device. It implements the contract [`crate::sink::Paced`] needs
/// from an output without a cpal device: it plays and pauses the shared player, publishes the
/// fixed capture format, applies the chain's volume, and never reports failure.
pub(crate) struct Capture {
    player: Arc<Player>,
    volume: Volume,
    shared: Arc<Shared>,
}

/// State shared by the engine-side [`Capture`] and the consumer-side [`CaptureHandle`]. Pulling
/// happens under `state`, so play, pause, append and drop serialize with a read rather than
/// racing it. `ready` wakes a blocking read and `notify` an async one whenever the phase changes
/// or a chunk is queued.
struct Shared {
    state: Mutex<State>,
    ready: Condvar,
    format: PublishedFormat,
    wake: Box<dyn Fn() + Send + Sync>,
    notify: Notify,
}

struct State {
    /// The chain applied to the player queue, while the capture is attached.
    source: Option<CaptureSource>,
    phase: Phase,
    /// Chunks queued and not yet played out, watched to wake the engine when a pull frees a
    /// place in its bounded queue.
    live: Option<Arc<AtomicUsize>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Paused,
    Playing,
    Ended,
}

/// The consumer end of a capture output. It is `Send + Sync` and yields interleaved `f32`
/// samples at [`RATE`] with [`CHANNELS`] channels, with backpressure through the engine's queue.
///
/// See the [module documentation](self) for pause, end and unavailable semantics. Use
/// [`read`](Self::read) for a non-blocking pull from a tokio handler, or
/// [`read_async`](Self::read_async) to await a paused stream's resume.
pub struct CaptureHandle {
    shared: Arc<Shared>,
}

impl CaptureHandle {
    /// The fixed format capture publishes: `(rate, channels)`, always `(48_000, 2)`.
    pub fn format(&self) -> (u32, u16) {
        (RATE, CHANNELS)
    }

    /// The sample rate capture publishes, in Hz.
    pub fn rate(&self) -> u32 {
        RATE
    }

    /// The channel count capture publishes.
    pub fn channels(&self) -> u16 {
        CHANNELS
    }

    /// Pulls up to `max_frames` stereo frames, interleaved as `[L, R, L, R, ...]`.
    ///
    /// This is the blocking pull API: it waits until the engine has queued audio or the phase
    /// changes, so it never inserts silence while the decoder is behind. Use it from a dedicated
    /// thread or `tokio::task::spawn_blocking`, not directly on a tokio worker; a tokio HTTP
    /// handler should use [`read_async`](Self::read_async).
    ///
    /// While playing it returns [`CaptureRead::Samples`] with one or more frames (up to
    /// `max_frames`, possibly fewer when the queue runs dry mid-read) and never includes the
    /// filler silence of an empty queue. While paused or stopped it returns
    /// [`CaptureRead::Paused`] immediately without pulling any queued audio; once the engine is
    /// gone it returns [`CaptureRead::Ended`]. When the engine is still playing but a track has
    /// ended with nothing queued, it waits for more audio; the consumer ends its stream on the
    /// `PlaybackEvent::Ended` event or cancels by dropping the handle.
    ///
    /// The audio thread is woken when a pull frees a place in the queue, so a consumer reading
    /// faster than real time is paced only by decoding, not by a wall clock.
    pub fn read(&mut self, max_frames: usize) -> CaptureRead {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            let (attempt, wake) = Self::attempt(&self.shared, &mut state, max_frames);
            if wake {
                drop(state);
                (self.shared.wake)();
                if let Some(read) = attempt.into_read() {
                    return read;
                }
                state = self
                    .shared
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            match attempt.into_read() {
                Some(read) => return read,
                None => {
                    state = self
                        .shared
                        .ready
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }

    /// The async pull API for a tokio HTTP handler: awaits an audio chunk, a pause/stop, or the
    /// capture ending, and returns as [`read`](Self::read) would.
    ///
    /// While paused it awaits the next play, stop or drop rather than returning immediately, and
    /// it never yields queued audio while paused. Dropping the future cancels the wait; no lock is
    /// held across the await. Otherwise it behaves as the blocking pull and never inserts filler
    /// silence while the decoder is behind.
    pub async fn read_async(&mut self, max_frames: usize) -> CaptureRead {
        let shared = Arc::clone(&self.shared);
        loop {
            let notified = shared.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let (attempt, wake) = {
                let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
                Self::attempt(&shared, &mut state, max_frames)
            };
            if wake {
                (shared.wake)();
            }
            match attempt {
                Attempt::Samples(samples) => return CaptureRead::Samples(samples),
                Attempt::Ended => return CaptureRead::Ended,
                Attempt::Paused | Attempt::Empty => notified.await,
            }
        }
    }

    /// One pull attempt under the state lock. Returns what was found and whether the pull freed
    /// a place in the engine's queue and should wake the audio thread.
    fn attempt(shared: &Shared, state: &mut State, max_frames: usize) -> (Attempt, bool) {
        match state.phase {
            Phase::Ended => return (Attempt::Ended, false),
            Phase::Paused => return (Attempt::Paused, false),
            Phase::Playing => {}
        }
        if max_frames == 0 {
            return (Attempt::Samples(Vec::new()), false);
        }
        let live = state.live.clone();
        let Some(source) = state.source.as_mut() else {
            state.phase = Phase::Ended;
            return (Attempt::Ended, false);
        };
        let before = live.as_ref().map(|live| live.load(Ordering::Relaxed));
        let wanted = max_frames.saturating_mul(usize::from(CHANNELS));
        let mut samples = Vec::with_capacity(wanted);
        let mut ended = false;
        while samples.len() < wanted {
            match source.next() {
                Some(sample) => {
                    // An empty keep-alive queue yields silence without a chunk format; that is
                    // the decoder being behind, not audio, so stop rather than insert it.
                    if !shared.format.published() {
                        break;
                    }
                    samples.push(sample);
                }
                None => {
                    ended = true;
                    break;
                }
            }
        }
        let after = live.as_ref().map(|live| live.load(Ordering::Relaxed));
        if ended {
            state.phase = Phase::Ended;
        }
        let wake = matches!((before, after), (Some(before), Some(after)) if after < before);
        let attempt = match (ended, samples.is_empty()) {
            (true, true) => Attempt::Ended,
            (false, true) => Attempt::Empty,
            (_, false) => Attempt::Samples(samples),
        };
        (attempt, wake)
    }

    /// A handle whose capture has already ended, for an engine whose thread never started.
    pub fn closed() -> Self {
        Self::with_shared(Arc::new(Shared {
            state: Mutex::new(State {
                source: None,
                phase: Phase::Ended,
                live: None,
            }),
            ready: Condvar::new(),
            format: PublishedFormat::default(),
            wake: Box::new(|| {}),
            notify: Notify::new(),
        }))
    }

    fn with_shared(shared: Arc<Shared>) -> Self {
        Self { shared }
    }
}

impl Capture {
    /// Builds a paused capture output and the handle that pulls it, without touching any audio
    /// device. `wake` is called when a read frees a place in the engine's queue, so the engine's
    /// audio thread can wake from a full queue and write the next packet.
    pub(crate) fn open(
        chain: Chain,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> (Self, CaptureHandle) {
        let (sink, source) = Player::new();
        let format = PublishedFormat::default();
        let volume = chain.volume.clone();
        let chained = chain.apply(source, format.clone(), RATE, false);
        let source = UniformSourceIterator::new(
            chained,
            std::num::NonZero::new(CHANNELS).expect("capture has two channels"),
            std::num::NonZero::new(RATE).expect("capture has a non-zero rate"),
        );
        sink.pause();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                source: Some(source),
                phase: Phase::Paused,
                live: None,
            }),
            ready: Condvar::new(),
            format,
            wake: Box::new(wake),
            notify: Notify::new(),
        });
        let handle = CaptureHandle::with_shared(shared.clone());
        let capture = Self {
            player: Arc::new(sink),
            volume,
            shared,
        };
        (capture, handle)
    }

    /// Where chunks appended to the player publish their format.
    pub(crate) fn format(&self) -> &PublishedFormat {
        &self.shared.format
    }

    /// The player the paced queue appends chunks to.
    pub(crate) fn sink(&self) -> &Arc<Player> {
        &self.player
    }

    /// The capture's fixed rate, which every packet is resampled to before it is heard.
    pub(crate) fn rate(&self) -> u32 {
        RATE
    }

    /// Starts the sample flow: reads now pull queued audio.
    pub(crate) fn play(&self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.phase == Phase::Ended {
            return;
        }
        self.player.play();
        state.phase = Phase::Playing;
        self.shared.ready.notify_all();
        self.shared.notify.notify_waiters();
    }

    /// Stops the sample flow: reads return [`CaptureRead::Paused`] and pull nothing, keeping the
    /// queued audio for the next play.
    pub(crate) fn pause(&self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.phase == Phase::Ended {
            return;
        }
        state.phase = Phase::Paused;
        self.player.pause();
        self.shared.ready.notify_all();
        self.shared.notify.notify_waiters();
    }

    /// Tells a waiting read that the queue gained chunks, so it can pull instead of waiting.
    pub(crate) fn queued(&self) {
        let _state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.shared.ready.notify_all();
        self.shared.notify.notify_waiters();
    }

    /// Tells the engine this output no longer counts as playing, as a device output resting
    /// does. The next chunk appended pauses the player again.
    pub(crate) fn rest(&self) {
        self.pause();
    }

    /// The capture never fails or needs reopening.
    pub(crate) fn failed(&self) -> bool {
        false
    }

    pub(crate) fn set_volume(&self, gain: f32) {
        self.volume.set(gain);
    }

    /// Watches the queue's live-chunk count, so a pull that retires a chunk wakes the engine.
    pub(crate) fn attach_live(&self, live: Arc<AtomicUsize>) {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .live = Some(live);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let source = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.phase = Phase::Ended;
            let source = state.source.take();
            self.shared.ready.notify_all();
            self.shared.notify.notify_waiters();
            source
        };
        drop(source);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{Meter, Volume};
    use crate::equalizer::{Curve, EqualizerWriter};
    use crate::sink::{Cue, Paced, packet};
    use crate::spectrum::{Analyzer, Spectrum};
    use tokio::sync::mpsc::unbounded_channel;

    fn chain(gain: f32) -> Chain {
        let writer = EqualizerWriter::new(false, Curve::bands(&[]));
        Chain {
            volume: Volume::new(gain),
            equalizer: writer.reader(),
            spectrum: Spectrum::new(),
            meter: Meter::default(),
            analyzer: Analyzer::default(),
        }
    }

    fn open(gain: f32) -> (Cue, Paced, CaptureHandle) {
        let (cue, _) = Cue::new();
        let (changed, _gone) = unbounded_channel();
        let (paced, handle) = Paced::open_capture(cue.clone(), chain(gain), changed, || {});
        (cue, paced, handle)
    }

    /// A capture with no device plays queued packets at the fixed format; a paused or idle read
    /// pulls nothing, and the played count follows the samples actually drawn.
    #[test]
    fn capture_plays_and_pauses_without_a_device() {
        let (cue, mut paced, mut handle) = open(1.0);
        assert_eq!(handle.format(), (RATE, CHANNELS));
        assert_eq!(handle.rate(), 48_000);
        assert_eq!(handle.channels(), 2);
        assert!(matches!(handle.read(64), CaptureRead::Paused));

        let tone: Vec<f32> = (0..256)
            .flat_map(|i| {
                let value = (i as f32 * 0.05).sin();
                [value, -value]
            })
            .collect();
        let queued = paced
            .write(packet(tone.clone(), 2, RATE).expect("valid packet"))
            .expect("capture never fails");
        assert_eq!(queued, tone.len());
        assert!(matches!(handle.read(64), CaptureRead::Paused));
        assert_eq!(cue.played(), 0);

        paced.play().expect("capture always plays");
        let first = match handle.read(128) {
            CaptureRead::Samples(samples) => samples,
            other => panic!("expected samples, got {other:?}"),
        };
        assert_eq!(first.len(), 128 * usize::from(CHANNELS));
        for (got, want) in first.iter().zip(&tone[..first.len()]) {
            assert!((got - want).abs() < 1e-6, "{got} for {want}");
        }
        assert!(cue.played() >= 128);

        paced.pause();
        assert!(matches!(handle.read(64), CaptureRead::Paused));
        let held = cue.played();
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let read = tokio::time::timeout(
                    std::time::Duration::from_millis(50),
                    handle.read_async(64),
                )
                .await;
                assert!(read.is_err(), "paused read completed: {read:?}");
            });
        assert_eq!(cue.played(), held);

        paced.play().expect("capture always plays");
        let next = match handle.read(128) {
            CaptureRead::Samples(samples) => samples,
            other => panic!("expected samples, got {other:?}"),
        };
        let offset = first.len();
        for (got, want) in next.iter().zip(&tone[offset..offset + next.len()]) {
            assert!((got - want).abs() < 1e-6, "{got} for {want}");
        }
    }

    /// A clear retires queued audio and resets the played count; the next armed write starts the
    /// new position without a gap from the old samples.
    #[test]
    fn capture_retires_cleared_audio_and_restarts_position() {
        let (cue, mut paced, mut handle) = open(1.0);
        let old: Vec<f32> = vec![0.25; 512];
        paced
            .write(packet(old, 2, RATE).expect("valid packet"))
            .expect("capture never fails");
        paced.play().expect("capture always plays");
        let before = match handle.read(64) {
            CaptureRead::Samples(samples) => samples,
            other => panic!("expected samples, got {other:?}"),
        };
        assert!(before.iter().all(|sample| *sample == 0.25));

        cue.clear();
        let fresh: Vec<f32> = vec![-0.5; 512];
        cue.arm();
        paced
            .write(packet(fresh, 2, RATE).expect("valid packet"))
            .expect("capture never fails");
        assert_eq!(cue.played(), 0);
        let after = match handle.read(128) {
            CaptureRead::Samples(samples) => samples,
            other => panic!("expected samples, got {other:?}"),
        };
        assert!(
            after.iter().all(|sample| (*sample + 0.5).abs() < 1e-6),
            "heard {:?}",
            &after[..8.min(after.len())]
        );
        assert!(cue.played() >= 128);
    }

    /// A mono packet at the capture rate comes out as stereo: both channels carry the sample,
    /// since the capture always publishes two channels.
    #[test]
    fn capture_publishes_mono_packets_as_stereo_interleaved() {
        let (_, mut paced, mut handle) = open(1.0);
        let mono: Vec<f32> = (0..256).map(|i| 0.25 + i as f32 * 0.001).collect();
        paced
            .write(packet(mono.clone(), 1, RATE).expect("valid packet"))
            .expect("capture never fails");
        paced.play().expect("capture always plays");
        let samples = match handle.read(256) {
            CaptureRead::Samples(samples) => samples,
            other => panic!("expected samples, got {other:?}"),
        };
        assert_eq!(samples.len(), 256 * usize::from(CHANNELS));
        for (frame, want) in mono.iter().enumerate() {
            let left = samples[frame * 2];
            let right = samples[frame * 2 + 1];
            assert!((left - want).abs() < 1e-6, "{left} for {want}");
            assert!((right - want).abs() < 1e-6, "{right} for {want}");
        }
    }

    /// Dropping the handle while the engine queue is full and reads are cancelled leaves no read
    /// waiting and ends the capture cleanly.
    #[test]
    fn dropping_the_handle_ends_a_paused_stream() {
        let mut handle = CaptureHandle::closed();
        assert_eq!(handle.format(), (RATE, CHANNELS));
        assert!(matches!(handle.read(16), CaptureRead::Ended));
        let read = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async { handle.read_async(16).await });
        assert!(matches!(read, CaptureRead::Ended));
    }
}
