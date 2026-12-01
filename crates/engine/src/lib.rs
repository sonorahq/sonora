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

pub mod crossfade;

use std::mem::DropGuard;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, ensure};
use async_trait::async_trait;
use futures::future::BoxFuture;
use music::vault::Shelf;
use music::{
    Encoding, Fraction, Normalisation, PlaybackConfig, PlaybackEvent, PlaybackEvents, Player,
    TrackSignal,
};
use sound::audio::{Chain, Volume};
use sound::decode::Decoded;
use sound::sink::{Cue, Paced, packet, watch_for_output};
use sound::spectrum::Spectrum;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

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

    /// Fetches a track: enough of it to start decoding, not all of it.
    async fn load(&self, id: &str) -> Result<Self::Loaded>;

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
    async fn label(&self, _id: &str) -> Option<String> {
        None
    }

    /// Resolves once the whole track has arrived, or its download has ended some other way.
    /// The engine reports it so the next track can be fetched without taking bandwidth from
    /// this one. The default answers at once, which suits a track that is already on disk.
    async fn downloaded(&self, _loaded: &Self::Loaded) {}

    /// How much of the track has arrived, from 0 to 1, when the fetch can tell. A download shows
    /// it as it goes.
    fn progress(&self, _loaded: &Self::Loaded) -> Option<f32> {
        None
    }

    /// Opens a decoder placed at `at`. `None` means the track cannot be played, which the
    /// engine reports as unavailable.
    fn open(&self, id: &str, loaded: &Self::Loaded, at: Duration) -> Option<Decoded>;

    /// Opens a decoder as near `at` as the download allows and says where it really starts,
    /// which is where the engine reports the position from. The default is [`open`](Self::open)
    /// exactly at `at`. A provider that may have to start earlier than asked overrides this.
    fn open_near(
        &self,
        id: &str,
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

enum Command {
    Load {
        id: String,
        at: Option<Duration>,
        play: bool,
        seamless: bool,
    },
    Preload {
        id: String,
        segue: bool,
    },
    /// Take back the gapless join lined up behind the current track. A join the decoder has
    /// already crossed stays, and the load that follows replaces it.
    Unline,
    Play,
    Pause,
    Seek(Duration),
    Gain(f32),
    Crossfade(u8),
    /// Fetch a whole track into the downloads without playing it, and say how that went.
    Download {
        id: String,
        progress: Fraction,
        done: oneshot::Sender<Result<()>>,
    },
    /// Rewrite these downloads as plain files where they are still sealed, and say when that is
    /// done.
    Unseal {
        ids: Vec<String>,
        done: oneshot::Sender<()>,
    },
}

/// What the audio thread is told to do. Everything that touches the network has happened by the
/// time one of these is sent.
enum Job<F: Fetch> {
    /// Decode this track from `at`, dropping whatever was playing.
    Play {
        id: String,
        loaded: F::Loaded,
        at: Duration,
        playing: bool,
    },
    /// Line this track up behind the current one, for a gapless join.
    Queue {
        id: String,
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
    Crossfade(u8),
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
    fn load(&self, track_id: &str, at: Duration, seamless: bool) -> Result<()> {
        self.commands
            .send(Command::Load {
                id: track_id.to_owned(),
                at: (!at.is_zero()).then_some(at),
                play: true,
                seamless,
            })
            .context("cannot reach the playback engine")
    }

    fn load_paused_at(&self, track_id: &str, at: Duration) -> Result<()> {
        self.commands
            .send(Command::Load {
                id: track_id.to_owned(),
                at: Some(at),
                play: false,
                seamless: false,
            })
            .context("cannot reach the playback engine")
    }

    fn preload(&self, track_id: &str, segue: bool) -> Result<()> {
        self.commands
            .send(Command::Preload {
                id: track_id.to_owned(),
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

    fn seek(&self, position: Duration) {
        self.commands.send(Command::Seek(position)).ok();
    }

    fn set_gain(&self, gain: f32) {
        self.commands.send(Command::Gain(gain)).ok();
    }

    fn set_crossfade_seconds(&self, seconds: u8) {
        self.commands.send(Command::Crossfade(seconds.min(12))).ok();
    }

    fn spectrum(&self) -> Option<Spectrum> {
        Some(self.spectrum.clone())
    }

    fn download(&self, track_id: &str, progress: Fraction) -> BoxFuture<'static, Result<()>> {
        let (done, answer) = oneshot::channel();
        let sent = match self.shelf {
            Some(_) => self
                .commands
                .send(Command::Download {
                    id: track_id.to_owned(),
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

    fn downloaded(&self, track_id: &str) -> bool {
        self.shelf
            .as_ref()
            .is_some_and(|shelf| shelf.holds(track_id))
    }

    fn unseal(&self, track_ids: Vec<String>) -> BoxFuture<'static, ()> {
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

    fn plays_offline(&self, track_id: &str) -> bool {
        self.offline
            && self
                .shelf
                .as_ref()
                .is_some_and(|shelf| shelf.may_hold(track_id))
    }

    fn discard(&self, track_id: &str) {
        if let Some(shelf) = &self.shelf {
            shelf.discard(track_id);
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
    id: String,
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
        id: String,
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
    id: String,
    preload: Option<u64>,
    result: Result<F::Loaded>,
}

/// What the audio thread did when a track ran out: which one ended, and which one, if any, it
/// went on to decode from the queue. It is sent once the last of the ended track has been
/// heard, since until then a seek still moves within that track. The engine follows this rather
/// than the queue it handed over, because a queued track can arrive after the end it was meant
/// for, or fail to open.
struct Joined {
    ended: String,
    next: Option<String>,
}

/// Moves `current` on to what the audio thread is decoding, as long as the track it reports
/// ending is still the engine's current one. A load since then has already moved on.
fn settle(current: &mut Option<String>, join: Joined) {
    if current.as_deref() == Some(join.ended.as_str()) {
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
    events: UnboundedSender<PlaybackEvent>,    spectrum: Spectrum,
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
    let normalisation = config.normalisation;
    let crossfade_seconds = config.crossfade_seconds.min(12);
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
                crossfade_seconds,
                heard_audio,
            )
        });
    if let Err(error) = spawned {
        log::error!("playback: cannot spawn the audio thread: {error}");
        return;
    }

    // what the next admitted write means, held until the audio actually reaches the output
    let mut announcing: Option<PlaybackEvent> = None;
    let mut epoch = 0u64;
    let mut inflight: Option<AbortOnDrop> = None;
    let mut ahead: Option<(String, F::Loaded)> = None;
    let mut preloading: Option<Preload> = None;
    let mut preload_sequence = 0u64;
    // the track the audio thread is decoding, as far as the engine knows: set by a load, then
    // moved on by the audio thread's own word when a track runs out
    let mut current: Option<String> = None;
    // handed to the audio thread for a gapless join, so a later seamless load knows it started
    let mut segued: Option<String> = None;
    // A segue that arrived before the track it follows had even started decoding. Its `Queue`
    // has to wait for that track's `Play`, which clears whatever was queued behind the last
    // one, or the join is dropped before it can happen.
    let mut waiting: Option<(String, F::Loaded)> = None;
    // whether the listener wants sound. A play or pause during a fetch has to survive it, or
    // pressing play while a track loads would be forgotten by the time it arrives.
    let mut wanted = false;
    // Initial crossfade configuration is applied to the audio worker above; this loop only
    // forwards subsequent setting changes, so it does not need to retain a duplicate value.
    // where the track being fetched will open. A seek while it loads moves this rather than the
    // decoder, since the decoder for it does not exist yet.
    let mut hold = Duration::ZERO;
    let (fetched, mut arrivals) = unbounded_channel::<Fetched<F>>();
    // the wait on the current track's download, so the state hears when all of it is in
    let mut watching = None;
    let (downloads, mut downloaded) = unbounded_channel::<String>();

    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else { break };
                match command {
                    Command::Load { id, at, play, seamless } => {
                        let joined = segued.as_deref() == Some(id.as_str());
                        // Only an engine that is still sounding can be carried on from. A
                        // silenced one holds a track paused where it stopped, and resuming it
                        // would play that track instead of this one. A join lined up while the
                        // current track is still being fetched never happened, since nothing
                        // is decoding yet, so that load starts the joined track afresh.
                        if seamless
                            && wanted
                            && at.is_none()
                            && (current.as_deref() == Some(id.as_str())
                                || (joined && inflight.is_none()))
                        {
                            // already decoding, either still or through a gapless join
                            if joined {
                                current = segued.take();
                                watch_ahead(&fetch, &current, &ahead, &downloads, &mut watching);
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
                                watching = Some(watch(&fetch, &id, &loaded, &downloads));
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
                                inflight = Some(abort_on_drop(spawn(&fetch, id, epoch, None, &fetched)));
                            }
                        }
                    }
                    Command::Preload { id, segue } => {
                        if current.is_none() || current.as_deref() == Some(id.as_str()) {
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
                                if !segue || segued.as_deref() == Some(id.as_str()) {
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
                                    spawn(&fetch, id, epoch, Some(request), &fetched)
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
                    Command::Crossfade(seconds) => {
                        jobs.send(Job::Crossfade(seconds.min(12))).ok();
                    }
                    Command::Download { id, progress, done } => {
                        let fetch = fetch.clone();
                        tokio::spawn(async move {
                            done.send(download(&*fetch, &id, &progress).await).ok();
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
                let current_load = preload.is_none() && inflight.is_some() && current.as_deref() == Some(id.as_str());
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
                        log::warn!("playback: cannot load {id}: {error:#}");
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
                    watching = Some(watch(&fetch, &id, &loaded, &downloads));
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
                    if current.as_deref() == Some(join.ended.as_str()) && join.next != segued {
                        segued = None;
                    }
                    settle(&mut current, join);
                }
                if current != before {
                    watch_ahead(&fetch, &current, &ahead, &downloads, &mut watching);
                }
            }
            done = downloaded.recv() => {
                let Some(id) = done else { break };
                if current.as_deref() == Some(id.as_str()) {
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

fn announce_length(events: &UnboundedSender<PlaybackEvent>, id: &str, duration: Option<Duration>) {
    if let Some(duration) = duration {
        events
            .send(PlaybackEvent::Length {
                id: Some(id.to_owned()),
                duration,
            })
            .ok();
    }
}

/// Waits on the download of `id` and reports it on `downloads` once all of it is in. The handle
/// is aborted when the track stops being current, so a skipped track is not held open.
fn watch<F: Fetch>(
    fetch: &Arc<F>,
    id: &str,
    loaded: &F::Loaded,
    downloads: &UnboundedSender<String>,
) -> AbortOnDrop {
    let (fetch, id, loaded, downloads) = (
        fetch.clone(),
        id.to_owned(),
        loaded.clone(),
        downloads.clone(),
    );
    let task = tokio::spawn(async move {
        fetch.downloaded(&loaded).await;
        downloads.send(id).ok();
    });
    abort_on_drop(task.abort_handle())
}

/// Moves the download watch onto `current` after a gapless join, when its fetch is still held
/// in `ahead`. A track that is not there goes unwatched, and the state falls back to
/// preloading near the end.
fn watch_ahead<F: Fetch>(
    fetch: &Arc<F>,
    current: &Option<String>,
    ahead: &Option<(String, F::Loaded)>,
    downloads: &UnboundedSender<String>,
    watching: &mut Option<AbortOnDrop>,
) {
    drop(watching.take());
    *watching = ahead
        .as_ref()
        .filter(|(id, _)| Some(id) == current.as_ref())
        .map(|(id, loaded)| watch(fetch, id, loaded, downloads));
}

/// Hands the audio thread a join that was waiting for the track it follows to start.
fn queue_segue<F: Fetch>(
    jobs: &std::sync::mpsc::Sender<Job<F>>,
    waiting: &mut Option<(String, F::Loaded)>,
) {
    if let Some((id, loaded)) = waiting.take() {
        jobs.send(Job::Queue { id, loaded }).ok();
    }
}

/// Runs a cancellable provider load and tags its completion with its epoch and preload request.
fn spawn<F: Fetch>(
    fetch: &Arc<F>,
    id: String,
    epoch: u64,
    preload: Option<u64>,
    fetched: &UnboundedSender<Fetched<F>>,
) -> tokio::task::AbortHandle {
    let fetch = fetch.clone();
    let fetched = fetched.clone();
    tokio::spawn(async move {
        let result = fetch.load(&id).await;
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
    id: String,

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

    /// Samples queued before this track's first one. On a gapless join the one before it is    /// still being heard, so its own position only starts once the count passes this. The end
    /// of that one may still be in the resampler then, so this counts what it will add too.
    offset: u64,

    /// The track's normalisation gain, applied to every sample as it is decoded. Each track
    /// carries its own, so a gapless join changes it on the first sample of the next one.
    gain: f32,
    /// Source frames already consumed from this decoder, independent of output buffering.
    decoded_frames: u64,

    /// Already-decoded source samples carried over from a crossfade resampler.
    prefetched: Vec<f32>,

    /// Whether the UI has received this track's signal information.
    signal_announced: bool,
}

impl<F: Fetch> Playing<F> {
    /// Opens a decoder for one track, optionally reporting its `Signal` event, or returns
    /// `None` when it cannot be played.
    #[allow(clippy::too_many_arguments)]
    fn open(
        fetch: &F,
        id: &str,
        loaded: F::Loaded,
        at: Duration,
        offset: u64,
        normalise: bool,
        announce: bool,
        events: &UnboundedSender<PlaybackEvent>,
    ) -> Option<Self> {
        let (source, base) = fetch.open_near(id, &loaded, at)?;
        let gain = normalisation(normalise, fetch.loudness(&loaded));
        let (channels, rate) = (source.channels(), source.sample_rate());
        let mut track = Self {
            id: id.to_owned(),
            channels,
            rate,
            loaded,
            source,
            base,
            offset,
            gain,
            decoded_frames: 0,
            prefetched: Vec::new(),
            signal_announced: false,
        };
        if announce {
            track.announce_signal(fetch, normalise, events);
        }
        Some(track)
    }

    /// Sends the track's signal information when it first becomes audible.
    fn announce_signal(
        &mut self,
        fetch: &F,
        normalise: bool,
        events: &UnboundedSender<PlaybackEvent>,
    ) {
        if self.signal_announced {
            return;
        }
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
        self.signal_announced = true;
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

    /// Pulls up to `frames` frames from carried samples and the decoder into `samples`,
    /// which starts empty. `None` means the track ended.
    fn take(&mut self, frames: usize, samples: Vec<f32>) -> Option<Vec<f32>> {
        let wanted = self.samples(frames);
        let mut samples = samples;
        let carried = self.prefetched.len().min(wanted);
        samples.extend(self.prefetched.drain(..carried));
        let before_decode = samples.len();
        if samples.len() < wanted {
            samples = self.source.take(wanted - samples.len(), self.gain, samples);
        }
        self.decoded_frames +=
            ((samples.len() - before_decode) / usize::from(self.channels).max(1)) as u64;
        (!samples.is_empty()).then_some(samples)
    }
}

/// The track being heard, which is not always the one being decoded: at the end of a track the
/// decoder has moved on, or stopped, while the queue still holds the last seconds of it.
#[derive(Clone)]
struct Mark {
    id: String,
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
    fn position(&self, cue: &Cue) -> Option<(String, Duration)> {
        let mark = self.get()?;
        Some((mark.id.clone(), mark.at(cue)))
    }
}

/// A track whose last sample is queued but not yet heard. The events for the join wait for it,
/// so one track's end and the next one's start land together, on the sample. The ended track's
/// download is kept so a seek before then can reopen it.
struct Join<F: Fetch> {
    ended: String,
    loaded: F::Loaded,
    next: Option<(String, Option<Duration>)>,
    at: u64,
    /// A crossfade has already made `next` audible, so a seek belongs to it rather than
    /// reopening the outgoing track as an ordinary gapless join would.
    crossfade: bool,
}

/// Two decoders being mixed during the overlap. The incoming track is resampled to
/// the outgoing track's sample rate; channel-layout mismatches retain the gapless path.
struct Fading<F: Fetch> {
    incoming: Playing<F>,
    ended: String,
    loaded: F::Loaded,
    total_frames: u64,
    done_frames: u64,
    incoming_has_tail: bool,
    /// Source frames already decoded but not yet consumed by the incoming resampler.
    incoming_buffer: Vec<f32>,
    /// Fractional source-frame position of the next incoming output frame.
    incoming_phase: f64,
    /// Output-clock position at which the incoming track becomes audible.
    started_at: Option<u64>,
}

impl<F: Fetch> Fading<F> {
    /// Decodes and resamples the incoming track into the outgoing track's format.
    /// The small carry buffer preserves interpolation continuity across chunks.
    fn take_incoming(
        &mut self,
        output_frames: usize,
        output_channels: usize,
        output_rate: u32,
        final_chunk: bool,
    ) -> Option<Vec<f32>> {
        let input_channels = usize::from(self.incoming.channels).max(1);
        let input_rate = self.incoming.rate;
        if output_frames == 0 || output_channels == 0 || input_rate == 0 || output_rate == 0 {
            return None;
        }

        let ratio = f64::from(input_rate) / f64::from(output_rate);
        let last_position = self.incoming_phase + (output_frames - 1) as f64 * ratio;
        let next_position = self.incoming_phase + output_frames as f64 * ratio;
        // Non-final chunks retain two frames for interpolation at the next boundary.
        // The final chunk only needs to cover its last output frame; the incoming track
        // may itself end exactly when the overlap does.
        let required_frames = if final_chunk && !self.incoming_has_tail {
            last_position.floor() as usize + 1
        } else {
            next_position.floor() as usize + 2
        };
        let buffered_frames = self.incoming_buffer.len() / input_channels;
        if buffered_frames < required_frames {
            let missing = required_frames - buffered_frames;
            let buffer = Vec::with_capacity(missing * input_channels);
            let samples = self.incoming.take(missing, buffer)?;
            self.incoming_buffer.extend(samples);
        }

        let source_frames = self.incoming_buffer.len() / input_channels;
        if source_frames < required_frames {
            return None;
        }

        let mut output = vec![0.0; output_frames * output_channels];
        for frame in 0..output_frames {
            let position = self.incoming_phase + frame as f64 * ratio;
            let index = position.floor() as usize;
            let fraction = (position - index as f64) as f32;
            let next = (index + 1).min(source_frames - 1);
            for channel in 0..output_channels {
                let sample_at = |source_frame: usize| -> f32 {
                    if input_channels == 1 {
                        self.incoming_buffer[source_frame * input_channels]
                    } else if output_channels == 1 {
                        let sum: f32 = (0..input_channels)
                            .map(|source_channel| {
                                self.incoming_buffer[source_frame * input_channels + source_channel]
                            })
                            .sum();
                        sum / input_channels as f32
                    } else {
                        self.incoming_buffer[
                            source_frame * input_channels + channel.min(input_channels - 1)
                        ]
                    }
                };
                let a = sample_at(index);
                let b = sample_at(next);
                output[frame * output_channels + channel] = a + (b - a) * fraction;
            }
        }

        let advance = self.incoming_phase + output_frames as f64 * ratio;
        let consumed = (advance.floor() as usize).min(source_frames);
        self.incoming_buffer.drain(..consumed * input_channels);
        self.incoming_phase = advance - consumed as f64;
        Some(output)
    }

    /// Returns the incoming decoder with any resampler carry converted into its first
    /// source frame, so normal decoding can continue without dropping buffered samples.
    fn finish(
        mut self,
        outgoing_rate: u32,
        output_offset: u64,
    ) -> (Playing<F>, String, F::Loaded) {
        let channels = usize::from(self.incoming.channels).max(1);
        let frames = self.incoming_buffer.len() / channels;
        if frames > 0 {
            let phase = self.incoming_phase.clamp(0.0, 1.0) as f32;
            let mut prefetched = Vec::with_capacity(self.incoming_buffer.len());
            for channel in 0..channels {
                let a = self.incoming_buffer[channel];
                let b = if frames > 1 {
                    self.incoming_buffer[channels + channel]
                } else {
                    a
                };
                prefetched.push(a + (b - a) * phase);
            }
            if frames > 1 {
                prefetched.extend_from_slice(&self.incoming_buffer[channels..]);
            }
            self.incoming.prefetched = prefetched;
        }

        // The incoming decoder began at zero when the overlap started. Move its
        // timeline forward by the audio already consumed during the fade, then
        // anchor it at the first sample after the overlap. This makes the normal
        // position clock continue from (for example) 12 seconds, not zero.
        if outgoing_rate > 0 {
            self.incoming.base += Duration::from_secs_f64(
                self.done_frames as f64 / f64::from(outgoing_rate),
            );
        }

        // decoded_frames is relative to base: crossfade planning compares it with
        // the remaining duration after base. The decoder has already read the
        // samples in prefetched, so retain only that small carry count here rather
        // than the whole count from the decoder's original zero position. Without
        // this reset, later crossfades mix an absolute decoded position with a
        // relative remaining duration and start early.
        self.incoming.decoded_frames =
            (self.incoming.prefetched.len() / channels) as u64;
        self.incoming.offset = output_offset;

        (self.incoming, self.ended, self.loaded)
    }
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
    normalise: bool,
    crossfade_seconds: u8,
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
    let mut fading: Option<Fading<F>> = None;
    let mut queued: Option<(String, F::Loaded)> = None;
    let mut crossfade_skipped: Option<String> = None;
    let mut playing = false;
    let mut crossfade_seconds = crossfade_seconds.min(12);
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
            crossfade_skipped = None;
            joins
                .send(Joined {
                    ended: ended.clone(),
                    next: next.as_ref().map(|(id, _)| id.clone()),
                })
                .ok();
            events.send(PlaybackEvent::Ended { id: Some(ended) }).ok();
            if let Some(held) = current.as_mut() {
                held.announce_signal(fetch.as_ref(), normalise, &events);
            }
            heard.set(current.as_ref().map(|held| held.mark(paced.rate())));
            match next {
                Some((id, duration)) => {
                    if let Some(following) = &current {
                        paced.follow_rate(following.rate);
                    }
                    announce_length(&events, &id, duration);
                    let at = current
                        .as_ref()
                        .map(|held| held.mark(paced.rate()).at(&cue))
                        .unwrap_or_default();
                    events
                        .send(PlaybackEvent::Playing {
                            id: Some(id),
                            at,
                        })
                        .ok();
                }
                None => playing = false,
            }
        }

        // Publish the same-engine transition only when the output has actually
        // reached the first incoming sample. Decoder read-ahead can be seconds ahead.
        if let Some(fade) = fading.as_mut()
            && let Some(at) = fade.started_at
            && cue.played() >= at
        {
            fade.started_at = None;
            // Until this output-clock boundary, the outgoing track is still what the
            // listener hears. Switching the position source earlier makes its timer
            // appear to stall while the output buffer drains.
            heard.set(Some(fade.incoming.mark(paced.rate())));
            events.send(PlaybackEvent::CrossfadeStarted {
                from: fade.ended.clone(),
                to: fade.incoming.id.clone(),
            }).ok();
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
                    fading = None;
                    crossfade_skipped = None;
                    written = 0;
                    current = Playing::open(fetch.as_ref(), &id, loaded, at, 0, normalise, true, &events);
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
                    Some(join) if current.is_none() && join.next.is_none() => {
                        let duration = fetch.length(&loaded);
                        current = Playing::open(
                            fetch.as_ref(),
                            &id,
                            loaded,
                            Duration::ZERO,
                            written,
                            normalise,
                            true,
                            &events,
                        );
                        if current.is_some() {
                            join.next = Some((id, duration));
                        }
                    }
                    _ => {
                        if crossfade_skipped.as_deref() != Some(id.as_str()) {
                            crossfade_skipped = None;
                        }
                        queued = Some((id, loaded));
                    }
                },
                Job::Unqueue => {
                    queued = None;
                    crossfade_skipped = None;
                },
                Job::Stop => {
                    current = None;
                    queued = None;
                    joining = None;
                    fading = None;
                    crossfade_skipped = None;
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
                Job::Seek(position)
                    if joining.as_ref().is_some_and(|join| !join.crossfade) =>
                {
                    // The decoder has run past the end of the track still being heard, onto the
                    // one queued behind it or onto nothing. The seek is in the heard track, so
                    // that track reopens and the next one goes back in the queue.
                    let Some(join) = joining.take() else { continue };
                    fading = None;
                    crossfade_skipped = None;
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
                        true,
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
                    // A crossfade's incoming track is already current even during the short
                    // tail where the outgoing track's end event is still pending.
                    if joining.as_ref().is_some_and(|join| join.crossfade) {
                        joining = None;
                    }
                    // If the user seeks or presses Previous during an overlap, the incoming
                    // decoder is already the displayed track. Promote it before applying the
                    // command; seeking the outgoing decoder would desynchronize queue and audio.
                    if let Some(fade) = fading.take() {
                        let output_at = written + paced.held_back() as u64;
                        let outgoing_rate = current.as_ref().map_or(paced.rate(), |held| held.rate);
                        let (incoming, _ended, _loaded) = fade.finish(outgoing_rate, output_at);
                        current = Some(incoming);
                    }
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
                                true,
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
                            held.decoded_frames = 0;
                            held.prefetched.clear();
                        }
                    }
                    joining = None;
                    fading = None;
                    crossfade_skipped = None;
                    written = 0;
                    heard.set(current.as_ref().map(|held| held.mark(paced.rate())));
                    cue.arm();
                }
                Job::Gain(level) => paced.set_volume(level),
                Job::Crossfade(seconds) => crossfade_seconds = seconds.min(12),
            }
            continue;
        }

        if idle {
            continue;
        }

        // Once an overlap has begun, decode both tracks in lockstep and mix them
        // before either stream reaches the output resampler.
        if let Some(mut fade) = fading.take() {
            let frames = (fade.total_frames - fade.done_frames).min(CHUNK as u64) as usize;
            let Some(outgoing) = current.as_mut() else {
                fading = None;
                continue;
            };
            let outgoing_buffer = Vec::with_capacity(outgoing.samples(frames));
            let Some(outgoing_samples) = outgoing.take(frames, outgoing_buffer) else {
                // A provider's duration can be slightly optimistic. If the outgoing
                // decoder ends early, finish with the incoming decoder rather than
                // emitting silence or losing the queued track.
                let at = written + paced.held_back() as u64;
                let outgoing_rate = outgoing.rate;
                let (incoming, ended, loaded) = fade.finish(outgoing_rate, at);
                let next = Some((incoming.id.clone(), fetch.length(&incoming.loaded)));
                current = Some(incoming);
                joining = Some(Join {
                    ended,
                    loaded,
                    next,
                    at,
                    crossfade: true,
                });
                continue;
            };
            let channels = usize::from(outgoing.channels).max(1);
            let outgoing_frames = outgoing_samples.len() / channels;
            let final_chunk = fade.done_frames + outgoing_frames as u64 >= fade.total_frames;
            let Some(incoming_samples) =
                fade.take_incoming(outgoing_frames, channels, outgoing.rate, final_chunk)
            else {
                // If the incoming duration metadata was wrong, preserve the outgoing
                // audio and retry this pair as a gapless transition.
                let id = fade.incoming.id.clone();
                let loaded = fade.incoming.loaded.clone();
                let Some(chunk) = packet(outgoing_samples, outgoing.channels, outgoing.rate) else {
                    continue;
                };
                match paced.write(chunk) {
                    Ok(queued) => written += queued as u64,
                    Err(_) => return,
                }
                crossfade_skipped = Some(id.clone());
                queued = Some((id, loaded));
                continue;
            };

            let common = (outgoing_samples.len() / channels)
                .min(incoming_samples.len() / channels);
            let mut mixed = Vec::with_capacity(common * channels);
            mixed.resize(common * channels, 0.0);
            let progress = if fade.total_frames == 1 {
                1.0
            } else {
                fade.done_frames as f32 / (fade.total_frames - 1) as f32
            };
            let progress_per_frame = if fade.total_frames > 1 {
                1.0 / (fade.total_frames - 1) as f32
            } else {
                1.0
            };
            crossfade::mix_frames(
                &outgoing_samples,
                &incoming_samples,
                channels,
                progress,
                progress_per_frame,
                &mut mixed,
            );
            if outgoing_samples.len() > mixed.len() {
                mixed.extend_from_slice(&outgoing_samples[mixed.len()..]);
            } else if incoming_samples.len() > mixed.len() {
                mixed.extend_from_slice(&incoming_samples[mixed.len()..]);
            }

            if fade.done_frames == 0 {
                fade.incoming.offset = written + paced.held_back() as u64;
            }
            // Keep the outgoing position source until the incoming sample reaches output.
            if fade.started_at.is_none() {
                fade.started_at = Some(fade.incoming.offset);
            }
            let Some(chunk) = packet(mixed, outgoing.channels, outgoing.rate) else {
                continue;
            };
            match paced.write(chunk) {
                Ok(queued) => written += queued as u64,
                Err(_) => return,
            }
            fade.done_frames += common as u64;
            if fade.done_frames >= fade.total_frames {
                let at = written + paced.held_back() as u64;
                let (incoming, ended, loaded) = fade.finish(outgoing.rate, at);
                let next = Some((incoming.id.clone(), fetch.length(&incoming.loaded)));
                current = Some(incoming);
                joining = Some(Join {
                    ended,
                    loaded,
                    next,
                    at,
                    crossfade: true,
                });
            } else {
                fading = Some(fade);
            }
            continue;
        }

        let Some(held) = current.as_mut() else { continue };

        // Work out the fade boundary in decoded source frames. Decoding can run
        // ahead of the listener, so this must not use the wall-clock playback cue.
        let mut frames = CHUNK;
        let fade_plan = if crossfade_seconds > 0 {
            queued.as_ref().filter(|(id, _)| crossfade_skipped.as_deref() != Some(id.as_str())).and_then(|(_, loaded)| {
                let remaining = held
                    .source
                    .total_duration()
                    .or_else(|| fetch.length(&held.loaded))?
                    .saturating_sub(held.base);
                crossfade::plan(
                    Some(remaining),
                    fetch.length(loaded),
                    crossfade_seconds,
                )
            })
        } else {
            None
        };

        if let Some(window) = fade_plan {
            let start_frames = (window.start.as_secs_f64() * f64::from(held.rate))
                .round()
                .max(0.0) as u64;
            if held.decoded_frames >= start_frames {
                if let Some((id, loaded)) = queued.take() {
                    let restore = loaded.clone();
                    let remaining = held
                        .source
                        .total_duration()
                        .or_else(|| fetch.length(&held.loaded))
                        .unwrap_or(held.base)
                        .saturating_sub(held.base);
                    let remaining_frames =
                        (remaining.as_secs_f64() * f64::from(held.rate)).round() as u64;
                    let requested_frames = (window.duration.as_secs_f64()
                        * f64::from(held.rate))
                    .round()
                    .max(1.0) as u64;
                    let total_frames = requested_frames.min(
                        remaining_frames.saturating_sub(held.decoded_frames),
                    );
                    if total_frames == 0 {
                        crossfade_skipped = Some(id.clone());
                        queued = Some((id, restore));
                        continue;
                    }
                    let fade_duration =
                        Duration::from_secs_f64(total_frames as f64 / f64::from(held.rate));
                    let incoming_has_tail =
                        fetch.length(&loaded).is_none_or(|length| length > fade_duration);
                    let incoming = Playing::open(
                        fetch.as_ref(),
                        &id,
                        loaded,
                        Duration::ZERO,
                        0,
                        normalise,
                        false,
                        &events,
                    );
                    if let Some(incoming) = incoming.filter(|next| next.channels == held.channels) {
                        fading = Some(Fading {
                            incoming,
                            ended: held.id.clone(),
                            loaded: held.loaded.clone(),
                            total_frames,
                            done_frames: 0,
                            incoming_has_tail,
                            incoming_buffer: Vec::new(),
                            incoming_phase: 0.0,
                            started_at: None,
                        });
                        continue;
                    }
                    // If the decoder could not be opened, retain the gapless path.
                    crossfade_skipped = Some(id.clone());
                    queued = Some((id, restore));
                }
            } else {
                frames = frames.min((start_frames - held.decoded_frames) as usize);
            }
        }

        let buffer = paced.buffer(held.samples(frames));
        let Some(samples) = held.take(frames, buffer) else {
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
                    true,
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
                crossfade: false,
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
            other => {
                *stashed = Some(other);
                break;
            }
        }
    }
    if merged > 0 {        log::debug!("playback: merged {merged} queued seek(s) into one to {position:?}");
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
async fn download<F: Fetch>(fetch: &F, id: &str, progress: &Fraction) -> Result<()> {
    let shelf = fetch.shelf().context("this provider keeps nothing")?;
    shelf.settle().await;
    if shelf.holds(id) {
        return Ok(());
    }
    let label = match shelf.keeps_plain() {
        true => fetch.label(id).await,
        false => None,
    };
    shelf.want(id, label);
    let fetched = async {
        let loaded = fetch.load(id).await?;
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
    shelf.unwant(id);
    fetched?;
    ensure!(shelf.holds(id), "the download of {id} did not finish");
    Ok(())
}

/// Rewrites downloads `ids` that are still sealed as plain files, one at a time on a blocking
/// thread. A track that fails is logged and left as it was.
async fn unseal<F: Fetch>(fetch: &F, ids: Vec<String>) {
    let Some(shelf) = fetch.shelf() else {
        return;
    };
    shelf.settle().await;
    for id in ids {
        if !shelf.sealed_download(&id) {
            continue;
        }
        let label = fetch.label(&id).await;
        let worker = shelf.clone();
        let rewritten = tokio::task::spawn_blocking(move || worker.unseal(&id, label))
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
        Preload::request(&mut slot, &mut sequence, "one".to_owned(), false, |_| first);
        let (next, next_dropped) = pending_load();
        Preload::request(&mut slot, &mut sequence, "two".to_owned(), false, |_| next);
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
        Preload::request(&mut slot, &mut sequence, "one".to_owned(), false, |_| task);
        Preload::request(&mut slot, &mut sequence, "one".to_owned(), true, |_| {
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
        Preload::request(&mut slot, &mut sequence, "a".to_owned(), false, |_| first);
        let stale = slot.as_ref().unwrap().request;
        let (second, _) = pending_load();
        Preload::request(&mut slot, &mut sequence, "b".to_owned(), false, |_| second);
        let (replacement, mut dropped) = pending_load();
        Preload::request(&mut slot, &mut sequence, "a".to_owned(), true, |_| {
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
        let mut current = Some("one".to_owned());
        settle(
            &mut current,
            Joined {
                ended: "one".to_owned(),
                next: Some("two".to_owned()),
            },
        );
        assert_eq!(current.as_deref(), Some("two"));
    }

    /// A load since the join has already moved on, so a late report must not undo it.
    #[test]
    fn a_join_for_a_track_that_is_no_longer_current_is_ignored() {
        let mut current = Some("three".to_owned());
        settle(
            &mut current,
            Joined {
                ended: "one".to_owned(),
                next: Some("two".to_owned()),
            },
        );
        assert_eq!(current.as_deref(), Some("three"));
    }

    #[test]
    fn a_track_that_ends_with_nothing_queued_leaves_no_current() {
        let mut current = Some("one".to_owned());
        settle(
            &mut current,
            Joined {
                ended: "one".to_owned(),
                next: None,
            },
        );
        assert_eq!(current, None);
    }

    /// Where the sound is, counted from what the output has played rather than from a clock.
    #[test]
    fn a_mark_reads_the_position_from_the_samples_heard() {
        let mark = Mark {
            id: "one".to_owned(),
            channels: 2,
            rate: 44_100,
            base: Duration::from_secs(10),
            offset: 0,
        };
        let (cue, _written) = Cue::new();
        cue.arm();
        assert_eq!(mark.at(&cue), Duration::from_secs(10));
    }
}