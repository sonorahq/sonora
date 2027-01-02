//! One playback engine, for every provider whose tracks are a file to decode.
//!
//! Two threads share the work: a tokio thread fetches, and one audio thread decodes and feeds
//! [`sound::sink::Paced`]. Neither the audio callback nor the runtime ever waits on the network,
//! so a track starts as soon as its first seconds are in. The engine owns everything that is the
//! same whoever the provider is: the queue of commands, the preload, the gapless join, where a
//! position is reported from, and what a lost output device does.
//!
//! A provider supplies [`Fetch`]: how to get a track and how to open a decoder over it. Spotify
//! decrypts its files as they arrive, Local reads a file from disk, YouTube asks for the file a
//! range at a time, Subsonic hands over a plain response, Deezer decrypts Blowfish stripes as
//! they arrive, Tidal fetches DASH segments one after another, and Apple Music indexes CENC
//! fragments and decrypts each sample through a CDM as the decoder reaches it.
//!
//! Loudness normalisation lives here too. A provider only reports how loud a track is, and the
//! engine decides what gain that earns.

use std::marker::PhantomData;
use std::mem::DropGuard;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, ensure};
use async_trait::async_trait;
use futures::future::BoxFuture;
use music::vault::Shelf;
use music::{
    Ask, Encoding, Fraction, Normalisation, PlaybackConfig, PlaybackEvent, PlaybackEvents,
    PlaybackFactory, Player, TrackId, TrackSignal, Tuning,
};
use sound::audio::{Chain, Volume};
use sound::decode::Decoded;
use sound::sink::{Cue, Paced, packet, watch_for_output};
use sound::spectrum::Spectrum;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

pub use sound::capture::{CaptureHandle, CaptureRead};

/// How often a download reports how far it has got.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// How many frames the decoder hands over at a time. Small enough that a skip is heard at once,
/// large enough that the queue is not rebuilt for every few samples.
const CHUNK: usize = 4096;
/// The level normalisation brings every track to, in LUFS. Spotify and YouTube both play at
/// about this level, so a track sounds as loud here whichever service it came from.
const TARGET_LUFS: f32 = -14.0;
/// The level ReplayGain 2.0 measures its gain against, in LUFS.
const REPLAYGAIN_LUFS: f32 = -18.0;
/// The most normalisation may raise a track, about 12 dB, whatever headroom its peak claims.
const BOOST_CAP: f32 = 4.0;

/// How loud a track is, as its source measured it. The engine compares this with
/// `TARGET_LUFS` to decide the track's gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    /// Integrated loudness in LUFS.
    pub lufs: f32,
    /// The peak as a fraction of full scale, sample or true peak. Without one a quiet track is
    /// never raised, since nothing says how far it can go before it clips.
    pub peak: Option<f32>,
}

impl Loudness {
    /// Reads a ReplayGain gain in dB and its peak, the form that file tags and Subsonic servers
    /// carry.
    pub fn replay_gain(gain_db: f32, peak: Option<f32>) -> Self {
        Self {
            lufs: REPLAYGAIN_LUFS - gain_db,
            peak: peak.filter(|peak| *peak > 0.0),
        }
    }
}

/// What the engine needs from a provider, and all it needs.
///
/// `load` runs on the engine's tokio runtime; `open` runs on the audio thread, where it must
/// not wait on anything but bytes already arriving.
#[async_trait]
pub trait Fetch: Send + Sync + 'static {
    /// What a fetch produced. It is cloned to queue a track behind the one playing and to keep
    /// it for the load that follows, so it should be a handle to a download rather than the
    /// bytes themselves.
    type Loaded: Clone + Send + 'static;

    /// What to call this engine's threads.
    fn name(&self) -> &'static str;

    /// Where this provider keeps tracks, when it keeps any. A provider with a shelf can download
    /// a track without playing it.
    fn shelf(&self) -> Option<&Shelf> {
        None
    }

    /// Whether a track on the shelf plays with no network. A provider that has to license every
    /// play says no, and its downloads only save the fetch.
    fn plays_offline(&self) -> bool {
        true
    }

    /// Fetches a track at `ask`: enough of it to start decoding, not all of it.
    async fn load(&self, id: &TrackId, ask: Ask) -> Result<Self::Loaded>;

    /// How long the track is, when the fetch learned it. The engine announces it so a seek bar
    /// has something to draw before the decoder knows.
    fn length(&self, _loaded: &Self::Loaded) -> Option<Duration> {
        None
    }

    /// How loud the track is, when its source measured it. The engine turns this into the
    /// track's gain when normalisation is on.
    fn loudness(&self, _loaded: &Self::Loaded) -> Option<Loudness> {
        None
    }

    /// How the track is encoded, when the fetch learned it. The signal path shows it.
    fn encoding(&self, _loaded: &Self::Loaded) -> Option<Encoding> {
        None
    }

    /// Whether a failed load means the listener has to sign in. The engine reports that as
    /// gated rather than as the track being unavailable.
    fn gated(&self, _error: &anyhow::Error) -> bool {
        false
    }

    /// Whether the account is signed in but Spotify refused the playback key.
    fn refused(&self, _error: &anyhow::Error) -> bool {
        false
    }

    /// Whether a failed load means the provider refuses the network the app connects from. The
    /// engine reports that as blocked, since every other track would fail the same way.
    fn blocked(&self, _error: &anyhow::Error) -> bool {
        false
    }

    /// What to call the file of a plain download of track `id`, such as its artist and title.
    /// `None` names it after a hash of the id. Only a provider whose shelf keeps plain files
    /// is asked.
    async fn label(&self, _id: &TrackId) -> Option<String> {
        None
    }

    /// Resolves once the whole track has arrived, or its download has ended some other way.
    /// The engine reports it so the next track can be fetched without taking bandwidth from
    /// this one. The default answers at once, which suits a track that is already on disk.
    async fn downloaded(&self, _loaded: &Self::Loaded) {}

    /// Gives up on whatever the track still waits for once the engine stops watching it, which
    /// it does as it stops the track or after the track ended. A decoder blocked on that wait
    /// then returns, so the audio thread can take the stop. The default has nothing to give up.
    fn abandon(&self, _loaded: &Self::Loaded) {}

    /// Whether a track fetched ahead broke before it played and can no longer play in full. The
    /// engine then drops it and fetches the track again when it is wanted, so a failure surfaces
    /// as that load's error instead of a track that ends early. The default never spoils.
    fn spoiled(&self, _loaded: &Self::Loaded) -> bool {
        false
    }

    /// What a live stream says it plays now, as it changes, for a track that names it. Every
    /// track but a radio station answers `None`.
    fn titles(
        &self,
        _loaded: &Self::Loaded,
    ) -> Option<tokio::sync::watch::Receiver<Option<String>>> {
        None
    }

    /// How much of the track has arrived, from 0 to 1, when the fetch can tell. A download shows
    /// it as it goes.
    fn progress(&self, _loaded: &Self::Loaded) -> Option<f32> {
        None
    }

    /// Opens a decoder placed at `at`. `None` means the track cannot be played, which the
    /// engine reports as unavailable.
    fn open(&self, id: &TrackId, loaded: &Self::Loaded, at: Duration) -> Option<Decoded>;

    /// Opens a decoder as near `at` as the download allows and says where it really starts,
    /// which is where the engine reports the position from. The default is [`open`](Self::open)
    /// exactly at `at`. A provider that may have to start earlier than asked overrides this.
    fn open_near(
        &self,
        id: &TrackId,
        loaded: &Self::Loaded,
        at: Duration,
    ) -> Option<(Decoded, Duration)> {
        self.open(id, loaded, at).map(|source| (source, at))
    }

    /// Whether a seek opens a second decoder at the target rather than moving the running one.
    ///
    /// A fragmented stream has no index for a decoder to jump around in: asking one to seek
    /// leaves it producing nothing, which looks exactly like a track that ended.
    fn reopen_to_seek(&self) -> bool {
        false
    }
}

/// A playback factory that starts an engine over a fetch `build` makes for each start. A
/// provider's fetch only reads the vault from the config, since the rest reaches the engine.
pub fn factory<F: Fetch>(
    build: impl Fn(&PlaybackConfig) -> F + Send + Sync + 'static,
) -> Arc<dyn PlaybackFactory> {
    Arc::new(Built(build, PhantomData))
}

/// Starts an engine for `fetch`. The pair it hands back is what a `PlaybackFactory` returns.
pub fn start<F: Fetch>(
    fetch: F,
    config: PlaybackConfig,
) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
    let (commands, command_rx) = unbounded_channel();
    let (events, event_rx) = unbounded_channel();
    let spectrum = Spectrum::new();
    let engine_spectrum = spectrum.clone();
    let name = fetch.name();
    let shelf = fetch.shelf().cloned();
    let offline = fetch.plays_offline();
    let spawned = std::thread::Builder::new()
        .name(format!("{name}-playback"))
        .spawn(move || {
            run(
                Arc::new(fetch),
                config,
                command_rx,
                events,
                engine_spectrum,
                None,
            )
        });
    if let Err(error) = spawned {
        log::error!("playback: cannot spawn the {name} engine thread: {error}");
    }
    (
        Box::new(Handle {
            commands,
            spectrum,
            shelf,
            offline,
        }),
        Box::new(Events(event_rx)),
    )
}

/// Starts a device-free capture engine for `fetch`: the whole playback engine — fetch, decoder,
/// resampling, loudness normalisation, equalizer, gapless joins, seeking and `PlaybackEvent`
/// positions — but with a pull-driven capture output instead of cpal, so no audio device is
/// opened or acquired. The pair plus [`CaptureHandle`] is what a headless server uses.
///
/// The third value yields interleaved `f32` samples at the fixed 48 kHz stereo format through
/// [`CaptureHandle::read`] (blocking pull) or [`CaptureHandle::read_async`] (async pull for a
/// tokio handler). Pressing `pause` or `stop` on the player (or pausing the track) stops the
/// sample flow: [`CaptureHandle::read`] returns [`CaptureRead::Paused`] without yielding any
/// queued audio, [`CaptureHandle::read_async`] waits for the next resume, and positions stop
/// moving until `play`. `PlaybackEvent` values still report `Paused`, `Playing`, `Seeked`, `Ended`
/// and `Unavailable`; `CaptureRead::Ended` only means the capture itself is over (the engine was
/// dropped or never started). Dropping the handle is safe and leaves the engine's thread able to
/// process commands and exit normally.
///
/// The engine renders only into its bounded queue, so a consumer that reads slower than real time
/// applies backpressure and position reports reflect only the samples actually pulled.
pub fn start_capture<F: Fetch>(
    fetch: F,
    config: PlaybackConfig,
) -> (Box<dyn Player>, Box<dyn PlaybackEvents>, CaptureHandle) {
    let (commands, command_rx) = unbounded_channel();
    let (events, event_rx) = unbounded_channel();
    let spectrum = Spectrum::new();
    let engine_spectrum = spectrum.clone();
    let name = fetch.name();
    let shelf = fetch.shelf().cloned();
    let offline = fetch.plays_offline();
    let (setup, ready) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name(format!("{name}-playback"))
        .spawn(move || {
            run(
                Arc::new(fetch),
                config,
                command_rx,
                events,
                engine_spectrum,
                Some(setup),
            )
        });
    if let Err(error) = spawned {
        log::error!("playback: cannot spawn the {name} engine thread: {error}");
    }
    let capture = ready.recv().unwrap_or_else(|_| CaptureHandle::closed());
    (
        Box::new(Handle {
            commands,
            spectrum,
            shelf,
            offline,
        }),
        Box::new(Events(event_rx)),
        capture,
    )
}

