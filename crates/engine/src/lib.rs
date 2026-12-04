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
use beat::Analysis;
use futures::future::BoxFuture;
use music::vault::Shelf;
use music::{
    Ask, Encoding, Fraction, Normalisation, PlaybackConfig, PlaybackEvent, PlaybackEvents,
    PlaybackFactory, Player, TrackId, TrackSignal, Tuning,
};
use sound::audio::{Chain, Volume};
use sound::decode::Decoded;
use sound::mix::{Crossfade, MIN_FADE, Voice};
use sound::sink::{Cue, Paced, packet, watch_for_output};
use sound::spectrum::Spectrum;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

/// How often a download reports how far it has got.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// How many frames the decoder hands over at a time. Small enough that a skip is heard at once,
/// large enough that the queue is not rebuilt for every few samples.
const CHUNK: usize = 4096;
/// How long a track eases in after a seek, in seconds: long enough to hear as a lift into the
/// new position rather than as a cut into it.
const EASE: f64 = 0.2;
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

    /// A measurement of this track's tempo and beat grid, when the provider can make one
    /// locally. The audio thread reads it when a crossfade starts, so a provider measures it
    /// while loading and keeps a cheap clone here. Without it the fade stays at the track's end.
    fn analysis(&self, _loaded: &Self::Loaded) -> Option<Arc<Analysis>> {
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
        .spawn(move || run(Arc::new(fetch), config, command_rx, events, engine_spectrum));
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
    runtime.block_on(engine_loop(fetch, config, commands, events, spectrum));
}