/// The factory [`factory`] returns. The marker names the fetch type the builder makes.
struct Built<B, F>(B, PhantomData<fn() -> F>);

impl<B, F> PlaybackFactory for Built<B, F>
where
    B: Fn(&PlaybackConfig) -> F + Send + Sync,
    F: Fetch,
{
    fn start(&self, config: PlaybackConfig) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
        start((self.0)(&config), config)
    }

    fn start_capture(&self, config: PlaybackConfig) -> Option<music::CaptureStart> {
        let (player, events, capture) = start_capture((self.0)(&config), config);
        Some(music::CaptureStart {
            player,
            events,
            samples: Box::new(Captured(capture)),
        })
    }
}

/// Adapts the sound crate's capture handle to the provider-agnostic sample source.
struct Captured(CaptureHandle);

#[async_trait]
impl music::SampleSource for Captured {
    async fn read(&mut self, max_frames: usize) -> music::CaptureRead {
        match self.0.read_async(max_frames).await {
            CaptureRead::Samples(samples) => music::CaptureRead::Samples(samples),
            CaptureRead::Paused => music::CaptureRead::Paused,
            CaptureRead::Ended => music::CaptureRead::Ended,
        }
    }
}

enum Command {
    Load {
        id: TrackId,
        at: Option<Duration>,
        play: bool,
        seamless: bool,
    },
    Preload {
        id: TrackId,
        segue: bool,
    },
    /// Take back the gapless join lined up behind the current track. A join the decoder has
    /// already crossed stays, and the load that follows replaces it.
    Unline,
    Play,
    Pause,
    /// Drop the track and its fetch, so nothing more of it downloads.
    Stop,
    Seek(Duration),
    Gain(f32),
    /// Take new settings. A changed ask drops what was fetched ahead at the old one.
    Retune(Tuning),
    /// Fetch a whole track into the downloads without playing it, and say how that went.
    Download {
        id: TrackId,
        progress: Fraction,
        done: oneshot::Sender<Result<()>>,
    },
    /// Rewrite these downloads as plain files where they are still sealed, and say when that is
    /// done.
    Unseal {
        ids: Vec<TrackId>,
        done: oneshot::Sender<()>,
    },
}

/// What the audio thread is told to do. Everything that touches the network has happened by the
/// time one of these is sent.
enum Job<F: Fetch> {
    /// Decode this track from `at`, dropping whatever was playing.
    Play {
        id: TrackId,
        loaded: F::Loaded,
        at: Duration,
        playing: bool,
    },
    /// Line this track up behind the current one, for a gapless join.
    Queue {
        id: TrackId,
        loaded: F::Loaded,
    },
    /// Drop the track `Queue` lined up, so the current one ends with nothing after it.
    Unqueue,
    /// Drop whatever is decoding and hold the output silent. A load sends this before it waits
    /// on the fetch, so the track being replaced cannot be heard again whatever happens next.
    Stop,
    Resume,
    Pause,
    /// Move within the track being decoded. The bytes are already arriving, so this is local.
    Seek(Duration),
    Gain(f32),
    /// Turn normalisation on or off, for the track decoding now and every one after it.
    Normalise(bool),
    /// A capture consumer pulled samples and freed a place in the full queue. There is no work
    /// to do; it only wakes the audio thread from its wait on a full queue.
    Wake,
}

struct Handle {
    commands: UnboundedSender<Command>,
    spectrum: Spectrum,
    /// Where the provider keeps tracks, which says what is downloaded without asking the
    /// engine thread.
    shelf: Option<Shelf>,
    /// Whether what is on the shelf plays with no network, as [`Fetch::plays_offline`] said.
    offline: bool,
}

impl Player for Handle {
    fn load(&self, track_id: &TrackId, at: Duration, seamless: bool) -> Result<()> {
        self.commands
            .send(Command::Load {
                id: track_id.clone(),
                at: (!at.is_zero()).then_some(at),
                play: true,
                seamless,
            })
            .context("cannot reach the playback engine")
    }

    fn load_paused_at(&self, track_id: &TrackId, at: Duration) -> Result<()> {
        self.commands
            .send(Command::Load {
                id: track_id.clone(),
                at: Some(at),
                play: false,
                seamless: false,
            })
            .context("cannot reach the playback engine")
    }

    fn preload(&self, track_id: &TrackId, segue: bool) -> Result<()> {
        self.commands
            .send(Command::Preload {
                id: track_id.clone(),
                segue,
            })
            .context("cannot reach the playback engine")
    }

    fn unline(&self) {
        self.commands.send(Command::Unline).ok();
    }

    fn play(&self) {
        self.commands.send(Command::Play).ok();
    }

    fn pause(&self) {
        self.commands.send(Command::Pause).ok();
    }

    fn stop(&self) {
        self.commands.send(Command::Stop).ok();
    }

    fn seek(&self, position: Duration) {
        self.commands.send(Command::Seek(position)).ok();
    }

    fn set_gain(&self, gain: f32) {
        self.commands.send(Command::Gain(gain)).ok();
    }

    fn retune(&self, tuning: Tuning) -> bool {
        self.commands.send(Command::Retune(tuning)).is_ok()
    }

    fn spectrum(&self) -> Option<Spectrum> {
        Some(self.spectrum.clone())
    }

    fn download(&self, track_id: &TrackId, progress: Fraction) -> BoxFuture<'static, Result<()>> {
        let (done, answer) = oneshot::channel();
        let sent = match self.shelf {
            Some(_) => self
                .commands
                .send(Command::Download {
                    id: track_id.clone(),
                    progress,
                    done,
                })
                .context("cannot reach the playback engine"),
            None => Err(anyhow!("this provider cannot download")),
        };
        Box::pin(async move {
            sent?;
            answer.await.context("the playback engine stopped")?
        })
    }

    fn downloaded(&self, track_id: &TrackId) -> bool {
        self.shelf
            .as_ref()
            .is_some_and(|shelf| shelf.holds(&track_id.to_string()))
    }

    fn unseal(&self, track_ids: Vec<TrackId>) -> BoxFuture<'static, ()> {
        let (done, answer) = oneshot::channel();
        if self.shelf.as_ref().is_some_and(Shelf::keeps_plain) {
            self.commands
                .send(Command::Unseal {
                    ids: track_ids,
                    done,
                })
                .ok();
        }
        Box::pin(async move {
            answer.await.ok();
        })
    }

    fn plays_offline(&self, track_id: &TrackId) -> bool {
        self.offline
            && self
                .shelf
                .as_ref()
                .is_some_and(|shelf| shelf.may_hold(&track_id.to_string()))
    }

    fn discard(&self, track_id: &TrackId) {
        if let Some(shelf) = &self.shelf {
            shelf.discard(&track_id.to_string());
        }
    }
}

struct Events(UnboundedReceiver<PlaybackEvent>);

#[async_trait]
impl PlaybackEvents for Events {
    async fn next(&mut self) -> Option<PlaybackEvent> {
        self.0.recv().await
    }
}

/// Cancels a fetch or download watch when the engine stops waiting for it.
type AbortOnDrop = DropGuard<tokio::task::AbortHandle, fn(tokio::task::AbortHandle)>;

/// Owns the next track's load and cancels it when it is replaced or the engine ends.
struct Preload {
    id: TrackId,
    request: u64,
    segue: bool,
    _task: AbortOnDrop,
}

impl Preload {
    /// Reuses a pending load of the same track and remembers a later request to queue it.
    /// The sequence must be shared by every preload in an engine.
    fn request(
        slot: &mut Option<Self>,
        sequence: &mut u64,
        id: TrackId,
        segue: bool,
        start: impl FnOnce(u64) -> tokio::task::AbortHandle,
    ) {
        if let Some(pending) = slot.as_mut().filter(|pending| pending.id == id) {
            pending.segue |= segue;
            return;
        }
        *slot = None;
        *sequence += 1;
        *slot = Some(Self {
            id,
            request: *sequence,
            segue,
            _task: abort_on_drop(start(*sequence)),
        });
    }

    /// Accepts only the active request's completion, even if an older request used the same id.
    fn finish(slot: &mut Option<Self>, request: u64) -> Option<bool> {
        let pending = slot.take_if(|pending| pending.request == request)?;
        Some(pending.segue)
    }
}

/// Wraps a task's abort handle so the task is cancelled when the guard is dropped.
fn abort_on_drop(handle: tokio::task::AbortHandle) -> AbortOnDrop {
    DropGuard::new(handle, |handle| handle.abort())
}

/// What the fetch of one track came back with, and whether anything still wants it.
struct Fetched<F: Fetch> {
    epoch: u64,
    id: TrackId,
    preload: Option<u64>,
    result: Result<F::Loaded>,
}

/// What the audio thread did when a track ran out: which one ended, and which one, if any, it
/// went on to decode from the queue. It is sent once the last of the ended track has been
/// heard, since until then a seek still moves within that track. The engine follows this rather
/// than the queue it handed over, because a queued track can arrive after the end it was meant
/// for, or fail to open.
struct Joined {
    ended: TrackId,
    next: Option<TrackId>,
}

/// Moves `current` on to what the audio thread is decoding, as long as the track it reports
/// ending is still the engine's current one. A load since then has already moved on.
fn settle(current: &mut Option<TrackId>, join: Joined) {
    if current.as_ref() == Some(&join.ended) {
        *current = join.next;
    }
}

fn run<F: Fetch>(
    fetch: Arc<F>,
    config: PlaybackConfig,
    commands: UnboundedReceiver<Command>,
    events: UnboundedSender<PlaybackEvent>,
    spectrum: Spectrum,
    capture: Option<std::sync::mpsc::Sender<CaptureHandle>>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            log::error!("playback: cannot build the engine runtime: {error}");
            return;
        }
    };
    runtime.block_on(engine_loop(
        fetch, config, commands, events, spectrum, capture,
    ));
}

async fn engine_loop<F: Fetch>(
    fetch: Arc<F>,
    config: PlaybackConfig,
    mut commands: UnboundedReceiver<Command>,
    events: UnboundedSender<PlaybackEvent>,
    spectrum: Spectrum,
    capture: Option<std::sync::mpsc::Sender<CaptureHandle>>,
) {
    let (cue, mut written) = Cue::new();
    let (changed, mut gone) = unbounded_channel();
    let heard = Heard::default();
    let heard_audio = heard.clone();
    let chain = Chain {
        volume: Volume::new(config.gain),
        equalizer: config.equalizer.clone(),
        spectrum,
        meter: config.meter.clone(),
        analyzer: config.analyzer.clone(),
    };
    let (jobs, job_rx) = channel::<Job<F>>();
    let (joins, mut joined) = unbounded_channel::<Joined>();

    let audio_cue = cue.clone();
    let audio_events = events.clone();
    let audio_fetch = fetch.clone();
    let interval = config.position_interval;
    let normalisation = config.tuning.normalisation;
    // A capture engine opens its pull-driven output here, before the audio thread starts, so
    // the caller can be handed its handle as soon as the engine is running. The holder of the
    // job sender lives only as long as this loop: the wake closure keeps a weak reference, so a
    // capture consumer can wake the audio thread without keeping it alive after the engine stops.
    let (_jobs_wake, output) = match capture {
        Some(setup) => {
            let holder = Arc::new(Mutex::new(Some(jobs.clone())));
            let weak = Arc::downgrade(&holder);
            let wake = move || {
                if let Some(holder) = weak.upgrade()
                    && let Some(jobs) = holder
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .as_ref()
                {
                    jobs.send(Job::Wake).ok();
                }
            };
            let (paced, handle) = Paced::open_capture(cue.clone(), chain, changed.clone(), wake);
            setup.send(handle).ok();
            (Some(holder), Output::Capture(paced))
        }
        None => (None, Output::Device(chain)),
    };
    let spawned = std::thread::Builder::new()
        .name(format!("{}-audio", fetch.name()))
        .spawn(move || {
            sound::output::raise_decoder_priority();
            audio_loop(
                audio_fetch,
                job_rx,
                audio_cue,
                output,
                changed,
                joins,
                audio_events,
                interval,
                normalisation,
                heard_audio,
            )
        });
    if let Err(error) = spawned {
        log::error!("playback: cannot spawn the audio thread: {error}");
        return;
    }

    // what the next admitted write means, held until the audio actually reaches the output
    let mut announcing: Option<PlaybackEvent> = None;
    let mut ask = config.tuning.ask;
    let mut normalise = config.tuning.normalisation;
    let mut epoch = 0u64;
    let mut inflight: Option<AbortOnDrop> = None;
    let mut ahead: Option<(TrackId, F::Loaded)> = None;
    let mut preloading: Option<Preload> = None;
    let mut preload_sequence = 0u64;
    // the track the audio thread is decoding, as far as the engine knows: set by a load, then
    // moved on by the audio thread's own word when a track runs out
    let mut current: Option<TrackId> = None;
    // handed to the audio thread for a gapless join, so a later seamless load knows it started
    let mut segued: Option<TrackId> = None;
    // A segue that arrived before the track it follows had even started decoding. Its `Queue`
    // has to wait for that track's `Play`, which clears whatever was queued behind the last
    // one, or the join is dropped before it can happen.
    let mut waiting: Option<(TrackId, F::Loaded)> = None;
    // whether the listener wants sound. A play or pause during a fetch has to survive it, or
    // pressing play while a track loads would be forgotten by the time it arrives.
    let mut wanted = false;
    // where the track being fetched will open. A seek while it loads moves this rather than the
    // decoder, since the decoder for it does not exist yet.
    let mut hold = Duration::ZERO;
    let (fetched, mut arrivals) = unbounded_channel::<Fetched<F>>();
    // the wait on the current track's download, so the state hears when all of it is in
    let mut watching = None;
    let (downloads, mut downloaded) = unbounded_channel::<TrackId>();

    loop {
        // A join comes first. The app answers the end it reports with a load, and that load has
        // to find the engine already moved on, or it resumes a join that never happened.
        tokio::select! {
            biased;
            join = joined.recv() => {
                // The audio thread has ended. One that lost its output tells `gone` before it
                // returns, but joins are read first, so the closed `joined` is seen before
                // `gone`. Without reading `gone` here the engine would end without telling the
                // state to rebuild it, and playback would stay silent.
                let Some(join) = join else {
                    if gone.try_recv().is_ok() {
                        events.send(PlaybackEvent::OutputChanged { heard: heard.position(&cue) }).ok();
                        return;
                    }
                    break;
                };
                let before = current.clone();
                // A join heard while a load is fetching comes from the decoder that load stopped.
                if inflight.is_none() {
                    // A segue that reached the audio thread after the end was heard never
                    // joined, so a seamless load of it has to start it rather than resume.
                    if current.as_ref() == Some(&join.ended) && join.next != segued {
                        segued = None;
                    }
                    settle(&mut current, join);
                }
                if current != before {
                    watch_ahead(&fetch, &current, &mut ahead, &downloads, &events, &mut watching);
                }
            }
            command = commands.recv() => {
                let Some(command) = command else { break };
                match command {
                    Command::Load { id, at, play, seamless } => {
                        let joined = segued.as_ref() == Some(&id);
                        // Only an engine that is still sounding can be carried on from. A
                        // silenced one holds a track paused where it stopped, and resuming it
                        // would play that track instead of this one. A join lined up while the
                        // current track is still being fetched never happened, since nothing
                        // is decoding yet, so that load starts the joined track afresh.
                        if seamless
                            && wanted
                            && at.is_none()
                            && (current.as_ref() == Some(&id)
                                || (joined && inflight.is_none()))
                        {
                            // already decoding, either still or through a gapless join
                            // the join the audio thread reported already moved the watch on
                            if joined {
                                let before = current.clone();
                                current = segued.take();
                                if current != before {
                                    watch_ahead(&fetch, &current, &mut ahead, &downloads, &events, &mut watching);
                                }
                            }
                            jobs.send(Job::Resume).ok();
                            continue;
                        }
                        segued = None;
                        waiting = None;
                        epoch += 1;
                        preloading = None;
                        inflight = None;
                        cue.clear();
                        // The audio thread is still decoding the track this replaces. Clearing
                        // the queue only silences what is in it; without this the old decoder
                        // keeps running, and anything that arms the cue before the fetch lands
                        // puts it back on the output.
                        jobs.send(Job::Stop).ok();
                        watching = None;
                        current = Some(id.clone());
                        let position = at.unwrap_or_default();
                        hold = position;
                        wanted = play;
                        events.send(PlaybackEvent::Loading {
                            id: Some(id.clone()),
                            at: position,
                        }).ok();
                        announcing = Some(match play {
                            true => PlaybackEvent::Playing { id: Some(id.clone()), at: position },
                            false => PlaybackEvent::Paused { id: Some(id.clone()), at: position },
                        });

                        discard_spoiled(fetch.as_ref(), &mut ahead);
                        let held = ahead
                            .take_if(|(cached, _)| *cached == id)
                            .map(|(_, loaded)| loaded);
                        match held {
                            // Fetched already, so this starts on the next read.
                            Some(loaded) => {
                                announce_length(&events, &id, fetch.length(&loaded));
                                watching = Some(watch(&fetch, &id, &loaded, &downloads, &events));
                                jobs.send(Job::Play {
                                    id,
                                    loaded,
                                    at: position,
                                    playing: wanted,
                                }).ok();
                                announce_paused(&events, wanted, &mut announcing);
                                queue_segue(&jobs, &mut waiting);
                            }
                            None => {
                                ahead = None;
                                inflight = Some(abort_on_drop(spawn(&fetch, id, ask, epoch, None, &fetched)));
                            }
                        }
                    }
                    Command::Preload { id, segue } => {
                        if current.is_none() || current.as_ref() == Some(&id) {
                            continue;
                        }
                        discard_spoiled(fetch.as_ref(), &mut ahead);
                        let held = ahead
                            .as_ref()
                            .filter(|(cached, _)| *cached == id)
                            .map(|(_, loaded)| loaded.clone());
                        match held {
                            // Fetched already, as the next track is once the current one is
                            // all in. A segue only has to line it up.
                            Some(loaded) => {
                                preloading = None;
                                if !segue || segued.as_ref() == Some(&id) {
                                    continue;
                                }
                                segued = Some(id.clone());
                                match inflight.is_some() {
                                    true => waiting = Some((id, loaded)),
                                    false => {
                                        jobs.send(Job::Queue { id, loaded }).ok();
                                    }
                                }
                            }
                            None => {
                                Preload::request(&mut preloading, &mut preload_sequence, id.clone(), segue, |request| {
                                    spawn(&fetch, id, ask, epoch, Some(request), &fetched)
                                });
                            }
                        }
                    }
                    Command::Unline => {
                        segued = None;
                        waiting = None;
                        if let Some(pending) = preloading.as_mut() {
                            pending.segue = false;
                        }
                        jobs.send(Job::Unqueue).ok();
                    }
                    Command::Play => {
                        wanted = true;
                        announcing = announcing.map(playing_now);
                        jobs.send(Job::Resume).ok();
                    }
                    Command::Pause => {
                        wanted = false;
                        announcing = announcing.map(paused_now);
                        jobs.send(Job::Pause).ok();
                    }
                    Command::Stop => {
                        segued = None;
                        waiting = None;
                        epoch += 1;
                        preloading = None;
                        inflight = None;
                        // what was fetched ahead goes with the track, or its download runs on
                        ahead = None;
                        cue.clear();
                        wanted = false;
                        announcing = announcing.map(paused_now);
                        jobs.send(Job::Stop).ok();
                        watching = None;
                        current = None;
                    }
                    Command::Seek(position) => {
                        let Some(id) = current.clone() else { continue };
                        // Nothing is decoding this track while its fetch is out, so there is
                        // nothing to move: what a seek changes is where it will open. Sending
                        // the audio thread a seek here would land on the track this load
                        // replaced, which is the one that still holds a decoder.
                        if inflight.is_some() {
                            hold = position;
                            announcing = announcing.map(|event| moved(event, position));
                            continue;
                        }
                        cue.clear();
                        announcing = Some(PlaybackEvent::Seeked {
                            id: Some(id),
                            at: position,
                        });
                        jobs.send(Job::Seek(position)).ok();
                    }
                    Command::Gain(level) => {
                        jobs.send(Job::Gain(level)).ok();
                    }
                    Command::Retune(tuning) => {
                        if tuning.normalisation != normalise {
                            normalise = tuning.normalisation;
                            jobs.send(Job::Normalise(normalise)).ok();
                        }
                        // The app reloads the current track at the new ask. What was fetched,
                        // is fetching or is lined up is at the old one, so it goes, and a fetch
                        // still out cannot report a failure for the track being reloaded.
                        if tuning.ask != ask {
                            ask = tuning.ask;
                            epoch += 1;
                            inflight = None;
                            ahead = None;
                            preloading = None;
                            segued = None;
                            waiting = None;
                            jobs.send(Job::Unqueue).ok();
                        }
                    }
                    Command::Download { id, progress, done } => {
                        let fetch = fetch.clone();
                        tokio::spawn(async move {
                            done.send(download(&*fetch, &id, ask, &progress).await).ok();
                        });
                    }
                    Command::Unseal { ids, done } => {
                        let fetch = fetch.clone();
                        tokio::spawn(async move {
                            unseal(&*fetch, ids).await;
                            done.send(()).ok();
                        });
                    }
                }
            }
            arrival = arrivals.recv() => {
                let Some(Fetched { epoch: at, id, preload, result }) = arrival else { break };
                if at != epoch {
                    continue;
                }
                let current_load = preload.is_none() && inflight.is_some() && current.as_ref() == Some(&id);
                if current_load {
                    drop(inflight.take().map(DropGuard::dismiss));
                }
                let segue = match current_load {
                    true => false,
                    false => {
                        let Some(requested_segue) = preload.and_then(|request| Preload::finish(&mut preloading, request)) else {
                            continue;
                        };
                        requested_segue
                    }
                };
                let loaded = match result {
                    Ok(loaded) => loaded,
                    Err(error) => {
                        log::warn!("playback: cannot load {}: {error:#}", logged(&id));
                        if current_load {
                            announcing = None;
                            let plan = error.downcast_ref::<music::Unsubscribed>().copied();
                            let refusal = match plan {
                                Some(plan) => PlaybackEvent::Unsubscribed { upgrade: plan.upgrade },
                                None if fetch.refused(&error) => PlaybackEvent::Refused,
                                _ if error.is::<music::Throttled>() => PlaybackEvent::Throttled { id: Some(id) },
                                _ if fetch.gated(&error) => PlaybackEvent::Gated,
                                _ if fetch.blocked(&error) => PlaybackEvent::Blocked,
                                _ => PlaybackEvent::Unavailable {
                                    id: Some(id),
                                    timed_out: music::trouble::timed_out(&format!("{error:#}")),
                                },
                            };
                            events.send(refusal).ok();
                        }
                        continue;
                    }
                };
                if current_load {
                    announce_length(&events, &id, fetch.length(&loaded));
                    watching = Some(watch(&fetch, &id, &loaded, &downloads, &events));
                    jobs.send(Job::Play {
                        id,
                        loaded,
                        at: hold,
                        playing: wanted,
                    }).ok();
                    announce_paused(&events, wanted, &mut announcing);
                    queue_segue(&jobs, &mut waiting);
                    continue;
                }
                if segue {
                    segued = Some(id.clone());
                    let held = (id.clone(), loaded.clone());
                    match inflight.is_some() {
                        // The track this follows has not started decoding yet, and its `Play`
                        // will clear the queue. Hold the join back until then.
                        true => waiting = Some(held),
                        false => {
                            let (id, loaded) = held;
                            jobs.send(Job::Queue { id, loaded }).ok();
                        }
                    }
                }
                ahead = Some((id, loaded));
            }
            heard = written.recv() => {
                if heard.is_none() {
                    break;
                }
                if let Some(event) = announcing.take() {
                    events.send(event).ok();
                }
            }
            done = downloaded.recv() => {
                let Some(id) = done else { break };
                if current.as_ref() == Some(&id) {
                    events.send(PlaybackEvent::Downloaded { id: Some(id) }).ok();
                }
            }
            lost = gone.recv() => {
                if lost.is_some() {
                    events.send(PlaybackEvent::OutputChanged { heard: heard.position(&cue) }).ok();
                }
                return;
            }
        }
    }
}