async fn engine_loop<F: Fetch>(
    fetch: Arc<F>,
    config: PlaybackConfig,
    mut commands: UnboundedReceiver<Command>,
    events: UnboundedSender<PlaybackEvent>,
    spectrum: Spectrum,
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
    let fade = config.crossfade;
    let spawned = std::thread::Builder::new()
        .name(format!("{}-audio", fetch.name()))
        .spawn(move || {
            sound::output::raise_decoder_priority();
            audio_loop(
                audio_fetch,
                job_rx,
                audio_cue,
                chain,
                changed,
                joins,
                audio_events,
                interval,
                normalisation,
                fade,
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
        tokio::select! {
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
                                    watch_ahead(&fetch, &current, &ahead, &downloads, &events, &mut watching);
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
                            let refusal = match () {
                                _ if fetch.refused(&error) => PlaybackEvent::Refused,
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
            join = joined.recv() => {
                // The audio thread has ended. One that lost its output tells `gone` before it
                // returns, but `select!` picks among ready branches at random and can see the
                // closed `joined` first. Without reading `gone` here the engine would end
                // without telling the state to rebuild it, and playback would stay silent.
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
                    watch_ahead(&fetch, &current, &ahead, &downloads, &events, &mut watching);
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

/// Moves the download watch onto `current` after a gapless join, when its fetch is still held
/// in `ahead`. A track that is not there goes unwatched, and the state falls back to
/// preloading near the end.
fn watch_ahead<F: Fetch>(
    fetch: &Arc<F>,
    current: &Option<TrackId>,
    ahead: &Option<(TrackId, F::Loaded)>,
    downloads: &UnboundedSender<TrackId>,
    events: &UnboundedSender<PlaybackEvent>,
    watching: &mut Option<AbortOnDrop>,
) {
    drop(watching.take());
    *watching = ahead
        .as_ref()
        .filter(|(id, _)| Some(id) == current.as_ref())
        .map(|(id, loaded)| watch(fetch, id, loaded, downloads, events));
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

    /// The decoder, played at `rate` in `channels`. A normal load asks for the track's own
    /// format, so nothing is resampled; the track that follows a crossfade asks for the one
    /// before it, so both can be summed sample by sample.
    voice: Voice,

    /// The channels the voice hands samples out in.
    channels: u16,

    /// The rate the voice hands samples out at, which its packets are written at.
    rate: u32,

    /// Where in the track decoding started: the open, or the last seek.
    base: Duration,

    /// Samples queued before this track's first one. On a gapless join the one before it is
    /// still being heard, so its own position only starts once the count passes this. The end
    /// of that one may still be in the resampler then, so this counts what it will add too.
    offset: u64,

    /// How long the track is, when its fetch learned it. It is what decides when a crossfade
    /// starts, since only the end of the track can tell.
    length: Option<Duration>,

    /// The track's beat grid, when its provider measured it locally. A crossfade starts on a
    /// beat and brings the next track in on one of its downbeats.
    analysis: Option<Arc<Analysis>>,

    /// How much the tempo is stretched: 1.0 is the track's own, anything else is a crossfade
    /// beat-matching it to the one before. The voice keeps it for the rest of the track, so
    /// every count of frames converts with it.
    speed: f32,

    /// Frames the voice has handed out since `base`, at `rate`. How close the track is to the
    /// end of `length` is read from it, and a seek starts it again.
    decoded: u64,
}

impl<F: Fetch> Playing<F> {
    /// Opens a decoder for one track at its own format and reports what it decodes to as a
    /// `Signal` event, or returns `None` when it cannot be played.
    fn open(
        fetch: &F,
        id: &TrackId,
        loaded: F::Loaded,
        at: Duration,
        offset: u64,
        normalise: bool,
        events: &UnboundedSender<PlaybackEvent>,
    ) -> Option<Self> {
        Self::open_at(fetch, id, loaded, at, offset, normalise, events, None, 1.0)
    }

    /// Opens a decoder at `format`, the rate and channels it hands samples out at, resampling
    /// the track when it was made at another. A crossfade opens the track that follows at the
    /// format of the one before it, so the two can be summed sample by sample. `speed` stretches
    /// or compresses the tempo for beat-matching.
    #[allow(clippy::too_many_arguments)]
    fn open_at(
        fetch: &F,
        id: &TrackId,
        loaded: F::Loaded,
        at: Duration,
        offset: u64,
        normalise: bool,
        events: &UnboundedSender<PlaybackEvent>,
        format: Option<(u32, u16)>,
        speed: f32,
    ) -> Option<Self> {
        let (source, base) = fetch.open_near(id, &loaded, at)?;
        let gain = normalisation(normalise, fetch.loudness(&loaded));
        let (source_channels, source_rate) = (source.channels(), source.sample_rate());
        let (rate, channels) = format.unwrap_or((source_rate, source_channels));
        let speed = match speed.is_finite() && speed > 0. {
            true => speed,
            false => 1.,
        };
        let voice = Voice::new(source, gain, rate, channels, speed)?;
        let length = fetch.length(&loaded);
        let analysis = fetch.analysis(&loaded);
        let playing = Self {
            id: id.clone(),
            loaded,
            voice,
            channels,
            rate,
            base,
            offset,
            length,
            analysis,
            speed,
            decoded: 0,
        };
        playing.announce(fetch, normalise, events);
        Some(playing)
    }

    /// Reports what this track decodes to and the gain it plays at as a `Signal` event. The rate
    /// and channels are the ones the track was made at, not the format a crossfade opened it
    /// for, since that is what the signal path reports as the track's own.
    fn announce(&self, fetch: &F, normalise: bool, events: &UnboundedSender<PlaybackEvent>) {
        let track = TrackSignal {
            encoding: fetch.encoding(&self.loaded),
            rate: self.voice.source_rate(),
            channels: self.voice.source_channels(),
            normalisation: match normalise {
                true => Normalisation::Gain(20. * self.voice.gain().log10()),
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
            speed: self.speed,
        }
    }

    /// How many samples `frames` frames of this track hold, across every channel.
    fn samples(&self, frames: usize) -> usize {
        frames * usize::from(self.channels).max(1)
    }

    /// Pulls up to `frames` frames out of the decoder into `samples`, which starts empty.
    /// `None` means the track ended.
    fn take(&mut self, frames: usize, samples: Vec<f32>) -> Option<Vec<f32>> {
        let samples = self.voice.take(frames, 1.0, samples);
        if let Some(samples) = &samples {
            self.decoded += (samples.len() / usize::from(self.channels).max(1)) as u64;
        }
        samples
    }

    /// Frames of this track handed out since the start of the song, including a seek or an
    /// earlier open position. This is what the fade compares with the track's length, so it
    /// counts track time: the voice hands out output frames, which at another tempo hold more
    /// or less of the track than they count.
    fn played_frames(&self) -> u64 {
        (self.base.as_secs_f64() * f64::from(self.rate)) as u64
            + (self.decoded as f64 * f64::from(self.speed)).round() as u64
    }

    /// How many frames long the track is, when its fetch learned it.
    fn length_frames(&self) -> Option<u64> {
        self.length
            .map(|length| (length.as_secs_f64() * f64::from(self.rate)).round() as u64)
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
    speed: f32,
}

impl Mark {
    /// Where the sound is: what the output has drawn from this track, from where it started.
    fn at(&self, cue: &Cue) -> Duration {
        let mine = cue.played().saturating_sub(self.offset);
        let frames = mine / u64::from(self.channels).max(1);
        // The output frames drawn at another tempo cover more or less of the track than
        // they count, so what they report is the track time they hold.
        self.base
            + Duration::from_secs_f64(
                frames as f64 * f64::from(self.speed) / f64::from(self.rate).max(1.0),
            )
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

/// The gain a track rises to after a seek, one frame at a time, so landing in the middle of a
/// song is heard as a lift rather than as a cut.
struct Easing {
    /// How many frames of the climb are left.
    left: u64,
    /// How many frames the whole climb runs over.
    span: u64,
}

impl Easing {
    /// A climb of [`EASE`] seconds at `rate`.
    fn new(rate: u32) -> Self {
        let span = ((EASE * f64::from(rate)) as u64).max(1);
        Self { left: span, span }
    }

    /// Fades `samples` up from silence, each channel of one frame together, and reports whether
    /// the climb still has frames left.
    fn apply(&mut self, samples: &mut [f32], channels: usize) -> bool {
        let channels = channels.max(1);
        for frame in samples.chunks_exact_mut(channels) {
            let level = (self.span - self.left) as f32 / self.span as f32;
            for sample in frame {
                *sample *= level;
            }
            self.left = self.left.saturating_sub(1);
        }
        self.left > 0
    }
}

/// Two tracks heard at once while one fades into the next. The outgoing track is still `current`
/// until the fade is queued, so its position keeps being reported and a seek still moves within
/// it; the incoming one waits here with the mixer and the buffers each packet reuses.
struct Fading<F: Fetch> {
    incoming: Playing<F>,
    mix: Crossfade,
    /// The incoming track's length, announced with the join at the end of the fade.
    length: Option<Duration>,
    /// Frames of the mix already handed to the output. An `Unqueue` that has submitted some
    /// has to take those back from where they are heard rather than dropping the mixer and
    /// leaving the sound of the next track playing.
    submitted: u64,
    outgoing: Vec<f32>,
    incoming_samples: Vec<f32>,
    mixed: Vec<f32>,
}

/// How many frames of `held` a fade of `fade` covers, at its rate, ending at `end`: at most
/// half of what leads up to `end`, and no shorter than [`MIN_FADE`]. `end` and what comes back
/// are in track frames, and a fade `fade` seconds long is that much output time, which is
/// `speed` times as much of a track played at another tempo.
fn fade_frames<F: Fetch>(held: &Playing<F>, fade: Duration, end: u64) -> Option<u64> {
    let speed = f64::from(held.speed);
    let wanted = (fade.as_secs_f64() * f64::from(held.rate) * speed).min(end as f64 / 2.0);
    (wanted >= MIN_FADE * f64::from(held.rate) * speed).then_some(wanted.round() as u64)
}

/// How far past a beat of `held` the mix has to start for the incoming track's first beat at
/// or after `at` to land on one, in track frames of `held`. Zero when either grid is missing,
/// which is the ordinary case: a track that enters on a downbeat already sits on the grid and
/// has nothing to shift.
fn lead_frames<F: Fetch>(
    held: &Playing<F>,
    incoming: Option<&Analysis>,
    at: Duration,
    speed: f32,
) -> f32 {
    let (Some(beats), Some(incoming)) = (held.analysis.as_deref(), incoming) else {
        return 0.;
    };
    if beats.bpm <= 0. || incoming.bpm <= 0. || speed <= 0. {
        return 0.;
    }
    let at = at.as_secs_f32();
    let in_period = 60. / incoming.bpm;
    let beat = incoming.beat_before(at);
    let beat = match beat < at {
        true => beat + in_period,
        false => beat,
    };
    // The outgoing track covers this much of itself in the time the incoming one covers the
    // offset of its first beat, so the two land on the same beat of the mix.
    held.speed * (beat - at).max(0.) / speed * held.rate as f32
}

/// Where the sound of `held` stops: the length of the track, unless a measured analysis says
/// its last stretch is silence, in which case the fade belongs where its music ends rather than
/// over the silence that has nothing to blend with.
fn sounded_frames<F: Fetch>(held: &Playing<F>) -> Option<u64> {
    let length = held.length_frames()?;
    let Some(analysis) = held.analysis.as_deref() else {
        return Some(length);
    };
    if analysis.music_end <= 0. {
        return Some(length);
    }
    let frames = (f64::from(analysis.music_end) * f64::from(held.rate)).round() as u64;
    Some(frames.clamp(1, length))
}

/// How many frames one beat of `bpm` lasts at `rate`, when both make sense.
fn nonzero_frames(bpm: f32, rate: u32) -> Option<f32> {
    (bpm > 0. && rate > 0).then(|| 60. / bpm * rate as f32)
}

/// Decodes and writes until told otherwise. Every wait here is on the queue draining or on a
/// command, never on the network: the bytes are already arriving in the background.
#[allow(clippy::too_many_arguments)]
fn audio_loop<F: Fetch>(
    fetch: Arc<F>,
    jobs: Receiver<Job<F>>,
    cue: Cue,
    chain: Chain,
    changed: UnboundedSender<()>,
    joins: UnboundedSender<Joined>,
    events: UnboundedSender<PlaybackEvent>,
    interval: Duration,
    mut normalise: bool,
    fade: Duration,
    heard: Heard,
) {
    let mut paced = match Paced::open(cue.clone(), chain, changed.clone()) {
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
    };

    let mut current: Option<Playing<F>> = None;
    let mut written = 0u64;
    let mut joining: Option<Join<F>> = None;
    let mut queued: Option<(TrackId, F::Loaded)> = None;
    let mut fading: Option<Fading<F>> = None;
    // The queued track whose crossfade open failed, so the gate does not open it again on
    // every pass of the loop. It is keyed to the id, so a queue that moves on clears it.
    let mut fade_failed: Option<TrackId> = None;
    let mut playing = false;
    let mut reported_at = Instant::now();
    // The job found behind a run of seeks, which goes next.
    let mut stashed: Option<Job<F>> = None;
    // The rise into a position the listener jumped to, spent as the sound it eases in is pulled.
    let mut easing: Option<Easing> = None;
    // The track whose grid has reached the state, so a measurement that lands after the load
    // is reported once rather than on every pass of the loop. It is keyed to the id, so a
    // track that takes over from another, by a join or a fade, is reported in its own right.
    let mut reported_grid: Option<TrackId> = None;
    // Waiting out a join whose track has not reached the output yet, so the end of the track
    // being heard does not replace that join with one of its own while it is still pending.
    let mut ended_wait = false;

    loop {
        // The wait lasts only as long as the join it waits on: a job or the join itself
        // taking that join ends it here rather than at each of the places that can.
        ended_wait &= joining.is_some();
        // anything but decoding means waiting for work rather than spinning: no
        // track, a paused one, or a full queue. A restored track sits paused
        // with an empty queue, which the old condition mistook for decoding.
        let idle = current.is_none() || !playing || paced.full() || ended_wait;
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
                            at: current.as_ref().map(|held| held.base).unwrap_or_default(),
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

        // A provider that measures in the background has no grid at the load, so the state
        // learns where this track's music ends from here rather than from the load. It times
        // the queue on it: a crossfade belongs where the music stops, not where the file runs
        // out of it. The read is a slot that fills once, so checking it every pass is cheap.
        if let Some(held) = current.as_ref()
            && reported_grid.as_ref() != Some(&held.id)
            && let Some(analysis) = fetch.analysis(&held.loaded)
        {
            reported_grid = Some(held.id.clone());
            events
                .send(PlaybackEvent::Grid {
                    id: held.id.clone(),
                    analysis,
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
                    fade_failed = None;
                    reported_grid = None;
                    joining = None;
                    fading = None;
                    easing = None;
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
                Job::Queue { id, .. }
                    if current.as_ref().is_some_and(|held| held.id == id)
                        || fading.as_ref().is_some_and(|fade| fade.incoming.id == id) => {}
                // The decoder ran out with nothing behind it while the end is still queued, as
                // after a seek into the last seconds. The track lined up late still follows it on
                // the sample, since the join has not been heard yet.
                Job::Queue { id, loaded } => match &mut joining {
                    Some(join) if current.is_none() && join.next.is_none() => {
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
                    _ => {
                        fade_failed = None;
                        queued = Some((id, loaded));
                    }
                },
                Job::Unqueue => {
                    // A fade already under way is dropped with it: the track it brought in is
                    // the one the listener unlined, and whatever comes next lines up afresh.
                    // Packets of that fade already handed to the output are another matter:
                    // they are still heard, so the mix is taken back out of the queue and the
                    // track being faded out resumes from where its sound actually is. A fade
                    // that has handed over nothing leaves the output alone, since nothing of
                    // the track it brought in is in it.
                    let mixed = fading.as_ref().is_some_and(|fade| fade.submitted > 0);
                    fading = None;
                    queued = None;
                    if mixed && let Some(held) = current.as_mut() {
                        // The position is read before the clear, which starts the count of
                        // heard samples over again from zero.
                        let position = held.mark(paced.rate()).at(&cue);
                        cue.clear();
                        if let Err(error) = held.voice.seek(position) {
                            log::warn!("playback: cannot seek {}: {error}", held.id);
                        }
                        held.base = position;
                        held.offset = 0;
                        held.decoded = 0;
                        written = 0;
                        heard.set(Some(held.mark(paced.rate())));
                        cue.arm();
                    }
                }
                Job::Stop => {
                    current = None;
                    queued = None;
                    joining = None;
                    fading = None;
                    easing = None;
                    reported_grid = None;
                    heard.set(None);
                    written = 0;
                    playing = false;
                    paced.pause();
                }
                Job::Resume => {
                    playing = current.is_some();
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
                    easing = current.as_ref().map(|held| Easing::new(held.rate));
                }
                Job::Seek(position) => {
                    // A fade under way is cut: the track it brought in goes back in the queue
                    // and the seek moves within the one still being reported. Only where the
                    // queue holds nothing, though: a successor lined up while the fade ran is
                    // the newer word on what follows, and putting the faded-in track back
                    // over it would play a song the listener has already moved past.
                    if let Some(fade) = fading.take() {
                        match queued.is_none() {
                            true => queued = Some((fade.incoming.id, fade.incoming.loaded)),
                            false => log::debug!(
                                "playback: dropping {} for the successor queued behind it",
                                fade.incoming.id
                            ),
                        }
                    }
                    // Where the end sits moved with the position, so a fade that gave up on
                    // having too little left of the track has one again.
                    fade_failed = None;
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
                            if let Err(error) = held.voice.seek(position) {
                                log::warn!("playback: cannot seek {}: {error}", held.id);
                            }
                            held.base = position;
                            held.offset = 0;
                            held.decoded = 0;
                        }
                    }
                    joining = None;
                    written = 0;
                    heard.set(current.as_ref().map(|held| held.mark(paced.rate())));
                    cue.arm();
                    // The queue holds nothing of the position jumped to, so the sound it
                    // arrives at rises from silence instead of cutting straight in.
                    easing = current.as_ref().map(|held| Easing::new(held.rate));
                }
                Job::Gain(level) => paced.set_volume(level),
                Job::Normalise(on) => {
                    normalise = on;
                    if let Some(held) = &mut current {
                        held.voice
                            .set_gain(normalisation(on, fetch.loudness(&held.loaded)));
                        held.announce(fetch.as_ref(), on, &events);
                    }
                }
            }
            continue;
        }

        // A grid measured after the track opened still belongs to the gate: a provider that
        // measures in the background fills its slot during playback, and what the open saw
        // was none. The slot fills once, so re-reading it costs a pointer per pass.
        if let Some(held) = current.as_mut()
            && held.analysis.is_none()
        {
            held.analysis = fetch.analysis(&held.loaded);
        }

        // A track lined up behind this one starts fading in before it ends, so the two are heard
        // as one mix rather than one stopping and the next starting. Only a track whose length is
        // known can be faded: the length is what says where the end is.
        if fading.is_none()
            && joining.is_none()
            && !fade.is_zero()
            && !idle
            && let (Some(held), Some((id, loaded))) = (current.as_ref(), queued.as_ref())
            && let Some(total) = sounded_frames(held)
            && let Some(frames) = fade_frames(held, fade, total)
        {
            log::debug!(
                "playback: fade candidate {} (decoded {} of {})",
                held.id,
                held.played_frames(),
                total
            );
            let incoming_beats = fetch.analysis(loaded);
            // A crossfade always beat-matches: the incoming track is stretched so its beats
            // land on the outgoing one's instead of drifting. It keeps that tempo for the
            // rest of the track, so its counters convert with it from here on. The ratio is
            // against the tempo the outgoing track is actually heard at, which an earlier
            // crossfade may already have stretched, or two tracks of the same nominal tempo
            // would drift against each other.
            let speed = match (held.analysis.as_deref(), incoming_beats.as_deref()) {
                (Some(a), Some(b)) if a.bpm > 0. && b.bpm > 0. => {
                    (a.bpm * held.speed / b.bpm).clamp(0.9, 1.1)
                }
                _ => 1.0,
            };
            // Where the track that follows enters: only an opening of silence is worth
            // skipping, so a track that opens with music starts at its own first sample and
            // nothing that plays is left unheard. The entry is the end of that silence rather
            // than a later downbeat, which would seek past music already playing; landing the
            // beats together is the lead's work below.
            let mut at = Duration::ZERO;
            if let Some(beats) = incoming_beats.as_deref()
                && beats.intro_end > 0.
            {
                let mut intro = beats.intro_end;
                if let Some(length) = fetch.length(loaded) {
                    intro = intro.min(length.as_secs_f32());
                }
                at = Duration::from_secs_f32(intro.max(0.));
            }
            // With a measured beat grid, start the fade on a beat of the track being heard and
            // bring the next one in on one of its downbeats, rather than at whatever second its
            // metadata called the end. An entry that is not on the grid itself shifts the snap
            // by the offset to the incoming track's first beat, so the two land together.
            let mut start = total.saturating_sub(frames);
            if let Some(beats) = held.analysis.as_deref()
                && beats.bpm > 0.
                && let Some(period) = nonzero_frames(beats.bpm, held.rate)
            {
                let first = beats.first_beat.max(0.) * held.rate as f32;
                let lead = lead_frames(held, incoming_beats.as_deref(), at, speed);
                start = (first + ((start as f32 + lead - first) / period).round() * period - lead)
                    .max(0.) as u64;
            }
            if held.played_frames() >= start && fade_failed.as_ref() != Some(id) {
                let (id, loaded) = (id.clone(), loaded.clone());
                let format = Some((held.rate, held.channels));
                // What the outgoing track has left from where it is now, which is all a mix
                // can cover: a successor that only became ready late has to fade from here
                // rather than from the start it was planned for, and too little left of it is
                // no fade at all but the join the end of the track makes anyway. `left` only
                // shrinks from here, so the marker never has to be raised again.
                let left = total.saturating_sub(held.played_frames());
                let room = left as f64 >= MIN_FADE * f64::from(held.rate) * f64::from(held.speed);
                match room {
                    false => {
                        log::debug!("playback: too little of {} left to fade", held.id);
                        fade_failed = Some(id);
                    }
                    true => match Playing::open_at(
                        fetch.as_ref(),
                        &id,
                        loaded,
                        at,
                        0,
                        normalise,
                        &events,
                        format,
                        speed,
                    ) {
                        Some(incoming) => {
                            queued = None;
                            log::info!(
                                "playback: starting crossfade {} -> {}",
                                held.id,
                                incoming.id
                            );
                            let length = incoming.length;
                            // The mix runs over the output frames the outgoing track has
                            // left, which its own tempo turns the track frames it holds
                            // into.
                            let mix_frames =
                                (left as f64 / f64::from(held.speed)).round().max(1.) as u64;
                            let mix =
                                Crossfade::new(held.rate, usize::from(held.channels), mix_frames);
                            fading = Some(Fading {
                                incoming,
                                mix,
                                length,
                                submitted: 0,
                                outgoing: Vec::new(),
                                incoming_samples: Vec::new(),
                                mixed: Vec::new(),
                            });
                            // A pending rise rides into the mix rather than being dropped:
                            // the seek that asked for it still has to be heard as a lift.
                        }
                        // A track that cannot be opened fades in no better than it plays: the
                        // marker keeps the gate from opening it again on every pass of the loop,
                        // and the end of this one handles it as it would without a fade.
                        None => {
                            log::warn!("playback: cannot open {id} for a crossfade");
                            fade_failed = Some(id);
                        }
                    },
                }
            }
        }

        // Two tracks at once while one fades into the next.
        if let Some(mut fade) = fading.take() {
            if idle {
                fading = Some(fade);
                continue;
            }
            let frames = CHUNK;
            let channels = usize::from(fade.incoming.channels);
            fade.mixed.clear();
            fade.mixed.resize(frames * channels, 0.0);

            let outgoing = current
                .as_mut()
                .and_then(|held| held.take(frames, std::mem::take(&mut fade.outgoing)));
            let incoming = fade
                .incoming
                .take(frames, std::mem::take(&mut fade.incoming_samples));
            fade.mix.mix(
                &mut fade.mixed,
                outgoing.as_deref().unwrap_or_default(),
                incoming.as_deref().unwrap_or_default(),
                frames,
            );
            if let Some(buffer) = outgoing {
                fade.outgoing = buffer;
            }
            if let Some(buffer) = incoming {
                fade.incoming_samples = buffer;
            }
            // A rise a seek asked for rides into the mix rather than being dropped when the
            // fade opens: the packets it covers are the first ones of the mix, and starting
            // them at full gain would be the cut the seek was meant to soften. A fade with
            // no seek behind it has no rise to apply.
            if easing
                .as_mut()
                .is_some_and(|rise| !rise.apply(&mut fade.mixed, channels))
            {
                easing = None;
            }

            let Some(chunk) = packet(
                std::mem::take(&mut fade.mixed),
                fade.incoming.channels,
                fade.incoming.rate,
            ) else {
                fading = Some(fade);
                continue;
            };
            match paced.write(chunk) {
                Ok(queued) => {
                    written += queued as u64;
                    fade.submitted += queued as u64;
                }
                Err(_) => return,
            }

            if fade.mix.finished() {
                // The outgoing track is silent from here on, so the next one takes the queue.
                // The join is reported when its first sample is heard, not when it is queued.
                let mut incoming = fade.incoming;
                // The fade already played this much of the incoming track, at the tempo it
                // was stretched to: it moves into `base`, so what is reported from here counts
                // from where the sound is rather than from where the track entered.
                incoming.base += Duration::from_secs_f64(
                    incoming.decoded as f64 * f64::from(incoming.speed) / f64::from(incoming.rate),
                );
                incoming.decoded = 0;
                incoming.offset = written + paced.held_back() as u64;
                // The join lands on the same boundary the incoming track's own position
                // counts from, so the two agree while the output still holds samples of the
                // mix: announcing the track before they are heard would run ahead of it.
                let at = incoming.offset;
                if let Some(outgoing) = current.take() {
                    joining = Some(Join {
                        ended: outgoing.id,
                        loaded: outgoing.loaded,
                        next: Some((incoming.id.clone(), fade.length)),
                        at,
                    });
                }
                current = Some(incoming);
                easing = None;
            } else {
                fading = Some(fade);
            }
            continue;
        }

        let Some(held) = &mut current else { continue };
        if idle {
            continue;
        }

        let buffer = paced.buffer(held.samples(CHUNK));
        let Some(mut samples) = held.take(CHUNK, buffer) else {
            // A join is still waiting to be heard, so ending this track now would put its
            // own join in place of that one and report an end for a track the state has
            // already moved past. The wait ends with the join, and the end is taken then,
            // with the join gone.
            if joining.is_some() {
                ended_wait = true;
                continue;
            }
            // the decoder is done, but its last samples are still queued
            let Some(Playing {
                id: ended, loaded, ..
            }) = current.take()
            else {
                continue;
            };
            let next = queued.take().and_then(|(id, loaded)| {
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
        // A position the listener jumped to arrives under a short rise, so landing in the middle
        // of a song is heard as a lift into it rather than as a cut.
        if easing
            .as_mut()
            .is_some_and(|rise| !rise.apply(&mut samples, usize::from(held.channels)))
        {
            easing = None;
        }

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
            speed: 1.0,
        };
        let (cue, _written) = Cue::new();
        cue.arm();
        assert_eq!(mark.at(&cue), Duration::from_secs(10));
    }
}