/// The same announcement, but as a start. A play pressed while the track is still loading has
/// to change what its first audio will be reported as.
fn playing_now(event: PlaybackEvent) -> PlaybackEvent {
    match event {
        PlaybackEvent::Paused { id, at } => PlaybackEvent::Playing { id, at },
        held => held,
    }
}

fn paused_now(event: PlaybackEvent) -> PlaybackEvent {
    match event {
        PlaybackEvent::Playing { id, at } => PlaybackEvent::Paused { id, at },
        held => held,
    }
}

/// The same announcement, at another position. A seek before the track has started decoding
/// moves where it will open, and must leave a paused start paused.
fn moved(event: PlaybackEvent, to: Duration) -> PlaybackEvent {
    match event {
        PlaybackEvent::Playing { id, .. } => PlaybackEvent::Playing { id, at: to },
        PlaybackEvent::Paused { id, .. } => PlaybackEvent::Paused { id, at: to },
        PlaybackEvent::Seeked { id, .. } => PlaybackEvent::Seeked { id, at: to },
        held => held,
    }
}

/// Sends a paused load's announcement as soon as the decoder has the track. The audio thread
/// writes nothing while paused, so waiting for the first write would leave the app in `Loading`
/// until play is pressed.
fn announce_paused(
    events: &UnboundedSender<PlaybackEvent>,
    wanted: bool,
    announcing: &mut Option<PlaybackEvent>,
) {
    if wanted {
        return;
    }
    if let Some(event) = announcing.take() {
        events.send(event).ok();
    }
}

fn announce_length(
    events: &UnboundedSender<PlaybackEvent>,
    id: &TrackId,
    duration: Option<Duration>,
) {
    if let Some(duration) = duration {
        events
            .send(PlaybackEvent::Length {
                id: Some(id.clone()),
                duration,
            })
            .ok();
    }
}

/// How a track id is named in the log. A station's id holds its stream address, which can
/// carry the listener's own token, so it is left out.
fn logged(id: &TrackId) -> String {
    match id.is_station() {
        true => "a radio station".to_owned(),
        false => id.to_string(),
    }
}

/// Waits on the download of `id` and reports it on `downloads` once all of it is in, and passes
/// on what a live stream says it plays as that changes. The handle is aborted when the track
/// stops being current, so a skipped track is not held open, and the fetch then abandons it.
fn watch<F: Fetch>(
    fetch: &Arc<F>,
    id: &TrackId,
    loaded: &F::Loaded,
    downloads: &UnboundedSender<TrackId>,
    events: &UnboundedSender<PlaybackEvent>,
) -> AbortOnDrop {
    let titles = fetch.titles(loaded);
    let (fetch, id, loaded, downloads, events) = (
        fetch.clone(),
        id.clone(),
        loaded.clone(),
        downloads.clone(),
        events.clone(),
    );
    let abandoned = DropGuard::new((fetch.clone(), loaded.clone()), |(fetch, loaded)| {
        fetch.abandon(&loaded)
    });
    let task = tokio::spawn(async move {
        let _abandoned = abandoned;
        let named = id.clone();
        let arrived = async move {
            fetch.downloaded(&loaded).await;
            downloads.send(id).ok();
        };
        let heard = async move {
            let Some(mut titles) = titles else {
                return;
            };
            loop {
                let title = titles.borrow_and_update().clone();
                events
                    .send(PlaybackEvent::Titled {
                        id: Some(named.clone()),
                        title,
                    })
                    .ok();
                if titles.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::join!(arrived, heard);
    });
    abort_on_drop(task.abort_handle())
}

/// After a gapless join, takes the current track's fetch from `ahead` and starts its download
/// watch. If the matching fetch is absent, the state falls back to preloading near the end.
fn watch_ahead<F: Fetch>(
    fetch: &Arc<F>,
    current: &Option<TrackId>,
    ahead: &mut Option<(TrackId, F::Loaded)>,
    downloads: &UnboundedSender<TrackId>,
    events: &UnboundedSender<PlaybackEvent>,
    watching: &mut Option<AbortOnDrop>,
) {
    drop(watching.take());
    *watching = ahead
        .take_if(|(id, _)| Some(&*id) == current.as_ref())
        .map(|(id, loaded)| watch(fetch, &id, &loaded, downloads, events));
}

/// Drops the track fetched ahead when it broke since it arrived, so the next load or preload of
/// it fetches it again.
fn discard_spoiled<F: Fetch>(fetch: &F, ahead: &mut Option<(TrackId, F::Loaded)>) {
    if let Some((id, _)) = ahead.take_if(|(_, loaded)| fetch.spoiled(loaded)) {
        log::debug!(
            "playback: dropping {}, it broke while fetched ahead",
            logged(&id)
        );
    }
}

/// Hands the audio thread a join that was waiting for the track it follows to start.
fn queue_segue<F: Fetch>(
    jobs: &std::sync::mpsc::Sender<Job<F>>,
    waiting: &mut Option<(TrackId, F::Loaded)>,
) {
    if let Some((id, loaded)) = waiting.take() {
        jobs.send(Job::Queue { id, loaded }).ok();
    }
}

/// Runs a cancellable provider load and tags its completion with its epoch and preload request.
fn spawn<F: Fetch>(
    fetch: &Arc<F>,
    id: TrackId,
    ask: Ask,
    epoch: u64,
    preload: Option<u64>,
    fetched: &UnboundedSender<Fetched<F>>,
) -> tokio::task::AbortHandle {
    let fetch = fetch.clone();
    let fetched = fetched.clone();
    tokio::spawn(async move {
        let result = fetch.load(&id, ask).await;
        fetched
            .send(Fetched {
                epoch,
                id,
                preload,
                result,
            })
            .ok();
    })
    .abort_handle()
}

/// The track the audio thread is decoding, and where its samples land in real time.
struct Playing<F: Fetch> {
    /// The track's id, as the provider knows it and the engine's events report it.
    id: TrackId,

    /// Kept so a seek can open a second decoder over the same download.
    loaded: F::Loaded,

    /// The decoder. `Paced` resamples what it decodes to the device's rate.
    source: Decoded,

    /// The number of channels the source has.
    channels: u16,

    /// The source's rate, which its packets are written at.
    rate: u32,

    /// Where in the track decoding started: the open, or the last seek.
    base: Duration,

    /// Samples queued before this track's first one. On a gapless join the one before it is
    /// still being heard, so its own position only starts once the count passes this. The end
    /// of that one may still be in the resampler then, so this counts what it will add too.
    offset: u64,

    /// The track's normalisation gain, applied to every sample as it is decoded. Each track
    /// carries its own, so a gapless join changes it on the first sample of the next one.
    gain: f32,
}

impl<F: Fetch> Playing<F> {
    /// Opens a decoder for one track and reports what it decodes to as a `Signal` event, or
    /// returns `None` when it cannot be played.
    fn open(
        fetch: &F,
        id: &TrackId,
        loaded: F::Loaded,
        at: Duration,
        offset: u64,
        normalise: bool,
        events: &UnboundedSender<PlaybackEvent>,
    ) -> Option<Self> {
        let (source, base) = fetch.open_near(id, &loaded, at)?;
        let gain = normalisation(normalise, fetch.loudness(&loaded));
        let (channels, rate) = (source.channels(), source.sample_rate());
        let playing = Self {
            id: id.clone(),
            channels,
            rate,
            loaded,
            source,
            base,
            offset,
            gain,
        };
        playing.announce(fetch, normalise, events);
        Some(playing)
    }

    /// Reports what this track decodes to and the gain it plays at as a `Signal` event.
    fn announce(&self, fetch: &F, normalise: bool, events: &UnboundedSender<PlaybackEvent>) {
        let track = TrackSignal {
            encoding: fetch.encoding(&self.loaded),
            rate: self.rate,
            channels: self.channels,
            normalisation: match normalise {
                true => Normalisation::Gain(20. * self.gain.log10()),
                false => Normalisation::Off,
            },
            direct: false,
        };
        events
            .send(PlaybackEvent::Signal {
                id: self.id.clone(),
                track,
            })
            .ok();
    }

    /// Where this track's sound is read from, given `rate`, the device's, which is what the queue
    /// counts samples at.
    fn mark(&self, rate: u32) -> Mark {
        Mark {
            id: self.id.clone(),
            channels: self.channels,
            rate,
            base: self.base,
            offset: self.offset,
        }
    }

    /// How many samples `frames` frames of this track hold, across every channel.
    fn samples(&self, frames: usize) -> usize {
        frames * usize::from(self.channels).max(1)
    }

    /// Pulls up to `frames` frames out of the decoder into `samples`, which starts empty.
    /// `None` means the track ended.
    fn take(&mut self, frames: usize, samples: Vec<f32>) -> Option<Vec<f32>> {
        let wanted = self.samples(frames);
        let samples = self.source.take(wanted, self.gain, samples);
        (!samples.is_empty()).then_some(samples)
    }
}

/// The track being heard, which is not always the one being decoded: at the end of a track the
/// decoder has moved on, or stopped, while the queue still holds the last seconds of it.
#[derive(Clone)]
struct Mark {
    id: TrackId,
    channels: u16,
    rate: u32,
    base: Duration,
    offset: u64,
}

impl Mark {
    /// Where the sound is: what the output has drawn from this track, from where it started.
    fn at(&self, cue: &Cue) -> Duration {
        let mine = cue.played().saturating_sub(self.offset);
        let frames = mine / u64::from(self.channels).max(1);
        self.base + Duration::from_secs_f64(frames as f64 / f64::from(self.rate).max(1.0))
    }
}

/// The mark of the track being heard, shared between the audio thread, which moves it, and the
/// engine loop, which reads it when the output is lost to say where playback stood.
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Option<Mark>>>);

impl Heard {
    fn set(&self, mark: Option<Mark>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = mark;
    }

    fn get(&self) -> Option<Mark> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The track being heard and how far into it, from what the output has drawn.
    fn position(&self, cue: &Cue) -> Option<(TrackId, Duration)> {
        let mark = self.get()?;
        Some((mark.id.clone(), mark.at(cue)))
    }
}

/// A track whose last sample is queued but not yet heard. The events for the join wait for it,
/// so one track's end and the next one's start land together, on the sample. The ended track's
/// download is kept so a seek before then can reopen it.
struct Join<F: Fetch> {
    ended: TrackId,
    loaded: F::Loaded,
    next: Option<(TrackId, Option<Duration>)>,
    at: u64,
}

/// The output an audio thread plays through: the shared desktop device it opens itself, or a
/// capture output already opened by the engine loop so its handle could be handed back.
enum Output {
    Device(Chain),
    Capture(Paced),
}

/// Decodes and writes until told otherwise. Every wait here is on the queue draining or on a
/// command, never on the network: the bytes are already arriving in the background.
#[allow(clippy::too_many_arguments)]
fn audio_loop<F: Fetch>(
    fetch: Arc<F>,
    jobs: Receiver<Job<F>>,
    cue: Cue,
    output: Output,
    changed: UnboundedSender<()>,
    joins: UnboundedSender<Joined>,
    events: UnboundedSender<PlaybackEvent>,
    interval: Duration,
    mut normalise: bool,
    heard: Heard,
) {
    let mut paced = match output {
        Output::Capture(paced) => paced,
        Output::Device(chain) => match Paced::open(cue.clone(), chain, changed.clone()) {
            Ok(paced) => paced,
            Err(error) => {
                // Nothing can be decoded without an output, so the thread only holds its channels
                // until the engine is dropped. Returning would close `joins` and end the engine, and
                // the watch below ends with the engine before its first try, so playback would stay
                // silent. A device that would not open once usually opens on the watch's next try.
                log::error!("playback: cannot open audio output: {error:#}");
                watch_for_output(changed);
                while jobs.recv().is_ok() {}
                return;
            }
        },
    };

    let mut current: Option<Playing<F>> = None;
    let mut written = 0u64;
    let mut joining: Option<Join<F>> = None;
    let mut queued: Option<(TrackId, F::Loaded)> = None;
    let mut playing = false;
    let mut reported_at = Instant::now();
    // The job found behind a run of seeks, which goes next.
    let mut stashed: Option<Job<F>> = None;

    loop {
        // anything but decoding means waiting for work rather than spinning: no
        // track, a paused one, or a full queue. A restored track sits paused
        // with an empty queue, which the old condition mistook for decoding.
        let idle = current.is_none() || !playing || paced.full();
        let job = match (stashed.take(), idle) {
            (Some(job), _) => Some(job),
            (None, false) => match jobs.try_recv() {
                Ok(job) => Some(job),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            },
            (None, true) => {
                let rate = current
                    .as_ref()
                    .map_or_else(|| paced.rate(), |held| held.rate);
                let report_in = interval.saturating_sub(reported_at.elapsed());
                let waited = match idle_wait(playing, joining.is_some(), rate, report_in) {
                    Some(timeout) => jobs.recv_timeout(timeout),
                    None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match waited {
                    Ok(job) => Some(job),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        };
        let job = job.map(|job| match job {
            Job::Seek(position) => Job::Seek(latest_seek(&jobs, position, &mut stashed)),
            other => other,
        });

        if let Some(join) = &joining
            && cue.played() >= join.at
        {
            let Join { ended, next, .. } = joining.take().unwrap_or_else(|| unreachable!());
            joins
                .send(Joined {
                    ended: ended.clone(),
                    next: next.as_ref().map(|(id, _)| id.clone()),
                })
                .ok();
            events.send(PlaybackEvent::Ended { id: Some(ended) }).ok();
            heard.set(current.as_ref().map(|held| held.mark(paced.rate())));
            match next {
                Some((id, duration)) => {
                    if let Some(following) = &current {
                        paced.follow_rate(following.rate);
                    }
                    announce_length(&events, &id, duration);
                    events
                        .send(PlaybackEvent::Playing {
                            id: Some(id),
                            at: Duration::ZERO,
                        })
                        .ok();
                }
                None => playing = false,
            }
        }

        // reported from the sound, so it keeps moving while the last seconds play out
        if playing
            && reported_at.elapsed() >= interval
            && !cue.cleared()
            && let Some(mark) = heard.get()
        {
            reported_at = Instant::now();
            events
                .send(PlaybackEvent::Position {
                    id: Some(mark.id.clone()),
                    at: mark.at(&cue),
                })
                .ok();
        }

        if let Some(job) = job {
            match job {
                Job::Play {
                    id,
                    loaded,
                    at,
                    playing: start,
                } => {
                    queued = None;
                    joining = None;
                    written = 0;
                    current = Playing::open(fetch.as_ref(), &id, loaded, at, 0, normalise, &events);
                    heard.set(current.as_ref().map(|held| held.mark(paced.rate())));
                    if let Some(held) = &current {
                        paced.follow_rate(held.rate);
                    }
                    playing = start && current.is_some();
                    match playing {
                        true if paced.play().is_err() => return,
                        true => {}
                        false => paced.pause(),
                    }
                    match current.is_some() {
                        // the next write is the new track, so it is the one worth reporting
                        true => cue.arm(),
                        false => {
                            events
                                .send(PlaybackEvent::Unavailable {
                                    id: Some(id),
                                    timed_out: false,
                                })
                                .ok();
                        }
                    }
                }
                // The decoder already crossed onto this track, which an unline that came too
                // late to stop the join can line up a second time.
                Job::Queue { id, .. } if current.as_ref().is_some_and(|held| held.id == id) => {}
                // The decoder ran out with nothing behind it while the end is still queued, as
                // after a seek into the last seconds. The track lined up late still follows it on
                // the sample, since the join has not been heard yet.
                Job::Queue { id, loaded } => match &mut joining {
                    Some(join)
                        if current.is_none() && join.next.is_none() && !fetch.spoiled(&loaded) =>
                    {
                        let duration = fetch.length(&loaded);
                        current = Playing::open(
                            fetch.as_ref(),
                            &id,
                            loaded,
                            Duration::ZERO,
                            written,
                            normalise,
                            &events,
                        );
                        if current.is_some() {
                            join.next = Some((id, duration));
                        }
                    }
                    _ => queued = Some((id, loaded)),
                },
                Job::Unqueue => queued = None,
                Job::Stop => {
                    current = None;
                    queued = None;
                    joining = None;
                    heard.set(None);
                    written = 0;
                    playing = false;
                    paced.pause();
                }
                Job::Resume => {
                    // A track whose decoder is done still has its end queued, which a pause in
                    // its last seconds holds, so it plays on until the join is heard.
                    playing = current.is_some() || joining.is_some();
                    if playing && paced.play().is_err() {
                        return;
                    }
                    if let Some(mark) = heard.get() {
                        events
                            .send(PlaybackEvent::Playing {
                                id: Some(mark.id.clone()),
                                at: mark.at(&cue),
                            })
                            .ok();
                    }
                }
                Job::Pause => {
                    playing = false;
                    paced.pause();
                    if let Some(mark) = heard.get() {
                        events
                            .send(PlaybackEvent::Paused {
                                id: Some(mark.id.clone()),
                                at: mark.at(&cue),
                            })
                            .ok();
                    }
                }
                Job::Seek(position) if joining.is_some() => {
                    // The decoder has run past the end of the track still being heard, onto the
                    // one queued behind it or onto nothing. The seek is in the heard track, so
                    // that track reopens and the next one goes back in the queue.
                    let Some(join) = joining.take() else { continue };
                    if let Some(next) = current.take() {
                        queued = Some((next.id, next.loaded));
                    }
                    current = Playing::open(
                        fetch.as_ref(),
                        &join.ended,
                        join.loaded,
                        position,
                        0,
                        normalise,
                        &events,
                    );
                    if current.is_none() {
                        log::warn!("playback: cannot seek {}", join.ended);
                        events
                            .send(PlaybackEvent::Unavailable {
                                id: Some(join.ended),
                                timed_out: false,
                            })
                            .ok();
                        continue;
                    }
                    written = 0;
                    heard.set(current.as_ref().map(|held| held.mark(paced.rate())));
                    cue.arm();
                }
                Job::Seek(position) => {
                    let Some(held) = &mut current else { continue };
                    match fetch.reopen_to_seek() {
                        // A second decoder over the same download. Whatever is lined up behind
                        // this track is still what follows it; only the end it was waiting for
                        // has moved.
                        true => {
                            let (id, loaded) = (held.id.clone(), held.loaded.clone());
                            match Playing::open(
                                fetch.as_ref(),
                                &id,
                                loaded,
                                position,
                                0,
                                normalise,
                                &events,
                            ) {
                                Some(fresh) => current = Some(fresh),
                                // The seek has already cleared the queue, so the old decoder
                                // would go on unheard. The app moves on as from a failed load.
                                None => {
                                    log::warn!("playback: cannot seek {id}");
                                    events
                                        .send(PlaybackEvent::Unavailable {
                                            id: Some(id),
                                            timed_out: false,
                                        })
                                        .ok();
                                    continue;
                                }
                            }
                        }
                        false => {
                            if let Err(error) = held.source.try_seek(position) {
                                log::warn!("playback: cannot seek {}: {error}", held.id);
                            }
                            held.base = position;
                            held.offset = 0;
                        }
                    }
                    joining = None;
                    written = 0;
                    heard.set(current.as_ref().map(|held| held.mark(paced.rate())));
                    cue.arm();
                }
                Job::Gain(level) => paced.set_volume(level),
                Job::Normalise(on) => {
                    normalise = on;
                    if let Some(held) = &mut current {
                        held.gain = normalisation(on, fetch.loudness(&held.loaded));
                        held.announce(fetch.as_ref(), on, &events);
                    }
                }
                Job::Wake => {}
            }
            continue;
        }

        let Some(held) = &mut current else { continue };
        if idle {
            continue;
        }

        let buffer = paced.buffer(held.samples(CHUNK));
        let Some(samples) = held.take(CHUNK, buffer) else {
            // the decoder is done, but its last samples are still queued
            let Some(Playing {
                id: ended, loaded, ..
            }) = current.take()
            else {
                continue;
            };
            // A queued track that broke would only play the part it holds, so the track ahead
            // ends without a join and the load that follows fetches it again.
            let next = queued.take().filter(|(_, loaded)| !fetch.spoiled(loaded));
            let next = next.and_then(|(id, loaded)| {
                let duration = fetch.length(&loaded);
                current = Playing::open(
                    fetch.as_ref(),
                    &id,
                    loaded,
                    Duration::ZERO,
                    0,
                    normalise,
                    &events,
                );
                current.as_ref().map(|_| (id, duration))
            });
            // A track that follows is written straight in behind this one, so the resampler
            // carries on across the join, as one signal at the same format or a new span at
            // another, and says where it lands. With nothing to follow, what it holds is let out
            // so the end is heard.
            let at = match &mut current {
                Some(following) => {
                    following.offset = written + paced.held_back() as u64;
                    following.offset
                }
                None => {
                    written += paced.flush() as u64;
                    written
                }
            };
            // both events wait for the queue to reach here, so the join lands on the sample
            joining = Some(Join {
                ended,
                loaded,
                next,
                at,
            });
            continue;
        };

        let Some(chunk) = packet(samples, held.channels, held.rate) else {
            continue;
        };
        match paced.write(chunk) {
            Ok(queued) => written += queued as u64,
            Err(_) => return,
        }
    }
}

/// How long an idle audio thread waits for a job, or `None` to wait however long the next one
/// takes. A pending join keeps the short poll even paused, as the output can take a few samples
/// after a pause and the join's events land on the sample, and a full queue while playing frees a
/// place once per chunk at `rate` Hz with the next position report due in `report_in`.
fn idle_wait(playing: bool, joining: bool, rate: u32, report_in: Duration) -> Option<Duration> {
    let chunk = Duration::from_secs_f64(CHUNK as f64 / f64::from(rate.max(1)));
    match (playing, joining) {
        (_, true) => Some(Paced::poll()),
        (false, false) => None,
        (true, false) => Some(report_in.min(chunk).max(Paced::poll())),
    }
}

/// The position of the last seek queued straight behind one to `position`, so a run of seeks
/// opens one decoder rather than one each. A reopen can take most of a second, and seeks asked
/// for meanwhile would otherwise play out one by one after the listener stopped. The first job
/// that is not a seek goes into `stashed`, to run next.
fn latest_seek<F: Fetch>(
    jobs: &Receiver<Job<F>>,
    mut position: Duration,
    stashed: &mut Option<Job<F>>,
) -> Duration {
    let mut merged = 0usize;
    while let Ok(job) = jobs.try_recv() {
        match job {
            Job::Seek(later) => {
                position = later;
                merged += 1;
            }
            Job::Wake => {}
            other => {
                *stashed = Some(other);
                break;
            }
        }
    }
    if merged > 0 {
        log::debug!("playback: merged {merged} queued seek(s) into one to {position:?}");
    }
    position
}

/// The gain a track plays at: unity with normalisation off or no loudness known, and otherwise
/// whatever brings it to `TARGET_LUFS`. A loud track is always turned down. A quiet one is
/// raised only as far as its peak leaves room for, so normalising never clips a track that
/// did not clip already.
fn normalisation(enabled: bool, loudness: Option<Loudness>) -> f32 {
    let Some(loudness) = loudness.filter(|_| enabled) else {
        return 1.0;
    };
    let wanted = 10f32.powf((TARGET_LUFS - loudness.lufs) / 20.0);
    let headroom = loudness
        .peak
        .map_or(1.0, |peak| (1.0 / peak).clamp(1.0, BOOST_CAP));
    wanted.min(headroom)
}

/// Fetches all of track `id` into the downloads, the way a play would fetch it, and holds on to
/// it until the last byte is in. A track already downloaded costs nothing.
async fn download<F: Fetch>(fetch: &F, id: &TrackId, ask: Ask, progress: &Fraction) -> Result<()> {
    let shelf = fetch.shelf().context("this provider keeps nothing")?;
    // the shelf files a track under the text of its id
    let kept = id.to_string();
    shelf.settle().await;
    if shelf.holds(&kept) {
        return Ok(());
    }
    let label = match shelf.keeps_plain() {
        true => fetch.label(id).await,
        false => None,
    };
    shelf.want(&kept, label);
    let fetched = async {
        let loaded = fetch.load(id, ask).await?;
        let arrived = fetch.downloaded(&loaded);
        tokio::pin!(arrived);
        let mut ticks = tokio::time::interval(PROGRESS_EVERY);
        loop {
            tokio::select! {
                () = &mut arrived => break,
                _ = ticks.tick() => {
                    if let Some(fraction) = fetch.progress(&loaded) {
                        progress.set(fraction);
                    }
                }
            }
        }
        progress.set(1.0);
        anyhow::Ok(())
    }
    .await;
    shelf.unwant(&kept);
    fetched?;
    ensure!(shelf.holds(&kept), "the download of {id} did not finish");
    Ok(())
}

/// Rewrites downloads `ids` that are still sealed as plain files, one at a time on a blocking
/// thread. A track that fails is logged and left as it was.
async fn unseal<F: Fetch>(fetch: &F, ids: Vec<TrackId>) {
    let Some(shelf) = fetch.shelf() else {
        return;
    };
    shelf.settle().await;
    for id in ids {
        let kept = id.to_string();
        if !shelf.sealed_download(&kept) {
            continue;
        }
        let label = fetch.label(&id).await;
        let worker = shelf.clone();
        let rewritten = tokio::task::spawn_blocking(move || worker.unseal(&kept, label))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|rewritten| rewritten);
        if let Err(error) = rewritten {
            log::warn!(
                "playback: cannot rewrite a {} download: {error:#}",
                fetch.name()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// How long every clip of [`Clips`] plays. The decoder runs about 2.4 s ahead of the
    /// output at 44.1 kHz, so a shorter clip ends before the join into it is heard.
    const CLIP: Duration = Duration::from_secs(4);
    /// How long a test waits for the engine before it fails.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// Every fetch of [`Clips`] in order, with the flag that spoils it.
    type Loads = Mutex<Vec<(TrackId, Arc<AtomicBool>)>>;

    /// A fetch whose tracks are silent clips, each numbered by which fetch of its track made it. A test can
    /// spoil the last load of a track, as a refused key spoils a Spotify preload.
    #[derive(Clone, Default)]
    struct Clips {
        loads: Arc<Loads>,
        opened: Arc<Mutex<Vec<(TrackId, usize)>>>,
    }

    #[derive(Clone)]
    struct Clip {
        load: usize,
        spoiled: Arc<AtomicBool>,
    }

    #[async_trait]
    impl Fetch for Clips {
        type Loaded = Clip;

        fn name(&self) -> &'static str {
            "clips"
        }

        async fn load(&self, id: &TrackId, _ask: Ask) -> Result<Clip> {
            let spoiled = Arc::new(AtomicBool::new(false));
            let mut loads = self.loads.lock().unwrap();
            loads.push((id.clone(), spoiled.clone()));
            let load = loads.iter().filter(|(loaded, _)| loaded == id).count();
            Ok(Clip { load, spoiled })
        }

        fn spoiled(&self, clip: &Clip) -> bool {
            clip.spoiled.load(Ordering::SeqCst)
        }

        fn open(&self, id: &TrackId, clip: &Clip, _at: Duration) -> Option<Decoded> {
            self.opened.lock().unwrap().push((id.clone(), clip.load));
            let media = sound::decode::Media::new(std::io::Cursor::new(silence(CLIP)));
            let decoder = rodio::Decoder::builder().with_data(media).build().ok()?;
            Some(Decoded::new(decoder))
        }
    }

    impl Clips {
        /// How many times track `id` was fetched.
        fn loads_of(&self, id: &TrackId) -> usize {
            let loads = self.loads.lock().unwrap();
            loads.iter().filter(|(loaded, _)| loaded == id).count()
        }

        /// Which loads of track `id` the audio thread opened, in order.
        fn opened_of(&self, id: &TrackId) -> Vec<usize> {
            let opened = self.opened.lock().unwrap();
            opened
                .iter()
                .filter(|(loaded, _)| loaded == id)
                .map(|(_, load)| *load)
                .collect()
        }

        /// Breaks the last load of track `id`.
        fn spoil(&self, id: &TrackId) {
            let loads = self.loads.lock().unwrap();
            let (_, spoiled) = loads.iter().rev().find(|(loaded, _)| loaded == id).unwrap();
            spoiled.store(true, Ordering::SeqCst);
        }

        /// Waits until track `id` was fetched `count` times, and a moment more for the engine
        /// to take in the last fetch.
        async fn fetched(&self, id: &TrackId, count: usize) {
            eventually("the engine never fetched the track", || {
                self.loads_of(id) >= count
            })
            .await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Waits until `done` holds, and fails with `failure` when it never does.
    async fn eventually(failure: &str, done: impl Fn() -> bool) {
        let waited = tokio::time::timeout(PATIENCE, async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        waited.await.expect(failure);
    }

    /// A mono 16-bit WAV file of silence that lasts `length`.
    fn silence(length: Duration) -> Vec<u8> {
        const RATE: u32 = 44_100;
        let data = (RATE as f32 * length.as_secs_f32()) as u32 * 2;
        let mut wav = Vec::with_capacity(44 + data as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&RATE.to_le_bytes());
        wav.extend_from_slice(&(RATE * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data.to_le_bytes());
        wav.resize(44 + data as usize, 0);
        wav
    }

    fn config() -> PlaybackConfig {
        PlaybackConfig {
            tuning: Tuning::default(),
            position_interval: Duration::from_millis(100),
            gain: 1.0,
            equalizer: sound::equalizer::EqualizerWriter::new(
                false,
                sound::equalizer::Curve::bands(&[]),
            )
            .reader(),
            meter: Default::default(),
            analyzer: Default::default(),
            vault: None,
        }
    }

    /// Reads events until one matches `wanted`.
    async fn until(
        events: &mut Box<dyn PlaybackEvents>,
        wanted: impl Fn(&PlaybackEvent) -> bool,
    ) -> PlaybackEvent {
        let waited = tokio::time::timeout(PATIENCE, async {
            loop {
                let event = events.next().await.expect("the engine ended");
                if wanted(&event) {
                    return event;
                }
            }
        });
        waited.await.expect("the engine never sent the event")
    }

    /// A preload that broke after it was fetched is fetched again when the track is loaded.
    #[tokio::test]
    async fn a_spoiled_preload_is_fetched_again_on_load() {
        let fetch = Clips::default();
        let (player, _events) = start(fetch.clone(), config());
        let (one, two) = (TrackId::from("one"), TrackId::from("two"));
        player.load_paused_at(&one, Duration::ZERO).unwrap();
        player.preload(&two, false).unwrap();
        fetch.fetched(&two, 1).await;
        fetch.spoil(&two);
        player.load(&two, Duration::ZERO, false).unwrap();
        eventually("the broken fetch was not fetched again", || {
            fetch.loads_of(&two) == 2
        })
        .await;
    }

    /// A track lined up for a gapless join that broke before the join is not joined. The track
    /// ahead ends, and the load that follows fetches it again.
    #[tokio::test]
    #[ignore = "needs an audio output"]
    async fn a_spoiled_segue_is_not_joined() {
        let fetch = Clips::default();
        let (player, mut events) = start(fetch.clone(), config());
        let (one, two) = (TrackId::from("one"), TrackId::from("two"));
        player.load_paused_at(&one, Duration::ZERO).unwrap();
        player.preload(&two, true).unwrap();
        fetch.fetched(&two, 1).await;
        fetch.spoil(&two);
        player.play();
        until(
            &mut events,
            |event| matches!(event, PlaybackEvent::Ended { id } if id.as_ref() == Some(&one)),
        )
        .await;
        player.load(&two, Duration::ZERO, true).unwrap();
        eventually("the engine never opened the track", || {
            !fetch.opened_of(&two).is_empty()
        })
        .await;
        assert_eq!(fetch.opened_of(&two), vec![2], "the broken fetch played");
    }

    /// Keeps a resource alive until a pending provider load is cancelled.
    fn pending_load() -> (tokio::task::AbortHandle, tokio::sync::oneshot::Receiver<()>) {
        let (held, dropped) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _held = held;
            std::future::pending::<()>().await;
        });
        (task.abort_handle(), dropped)
    }

    #[tokio::test]
    async fn superseded_preloads_release_their_pending_resources() {
        let (first, dropped) = pending_load();
        let mut slot = None;
        let mut sequence = 0;
        Preload::request(
            &mut slot,
            &mut sequence,
            TrackId::from("one"),
            false,
            |_| first,
        );
        let (next, next_dropped) = pending_load();
        Preload::request(
            &mut slot,
            &mut sequence,
            TrackId::from("two"),
            false,
            |_| next,
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(1), dropped)
                .await
                .unwrap()
                .is_err()
        );
        drop(slot);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), next_dropped)
                .await
                .unwrap()
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_segue_request_reuses_the_pending_preload() {
        let (task, dropped) = pending_load();
        let mut slot = None;
        let mut sequence = 0;
        Preload::request(
            &mut slot,
            &mut sequence,
            TrackId::from("one"),
            false,
            |_| task,
        );
        Preload::request(&mut slot, &mut sequence, TrackId::from("one"), true, |_| {
            panic!("load restarted")
        });
        assert!(slot.as_ref().unwrap().segue);
        drop(slot);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), dropped)
                .await
                .unwrap()
                .is_err()
        );
    }

    #[tokio::test]
    async fn stale_same_track_completions_preserve_the_replacement_preload() {
        let mut slot = None;
        let mut sequence = 0;
        let (first, _) = pending_load();
        Preload::request(&mut slot, &mut sequence, TrackId::from("a"), false, |_| {
            first
        });
        let stale = slot.as_ref().unwrap().request;
        let (second, _) = pending_load();
        Preload::request(&mut slot, &mut sequence, TrackId::from("b"), false, |_| {
            second
        });
        let (replacement, mut dropped) = pending_load();
        Preload::request(&mut slot, &mut sequence, TrackId::from("a"), true, |_| {
            replacement
        });
        let active = slot.as_ref().unwrap().request;
        assert_ne!(active, stale);
        assert_eq!(Preload::finish(&mut slot, stale), None);
        assert_eq!(slot.as_ref().unwrap().request, active);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut dropped)
                .await
                .is_err()
        );
        assert_eq!(Preload::finish(&mut slot, active), Some(true));
        assert!(
            tokio::time::timeout(Duration::from_secs(1), dropped)
                .await
                .unwrap()
                .is_err()
        );
    }

    fn measured(lufs: f32, peak: Option<f32>) -> Option<Loudness> {
        Some(Loudness { lufs, peak })
    }

    #[test]
    fn normalisation_attenuates_loud_tracks() {
        let factor = normalisation(true, measured(TARGET_LUFS + 6.0, None));
        assert!(factor < 0.51 && factor > 0.49);
    }

    #[test]
    fn normalisation_boosts_only_into_headroom() {
        assert_eq!(normalisation(true, measured(TARGET_LUFS - 3.0, None)), 1.0);
        assert_eq!(
            normalisation(true, measured(TARGET_LUFS - 12.0, Some(0.5))),
            2.0
        );
        assert_eq!(normalisation(false, measured(TARGET_LUFS + 6.0, None)), 1.0);
        assert_eq!(normalisation(true, None), 1.0);
    }

    #[test]
    fn a_join_moves_the_engines_current_track_on() {
        let mut current = Some(TrackId::from("one"));
        settle(
            &mut current,
            Joined {
                ended: TrackId::from("one"),
                next: Some(TrackId::from("two")),
            },
        );
        assert_eq!(current, Some(TrackId::from("two")));
    }

    /// A load since the join has already moved on, so a late report must not undo it.
    #[test]
    fn a_join_for_a_track_that_is_no_longer_current_is_ignored() {
        let mut current = Some(TrackId::from("three"));
        settle(
            &mut current,
            Joined {
                ended: TrackId::from("one"),
                next: Some(TrackId::from("two")),
            },
        );
        assert_eq!(current, Some(TrackId::from("three")));
    }

    #[test]
    fn a_track_that_ends_with_nothing_queued_leaves_no_current() {
        let mut current = Some(TrackId::from("one"));
        settle(
            &mut current,
            Joined {
                ended: TrackId::from("one"),
                next: None,
            },
        );
        assert_eq!(current, None);
    }

    /// Where the sound is, counted from what the output has played rather than from a clock.
    #[test]
    fn a_mark_reads_the_position_from_the_samples_heard() {
        let mark = Mark {
            id: TrackId::from("one"),
            channels: 2,
            rate: 44_100,
            base: Duration::from_secs(10),
            offset: 0,
        };
        let (cue, _written) = Cue::new();
        cue.arm();
        assert_eq!(mark.at(&cue), Duration::from_secs(10));
    }

    /// The rate the deterministic test WAVs are made at.
    const TONE_RATE: u32 = 44_100;

    /// Track "one" is a piecewise-constant 16-bit mono WAV, one level per second, so sample
    /// content identifies both where in the track a read is and which track is playing.
    const ONE_LEVELS: [f32; 6] = [0.125, 0.25, 0.5, -0.25, 0.75, -0.5];

    /// Track "two" is a constant negative level, distinct from the start of track "one".
    const TWO_LEVEL: f32 = -0.5;

    /// A fetch whose tracks are deterministic WAVs for checking capture sample content.
    #[derive(Clone, Default)]
    struct Tones;

    #[async_trait]
    impl Fetch for Tones {
        type Loaded = ();

        fn name(&self) -> &'static str {
            "tones"
        }

        async fn load(&self, _id: &TrackId, _ask: Ask) -> Result<()> {
            Ok(())
        }

        fn open(&self, id: &TrackId, _loaded: &(), at: Duration) -> Option<Decoded> {
            use rodio::Source as _;
            let bytes = tone_wav(id);
            let len = bytes.len() as u64;
            let media = sound::decode::Media::new(std::io::Cursor::new(bytes));
            let mut decoder = rodio::Decoder::builder()
                .with_data(media)
                .with_byte_len(len)
                .with_seekable(true)
                .build()
                .ok()?;
            if !at.is_zero() {
                decoder.try_seek(at).ok()?;
            }
            Some(Decoded::new(decoder))
        }
    }

    /// Builds the deterministic WAV for `id`: six seconds of mono 16-bit PCM at `TONE_RATE`.
    fn tone_wav(id: &TrackId) -> Vec<u8> {
        let frames = TONE_RATE as usize * 6;
        let samples: Vec<i16> = (0..frames)
            .map(|frame| {
                let level = match id.provider() {
                    Some("two") => TWO_LEVEL,
                    _ => ONE_LEVELS[(frame / TONE_RATE as usize).min(ONE_LEVELS.len() - 1)],
                };
                (level * 32_768.0).round() as i16
            })
            .collect();
        wav16(&samples, TONE_RATE)
    }

    /// A mono 16-bit PCM WAV header around `samples`.
    fn wav16(samples: &[i16], rate: u32) -> Vec<u8> {
        let data = (samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        wav
    }

    /// The engine config capture tests use: default playback with a short position interval.
    fn capture_config() -> PlaybackConfig {
        let mut config = config();
        config.position_interval = Duration::from_millis(20);
        config
    }

    /// Pulls exactly `frames` stereo frames from `capture`, panicking if the capture pauses or
    /// ends, or returns a short read.
    fn pull(capture: &mut CaptureHandle, frames: usize) -> Vec<f32> {
        let mut samples = Vec::with_capacity(frames * 2);
        while samples.len() < frames * 2 {
            let remaining = frames - samples.len() / 2;
            let take = remaining.min(4096);
            match capture.read(take) {
                CaptureRead::Samples(chunk) => {
                    assert!(
                        !chunk.is_empty() && chunk.len() % 2 == 0,
                        "bad capture read of {} samples",
                        chunk.len()
                    );
                    samples.extend_from_slice(&chunk);
                }
                other => panic!("capture stopped while reading: {other:?}"),
            }
        }
        samples
    }

    /// Asserts every stereo frame in `samples` is within `tolerance` of `expected`.
    fn assert_level(samples: &[f32], expected: f32, tolerance: f32) {
        assert!(!samples.is_empty());
        assert_eq!(samples.len() % 2, 0);
        let bad = samples
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .find(|(_, frame)| {
                frame
                    .iter()
                    .any(|sample| (sample - expected).abs() > tolerance)
            });
        assert!(
            bad.is_none(),
            "frame {:?} is {:?}, expected {expected} within {tolerance}",
            bad.map(|(index, _)| index),
            bad.map(|(_, frame)| frame)
        );
    }

    /// Reads from `capture` until a frame at `expected` is heard, returning the rest of that
    /// read, so a seek or track switch's brief silence before the new audio is skipped.
    fn wait_for_level(capture: &mut CaptureHandle, expected: f32, tolerance: f32) -> Vec<f32> {
        for _ in 0..200 {
            let chunk = pull(capture, 1024);
            let found = chunk.as_chunks::<2>().0.iter().position(|frame| {
                frame
                    .iter()
                    .all(|sample| (sample - expected).abs() <= tolerance)
            });
            if let Some(frame) = found {
                return chunk[frame * 2..].to_vec();
            }
        }
        panic!("never heard level {expected}");
    }

    /// Capture renders deterministic samples at the fixed 48 kHz stereo format without any audio
    /// device, its `Position` events follow the samples pulled, and a paused read pulls nothing.
    #[tokio::test]
    async fn capture_plays_known_samples_without_a_device() {
        let (player, mut events, mut capture) = start_capture(Tones, capture_config());
        assert_eq!(capture.format(), (48_000, 2));
        assert_eq!(capture.rate(), 48_000);
        assert_eq!(capture.channels(), 2);
        assert!(matches!(capture.read(64), CaptureRead::Paused));
        let one = TrackId::from("one");
        player.load(&one, Duration::ZERO, false).unwrap();
        until(
            &mut events,
            |event| matches!(event, PlaybackEvent::Playing { id, .. } if id.as_ref() == Some(&one)),
        )
        .await;

        let mut first = wait_for_level(&mut capture, 0.125, 0.02);
        first.extend(pull(&mut capture, 4800 - first.len() / 2));
        assert_level(&first, 0.125, 0.02);
        let position = until(&mut events, |event| {
            matches!(event, PlaybackEvent::Position { id, at } if id.as_ref() == Some(&one) && *at >= Duration::from_millis(60))
        })
        .await;
        if let PlaybackEvent::Position { at, .. } = position {
            assert!(
                at < Duration::from_millis(300),
                "position ran ahead of the samples pulled: {at:?}"
            );
        }
    }

    /// Pausing stops the sample flow without losing queued audio: reads report paused until
    /// resumed, the position stays where it stopped, and the resume continues the same signal.
    #[tokio::test]
    async fn capture_pause_stops_reads_and_resume_continues() {
        let (player, mut events, mut capture) = start_capture(Tones, capture_config());
        let one = TrackId::from("one");
        player.load(&one, Duration::ZERO, false).unwrap();
        until(
            &mut events,
            |event| matches!(event, PlaybackEvent::Playing { id, .. } if id.as_ref() == Some(&one)),
        )
        .await;

        let mut first = wait_for_level(&mut capture, 0.125, 0.02);
        first.extend(pull(&mut capture, 4800 - first.len() / 2));
        assert_level(&first, 0.125, 0.02);
        // Reach 1.1 s, inside the second second's 0.25 block.
        let pause_frames = 52_800;
        let second = pull(&mut capture, pause_frames - 4800);
        assert_level(&second[second.len() - 4000..], 0.25, 0.02);

        player.pause();
        until(
            &mut events,
            |event| matches!(event, PlaybackEvent::Paused { id, .. } if id.as_ref() == Some(&one)),
        )
        .await;
        assert!(matches!(capture.read(1024), CaptureRead::Paused));
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(matches!(capture.read(1024), CaptureRead::Paused));

        player.play();
        let resumed = until(&mut events, |event| {
            matches!(event, PlaybackEvent::Playing { id, at } if id.as_ref() == Some(&one) && *at > Duration::from_millis(500))
        })
        .await;
        if let PlaybackEvent::Playing { at, .. } = resumed {
            assert!(
                at >= Duration::from_millis(1_000) && at <= Duration::from_millis(1_200),
                "resume moved the position: {at:?}"
            );
        }
        let after = pull(&mut capture, 4800);
        assert_level(&after, 0.25, 0.02);

        // The 0.5 block at 2.0 s must arrive at the same sample offset it would have without the
        // pause: 52 800 frames heard + frames read since resume.
        let over = pull(&mut capture, 48_000);
        let lefts: Vec<f32> = over
            .as_chunks::<2>()
            .0
            .iter()
            .map(|frame| frame[0])
            .collect();
        let cross = lefts
            .iter()
            .position(|sample| *sample > 0.4)
            .expect("never reached the 0.5 block");
        let total = pause_frames + 4800 + cross;
        let expected = 2 * 48_000;
        assert!(
            total.abs_diff(expected) < 4800,
            "crossed into the third block at frame {total}, expected near {expected}"
        );
    }

    /// Seeking restarts decoding at the new position: the `Seeked` and `Position` events land
    /// there and the captured samples carry that part of the track, forwards and backwards.
    #[tokio::test]
    async fn capture_seek_restarts_at_the_new_position() {
        let (player, mut events, mut capture) = start_capture(Tones, capture_config());
        let one = TrackId::from("one");
        player.load(&one, Duration::ZERO, false).unwrap();
        until(
            &mut events,
            |event| matches!(event, PlaybackEvent::Playing { id, .. } if id.as_ref() == Some(&one)),
        )
        .await;
        let mut first = wait_for_level(&mut capture, 0.125, 0.02);
        first.extend(pull(&mut capture, 1024));
        assert_level(&first, 0.125, 0.02);

        player.seek(Duration::from_millis(2_500));
        let _ = wait_for_level(&mut capture, 0.5, 0.02);
        let after = pull(&mut capture, 4096);
        assert_level(&after, 0.5, 0.02);
        until(&mut events, |event| {
            matches!(event, PlaybackEvent::Seeked { id, at } if id.as_ref() == Some(&one) && *at == Duration::from_millis(2_500))
        })
        .await;
        let position = until(&mut events, |event| {
            matches!(event, PlaybackEvent::Position { id, at } if id.as_ref() == Some(&one) && *at >= Duration::from_millis(2_500) && *at < Duration::from_secs(3))
        })
        .await;
        if let PlaybackEvent::Position { at, .. } = position {
            assert!(at >= Duration::from_millis(2_500), "stale position {at:?}");
        }

        player.seek(Duration::from_millis(500));
        let _ = wait_for_level(&mut capture, 0.125, 0.02);
        let back = pull(&mut capture, 4096);
        assert_level(&back, 0.125, 0.02);
        until(&mut events, |event| {
            matches!(event, PlaybackEvent::Seeked { id, at } if id.as_ref() == Some(&one) && *at == Duration::from_millis(500))
        })
        .await;
        let position = until(&mut events, |event| {
            matches!(event, PlaybackEvent::Position { id, at } if id.as_ref() == Some(&one) && *at >= Duration::from_millis(500) && *at < Duration::from_secs(1))
        })
        .await;
        if let PlaybackEvent::Position { at, .. } = position {
            assert!(at >= Duration::from_millis(500), "stale position {at:?}");
        }
    }

    /// Loading a second track retires the first track's capture samples and switches content.
    #[tokio::test]
    async fn capture_switches_content_on_a_second_load() {
        let (player, mut events, mut capture) = start_capture(Tones, capture_config());
        let (one, two) = (TrackId::from("one"), TrackId::from("two"));
        player.load(&one, Duration::ZERO, false).unwrap();
        until(
            &mut events,
            |event| matches!(event, PlaybackEvent::Playing { id, .. } if id.as_ref() == Some(&one)),
        )
        .await;
        let mut first = wait_for_level(&mut capture, 0.125, 0.02);
        first.extend(pull(&mut capture, 1024));
        assert_level(&first, 0.125, 0.02);

        player.load(&two, Duration::ZERO, false).unwrap();
        until(
            &mut events,
            |event| matches!(event, PlaybackEvent::Playing { id, .. } if id.as_ref() == Some(&two)),
        )
        .await;
        let mut heard_two = false;
        for _ in 0..100 {
            let chunk = pull(&mut capture, 1024);
            for frame in chunk.as_chunks::<2>().0 {
                assert!(
                    frame.iter().all(|sample| (sample - 0.125).abs() > 0.02),
                    "old track sample leaked into the new load: {frame:?}"
                );
                heard_two |= frame
                    .iter()
                    .all(|sample| (sample - TWO_LEVEL).abs() <= 0.02);
            }
            if heard_two {
                break;
            }
        }
        assert!(heard_two, "the second track was never heard");
        let after = pull(&mut capture, 4096);
        assert_level(&after, TWO_LEVEL, 0.02);
    }

    /// Dropping the capture handle while nobody reads and the queue is full leaves the audio
    /// thread able to process commands and shut down once the engine is dropped.
    #[tokio::test]
    async fn dropping_capture_handle_does_not_deadlock_the_engine() {
        let (player, mut events, capture) = start_capture(Tones, capture_config());
        let one = TrackId::from("one");
        player.load(&one, Duration::ZERO, false).unwrap();
        until(
            &mut events,
            |event| matches!(event, PlaybackEvent::Playing { id, .. } if id.as_ref() == Some(&one)),
        )
        .await;
        // Let the audio thread fill its bounded queue with nobody pulling.
        tokio::time::sleep(Duration::from_millis(120)).await;
        drop(capture);
        player.pause();
        until(&mut events, |event| {
            matches!(event, PlaybackEvent::Paused { .. })
        })
        .await;

        drop(player);
        let closed =
            tokio::time::timeout(PATIENCE, async { while events.next().await.is_some() {} }).await;
        assert!(
            closed.is_ok(),
            "the audio thread did not stop after the handle and player dropped"
        );
    }
}
